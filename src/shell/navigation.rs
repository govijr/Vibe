//! A window-local trail through workspaces and their main tabs.
use super::*;
use crate::workbench::NavigationTab;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Location {
    view: u64,
    workspace: PathBuf,
    tab: NavigationTab,
}

#[derive(Default)]
pub(super) struct History {
    pub(super) entries: Vec<Location>,
    pub(super) current: usize,
    restoring: bool,
}

impl History {
    fn record(&mut self, location: Location) {
        if self.restoring || self.entries.get(self.current) == Some(&location) { return; }
        if !self.entries.is_empty() { self.entries.truncate(self.current + 1); }
        self.entries.push(location);
        if self.entries.len() > 200 { self.entries.remove(0); }
        self.current = self.entries.len() - 1;
    }
}

impl Shell {
    pub(super) fn record_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.view(self.focused) else { return };
        let gx = view.gx.read(cx);
        let Some(tab) = gx.navigation_tab() else { return };
        let location = Location { view: view.id, workspace: gx.workspace.clone(), tab };
        let before = (self.navigation.entries.len(), self.navigation.current);
        self.navigation.record(location);
        if before != (self.navigation.entries.len(), self.navigation.current) { cx.notify(); }
    }

    pub(super) fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.record_navigation(cx);
        let mut index = self.navigation.current;
        loop {
            index = if back { match index.checked_sub(1) { Some(i) => i, None => return } }
                else if index + 1 < self.navigation.entries.len() { index + 1 } else { return };
            let location = self.navigation.entries[index].clone();
            let Some(view) = self.view(location.view) else { continue };
            if view.gx.read(cx).workspace != location.workspace { continue; }
            let gx = view.gx.clone();
            self.navigation.restoring = true;
            let restored = gx.update(cx, |gx, cx| gx.restore_navigation_tab(&location.tab, cx));
            if restored {
                self.show(location.view, window, cx);
                self.navigation.current = index;
            }
            self.navigation.restoring = false;
            if restored { cx.notify(); return; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn location(view: u64) -> Location {
        Location { view, workspace: PathBuf::from("/project"), tab: NavigationTab::Agent }
    }
    #[test]
    fn recording_deduplicates_and_discards_forward_history() {
        let mut h = History::default();
        h.record(location(1)); h.record(location(1)); h.record(location(2)); h.record(location(3));
        assert_eq!(h.entries.len(), 3);
        h.current = 0;
        h.record(location(4));
        assert_eq!(h.entries, vec![location(1), location(4)]);
        h.restoring = true;
        h.record(location(5));
        assert_eq!(h.entries.len(), 2);
    }
}
