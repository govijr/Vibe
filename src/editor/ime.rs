//! Input method support: UTF-16 ranges and marked text.

use super::*;

impl Editor {
    pub(super) fn to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].encode_utf16().count()
    }

    pub(super) fn from_utf16(&self, offset: usize) -> usize {
        let mut count = 0;
        for (i, c) in self.text.char_indices() {
            if count >= offset {
                return i;
            }
            count += c.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.from_utf16(r.start)..self.from_utf16(r.end)
    }

    pub fn ime_text_for_range(&self, r: Range<usize>, actual: &mut Option<Range<usize>>) -> Option<String> {
        let range = self.range_from_utf16(&r);
        actual.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    pub fn ime_selection(&self) -> gpui::UTF16Selection {
        gpui::UTF16Selection { range: self.range_to_utf16(&self.sel), reversed: self.reversed }
    }

    pub fn ime_marked(&self) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    pub fn ime_unmark(&mut self) {
        self.marked = None;
    }

    pub fn ime_replace(&mut self, r: Option<Range<usize>>, new: &str) {
        if let Some(r) = r {
            let range = self.range_from_utf16(&r);
            self.marked = None;
            self.sel = range;
        }
        self.insert(new);
    }

    pub fn ime_replace_and_mark(&mut self, r: Option<Range<usize>>, new: &str, new_sel: Option<Range<usize>>) {
        let range = r
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or(self.sel.clone());
        self.snapshot(EditKind::Type);
        self.text.replace_range(range.clone(), new);
        self.marked = (!new.is_empty()).then(|| range.start..range.start + new.len());
        let sel = new_sel
            .map(|s| {
                // The selection is relative to the marked text, in UTF-16.
                let mut count = 0;
                let mut start = new.len();
                let mut end = new.len();
                for (i, c) in new.char_indices() {
                    if count == s.start {
                        start = i;
                    }
                    if count == s.end {
                        end = i;
                    }
                    count += c.len_utf16();
                }
                range.start + start..range.start + end
            })
            .unwrap_or(range.start + new.len()..range.start + new.len());
        self.sel = sel;
        self.reversed = false;
    }

    pub fn ime_bounds(&self, r: Range<usize>) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&r);
        let at_wrap_end = range.is_empty() && range.start == self.cursor() && self.at_wrap_end;
        let a = layout.position_with_affinity(range.start, at_wrap_end);
        let b = layout.position_with_affinity(range.end, at_wrap_end);
        Some(Bounds::from_corners(
            layout.origin + a,
            layout.origin + point(if b.y == a.y { b.x } else { a.x }, a.y + layout.line_height),
        ))
    }

    pub fn ime_index_for_point(&self, p: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        Some(self.to_utf16(layout.index_for(p - layout.origin)))
    }
}
