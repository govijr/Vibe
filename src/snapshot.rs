//! Pictures of workspaces for the ⌃Tab cards, and the trackpad pinch that
//! opens them.
//!
//! gpui can't read back what it drew, so a snapshot asks the window server
//! for this window's picture (an app may always capture its own windows; no
//! Screen Recording permission is involved) and crops it to a pane.
//!
//! The pinch: gpui doesn't pass trackpad magnify gestures on, so a local
//! event monitor watches them. Pinching in (fingers together, as in
//! Safari's tab overview) asks for the cards; pinching out puts them away.
//! The monitor only notes the gesture; the window's shell picks it up.
//!
//! Elsewhere than macOS there are no snapshots (the cards show a text
//! preview) and no pinch.

/// A pinch on one of this app's windows: in (`true`) or out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pinch {
    In,
    Out,
}

/// How far a pinch has to go, in total magnification, to count.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const PINCH: f64 = 0.22;

/// Shrink `bgra` (w × h) to fit `max_w` wide, for a card.
pub fn thumbnail(w: u32, h: u32, bgra: Vec<u8>, max_w: u32) -> Option<image::RgbaImage> {
    let img = image::RgbaImage::from_raw(w, h, bgra)?;
    if w <= max_w {
        return Some(img);
    }
    let th = ((h as f64) * (max_w as f64) / (w as f64)).round().max(1.) as u32;
    Some(image::imageops::thumbnail(&img, max_w, th))
}

#[cfg(target_os = "macos")]
// objc's msg_send! checks a cfg this crate doesn't declare.
#[allow(unexpected_cfgs)]
mod mac {
    use std::{cell::Cell, sync::Mutex};

    use block::ConcreteBlock;
    use core_graphics::{
        geometry::{CGPoint, CGRect, CGSize},
        window::{create_image, kCGWindowImageBoundsIgnoreFraming, kCGWindowImageNominalResolution, kCGWindowListOptionIncludingWindow},
    };
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{Pinch, PINCH};

    type Id = *mut Object;

    /// The window server's number for gpui's window.
    pub fn window_number(window: &gpui::Window) -> Option<isize> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        unsafe {
            let view = h.ns_view.as_ptr() as Id;
            let ns_window: Id = msg_send![view, window];
            if ns_window.is_null() {
                return None;
            }
            let n: isize = msg_send![ns_window, windowNumber];
            Some(n)
        }
    }

    /// This window as on screen now, cropped to `rect` (x, y, w, h in
    /// points): BGRA pixels and their size.
    pub fn capture(window: &gpui::Window, rect: (f32, f32, f32, f32)) -> Option<(u32, u32, Vec<u8>)> {
        let number = window_number(window)?;
        let null = CGRect::new(&CGPoint::new(f64::INFINITY, f64::INFINITY), &CGSize::new(0., 0.));
        // Nominal resolution (one pixel per point): plenty for a card, a
        // quarter of the work on a Retina screen.
        let image = create_image(
            null,
            kCGWindowListOptionIncludingWindow,
            number as u32,
            kCGWindowImageBoundsIgnoreFraming | kCGWindowImageNominalResolution,
        )?;
        if image.bits_per_pixel() != 32 {
            return None;
        }
        let (iw, ih, stride) = (image.width(), image.height(), image.bytes_per_row());
        let view_w = f32::from(window.viewport_size().width).max(1.);
        let k = iw as f32 / view_w;
        let x0 = ((rect.0 * k).max(0.) as usize).min(iw);
        let y0 = ((rect.1 * k).max(0.) as usize).min(ih);
        let w = ((rect.2 * k) as usize).min(iw - x0);
        let h = ((rect.3 * k) as usize).min(ih - y0);
        if w < 8 || h < 8 {
            return None;
        }
        let data = image.data();
        let bytes = data.bytes();
        let mut out = Vec::with_capacity(w * h * 4);
        for row in y0..y0 + h {
            let start = row * stride + x0 * 4;
            out.extend_from_slice(bytes.get(start..start + w * 4)?);
        }
        // Premultiplied BGRA, opaque in practice (the window has a solid background).
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Some((w as u32, h as u32, out))
    }

    static PINCHES: Mutex<Vec<(isize, Pinch)>> = Mutex::new(Vec::new());

    thread_local! {
        /// The pinch in progress: how far it's gone, and whether it already counted.
        static ACC: Cell<(f64, bool)> = const { Cell::new((0., false)) };
    }

    /// Start watching pinches (once per app).
    pub fn watch_pinches() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            let handler = ConcreteBlock::new(|event: Id| -> Id {
                const BEGAN: u64 = 1;
                const ENDED: u64 = 8;
                const CANCELLED: u64 = 16;
                let phase: u64 = msg_send![event, phase];
                let m: f64 = msg_send![event, magnification];
                ACC.with(|acc| {
                    let (mut total, mut fired) = acc.get();
                    if phase & BEGAN != 0 {
                        (total, fired) = (0., false);
                    }
                    total += m;
                    // Counts as soon as it's gone far enough, once per gesture.
                    if !fired && total.abs() >= PINCH {
                        fired = true;
                        let win: Id = msg_send![event, window];
                        if !win.is_null() {
                            let n: isize = msg_send![win, windowNumber];
                            let kind = if total < 0. { Pinch::In } else { Pinch::Out };
                            if let Ok(mut p) = PINCHES.lock() {
                                p.push((n, kind));
                            }
                            super::wake_for_pinch();
                        }
                    }
                    if phase & (ENDED | CANCELLED) != 0 {
                        (total, fired) = (0., false);
                    }
                    acc.set((total, fired));
                });
                event
            })
            .copy();
            // NSEventMaskMagnify.
            let mask: u64 = 1 << 30;
            let _: Id = msg_send![class!(NSEvent), addLocalMonitorForEventsMatchingMask: mask handler: &*handler];
            // The monitor keeps it for the life of the app.
            std::mem::forget(handler);
        });
    }

    /// The pinch made on window `number` since last asked, if any.
    pub fn take_pinch(number: isize) -> Option<Pinch> {
        let mut p = PINCHES.lock().ok()?;
        let i = p.iter().rposition(|(n, _)| *n == number)?;
        let kind = p[i].1;
        p.retain(|(n, _)| *n != number);
        Some(kind)
    }
}

static PINCH_WAKERS: std::sync::Mutex<Vec<async_channel::Sender<()>>> = std::sync::Mutex::new(Vec::new());

/// A channel that gets a message whenever a pinch is queued, so the shell
/// can sleep instead of polling for them.
pub fn pinch_signal() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(1);
    PINCH_WAKERS.lock().unwrap().push(tx);
    rx
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wake_for_pinch() {
    if let Ok(mut w) = PINCH_WAKERS.lock() {
        w.retain(|tx| !matches!(tx.try_send(()), Err(async_channel::TrySendError::Closed(_))));
    }
}

#[cfg(target_os = "macos")]
pub use mac::{capture, take_pinch, watch_pinches, window_number};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::Pinch;

    pub fn window_number(_: &gpui::Window) -> Option<isize> {
        None
    }
    pub fn capture(_: &gpui::Window, _: (f32, f32, f32, f32)) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
    pub fn watch_pinches() {}
    pub fn take_pinch(_: isize) -> Option<Pinch> {
        None
    }
}

#[cfg(not(target_os = "macos"))]
pub use other::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_fit_the_width_and_keep_the_shape() {
        let img = thumbnail(800, 400, vec![128; 800 * 400 * 4], 200).unwrap();
        assert_eq!(img.dimensions(), (200, 100));
        let small = thumbnail(100, 50, vec![0; 100 * 50 * 4], 200).unwrap();
        assert_eq!(small.dimensions(), (100, 50), "never made bigger");
        assert!(thumbnail(10, 10, vec![0; 3], 200).is_none(), "short data is refused");
    }
}
