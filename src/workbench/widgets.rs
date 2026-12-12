//! Small pieces the panel draws: chevrons, labels, buttons and empty states.

use super::*;

pub(super) fn chevron(open: bool) -> gpui::Div {
    let icon = svg().path("icons/chevron.svg").size(px(10.)).text_color(rgb(MUTED));
    let icon = if open { icon.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::FRAC_PI_2))) } else { icon };
    div().w(px(12.)).h(px(12.)).flex_none().flex().items_center().justify_center().child(icon)
}

/// A folder name; compacted chains show their slashes faintly.
/// One line of text that ends in "…" when it doesn't fit. gpui measures
/// unwrapped text once, before its width is settled, so `text_ellipsis` on
/// `whitespace_nowrap` text can miss: wrapping clamped to one line truncates
/// at the width the text actually gets.
pub(super) trait OneLineEllipsis: Styled + Sized {
    fn one_line_ellipsis(self) -> Self {
        self.overflow_hidden().whitespace_normal().line_clamp(1).text_ellipsis()
    }
}

impl<E: Styled> OneLineEllipsis for E {}

pub(super) fn dir_label(name: &str) -> gpui::Div {
    let mut row = div().flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.5)).text_color(rgb(INK));
    let parts: Vec<&str> = name.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            row = row.child(div().flex_none().px_0p5().text_color(rgb(FAINT)).child("/"));
        }
        // The last part ends in an ellipsis when the row is too narrow.
        let last = i + 1 == parts.len();
        row = row.child(div().when(last, |d| d.flex_1().min_w_0().one_line_ellipsis()).when(!last, |d| d.flex_none()).child(part.to_string()));
    }
    row
}

pub(super) fn icon_button(id: impl Into<ElementId>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
        .cursor_pointer()
        .child(label)
}

pub(super) fn text_button(id: &'static str, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px_2p5()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgba(0x00000014))
        .text_size(px(11.5))
        .text_color(rgb(BODY))
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.into())
}

pub(super) fn empty_state(text: &str, action: Option<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .pt(px(48.))
        .px_6()
        .text_size(px(12.5))
        .text_color(rgb(FAINT))
        .child(text.to_string())
        .children(action)
        .into_any_element()
}
