//! The browser panel in a conversation: opening it, keys and drawing.

use super::*;

impl Gx {
    pub fn set_agent_browser_paused(&mut self, paused: bool) {
        self.browser.agent_paused = paused;
        if let Some(server) = &self.browser_mcp { server.pause_browser(paused); }
        if paused {
            self.browser.cancel_calls("Browser control is with the user");
        } else {
            // Any note there said to do this.
            self.browser.notice = None;
        }
    }

    pub fn reset_browser_session(&mut self) {
        if self.pane_kind != crate::chat::PaneKind::Agent { return; }
        self.browser.cancel_calls("The conversation has changed");
        self.browser.hide();
        self.browser = Browser::default();
        if let Some(server) = &self.browser_mcp { server.new_session(self.builtin_browser_on()); }
    }

    pub fn toggle_browser(&mut self) {
        if self.tool_visible(crate::docks::Tool::Browser) {
            self.close_browser();
        } else {
            self.open_browser(None);
        }
    }

    pub fn open_browser(&mut self, url: Option<&str>) {
        self.make_room(crate::docks::Tool::Browser);
        self.browser.open = true;
        match url {
            Some(u) => self.browser.go(u),
            None if self.browser.tab.url.is_empty() => {
                self.browser.editing_address = true;
                self.browser.address.set_text("");
            }
            None => {}
        }
    }

    pub fn close_browser(&mut self) {
        self.dismiss_tool_tab(crate::docks::Tool::Browser);
        self.browser.open = false;
        self.browser.editing_address = false;
        self.browser.hide();
        self.browser.release_focus();
    }

    /// Whether the page has the keyboard. The web view takes typing itself;
    /// gx only steps its editing keys aside and handles its shortcuts.
    pub fn browser_has_focus(&self) -> bool {
        self.palette.is_none() && !self.settings && self.tool_visible(crate::docks::Tool::Browser) && self.browser.page_focused && self.browser.tab.web.is_some()
    }

    /// Something gx draws that would sit over the page: the native view
    /// would hide it, so the page steps aside while it shows.
    pub(crate) fn page_covered(&self, cx: &gpui::App) -> bool {
        self.covered
            || self.palette.is_some()
            || self.settings
            || self.shortcuts
            // A pinned history sits beside the panes, not over them.
            || (self.sidebar && !self.history_docked())
            // Only the panes the inbox reaches over.
            || (self.inbox_shown && f32::from(self.pane.origin.x) < crate::app_state::sidebar_width(crate::app_state::Sidebar::Inbox) * self.zoom)
            || self.model_menu
            || self.mode_menu
            || self.bench.view_switcher_open
            || self.confirm_delete.is_some()
            || cx.has_active_drag()
    }

    /// Shortcuts while the page has the keyboard. Typing and the page's own
    /// keys go straight to the web view; ⌘ keys reach gx first, so the
    /// editing ones are handed back to the page here.
    pub fn browser_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.browser_has_focus() {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        // ⌥⌘I (Ctrl+Shift+I elsewhere) opens the Web Inspector, as in Safari and Chrome.
        let devtools_keys = if cfg!(target_os = "macos") { m.platform && m.alt } else { m.control && m.shift };
        if devtools_keys && key == "i" {
            self.browser.toggle_devtools();
            cx.stop_propagation();
            return;
        }
        if !cfg!(target_os = "macos") || !m.platform || m.alt || m.control {
            return;
        }
        let command = match (key, m.shift) {
            ("c", false) => "copy",
            ("x", false) => "cut",
            ("v", false) => "paste",
            ("a", false) => "selectAll",
            ("z", false) => "undo",
            ("z", true) => "redo",
            _ => return,
        };
        self.browser.edit(command);
        cx.stop_propagation();
    }

    /// Typed text never comes through gx while the page has the keyboard:
    /// the web view takes it directly.
    pub fn browser_insert_text(&mut self, _text: &str) -> bool {
        false
    }

    pub(crate) fn render_browser_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.browser.tabs.is_empty() { return None; }
        let b = &self.browser;
        let title = |tab: &Tab| if !tab.title.is_empty() { tab.title.clone() } else if !tab.url.is_empty() { tab.url.clone() } else { "New tab".into() };
        let in_toolbar = self.active_tool_tab() == Some(crate::docks::Tool::Browser) && self.pane_kind != crate::chat::PaneKind::Browser;
        let mut row = div().id("browser-toolbar-tabs").flex().min_w_0().gap_1().px_3().text_size(px(11.)).overflow_x_scroll()
            .when(in_toolbar, |d| d.flex_shrink().items_center())
            .when(!in_toolbar, |d| d.pb_2());
        for (index, tab) in b.tabs.iter().enumerate() {
            row = row.child(div().id(("browser-tab", index)).px_2().py_1().max_w(px(140.)).overflow_hidden()
                .whitespace_nowrap().text_ellipsis().rounded_md().cursor_pointer().text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(HOVER_BG))).child(title(tab))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_agent_browser_paused(true);
                    this.browser.switch_tab(index); cx.notify();
                })));
        }
        row = row.child(div().px_2().py_1().rounded_md().bg(rgb(HOVER_BG)).text_color(rgb(INK)).flex().gap_2().min_w_0()
            .child(div().max_w(px(140.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title(&b.tab)))
            .child(div().id("close-browser-tab").cursor_pointer().child("×")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_agent_browser_paused(true);
                    this.browser.close_tab(); cx.notify();
                }))));
        Some(row.into_any_element())
    }

    /// `inset`: leave room for the top bar (in the left and right docks).
    pub fn render_browser(&self, width: f32, inset: bool, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.browser;
        let icon = |id: &'static str, path: &'static str| {
            div()
                .id(id)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor_pointer()
                .child(gpui::svg().path(path).size(px(15.)).text_color(rgb(MUTED)))
        };
        let address = PromptElement {
            view: cx.entity(),
            placeholder: "Search or enter an address".into(),
            width: px((width - 260.).max(60.)),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
            caret_on: self.caret_on && b.editing_address,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.browser.address,
            pick_mut: |g: &mut Gx| &mut g.browser.address,
            takes_input: b.editing_address && self.palette.is_none(),
        };
        let field = div()
            .id("address")
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px_2p5()
            .flex()
            .items_center()
            .gap_2()
            .rounded_lg()
            .bg(rgb(if b.editing_address { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_address { 0xcfcfd4 } else { 0xebebef }))
            .overflow_hidden()
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(13.))
            .line_height(relative(1.4))
            .text_color(rgb(if b.editing_address { INK } else { BODY }))
            .child(gpui::svg().path("icons/globe.svg").size(px(14.)).flex_none().text_color(rgb(FAINT)))
            .child(address)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.set_agent_browser_paused(true);
                    this.browser.release_focus();
                    this.bench.blur();
                    if !this.browser.editing_address {
                        this.browser.editing_address = true;
                        this.browser.address.select_all();
                    }
                    this.touch_caret();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let toolbar = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(48.))
            .px_3()
            .flex_none()
            .child(self.tool_grip(crate::docks::Tool::Browser))
            .child(icon("browser-back", "icons/back.svg").on_click(cx.listener(|this, _, _, _| this.browser.back())))
            .child(
                icon("browser-reload", if b.tab.loading { "icons/close.svg" } else { "icons/reload.svg" }).on_click(cx.listener(|this, _, _, cx| {
                    if this.browser.tab.loading {
                        this.browser.stop();
                    } else {
                        this.browser.reload()
                    }
                    cx.notify();
                })),
            )
            .child(field)
            .child(
                div().id("browser-control").px_2().py_1().rounded_md().text_size(px(11.))
                    .text_color(rgb(BODY)).hover(|style| style.bg(rgb(HOVER_BG))).cursor_pointer()
                    .child(if b.agent_paused { "Resume agent" } else { "Take over" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_agent_browser_paused(!this.browser.agent_paused);
                        cx.notify();
                    })),
            )
            .child(icon("browser-close", "icons/close.svg").on_click(cx.listener(|this, _, _, cx| {
                this.close_browser();
                cx.notify();
            })));

        // The web view is a native view on top of this area. gx's own menus
        // and the palette would be hidden under it, so it steps aside then.
        // A blank page would be a white slab in dark mode; show the hint instead.
        let show = b.open && !b.tab.url.is_empty() && b.tab.failure.is_none() && !self.page_covered(cx);
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, _, cx| {
                view.update(cx, |this, _| this.browser.place(bounds, show));
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let mut content = div()
            .id("browser-page")
            .relative()
            .flex_1()
            .min_h_0()
            .mx_3()
            .mb_3()
            .overflow_hidden()
            .child(surface);
        // These show only while the view is out of the way.
        if let Some(e) = &b.error {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).right(px(20.)).text_size(px(12.5)).text_color(rgb(MUTED)).child(e.clone()));
        } else if let Some(f) = &b.tab.failure {
            content = content.child(
                div()
                    .absolute()
                    .inset_0()
                    .p_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(div().text_size(px(14.)).text_color(rgb(INK)).child("This page isn't showing"))
                    .child(div().max_w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().child(f.url.clone()))
                    .child(div().max_w_full().text_center().child(f.message.clone()))
                    .child(
                        div()
                            .id("browser-retry")
                            .mt_2()
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(rgb(HOVER_BG))
                            .text_color(rgb(INK))
                            .cursor_pointer()
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.browser.reload();
                                cx.notify();
                            })),
                    ),
            );
        } else if b.tab.url.is_empty() {
            content = content.child(
                div()
                    .absolute()
                    .top(px(28.))
                    .left_0()
                    .right_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("Type an address or search above, or click a link in a reply")
                    .when(cfg!(target_os = "macos"), |d| {
                        d.child(
                            div()
                                .id("browser-import-cookies")
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_color(rgb(MUTED))
                                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                                .cursor_pointer()
                                .child("Import cookies from another browser…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_cookie_import();
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }
        div()
            .id("browser")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .when(inset, |d| d.pt(px(38.)))
            .child(toolbar)
            // A browser pane has no top bar to carry its tabs, so it shows them itself.
            .children((self.active_tool_tab() != Some(crate::docks::Tool::Browser) || self.pane_kind == crate::chat::PaneKind::Browser)
                .then(|| self.render_browser_tabs(cx)).flatten())
            .children(b.notice.clone().map(|n| {
                div()
                    .id("browser-notice")
                    .mx_3()
                    .mb_2()
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .bg(rgb(0xf5f5f7))
                    .text_size(px(12.))
                    .text_color(rgb(BODY))
                    .cursor_pointer()
                    .child(n)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.browser.notice = None;
                        cx.notify();
                    }))
            }))
            .child(content)
            .into_any_element()
    }
}
