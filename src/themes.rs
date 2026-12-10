//! The Theme section of Settings: the built-in looks, the presets, and a
//! Custom theme whose background, text and accent the user picks with a
//! colour square, a hue strip or a hex code.

use std::{cell::Cell, rc::Rc, time::{Duration, Instant}};

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, prelude::*, relative, AnyElement, Bounds, Context, ElementId,
    MouseButton, MouseDownEvent, Pixels, Point,
};

use crate::{
    editor::{Editor, PromptElement},
    theme::{self, from_hsv, px, rgb, rgba, to_hsv, Appearance, Palette},
    app_state::save_state,
    chat::Gx,
    ui::{ACCENT, BODY, HOVER_BG, INK, MUTED},
};

const SLOTS: [&str; 3] = ["Background", "Text", "Accent"];
const LIGHT: Palette = Palette { bg: 0xffffff, fg: INK, accent: ACCENT };
const DARK: Palette = Palette { bg: 0x161618, fg: 0xf2f2f4, accent: 0x7b93ff };
const SQUARE_H: f32 = 132.;

#[derive(Default)]
pub struct Picker {
    /// Which colour of the custom theme is open for picking.
    pub slot: Option<usize>,
    /// Kept apart from the colour so the hue survives dragging to grey.
    pub hsv: (f32, f32, f32),
    pub hex: Editor,
    pub editing_hex: bool,
    /// 0 while dragging in the square, 1 on the hue strip.
    pub drag: Option<usize>,
    /// When a drag last wrote the colours to disk; the write is spaced out,
    /// and the release writes the final one.
    pub saved_at: Option<Instant>,
    bounds: Rc<Cell<[Bounds<Pixels>; 2]>>,
}

impl Gx {
    /// The custom theme, with a hex code still being typed shown live.
    pub fn live_custom_theme(&self) -> Palette {
        let mut p = self.custom_theme;
        if let (true, true, Some(slot)) = (self.settings, self.picker.editing_hex, self.picker.slot) {
            if let Some(c) = theme::parse_hex(&self.picker.hex.text) {
                p.set(slot, c);
            }
        }
        p
    }

    pub fn save_custom_theme(&self) {
        save_state("theme_custom", &self.custom_theme.encode());
        save_state("theme", "custom");
        crate::app_state::publish_theme_change();
    }

    /// Hand the current look to every other pane in the window right away,
    /// rather than leaving them to notice the saved file a second later.
    pub fn broadcast_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_sent = (self.appearance, self.custom_theme);
        cx.emit(crate::shell::ShellEvent::ThemeChanged(self.appearance, self.custom_theme));
    }

    /// A complete hex code being typed counts at once, so closing Settings
    /// without pressing Enter keeps it.
    pub(crate) fn commit_typed_hex(&mut self) {
        let Some(slot) = self.picker.slot else { return };
        if let Some(c) = theme::parse_hex(&self.picker.hex.text) {
            if c != self.custom_theme.get(slot) || self.appearance != Appearance::Custom {
                self.set_custom(slot, c);
                self.picker.hsv = to_hsv(c);
                self.save_custom_theme();
            }
        }
    }

    fn set_custom(&mut self, slot: usize, c: u32) {
        self.custom_theme.set(slot, c);
        self.appearance = Appearance::Custom;
    }

    fn open_slot(&mut self, slot: usize) {
        if self.picker.slot == Some(slot) {
            self.picker.slot = None;
            self.picker.editing_hex = false;
            return;
        }
        let c = self.custom_theme.get(slot);
        self.picker.slot = Some(slot);
        self.picker.hsv = to_hsv(c);
        self.picker.hex.set_text(&format!("#{}", theme::hex(c)));
        self.picker.editing_hex = false;
    }

    /// Enter in the hex field.
    pub fn apply_hex(&mut self) {
        let Some(slot) = self.picker.slot else { return };
        match theme::parse_hex(&self.picker.hex.text) {
            Some(c) => {
                self.set_custom(slot, c);
                self.picker.hsv = to_hsv(c);
                self.save_custom_theme();
            }
            None => self.show_flash("Use a hex colour like #1e88e5"),
        }
        self.picker.hex.set_text(&format!("#{}", theme::hex(self.custom_theme.get(slot))));
        self.picker.editing_hex = false;
    }

    pub fn picker_drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(drag), Some(slot)) = (self.picker.drag, self.picker.slot) else { return };
        let b = self.picker.bounds.get()[drag];
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if w <= 0. || h <= 0. {
            return;
        }
        let x = (f32::from(pos.x - b.origin.x) / w).clamp(0., 1.);
        let y = (f32::from(pos.y - b.origin.y) / h).clamp(0., 1.);
        if drag == 0 {
            self.picker.hsv.1 = x;
            self.picker.hsv.2 = 1. - y;
        } else {
            self.picker.hsv.0 = x.min(0.9999);
        }
        let (h, s, v) = self.picker.hsv;
        let c = from_hsv(h, s, v);
        self.set_custom(slot, c);
        self.picker.hex.set_text(&format!("#{}", theme::hex(c)));
        self.picker.editing_hex = false;
        self.broadcast_theme(cx);
        // Saved now and then while dragging too, so nothing is lost if the
        // release goes unseen; other windows follow from the file.
        if self.picker.saved_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(150)) {
            self.picker.saved_at = Some(Instant::now());
            self.save_custom_theme();
        }
    }

    fn choose_look(&mut self, a: Appearance, cx: &mut Context<Self>) {
        // The first visit to Custom starts from whatever is on screen now.
        if a == Appearance::Custom && crate::app_state::load_state("theme_custom").is_none() {
            if let Some(p) = theme::palette() {
                self.custom_theme = p;
            }
            self.save_custom_theme();
        }
        if a != Appearance::Custom {
            self.picker.slot = None;
            self.picker.editing_hex = false;
        }
        self.set_appearance(a, cx);
    }

    pub fn render_theme_settings(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        const GAP: f32 = 8.;
        let columns = (((width + GAP) / (88. + GAP)).floor() as usize).clamp(1, 6);
        let card_width = ((width - GAP * (columns - 1) as f32) / columns as f32).floor();
        let mut defaults = div().flex().flex_wrap().gap(px(GAP));
        for appearance in [Appearance::System, Appearance::Light, Appearance::Dark, Appearance::Custom] {
            defaults = defaults.child(self.theme_card(appearance, card_width, cx));
        }
        let mut light = div().flex().flex_wrap().gap(px(GAP));
        let mut dark = div().flex().flex_wrap().gap(px(GAP));
        for (i, preset) in theme::PRESETS.iter().enumerate() {
            if preset.palette.is_dark() {
                dark = dark.child(self.theme_card(Appearance::Preset(i), card_width, cx));
            } else {
                light = light.child(self.theme_card(Appearance::Preset(i), card_width, cx));
            }
        }
        let heading = |label: &'static str| div().pt(px(5.)).text_size(px(10.5)).text_color(rgb(MUTED)).child(label);
        let mut picker = div().flex().flex_col().gap(px(8.))
            .child(defaults).child(heading("Light themes")).child(light)
            .child(heading("Dark themes")).child(dark);
        if self.appearance == Appearance::Custom {
            let mut slots = div().flex().flex_wrap().gap(px(8.));
            for i in 0..SLOTS.len() {
                slots = slots.child(self.slot_row(i, cx));
            }
            let mut custom = div()
                .p(px(12.))
                .rounded_lg()
                .bg(rgba(0x00000005))
                .child(slots);
            if self.picker.slot.is_some() {
                custom = custom.child(self.render_picker((width - 24.).clamp(1., 340.), cx));
            }
            picker = picker.child(custom);
        }
        picker.into_any_element()
    }

    pub(crate) fn theme_card(&self, appearance: Appearance, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let active = appearance == self.appearance;
        let preview = match appearance {
            Appearance::System => div().flex().child(theme_preview(LIGHT)).child(theme_preview(DARK)),
            Appearance::Light => theme_preview(LIGHT),
            Appearance::Dark => theme_preview(DARK),
            Appearance::Preset(i) => theme_preview(theme::PRESETS[i].palette),
            Appearance::Custom => theme_preview(self.live_custom_theme()),
        };
        div()
            .id(ElementId::Name(format!("look-{}", appearance.id()).into()))
            .w(px(width))
            .flex_none()
            .p(px(4.))
            .rounded_md()
            .when(active, |d| d.bg(rgba(0x4a6cf712)))
            .hover(|s| s.bg(rgba(if active { 0x4a6cf71e } else { 0x0000000c })))
            .cursor_pointer()
            .child(
                div()
                    .h(px(28.))
                    .flex()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(rgba(0x0000000e))
                    .child(preview.flex_1()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(17.))
                    .px(px(2.))
                    .text_size(px(10.))
                    .text_color(rgb(if active { INK } else { BODY }))
                    .child(appearance.label())
                    .when(active, |d| d.child(div().text_color(rgb(ACCENT)).child("✓"))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_look(appearance, cx)))
    }

    fn slot_row(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let color = self.live_custom_theme().get(i);
        let open = self.picker.slot == Some(i);
        let editing = open && self.picker.editing_hex;
        let swatch = div()
            .size(px(18.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgba(0x00000024))
            .bg(gpui::rgb(color));
        let hex: AnyElement = if editing {
            div()
                .w(px(86.))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(rgb(ACCENT))
                .font_family(crate::platform::MONO_FONT)
                .text_size(px(10.5))
                .line_height(relative(1.4))
                .text_color(rgb(INK))
                .child(PromptElement {
                    view: cx.entity(),
                    placeholder: "#rrggbb".into(),
                    width: px(70.),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
                    caret_on: self.caret_on,
                    caret: rgb(ACCENT).into(),
                    selection: rgba(0x4a6cf733).into(),
                    placeholder_color: rgb(0xc4c4c9).into(),
                    chips: Vec::new(),
                    pick: |g: &Gx| &g.picker.hex,
                    pick_mut: |g: &mut Gx| &mut g.picker.hex,
                    takes_input: self.palette.is_none(),
                })
                .into_any_element()
        } else {
            div()
                .id(ElementId::Name(format!("hex-{i}").into()))
                .w(px(86.))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .font_family(crate::platform::MONO_FONT)
                .text_size(px(10.5))
                .text_color(rgb(BODY))
                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor(gpui::CursorStyle::IBeam)
                .child(format!("#{}", theme::hex(color)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        if this.picker.slot != Some(i) {
                            this.open_slot(i);
                        }
                        this.bench.editing_message = false;
                        this.bench.editing_code = false;
                        this.browser.editing_address = false;
                        this.picker.editing_hex = true;
                        this.picker.hex.select_all();
                        this.touch_caret();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id(ElementId::Name(format!("slot-{i}").into()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(100.))
                    .px_1p5()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(open, |d| d.bg(rgb(HOVER_BG)))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(swatch)
                    .child(div().text_color(rgb(if open { INK } else { BODY })).child(SLOTS[i]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_slot(i);
                        cx.notify();
                    })),
            )
            .child(hex)
    }

    fn render_picker(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let (h, s, v) = self.picker.hsv;
        let bounds = self.picker.bounds.clone();
        let bounds2 = self.picker.bounds.clone();
        let knob = |size: f32| {
            div()
                .absolute()
                .size(px(size))
                .rounded_full()
                .border_2()
                .border_color(gpui::white())
                .shadow_md()
        };
        let square = div()
            .id("picker-square")
            .relative()
            .w(px(width))
            .h(px(SQUARE_H))
            .rounded_lg()
            .bg(gpui::rgb(from_hsv(h, 1., 1.)))
            .cursor(gpui::CursorStyle::Crosshair)
            .child(div().absolute().top_0().left_0().size_full().rounded_lg().bg(linear_gradient(
                90.,
                linear_color_stop(gpui::rgba(0xffffffff), 0.),
                linear_color_stop(gpui::rgba(0xffffff00), 1.),
            )))
            .child(div().absolute().top_0().left_0().size_full().rounded_lg().bg(linear_gradient(
                180.,
                linear_color_stop(gpui::rgba(0x00000000), 0.),
                linear_color_stop(gpui::rgba(0x000000ff), 1.),
            )))
            .child(
                canvas(
                    move |b, _, _| {
                        let mut all = bounds.get();
                        all[0] = b;
                        bounds.set(all);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                knob(14.)
                    .left(px(s * width - 7.))
                    .top(px((1. - v) * SQUARE_H - 7.))
                    .bg(gpui::rgb(from_hsv(h, s, v))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.picker.drag = Some(0);
                    this.picker_drag_to(ev.position, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let mut strip = div().absolute().top_0().left_0().size_full().flex();
        for k in 0..6 {
            let (a, b) = (from_hsv(k as f32 / 6., 1., 1.), from_hsv((k + 1) as f32 / 6., 1., 1.));
            strip = strip.child(
                div()
                    .flex_1()
                    .h_full()
                    .when(k == 0, |d| d.rounded_l_full())
                    .when(k == 5, |d| d.rounded_r_full())
                    .bg(linear_gradient(90., linear_color_stop(gpui::rgb(a), 0.), linear_color_stop(gpui::rgb(b), 1.))),
            );
        }
        let hue = div()
            .id("picker-hue")
            .relative()
            .w(px(width))
            .h(px(12.))
            .cursor_pointer()
            .child(strip)
            .child(
                canvas(
                    move |b, _, _| {
                        let mut all = bounds2.get();
                        all[1] = b;
                        bounds2.set(all);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(knob(16.).left(px(h * width - 8.)).top(px(-2.)).bg(gpui::rgb(from_hsv(h, 1., 1.))))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.picker.drag = Some(1);
                    this.picker_drag_to(ev.position, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        // A few starting points per slot, so a good colour is one click away.
        let slot = self.picker.slot.unwrap_or(0);
        let picks: &[u32] = match slot {
            0 => &[0xffffff, 0xf5efe3, 0xeef2f6, 0x0e1320, 0x161618, 0x111d17, 0x1c1828, 0x000000],
            1 => &[0x1d1d1f, 0x3a3128, 0x1e2833, 0xf2f2f4, 0xd9e0ee, 0xe4e4e4, 0xd5e4d9, 0xffffff],
            _ => &[0x4a6cf7, 0x2f74d0, 0xcf3f68, 0xc0612b, 0xf2a33a, 0x58cf94, 0x3ddc97, 0xb996ff],
        };
        let mut swatches = div().flex().flex_wrap().gap_1p5();
        for (j, &c) in picks.iter().enumerate() {
            swatches = swatches.child(
                div()
                    .id(ElementId::Name(format!("pick-{slot}-{j}").into()))
                    .size(px(18.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgba(0x00000024))
                    .bg(gpui::rgb(c))
                    .cursor_pointer()
                    .hover(|s| s.border_color(rgb(ACCENT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_custom(slot, c);
                        this.picker.hsv = to_hsv(c);
                        this.picker.hex.set_text(&format!("#{}", theme::hex(c)));
                        this.picker.editing_hex = false;
                        this.save_custom_theme();
                        this.broadcast_theme(cx);
                        cx.notify();
                    })),
            );
        }
        crate::ui::swing_in(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .mt(px(12.))
                .child(square)
                .child(hue)
                .child(swatches)
                .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child("Drag to pick, or type a hex code. Saved as you go.")),
            format!("picker-{slot}"),
            6.,
        )
    }
}

// Use the candidate palette directly so previews stay accurate as gx's theme changes.
fn theme_preview(palette: Palette) -> gpui::Div {
    let sidebar = theme::mix(palette.bg, palette.fg, 0.08);
    let muted = theme::mix(palette.bg, palette.fg, 0.38);
    let bar = |width, height, color| {
        div().w(relative(width)).h(px(height)).rounded_full().bg(gpui::rgb(color))
    };

    div()
        .flex()
        .flex_1()
        .min_w_0()
        .bg(gpui::rgb(palette.bg))
        .child(
            div()
                .w(relative(0.27))
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .bg(gpui::rgb(sidebar))
                .child(bar(0.55, 3., palette.accent))
                .child(bar(0.55, 2., muted))
                .child(bar(0.55, 2., muted)),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .justify_center()
                .gap(px(3.))
                .px(px(5.))
                .child(bar(0.68, 3., palette.fg))
                .child(bar(0.90, 2., muted))
                .child(div().flex().gap(px(2.))
                    .children(theme::preset_syntax(palette).unwrap_or([palette.accent; 4]).into_iter().map(|color| div().size(px(4.)).rounded_full().bg(gpui::rgb(color))))),
        )
}
