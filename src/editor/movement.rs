//! The editor's state and cursor movement.

use super::*;

impl Editor {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn cursor(&self) -> usize {
        if self.reversed { self.sel.start } else { self.sel.end }
    }

    /// The current caret's line box in window coordinates, after layout.
    pub fn caret_bounds(&self) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let p = layout.position_with_affinity(self.cursor(), self.at_wrap_end);
        Some(Bounds::new(layout.origin + p, size(px(1.), layout.line_height)))
    }

    /// The selection as (start, end) byte offsets.
    pub fn selection_range(&self) -> (usize, usize) {
        (self.sel.start, self.sel.end)
    }

    pub fn selected_text(&self) -> Option<&str> {
        (!self.sel.is_empty()).then(|| &self.text[self.sel.clone()])
    }

    /// Replace everything, e.g. when recalling a prompt. Undo can bring the old text back.
    pub fn set_text(&mut self, text: &str) {
        self.snapshot(EditKind::Other);
        self.text = text.to_string();
        self.sel = text.len()..text.len();
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
    }

    /// Empty the box after sending; the sent text stays reachable through undo.
    pub fn clear(&mut self) {
        self.set_text("");
        self.last_kind = None;
    }

    pub fn move_to(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        self.sel = offset..offset;
        self.reversed = false;
        self.goal_x = None;
        self.at_wrap_end = false;
        self.last_kind = None;
    }

    pub fn select_to(&mut self, offset: usize) {
        let offset = offset.min(self.text.len());
        if self.reversed {
            self.sel.start = offset;
        } else {
            self.sel.end = offset;
        }
        if self.sel.end < self.sel.start {
            self.reversed = !self.reversed;
            self.sel = self.sel.end..self.sel.start;
        }
        self.goal_x = None;
        self.at_wrap_end = false;
        self.last_kind = None;
    }

    pub fn select_range(&mut self, r: std::ops::Range<usize>) {
        self.sel = r.start.min(self.text.len())..r.end.min(self.text.len());
        self.reversed = false;
        self.goal_x = None;
        self.at_wrap_end = false;
    }

    pub fn select_all(&mut self) {
        self.sel = 0..self.text.len();
        self.reversed = false;
        self.at_wrap_end = false;
    }

    pub fn select_word_at(&mut self, offset: usize) {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let start = self.text[..offset].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(offset, |(i, _)| i);
        let end = self.text[offset..].find(|c: char| !is_word(c)).map_or(self.text.len(), |i| offset + i);
        let end = if start == end { self.next_char(offset) } else { end };
        self.sel = start..end;
        self.reversed = false;
        self.goal_x = None;
        self.at_wrap_end = false;
    }

    /// Collapse the selection to one side, or step one character.
    pub fn left(&mut self, select: bool) {
        if !select && !self.sel.is_empty() {
            self.move_to(self.sel.start);
        } else {
            self.go(self.prev_char(self.cursor()), select);
        }
    }

    pub fn right(&mut self, select: bool) {
        if !select && !self.sel.is_empty() {
            self.move_to(self.sel.end);
        } else {
            self.go(self.next_char(self.cursor()), select);
        }
    }

    pub fn word_left(&mut self, select: bool) {
        self.go(self.prev_word(self.cursor()), select);
    }

    pub fn word_right(&mut self, select: bool) {
        self.go(self.next_word(self.cursor()), select);
    }

    pub fn line_start(&mut self, select: bool) {
        let target = self.visual_line_edge(false);
        self.go(target, select);
    }

    pub fn line_end(&mut self, select: bool) {
        let target = self.visual_line_edge(true);
        self.go(target, select);
        self.at_wrap_end = true;
    }

    pub fn doc_start(&mut self, select: bool) {
        self.go(0, select);
    }

    pub fn doc_end(&mut self, select: bool) {
        self.go(self.text.len(), select);
    }

    /// Move a visual line up or down. Returns false when already on the
    /// first (or last) line, so the caller can recall history instead.
    pub fn vertical(&mut self, down: bool, select: bool) -> bool {
        let Some(layout) = &self.layout else { return false };
        let pos = layout.position_with_affinity(self.cursor(), self.at_wrap_end);
        let lh = layout.line_height;
        let y = if down { pos.y + lh * 1.5 } else { pos.y - lh * 0.5 };
        if y < px(0.) || y >= layout.height {
            if !select && !self.sel.is_empty() {
                let edge = if down { self.sel.end } else { self.sel.start };
                self.move_to(edge);
                return true;
            }
            return false;
        }
        let goal = self.goal_x.unwrap_or(pos.x);
        let (target, at_wrap_end) = layout.hit_test(point(goal, y));
        self.go(target, select);
        self.at_wrap_end = at_wrap_end;
        self.goal_x = Some(goal);
        true
    }

    pub fn on_last_line(&self) -> bool {
        match &self.layout {
            Some(l) => l.position_for(self.cursor()).y + l.line_height * 1.5 > l.height,
            None => !self.text[self.cursor()..].contains('\n'),
        }
    }

    pub(super) fn go(&mut self, offset: usize, select: bool) {
        if select { self.select_to(offset) } else { self.move_to(offset) }
    }

    pub(super) fn visual_line_edge(&self, end: bool) -> usize {
        let cursor = self.cursor();
        if let Some(layout) = &self.layout {
            let pos = layout.position_with_affinity(cursor, self.at_wrap_end);
            let x = if end { Pixels::MAX / 2. } else { px(0.) };
            return layout.index_for(point(x, pos.y + layout.line_height * 0.5));
        }
        if end {
            self.text[cursor..].find('\n').map_or(self.text.len(), |i| cursor + i)
        } else {
            self.text[..cursor].rfind('\n').map_or(0, |i| i + 1)
        }
    }

    pub(super) fn prev_char(&self, offset: usize) -> usize {
        self.text[..offset].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    pub(super) fn next_char(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map_or(self.text.len(), |c| offset + c.len_utf8())
    }

    pub(super) fn prev_word(&self, offset: usize) -> usize {
        let before = &self.text[..offset];
        let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| !c.is_alphanumeric() && *c != '_')
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    pub(super) fn next_word(&self, offset: usize) -> usize {
        let after = &self.text[offset..];
        let skip = after.len() - after.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_').len();
        let rest = &after[skip..];
        let word = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
        offset + skip + word
    }
}
