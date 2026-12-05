//! Side-by-side diff rows and their colours.

use super::*;

pub(super) fn markdown_span_styles(spans: &md::Spans) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let highlights = spans.iter().map(|(range, span)| {
        let style = match span {
            md::Span::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
            md::Span::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
            md::Span::Strike => HighlightStyle {
                strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: Some(rgb(MUTED).into()) }),
                color: Some(rgb(MUTED).into()),
                ..Default::default()
            },
            md::Span::Code => HighlightStyle {
                background_color: Some(rgb(0xf0f0f2).into()),
                color: Some(rgb(0x303035).into()),
                ..Default::default()
            },
            md::Span::Link => HighlightStyle { color: Some(rgb(ACCENT).into()), ..Default::default() },
        };
        (range.clone(), style)
    }).collect();
    crate::chat::normalize(highlights)
}

pub(super) fn byte_size(bytes: usize) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.)
    } else {
        format!("{bytes} B")
    }
}

/// Align each run of additions and removals into a left/right pair.
pub(super) fn align_diff(lines: &[DiffLine]) -> Vec<DiffRow> {
    fn flush(out: &mut Vec<DiffRow>, old: &mut Vec<DiffCell>, new: &mut Vec<DiffCell>) {
        for index in 0..old.len().max(new.len()) {
            out.push(DiffRow::Sides { old: old.get(index).cloned(), new: new.get(index).cloned() });
        }
        old.clear();
        new.clear();
    }
    let mut rows = Vec::new();
    let mut old = Vec::new();
    let mut new = Vec::new();
    for line in lines {
        match line.kind {
            LineKind::Hunk => {
                flush(&mut rows, &mut old, &mut new);
                rows.push(DiffRow::Hunk(line.text.clone()));
            }
            LineKind::Ctx => {
                flush(&mut rows, &mut old, &mut new);
                let old_cell = DiffCell { kind: LineKind::Ctx, number: line.old.unwrap_or_default(), text: line.text.clone() };
                let new_cell = DiffCell { kind: LineKind::Ctx, number: line.new.unwrap_or_default(), text: line.text.clone() };
                rows.push(DiffRow::Sides { old: Some(old_cell), new: Some(new_cell) });
            }
            LineKind::Del => old.push(DiffCell {
                kind: LineKind::Del,
                number: line.old.unwrap_or_default(),
                text: line.text.clone(),
            }),
            LineKind::Add => new.push(DiffCell {
                kind: LineKind::Add,
                number: line.new.unwrap_or_default(),
                text: line.text.clone(),
            }),
        }
    }
    flush(&mut rows, &mut old, &mut new);
    rows
}

/// Reserve enough room for the longest line on either side. Diff rows all
/// have the same width so the virtual list can measure its horizontal extent
/// from any row, including a hunk header.
pub(super) fn diff_content_width(lines: &[DiffLine], viewport_width: f32) -> f32 {
    let columns = lines.iter().map(|line| {
        line.text.chars().map(|ch| if ch == '\t' { 4 } else { 1 }).sum::<usize>()
    }).max().unwrap_or(0);
    // A conservative upper bound for a character at the diff's 11.5px font
    // size also leaves room for wide fallback glyphs and the line-number gutter.
    let side = (viewport_width / 2.).max(58. + columns as f32 * 14.);
    viewport_width + (side - viewport_width / 2.).max(0.)
}

pub(super) fn diff_row(row: &DiffRow, lang: &str, width: f32, content_width: f32, offset: f32) -> AnyElement {
    match row {
        DiffRow::Hunk(text) => div()
            .w(px(content_width))
            .h(px(26.))
            .flex()
            .items_center()
            .px_4()
            .mt_1()
            .bg(rgba(0x4a6cf70a))
            .text_color(rgb(MUTED))
            .whitespace_nowrap()
            .overflow_hidden()
            .child(if text.is_empty() { "⋯".to_string() } else { format!("⋯   {text}") })
            .into_any_element(),
        DiffRow::Sides { old, new } => {
            let side_width = (width / 2.).max(1.);
            div().w(px(content_width)).flex().child(div().relative().left(px(-offset)).w(px(side_width * 2.)).flex().font_family(crate::platform::MONO_FONT)
                .text_size(px(11.5)).line_height(px(20.))
                .child(diff_side(old.as_ref(), lang, side_width, offset))
                .child(diff_side(new.as_ref(), lang, side_width, offset)))
                .into_any_element()
        }
    }
}

pub(super) fn diff_side(cell: Option<&DiffCell>, lang: &str, width: f32, offset: f32) -> AnyElement {
    let Some(cell) = cell else {
        return div().w(px(width)).min_w(px(width)).h(px(22.)).flex_none()
            .border_r_1().border_color(rgba(0x00000008)).into_any_element();
    };
    let (bg, foreground) = match cell.kind {
        LineKind::Add => {
            let (fill, text) = diff_colors(true);
            (Some(fill), text)
        }
        LineKind::Del => {
            let (fill, text) = diff_colors(false);
            (Some(fill), text)
        }
        _ => (None, rgb(0xb5b5bb)),
    };
    let shown = if cell.text.is_empty() { " ".to_string() } else { cell.text.replace('\t', "    ") };
    let highlights: Vec<_> = md::highlight(&shown, lang).into_iter().map(|(range, token)| (range, token_style(token))).collect();
    div().w(px(width)).min_w(px(width)).h(px(22.)).flex_none().flex().items_center().overflow_hidden()
        .whitespace_nowrap().border_r_1().border_color(rgba(0x00000008)).when_some(bg, |d, color| d.bg(color))
        .child(div().w(px(42.)).flex_none().pr_2().flex().justify_end().text_color(foreground).child(cell.number.to_string()))
        .child(div().min_w_0().flex_1().overflow_hidden().text_color(foreground)
            .child(div().relative().left(px(offset)).whitespace_nowrap()
                .child(StyledText::new(SharedString::from(shown)).with_highlights(highlights))))
        .into_any_element()
}

/// Opaque, theme-aware diff colors. The former 7–8% overlays disappeared on
/// custom dark backgrounds, so changed rows now carry their own contrast.
pub(super) fn diff_colors(added: bool) -> (gpui::Rgba, gpui::Rgba) {
    let palette = crate::theme::palette();
    let dark = palette.map_or_else(crate::theme::is_dark, |p| p.is_dark());
    let base = palette.map_or(if dark { 0x161618 } else { 0xffffff }, |p| p.bg);
    let (tone, foreground, strength) = match (dark, added) {
        (true, true) => (0x16843e, 0xb5f4c3, 0.58),
        (true, false) => (0xb53232, 0xffb8b2, 0.52),
        (false, true) => (0x8bd99c, 0x236b35, 0.46),
        (false, false) => (0xf39a94, 0x9a302b, 0.42),
    };
    let fill = crate::theme::mix(base, tone, strength);
    (gpui::rgb(fill), gpui::rgb(foreground))
}
