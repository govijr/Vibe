//! Shared look: the palette, menus, buttons, icons and animations used
//! across gx's views.

pub(crate) mod icons;

use gpui::{
    div, prelude::*, svg, Animation, AnimationExt as _, App, ElementId, HighlightStyle, Window,
};

use std::time::Duration;

use gpui::{linear_color_stop, linear_gradient};

use crate::theme::{self, px, rgb, rgba};

// ---------- palette ----------
pub(crate) const INK: u32 = 0x1d1d1f;
pub(crate) const BODY: u32 = 0x3a3a3c;
pub(crate) const MUTED: u32 = 0x8a8a8e;
pub(crate) const FAINT: u32 = 0xc7c7cc;
pub(crate) const ACCENT: u32 = 0x4a6cf7;
pub(crate) const LIME: u32 = 0xe2f86b;
pub(crate) const HOVER_BG: u32 = 0xf2f2f4;
pub(crate) const DANGER: u32 = 0xc0392b;

/// A dark shadow plus a faint theme-coloured halo keeps floating panes
/// distinct even against a black or custom-coloured workspace.
pub(crate) fn floating_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow {
            color: gpui::rgba(0x00000055).into(),
            offset: gpui::point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
        },
        gpui::BoxShadow {
            color: rgba(0x00000018).into(),
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
        },
    ]
}

pub(crate) fn fade_in(el: impl IntoElement + Styled + 'static, id: String) -> impl IntoElement {
    swing_in(el, id, 10.)
}

/// Fade in while rising `dist` points, swinging a hair past and settling.
pub(crate) fn swing_in(el: impl IntoElement + Styled + 'static, id: String, dist: f32) -> impl IntoElement {
    el.with_animation(
        ElementId::Name(id.into()),
        // gpui wants eased progress within 0–1, so the overshoot is applied here.
        Animation::new(Duration::from_millis(SWING_MS)),
        move |el, t| {
            let d = theme::swing(t);
            el.relative().top(px(dist * (1. - d))).opacity((t * 2.2).min(1.))
        },
    )
}

/// Slide in from the side by `dist` points (negative: from the left), with the same swing.
pub(crate) fn swing_x(el: impl IntoElement + Styled + 'static, id: String, dist: f32) -> impl IntoElement {
    el.with_animation(
        ElementId::Name(id.into()),
        Animation::new(Duration::from_millis(SWING_MS)),
        move |el, t| {
            let d = theme::swing(t);
            el.relative().left(px(dist * (1. - d))).opacity((t * 2.2).min(1.))
        },
    )
}

/// The page colour at some opacity.
pub(crate) fn page_alpha(a: f32) -> gpui::Hsla {
    let mut c: gpui::Hsla = rgb(0xffffff).into();
    c.a = a;
    c
}

/// A band of page colour: `solid` 1 for a flat fill, 0 to fade out along `angle`.
pub(crate) fn page_fade(angle: f32, solid: f32) -> gpui::Background {
    linear_gradient(angle, linear_color_stop(page_alpha(1.), 0.), linear_color_stop(page_alpha(solid), 1.))
}

/// Where the top bar's left buttons start, past the traffic lights, and the
/// lights' centre line, in window points (they don't zoom).
pub(crate) const LIGHTS_W: f32 = 82.;

pub(crate) const LIGHTS_Y: f32 = 19.;

/// Empty top bar space that acts like a native title bar: a double-click
/// zooms the window to fill the screen and back (or minimizes, if that's
/// what macOS is set to do). Windows and Linux keep their own title bars.
pub(crate) fn titlebar_space(d: gpui::Div) -> gpui::Div {
    d.on_mouse_down(gpui::MouseButton::Left, |ev, window, _| {
        if cfg!(target_os = "macos") && ev.click_count == 2 {
            window.titlebar_double_click();
        }
    })
}

/// Pins a sidebar open beside the panes, or lets it float over them again.
pub(crate) fn pin_button(id: &'static str, pinned: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(svg().path(if pinned { "icons/pinned.svg" } else { "icons/pin.svg" }).size(px(14.)).text_color(rgb(if pinned { INK } else { MUTED })))
}

/// How long every open, switch and reveal takes.
pub(crate) const SWING_MS: u64 = 340;

/// The working dot at `opacity`. `Gx::tick` blinks it twice a second: a
/// repeating gpui animation would redraw the whole window every display
/// frame for as long as the agent works.
pub(crate) fn working_dot(opacity: f32) -> impl IntoElement {
    div().size(px(6.)).rounded_full().bg(rgb(ACCENT)).opacity(opacity)
}

pub(crate) fn menu_panel() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_1p5()
        .rounded_xl()
        .bg(rgba(0xffffffee))
        .border_1()
        .border_color(rgba(0x0000000d))
        .shadow_lg()
        .text_size(px(12.5))
}

pub(crate) fn menu_row(id: ElementId, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1p5()
        .rounded_md()
        .text_color(rgb(if active { INK } else { BODY }))
        .when(active, |d| d.bg(rgb(HOVER_BG)))
        .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
        .cursor_pointer()
}

/// Attachment chips. With `removable`, each gets a × that drops it.
/// A small line icon for menus and chips.
pub(crate) fn line_icon(path: &'static str, color: u32) -> gpui::Svg {
    svg().path(path).size(px(14.)).flex_none().text_color(rgb(color))
}

/// A centered disclosure icon; unlike a text glyph it shares the same
/// vertical alignment in every font and at every interface scale.
pub(crate) fn disclosure_chevron(color: u32, angle: f32) -> gpui::Div {
    div().size(px(10.)).flex_none().flex().items_center().justify_center().child(
        line_icon("icons/chevron.svg", color).size(px(10.))
            .with_transformation(gpui::Transformation::rotate(gpui::radians(angle))),
    )
}

pub(crate) fn dropdown_chevron(color: u32) -> gpui::Div {
    disclosure_chevron(color, std::f32::consts::FRAC_PI_2)
}

pub(crate) fn button(
    id: ElementId,
    label: String,
    c: u32,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .text_size(px(13.))
        .text_color(rgb(c))
        .px_2()
        .py_0p5()
        .rounded_md()
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label)
        .on_click(on_click)
}

pub(crate) fn color(c: u32) -> HighlightStyle {
    HighlightStyle { color: Some(rgb(c).into()), ..Default::default() }
}
