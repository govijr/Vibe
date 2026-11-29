//! The prompt box: a multi-line text buffer with a cursor, selection, undo
//! and IME support, plus the element that lays it out and paints it.

use std::ops::Range;

use gpui::{
    fill, point, px, relative, size, App, Bounds, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, GlobalElementId, Hsla, LayoutId, PaintQuad, Pixels, Point, SharedString, Style,
    ScrollHandle, TextRun, UnderlineStyle, Window, WrappedLine,
};

#[derive(Clone, Copy, PartialEq)]
enum EditKind {
    Type,
    Delete,
    Other,
}

struct Snapshot {
    text: String,
    sel: Range<usize>,
}

/// Where each hard line was laid out last frame, so clicks and arrow keys
/// can map between text offsets and screen positions.
pub struct Layout {
    /// (byte offset where the line starts, top of the line, shaped line)
    lines: Vec<(usize, Pixels, WrappedLine)>,
    origin: Point<Pixels>,
    line_height: Pixels,
    height: Pixels,
    soft_wrap: bool,
}

fn wrap_index(line: &WrappedLine, boundary: &gpui::WrapBoundary) -> usize {
    line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index
}

impl Layout {
    fn position_for(&self, offset: usize) -> Point<Pixels> {
        self.position_with_affinity(offset, false)
    }

    fn position_with_affinity(&self, offset: usize, at_wrap_end: bool) -> Point<Pixels> {
        for (i, (start, top, line)) in self.lines.iter().enumerate() {
            let next = self.lines.get(i + 1).map(|l| l.0);
            if next.is_none_or(|n| offset < n) {
                let local = offset.saturating_sub(*start).min(line.len());
                if self.soft_wrap && !at_wrap_end
                    && let Ok(row) = line.wrap_boundaries().binary_search_by_key(&local, |b| wrap_index(line, b))
                {
                    return point(px(0.), *top + self.line_height * (row + 1));
                }
                let p = line.position_for_index(local, self.line_height).unwrap_or_default();
                return point(p.x, *top + p.y);
            }
        }
        point(px(0.), px(0.))
    }

    /// Text offset nearest to a point given relative to the text's origin.
    fn index_for(&self, p: Point<Pixels>) -> usize {
        self.hit_test(p).0
    }

    fn hit_test(&self, p: Point<Pixels>) -> (usize, bool) {
        let Some(first) = self.lines.first() else { return (0, false) };
        if p.y < px(0.) {
            return (first.0, false);
        }
        for (start, top, line) in &self.lines {
            let h = line.size(self.line_height).height;
            if p.y < *top + h {
                let local = point(p.x.max(px(0.)), p.y - *top);
                let ix = match line.closest_index_for_position(local, self.line_height) {
                    Ok(i) | Err(i) => i,
                };
                let row = (local.y / self.line_height) as usize;
                let at_wrap_end = self.soft_wrap && line.wrap_boundaries().get(row)
                    .is_some_and(|b| wrap_index(line, b) == ix);
                return (start + ix.min(line.len()), at_wrap_end);
            }
        }
        let (start, _, line) = self.lines.last().unwrap();
        (start + line.len(), false)
    }
}

#[derive(Default)]
pub struct Editor {
    pub text: String,
    sel: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_kind: Option<EditKind>,
    goal_x: Option<Pixels>,
    at_wrap_end: bool,
    pub selecting: bool,
    /// Scroll so the caret is visible on the next paint (code editor only).
    pub reveal: bool,
    layout: Option<Layout>,
}

impl Editor {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn cursor(&self) -> usize {
        if self.reversed { self.sel.start } else { self.sel.end }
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

    // ---------- movement ----------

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

    fn go(&mut self, offset: usize, select: bool) {
        if select { self.select_to(offset) } else { self.move_to(offset) }
    }

    fn visual_line_edge(&self, end: bool) -> usize {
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

    fn prev_char(&self, offset: usize) -> usize {
        self.text[..offset].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_char(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map_or(self.text.len(), |c| offset + c.len_utf8())
    }

    fn prev_word(&self, offset: usize) -> usize {
        let before = &self.text[..offset];
        let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| !c.is_alphanumeric() && *c != '_')
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    fn next_word(&self, offset: usize) -> usize {
        let after = &self.text[offset..];
        let skip = after.len() - after.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_').len();
        let rest = &after[skip..];
        let word = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
        offset + skip + word
    }

    // ---------- editing ----------

    fn snapshot(&mut self, kind: EditKind) {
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

    fn splice(&mut self, range: Range<usize>, new: &str) {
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

    fn restore(&mut self, s: Snapshot) {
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

    // ---------- IME (offsets in UTF-16, as the platform speaks) ----------

    fn to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].encode_utf16().count()
    }

    fn from_utf16(&self, offset: usize) -> usize {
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

pub enum Unit {
    Char,
    Word,
    Line,
}

/// Anything that owns editors and can receive IME input for them.
pub trait EditorHost: EntityInputHandler {
    fn input_focus(&self) -> FocusHandle;
}

/// What sits in place of a chip's first character (the `@`).
#[derive(Clone)]
pub enum ChipIcon {
    /// A character in some font, such as a file-type glyph in `seti`.
    Glyph { ch: char, font: SharedString, color: Hsla },
    Svg { path: SharedString, color: Hsla },
}

/// A span of the text drawn as a pill: a mention or a command.
#[derive(Clone)]
pub struct Chip {
    pub range: std::ops::Range<usize>,
    /// Replaces the first character when set.
    pub icon: Option<ChipIcon>,
    pub bg: Hsla,
    pub text: Hsla,
}

pub struct PromptElement<V: EditorHost> {
    pub view: Entity<V>,
    /// Which of the host's editors this element shows.
    pub pick: fn(&V) -> &Editor,
    pub pick_mut: fn(&mut V) -> &mut Editor,
    /// Whether typing goes here; only one element on screen should take it.
    pub takes_input: bool,
    pub placeholder: SharedString,
    pub width: Pixels,
    pub caret_on: bool,
    pub caret: Hsla,
    pub selection: Hsla,
    pub placeholder_color: Hsla,
    /// Spans to draw as inline chips. Ranges must not overlap.
    pub chips: Vec<Chip>,
}

pub struct Prepaint {
    lines: Vec<(usize, Pixels, WrappedLine)>,
    line_height: Pixels,
    height: Pixels,
}

impl<V: EditorHost> gpui::IntoElement for PromptElement<V> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl<V: EditorHost> gpui::Element for PromptElement<V> {
    type RequestLayoutState = Prepaint;
    type PrepaintState = Vec<PaintQuad>;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Prepaint) {
        let editor = (self.pick)(self.view.read(cx));
        let style = window.text_style();
        let (text, color): (SharedString, Hsla) = if editor.text.is_empty() {
            (self.placeholder.clone(), self.placeholder_color)
        } else {
            (editor.text.clone().into(), style.color)
        };
        let base = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match editor.marked.as_ref().filter(|_| !editor.text.is_empty()) {
            Some(m) => vec![
                TextRun { len: m.start, ..base.clone() },
                TextRun {
                    len: m.end - m.start,
                    underline: Some(UnderlineStyle { color: Some(color), thickness: px(1.), wavy: false }),
                    ..base.clone()
                },
                TextRun { len: text.len() - m.end, ..base },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect(),
            None if !editor.text.is_empty() && !self.chips.is_empty() => {
                let mut runs = Vec::new();
                let mut pos = 0;
                let mut chips: Vec<&Chip> = self.chips.iter().filter(|c| c.range.end <= text.len() && c.range.start < c.range.end).collect();
                chips.sort_by_key(|c| c.range.start);
                for c in chips {
                    if c.range.start < pos || !text.is_char_boundary(c.range.start) || !text.is_char_boundary(c.range.end) {
                        continue;
                    }
                    if c.range.start > pos {
                        runs.push(TextRun { len: c.range.start - pos, ..base.clone() });
                    }
                    let mut start = c.range.start;
                    if c.icon.is_some() {
                        let first = text[start..].chars().next().map_or(1, char::len_utf8);
                        runs.push(TextRun { len: first, color: gpui::transparent_black(), ..base.clone() });
                        start += first;
                    }
                    if c.range.end > start {
                        runs.push(TextRun { len: c.range.end - start, color: c.text, ..base.clone() });
                    }
                    pos = c.range.end;
                }
                if text.len() > pos {
                    runs.push(TextRun { len: text.len() - pos, ..base.clone() });
                }
                runs
            }
            None => vec![base],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let shaped = window
            .text_system()
            .shape_text(text.clone(), font_size, &runs, Some(self.width), None)
            .unwrap_or_default();
        let mut lines = Vec::new();
        let (mut start, mut top) = (0, px(0.));
        for line in shaped {
            let len = line.len();
            let h = line.size(line_height).height;
            lines.push((start, top, line));
            start += len + 1;
            top += h;
        }
        let height = top.max(line_height);
        let mut layout_style = Style::default();
        layout_style.size.width = relative(1.).into();
        layout_style.size.height = height.into();
        let id = window.request_layout(layout_style, [], cx);
        (id, Prepaint { lines, line_height, height })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Prepaint,
        _: &mut Window,
        cx: &mut App,
    ) -> Vec<PaintQuad> {
        let editor = (self.pick)(self.view.read(cx));
        let layout = Layout {
            lines: state.lines.clone(),
            origin: bounds.origin,
            line_height: state.line_height,
            height: state.height,
            soft_wrap: false,
        };
        let lh = state.line_height;
        let mut quads = Vec::new();
        if !editor.text.is_empty() {
            for c in &self.chips {
                if c.range.end > editor.text.len() {
                    continue;
                }
                let a = layout.position_for(c.range.start);
                let b = layout.position_for(c.range.end);
                let (pad, top, h) = (px(3.), lh * 0.12, lh * 0.76);
                let mut push = |x0: Pixels, x1: Pixels, y: Pixels| {
                    quads.push(
                        fill(Bounds::new(bounds.origin + point(x0 - pad, y + top), size(x1 - x0 + pad * 2., h)), c.bg).corner_radii(px(5.)),
                    );
                };
                if a.y == b.y {
                    push(a.x, b.x, a.y);
                } else {
                    push(a.x, bounds.size.width, a.y);
                    push(px(0.), b.x, b.y);
                }
            }
        }
        let sel = editor.sel.clone();
        if editor.text.is_empty() || sel.is_empty() {
            if self.caret_on {
                let p = if editor.text.is_empty() { point(px(0.), px(0.)) } else { layout.position_for(editor.cursor()) };
                let caret_h = lh * 0.68;
                quads.push(fill(
                    Bounds::new(bounds.origin + point(p.x, p.y + (lh - caret_h) / 2.), size(px(1.5), caret_h)),
                    self.caret,
                ));
            }
        } else {
            let a = layout.position_for(sel.start);
            let b = layout.position_for(sel.end);
            let w = bounds.size.width;
            let mut y = a.y;
            while y <= b.y {
                let x0 = if y == a.y { a.x } else { px(0.) };
                let x1 = if y == b.y { b.x } else { w };
                if x1 > x0 {
                    quads.push(fill(Bounds::new(bounds.origin + point(x0, y), size(x1 - x0, lh)), self.selection));
                }
                y += lh;
            }
        }
        quads
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Prepaint,
        quads: &mut Vec<PaintQuad>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.takes_input {
            let focus = self.view.read(cx).input_focus();
            window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        }
        let editor = (self.pick)(self.view.read(cx));
        // The caret, when drawn, is the last quad; chip backgrounds come first.
        let caret = if self.caret_on && (editor.sel.is_empty() || editor.is_empty()) {
            quads.pop()
        } else {
            None
        };
        for q in quads.drain(..) {
            window.paint_quad(q);
        }
        // The placeholder sits just right of the caret, as it always has.
        let indent = if (self.pick)(self.view.read(cx)).is_empty() { px(5.) } else { px(0.) };
        for (_, top, line) in &state.lines {
            let _ = line.paint(bounds.origin + point(indent, *top), state.line_height, gpui::TextAlign::Left, None, window, cx);
        }
        let layout = Layout {
            lines: std::mem::take(&mut state.lines),
            origin: bounds.origin,
            line_height: state.line_height,
            height: state.height,
            soft_wrap: false,
        };
        // Chip icons sit over the hidden first character.
        if !(self.pick)(self.view.read(cx)).is_empty() {
            let lh = state.line_height;
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());
            for c in &self.chips {
                let Some(icon) = &c.icon else { continue };
                let a = layout.position_for(c.range.start);
                let b = layout.position_for((c.range.start + 1).min(c.range.end));
                let slot = if b.y == a.y { b.x - a.x } else { font_size };
                let side = font_size * 0.95;
                let x = a.x + (slot - side) / 2.;
                match icon {
                    ChipIcon::Glyph { ch, font, color } => {
                        let mut f = window.text_style().font();
                        f.family = font.clone();
                        let run = TextRun { len: ch.len_utf8(), font: f, color: *color, background_color: None, underline: None, strikethrough: None };
                        let shaped = window.text_system().shape_line(ch.to_string().into(), font_size * 1.1, &[run], None);
                        let gx = a.x + (slot - shaped.width) / 2.;
                        let _ = shaped.paint(bounds.origin + point(gx, a.y), lh, window, cx);
                    }
                    ChipIcon::Svg { path, color } => {
                        let side = side * 0.85;
                        let r = Bounds::new(bounds.origin + point(a.x + (slot - side) / 2., a.y + (lh - side) / 2.), size(side, side));
                        let _ = window.paint_svg(r, path.clone(), gpui::TransformationMatrix::unit(), *color, cx);
                        let _ = x;
                    }
                }
            }
        }
        if let Some(c) = caret {
            window.paint_quad(c);
        }
        let pick_mut = self.pick_mut;
        self.view.update(cx, |v, _| pick_mut(v).layout = Some(layout));
    }
}

/// A code editor with optional soft wrapping, syntax
/// colours, a line-number gutter, and only the visible lines painted.
pub struct CodeElement<V: EditorHost> {
    pub view: Entity<V>,
    pub pick: fn(&V) -> &Editor,
    pub pick_mut: fn(&mut V) -> &mut Editor,
    pub takes_input: bool,
    pub caret_on: bool,
    pub caret: Hsla,
    pub selection: Hsla,
    pub line_bg: Hsla,
    pub number: Hsla,
    pub number_active: Hsla,
    pub line_numbers: bool,
    /// Byte ranges and their colours; the rest uses the text style's colour.
    pub colors: Vec<(Range<usize>, Hsla)>,
    /// Background marks (find matches), as byte ranges and colours.
    pub marks: Vec<(Range<usize>, Hsla)>,
    pub gutter: Pixels,
    pub viewport_width: Pixels,
    pub word_wrap: bool,
    /// The scroll container this element sits in, to keep the caret in view.
    pub scroll: ScrollHandle,
}

pub struct CodeLayout {
    lines: Vec<(usize, Pixels, WrappedLine)>,
    line_height: Pixels,
    height: Pixels,
    font_size: Pixels,
}

impl<V: EditorHost> gpui::IntoElement for CodeElement<V> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl<V: EditorHost> gpui::Element for CodeElement<V> {
    type RequestLayoutState = CodeLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, CodeLayout) {
        let editor = (self.pick)(self.view.read(cx));
        let style = window.text_style();
        let text: SharedString = editor.text.clone().into();
        let base = TextRun {
            len: 0,
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::new();
        let mut at = 0;
        for (r, c) in &self.colors {
            if r.start < at || r.end > text.len() || r.is_empty() {
                continue;
            }
            if r.start > at {
                runs.push(TextRun { len: r.start - at, ..base.clone() });
            }
            runs.push(TextRun { len: r.len(), color: *c, ..base.clone() });
            at = r.end;
        }
        if at < text.len() {
            runs.push(TextRun { len: text.len() - at, ..base.clone() });
        }
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let wrap_width = self.word_wrap.then(|| (self.viewport_width - self.gutter - px(16.)).max(font_size));
        let shaped = window.text_system().shape_text(text, font_size, &runs, wrap_width, None).unwrap_or_default();
        let mut lines = Vec::new();
        let (mut start, mut top, mut width) = (0, px(0.), px(0.));
        for line in shaped {
            let len = line.len();
            let size = line.size(line_height);
            width = width.max(size.width);
            lines.push((start, top, line));
            start += len + 1;
            top += size.height;
        }
        let height = top.max(line_height);
        let content_width = if self.word_wrap {
            self.viewport_width
        } else {
            self.viewport_width.max(self.gutter + width + px(48.))
        };
        let mut layout_style = Style::default();
        layout_style.size.width = content_width.into();
        layout_style.flex_shrink = 0.;
        layout_style.size.height = (height + line_height * 4.).into();
        let id = window.request_layout(layout_style, [], cx);
        (id, CodeLayout { lines, line_height, height, font_size })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut CodeLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = (self.pick)(self.view.read(cx));
        if !editor.reveal {
            return;
        }
        let lh = state.line_height;
        let layout = Layout {
            lines: state.lines.clone(), origin: point(px(0.), px(0.)),
            line_height: lh, height: state.height, soft_wrap: self.word_wrap,
        };
        let p = layout.position_with_affinity(editor.cursor(), editor.at_wrap_end);
        let view = self.scroll.bounds();
        let mut off = self.scroll.offset();
        let caret_top = bounds.origin.y + p.y;
        let caret_x = bounds.origin.x + self.gutter + p.x;
        if caret_top < view.origin.y + lh {
            off.y += view.origin.y + lh - caret_top;
        } else if caret_top + lh * 2. > view.origin.y + view.size.height {
            off.y -= caret_top + lh * 2. - (view.origin.y + view.size.height);
        }
        if self.word_wrap {
            off.x = px(0.);
        } else if caret_x < view.origin.x + self.gutter + px(16.) {
            off.x += view.origin.x + self.gutter + px(16.) - caret_x;
        } else if caret_x + px(32.) > view.origin.x + view.size.width {
            off.x -= caret_x + px(32.) - (view.origin.x + view.size.width);
        }
        let max = self.scroll.max_offset();
        off.y = off.y.clamp(-max.height, px(0.));
        off.x = off.x.clamp(-max.width, px(0.));
        if off != self.scroll.offset() {
            self.scroll.set_offset(off);
            window.refresh();
        }
        let pick_mut = self.pick_mut;
        self.view.update(cx, |v, _| pick_mut(v).reveal = false);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut CodeLayout,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.takes_input {
            let focus = self.view.read(cx).input_focus();
            window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        }
        let lh = state.line_height;
        let text_origin = bounds.origin + point(self.gutter, px(0.));
        let mask = window.content_mask().bounds;
        let clip_top = mask.top() - bounds.origin.y;
        let clip_bottom = mask.bottom() - bounds.origin.y;
        let first = state.lines.partition_point(|(_, top, line)| *top + line.size(lh).height <= clip_top);
        let editor = (self.pick)(self.view.read(cx));
        let sel = editor.sel.clone();
        let cursor = editor.cursor();
        let at_wrap_end = editor.at_wrap_end;
        let style = window.text_style();
        let number_font = style.font();
        for (i, (start, top, line)) in state.lines.iter().enumerate().skip(first).take_while(|(_, (_, top, _))| *top < clip_bottom) {
            let end = start + line.len();
            let on_line = cursor >= *start && cursor <= end;
            let y = bounds.origin.y + *top;
            if on_line && self.takes_input && sel.is_empty() {
                window.paint_quad(fill(Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, line.size(lh).height)), self.line_bg));
            }
            self.paint_code_highlights(line, *start, point(text_origin.x, y), lh, &sel, window);
            if self.line_numbers {
                let n: SharedString = (i + 1).to_string().into();
                let run = TextRun {
                    len: n.len(),
                    font: number_font.clone(),
                    color: if on_line { self.number_active } else { self.number },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(n, state.font_size, &[run], None);
                let x = bounds.origin.x + self.gutter - shaped.width - px(14.);
                let _ = shaped.paint(point(x, y), lh, window, cx);
            }
            let _ = line.paint(point(text_origin.x, y), lh, gpui::TextAlign::Left, None, window, cx);
        }
        let layout = Layout {
            lines: std::mem::take(&mut state.lines),
            origin: text_origin,
            line_height: lh,
            height: state.height,
            soft_wrap: self.word_wrap,
        };
        if self.takes_input && self.caret_on && sel.is_empty() {
            let p = layout.position_with_affinity(cursor, at_wrap_end);
            let caret_h = lh * 0.8;
            window.paint_quad(fill(
                Bounds::new(text_origin + point(p.x, p.y + (lh - caret_h) / 2.), size(px(1.5), caret_h)),
                self.caret,
            ));
        }
        let pick_mut = self.pick_mut;
        self.view.update(cx, |v, _| pick_mut(v).layout = Some(layout));
    }
}

impl<V: EditorHost> CodeElement<V> {
    fn paint_code_highlights(
        &self, line: &WrappedLine, start: usize, origin: Point<Pixels>, lh: Pixels,
        selection: &Range<usize>, window: &mut Window,
    ) {
        if selection.is_empty() && self.marks.is_empty() {
            return;
        }
        let mut row_start = 0;
        let ends = line.wrap_boundaries().iter().map(|b| wrap_index(line, b)).chain([line.len()]);
        for (row, row_end) in ends.enumerate() {
            let from = start + row_start;
            let to = start + row_end;
            let x0 = line.unwrapped_layout.x_for_index(row_start);
            let mut paint_range = |range: &Range<usize>, extend: Pixels, color| {
                let a = range.start.clamp(from, to) - start;
                let b = range.end.clamp(from, to) - start;
                let left = line.unwrapped_layout.x_for_index(a) - x0;
                let right = line.unwrapped_layout.x_for_index(b) - x0 + extend;
                if right > left {
                    window.paint_quad(fill(
                        Bounds::new(origin + point(left, lh * row), size(right - left, lh)), color,
                    ));
                }
            };
            let first = self.marks.partition_point(|(range, _)| range.end <= from);
            for (range, color) in self.marks[first..].iter().take_while(|(range, _)| range.start < to) {
                paint_range(range, px(0.), *color);
            }
            if !selection.is_empty() && selection.start <= to && selection.end > from {
                let newline = row_end == line.len() && selection.end > to;
                paint_range(selection, px(if newline { 6. } else { 0. }), self.selection);
            }
            row_start = row_end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        let mut e = Editor::default();
        e.insert(text);
        e
    }

    #[test]
    fn insert_move_delete() {
        let mut e = ed("hello world");
        e.word_left(false);
        assert_eq!(e.cursor(), 6);
        e.insert("big ");
        assert_eq!(e.text, "hello big world");
        e.backspace(Unit::Word);
        assert_eq!(e.text, "hello world");
        e.doc_end(false);
        e.backspace(Unit::Char);
        assert_eq!(e.text, "hello worl");
    }

    #[test]
    fn selection_and_undo() {
        let mut e = ed("abc");
        e.left(true);
        e.left(true);
        assert_eq!(e.selected_text(), Some("bc"));
        e.insert("Z");
        assert_eq!(e.text, "aZ");
        e.undo();
        assert_eq!(e.text, "abc");
        e.redo();
        assert_eq!(e.text, "aZ");
    }

    #[test]
    fn unicode_and_utf16() {
        let mut e = ed("héllo 😀");
        e.left(false);
        assert_eq!(&e.text[e.cursor()..], "😀");
        assert_eq!(e.range_to_utf16(&(0..e.text.len())), 0..8);
        assert_eq!(e.range_from_utf16(&(6..8)), 7..11);
        e.select_word_at(2);
        assert_eq!(e.selected_text(), Some("héllo"));
    }

    #[test]
    fn ime_composition() {
        let mut e = ed("a");
        e.ime_replace_and_mark(None, "k", None);
        assert_eq!(e.ime_marked(), Some(1..2));
        e.ime_replace_and_mark(None, "か", None);
        assert_eq!(e.text, "aか");
        e.ime_replace(None, "火");
        assert_eq!(e.text, "a火");
        assert_eq!(e.ime_marked(), None);
    }
}
