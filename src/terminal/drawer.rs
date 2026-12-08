//! The terminal drawer in a conversation: tabs, keys, paste and focus.

use super::*;

impl Gx {
    /// ⌃`: open the drawer, focus it, or close it when it already has focus.
    pub fn toggle_terminal(&mut self) {
        if !self.tool_visible(crate::docks::Tool::Terminal) {
            self.open_terminal();
        } else if self.term.focused {
            self.close_tool(crate::docks::Tool::Terminal);
        } else {
            self.term.focused = true;
        }
    }

    pub fn open_terminal(&mut self) {
        self.make_room(crate::docks::Tool::Terminal);
        self.term.open = true;
        self.term.focused = true;
        if self.term.tabs.is_empty() {
            self.new_terminal_tab();
        }
    }

    pub fn new_terminal_tab(&mut self) {
        self.open_terminal_tab(rand::random(), None);
    }

    /// Split the pane in front, starting a shell beside (or below) it.
    pub fn split_terminal(&mut self, axis: crate::shell::Axis) {
        if self.term.tabs.is_empty() {
            self.open_terminal();
            return;
        }
        self.make_room(crate::docks::Tool::Terminal);
        self.open_terminal_tab(rand::random(), Some(axis));
    }

    /// A shell kept in the terminal host as `keep`: a new shell, or the one
    /// already running there under that id. A tab of its own, or with
    /// `split`, a pane beside the one in front.
    pub(super) fn open_terminal_tab(&mut self, keep: u64, split: Option<crate::shell::Axis>) {
        self.term.next_id += 1;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let session = match &self.remote_host {
            Some(host) => Session::spawn_remote(self.term.next_id, (cols, rows), host.shell_only(), Some(&self.workspace), None, Some(keep)),
            None => Session::spawn(self.term.next_id, &self.workspace, cols, rows, None, Some(keep)),
        };
        match session {
            Ok(s) => {
                self.term.add(s, split);
                self.term.error = None;
            }
            Err(e) => self.term.error = Some(e),
        }
        self.term.open = true;
        self.term.focused = true;
    }

    /// The terminal host's ids for this workspace's shells, which of those
    /// is in front, and how each tab's panes split (leaves index the ids).
    pub(crate) fn kept_terminals(&self) -> (Vec<u64>, usize, Vec<crate::session::SavedNode>) {
        let kept: Vec<(u64, u64)> = self.term.tabs.iter().filter(|s| !s.exited).filter_map(|s| s.keep.map(|k| (s.id, k))).collect();
        let front = self.term.active_id().and_then(|a| kept.iter().position(|(id, _)| *id == a)).unwrap_or(0);
        let index = |id: u64| kept.iter().position(|(t, _)| *t == id);
        let layouts = self.term.groups.iter().filter_map(|g| crate::session::SavedNode::from_node(&g.tree, &index)).collect();
        (kept.into_iter().map(|(_, k)| k).collect(), front, layouts)
    }

    /// Connect back to shells from the last launch, `front` in front, split
    /// as `layouts` says. One that's gone starts afresh in the same folder.
    pub(crate) fn reopen_terminals(&mut self, ids: &[u64], front: usize, layouts: &[crate::session::SavedNode]) {
        let first = self.term.tabs.len();
        for id in ids {
            self.open_terminal_tab(*id, None);
        }
        let opened: Vec<u64> = self.term.tabs[first..].iter().map(|s| s.id).collect();
        if !layouts.is_empty() && opened.len() == ids.len() {
            let id_of = |i: usize| opened.get(i).copied();
            let mut groups: Vec<Group> = layouts
                .iter()
                .filter_map(|l| l.to_node(&id_of))
                .map(|tree| {
                    let mut l = Vec::new();
                    tree.leaves(&mut l);
                    Group { focus: l[0], tree }
                })
                .collect();
            // Shells the layouts don't place get tabs of their own.
            for id in &opened {
                if !groups.iter().any(|g| g.tree.contains(*id)) {
                    groups.push(Group { tree: crate::shell::Node::Leaf(*id), focus: *id });
                }
            }
            self.term.groups.retain(|g| !opened.iter().any(|id| g.tree.contains(*id)));
            self.term.groups.extend(groups);
        }
        if let Some(id) = opened.get(front).or(opened.first()) {
            self.term.focus_session(*id);
        }
    }

    pub(crate) fn connect_remote(&mut self, host: crate::remote::Host) -> Result<(), String> {
        let tabs = &self.term.tabs;
        let previous = tabs.iter().position(|session| session.remote.as_ref() == Some(&host) && session.exited);
        let running = tabs.iter().position(|session| session.remote.as_ref() == Some(&host) && !session.exited);
        if let Some(index) = running.filter(|_| host.local_ports().next().is_some()) {
            self.term.active = index;
        } else {
            self.term.next_id += 1;
            let size = tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
            let folder = self.remote_host.as_ref().filter(|current| current.target() == host.target()).map(|_| self.workspace.as_path());
            let session = Session::spawn_remote(self.term.next_id, size, host, folder, None, Some(rand::random()))?;
            if let Some(index) = previous {
                self.term.replace_at(index, session);
                self.term.active = index;
            } else {
                self.term.add(session, None);
            }
        }
        self.make_room(crate::docks::Tool::Terminal);
        self.term.error = None;
        self.term.open = true;
        self.term.focused = true;
        Ok(())
    }

    pub(crate) fn active_remote_shell(&self) -> Option<crate::remote::Host> {
        self.term.tabs.get(self.term.active)?.remote.as_ref().map(crate::remote::Host::shell_only)
    }

    pub(crate) fn forwarded_ports(&self) -> impl Iterator<Item = u16> + '_ {
        self.term.tabs.get(self.term.active).filter(|s| !s.exited)
            .and_then(|s| s.remote.as_ref()).into_iter().flat_map(crate::remote::Host::local_ports)
    }

    /// End every shell, as when the pane holding them closes.
    pub(crate) fn close_all_terminals(&mut self) {
        while !self.term.tabs.is_empty() {
            self.close_terminal_tab(self.term.tabs.len() - 1);
        }
    }

    pub(super) fn close_terminal_tab(&mut self, i: usize) {
        self.term.remove_at(i);
        if self.term.tabs.is_empty() {
            self.term.open = false;
            self.term.focused = false;
            self.term.active = 0;
            self.dismiss_tool_tab(crate::docks::Tool::Terminal);
        } else {
            self.term.active = self.term.active.min(self.term.tabs.len() - 1);
        }
    }

    /// Called every frame from `tick`.
    /// A drag-select is held past the edge, scrolling the terminal.
    pub fn terminal_hot(&self) -> bool {
        self.window_active && self.term.tabs.iter().any(|s| s.selection_pointer.is_some())
    }

    pub fn tick_terminal(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        let selecting = self.term.active_id().filter(|_| self.window_active && (self.term.open || self.floating_terminal_focused()));
        for s in &mut self.term.tabs {
            changed |= s.drain();
            if let Some(pos) = s.selection_pointer {
                if selecting == Some(s.id) {
                    let line_h = s.logical_cell.1;
                    let y = f32::from(pos.y - s.origin.get().y);
                    let rows = s.size.1 as f32;
                    if let Some(lines) = selection_edge_scroll(y / line_h, rows) {
                        changed |= s.scroll_viewport(lines);
                        changed |= s.extend_selection(pos);
                    }
                } else {
                    changed |= s.finish_selection();
                }
            }
        }
        if let Some(text) = session::CLIPBOARD_OUT.with(|c| c.take()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        changed |= self.service_runs();
        self.report_terminal_focus();
        let before = self.term.tabs.len();
        let mut i = 0;
        while i < self.term.tabs.len() {
            if self.term.tabs[i].exited && self.term.tabs[i].command.is_none() && self.term.tabs[i].remote.is_none() {
                self.close_terminal_tab(i);
            } else {
                i += 1;
            }
        }
        if changed || before != self.term.tabs.len() {
            cx.notify();
        }
    }

    /// Tell programs that asked (vim, tmux, TUIs) when the terminal gains or loses the keyboard.
    pub(super) fn report_terminal_focus(&mut self) {
        let want = self.terminal_has_focus() && self.has_focus && self.window_active;
        let active = self.term.active;
        for (i, s) in self.term.tabs.iter_mut().enumerate() {
            let f = want && i == active;
            if s.focus_in == Some(f) {
                continue;
            }
            let first = s.focus_in.is_none();
            s.focus_in = Some(f);
            if (!first || !f) && s.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
                s.write(if f { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
            }
        }
    }

    /// Root key handler: while the terminal has focus, keys go to the shell.
    pub fn terminal_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal_has_focus() {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let macos = cfg!(target_os = "macos");
        if (macos && m.platform) || (!macos && m.control && m.shift && !m.alt) {
            match ks.key.as_str() {
                "c" if !macos || !m.shift => {
                    let text = self.term.current().and_then(|s| s.term.lock().selection_to_string());
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.paste_into_terminal(&text);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                "l" => {
                    if self.terminal_selection_to_chat() {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                "t" => {
                    self.new_terminal_tab();
                    cx.stop_propagation();
                    cx.notify();
                }
                // ⌘D splits right, ⇧⌘D down (Ctrl+Shift+D / Ctrl+Shift+E elsewhere).
                "d" | "e" if macos == (ks.key == "d") || !macos => {
                    let down = if macos { m.shift } else { ks.key == "e" };
                    self.split_terminal(if down { crate::shell::Axis::Column } else { crate::shell::Axis::Row });
                    cx.stop_propagation();
                    cx.notify();
                }
                // ⌘[ / ⌘]: the previous or next pane.
                "[" | "]" => {
                    self.term.cycle_pane(ks.key == "[");
                    cx.stop_propagation();
                    cx.notify();
                }
                "left" | "right" | "backspace" if macos => {
                    let bytes: &'static [u8] = match ks.key.as_str() {
                        "left" => b"\x01",
                        "right" => b"\x05",
                        _ => b"\x15",
                    };
                    self.send_to_terminal(bytes);
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        if m.platform { return; }
        let mode = self.term.current().map(|s| *s.term.lock().mode()).unwrap_or_default();
        if let Some(bytes) = key_bytes(ks, mode.contains(TermMode::APP_CURSOR), mode.contains(TermMode::DISAMBIGUATE_ESC_CODES)) {
            self.send_to_terminal(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Text from the platform input handler (typing, IME commits). True if
    /// the terminal took it.
    pub fn terminal_insert_text(&mut self, text: &str) -> bool {
        if !self.terminal_has_focus() {
            return false;
        }
        if !text.is_empty() {
            self.send_to_terminal(text.as_bytes().to_vec());
        }
        true
    }

    pub fn terminal_has_focus(&self) -> bool {
        self.term.focused && (self.tool_visible(crate::docks::Tool::Terminal) || self.floating_terminal_focused())
    }

    pub(super) fn send_to_terminal(&mut self, bytes: impl Into<Cow<'static, [u8]>>) {
        if let Some(s) = self.term.tabs.get_mut(self.term.active) {
            s.scroll_fraction = 0.;
            s.selection_pointer = None;
            s.sel_last = None;
            {
                let mut t = s.term.lock();
                t.scroll_display(Scroll::Bottom);
                t.selection = None;
            }
            s.write(bytes);
        }
    }

    pub(super) fn paste_into_terminal(&mut self, text: &str) {
        let bracketed = self.term.current().is_some_and(|s| s.term.lock().mode().contains(TermMode::BRACKETED_PASTE));
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let out = if bracketed { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")) } else { text };
        self.send_to_terminal(out.into_bytes());
    }
}
