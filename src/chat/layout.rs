//! Where the conversation's columns, rail and controls sit.

use super::*;

/// The turn rail: its left edge, and its width with room for a swollen dash.
pub(crate) const RAIL_X: f32 = 26.;

pub(crate) const RAIL_W: f32 = 34.;

/// Space kept clear on each side of the reading column, so text stays off
/// the turn rail and the pane's buttons; less in a pane too narrow for it.
pub(crate) const CHAT_GUTTER: f32 = RAIL_X + RAIL_W + 8.;

pub(crate) const CHAT_GUTTER_NARROW: f32 = 24.;

/// For a chat pane this wide: the content column, the notes margin beside it
/// (0 when it can't fit), and whether there's room for the turn rail.
pub(crate) fn chat_columns(pane: f32) -> (f32, f32, bool) {
    let rail_fits = pane >= 240. + 2. * CHAT_GUTTER;
    let gutter = if rail_fits { CHAT_GUTTER } else { CHAT_GUTTER_NARROW };
    let content = (pane - 2. * gutter).clamp(0., 580.);
    let margin = if pane >= content + 2. * (48. + 220.) { 220. } else { 0. };
    (content, margin, rail_fits)
}

/// How far down its pane a chat's split and close buttons sit: below the top
/// bar in a pane that runs up under it.
pub(crate) fn controls_top(under_bar: bool) -> f32 {
    if under_bar { 44. } else { 8. }
}

/// A terminal pane's controls share its one header line, which sits close
/// under the window bar, as in a terminal app.
pub(crate) fn terminal_controls_top(under_bar: bool) -> f32 {
    if under_bar { 44. } else { 8. }
}

/// The editor header sits just beneath the window bar when it reaches it.
pub(crate) fn editor_header_top(under_bar: bool) -> f32 {
    if under_bar { 38. } else { 2. }
}

/// Content column plus a margin column, so notes sit beside their paragraph.
/// Only the content column takes layout width; the notes hang off its right
/// edge, so the reading column stays centred in the window.
pub(crate) fn row(content: impl IntoElement, margin: Option<AnyElement>) -> AnyElement {
    let w = theme::content_w();
    div()
        .relative()
        .w(px(w))
        .max_w_full()
        .min_w_0()
        .flex_none()
        .child(content)
        .when(theme::margin_w() > 0. && margin.is_some(), |d| {
            d.child(div().absolute().top(px(3.)).left(px(w + 48.)).w(px(theme::margin_w())).children(margin))
        })
        .into_any_element()
}

/// How long after the last key the caret keeps blinking, in ms.
pub(crate) const CARET_BLINK_FOR: u128 = 10_000;

pub(crate) const FLASH_FOR: Duration = Duration::from_secs(5);
