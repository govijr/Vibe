//! A brief wordmark animation the first time the app opens.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{div, prelude::*, Animation, AnimationExt as _, AnyElement, Context, ElementId};

use crate::{app_state::{load_state, save_state}, chat::Gx, theme::{self, px}};

pub(crate) const LOGO_FONT_DATA: &[u8] = include_bytes!("../assets/fonts/vibe-Medium.ttf");

#[derive(Default)]
pub(crate) struct Onboarding;

static CLAIMED: AtomicBool = AtomicBool::new(false);

fn claim_first_run() -> bool {
    if cfg!(test) {
        return false;
    }
    let forced = std::env::var_os("GX_ONBOARDING").is_some_and(|v| v != "0");
    if !forced && load_state("onboarded").is_some() {
        return false;
    }
    !CLAIMED.swap(true, Ordering::Relaxed)
}

impl Gx {
    pub(crate) fn prepare_onboarding(&mut self, _window: &gpui::Window, cx: &mut Context<Self>) {
        if self.onboarding.is_none() && self.shown && self.remote_host.is_none() && claim_first_run() {
            self.onboarding = Some(Onboarding);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1800)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.onboarding.take().is_some() {
                        save_state("onboarded", "1");
                        cx.notify();
                    }
                });
            }).detach();
        }
    }

    pub(crate) fn render_onboarding(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        self.onboarding.as_ref()?;
        let mut mark = div().flex().items_end();
        for (i, letter) in "VIBE".chars().enumerate() {
            let glyph = div()
                .font_family("vibe")
                .text_size(px(120.))
                .line_height(gpui::relative(1.))
                .text_color(gpui::rgb(0x111111))
                .when(i > 0, |d| d.ml(px(-4.)))
                .child(letter.to_string());
            let delay = 120. + 110. * i as f32;
            let total = delay + 720.;
            mark = mark.child(glyph.with_animation(
                ElementId::Name(format!("welcome-letter-{i}").into()),
                Animation::new(Duration::from_millis(total as u64)),
                move |el, t| {
                    let local = ((t * total - delay) / 720.).clamp(0., 1.);
                    el.relative().top(px(46. * (1. - theme::swing(local)))).opacity((local * 1.8).min(1.))
                },
            ));
        }
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let (w, h) = self.window_size;
        let layer = div().id("welcome-animation")
            .absolute().left(gpui::px(-x)).top(gpui::px(-y))
            .w(gpui::px(w)).h(gpui::px(h))
            .bg(gpui::rgb(0xffffff)).occlude()
            .flex().items_center().justify_center().child(mark);
        Some(if self.pane_multi || self.chat_only {
            gpui::deferred(layer).with_priority(1).into_any_element()
        } else {
            layer.into_any_element()
        })
    }
}
