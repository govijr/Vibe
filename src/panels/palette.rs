//! The ⌘K palette: its entries, filtering, running them, and code search.

use super::*;

impl Gx {
    pub fn open_palette(&mut self, mode: PaletteMode, text: &str) {
        self.dismiss_file_menu();
        self.browser.release_focus();
        self.term.focused = false;
        self.settings = false;
        self.model_menu = false;
        self.mode_menu = false;
        self.access_menu = false;
        self.query = Default::default();
        self.query.set_text(text);
        self.query.select_all();
        let conversations = !matches!(mode, PaletteMode::FileSearch | PaletteMode::CodeSearch | PaletteMode::FileName(_));
        self.palette = Some(Palette {
            mode, selected: 0, scroll: ScrollHandle::new(), files: None, _file_scan: None,
        });
        if conversations && self.sessions.is_empty() && matches!(self.conv.status, Status::Ready) && !self.busy() {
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

    pub(super) fn code_search_open(&self) -> bool {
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
}

impl Gx {
    pub(super) fn entries(&self) -> Vec<Entry> {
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
        if cfg!(unix) {
            cmd("Pair a phone…", "Vibe for iPhone and Android", Act::PairPhone);
        }
        cmd("Storage…", "Worktrees, build output and caches taking space", Act::Storage);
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
        if !self.conv.turns.is_empty() {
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
        cmd("Bigger text", &crate::keymap::hint("ZoomIn"), Act::Zoom(theme::step_zoom(self.zoom, true)));
        cmd("Smaller text", &crate::keymap::hint("ZoomOut"), Act::Zoom(theme::step_zoom(self.zoom, false)));
        cmd("Actual size text", &crate::keymap::hint("ZoomReset"), Act::Zoom(1.0));
        cmd(
            if self.notify { "Turn off notifications" } else { "Turn on notifications" },
            "",
            Act::Notify(!self.notify),
        );
        for agent in Agent::all() {
            if agent.id() != self.conv.agent.id() {
                cmd(&format!("Switch to {}", agent.label()), "", Act::Agent(agent));
            }
        }
        for m in &self.conv.modes {
            if Some(&m.value) != self.conv.mode.as_ref() {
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

    pub(super) fn filtered(&self) -> Vec<Entry> {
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
            self.rename(&id, self.query.text.trim().to_string(), cx);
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

    pub(super) fn run_palette_action(&mut self, action: Act, window: &mut Window, cx: &mut Context<Self>) {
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
            Act::Extensions => cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Extensions)),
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
            Act::Browser => cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Browser)),
            Act::BrowserSignIn => {
                self.open_browser(None);
                self.set_agent_browser_paused(true);
                self.browser.show_sign_in();
            }
            Act::ImportCookies => {
                self.open_browser(None);
                self.open_cookie_import();
            }
            Act::PairPhone => self.open_pair_phone(cx),
            Act::Storage => cx.emit(crate::shell::ShellEvent::OpenStorage),
            Act::Shortcuts => self.open_shortcuts(),
            Act::SearchWorkspace => self.open_code_search(window, cx),
            Act::SaveFile => self.save_file(),
            Act::FindInFile { replace } => self.open_find(replace),
            Act::Changes => cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Changes)),
            Act::Files => cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Files)),
            Act::Appearance(a) => self.set_appearance(a, cx),
            Act::Zoom(z) => self.set_zoom(z, cx),
            Act::Notify(on) => self.set_notify(on),
            Act::Agent(a) => self.set_agent(a),
            Act::Mode(m) => self.set_mode(m),
            Act::Session { id, cwd } => self.load_session(id, cwd),
        }
    }
}
