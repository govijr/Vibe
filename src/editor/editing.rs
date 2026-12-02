//! Editing: inserting, deleting, undo and the mouse.

use super::*;

impl Editor {
    pub(super) fn snapshot(&mut self, kind: EditKind) {
        self.at_wrap_end = false;
        // Runs of typing (or of deleting) undo as one step.
        if self.last_kind != Some(kind) || kind == EditKind::Other {
            self.undo.push(Snapshot { text: self.text.clone(), sel: self.sel.clone() });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_kind = Some(kind);
    }

    pub(super) fn splice(&mut self, range: Range<usize>, new: &str) {
        self.text.replace_range(range.clone(), new);
        let at = range.start + new.len();
        self.sel = at..at;
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
    }

    pub fn insert(&mut self, new: &str) {
        let kind = if new.chars().count() == 1 && !new.contains(char::is_whitespace) {
            EditKind::Type
        } else {
            EditKind::Other
        };
        self.snapshot(kind);
        let range = self.marked.clone().unwrap_or(self.sel.clone());
        self.splice(range, new);
    }

    /// Replace the whole text and selection as one undoable step (a code command).
    pub fn apply(&mut self, text: String, sel: Range<usize>) {
        self.snapshot(EditKind::Other);
        self.last_kind = None;
        self.text = text;
        self.sel = sel.start.min(self.text.len())..sel.end.min(self.text.len());
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
    }

    pub fn backspace(&mut self, unit: Unit) {
        if self.sel.is_empty() {
            let c = self.cursor();
            let start = match unit {
                Unit::Char => self.prev_char(c),
                Unit::Word => self.prev_word(c),
                Unit::Line => {
                    let edge = self.visual_line_edge(false);
                    if edge == c { self.prev_char(c) } else { edge }
                }
            };
            self.sel = start..c;
        }
        if self.sel.is_empty() {
            return;
        }
        self.snapshot(EditKind::Delete);
        self.splice(self.sel.clone(), "");
    }

    pub fn delete(&mut self, unit: Unit) {
        if self.sel.is_empty() {
            let c = self.cursor();
            let end = match unit {
                Unit::Char => self.next_char(c),
                Unit::Word => self.next_word(c),
                Unit::Line => self.visual_line_edge(true).max(self.next_char(c).min(self.text.len())),
            };
            self.sel = c..end;
        }
        if self.sel.is_empty() {
            return;
        }
        self.snapshot(EditKind::Delete);
        self.splice(self.sel.clone(), "");
    }

    pub fn cut(&mut self) -> Option<String> {
        let text = self.selected_text()?.to_string();
        self.snapshot(EditKind::Other);
        self.splice(self.sel.clone(), "");
        Some(text)
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot { text: std::mem::take(&mut self.text), sel: self.sel.clone() });
            self.restore(s);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot { text: std::mem::take(&mut self.text), sel: self.sel.clone() });
            self.restore(s);
        }
    }

    pub(super) fn restore(&mut self, s: Snapshot) {
        self.text = s.text;
        self.sel = s.sel.start.min(self.text.len())..s.sel.end.min(self.text.len());
        self.reversed = false;
        self.marked = None;
        self.last_kind = None;
        self.at_wrap_end = false;
    }

    pub fn index_for_mouse(&self, p: Point<Pixels>) -> usize {
        match &self.layout {
            Some(l) => l.index_for(p - l.origin),
            None => self.text.len(),
        }
    }

    pub fn move_to_point(&mut self, p: Point<Pixels>, select: bool) {
        let (target, at_wrap_end) = self.layout.as_ref()
            .map_or((self.text.len(), false), |layout| layout.hit_test(p - layout.origin));
        self.go(target, select);
        self.at_wrap_end = at_wrap_end;
    }
}
