//! The prompt box: a multi-line text buffer with a cursor, selection, undo
//! and IME support, plus the element that lays it out and paints it.

mod code_element;
mod editing;
mod ime;
mod movement;
mod prompt_element;

#[cfg(test)]
mod tests;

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
    /// Available text height and minimum font size for the agent canvas.
    pub fit_height: Option<(Pixels, Pixels)>,
    pub reveal_scroll: Option<ScrollHandle>,
    /// Re-render the host when the caret moves so a popup can follow it.
    pub track_caret: bool,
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
    font_size: Pixels,
    inset: Pixels,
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
