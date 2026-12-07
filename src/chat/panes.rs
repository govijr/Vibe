//! Code commands and the chat panes of a workspace.

use super::*;

impl Gx {
    /// The same title fallback used for conversations in the agent inbox.
    pub(crate) fn floating_chat_label(&self) -> (String, String) {
        let title = self.conv.title.as_deref().filter(|title| !title.trim().is_empty())
            .or_else(|| self.conv.turns.first().map(|turn| turn.prompt.as_str()).filter(|prompt| !prompt.trim().is_empty()))
            .and_then(|title| title.lines().find(|line| !line.trim().is_empty()))
            .map(str::trim)
            .unwrap_or("New conversation")
            .to_string();
        (title, self.conv.agent.label().to_string())
    }

    pub(crate) fn float_chat(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.chat_tree.contains(id) || self.floating_chats.iter().any(|f| f.id == id) { return; }
        self.chat_tree = self.chat_tree.clone().remove(id).unwrap_or(shell::Node::Leaf(EMPTY_CHAT));
        let width = (f32::from(self.pane.size.width) * 0.42).clamp(320., 560.);
        let height = (f32::from(self.pane.size.height) * 0.65).clamp(260., 620.);
        let rect = shell::Rect { x: 80. + self.floating_chats.len() as f32 * 24., y: 90. + self.floating_chats.len() as f32 * 24., w: width, h: height };
        self.floating_chats.push(FloatingChat { id, rect, minimized: false });
        self.chat_focus = id;
        cx.notify();
    }

    pub(crate) fn dock_chat(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.floating_chats.retain(|f| f.id != id);
        if self.chat_tree == shell::Node::Leaf(EMPTY_CHAT) {
            self.chat_tree = shell::Node::Leaf(id);
        } else if !self.chat_tree.contains(id) {
            let mut ids = Vec::new();
            self.chat_tree.leaves(&mut ids);
            let target = if self.chat_tree.contains(self.chat_focus) { self.chat_focus } else { ids[0] };
            self.chat_tree.split_evenly(target, shell::Axis::Row, id);
        }
        self.chat_focus = id;
        let focus = self.split_chats.iter().find(|(i, _)| *i == id).map(|(_, g)| g.read(cx).focus.clone()).unwrap_or_else(|| self.focus.clone());
        window.focus(&focus);
        cx.notify();
    }
    pub(crate) fn run_code(&mut self, cmd: workbench::CodeCmd, cx: &mut Context<Self>) {
        if self.bench.editing_code && self.bench.field_ref().is_none() {
            self.code_cmd(cmd);
            self.edited();
            cx.notify();
        }
    }
}

impl Gx {
    /// Do something on the workspace this chat pane belongs to. False if
    /// this is the workspace itself.
    pub(crate) fn on_host(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Gx, &mut Context<Gx>)) -> bool {
        let Some(h) = self.host.as_ref().and_then(|w| w.upgrade()) else { return false };
        h.update(cx, |h, cx| {
            f(h, cx);
            cx.notify();
        });
        true
    }

    /// Do something on the chat pane with the keyboard, when it's a split-off one.
    pub(crate) fn on_focused_chat(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Gx, &mut Context<Gx>)) -> bool {
        let Some((_, g)) = self.split_chats.iter().find(|(id, _)| *id == self.chat_focus) else { return false };
        g.update(cx, |g, cx| {
            f(g, cx);
            cx.notify();
        });
        true
    }

    pub(crate) fn focused_chat_sidebar(&self, cx: &App) -> bool {
        match self.split_chats.iter().find(|(id, _)| *id == self.chat_focus) {
            Some((_, g)) => g.read(cx).sidebar,
            None => self.sidebar,
        }
    }

    /// Split the chat pane with the keyboard, opening a new conversation
    /// (its own agent) in this workspace's folder beside or below it.
    pub(crate) fn split_chat(&mut self, axis: shell::Axis, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.add_chat(None, window, cx);
        if self.chat_tree == shell::Node::Leaf(EMPTY_CHAT) {
            self.chat_tree = shell::Node::Leaf(id);
        } else {
            let mut ids = Vec::new();
            self.chat_tree.leaves(&mut ids);
            let target = if self.chat_tree.contains(self.chat_focus) { self.chat_focus } else { ids[0] };
            self.chat_tree.split_evenly(target, axis, id);
        }
        self.show_chat(id, window, cx);
    }

    /// A chat pane in this workspace's folder, not yet in `chat_tree`.
    pub(crate) fn add_chat(&mut self, saved: Option<session::SavedChat>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let id = self.next_chat;
        self.next_chat += 1;
        let host = cx.entity().downgrade();
        let (mut path, mut place, machine) = (self.workspace.clone(), self.place.clone(), self.remote_host.clone());
        // A chat that moved to its own checkout comes back there.
        if let Some(folder) = saved.as_ref().and_then(|c| c.folder.clone()) {
            if folder != path && machine.is_none() && folder.is_dir() {
                place = shell::workspace_label(&folder, None);
                path = folder;
            }
        }
        let chat = cx.new(|cx| {
            let mut g = Gx::new_restored(path, machine, saved, window, cx);
            g.chat_only = true;
            g.shown = false;
            g.host = Some(host);
            g.place = place;
            g
        });
        cx.subscribe_in(&chat, window, move |this, _, ev: &shell::ShellEvent, window, cx| {
            match ev {
                shell::ShellEvent::ClosePane => {
                    this.close_chat(id, window, cx);
                }
                shell::ShellEvent::LeftFolder => cx.emit(shell::ShellEvent::LeftFolder),
                shell::ShellEvent::ToggleSwitcher => cx.emit(shell::ShellEvent::ToggleSwitcher),
                shell::ShellEvent::ToggleSwitcherAt(bounds) => cx.emit(shell::ShellEvent::ToggleSwitcherAt(*bounds)),
                shell::ShellEvent::ToggleInbox => cx.emit(shell::ShellEvent::ToggleInbox),
                shell::ShellEvent::PinsChanged => cx.emit(shell::ShellEvent::PinsChanged),
                shell::ShellEvent::TopbarIconsChanged => cx.emit(shell::ShellEvent::TopbarIconsChanged),
                shell::ShellEvent::CloseInbox => cx.emit(shell::ShellEvent::CloseInbox),
                shell::ShellEvent::OpenHistoryChat { agent, session, cwd, .. } => cx.emit(shell::ShellEvent::OpenHistoryChat {
                    agent: agent.clone(), session: session.clone(), cwd: cwd.clone(), split: Some(id),
                }),
                shell::ShellEvent::CycleWorkspace { back } => cx.emit(shell::ShellEvent::CycleWorkspace { back: *back }),
                shell::ShellEvent::OpenCards => cx.emit(shell::ShellEvent::OpenCards),
                shell::ShellEvent::OpenStorage => cx.emit(shell::ShellEvent::OpenStorage),
                shell::ShellEvent::NewBlankWorkspace => cx.emit(shell::ShellEvent::NewBlankWorkspace),
                shell::ShellEvent::OpenRemoteFolder(host, path) => cx.emit(shell::ShellEvent::OpenRemoteFolder(host.clone(), path.clone())),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        // Minimized panes aren't rendered as children, so their title and
        // agent changes need to invalidate the host's pill explicitly.
        let mut last_label = chat.read(cx).floating_chat_label();
        cx.observe(&chat, move |this, chat, cx| {
            let label = chat.read(cx).floating_chat_label();
            if label != last_label {
                last_label = label;
                if this.floating_chats.iter().any(|pane| pane.id == id && pane.minimized) {
                    cx.notify();
                }
            }
        }).detach();
        self.split_chats.push((id, chat));
        id
    }

    /// Hide the pane and keep the conversation available in the Inbox.
    pub(crate) fn close_chat(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if id == 0 || !self.chat_tree.contains(id) {
            return;
        }
        self.chat_tree = self.chat_tree.clone().remove(id).unwrap_or(shell::Node::Leaf(EMPTY_CHAT));
        if let Some((_, chat)) = self.split_chats.iter().find(|(chat_id, _)| *chat_id == id) {
            chat.update(cx, |chat, _| chat.hide_chat_view());
        }
        self.chat_drag = None;
        if self.chat_focus == id {
            self.chat_focus = 0;
            window.focus(&self.focus);
        }
        cx.notify();
    }

    /// Show the same live conversation, restoring its pane if it was closed.
    pub(crate) fn show_chat(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let focus = if id == 0 {
            self.focus.clone()
        } else {
            let Some((_, chat)) = self.split_chats.iter().find(|(chat_id, _)| *chat_id == id) else { return };
            chat.read(cx).focus.clone()
        };
        if self.chat_focus != id {
            cx.emit(shell::ShellEvent::ChatFocusChanged);
        }
        // Restoring a floating chat must not replace the selected file or tool.
        if let Some(floating) = self.floating_chats.iter_mut().find(|f| f.id == id) {
            floating.minimized = false;
            self.chat_focus = id;
            if id == 0 { self.bench.blur(); }
            window.focus(&focus);
            cx.notify();
            return;
        }
        self.show_conversation_with_tabs();
        if self.bench.doc.is_some() {
            return;
        }
        if self.chat_tree == shell::Node::Leaf(EMPTY_CHAT) {
            self.chat_tree = shell::Node::Leaf(id);
        } else if !self.chat_tree.contains(id) {
            let mut ids = Vec::new();
            self.chat_tree.leaves(&mut ids);
            let target = if self.chat_tree.contains(self.chat_focus) { self.chat_focus } else { ids[0] };
            self.chat_tree.split_evenly(target, shell::Axis::Row, id);
        }
        self.chat_focus = id;
        window.focus(&focus);
        cx.notify();
    }

    pub(crate) fn hide_chat_view(&mut self) {
        self.shown = false;
        self.browser.hide();
        self.browser.release_focus();
    }

    pub(crate) fn has_busy_chat(&self, cx: &App) -> bool {
        self.busy() || self.split_chats.iter().any(|(_, chat)| chat.read(cx).busy())
    }

    /// The clock, magnifier and plus beside the traffic lights, centred on
    /// them (they don't scale with text size, so neither does this spot).
    pub(crate) fn render_chat_tools(&self, history_on: bool, lights: bool, hide_icons: bool, cx: &mut Context<Self>) -> AnyElement {
        let z = self.zoom;
        let mut tools = div()
            .absolute()
            .left(gpui::px(if lights { LIGHTS_W } else { 8. }))
            .top(gpui::px(LIGHTS_Y - 12. * z))
            .flex()
            .items_center()
            .gap_0p5();
        if hide_icons {
            tools = tools.opacity(0.);
        }
        tools
            .child(self.topbar_icon("navigation-back", "icons/back.svg", false, false)
                .when(!self.navigation_back, |d| d.opacity(0.3))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::Navigate { back: true }))))
            .child(self.topbar_icon("navigation-forward", "icons/chevron.svg", false, false)
                .when(!self.navigation_forward, |d| d.opacity(0.3))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::Navigate { back: false }))))
            .child(self.topbar_icon("history", "icons/clock.svg", history_on, false).on_click(cx.listener(|this, _, _, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                if !this.on_focused_chat(cx, |g, _| g.toggle_sidebar()) {
                    this.toggle_sidebar();
                }
                cx.notify();
            })))
            .child(
                self.topbar_icon("inbox", "icons/inbox.svg", self.inbox_shown, self.inbox_count > 0)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleInbox))),
            )
            .child(self.topbar_icon("chat-search", "icons/search.svg", false, false).on_click(cx.listener(|this, _, window, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                let mut open = |g: &mut Gx, cx: &mut Context<Gx>| {
                    g.dismiss_sidebar();
                    window.focus(&g.focus);
                    g.open_search_palette(cx);
                };
                if !this.on_focused_chat(cx, &mut open) {
                    open(this, cx);
                }
                cx.notify();
            })))
            .child(self.topbar_icon("chat-new", "icons/new-chat.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                let new = |g: &mut Gx, _: &mut Context<Gx>| {
                    g.dismiss_sidebar();
                    if g.busy() {
                        g.show_flash(g.wait_message());
                    } else {
                        g.start_new_conversation();
                    }
                };
                if !this.on_focused_chat(cx, new) {
                    new(this, cx);
                }
                cx.notify();
            })))
            // The workspace cards (also ⌃Tab, or a pinch on the trackpad).
            .child(self.topbar_icon("workspace-cards", "icons/workspaces.svg", false, false).on_click(cx.listener(|_, _, _, cx| {
                cx.emit(shell::ShellEvent::OpenCards);
            })))
            .into_any_element()
    }

    pub(crate) fn topbar_icon(&self, id: &'static str, icon: &'static str, on: bool, dot: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .relative()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(svg().path(icon).size(px(15.)).text_color(rgb(if on { INK } else { MUTED })))
            .when(dot && !on, |d| {
                d.child(div().absolute().top(px(4.)).right(px(4.)).size(px(5.)).rounded_full().bg(rgb(ACCENT)))
            })
    }

    /// The chat pane under a point in the window, while one is dragged.
    pub(crate) fn chat_pane_at(&self, position: gpui::Point<gpui::Pixels>) -> Option<u64> {
        let x = f32::from(position.x) - f32::from(self.pane.origin.x);
        let y = f32::from(position.y) - f32::from(self.pane.origin.y);
        self.chat_pane_rects
            .iter()
            .find(|(_, r)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
            .map(|(id, _)| *id)
    }

    /// A tinted border where a dragged chat pane would land.
    pub(crate) fn render_chat_pane_drag(&self) -> Option<AnyElement> {
        let drag = self.chat_pane_drag.as_ref().filter(|drag| drag.active)?;
        let target = drag.target.filter(|target| *target != drag.id)?;
        let r = self.chat_pane_rects.iter().find(|(id, _)| *id == target).map(|(_, r)| *r)?;
        Some(
            div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded_lg()
                .border_1()
                .border_color(rgb(ACCENT))
                .bg(rgba(0x4a6cf71f))
                .into_any_element(),
        )
    }
}
