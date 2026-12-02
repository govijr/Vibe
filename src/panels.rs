//! The ⌘K palette, the ⌘, settings card, the app menu, conversation
//! rename / delete / export, notifications and the context meter.

use gpui::{
    div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight, Menu, MenuItem, OsAction, ScrollHandle, Window,
};
use serde_json::json;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

use crate::{
    acp::Agent,
    compose,
    mcp,
    editor::PromptElement,
    remote,
    theme::{self, px, rgb, rgba, Appearance},
    chat::{Gx, Item, Pending, Status},
    app_state::save_state,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in, menu_row},
};

pub struct Palette {
    pub mode: PaletteMode,
    pub selected: usize,
    pub scroll: ScrollHandle,
    files: Option<Result<Vec<String>, String>>,
    _file_scan: Option<gpui::Task<()>>,
}

#[derive(Clone)]
pub enum PaletteMode {
    Search,
    FileSearch,
    CodeSearch,
    FileName(crate::workbench::FileNameEdit),
    Rename { id: String },
    RemoteHosts,
    RemoteEdit { index: Option<usize> },
    RemoteFolder { host: remote::Host },
}

#[derive(Default)]
pub struct CodeSearch {
    query: String,
    regex: bool,
    case: bool,
    pub due: Option<Instant>,
    job: Option<Arc<AtomicBool>>,
    generation: u64,
    results: crate::code_search::Results,
    error: Option<String>,
    scroll: ScrollHandle,
}

#[derive(Default)]
pub struct RemotePicker {
    hosts: Vec<remote::Host>,
    select_machine: bool,
    resolving_folder: bool,
    folder_request: u64,
    peers: Vec<remote::Peer>,
    discovering: bool,
    discovery_error: Option<String>,
    profile_error: Option<String>,
    message: Option<String>,
}

#[derive(Clone)]
enum Act {
    New,
    Open,
    BlankWorkspace,
    Export,
    History,
    Settings,
    Extensions,
    Agents,
    Appearance(Appearance),
    Zoom(f32),
    Notify(bool),
    Agent(Agent),
    Mode(String),
    Session { id: String, cwd: String },
    EditMcp,
    Browser,
    BrowserSignIn,
    ImportCookies,
    Shortcuts,
    SearchWorkspace,
    OpenFile,
    File(String),
    SaveFile,
    FindInFile { replace: bool },
    Changes,
    Files,
    RemoteHosts,
    ConnectHost(usize),
    RemoteShell(remote::Host),
    AddHost(String),
    RefreshTailnet,
    ForwardedPort(u16),
}

struct Entry {
    group: &'static str,
    label: String,
    detail: String,
    act: Act,
}

impl Gx {
    // ---------- small settings ----------

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        theme::set_zoom(z);
        self.zoom = theme::zoom();
        save_state("zoom", &self.zoom.to_string());
        self.show_flash(format!("Text size {}%", (self.zoom * 100.).round()));
        cx.notify();
    }

    pub fn set_appearance(&mut self, a: Appearance, cx: &mut Context<Self>) {
        self.appearance = a;
        save_state("theme", &a.id());
        cx.notify();
    }

    pub fn set_notify(&mut self, on: bool) {
        self.notify = on;
        save_state("notify", if on { "on" } else { "off" });
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar = !self.sidebar;
        self.model_menu = false;
        self.mode_menu = false;
        self.confirm_delete = None;
        if self.sidebar && matches!(self.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
    }

    // ---------- palette ----------

    pub fn open_palette(&mut self, mode: PaletteMode, text: &str) {
        self.dismiss_file_menu();
        self.browser.release_focus();
        self.term.focused = false;
        self.settings = false;
        self.model_menu = false;
        self.mode_menu = false;
        self.query = Default::default();
        self.query.set_text(text);
        self.query.select_all();
        let conversations = !matches!(mode, PaletteMode::FileSearch | PaletteMode::CodeSearch | PaletteMode::FileName(_));
        self.palette = Some(Palette {
            mode, selected: 0, scroll: ScrollHandle::new(), files: None, _file_scan: None,
        });
        if conversations && self.sessions.is_empty() && matches!(self.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
        self.caret_on = true;
        self.caret_since = std::time::Instant::now();
    }

    pub fn open_search_palette(&mut self, cx: &mut Context<Self>) {
        self.open_palette(PaletteMode::Search, "");
        let read_entries = self.workspace_entries_reader();
        let scan = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                let mut files = read_entries()?;
                files.retain(|path| !path.ends_with('/'));
                files.sort_unstable();
                Ok(files)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(palette) = &mut this.palette {
                    palette.files = Some(result);
                    if matches!(palette.mode, PaletteMode::FileSearch) || !this.query.text.trim().is_empty() {
                        palette.selected = 0;
                        palette.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    }
                    cx.notify();
                }
            });
        });
        if let Some(palette) = &mut self.palette {
            palette._file_scan = Some(scan);
        }
    }

    pub fn dismiss_palette_file_search(&mut self) {
        if self.palette.as_ref().is_some_and(|p| matches!(p.mode, PaletteMode::Search | PaletteMode::FileSearch)) {
            self.palette = None;
        }
    }

    pub fn open_code_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_host(cx, |host, cx| host.open_code_search(window, cx)) {
            return;
        }
        self.chat_focus = 0;
        window.focus(&self.focus);
        if self.code_search_open() {
            self.query.select_all();
            return;
        }
        let query = self.bench.editing_code.then(|| self.bench.file.code.selected_text()).flatten()
            .filter(|text| !text.trim().is_empty() && !text.contains(['\r', '\n']) && text.len() <= 512)
            .unwrap_or(&self.code_search.query)
            .to_string();
        self.open_palette(PaletteMode::CodeSearch, &query);
        self.queue_code_search();
    }

    fn code_search_open(&self) -> bool {
        matches!(self.palette.as_ref().map(|p| &p.mode), Some(PaletteMode::CodeSearch))
    }

    pub fn queue_code_search(&mut self) {
        let search = &mut self.code_search;
        if let Some(job) = &search.job {
            job.store(true, Ordering::Relaxed);
        }
        search.query.clone_from(&self.query.text);
        search.generation += 1;
        search.results = Default::default();
        search.error = None;
        search.due = (!search.query.trim().is_empty()).then(|| Instant::now() + Duration::from_millis(160));
        search.scroll.set_offset(gpui::point(px(0.), px(0.)));
        if let Some(p) = &mut self.palette {
            p.selected = 0;
        }
    }

    pub fn tick_code_search(&mut self, cx: &mut Context<Self>) {
        if !self.code_search_open() {
            if let Some(job) = &self.code_search.job {
                job.store(true, Ordering::Relaxed);
            }
            return;
        }
        let search = &mut self.code_search;
        if search.job.is_some() || !search.due.is_some_and(|due| Instant::now() >= due) {
            return;
        }
        search.due = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        search.job = Some(cancelled.clone());
        let generation = search.generation;
        let (query, regex, case) = (search.query.clone(), search.regex, search.case);
        let (root, host) = (self.workspace.clone(), self.remote_host.clone());
        cx.spawn(async move |this, cx| {
            let (path, remote) = (root.clone(), host.clone());
            let result = cx.background_executor().spawn(async move {
                crate::code_search::search(&path, remote.as_ref(), &query, regex, case, &cancelled)
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.code_search.job = None;
                if this.code_search_open() && this.code_search.generation == generation
                    && this.workspace == root && this.remote_host == host
                {
                    match result {
                        Ok(results) => this.code_search.results = results,
                        Err(error) => this.code_search.error = Some(error),
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn open_remote_hosts(&mut self, cx: &mut Context<Self>) {
        self.show_remote_hosts(false, cx);
    }

    pub fn show_remote_hosts(&mut self, select_machine: bool, cx: &mut Context<Self>) {
        self.remote.select_machine = select_machine;
        self.remote.message = None;
        match remote::load_hosts() {
            Ok(hosts) => {
                self.remote.hosts = hosts;
                self.remote.profile_error = None;
            }
            Err(error) => {
                self.remote.hosts.clear();
                self.remote.profile_error = Some(error);
            }
        }
        self.open_palette(PaletteMode::RemoteHosts, "");
        self.refresh_tailnet(cx);
        cx.notify();
    }

    pub fn open_remote_folder_input(&mut self, host: remote::Host) {
        self.remote.folder_request += 1;
        self.remote.resolving_folder = false;
        self.remote.message = None;
        self.open_palette(PaletteMode::RemoteFolder { host }, "");
    }

    fn select_remote_host(&mut self, host: remote::Host, cx: &mut Context<Self>) -> Result<(), String> {
        if self.remote.select_machine {
            self.palette = None;
            cx.emit(crate::shell::ShellEvent::SelectMachine(host));
            Ok(())
        } else {
            self.connect_remote(host)
        }
    }

    fn resolve_remote_folder(&mut self, host: remote::Host, cx: &mut Context<Self>) {
        if self.remote.resolving_folder {
            return;
        }
        let text = self.query.text.trim();
        let path = std::path::PathBuf::from(if text.is_empty() { "~" } else { text });
        self.remote.message = None;
        self.remote.resolving_folder = true;
        let request = self.remote.folder_request;
        cx.spawn(async move |this, cx| {
            let remote = host.clone();
            let result = cx.background_executor().spawn(async move { remote::resolve_folder(&remote, &path) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.remote.folder_request != request {
                    return;
                }
                this.remote.resolving_folder = false;
                // The palette can be dismissed while the connection is being checked.
                if !matches!(this.palette.as_ref().map(|p| &p.mode), Some(PaletteMode::RemoteFolder { host: current }) if *current == host) {
                    return;
                }
                match result {
                    Ok(path) => {
                        this.palette = None;
                        cx.emit(crate::shell::ShellEvent::OpenRemoteFolder(host, path));
                    }
                    Err(error) => this.remote.message = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn refresh_tailnet(&mut self, cx: &mut Context<Self>) {
        if self.remote.discovering {
            return;
        }
        self.remote.discovering = true;
        self.remote.discovery_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { remote::discover() }).await;
            let _ = this.update(cx, |this, cx| {
                this.remote.discovering = false;
                match result {
                    Ok(peers) => this.remote.peers = peers,
                    Err(error) => {
                        this.remote.peers.clear();
                        this.remote.discovery_error = Some(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn edit_remote_host(&mut self, index: Option<usize>, input: &str) {
        self.remote.message = None;
        self.open_palette(PaletteMode::RemoteEdit { index }, input);
        self.query.doc_end(false);
    }

    fn update_remote_host(&mut self, index: Option<usize>, remove: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(error) = &self.remote.profile_error {
            return Err(error.clone());
        }
        let mut hosts = self.remote.hosts.clone();
        let connect = if remove {
            if let Some(index) = index {
                hosts.remove(index);
            }
            None
        } else {
            let host = remote::Host::parse(&self.query.text)?;
            if hosts.iter().enumerate().any(|(i, saved)| Some(i) != index && saved.target() == host.target()) {
                return Err("That SSH destination is already saved. Edit it from Remote Hosts.".into());
            }
            if let Some(index) = index {
                hosts[index] = host;
                None
            } else {
                hosts.push(host.clone());
                Some(host)
            }
        };
        remote::save_hosts(&hosts)?;
        self.remote.hosts = hosts;
        self.remote.message = None;
        if let Some(host) = connect {
            match self.select_remote_host(host, cx) {
                Ok(()) => self.palette = None,
                Err(error) => {
                    self.open_palette(PaletteMode::RemoteHosts, "");
                    self.remote.message = Some(error);
                }
            }
        } else {
            self.open_palette(PaletteMode::RemoteHosts, "");
        }
        Ok(())
    }

    fn remote_entries(&self) -> Vec<Entry> {
        let mut entries = vec![Entry {
            group: "Remote Hosts", label: "Add SSH host…".into(), detail: String::new(),
            act: Act::AddHost(String::new()),
        }];
        for (index, host) in self.remote.hosts.iter().enumerate() {
            let ports = host.local_ports().map(|port| port.to_string()).collect::<Vec<_>>();
            entries.push(Entry {
                group: "Saved hosts", label: host.target(),
                detail: if ports.is_empty() { "SSH".into() } else { format!("Ports {}", ports.join(", ")) },
                act: Act::ConnectHost(index),
            });
        }
        for peer in &self.remote.peers {
            let mut saved = self.remote.hosts.iter().enumerate()
                .filter(|(_, host)| host.address == peer.host.address);
            let act = match (saved.next(), saved.next()) {
                (Some((index, _)), None) => Act::ConnectHost(index),
                _ => Act::AddHost(peer.host.target()),
            };
            entries.push(Entry {
                group: "Tailscale", label: peer.label.clone(),
                detail: if peer.online { peer.host.address.clone() } else { format!("{} · Offline", peer.host.address) },
                act,
            });
        }
        entries.push(Entry {
            group: "Tailscale",
            label: if self.remote.discovering { "Looking for devices…".into() } else { "Refresh devices".into() },
            detail: if !self.remote.discovering && self.remote.discovery_error.is_none() && self.remote.peers.is_empty() {
                "No other devices found".into()
            } else {
                String::new()
            },
            act: Act::RefreshTailnet,
        });
        entries
    }

    fn entries(&self) -> Vec<Entry> {
        match self.palette.as_ref().map(|p| &p.mode) {
            Some(PaletteMode::RemoteHosts) => return self.remote_entries(),
            Some(PaletteMode::FileSearch | PaletteMode::RemoteEdit { .. } | PaletteMode::RemoteFolder { .. }) => return Vec::new(),
            _ => {}
        }
        let mut out = Vec::new();
        let mut cmd = |label: &str, detail: &str, act: Act| {
            out.push(Entry { group: "Actions", label: label.into(), detail: detail.into(), act });
        };
        cmd("New conversation", &crate::keymap::hint("NewConversation"), Act::New);
        cmd("Open folder…", &crate::keymap::hint("OpenFolder"), Act::Open);
        cmd("No folder", "Start a blank workspace", Act::BlankWorkspace);
        cmd("Conversation history", &crate::keymap::hint("ToggleHistory"), Act::History);
        cmd(if self.browser.open { "Close browser" } else { "Open browser" }, &crate::keymap::hint("ToggleBrowser"), Act::Browser);
        cmd("Browser: sign in", "", Act::BrowserSignIn);
        if cfg!(target_os = "macos") {
            cmd("Browser: import cookies…", "", Act::ImportCookies);
        }
        cmd("Keyboard shortcuts…", "", Act::Shortcuts);
        cmd("Changes", &crate::keymap::hint("ToggleChanges"), Act::Changes);
        cmd("Files", &crate::keymap::hint("ToggleFiles"), Act::Files);
        cmd("Search workspace…", &crate::keymap::hint("SearchWorkspace"), Act::SearchWorkspace);
        cmd("Remote Hosts…", "SSH & Tailscale", Act::RemoteHosts);
        if let Some(host) = self.active_remote_shell() {
            cmd(&format!("New SSH shell on {}", host.target()), "Terminal", Act::RemoteShell(host));
        }
        for port in self.forwarded_ports() {
            cmd(&format!("Open forwarded port {port}"), "Browser", Act::ForwardedPort(port));
        }
        if !self.turns.is_empty() {
            cmd("Export conversation as Markdown…", &crate::keymap::hint("ExportConversation"), Act::Export);
        }
        cmd("Settings", &crate::keymap::hint("OpenSettings"), Act::Settings);
        cmd("Extensions…", &crate::keymap::hint("OpenExtensions"), Act::Extensions);
        cmd("Browse agents…", "", Act::Agents);
        cmd("Edit MCP servers…", "", Act::EditMcp);
        for a in Appearance::all() {
            if a != self.appearance {
                cmd(&format!("Theme: {}", a.label()), "", Act::Appearance(a));
            }
        }
        cmd("Bigger text", &crate::keymap::hint("ZoomIn"), Act::Zoom(theme::step_zoom(true)));
        cmd("Smaller text", &crate::keymap::hint("ZoomOut"), Act::Zoom(theme::step_zoom(false)));
        cmd("Actual size text", &crate::keymap::hint("ZoomReset"), Act::Zoom(1.0));
        cmd(
            if self.notify { "Turn off notifications" } else { "Turn on notifications" },
            "",
            Act::Notify(!self.notify),
        );
        for agent in Agent::all() {
            if agent.id() != self.agent.id() {
                cmd(&format!("Switch to {}", agent.label()), "", Act::Agent(agent));
            }
        }
        for m in &self.modes {
            if Some(&m.value) != self.mode.as_ref() {
                cmd(&format!("Mode: {}", m.name), "⇧tab", Act::Mode(m.value.clone()));
            }
        }
        let mut editor = |label: &str, detail: String, act: Act| {
            out.push(Entry { group: "Editor", label: label.into(), detail, act });
        };
        editor("Open File…", String::new(), Act::OpenFile);
        if self.has_text_file_open() {
            editor("Save File", crate::keymap::hint("SaveFile"), Act::SaveFile);
            editor("Find in File", crate::keymap::hint("Find"), Act::FindInFile { replace: false });
            editor("Find and Replace", crate::keymap::hint("FindReplace"), Act::FindInFile { replace: true });
        }
        for s in &self.sessions {
            let folder = s.cwd.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
            let when = s.updated.as_deref().map(crate::chat::relative_time).unwrap_or_default();
            out.push(Entry {
                group: "Conversations",
                label: s.title.clone(),
                detail: [folder, when].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  "),
                act: Act::Session { id: s.id.clone(), cwd: s.cwd.clone() },
            });
        }
        out
    }

    fn filtered(&self) -> Vec<Entry> {
        let q = self.query.text.trim().to_lowercase();
        let mut scored: Vec<(i64, usize, Entry)> = self
            .entries()
            .into_iter()
            .enumerate()
            .filter_map(|(i, e)| {
                if q.is_empty() {
                    let rank = match e.group {
                        "Editor" => -1,
                        "Conversations" => 0,
                        _ => 1,
                    };
                    return Some((rank, i, e));
                }
                let hay = e.label.to_lowercase();
                let detail_matches = matches!(self.palette.as_ref().map(|p| &p.mode), Some(PaletteMode::RemoteHosts))
                    && e.detail.to_lowercase().contains(&q);
                let score = if hay.trim_end_matches('…') == q {
                    -2
                } else if e.group == "Editor" && hay.starts_with(&q) {
                    -1
                } else if hay.contains(&q) || detail_matches {
                    0
                } else {
                    compose::fuzzy(&hay, &q)? + 100
                };
                Some((score, i, e))
            })
            .collect();
        scored.sort_by_key(|(s, i, _)| (*s, *i));
        let first_file = scored.partition_point(|(score, _, _)| *score < 0);
        let mut entries: Vec<_> = scored.into_iter().map(|(_, _, e)| e).collect();
        if let Some(palette) = &self.palette {
            let files_only = matches!(palette.mode, PaletteMode::FileSearch);
            if (files_only || !q.is_empty()) && let Some(Ok(files)) = &palette.files {
                let matches = compose::ranked_file_entries(files, &q).into_iter()
                    .take(if files_only { 50 } else { 12 })
                    .map(|path| {
                        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                        Entry { group: "Workspace files", label: name.into(), detail: dir.into(), act: Act::File(path.into()) }
                    });
                entries.splice(first_file..first_file, matches);
            }
        }
        entries
    }

    pub fn move_palette(&mut self, down: bool) {
        if matches!(self.palette.as_ref().map(|p| &p.mode), Some(PaletteMode::FileName(_))) {
            return;
        }
        let code_search = self.code_search_open();
        let n = if code_search { self.code_search.results.hits.len() } else { self.filtered().len() }.max(1);
        if let Some(p) = self.palette.as_mut() {
            p.selected = if down { (p.selected + 1) % n } else { (p.selected + n - 1) % n };
            if code_search && !self.code_search.results.hits.is_empty() {
                self.code_search.scroll.scroll_to_item(p.selected);
            } else if !code_search {
                p.scroll.scroll_to_item(p.selected);
            }
        }
    }

    pub fn run_palette(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.palette.as_ref() else { return };
        if let PaletteMode::FileName(edit) = &p.mode {
            self.submit_file_name(edit.clone(), cx);
            return;
        }
        if matches!(p.mode, PaletteMode::CodeSearch) {
            if let Some(hit) = self.code_search.results.hits.get(ix.unwrap_or(p.selected)).cloned() {
                if self.view_search_hit(hit, cx) {
                    self.palette = None;
                } else {
                    self.code_search.error = Some("Finish saving the current file before opening another match.".into());
                }
            }
            return;
        }
        if let PaletteMode::Rename { id } = p.mode.clone() {
            self.palette = None;
            self.rename(&id, self.query.text.trim().to_string());
            return;
        }
        if let PaletteMode::RemoteFolder { host } = &p.mode {
            self.resolve_remote_folder(host.clone(), cx);
            return;
        }
        if let PaletteMode::RemoteEdit { index } = p.mode {
            if let Err(error) = self.update_remote_host(index, false, cx) {
                self.remote.message = Some(error);
            }
            return;
        }
        let entries = self.filtered();
        let Some(entry) = entries.into_iter().nth(ix.unwrap_or(p.selected)) else { return };
        self.run_palette_action(entry.act, window, cx);
    }

    fn run_palette_action(&mut self, action: Act, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(action, Act::OpenFile | Act::File(_)) {
            self.palette = None;
        }
        match action {
            Act::OpenFile => {
                if let Some(palette) = &mut self.palette {
                    palette.mode = PaletteMode::FileSearch;
                    palette.selected = 0;
                    palette.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    self.query.set_text("");
                    self.caret_on = true;
                    self.caret_since = Instant::now();
                }
            }
            Act::File(path) => {
                if self.view_file(&path, cx) {
                    self.palette = None;
                    window.focus(&self.focus);
                } else {
                    self.show_flash("Finish the current file operation before opening another file.");
                }
            }
            Act::New => {
                if self.busy() {
                    self.show_flash(self.wait_message());
                } else {
                    self.start_new_conversation();
                }
            }
            Act::Open => self.choose_folder(cx),
            Act::BlankWorkspace => cx.emit(crate::shell::ShellEvent::NewBlankWorkspace),
            Act::Export => self.export(cx),
            Act::History => self.toggle_sidebar(),
            Act::Settings => self.open_settings(),
            Act::Extensions => self.open_extensions(cx),
            Act::Agents => self.open_agent_registry(cx),
            Act::RemoteHosts => self.open_remote_hosts(cx),
            Act::ConnectHost(index) => {
                if let Err(error) = self.select_remote_host(self.remote.hosts[index].clone(), cx) {
                    self.open_palette(PaletteMode::RemoteHosts, "");
                    self.remote.message = Some(error);
                }
            }
            Act::RemoteShell(host) => {
                if let Err(error) = self.connect_remote(host) {
                    self.show_flash(error);
                }
            }
            Act::AddHost(address) => self.edit_remote_host(None, &address),
            Act::RefreshTailnet => {
                self.open_palette(PaletteMode::RemoteHosts, "");
                self.refresh_tailnet(cx);
            }
            Act::ForwardedPort(port) => self.open_browser(Some(&format!("http://127.0.0.1:{port}"))),
            Act::EditMcp => self.edit_mcp(cx),
            Act::Browser => self.toggle_browser(),
            Act::BrowserSignIn => {
                self.open_browser(None);
                self.set_agent_browser_paused(true);
                self.browser.show_sign_in();
            }
            Act::ImportCookies => {
                self.open_browser(None);
                self.open_cookie_import();
            }
            Act::Shortcuts => self.open_shortcuts(),
            Act::SearchWorkspace => self.open_code_search(window, cx),
            Act::SaveFile => self.save_file(),
            Act::FindInFile { replace } => self.open_find(replace),
            Act::Changes => self.open_workbench(crate::workbench::Tab::Changes, cx),
            Act::Files => self.open_workbench(crate::workbench::Tab::Files, cx),
            Act::Appearance(a) => self.set_appearance(a, cx),
            Act::Zoom(z) => self.set_zoom(z, cx),
            Act::Notify(on) => self.set_notify(on),
            Act::Agent(a) => self.set_agent(a),
            Act::Mode(m) => self.set_mode(m),
            Act::Session { id, cwd } => self.load_session(id, cwd),
        }
    }

    pub fn render_palette(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = &self.palette else { return div().into_any_element() };
        let renaming = matches!(p.mode, PaletteMode::Rename { .. });
        let remote_hosts = matches!(p.mode, PaletteMode::RemoteHosts);
        let code_search = matches!(p.mode, PaletteMode::CodeSearch);
        let placeholder = match p.mode {
            PaletteMode::Rename { .. } => "Name this conversation",
            PaletteMode::RemoteHosts => "Search remote hosts",
            PaletteMode::RemoteEdit { .. } => "user@host[:port] [local:remote]",
            PaletteMode::RemoteFolder { .. } => "Remote folder path, e.g. ~/projects/my-app",
            PaletteMode::Search => "Search files, conversations, and commands",
            PaletteMode::FileSearch => "Search workspace files by name or path",
            PaletteMode::CodeSearch => "Search code in this workspace",
            PaletteMode::FileName(ref edit) => edit.title(),
        };
        let width = if code_search {
            640_f32.min((self.window_size.0 / self.zoom - 40.).max(0.))
        } else {
            560.
        };
        let field = PromptElement {
            view: cx.entity(),
            placeholder: placeholder.into(),
            width: px((width - 60.).max(0.)),
            caret_on: self.caret_on,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.query,
            pick_mut: |g: &mut Gx| &mut g.query,
            takes_input: true,
        };
        let mut card = div()
            .id("palette")
            .w(px(width))
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgba(0xffffffee))
            .border_1()
            .border_color(rgba(0x00000012))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.palette = None;
                cx.notify();
            }))
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .text_size(px(15.))
                    .line_height(relative(1.5))
                    .text_color(rgb(INK))
                    .child(field),
            );
        if code_search {
            card = card.child(self.render_code_search(p.selected, cx));
        } else if let PaletteMode::FileName(edit) = &p.mode {
            card = card.child(div().flex().items_center().gap_2().px_4().pb_3().text_size(px(12.))
                .child(div().flex_1().min_w_0().text_color(rgb(DANGER))
                    .child(self.bench.file_error.clone().unwrap_or_default()))
                .child(menu_row("file-name-cancel".into(), false).child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.palette = None;
                        cx.notify();
                    })))
                .child(menu_row("file-name-submit".into(), false)
                    .child(if self.bench.file_busy { "Working…" } else { edit.title() })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_palette(None, window, cx);
                        cx.notify();
                    }))));
        } else if renaming {
            card = card.child(
                div()
                    .px(px(20.))
                    .pb(px(12.))
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Enter to save  ·  esc to cancel  ·  names stay on this Mac"),
            );
        } else if let PaletteMode::RemoteFolder { host } = &p.mode {
            let machine = host.clone();
            card = card.child(div().px(px(20.)).pb_3().flex().items_center().justify_between()
                .text_size(px(11.5)).text_color(rgb(MUTED))
                .child(host.target())
                .when(!self.remote.resolving_folder, |row| row.child(div().flex().gap_2()
                    .child(menu_row("remote-verify".into(), false).px_2().child("SSH terminal")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.connect_remote(machine.shell_only()) {
                                Ok(()) => this.palette = None,
                                Err(error) => this.remote.message = Some(error),
                            }
                            cx.notify();
                        })))
                    .child(menu_row("remote-open".into(), false).px_2().child("Open folder")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_palette(None, window, cx);
                            cx.notify();
                        })))))
                .when(self.remote.resolving_folder, |row| row.child("Connecting…")));
        } else if let PaletteMode::RemoteEdit { index } = p.mode {
            let save = if index.is_some() { "Save changes" } else if self.remote.select_machine { "Save host" } else { "Save and connect" };
            card = card.child(
                div().px(px(20.)).pb_3().flex().flex_col().gap_2().text_size(px(11.5)).text_color(rgb(MUTED))
                    .child("Enter a hostname, IP, or SSH config alias. Add optional port pairs separated by spaces.")
                    .child("For example, dev@buildbox 4000:3000 opens remote port 3000 at localhost:4000.")
                    .child(div().flex().items_center().gap_2()
                        .child(menu_row("remote-save".into(), false).px_2().child(save)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_palette(None, window, cx);
                                cx.notify();
                            })))
                        .child(menu_row("remote-back".into(), false).px_2().child("Back")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remote.message = None;
                                this.open_palette(PaletteMode::RemoteHosts, "");
                                cx.notify();
                            })))
                        .when(index.is_some(), |d| d.child(
                            menu_row("remote-remove".into(), false).px_2().text_color(rgb(DANGER)).child("Remove host")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = this.update_remote_host(index, true, cx) {
                                        this.remote.message = Some(error);
                                    }
                                    cx.notify();
                                })),
                        ))),
            );
        } else {
            let entries = self.filtered();
            let mut list = div()
                .id("palette-list")
                .flex()
                .flex_col()
                .gap_0p5()
                .p_1p5()
                .max_h(px(380.))
                .overflow_y_scroll()
                .track_scroll(&p.scroll)
                .border_t_1()
                .border_color(rgba(0x0000000d));
            if entries.is_empty() {
                let message = if matches!(p.mode, PaletteMode::FileSearch) {
                    match &p.files {
                        None => "Loading workspace files…",
                        Some(Err(error)) => error,
                        Some(Ok(files)) if files.is_empty() => "No workspace files",
                        Some(Ok(_)) => "No matching files",
                    }
                } else {
                    "Nothing matches"
                };
                list = list.child(div().px_3().py_3().text_size(px(12.5)).text_color(rgb(FAINT)).child(message.to_string()));
            }
            let mut last_group = "";
            for (i, e) in entries.iter().enumerate() {
                let mut item = div();
                if e.group != last_group {
                    item = item.child(div().px_3().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(e.group));
                    last_group = e.group;
                }
                let action = e.act.clone();
                list = list.child(item.child(
                    menu_row(ElementId::NamedInteger("palette".into(), i as u64), i == p.selected)
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .text_size(px(13.))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(e.label.clone()))
                        .child(div().max_w(px(230.)).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                            .text_size(px(11.5)).text_color(rgb(FAINT)).child(e.detail.clone()))
                        .children(match e.act {
                            Act::ConnectHost(index) if e.group == "Saved hosts" => Some(
                                menu_row(ElementId::NamedInteger("remote-edit".into(), index as u64), false)
                                    .px_2().flex_none().text_size(px(11.)).child("Edit")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let input = this.remote.hosts[index].profile();
                                        this.edit_remote_host(Some(index), &input);
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            ),
                            _ => None,
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_palette_action(action.clone(), window, cx);
                            cx.notify();
                        })),
                ));
            }
            card = card.child(list);
        }
        if remote_hosts || matches!(p.mode, PaletteMode::RemoteEdit { .. } | PaletteMode::RemoteFolder { .. }) {
            let issue = self.remote.message.as_ref().or(self.remote.profile_error.as_ref());
            let note = if remote_hosts { self.remote.discovery_error.as_ref() } else { None };
            for (message, color) in [(issue, DANGER), (note, MUTED)] {
                if let Some(message) = message {
                    card = card.child(div().px(px(20.)).pb_3().text_size(px(11.5)).text_color(rgb(color)).child(message.clone()));
                }
            }
        }
        self.overlay(fade_in(card, "palette-in".into()).into_any_element(), Some(110.))
    }

    fn render_code_search(&self, selected: usize, cx: &mut Context<Self>) -> gpui::Div {
        let search = &self.code_search;
        let toolbar = div().flex().items_center().justify_between().gap_2().px_4().pb_2()
            .text_size(px(11.)).text_color(rgb(MUTED))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.place.clone()))
            .child(div().flex().flex_none().gap_1()
                .child(segment("search-match-case".into(), "Match case", search.case).on_click(cx.listener(|this, _, _, cx| {
                    this.code_search.case = !this.code_search.case;
                    this.queue_code_search();
                    cx.notify();
                })))
                .child(segment("search-regex".into(), "Regex", search.regex).on_click(cx.listener(|this, _, _, cx| {
                    this.code_search.regex = !this.code_search.regex;
                    this.queue_code_search();
                    cx.notify();
                }))));

        let mut list = div().id("workspace-search-results").flex().flex_col().gap_0p5().p_1p5()
            .max_h(px((self.window_size.1 / self.zoom - 255.).clamp(80., 395.)))
            .overflow_y_scroll().track_scroll(&search.scroll);
        for (i, hit) in search.results.hits.iter().enumerate() {
            list = list.child(
                menu_row(ElementId::NamedInteger("workspace-match".into(), i as u64), i == selected)
                    .flex().flex_col().items_start().gap_0p5().px_3().py_1p5()
                    .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .font_family(crate::platform::MONO_FONT).text_size(px(12.)).text_color(rgb(BODY))
                        .child(hit.preview.clone()))
                    .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .text_size(px(11.)).text_color(rgb(MUTED)).child(format!("{}:{}", hit.path, hit.line)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette(Some(i), window, cx);
                        cx.notify();
                    })),
            );
        }
        let status = if let Some(error) = &search.error {
            Some(error.clone())
        } else if search.query.trim().is_empty() {
            None
        } else if search.job.is_some() || search.due.is_some() {
            Some("Searching…".to_string())
        } else if search.results.limited {
            Some(format!("Showing the first {} matching lines. Refine your search for more.", search.results.hits.len()))
        } else if search.results.hits.is_empty() {
            Some("No matching lines".to_string())
        } else {
            None
        };

        div().flex().flex_col().child(toolbar)
            .when(!search.results.hits.is_empty(), |d| d.child(list))
            .when_some(status, |d, status| d.child(
                div().px_4().pb_3().text_size(px(11.)).text_color(rgb(if search.error.is_some() { DANGER } else { MUTED }))
                    .max_h(px(96.)).overflow_hidden().child(status),
            ))
    }

    // ---------- settings ----------

    pub fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.cookie_import.open {
            return self.render_cookie_import(cx);
        }
        if self.exts.open {
            return self.render_extensions(cx);
        }
        if self.agent_reg.open {
            return self.render_agent_registry(cx);
        }
        let width = 620_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let padding = if width < 420. { 16. } else { 24. };
        let content_width = (width - 2. * padding - 2.).max(0.);

        let size = div()
            .flex()
            .items_center()
            .gap_1()
            .child(segment("zoom-out".into(), "A−", false).on_click(cx.listener(|this, _, _, cx| {
                this.set_zoom(theme::step_zoom(false), cx)
            })))
            .child(div().w(px(52.)).text_center().text_color(rgb(BODY)).child(format!("{}%", (self.zoom * 100.).round())))
            .child(segment("zoom-in".into(), "A+", false).on_click(cx.listener(|this, _, _, cx| {
                this.set_zoom(theme::step_zoom(true), cx)
            })));
        let notify = div()
            .flex()
            .gap_1()
            .child(segment("notify-on".into(), "On", self.notify).on_click(cx.listener(|this, _, _, cx| {
                this.set_notify(true);
                cx.notify();
            })))
            .child(segment("notify-off".into(), "Off", !self.notify).on_click(cx.listener(|this, _, _, cx| {
                this.set_notify(false);
                cx.notify();
            })));
        let mut agents = div().flex().flex_wrap().gap_1();
        for a in Agent::all() {
            let selected = a.id() == self.agent.id();
            agents = agents.child(segment(ElementId::Name(format!("agent-{}", a.id()).into()), a.label(), selected).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_agent(a.clone());
                    cx.notify();
                }),
            ));
        }
        let folder = div()
            .id("settings-folder")
            .text_color(rgb(BODY))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(format!("{}  ·  Change {}", self.workspace.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), crate::keymap::hint("OpenFolder")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings = false;
                this.choose_folder(cx);
                cx.notify();
            }));
        let context = match self.context {
            Some((used, size)) => format!("{} of {} tokens", short_count(used), short_count(size)),
            None => "Shows after the first reply".into(),
        };

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(padding))
            .h(px(46.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(INK))
                    .child("Settings"),
            )
            .child(
                self.topbar_icon("settings-close", "icons/close.svg", false, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings = false;
                        cx.notify();
                    })),
            );
        let body = div()
            .id("settings-body")
            .min_h_0()
            .overflow_y_scroll()
            .px(px(padding))
            .pt(px(4.))
            .pb(px(20.))
            .child(settings_heading("Appearance").mb_2())
            .child(self.render_theme_settings(content_width, cx))
            .child(settings_row("Text size").mt_2().child(size))
            .child(settings_section().child(settings_heading("General"))
                .child(settings_row("Notify when done").child(notify))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(MUTED))
                        .child("Notifications appear when a reply finishes or needs your OK while gx is in the background."),
                )
                .child(settings_row("Agent").child(agents))
                .child(settings_row("Folder").child(folder))
                .child(
                    settings_row("Keyboard shortcuts").child(
                        div()
                            .id("settings-shortcuts")
                            .text_color(rgb(ACCENT))
                            .hover(|s| s.text_color(rgb(INK)))
                            .cursor_pointer()
                            .child("Customize…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_shortcuts();
                                cx.notify();
                            })),
                    ),
                )
                .child(settings_row("Context used").child(div().text_color(rgb(BODY)).child(context))))
            .child(self.render_editor_settings(cx))
            .child(self.render_mcp_settings(cx));

        let card = div()
            .id("settings")
            .w(px(width))
            .max_h(gpui::px((self.window_size.1 - 48.).max(0.)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000013))
            .shadow_lg()
            .occlude()
            .text_size(px(11.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings = false;
                cx.notify();
            }))
            .child(header)
            .child(body);
        self.overlay(fade_in(card, "settings-in".into()).into_any_element(), None)
    }

    fn render_editor_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::workbench::{AutoSave, Indentation};

        let settings = self.editor_settings;
        settings_section()
            .child(settings_heading("Editor"))
            .child(editor_setting_row("auto-save", "Auto Save", settings.auto_save, &[
                ("When leaving file", AutoSave::OnNavigation),
                ("After 1 second", AutoSave::AfterDelay),
            ], cx, |s, value| s.auto_save = value))
            .child(editor_setting_row("indentation", "Indentation", settings.indentation, &[
                ("Detect", Indentation::Detect),
                ("2 spaces", Indentation::TwoSpaces),
                ("4 spaces", Indentation::FourSpaces),
                ("Tabs", Indentation::Tabs),
            ], cx, |s, value| s.indentation = value))
            .child(editor_setting_row("line-numbers", "Line numbers", settings.line_numbers, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.line_numbers = value))
            .child(editor_setting_row("word-wrap", "Word wrap", settings.word_wrap, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.word_wrap = value))
            .child(editor_setting_row("auto-pairs", "Auto-close pairs", settings.auto_pairs, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.auto_pairs = value))
    }

    pub fn open_settings(&mut self) {
        self.dismiss_file_menu();
        self.browser.release_focus();
        self.term.focused = false;
        self.reload_mcp();
        self.settings = true;
        self.exts.open = false;
        self.cookie_import.open = false;
        self.ext_panels.focused = false;
        self.ext_panels.refresh_installed();
        self.agent_reg.open = false;
        self.palette = None;
    }

    /// Open ~/.gx/mcp.json in the default text editor, starting it from a
    /// template the first time.
    pub fn edit_mcp(&mut self, cx: &mut Context<Self>) {
        let Some(path) = mcp::global_path() else { return };
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, mcp::TEMPLATE);
        }
        cx.open_with_system(&path);
        self.show_flash("Save the file, then reopen settings to see your servers");
    }

    pub(crate) fn render_mcp_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = settings_section();
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(settings_heading("Tools (MCP servers)"))
                .child(
                    div()
                        .id("edit-mcp")
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                        .cursor_pointer()
                        .child("Edit servers…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_mcp(cx);
                            cx.notify();
                        })),
                ),
        );
        // gx's own browser tools come first.
        let on = self.builtin_browser_on();
        let detail = if matches!(self.status, Status::Ready) && !self.mcp_http {
            format!("{} can't connect to it", self.agent.label())
        } else {
            "Lets the agent open, read, click and type in the browser panel".to_string()
        };
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_h(px(38.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().text_color(rgb(BODY)).child("Browser"))
                                .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("built in")),
                        )
                        .child(div().text_size(px(11.)).text_color(rgb(FAINT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail)),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(segment("builtin-browser-on".into(), "On", on).on_click(cx.listener(|this, _, _, cx| {
                            this.set_builtin_browser(true);
                            cx.notify();
                        })))
                        .child(segment("builtin-browser-off".into(), "Off", !on).on_click(cx.listener(|this, _, _, cx| {
                            this.set_builtin_browser(false);
                            cx.notify();
                        }))),
                ),
        );
        // Computer use: off until turned on, and asks before touching each app.
        let desktop_on = self.desktop_on();
        let installed = crate::desktop::find_bin().is_some();
        let detail = if !installed {
            format!("Needs agent-desktop: {}", crate::desktop::INSTALL_HINT)
        } else if matches!(self.status, Status::Ready) && !self.mcp_http {
            format!("{} can't connect to it", self.agent.label())
        } else {
            "Lets the agent see and use other apps. It asks you before touching each one".to_string()
        };
        col = col.child(builtin_row("desktop", "Computer use", detail, desktop_on, cx, |this, on| {
            save_state("desktop", if on { "on" } else { "off" });
            this.apply_desktop_setting();
        }));
        if desktop_on {
            col = col.child(builtin_row(
                "desktop-headed",
                "Real mouse and keyboard",
                "Off: the agent works through accessibility only, without moving your pointer".into(),
                self.desktop_headed(),
                cx,
                |this, on| {
                    save_state("desktop_headed", if on { "on" } else { "off" });
                    this.apply_desktop_setting();
                },
            ));
        }
        if self.mcp_servers.is_empty() && self.mcp_errors.is_empty() {
            col = col.child(
                div()
                    .text_size(px(11.5))
                    .line_height(relative(1.5))
                    .text_color(rgb(FAINT))
                    .child("Add your own with Edit servers… Every agent gets the same tools."),
            );
        }
        for (i, server) in self.mcp_servers.iter().enumerate() {
            let allowed = self.mcp_state.is_allowed(server, &self.workspace);
            let on = self.mcp_state.is_on(server, &self.workspace);
            let unsupported = match &server.spec {
                mcp::Spec::Stdio { .. } => false,
                mcp::Spec::Http { sse, .. } => matches!(self.status, Status::Ready) && !(if *sse { self.mcp_sse } else { self.mcp_http }),
            };
            let mut name = div().flex().items_center().gap_1p5().child(div().text_color(rgb(BODY)).child(server.name.clone()));
            if server.source == mcp::Source::Project {
                name = name.child(
                    div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("this project"),
                );
            }
            let detail = if unsupported {
                format!("{} can't connect to this kind of server", self.agent.label())
            } else {
                server.summary()
            };
            let ix = i;
            let control = if allowed {
                div()
                    .flex()
                    .gap_1()
                    .child(segment(ElementId::NamedInteger("mcp-on".into(), i as u64), "On", on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.toggle_mcp(ix, true);
                            cx.notify();
                        },
                    )))
                    .child(segment(ElementId::NamedInteger("mcp-off".into(), i as u64), "Off", !on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.toggle_mcp(ix, false);
                            cx.notify();
                        },
                    )))
                    .into_any_element()
            } else {
                segment(ElementId::NamedInteger("mcp-allow".into(), i as u64), "Allow", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_mcp(ix, true);
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let open = (server.source == mcp::Source::Global && self.ext_panels.installed.contains_key(&server.name)).then(|| {
                let id = server.name.clone();
                segment(ElementId::NamedInteger("mcp-open".into(), i as u64), "Open", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_ext_from_card(&id);
                        cx.notify();
                    }))
            });
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(38.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(name)
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if unsupported { DANGER } else { FAINT }))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(detail),
                            ),
                    )
                    .children(open)
                    .child(control),
            );
        }
        for e in &self.mcp_errors {
            col = col.child(div().text_size(px(11.)).text_color(rgb(DANGER)).child(e.clone()));
        }
        {
            col = col.child(
                div()
                    .pt_1()
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Browser access turns off immediately. Other connection changes apply to your next conversation. Project servers stay off until you allow them."),
            );
        }
        col.into_any_element()
    }

    fn set_builtin_browser(&mut self, on: bool) {
        self.mcp_state.disabled.retain(|d| d != crate::chat::BUILTIN_BROWSER);
        if !on {
            self.mcp_state.disabled.push(crate::chat::BUILTIN_BROWSER.to_string());
        }
        self.mcp_state.save();
        if let Some(server) = &self.browser_mcp { server.set_browser_enabled(on); }
        if !on { self.browser.cancel_calls("Browser access was disabled"); }
    }

    fn toggle_mcp(&mut self, ix: usize, on: bool) {
        let Some(server) = self.mcp_servers.get(ix).cloned() else { return };
        self.mcp_state.set_on(&server, &self.workspace, on);
        self.mcp_state.save();
    }

    /// "62% context" near the model picker once the window is half full.
    pub fn render_context_meter(&self) -> Option<AnyElement> {
        let (used, size) = self.context?;
        if size == 0 {
            return None;
        }
        let ratio = used as f64 / size as f64;
        if ratio < 0.5 {
            return None;
        }
        let color = if ratio >= 0.85 { DANGER } else { 0xa5a5aa };
        Some(
            div()
                .px_2()
                .py_1()
                .text_size(px(11.5))
                .text_color(rgb(color))
                .child(format!("{}% context", (ratio * 100.).round()))
                .into_any_element(),
        )
    }

    // ---------- conversations ----------

    pub fn start_rename(&mut self, id: String) {
        let title = self.sessions.iter().find(|s| s.id == id).map(|s| s.title.clone()).or(self.title.clone()).unwrap_or_default();
        self.sidebar = false;
        self.open_palette(PaletteMode::Rename { id }, &title);
    }

    fn rename(&mut self, id: &str, title: String) {
        if title.is_empty() {
            self.titles.remove(id);
        } else {
            self.titles.insert(id.to_string(), title.clone());
            for s in self.sessions.iter_mut().filter(|s| s.id == id) {
                s.title = title.clone();
            }
            if self.session_id.as_deref() == Some(id) {
                self.title = Some(title);
            }
        }
        save_state("titles", &serde_json::to_string(&self.titles).unwrap_or_default());
    }

    /// Delete with the agent when it supports that; otherwise just stop
    /// listing it here.
    pub fn delete_session(&mut self, id: String) {
        self.confirm_delete = None;
        if self.can_delete_sessions {
            self.cancel_session_refresh();
            self.request("session/delete", json!({"sessionId": id}), Pending::Delete);
        } else {
            self.hidden.push(id.clone());
            save_state("hidden", &serde_json::to_string(&self.hidden).unwrap_or_default());
        }
        self.sessions.retain(|s| s.id != id);
        self.titles.remove(&id);
        crate::session::Choice::forget(&id);
        if self.session_id.as_deref() == Some(id.as_str()) && !self.busy() {
            self.start_new_conversation();
            self.sidebar = true;
        }
    }

    pub fn export(&mut self, cx: &mut Context<Self>) {
        if self.turns.is_empty() {
            self.show_flash("Nothing to export yet");
            cx.notify();
            return;
        }
        let title = self.title.clone().unwrap_or_else(|| "Conversation".into());
        let markdown = self.to_markdown(&title);
        let name: String = title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '-' })
            .collect::<String>()
            .trim()
            .to_string();
        let dir = dirs::download_dir().filter(|d| d.is_dir()).unwrap_or(self.workspace.clone());
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{name}.md")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let msg = match std::fs::write(&path, markdown) {
                    Ok(()) => format!("Saved {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    Err(e) => format!("Couldn't save: {e}"),
                };
                this.update(cx, |this, cx| {
                    this.show_flash(msg);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn to_markdown(&self, title: &str) -> String {
        let mut out = format!("# {title}\n\n");
        for t in &self.turns {
            out.push_str("## You\n\n");
            out.push_str(&t.prompt);
            out.push_str("\n\n");
            for a in &t.attachments {
                out.push_str(&format!("*Attached: {}*\n\n", a.name()));
            }
            out.push_str(&format!("## {}\n\n", self.agent.label()));
            for item in &t.items {
                match item {
                    Item::Text { text, .. } => {
                        out.push_str(text.trim_end());
                        out.push_str("\n\n");
                    }
                    Item::Media(media) => out.push_str(&format!("{}\n\n", media.to_markdown())),
                    Item::Tool(tc) => out.push_str(&format!("- *{}*\n", tc.title)),
                    Item::Diff { path, old, new, .. } => {
                        out.push_str(&format!("\n`{path}`\n\n```diff\n"));
                        for l in old.lines() {
                            out.push_str(&format!("-{l}\n"));
                        }
                        for l in new.lines() {
                            out.push_str(&format!("+{l}\n"));
                        }
                        out.push_str("```\n\n");
                    }
                    Item::Plan(entries) => {
                        for e in entries {
                            let mark = if e.status == "completed" { "x" } else { " " };
                            out.push_str(&format!("- [{mark}] {}\n", e.content));
                        }
                        out.push('\n');
                    }
                    Item::Notice(n) => out.push_str(&format!("> {n}\n\n")),
                    Item::Thought { .. } | Item::Ask { .. } => {}
                }
            }
        }
        out
    }
}

impl Gx {
    /// A card over the window, dimming what's behind. In a split window it
    /// still sits in the middle of the window (it acts on this pane), drawn
    /// above every pane rather than clipped to this one.
    pub(crate) fn overlay(&self, card: AnyElement, top: Option<f32>) -> AnyElement {
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let (w, h) = self.window_size;
        let scrim = div()
            .absolute()
            .left(gpui::px(-x))
            .top(gpui::px(-y))
            .w(gpui::px(w))
            .h(gpui::px(h))
            .flex()
            .justify_center()
            .map(|d| match top {
                Some(top) => d.items_start().pt(px(top)).bg(rgba(0x0000000a)),
                None => d.items_center().occlude().bg(gpui::rgba(0x00000029)),
            })
            .child(card);
        // A split pane is clipped to its own area; deferred, the card
        // escapes that and sits over the whole window.
        if self.pane_multi || self.chat_only {
            gpui::deferred(scrim).with_priority(1).into_any_element()
        } else {
            scrim.into_any_element()
        }
    }
}

/// A built-in tool's row in Settings → Tools: name, a line about it, On/Off.
fn builtin_row(id: &str, title: &str, detail: String, on: bool, cx: &mut Context<Gx>, set: fn(&mut Gx, bool)) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(38.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_color(rgb(BODY)).child(title.to_string()))
                        .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("built in")),
                )
                .child(div().text_size(px(11.)).text_color(rgb(FAINT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail)),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(segment(ElementId::Name(format!("{id}-on").into()), "On", on).on_click(cx.listener(move |this, _, _, cx| {
                    set(this, true);
                    cx.notify();
                })))
                .child(segment(ElementId::Name(format!("{id}-off").into()), "Off", !on).on_click(cx.listener(move |this, _, _, cx| {
                    set(this, false);
                    cx.notify();
                }))),
        )
}

fn editor_setting_row<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    current: T,
    options: &[(&str, T)],
    cx: &mut Context<Gx>,
    set: fn(&mut crate::workbench::EditorSettings, T),
) -> gpui::Div {
    use crate::workbench::EditorSettings;
    let mut choices = div().flex().gap_1().flex_wrap();
    for (index, &(name, value)) in options.iter().enumerate() {
        choices = choices.child(segment(ElementId::NamedInteger(id.into(), index as u64), name, value == current)
            .on_click(cx.listener(move |_, _, _, cx| {
                let mut settings = *cx.global::<EditorSettings>();
                let previous = settings;
                set(&mut settings, value);
                if settings != previous {
                    settings.persist();
                    cx.set_global(settings);
                }
            })));
    }
    settings_row(label).child(choices)
}

fn settings_row(label: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .min_h(px(28.))
        .gap_3()
        .child(div().w(px(138.)).flex_none().text_color(rgb(BODY)).child(label))
}

fn settings_section() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .mt(px(18.))
}

fn settings_heading(label: &'static str) -> gpui::Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(BODY))
        .child(label)
}

fn segment(id: ElementId, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(8.))
        .py(px(3.))
        .rounded_md()
        .text_color(rgb(if active { INK } else { MUTED }))
        .when(active, |d| d.bg(rgb(HOVER_BG)))
        .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.to_string())
}

fn short_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", (n as f64 / 1000.).round()),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

/// Native desktop notifications are delivered away from the UI thread.
pub fn post_notification(title: &str, body: &str) {
    crate::platform::notify(title.into(), body.into());
}

pub fn menus() -> Vec<Menu> {
    use crate::actions::*;
    vec![
        Menu {
            name: "gx".into(),
            items: vec![
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Keyboard Shortcuts…", OpenShortcuts),
                MenuItem::separator(),
                MenuItem::action("Quit gx", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Conversation", NewConversation),
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::action("New Workspace (No Folder)", NewBlankWorkspace),
                MenuItem::separator(),
                MenuItem::action("Export Conversation…", ExportConversation),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Search…", TogglePalette),
                MenuItem::action("Conversation History", ToggleHistory),
                MenuItem::action("Changes", ToggleChanges),
                MenuItem::action("Files", ToggleFiles),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Browser", ToggleBrowser),
                MenuItem::action("Run", RunApp),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::action("Maximize Pane", TogglePaneZoom),
                MenuItem::action("Close Pane", ClosePane),
                MenuItem::separator(),
                MenuItem::action("Bigger Text", ZoomIn),
                MenuItem::action("Smaller Text", ZoomOut),
                MenuItem::action("Actual Size", ZoomReset),
                MenuItem::separator(),
                MenuItem::action("Switch Appearance", CycleAppearance),
            ],
        },
        Menu { name: "Window".into(), items: vec![MenuItem::action("Minimize", Minimize)] },
    ]
}

