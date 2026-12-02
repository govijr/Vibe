//! Find and replace in the open file.

use super::*;

impl Gx {
    pub fn open_find(&mut self, replace: bool) {
        if self.bench.file_busy || !matches!(self.bench.doc, Some(Doc::File)) || self.bench.file.viewing.as_ref().is_some_and(|v| v.note.is_some()) {
            return;
        }
        self.bench.file.markdown_preview = false;
        let b = &mut self.bench;
        if let Some(sel) = b.file.code.selected_text().filter(|t| !t.contains('\n')) {
            let sel = sel.to_string();
            b.find.set_text(&sel);
        }
        b.find.select_all();
        b.find_open = true;
        b.replace_open = b.replace_open || replace;
        b.blur();
        b.editing_find = true;
        self.touch_caret();
    }

    pub fn close_find(&mut self) {
        self.bench.find_open = false;
        self.bench.blur();
        self.bench.editing_code = self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
            && !self.bench.file.markdown_preview;
        self.touch_caret();
    }

    pub(super) fn toggle_markdown_preview(&mut self, cx: &mut Context<Self>) {
        if self.bench.file.viewing.as_ref().is_none_or(|view| view.note.is_some() || !is_markdown_file(&view.path)) {
            return;
        }
        self.bench.file.markdown_preview = !self.bench.file.markdown_preview;
        self.bench.find_open = false;
        self.bench.blur();
        self.bench.editing_code = !self.bench.file.markdown_preview;
        self.bench.file.code.reveal = self.bench.editing_code;
        self.touch_caret();
        cx.notify();
    }

    /// Select the next (or previous) match after the selection.
    pub fn find_step(&mut self, forward: bool) {
        let m = self.bench.matches();
        if m.is_empty() {
            return;
        }
        let e = &self.bench.file.code;
        let (start, end) = e.selection_range();
        let pick = if forward {
            m.iter().find(|r| r.start >= end).or(m.first())
        } else {
            m.iter().rev().find(|r| r.end <= start).or(m.last())
        };
        if let Some(r) = pick.cloned() {
            self.bench.file.code.select_range(r);
            self.bench.file.code.reveal = true;
        }
    }

    /// While typing a query, jump to the first match from where the selection starts.
    pub fn find_incremental(&mut self) {
        let m = self.bench.matches();
        let start = self.bench.file.code.selection_range().0;
        if let Some(r) = m.iter().find(|r| r.start >= start).or(m.first()).cloned() {
            self.bench.file.code.select_range(r);
            self.bench.file.code.reveal = true;
        }
    }

    /// Replace the selected match, then move on to the next.
    pub fn replace_one(&mut self) {
        let m = self.bench.matches();
        let (start, end) = self.bench.file.code.selection_range();
        if m.iter().any(|r| r.start == start && r.end == end) {
            let with = self.bench.replace.text.clone();
            self.bench.file.code.insert(&with);
            self.schedule_editor_save();
        }
        self.find_step(true);
    }

    pub fn replace_all(&mut self) {
        let m = self.bench.matches();
        if m.is_empty() {
            return;
        }
        let with = self.bench.replace.text.clone();
        let mut text = self.bench.file.code.text.clone();
        for r in m.iter().rev() {
            text.replace_range(r.clone(), &with);
        }
        let at = self.bench.file.code.cursor().min(text.len());
        let mut at = at;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        // One edit, so one undo puts everything back.
        self.bench.file.code.select_all();
        self.bench.file.code.insert(&text);
        self.bench.file.code.move_to(at);
        self.schedule_editor_save();
        self.set_notice(format!("Replaced {} match{}", m.len(), if m.len() == 1 { "" } else { "es" }));
    }
}
