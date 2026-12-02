//! Saving the window's workspaces and reopening them.

use super::*;

impl Shell {
    /// Reopen the saved workspaces. False if none of them could come back.
    pub(super) fn restore(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut ids: Vec<Option<u64>> = Vec::new();
        for v in &saved.views {
            let machine = match v.machine.as_deref().map(crate::remote::Host::parse) {
                None => None,
                Some(Ok(host)) => Some(host),
                Some(Err(_)) => {
                    ids.push(None);
                    continue;
                }
            };
            // A local folder that's gone (a removed task, say) stays closed.
            if machine.is_none() && (!v.path.is_dir() || v.path == Path::new("/")) {
                ids.push(None);
                continue;
            }
            let path = if machine.is_none() { v.path.canonicalize().unwrap_or(v.path.clone()) } else { v.path.clone() };
            ids.push(Some(self.open_saved_view(path, machine, Some(v), window, cx)));
        }
        let Some(first) = ids.iter().flatten().next().copied() else { return false };
        let id_of = |i: usize| ids.get(i).copied().flatten();
        let mut layout = saved.layout.as_ref().and_then(|l| l.to_node(&id_of)).unwrap_or(Node::Leaf(first));
        let focused = id_of(saved.focused).filter(|id| layout.contains(*id)).unwrap_or_else(|| {
            let mut leaves = Vec::new();
            layout.leaves(&mut leaves);
            leaves[0]
        });
        if !layout.contains(focused) {
            layout = Node::Leaf(focused);
        }
        self.layout = layout;
        self.zoomed = saved.zoomed && self.shown_ids().len() > 1;
        self.recent = saved.recent.iter().filter_map(|i| id_of(*i)).collect();
        for v in &self.views {
            if !self.recent.contains(&v.id) {
                self.recent.push(v.id);
            }
        }
        let shown = self.shown_ids();
        for v in self.views.iter().filter(|v| !shown.contains(&v.id)) {
            v.gx.update(cx, |gx, _| gx.shown = false);
        }
        self.set_focus(focused, window, cx);
        true
    }

    /// The window's workspaces as they are now.
    pub(super) fn snapshot(&self, cx: &gpui::App) -> Saved {
        // Views still asking for a folder have nothing to reopen.
        let kept: Vec<&View> = self.views.iter().filter(|v| !matches!(v.gx.read(cx).conv.status, Status::NeedsFolder)).collect();
        let index = |id: u64| kept.iter().position(|v| v.id == id);
        Saved {
            views: kept.iter().map(|v| v.gx.read(cx).saved_view(cx)).collect(),
            layout: SavedNode::from_node(&self.layout, &index),
            focused: index(self.focused).unwrap_or(0),
            zoomed: self.zoomed,
            recent: self.recent.iter().filter_map(|id| index(*id)).collect(),
        }
    }

    /// Write the workspaces when they've changed: checked every couple of
    /// seconds, and once more as gx quits.
    pub(super) fn start_saving(&mut self, cx: &mut Context<Self>) {
        self.last_saved = Saved::load().map(|s| s.to_json()).unwrap_or_default();
        self._save_loop = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            if this.update(cx, |this, cx| this.save(cx)).is_err() {
                break;
            }
        }));
        self._saver.push(cx.on_app_quit(|this, cx| {
            this.save(cx);
            async {}
        }));
        // Closing the window (⌘W) also saves, and its shells stay for next launch.
        self._saver.push(cx.on_release(|this, cx| {
            crate::pty_host::quitting();
            this.save(cx);
        }));
    }

    pub(super) fn save(&mut self, cx: &gpui::App) {
        if !self.persist {
            return;
        }
        let json = self.snapshot(cx).to_json();
        if json != self.last_saved {
            Saved::write(&json);
            self.last_saved = json;
        }
    }
}
