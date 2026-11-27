//! The ⌘K palette, the ⌘, settings card, the app menu, conversation
//! rename / delete / export, notifications and the context meter.

use gpui::{
    div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight, Menu, MenuItem, OsAction, Window,
};
use serde_json::json;

use crate::{
    acp::Agent,
    compose, mcp,
    editor::PromptElement,
    fade_in, menu_row, save_state,
    theme::{self, px, rgb, rgba, Appearance},
    Gx, Item, Pending, Status, ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED,
};

pub struct Palette {
    pub mode: PaletteMode,
    pub selected: usize,
}

#[derive(Clone)]
pub enum PaletteMode {
    Search,
    Rename { id: String },
}

#[derive(Clone)]
enum Act {
    New,
    Open,
    Export,
    History,
    Settings,
    Appearance(Appearance),
    Zoom(f32),
    Notify(bool),
    Agent(Agent),
    Mode(String),
    Session { id: String, cwd: String },
    EditMcp,
    Browser,
    BrowserSignIn,
    Shortcuts,
    Changes,
    Files,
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
        self.flash = Some(format!("Text size {}%", (self.zoom * 100.).round()));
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
        self.browser.release_focus();
        self.term.focused = false;
        self.settings = false;
        self.model_menu = false;
        self.mode_menu = false;
        self.query = Default::default();
        self.query.set_text(text);
        self.query.select_all();
        self.palette = Some(Palette { mode, selected: 0 });
        if self.sessions.is_empty() && matches!(self.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
        self.caret_on = true;
        self.caret_since = std::time::Instant::now();
    }

    fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut cmd = |label: &str, detail: &str, act: Act| {
            out.push(Entry { group: "Actions", label: label.into(), detail: detail.into(), act });
        };
        cmd("New conversation", &crate::keymap::hint("NewConversation"), Act::New);
        cmd("Open folder…", &crate::keymap::hint("OpenFolder"), Act::Open);
        cmd("Conversation history", &crate::keymap::hint("ToggleHistory"), Act::History);
        cmd(if self.browser.open { "Close browser" } else { "Open browser" }, &crate::keymap::hint("ToggleBrowser"), Act::Browser);
        cmd("Browser: sign in", "", Act::BrowserSignIn);
        cmd("Keyboard shortcuts…", "", Act::Shortcuts);
        cmd("Changes", &crate::keymap::hint("ToggleChanges"), Act::Changes);
        cmd("Files", &crate::keymap::hint("ToggleFiles"), Act::Files);
        if !self.turns.is_empty() {
            cmd("Export conversation as Markdown…", &crate::keymap::hint("ExportConversation"), Act::Export);
        }
        cmd("Settings", &crate::keymap::hint("OpenSettings"), Act::Settings);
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
        for s in &self.sessions {
            let folder = s.cwd.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
            let when = s.updated.as_deref().map(crate::relative_time).unwrap_or_default();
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
                    // With no query, lead with recent conversations.
                    let rank = if e.group == "Conversations" { 0 } else { 1 };
                    return Some((rank, i, e));
                }
                let hay = e.label.to_lowercase();
                let score = if hay.contains(&q) { 0 } else { compose::fuzzy(&hay, &q)? + 100 };
                Some((score, i, e))
            })
            .collect();
        scored.sort_by_key(|(s, i, _)| (*s, *i));
        scored.into_iter().map(|(_, _, e)| e).collect()
    }

    pub fn move_palette(&mut self, down: bool) {
        let n = self.filtered().len().max(1);
        if let Some(p) = self.palette.as_mut() {
            p.selected = if down { (p.selected + 1) % n } else { (p.selected + n - 1) % n };
        }
    }

    pub fn run_palette(&mut self, ix: Option<usize>, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.palette.as_ref() else { return };
        if let PaletteMode::Rename { id } = p.mode.clone() {
            self.palette = None;
            self.rename(&id, self.query.text.trim().to_string());
            return;
        }
        let entries = self.filtered();
        let Some(entry) = entries.into_iter().nth(ix.unwrap_or(p.selected)) else { return };
        self.palette = None;
        match entry.act {
            Act::New => {
                if self.busy() {
                    self.flash = Some(self.wait_message());
                } else {
                    self.start_new_conversation();
                }
            }
            Act::Open => self.choose_folder(cx),
            Act::Export => self.export(cx),
            Act::History => self.toggle_sidebar(),
            Act::Settings => self.open_settings(),
            Act::EditMcp => self.edit_mcp(cx),
            Act::Browser => self.toggle_browser(),
            Act::BrowserSignIn => {
                self.open_browser(None);
                self.set_agent_browser_paused(true);
                self.browser.show_sign_in();
            }
            Act::Shortcuts => self.open_shortcuts(),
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
        let field = PromptElement {
            view: cx.entity(),
            placeholder: if renaming { "Name this conversation".into() } else { "Search conversations and actions".into() },
            width: px(500.),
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
            .w(px(560.))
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
        if renaming {
            card = card.child(
                div()
                    .px(px(20.))
                    .pb(px(12.))
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Enter to save  ·  esc to cancel  ·  names stay on this Mac"),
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
                .border_t_1()
                .border_color(rgba(0x0000000d));
            if entries.is_empty() {
                list = list.child(div().px_3().py_3().text_size(px(12.5)).text_color(rgb(FAINT)).child("Nothing matches"));
            }
            let mut last_group = "";
            for (i, e) in entries.iter().enumerate() {
                if e.group != last_group {
                    list = list.child(div().px_3().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(e.group));
                    last_group = e.group;
                }
                list = list.child(
                    menu_row(ElementId::NamedInteger("palette".into(), i as u64), i == p.selected)
                        .flex()
                        .justify_between()
                        .gap_4()
                        .px_3()
                        .text_size(px(13.))
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(e.label.clone()))
                        .child(div().flex_none().text_size(px(11.5)).text_color(rgb(FAINT)).child(e.detail.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_palette(Some(i), window, cx);
                            cx.notify();
                        })),
                );
            }
            card = card.child(list);
        }
        self.overlay(fade_in(card, "palette-in".into()).into_any_element(), 110.)
    }

    // ---------- settings ----------

    pub fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = |t: &str| div().w(px(130.)).flex_none().text_color(rgb(MUTED)).child(t.to_string());
        let line = || div().flex().items_center().min_h(px(34.)).gap_3();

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
        let mut agents = div().flex().gap_1();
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

        let card = div()
            .id("settings")
            .w(px(460.))
            // Never taller than the window: the rest scrolls.
            .max_h(gpui::px((self.window_size.1 - 140. * self.zoom - 24.).max(200.)))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .p(px(20.))
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000012))
            .shadow_lg()
            .occlude()
            .text_size(px(12.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings = false;
                cx.notify();
            }))
            .child(div().pb_2().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("Settings"))
            .child(div().flex().items_start().gap_3().py_1p5().child(label("Theme").pt_1p5()).child(self.render_theme_settings(cx)))
            .child(line().child(label("Text size")).child(size))
            .child(line().child(label("Notify when done")).child(notify))
            .child(line().child(label("Agent")).child(agents))
            .child(line().child(label("Folder")).child(folder))
            .child(
                line().child(label("Keyboard shortcuts")).child(
                    div()
                        .id("settings-shortcuts")
                        .text_color(rgb(BODY))
                        .hover(|s| s.text_color(rgb(INK)))
                        .cursor_pointer()
                        .child("Customize…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_shortcuts();
                            cx.notify();
                        })),
                ),
            )
            .child(line().child(label("Context used")).child(div().text_color(rgb(BODY)).child(context)))
            .child(self.render_mcp_settings(cx))
            .child(
                div()
                    .pt_2()
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Notifications show when gx is in the background and a reply finishes or needs your OK."),
            );
        self.overlay(fade_in(card, "settings-in".into()).into_any_element(), 140.)
    }

    pub fn open_settings(&mut self) {
        self.browser.release_focus();
        self.term.focused = false;
        self.reload_mcp();
        self.settings = true;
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
        self.flash = Some("Save the file, then reopen settings to see your servers".into());
    }

    fn render_mcp_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_1().pt_3().mt_2().border_t_1().border_color(rgba(0x0000000d));
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child("Tools (MCP servers)"))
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
        self.mcp_state.disabled.retain(|d| d != crate::BUILTIN_BROWSER);
        if !on {
            self.mcp_state.disabled.push(crate::BUILTIN_BROWSER.to_string());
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
            self.request("session/delete", json!({"sessionId": id}), Pending::Delete);
        } else {
            self.hidden.push(id.clone());
            save_state("hidden", &serde_json::to_string(&self.hidden).unwrap_or_default());
        }
        self.sessions.retain(|s| s.id != id);
        self.titles.remove(&id);
        if self.session_id.as_deref() == Some(id.as_str()) && !self.busy() {
            self.start_new_conversation();
            self.sidebar = true;
        }
    }

    pub fn export(&mut self, cx: &mut Context<Self>) {
        if self.turns.is_empty() {
            self.flash = Some("Nothing to export yet".into());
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
                    this.flash = Some(msg);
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
                    Item::Thought { .. } | Item::Ask { .. } | Item::Hint(_) => {}
                }
            }
        }
        out
    }
}

/// A centred card over a faint scrim, `top` points from the top.
impl Gx {
    /// A card over the window, dimming what's behind. In a split window it
    /// still sits in the middle of the window (it acts on this pane), drawn
    /// above every pane rather than clipped to this one.
    pub(crate) fn overlay(&self, card: AnyElement, top: f32) -> AnyElement {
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
            .items_start()
            .pt(px(top))
            .bg(rgba(0x0000000a))
            .child(card);
        if self.pane_multi {
            gpui::deferred(scrim).with_priority(1).into_any_element()
        } else {
            scrim.into_any_element()
        }
    }
}

fn segment(id: ElementId, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1()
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
    use crate::*;
    vec![
        Menu {
            name: "gx".into(),
            items: vec![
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

