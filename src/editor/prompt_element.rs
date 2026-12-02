//! Laying out and painting the prompt box.

use super::*;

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
