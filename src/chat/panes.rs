//! Code commands and the chat panes of a workspace.

use super::*;

/// Relocate an existing leaf without disturbing the conversations it owns.
pub(super) fn pane_drop_tree(tree: &shell::Node, source: u64, target: u64, placement: PaneDrop) -> shell::Node {
    if source == target || !tree.contains(source) || !tree.contains(target) { return tree.clone(); }
    let mut next = tree.clone();
    if placement == PaneDrop::Swap {
        next.swap(source, target);
    } else if let Some(mut remaining) = next.remove(source) {
        let axis = match placement {
            PaneDrop::Left | PaneDrop::Right => shell::Axis::Row,
            _ => shell::Axis::Column,
        };
        remaining.split(target, axis, source);
        if matches!(placement, PaneDrop::Left | PaneDrop::Top) { remaining.swap(source, target); }
        next = remaining;
    } else {
        return tree.clone();
    }
    next
}

fn pane_drop_at(r: shell::Rect, x: f32, y: f32) -> PaneDrop {
    let x = ((x - r.x) / r.w.max(1.)).clamp(0., 1.);
    let y = ((y - r.y) / r.h.max(1.)).clamp(0., 1.);
    let distances = [(x, PaneDrop::Left), (1. - x, PaneDrop::Right),
        (y, PaneDrop::Top), (1. - y, PaneDrop::Bottom)];
    let (distance, side) = distances.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    if distance < 0.28 { side } else { PaneDrop::Swap }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    #[test]
    fn drop_regions_and_relocation_match() {
        let bounds = shell::Rect { x: 0., y: 0., w: 400., h: 400. };
        assert_eq!(pane_drop_at(bounds, 10., 200.), PaneDrop::Left);
        assert_eq!(pane_drop_at(bounds, 200., 390.), PaneDrop::Bottom);
        assert_eq!(pane_drop_at(bounds, 200., 200.), PaneDrop::Swap);
        let mut tree = shell::Node::Leaf(0);
        tree.split(0, shell::Axis::Row, 1);
        tree.split(1, shell::Axis::Column, 2);
        for placement in [PaneDrop::Left, PaneDrop::Right, PaneDrop::Top, PaneDrop::Bottom, PaneDrop::Swap] {
            let moved = pane_drop_tree(&tree, 0, 2, placement);
            let mut panes = Vec::new();
            moved.layout(bounds, &mut Vec::new(), &mut panes, &mut Vec::new());
            assert_eq!(panes.len(), 3);
            let a = panes.iter().find(|(id, _)| *id == 0).unwrap().1;
            let b = panes.iter().find(|(id, _)| *id == 2).unwrap().1;
            match placement {
                PaneDrop::Left => assert!(a.x < b.x),
                PaneDrop::Right => assert!(a.x > b.x),
                PaneDrop::Top => assert!(a.y < b.y),
                PaneDrop::Bottom => assert!(a.y > b.y),
                PaneDrop::Swap => assert!(a.x > b.x),
            }
        }
        assert_eq!(pane_drop_tree(&tree, 0, 99, PaneDrop::Left), tree);
    }
}

impl Gx {
    /// The open pane already showing `kind`, if any. Editor kinds share the
    /// one editor pane.
    fn existing_workspace_pane(&self, kind: &PaneKind, cx: &App) -> Option<(u64, gpui::Entity<Gx>)> {
        let want = if kind.is_editor() { PaneKind::Editor } else { kind.clone() };
        self.split_chats.iter().find(|(_, pane)| pane.read(cx).pane_kind == want).map(|(id, pane)| (*id, pane.clone()))
    }

    /// Whether a pane showing `kind` is on screen (in the layout or floating).
    pub(crate) fn workspace_pane_shown(&self, kind: &PaneKind, cx: &App) -> bool {
        if *kind == PaneKind::Extensions {
            return self.extensions_shown();
        }
        self.existing_workspace_pane(kind, cx).is_some_and(|(id, pane)| {
            let visible = self.chat_tree.contains(id) || self.floating_chats.iter().any(|f| f.id == id && !f.minimized);
            let tab = match kind {
                PaneKind::Files => Some(workbench::Tab::Files),
                PaneKind::Changes => Some(workbench::Tab::Changes),
                _ => None,
            };
            visible && tab.is_none_or(|tab| { let pane = pane.read(cx); pane.bench.open && pane.bench.tab == Some(tab) })
        })
    }

    /// Open a surface as a peer of the focused pane in this workspace, or
    /// bring forward the pane that already shows it.
    pub(crate) fn open_workspace_pane(&mut self, kind: PaneKind, window: &mut Window, cx: &mut Context<Self>) {
        // Extensions is a dialog over the workspace, not a pane of its own:
        // a pane would put an empty conversation behind it.
        if kind == PaneKind::Extensions {
            self.open_extensions(cx);
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        if !kind.is_editor() {
            if let Some((id, _)) = self.existing_workspace_pane(&kind, cx) {
                self.show_chat(id, window, cx);
                return;
            }
        }
        self.open_workspace_pane_saved(kind, None, window, cx);
    }

    /// The toolbar buttons and their shortcuts: show the surface, or put it
    /// away again when it's already in front.
    pub(crate) fn toggle_workspace_pane(&mut self, kind: PaneKind, window: &mut Window, cx: &mut Context<Self>) {
        if kind == PaneKind::Extensions && self.extensions_shown() {
            self.settings = false;
            self.exts.open = false;
            cx.notify();
            return;
        }
        if let Some((id, pane)) = self.existing_workspace_pane(&kind, cx) {
            let visible = self.chat_tree.contains(id) || self.floating_chats.iter().any(|f| f.id == id && !f.minimized);
            if visible && self.chat_focus == id {
                match kind {
                    // The editor keeps its files; only its side list toggles.
                    PaneKind::Files | PaneKind::Changes => {
                        let tab = if kind == PaneKind::Files { workbench::Tab::Files } else { workbench::Tab::Changes };
                        pane.update(cx, |pane, cx| { pane.toggle_workbench(tab, cx); cx.notify(); });
                    }
                    _ => self.close_chat(id, window, cx),
                }
                cx.notify();
                return;
            }
        }
        self.open_workspace_pane(kind, window, cx);
    }

    pub(crate) fn open_workspace_pane_saved(&mut self, kind: PaneKind, saved: Option<session::SavedTools>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_workspace_pane_at(kind, saved, None, window, cx);
    }

    fn open_workspace_pane_at(&mut self, kind: PaneKind, saved: Option<session::SavedTools>, axis: Option<shell::Axis>, window: &mut Window, cx: &mut Context<Self>) {
        if kind.is_editor() {
            if matches!(&kind, PaneKind::File(path) if path.is_empty()) { return; }
            if let Some((id, child)) = self.split_chats.iter().find(|(_, child)| child.read(cx).pane_kind == PaneKind::Editor)
                .map(|(id, child)| (*id, child.clone())) {
                child.update(cx, |pane, cx| pane.select_editor_content(&kind, cx));
                self.show_chat(id, window, cx);
                return;
            }
        }
        let pane_kind = if kind.is_editor() { PaneKind::Editor } else { kind.clone() };
        let id = self.add_pane(None, pane_kind, window, cx);
        let child = self.split_chats.iter().find(|(i, _)| *i == id).unwrap().1.clone();
        child.update(cx, |pane, cx| {
            pane.initialize_workspace_pane(kind.clone(), saved, cx);
        });
        self.expanded_chat = None;
        if self.chat_tree == shell::Node::Leaf(EMPTY_CHAT) {
            self.chat_tree = shell::Node::Leaf(id);
        } else {
            let mut ids = Vec::new();
            self.chat_tree.leaves(&mut ids);
            let target = if self.chat_tree.contains(self.chat_focus) { self.chat_focus } else { ids[0] };
            let axis = axis.unwrap_or(if kind == PaneKind::Terminal { shell::Axis::Column } else { shell::Axis::Row });
            self.chat_tree.split_evenly(target, axis, id);
        }
        self.chat_focus = id;
        window.focus(&child.read(cx).focus);
        cx.notify();
    }

    pub(crate) fn split_workspace_pane(&mut self, id: u64, axis: shell::Axis, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_focus = id;
        // A pane showing the terminal splits the terminal inside it: a new
        // shell beside the one in front, not another workspace pane.
        let child = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id).map(|(_, pane)| pane.clone());
        let shows_terminal = |g: &Self| g.pane_kind == PaneKind::Terminal || g.active_tool_tab() == Some(docks::Tool::Terminal);
        match &child {
            Some(pane) if shows_terminal(pane.read(cx)) => {
                pane.update(cx, |pane, cx| {
                    pane.split_terminal(axis);
                    window.focus(&pane.focus);
                    cx.notify();
                });
                cx.notify();
                return;
            }
            None if id == 0 && shows_terminal(self) => {
                self.split_terminal(axis);
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            _ => {}
        }
        let kind = child.map(|pane| pane.read(cx).pane_kind.clone()).unwrap_or(PaneKind::Agent);
        match kind {
            PaneKind::Terminal | PaneKind::Browser => self.open_workspace_pane_at(kind, None, Some(axis), window, cx),
            _ => self.split_chat(axis, window, cx),
        }
    }

    pub(crate) fn open_search_hit_pane(&mut self, hit: crate::code_search::Hit, window: &mut Window, cx: &mut Context<Self>) {
        self.open_workspace_pane(PaneKind::File(hit.path.clone()), window, cx);
        if let Some((_, pane)) = self.split_chats.iter().find(|(_, pane)| pane.read(cx).pane_kind == PaneKind::Editor) {
            pane.update(cx, |pane, cx| { pane.view_search_hit(hit, cx); });
        }
    }

    pub(crate) fn save_workspace_panes(&mut self, cx: &mut Context<Self>) -> bool {
        let mut ready = self.save_before_workspace_change();
        for (_, pane) in &self.split_chats {
            ready &= pane.update(cx, |pane, cx| {
                let saved = pane.save_before_workspace_change();
                if !saved { cx.notify(); }
                saved
            });
        }
        ready
    }

    fn initialize_workspace_pane(&mut self, kind: PaneKind, saved: Option<session::SavedTools>, cx: &mut Context<Self>) {
            if kind.is_editor() {
                self.pane_kind = PaneKind::Editor;
                self.open_workbench(workbench::Tab::Files, cx);
                if let Some(tools) = saved.as_ref() {
                    if tools.workbench.as_deref() == Some("changes") { self.open_workbench(workbench::Tab::Changes, cx); }
                    for file in &tools.open_files { self.view_file(file, cx); }
                    if let Some(file) = &tools.file { self.view_file(file, cx); }
                    if let Some(diff) = &tools.diff { self.open_diff(diff, cx); }
                }
                self.select_editor_content(&kind, cx);
                return;
            }
            self.pane_kind = kind.clone();
            match &kind {
                PaneKind::Agent => {}
                PaneKind::Editor | PaneKind::File(_) | PaneKind::Diff(_) | PaneKind::Files | PaneKind::Changes => unreachable!(),
                PaneKind::Terminal => {
                    if let Some(tools) = saved.as_ref().filter(|tools| !tools.terminal_ids.is_empty()) {
                        self.reopen_terminals(&tools.terminal_ids, tools.terminal_front, &tools.terminal_layouts);
                    } else { self.open_terminal(); }
                    self.activate_tool_tab(docks::Tool::Terminal);
                }
                PaneKind::Browser => {
                    self.open_browser(saved.as_ref().and_then(|tools| tools.browser_url.as_deref()));
                    self.activate_tool_tab(docks::Tool::Browser);
                }
                PaneKind::Extensions => self.open_extensions(cx),
                PaneKind::Extension(id) => {
                    if let Err(error) = self.open_ext_panel(id) { self.show_flash(error); }
                    self.activate_tool_tab(docks::Tool::Extension);
                }
            }
            cx.notify();
    }

    fn select_editor_content(&mut self, kind: &PaneKind, cx: &mut Context<Self>) {
        match kind {
            PaneKind::Files => self.open_workbench(workbench::Tab::Files, cx),
            PaneKind::Changes => self.open_workbench(workbench::Tab::Changes, cx),
            PaneKind::File(path) => { self.open_workbench(workbench::Tab::Files, cx); self.view_file(path, cx); }
            PaneKind::Diff(change) => { self.open_workbench(workbench::Tab::Changes, cx); self.open_diff(change, cx); }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn merge_restored_editor(&mut self, saved: &session::SavedChat, cx: &mut Context<Self>) {
        if let Some(tools) = &saved.pane_tools {
            if let Some(tab) = &tools.workbench {
                self.open_workbench(if tab == "changes" { workbench::Tab::Changes } else { workbench::Tab::Files }, cx);
            }
            for file in &tools.open_files { self.view_file(file, cx); }
            if let Some(file) = &tools.file { self.view_file(file, cx); }
            if let Some(diff) = &tools.diff { self.open_diff(diff, cx); }
        }
        if let Some(kind) = &saved.pane_kind { self.select_editor_content(kind, cx); }
    }

    /// The same title fallback used for conversations in the agent inbox.
    pub(crate) fn floating_chat_label(&self) -> (String, String) {
        match &self.pane_kind {
            PaneKind::Editor => return ("Editor".into(), "Workspace".into()),
            PaneKind::File(path) => return (path.rsplit('/').next().unwrap_or(path).to_string(), "File".into()),
            PaneKind::Files => return ("Files".into(), "Workspace".into()),
            PaneKind::Changes => return ("Changes".into(), "Workspace".into()),
            PaneKind::Diff(change) => return (change.path.rsplit('/').next().unwrap_or(&change.path).to_string(), "Diff".into()),
            PaneKind::Terminal => return ("Terminal".into(), "Shell".into()),
            PaneKind::Browser => return ("Browser".into(), "Web".into()),
            PaneKind::Extensions => return ("Extensions".into(), "Workspace".into()),
            PaneKind::Extension(id) => return (id.clone(), "Extension".into()),
            PaneKind::Agent => {}
        }
        let title = self.conv.title.as_deref().filter(|title| !title.trim().is_empty())
            .or_else(|| self.conv.turns.first().map(|turn| turn.prompt.as_str()).filter(|prompt| !prompt.trim().is_empty()))
            .and_then(|title| title.lines().find(|line| !line.trim().is_empty()))
            .map(str::trim)
            .unwrap_or("New conversation")
            .to_string();
        (title, self.conv.agent.label().to_string())
    }

    pub(crate) fn float_chat(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat_tree.contains(id) || self.floating_chats.iter().any(|f| f.id == id) { return; }
        self.expanded_chat = None;
        self.chat_tree = self.chat_tree.clone().remove(id).unwrap_or(shell::Node::Leaf(EMPTY_CHAT));
        let width = (f32::from(self.pane.size.width) * 0.42).clamp(320., 560.);
        let height = (f32::from(self.pane.size.height) * 0.65).clamp(260., 620.);
        let rect = shell::Rect { x: 80. + self.floating_chats.len() as f32 * 24., y: 90. + self.floating_chats.len() as f32 * 24., w: width, h: height };
        self.floating_chats.push(FloatingChat { id, rect, minimized: false, restore_rect: None });
        self.chat_focus = id;
        let focus = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id)
            .map(|(_, pane)| pane.read(cx).focus.clone()).unwrap_or_else(|| self.focus.clone());
        window.focus(&focus);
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
        self.expanded_chat = None;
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

    /// Open a history selection beside the currently focused pane.
    pub(crate) fn open_history_in_new_pane(&mut self, agent: &str, session: &str, cwd: &str, title: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.split_chat(shell::Axis::Row, window, cx);
        let id = self.chat_focus;
        if let Some((_, pane)) = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id) {
            pane.update(cx, |pane, cx| {
                pane.open_chat(agent, session.to_string(), cwd.to_string(), title);
                cx.notify();
            });
        }
    }

    /// A chat pane in this workspace's folder, not yet in `chat_tree`.
    pub(crate) fn add_chat(&mut self, saved: Option<session::SavedChat>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let kind = saved.as_ref().and_then(|saved| saved.pane_kind.clone()).unwrap_or(PaneKind::Agent);
        self.add_pane(saved, kind, window, cx)
    }

    fn add_pane(&mut self, saved: Option<session::SavedChat>, kind: PaneKind, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let id = self.next_chat;
        self.next_chat += 1;
        let host = cx.entity().downgrade();
        let saved_pane = saved.as_ref().and_then(|saved| saved.pane_kind.clone().map(|kind| (kind, saved.pane_tools.clone())));
        let (mut path, mut place, machine) = (self.workspace.clone(), self.place.clone(), self.remote_host.clone());
        // A chat that moved to its own checkout comes back there.
        if let Some(folder) = saved.as_ref().and_then(|c| c.folder.clone()) {
            if folder != path && machine.is_none() && folder.is_dir() {
                place = shell::workspace_label(&folder, None);
                path = folder;
            }
        }
        let chat = cx.new(|cx| {
            let defer_agent = saved.is_some();
            let mut g = Gx::new_restored_pane(path, machine, saved, kind, defer_agent, window, cx);
            g.chat_only = true;
            g.shown = false;
            g.host = Some(host);
            g.place = place;
            g
        });
        if let Some((kind, tools)) = saved_pane {
            chat.update(cx, |pane, cx| pane.initialize_workspace_pane(kind, tools, cx));
        }
        cx.subscribe_in(&chat, window, move |this, _, ev: &shell::ShellEvent, window, cx| {
            match ev {
                shell::ShellEvent::ClosePane => {
                    this.close_chat(id, window, cx);
                }
                shell::ShellEvent::OpenPane(kind) => this.open_workspace_pane(kind.clone(), window, cx),
                shell::ShellEvent::TogglePane(kind) => this.toggle_workspace_pane(kind.clone(), window, cx),
                shell::ShellEvent::OpenSearchHit(hit) => this.open_search_hit_pane(hit.clone(), window, cx),
                shell::ShellEvent::Split(axis) => this.split_workspace_pane(id, *axis, window, cx),
                shell::ShellEvent::ToggleZoom => {
                    this.expanded_chat = if this.expanded_chat == Some(id) { None } else { Some(id) };
                    this.chat_focus = id;
                    cx.notify();
                }
                shell::ShellEvent::LeftFolder => cx.emit(shell::ShellEvent::LeftFolder),
                shell::ShellEvent::ToggleSwitcher => cx.emit(shell::ShellEvent::ToggleSwitcher),
                shell::ShellEvent::ToggleSwitcherAt(bounds) => cx.emit(shell::ShellEvent::ToggleSwitcherAt(*bounds)),
                shell::ShellEvent::ToggleInbox => cx.emit(shell::ShellEvent::ToggleInbox),
                shell::ShellEvent::PinsChanged => cx.emit(shell::ShellEvent::PinsChanged),
                shell::ShellEvent::TopbarIconsChanged => cx.emit(shell::ShellEvent::TopbarIconsChanged),
                shell::ShellEvent::TextSizeChanged(zoom) => cx.emit(shell::ShellEvent::TextSizeChanged(*zoom)),
                shell::ShellEvent::ThemeChanged(a, p) => cx.emit(shell::ShellEvent::ThemeChanged(*a, *p)),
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
        let mut last_settings = chat.read(cx).settings;
        cx.observe(&chat, move |this, chat, cx| {
            let label = chat.read(cx).floating_chat_label();
            let settings = chat.read(cx).settings;
            if settings != last_settings {
                last_settings = settings;
                cx.notify();
            }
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
        let floating = self.floating_chats.iter().any(|f| f.id == id);
        if !self.chat_tree.contains(id) && !floating {
            return;
        }
        let ready = match self.split_chats.iter().find(|(pane_id, _)| *pane_id == id) {
            Some((_, pane)) => pane.update(cx, |pane, cx| {
                let ready = pane.save_before_workspace_change();
                if !ready { cx.notify(); }
                ready
            }),
            // The workspace's own conversation.
            None => self.save_before_workspace_change(),
        };
        if !ready { cx.notify(); return; }
        self.expanded_chat = None;
        self.floating_chats.retain(|f| f.id != id);
        self.chat_tree = self.chat_tree.clone().remove(id).unwrap_or(shell::Node::Leaf(EMPTY_CHAT));
        if id == 0 {
            self.agent_parked = true;
            self.browser.hide();
            self.browser.release_focus();
        }
        if let Some(index) = self.split_chats.iter().position(|(chat_id, _)| *chat_id == id) {
            let chat = self.split_chats[index].1.clone();
            let utility = chat.read(cx).pane_kind != PaneKind::Agent;
            chat.update(cx, |chat, _| {
                chat.hide_chat_view();
                if !utility { chat.agent_parked = true; }
                // Only conversations stay behind for the Inbox. Other panes
                // end with their window: their shells, pages and editors.
                if utility { chat.end_workspace_pane(); }
            });
            if utility { self.split_chats.remove(index); }
        }
        self.chat_drag = None;
        if self.chat_focus == id || self.chat_tree == shell::Node::Leaf(EMPTY_CHAT) {
            let mut remaining = Vec::new();
            self.chat_tree.leaves(&mut remaining);
            let next = remaining.into_iter().find(|id| *id != EMPTY_CHAT)
                .or_else(|| self.floating_chats.iter().find(|f| !f.minimized).map(|f| f.id));
            let next = next.unwrap_or_else(|| {
                if id != 0 {
                    self.agent_parked = false;
                    self.chat_tree = shell::Node::Leaf(0);
                    return 0;
                }
                let fresh = self.add_chat(None, window, cx);
                self.chat_tree = shell::Node::Leaf(fresh);
                fresh
            });
            self.chat_focus = next;
            let focus = self.split_chats.iter().find(|(pane_id, _)| *pane_id == next)
                .map(|(_, pane)| pane.read(cx).focus.clone()).unwrap_or_else(|| self.focus.clone());
            window.focus(&focus);
        }
        cx.notify();
    }

    /// Nothing but an editor with no file open on screen, and the workspace's
    /// own conversation closed: give that conversation the editor's empty
    /// page, so the window never shows an empty state. Returns the editor's
    /// id and the whole space it had.
    pub(crate) fn agent_stand_in(&mut self, leaves: &mut Vec<(u64, shell::Rect)>, z: f32, cx: &mut Context<Self>) -> Option<(u64, shell::Rect)> {
        let agent_on_screen = leaves.iter().any(|(id, _)| *id == 0)
            || self.floating_chats.iter().any(|f| f.id == 0 && !f.minimized);
        let empty_editor = |pane: &Gx| pane.pane_kind == PaneKind::Editor && pane.bench.doc.is_none() && pane.active_tool_tab().is_none();
        let found = (!agent_on_screen).then(|| leaves.iter().enumerate().find_map(|(ix, (id, r))| {
            let (_, pane) = self.split_chats.iter().find(|(pane_id, _)| pane_id == id)?;
            let pane = pane.read(cx);
            empty_editor(pane).then(|| (ix, *id, *r, pane.bench.open.then(|| pane.docks.left_w.unwrap_or(260.))))
        })).flatten();
        let Some((ix, editor, whole, list)) = found else {
            // It goes back to the Inbox once a file takes its place.
            if std::mem::take(&mut self.agent_standing_in) && !self.chat_tree.contains(0) {
                self.agent_parked = true;
            }
            return None;
        };
        self.agent_standing_in = true;
        self.agent_parked = false;
        let list_w = list.map(|w| (w * z).clamp(180. * z, (whole.w * 0.5).max(180. * z))).unwrap_or(0.);
        if list_w > 0. {
            leaves[ix].1.w = list_w;
        } else {
            leaves.remove(ix);
        }
        leaves.push((0, shell::Rect { x: whole.x + list_w, w: whole.w - list_w, ..whole }));
        Some((editor, whole))
    }

    /// Show the same live conversation, restoring its pane if it was closed.
    pub(crate) fn show_chat(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if id == 0 {
            self.agent_parked = false;
        } else if let Some((_, chat)) = self.split_chats.iter().find(|(chat_id, _)| *chat_id == id) {
            chat.update(cx, |chat, _| chat.agent_parked = false);
        }
        if self.expanded_chat.is_some_and(|expanded| expanded != id) {
            self.expanded_chat = None;
        }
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

    /// A closed utility pane: end its shells and put its pages away.
    fn end_workspace_pane(&mut self) {
        self.close_all_terminals();
        self.close_browser();
        self.close_ext_panels();
    }

    pub(crate) fn hide_chat_view(&mut self) {
        self.shown = false;
        self.browser.hide();
        self.browser.release_focus();
        self.ext_panels.hide();
        self.ext_panels.release_focus();
    }

    pub(crate) fn has_busy_chat(&self, cx: &App) -> bool {
        self.busy() || self.split_chats.iter().any(|(_, chat)| chat.read(cx).busy())
    }

    /// The clock, magnifier and plus beside the traffic lights, centred on
    /// them (they don't scale with text size, so neither does this spot).
    pub(crate) fn render_chat_tools(&self, history_on: bool, lights: bool, hide_icons: bool, cx: &mut Context<Self>) -> AnyElement {
        let z = self.zoom;
        // Fullscreen hides the lights, so the buttons take their place.
        let lights = lights && !self.fullscreen;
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
            .child(self.topbar_icon("history", "icons/clock.svg", history_on || self.inbox_shown, self.inbox_count > 0).on_click(cx.listener(|this, _, _, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                if !this.inbox_shown {
                    if !this.on_focused_chat(cx, |g, _| g.toggle_sidebar()) {
                        this.toggle_sidebar();
                    }
                }
                cx.notify();
            })))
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
    pub(crate) fn chat_pane_at(&self, position: gpui::Point<gpui::Pixels>, source: u64) -> Option<(u64, PaneDrop)> {
        let x = f32::from(position.x) - f32::from(self.pane.origin.x);
        let y = f32::from(position.y) - f32::from(self.pane.origin.y);
        self.chat_pane_rects
            .iter()
            .find(|(id, r)| *id != source && x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
            .map(|(id, r)| (*id, pane_drop_at(*r, x, y)))
    }

    /// Show the resulting pane bounds and a compact preview under the pointer.
    pub(crate) fn render_chat_pane_drag(&self, cx: &App) -> Option<AnyElement> {
        let drag = self.chat_pane_drag.as_ref().filter(|drag| drag.active)?;
        let mut overlay = div().absolute().inset_0();
        if let Some((target, placement)) = drag.target {
            if let Some((_, r)) = self.chat_pane_rects.iter().find(|(id, _)| *id == target) {
                overlay = overlay.child(div().absolute().left(gpui::px(r.x)).top(gpui::px(r.y))
                    .w(gpui::px(r.w)).h(gpui::px(r.h)).bg(rgba(0x00000024)));
                let bounds = self.chat_pane_rects.iter().fold(None, |bounds: Option<shell::Rect>, (_, r)| {
                    Some(match bounds {
                        None => *r,
                        Some(b) => { let x = b.x.min(r.x); let y = b.y.min(r.y);
                            shell::Rect { x, y, w: (b.x + b.w).max(r.x + r.w) - x, h: (b.y + b.h).max(r.y + r.h) - y } }
                    })
                });
                if let Some(bounds) = bounds {
                    let mut panes = Vec::new();
                    pane_drop_tree(&self.chat_tree, drag.id, target, placement)
                        .layout(bounds, &mut Vec::new(), &mut panes, &mut Vec::new());
                    if let Some((_, area)) = panes.into_iter().find(|(id, _)| *id == drag.id) {
                        let inset = (8. * self.zoom).min(area.w / 4.).min(area.h / 4.);
                        overlay = overlay.child(div().absolute().left(gpui::px(area.x + inset)).top(gpui::px(area.y + inset))
                            .w(gpui::px((area.w - inset * 2.).max(0.))).h(gpui::px((area.h - inset * 2.).max(0.)))
                            .rounded_lg().border_1().border_color(rgba(0xffffffcc)).bg(rgba(0xffffff88)));
                    }
                }
            }
        }
        let (title, agent, excerpt) = if drag.id == 0 {
            let (title, agent) = self.floating_chat_label();
            (title, agent, self.conv.turns.last().map(|turn| turn.prompt.clone()))
        } else {
            self.split_chats.iter().find(|(id, _)| *id == drag.id)
                .map(|(_, chat)| { let chat = chat.read(cx); let (title, agent) = chat.floating_chat_label();
                    (title, agent, chat.conv.turns.last().map(|turn| turn.prompt.clone())) })
                .unwrap_or_else(|| ("Conversation".into(), "Agent".into(), None))
        };
        let x = (f32::from(drag.position.x - self.pane.origin.x) + 14. * self.zoom)
            .clamp(0., (f32::from(self.pane.size.width) - 158. * self.zoom).max(0.));
        let y = (f32::from(drag.position.y - self.pane.origin.y) + 14. * self.zoom)
            .clamp(0., (f32::from(self.pane.size.height) - 100. * self.zoom).max(0.));
        overlay = overlay.child(div().absolute().left(gpui::px(x)).top(gpui::px(y))
            .w(px(158.)).h(px(100.)).overflow_hidden().rounded_lg().border_1().border_color(rgba(0x00000024))
            .bg(rgb(0xffffff)).shadow(crate::ui::floating_shadow()).flex().flex_col()
            .child(div().h(px(23.)).px_2().flex().items_center().border_b_1().border_color(rgba(0x00000010))
                .text_size(px(9.)).text_color(rgb(MUTED)).child(agent))
            .child(div().px_3().pt_2().text_size(px(10.)).text_color(rgb(INK)).overflow_hidden().child(title))
            .when_some(excerpt, |d, excerpt| d.child(div().px_3().pt_1().text_size(px(8.)).text_color(rgb(MUTED))
                .overflow_hidden().child(excerpt))));
        Some(overlay.into_any_element())
    }
}
