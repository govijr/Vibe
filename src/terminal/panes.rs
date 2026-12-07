//! The drawer's tabs and split panes.

use super::*;

/// Translate a divider path from the visible tree back to the full tree.
/// Detached leaves are removed only for layout, so its paths can be shorter.
pub(super) fn visible_divider_path(tree: &crate::shell::Node, hidden: &[u64], path: &[bool]) -> Option<Vec<bool>> {
    fn visible(node: &crate::shell::Node, hidden: &[u64]) -> bool {
        let mut leaves = Vec::new();
        node.leaves(&mut leaves);
        leaves.iter().any(|id| !hidden.contains(id))
    }
    let mut node = tree;
    let mut rest = path;
    let mut original = Vec::new();
    loop {
        let crate::shell::Node::Split { a, b, .. } = node else { return None };
        match (visible(a, hidden), visible(b, hidden)) {
            (true, true) => match rest.split_first() {
                None => return Some(original),
                Some((right, tail)) => { original.push(*right); node = if *right { b } else { a }; rest = tail; }
            },
            (true, false) => { original.push(false); node = a; }
            (false, true) => { original.push(true); node = b; }
            (false, false) => return None,
        }
    }
}

impl Terminal {
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(super) fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|s| s.id == id)
    }

    pub(super) fn by_id_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.tabs.iter_mut().find(|s| s.id == id)
    }

    pub(super) fn group_of(&self, id: u64) -> Option<usize> {
        self.groups.iter().position(|g| g.tree.contains(id))
    }

    pub(super) fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|s| s.id)
    }

    /// Give pane `id` the keyboard (and its tab the front).
    pub(super) fn focus_session(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.active = i;
        }
        if self.floating.iter().any(|pane| pane.id == id) { return; }
        self.dock_front = Some(id);
        if let Some(g) = self.group_of(id) {
            self.groups[g].focus = id;
        }
    }

    /// Focusing a floating shell must not switch the terminal tab behind it.
    pub(super) fn focus_floating_session(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) { self.active = i; }
    }

    /// Add a shell: as a new tab, or with `split` beside the pane in front.
    pub(super) fn add(&mut self, s: Session, split: Option<crate::shell::Axis>) {
        let id = s.id;
        let beside = self.active_id().and_then(|a| self.group_of(a).map(|g| (a, g)));
        self.tabs.push(s);
        match (split, beside) {
            (Some(axis), Some((at, g))) => self.groups[g].tree.split_evenly(at, axis, id),
            _ => self.groups.push(Group { tree: crate::shell::Node::Leaf(id), focus: id }),
        }
        self.focus_session(id);
    }

    /// A new shell in place of tab `i` (a closed SSH session reconnecting).
    pub(super) fn replace_at(&mut self, i: usize, s: Session) {
        let (old, new) = (self.tabs[i].id, s.id);
        self.tabs[i] = s;
        for g in &mut self.groups {
            g.tree.replace(old, new);
            if g.focus == old {
                g.focus = new;
            }
        }
    }

    /// Take tab `i` away; its pane's room goes to its neighbour, which gets the keyboard.
    pub(super) fn remove_at(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let id = self.tabs[i].id;
        self.floating.retain(|pane| pane.id != id);
        if self.floating_drag.as_ref().is_some_and(|(dragged, _, _)| *dragged == id) {
            self.floating_drag = None;
        }
        let was_active = i == self.active;
        self.tabs.remove(i);
        if i < self.active {
            self.active -= 1;
        }
        let mut next = None;
        self.groups.retain_mut(|g| {
            if !g.tree.contains(id) {
                return true;
            }
            match g.tree.clone().remove(id) {
                Some(t) => {
                    g.tree = t;
                    if g.focus == id {
                        let mut l = Vec::new();
                        g.tree.leaves(&mut l);
                        g.focus = l[0];
                    }
                    next = Some(g.focus);
                    true
                }
                None => false,
            }
        });
        if self.tabs.is_empty() {
            self.active = 0;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            if let Some(n) = next.filter(|_| was_active).and_then(|n| self.index_of(n)) {
                self.active = n;
            }
        }
    }

    /// The panes of the tab in front.
    pub(super) fn front_group(&self) -> Option<&Group> {
        self.front_group_index().map(|g| &self.groups[g])
    }

    pub(super) fn front_group_index(&self) -> Option<usize> {
        let active = self.active_id()?;
        let id = if self.floating.iter().any(|pane| pane.id == active) { self.dock_front.unwrap_or(active) } else { active };
        let has_visible = |g: &Group| {
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            leaves.iter().any(|id| !self.floating.iter().any(|pane| pane.id == *id))
        };
        self.group_of(id).filter(|&i| has_visible(&self.groups[i]))
            .or_else(|| self.groups.iter().position(has_visible))
    }

    /// Move the keyboard to the next (or previous) pane in the tab.
    pub(super) fn cycle_pane(&mut self, back: bool) {
        let Some(g) = self.front_group() else { return };
        let mut l = Vec::new();
        g.tree.leaves(&mut l);
        let Some(at) = self.active_id().and_then(|a| l.iter().position(|x| *x == a)) else { return };
        let n = l.len();
        let next = l[if back { (at + n - 1) % n } else { (at + 1) % n }];
        self.focus_session(next);
    }

    pub(super) fn current(&mut self) -> Option<&mut Session> {
        self.tabs.get_mut(self.active)
    }

    pub(super) fn by_id(&self, id: u64) -> Option<&Session> {
        self.tabs.iter().find(|s| s.id == id)
    }

    /// The tab a tool call names by `tab` id, else the one in front.
    pub(super) fn pick(&self, args: &Value) -> Result<&Session, String> {
        let session = match args.get("tab").and_then(Value::as_u64) {
            Some(id) => self.by_id(id).ok_or_else(|| format!("No terminal tab {id}. Call terminal_list to see them.")),
            None => self.tabs.get(self.active).ok_or_else(|| "No terminal is open.".to_string()),
        }?;
        if session.remote.is_some() {
            return Err("Select a local terminal tab to use this tool.".into());
        }
        Ok(session)
    }
}
