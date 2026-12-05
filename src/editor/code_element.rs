//! Laying out and painting the code editor.

use super::*;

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
        // Even wrapped text can contain a glyph or unbreakable run wider than
        // the viewport. Keep that overflow reachable instead of clipping it.
        let content_width = self.viewport_width.max(self.gutter + width + px(48.));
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
        if caret_x < view.origin.x + self.gutter + px(16.) {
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
    pub(super) fn paint_code_highlights(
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
