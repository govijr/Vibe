//! Pieces the cards share: the overlay and settings rows.

use super::*;

impl Gx {
    /// A card over the window, dimming what's behind. In a split window it
    /// still sits in the middle of the window (it acts on this pane), drawn
    /// above every pane rather than clipped to this one.
    pub(crate) fn overlay(&self, card: AnyElement, top: Option<f32>) -> AnyElement {
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let (w, h) = self.window_size;
        let scrim = div()
            .absolute()
            .left(gpui::px(-x))
            .top(gpui::px(-y))
            .w(gpui::px(w))
            .h(gpui::px(h))
            .flex()
            .justify_center()
            .map(|d| match top {
                Some(top) => d.items_start().pt(px(top)).bg(rgba(0x0000000a)),
                None => d.items_center().occlude().bg(gpui::rgba(0x00000029)),
            })
            .child(card);
        // A split pane is clipped to its own area; deferred, the card
        // escapes that and sits over the whole window.
        if self.settings {
            gpui::deferred(scrim).with_priority(7).into_any_element()
        } else if self.pane_multi || self.chat_only {
            gpui::deferred(scrim).with_priority(1).into_any_element()
        } else {
            scrim.into_any_element()
        }
    }
}

/// A built-in tool's row in Settings → Tools: name, a line about it, On/Off.
pub(super) fn builtin_row(id: &str, title: &str, detail: String, on: bool, cx: &mut Context<Gx>, set: fn(&mut Gx, bool)) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(38.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_color(rgb(BODY)).child(title.to_string()))
                        .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("built in")),
                )
                .child(div().text_size(px(11.)).text_color(rgb(FAINT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail)),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(segment(ElementId::Name(format!("{id}-on").into()), "On", on).on_click(cx.listener(move |this, _, _, cx| {
                    set(this, true);
                    cx.notify();
                })))
                .child(segment(ElementId::Name(format!("{id}-off").into()), "Off", !on).on_click(cx.listener(move |this, _, _, cx| {
                    set(this, false);
                    cx.notify();
                }))),
        )
}

pub(super) fn editor_setting_row<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    current: T,
    options: &[(&str, T)],
    cx: &mut Context<Gx>,
    set: fn(&mut crate::workbench::EditorSettings, T),
) -> gpui::Div {
    use crate::workbench::EditorSettings;
    let mut choices = div().flex().gap_1().flex_wrap();
    for (index, &(name, value)) in options.iter().enumerate() {
        choices = choices.child(segment(ElementId::NamedInteger(id.into(), index as u64), name, value == current)
            .on_click(cx.listener(move |_, _, _, cx| {
                let mut settings = *cx.global::<EditorSettings>();
                let previous = settings;
                set(&mut settings, value);
                if settings != previous {
                    settings.persist();
                    cx.set_global(settings);
                }
            })));
    }
    settings_row(label).child(choices)
}

pub(super) fn settings_row(label: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .min_h(px(28.))
        .gap_3()
        .child(div().w(px(138.)).flex_none().text_color(rgb(BODY)).child(label))
}

pub(super) fn settings_section() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .mt(px(18.))
}

pub(super) fn settings_heading(label: &'static str) -> gpui::Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(BODY))
        .child(label)
}

pub(super) fn segment(id: ElementId, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(8.))
        .py(px(3.))
        .rounded_md()
        .text_color(rgb(if active { INK } else { MUTED }))
        .when(active, |d| d.bg(rgb(HOVER_BG)))
        .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.to_string())
}

pub(super) fn short_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", (n as f64 / 1000.).round()),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}
