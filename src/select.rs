//! Selecting a conversation's text with the mouse, across paragraphs, code,
//! tables and diffs.
//!
//! Each piece of text on the page is a `Block` with a key that sorts in
//! reading order. Blocks note where they were laid out as each frame is
//! drawn, so a point maps to a place in the text. A selection is two such
//! places, which stay put while a reply streams in below them.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{canvas, div, point, prelude::*, size, AnyElement, AvailableSpace, Context, Pixels, Point, StyledText, TextLayout};

use crate::{
    theme::px,
    chat::Gx,
};

/// Item in the turn (0 is the prompt), block in the item, line or cell in the block.
pub type Key = (usize, usize, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub key: Key,
    pub ix: usize,
}

struct Block {
    key: Key,
    text: String,
    /// What goes before this block when the one above is copied too.
    sep: &'static str,
    layout: TextLayout,
}

#[derive(Default)]
pub struct Selection {
    /// Where the drag started and where it is; the same place selects nothing.
    ends: Option<(Place, Place)>,
    pub dragging: bool,
    blocks: Rc<RefCell<Vec<Block>>>,
}

impl Selection {
    /// A new frame: blocks are noted again as they're drawn.
    pub fn begin_frame(&self) {
        self.blocks.borrow_mut().clear();
    }

    pub fn clear(&mut self) {
        self.ends = None;
        self.dragging = false;
    }

    /// The selection's two ends in reading order, if anything is selected.
    pub fn span(&self) -> Option<(Place, Place)> {
        let (a, b) = self.ends?;
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    /// `el`, which shows `text` in `layout`, as text that can be selected.
    pub fn block(&self, key: Key, sep: &'static str, text: String, layout: TextLayout, el: impl IntoElement) -> AnyElement {
        let blocks = self.blocks.clone();
        // Drawn after `el`, so its text has been laid out and placed.
        let note = canvas(move |_, _, _| blocks.borrow_mut().push(Block { key, text, sep, layout }), |_, _, _, _| {});
        div().relative().cursor_text().child(el).child(note.absolute().size_0()).into_any_element()
    }

    fn place_at(&self, at: Point<Pixels>) -> Option<Place> {
        let blocks = self.blocks.borrow();
        let gap = |low: Pixels, high: Pixels, v: Pixels| f32::from((low - v).max(v - high)).max(0.);
        let (block, _) = blocks
            .iter()
            .map(|b| {
                let r = b.layout.bounds();
                (b, (gap(r.top(), r.bottom(), at.y), gap(r.left(), r.right(), at.x)))
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
        let ix = floor(&block.text, block.layout.index_for_position(at).unwrap_or_else(|near| near));
        // Past the middle of a character counts as after it.
        let next = block.text[ix..].chars().next().map_or(ix, |c| ix + c.len_utf8());
        let ix = match (block.layout.position_for_index(ix), block.layout.position_for_index(next)) {
            (Some(a), Some(b)) if next > ix && a.y == b.y && at.x > (a.x + b.x) / 2. => next,
            _ => ix,
        };
        Some(Place { key: block.key, ix })
    }

    /// Press at `at`: 1 click starts a drag, 2 takes a word, 3 a line.
    pub fn press(&mut self, at: Point<Pixels>, clicks: usize, extend: bool) {
        let Some(place) = self.place_at(at) else { return self.clear() };
        self.dragging = true;
        if extend && clicks == 1 {
            let start = self.ends.map_or(place, |(a, _)| a);
            self.ends = Some((start, place));
            return;
        }
        let range = {
            let blocks = self.blocks.borrow();
            let text = blocks.iter().find(|b| b.key == place.key).map_or("", |b| b.text.as_str());
            match clicks {
                0 | 1 => place.ix..place.ix,
                2 => word_at(text, place.ix),
                _ => line_at(text, place.ix),
            }
        };
        // A word or line stays as it is; only a single press drags.
        self.dragging = clicks < 2;
        self.ends = Some((Place { ix: range.start, ..place }, Place { ix: range.end, ..place }));
    }

    pub fn drag_to(&mut self, at: Point<Pixels>) {
        if let (Some(place), Some((_, head))) = (self.place_at(at), self.ends.as_mut()) {
            *head = place;
        }
    }

    pub fn text(&self) -> Option<String> {
        let span = self.span()?;
        let mut blocks: Vec<_> = {
            let blocks = self.blocks.borrow();
            blocks.iter().map(|b| (b.key, b.sep, b.text.clone())).collect()
        };
        blocks.sort_by_key(|b| b.0);
        Some(join(&blocks, span)).filter(|t| !t.trim().is_empty())
    }

    /// `bar` beside the selection, drawn over the page. It finds its spot
    /// after the text is laid out, so it keeps up with scrolling.
    pub fn floating(&self, bar: impl IntoElement, width: f32) -> Option<AnyElement> {
        let (start, _) = self.span().filter(|_| !self.dragging)?;
        let blocks = self.blocks.clone();
        let mut bar = bar.into_any_element();
        let over = canvas(
            move |page, window, cx| {
                let at = {
                    let blocks = blocks.borrow();
                    let block = blocks.iter().find(|b| b.key == start.key)?;
                    let at = block.layout.position_for_index(floor(&block.text, start.ix))?;
                    // Above the first line, or under it at the top of the page.
                    let above = at.y - px(36.);
                    let y = if above < page.top() + px(44.) { at.y + block.layout.line_height() + px(6.) } else { above };
                    // Scrolled out of view: nothing to point at.
                    if at.y + block.layout.line_height() < page.top() || at.y > page.bottom() - px(30.) {
                        return None;
                    }
                    point(at.x.min(page.right() - px(width + 12.)).max(page.left() + px(8.)), y)
                };
                bar.prepaint_as_root(at, size(AvailableSpace::MinContent, AvailableSpace::MinContent), window, cx);
                Some(bar)
            },
            |_, bar, window, cx| {
                if let Some(mut bar) = bar {
                    bar.paint(window, cx);
                }
            },
        );
        Some(over.absolute().top_0().left_0().size_full().into_any_element())
    }
}

impl Gx {
    /// Text that can be selected.
    pub(crate) fn selectable(&self, key: Key, sep: &'static str, text: &str, styled: StyledText) -> AnyElement {
        self.selection.block(key, sep, text.to_string(), styled.layout().clone(), styled)
    }

    pub(crate) fn on_page_mouse_down(&mut self, ev: &gpui::MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        // One selection at a time, so ⌘C copies the one you see.
        let caret = self.editor.cursor();
        self.editor.move_to(caret);
        self.selection.press(ev.position, ev.click_count, ev.modifiers.shift);
        cx.notify();
    }

    /// Follow a drag, scrolling when it nears the page's top or bottom.
    pub(crate) fn drag_selection(&mut self, at: Point<Pixels>) {
        self.selection.drag_to(at);
        let page = self.scroll.bounds();
        let edge = px(28.);
        let by = if at.y < page.top() + edge {
            px(14.)
        } else if at.y > page.bottom() - edge {
            px(-14.)
        } else {
            return;
        };
        self.follow = false;
        let mut offset = self.scroll.offset();
        offset.y = (offset.y + by).min(px(0.)).max(-self.scroll.max_offset().height);
        self.scroll.set_offset(offset);
    }
}

fn floor(text: &str, ix: usize) -> usize {
    crate::chat::floor_boundary(text, ix.min(text.len()))
}

/// The part of the block at `key` that `span` covers.
pub fn covered(key: Key, text: &str, (start, end): (Place, Place)) -> Option<Range<usize>> {
    if key < start.key || key > end.key {
        return None;
    }
    let from = if key == start.key { floor(text, start.ix) } else { 0 };
    let to = if key == end.key { floor(text, end.ix) } else { text.len() };
    (from < to).then_some(from..to)
}

/// The text of `blocks` (in reading order) that `span` covers.
fn join(blocks: &[(Key, &'static str, String)], span: (Place, Place)) -> String {
    let mut out = String::new();
    let mut first = true;
    for (key, sep, text) in blocks {
        if *key < span.0.key || *key > span.1.key {
            continue;
        }
        if !first {
            out.push_str(sep);
        }
        first = false;
        if let Some(range) = covered(*key, text, span) {
            out.push_str(&text[range]);
        }
    }
    out.trim_matches('\n').to_string()
}

fn word_at(text: &str, ix: usize) -> Range<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let start = text[..ix].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(ix, |(i, _)| i);
    let end = text[ix..].find(|c| !word(c)).map_or(text.len(), |n| ix + n);
    if start < end {
        return start..end;
    }
    // On punctuation: just that character.
    ix..text[ix..].chars().next().map_or(ix, |c| ix + c.len_utf8())
}

fn line_at(text: &str, ix: usize) -> Range<usize> {
    text[..ix].rfind('\n').map_or(0, |i| i + 1)..text[ix..].find('\n').map_or(text.len(), |n| ix + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(key: Key, ix: usize) -> Place {
        Place { key, ix }
    }

    #[test]
    fn joins_blocks_with_their_separators() {
        let blocks = vec![
            ((1, 0, 0), "\n\n", "First part.".to_string()),
            ((1, 1, 0), "\n\n", "let a = 1;".to_string()),
            ((1, 1, 1), "\n", String::new()),
            ((1, 1, 2), "\n", "let b = 2;".to_string()),
            ((1, 2, 0), "\n\n", "x".to_string()),
            ((1, 2, 1), "\t", "y".to_string()),
        ];
        assert_eq!(join(&blocks, (at((1, 0, 0), 6), at((1, 1, 2), 3))), "part.\n\nlet a = 1;\n\nlet");
        assert_eq!(join(&blocks, (at((1, 2, 0), 0), at((1, 2, 1), 1))), "x\ty");
        assert_eq!(join(&blocks, (at((1, 0, 0), 0), at((1, 0, 0), 5))), "First");
    }

    #[test]
    fn covered_stays_on_characters_and_in_bounds() {
        let text = "a—b";
        // Byte 2 is inside the dash.
        assert_eq!(covered((1, 0, 0), text, (at((1, 0, 0), 0), at((1, 0, 0), 2))), Some(0..1));
        assert_eq!(covered((1, 0, 0), text, (at((0, 0, 0), 9), at((1, 0, 0), 99))), Some(0..5));
        assert_eq!(covered((2, 0, 0), text, (at((0, 0, 0), 0), at((1, 0, 0), 1))), None);
    }

    #[test]
    fn words_and_lines() {
        assert_eq!(word_at("say héllo_1 now", 7), 4..12);
        assert_eq!(word_at("word", 4), 0..4);
        assert_eq!(word_at("a (b)", 2), 2..3);
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(line_at("one\ntwo\nthree", 5), 4..7);
    }
}
