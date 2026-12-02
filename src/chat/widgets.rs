//! Small pieces the conversation draws: plans, mention chips, highlights.

use super::*;

pub(crate) fn render_plan(entries: &[PlanEntry]) -> AnyElement {
    let done = entries.iter().filter(|e| e.status == "completed").count();
    let mut col = div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(13.))
        .line_height(relative(1.5))
        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(format!("Plan  ·  {done} of {}", entries.len())));
    for e in entries {
        let (mark, mark_color, text_color) = match e.status.as_str() {
            "completed" => ("✓", 0x9fb59f, FAINT),
            "in_progress" => ("●", ACCENT, INK),
            _ => ("○", FAINT, BODY),
        };
        let mut text = div().text_color(rgb(text_color)).child(e.content.clone());
        if e.status == "completed" {
            text = text.line_through();
        }
        col = col.child(div().flex().gap_2().child(div().w(px(12.)).flex_none().text_color(rgb(mark_color)).child(mark)).child(text));
    }
    row(col, None)
}

/// The icon for a kind of mention: the file's own, a folder, a chat bubble or a command.
pub(crate) fn mention_icon(kind: Kind, name: &str) -> AnyElement {
    match kind {
        Kind::File => file_icons::icon(name).into_any_element(),
        Kind::Folder => div().w(px(16.)).flex().justify_center().child(line_icon("icons/files.svg", MUTED)).into_any_element(),
        Kind::Chat => div().w(px(16.)).flex().justify_center().child(line_icon("icons/chat.svg", MUTED)).into_any_element(),
        Kind::Command | Kind::Skill | Kind::Action => div().w(px(16.)).flex().justify_center().child(line_icon("icons/slash.svg", MUTED)).into_any_element(),
    }
}

/// Attachments as compact chips: the file's icon (or the image itself) and its name.
pub(crate) fn render_chips(items: &[Attachment], removable: Option<()>, cx: &mut Context<Gx>) -> AnyElement {
    let mut line = div().flex().flex_wrap().gap_1p5();
    for (i, a) in items.iter().enumerate() {
        let name = a.name();
        let mut chip = div()
            .id(ElementId::NamedInteger("chip".into(), i as u64))
            .group("chip")
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(28.))
            .pl(px(6.))
            .pr_2()
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x0000000f))
            .bg(rgb(0xf6f6f7))
            .text_size(px(12.5))
            .line_height(px(16.))
            .text_color(rgb(INK));
        chip = match a {
            Attachment::Image { image, .. } => {
                chip.child(gpui::img(image.clone()).size(px(18.)).rounded(px(4.)).object_fit(gpui::ObjectFit::Cover))
            }
            Attachment::File { path } if path.is_dir() => chip.child(mention_icon(Kind::Folder, &name)),
            Attachment::File { .. } => chip.child(mention_icon(Kind::File, &name)),
            Attachment::Chat { .. } => chip.child(mention_icon(Kind::Chat, &name)),
            Attachment::Text { .. } => chip.child(div().w(px(16.)).flex().justify_center().child(line_icon("icons/terminal.svg", MUTED))),
        };
        chip = chip.child(div().max_w(px(200.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(name));
        if removable.is_some() {
            chip = chip.child(
                div()
                    .id(ElementId::NamedInteger("unattach".into(), i as u64))
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .hover(|s| s.bg(rgba(0x00000012)).text_color(rgb(INK)))
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.attachments.len() {
                            this.attachments.remove(i);
                        }
                        cx.notify();
                    })),
            );
        }
        line = line.child(swing_in(chip, format!("chip-{i}-{}", a.name()), 4.));
    }
    line.into_any_element()
}

pub(crate) fn span_styles(spans: &md::Spans) -> Vec<(Range<usize>, HighlightStyle)> {
    spans
        .iter()
        .map(|(r, s)| {
            let style = match s {
                md::Span::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
                md::Span::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
                md::Span::Strike => HighlightStyle {
                    strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: Some(rgb(MUTED).into()) }),
                    color: Some(rgb(MUTED).into()),
                    ..Default::default()
                },
                md::Span::Code => HighlightStyle {
                    background_color: Some(rgb(0xf5f5f7).into()),
                    color: Some(rgb(0x2c2c30).into()),
                    ..Default::default()
                },
                md::Span::Link => HighlightStyle { color: Some(rgb(ACCENT).into()), ..Default::default() },
            };
            (r.clone(), style)
        })
        .collect()
}

pub(crate) fn token_style(tok: md::Tok) -> HighlightStyle {
    color(match tok {
        md::Tok::Keyword => 0x8e3ab8,
        md::Tok::Str => 0x2f7d32,
        md::Tok::Comment => 0xa0a0a5,
        md::Tok::Number => 0xb5541c,
        md::Tok::Type => 0x2b6cb0,
    })
}

/// GPUI wants highlight ranges sorted and non-overlapping; split overlaps so later
/// styles win where they cover the same text.
pub(crate) fn normalize(highlights: Vec<(Range<usize>, HighlightStyle)>) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut points: Vec<usize> = highlights.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    points.sort_unstable();
    points.dedup();
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for w in points.windows(2) {
        let seg = w[0]..w[1];
        let mut style: Option<HighlightStyle> = None;
        for (r, s) in &highlights {
            if r.start <= seg.start && seg.end <= r.end {
                style = Some(match style {
                    Some(prev) => prev.highlight(*s),
                    None => *s,
                });
            }
        }
        if let Some(s) = style {
            out.push((seg, s));
        }
    }
    out
}
