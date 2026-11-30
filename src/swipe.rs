//! Two-finger sideways swipes between workspaces, like Chrome's back and
//! forward: an arrow slides in from the edge as the fingers move, and
//! letting go past the threshold switches.
//!
//! The first few points of a gesture decide whose it is. One that's mostly
//! vertical, or over something that can still scroll that way (see `keep`),
//! is left alone to its end. Once it's a swipe, nothing underneath sees it,
//! nor the glide after the fingers lift: gpui's scroll areas would turn
//! that into vertical scrolling, in the workspace just switched to.
//!
//! Web views get their own scroll events, so a swipe over a page is still
//! the page's back and forward. They also sit above everything gpui draws,
//! so the arrow is a native view above them.
//!
//! macOS only: elsewhere gpui doesn't say when the fingers lift.

use std::cell::Cell;

use gpui::{canvas, prelude::*, Bounds, DispatchPhase, IntoElement, Pixels, Point, ScrollHandle, ScrollWheelEvent};

/// Points of movement before a gesture is judged.
const SLOP: f32 = 8.;
/// Points of movement that switch on release.
const THRESHOLD: f32 = 120.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Began,
    Changed,
    Ended,
    Cancelled,
    /// The glide after the fingers lift.
    Momentum,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    /// Fingers moving right: the previous workspace, its arrow on the left.
    Left,
    Right,
}

impl Side {
    fn of(dx: f32) -> Side {
        if dx > 0. { Side::Left } else { Side::Right }
    }
}

/// Where a swipe can go from its workspace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub from: u64,
    pub left: Option<u64>,
    pub right: Option<u64>,
}

impl Route {
    pub fn to(&self, side: Side) -> Option<u64> {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    /// No gesture, or one that isn't a swipe.
    #[default]
    Idle,
    Undecided(f32, f32),
    Swiping(f32, Route),
    /// The swipe is over; its glide may still be arriving.
    Gliding,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    /// Not a swipe: let it through.
    Pass,
    /// Part of a swipe, with nothing to do.
    Swallow,
    Moved,
    /// The fingers lifted: switch, if it went far enough.
    Done(Option<(Route, Side)>),
}

#[derive(Default)]
pub struct Tracker(State);

impl Tracker {
    /// Each event, before anything under the pointer sees it.
    pub fn step(&mut self, phase: Phase, dx: f32) -> Step {
        if phase == Phase::Began {
            self.0 = State::Undecided(0., 0.);
            return Step::Pass;
        }
        match (self.0, phase) {
            (State::Swiping(x, route), Phase::Changed) => {
                self.0 = State::Swiping(x + dx, route);
                Step::Moved
            }
            (State::Swiping(x, route), Phase::Ended) => {
                let x = x + dx;
                self.0 = State::Gliding;
                let side = Side::of(x);
                Step::Done((x.abs() >= THRESHOLD && route.to(side).is_some()).then_some((route, side)))
            }
            (State::Swiping(..), Phase::Cancelled) => {
                self.0 = State::Gliding;
                Step::Done(None)
            }
            (State::Swiping(..) | State::Gliding, Phase::Momentum) => Step::Swallow,
            (State::Undecided(..), Phase::Ended | Phase::Cancelled | Phase::Momentum) => {
                self.0 = State::Idle;
                Step::Pass
            }
            _ => Step::Pass,
        }
    }

    /// The same event once everything under the pointer has seen it. True
    /// if that makes it a swipe. `held`: something there can scroll that way.
    pub fn judge(&mut self, dx: f32, dy: f32, held: bool, route: impl FnOnce() -> Option<Route>) -> bool {
        let State::Undecided(x, y) = self.0 else { return false };
        let (x, y) = (x + dx, y + dy);
        if held {
            self.0 = State::Idle;
        } else if x.abs() + y.abs() < SLOP {
            self.0 = State::Undecided(x, y);
        } else if x.abs() > 2. * y.abs() {
            self.0 = match route().filter(|r| r.to(Side::of(x)).is_some()) {
                Some(route) => State::Swiping(x, route),
                None => State::Idle,
            };
        } else {
            self.0 = State::Idle;
        }
        self.swiping()
    }

    pub fn undecided(&self) -> bool {
        matches!(self.0, State::Undecided(..))
    }

    pub fn swiping(&self) -> bool {
        matches!(self.0, State::Swiping(..))
    }

    /// The arrow to draw: its workspace, its side, and how far along it is
    /// (1 switches on release).
    pub fn arrow(&self) -> Option<(u64, Side, f32)> {
        let State::Swiping(x, route) = self.0 else { return None };
        let side = Side::of(x);
        route.to(side)?;
        Some((route.from, side, (x.abs() / THRESHOLD).min(1.)))
    }
}

// ---------- what keeps a gesture ----------

thread_local! {
    /// Something under the pointer can scroll the way this event goes.
    static HELD: Cell<bool> = const { Cell::new(false) };
}

pub fn clear_held() {
    HELD.with(|h| h.set(false));
}

pub fn held() -> bool {
    HELD.with(Cell::get)
}

/// Whether content that has moved by `offset` (0 at the left end, down to
/// `-max` at the right) can move `dx` further.
fn can_scroll(offset: f32, max: f32, dx: f32) -> bool {
    if dx > 0. { offset < -0.5 } else { dx < 0. && offset > 0.5 - max }
}

/// Marks events `can` claims. An invisible element, so it takes no room.
fn keep(can: impl Fn(Point<Pixels>, f32, Bounds<Pixels>, Bounds<Pixels>) -> bool + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let clip = window.content_mask().bounds;
            window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    let dx = f32::from(ev.delta.pixel_delta(gpui::px(20.)).x);
                    if can(ev.position, dx, bounds, clip) {
                        HELD.with(|h| h.set(true));
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Goes beside a sideways scroller, which then keeps the gestures it can use.
pub fn keep_for(handle: ScrollHandle) -> impl IntoElement {
    keep(move |at, dx, _, _| {
        handle.bounds().contains(&at) && can_scroll(f32::from(handle.offset().x), f32::from(handle.max_offset().width), dx)
    })
}

/// The same for a list, whose handle doesn't count its sideways overflow.
pub fn keep_for_list(handle: gpui::UniformListScrollHandle) -> impl IntoElement {
    keep(move |at, dx, _, _| {
        let state = handle.0.borrow();
        let view = state.base_handle.bounds();
        let content = state.last_item_size.map(|s| s.contents.width).unwrap_or_default();
        let max = f32::from(content - view.size.width).max(0.);
        view.contains(&at) && can_scroll(f32::from(state.base_handle.offset().x), max, dx)
    })
}

/// For a scroller with no handle: goes inside what it scrolls, and compares
/// that with the part showing.
pub fn keep_for_content() -> impl IntoElement {
    keep(|at, dx, content, clip| {
        let offset = f32::from(content.left() - clip.left());
        clip.contains(&at) && content.contains(&at) && can_scroll(offset, f32::from(content.size.width - clip.size.width).max(0.), dx)
    })
}

// ---------- macOS ----------

#[cfg(target_os = "macos")]
// objc's msg_send! checks a cfg this crate doesn't declare.
#[allow(unexpected_cfgs)]
mod mac {
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use objc::{class, msg_send, runtime::{Object, BOOL, NO, YES}, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{Phase, Side};

    type Id = *mut Object;

    /// The disc's radius, and how much of it shows past the edge.
    const RADIUS: f64 = 66.;
    const SHOWS: f64 = 60.;
    const ICON: f64 = 34.;

    /// The phase of the scroll event being handled. None for a mouse wheel,
    /// which has none.
    pub fn phase() -> Option<Phase> {
        const SCROLL_WHEEL: usize = 22;
        unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let event: Id = msg_send![app, currentEvent];
            if event.is_null() {
                return None;
            }
            let kind: usize = msg_send![event, type];
            if kind != SCROLL_WHEEL {
                return None;
            }
            let momentum: usize = msg_send![event, momentumPhase];
            if momentum != 0 {
                return Some(Phase::Momentum);
            }
            let phase: usize = msg_send![event, phase];
            match phase {
                1 => Some(Phase::Began),
                // Moving, or resting in place.
                2 | 4 => Some(Phase::Changed),
                8 => Some(Phase::Ended),
                16 => Some(Phase::Cancelled),
                _ => None,
            }
        }
    }

    /// "Swipe between pages" with two fingers, in Trackpad settings. Chrome
    /// and Safari follow it too.
    pub fn enabled() -> bool {
        let on: BOOL = unsafe { msg_send![class!(NSEvent), isSwipeTrackingFromScrollEventsEnabled] };
        on != NO
    }

    /// The disc and its arrow, in a view that clips them to a pane's edge.
    pub struct Arrow {
        clip: Id,
        disc: Id,
        icon: Id,
        side: Side,
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(&CGPoint::new(x, y), &CGSize::new(w, h))
    }

    impl Arrow {
        /// An arrow on one side of `pane` (x, y, w, h in window points).
        pub fn new(window: &gpui::Window, side: Side, pane: (f32, f32, f32, f32)) -> Option<Arrow> {
            let handle = HasWindowHandle::window_handle(window).ok()?;
            let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
            let (px, py, pw, ph) = (pane.0 as f64, pane.1 as f64, pane.2 as f64, pane.3 as f64);
            let size = 2. * RADIUS;
            let x = match side {
                Side::Left => px,
                Side::Right => px + pw - SHOWS,
            };
            let top = py + (ph - size) / 2.;
            unsafe {
                let parent = h.ns_view.as_ptr() as Id;
                let flipped: BOOL = msg_send![parent, isFlipped];
                let y = if flipped != NO { top } else { f64::from(f32::from(window.viewport_size().height)) - top - size };

                let clip: Id = msg_send![class!(NSView), alloc];
                let clip: Id = msg_send![clip, initWithFrame: rect(x, y, SHOWS, size)];
                let _: () = msg_send![clip, setWantsLayer: YES];
                let layer: Id = msg_send![clip, layer];
                let _: () = msg_send![layer, setMasksToBounds: YES];

                let disc: Id = msg_send![class!(NSView), alloc];
                let disc: Id = msg_send![disc, initWithFrame: rect(0., 0., size, size)];
                let _: () = msg_send![disc, setWantsLayer: YES];
                let layer: Id = msg_send![disc, layer];
                let _: () = msg_send![layer, setCornerRadius: RADIUS];
                // Dark grey with a faint rim, so it shows on black too.
                let fill: Id = msg_send![class!(NSColor), colorWithWhite: 0.14f64 alpha: 0.96f64];
                let fill: *mut std::ffi::c_void = msg_send![fill, CGColor];
                let _: () = msg_send![layer, setBackgroundColor: fill];
                let rim: Id = msg_send![class!(NSColor), colorWithWhite: 1.0f64 alpha: 0.16f64];
                let rim: *mut std::ffi::c_void = msg_send![rim, CGColor];
                let _: () = msg_send![layer, setBorderColor: rim];
                let _: () = msg_send![layer, setBorderWidth: 1.0f64];

                let name = match side {
                    Side::Left => c"arrow.left",
                    Side::Right => c"arrow.right",
                };
                let name: Id = msg_send![class!(NSString), stringWithUTF8String: name.as_ptr()];
                let nil: Id = std::ptr::null_mut();
                let image: Id = msg_send![class!(NSImage), imageWithSystemSymbolName: name accessibilityDescription: nil];
                // In the middle of the part that shows.
                let middle = match side {
                    Side::Left => size - SHOWS / 2.,
                    Side::Right => SHOWS / 2.,
                };
                let icon: Id = msg_send![class!(NSImageView), alloc];
                let icon: Id = msg_send![icon, initWithFrame: rect(middle - ICON / 2., RADIUS - ICON / 2., ICON, ICON)];
                let _: () = msg_send![icon, setImage: image];
                // NSImageScaleProportionallyUpOrDown.
                let _: () = msg_send![icon, setImageScaling: 3usize];
                let white: Id = msg_send![class!(NSColor), whiteColor];
                let _: () = msg_send![icon, setContentTintColor: white];

                let _: () = msg_send![disc, addSubview: icon];
                let _: () = msg_send![clip, addSubview: disc];
                let arrow = Arrow { clip, disc, icon, side };
                arrow.set(0.);
                // Last in, so above the web views.
                let _: () = msg_send![parent, addSubview: clip];
                Some(arrow)
            }
        }

        pub fn side(&self) -> Side {
            self.side
        }

        /// Draw it `progress` (0 to 1) of the way. It's all the way in by
        /// halfway, then firms up, and is solid once letting go switches.
        pub fn set(&self, progress: f32) {
            let p = progress.clamp(0., 1.) as f64;
            let out = 1. - (p * 2.).min(1.);
            let x = match self.side {
                Side::Left => SHOWS - 2. * RADIUS - SHOWS * out,
                Side::Right => SHOWS * out,
            };
            let armed = p >= 1.;
            unsafe {
                let _: () = msg_send![self.disc, setFrameOrigin: CGPoint::new(x, 0.)];
                let _: () = msg_send![self.disc, setAlphaValue: if armed { 1. } else { 0.4 + 0.4 * p }];
                let _: () = msg_send![self.icon, setAlphaValue: if armed { 1.0f64 } else { 0.6 }];
            }
        }

        /// Fade away. Drop it after `FADE`.
        pub fn fade(&self) {
            unsafe {
                let animator: Id = msg_send![self.clip, animator];
                let _: () = msg_send![animator, setAlphaValue: 0.0f64];
            }
        }
    }

    impl Drop for Arrow {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![self.clip, removeFromSuperview];
                for view in [self.icon, self.disc, self.clip] {
                    let _: () = msg_send![view, release];
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{enabled, phase, Arrow};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::{Phase, Side};

    pub fn phase() -> Option<Phase> {
        None
    }

    pub fn enabled() -> bool {
        false
    }

    pub struct Arrow(Side);

    impl Arrow {
        pub fn new(_: &gpui::Window, _: Side, _: (f32, f32, f32, f32)) -> Option<Arrow> {
            None
        }
        pub fn side(&self) -> Side {
            self.0
        }
        pub fn set(&self, _: f32) {}
        pub fn fade(&self) {}
    }
}

#[cfg(not(target_os = "macos"))]
pub use other::*;

/// How long an arrow takes to fade (AppKit's default animation).
pub const FADE: std::time::Duration = std::time::Duration::from_millis(260);

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: Route = Route { from: 2, left: Some(1), right: Some(3) };

    /// One event as the shell handles it.
    fn event(t: &mut Tracker, phase: Phase, dx: f32, dy: f32, held: bool, route: Route) -> Step {
        let step = t.step(phase, dx);
        if step == Step::Pass {
            t.judge(dx, dy, held, || Some(route));
        }
        step
    }

    #[test]
    fn a_long_swipe_switches_and_its_glide_is_swallowed() {
        for (dx, side) in [(30., Side::Left), (-30., Side::Right)] {
            let mut t = Tracker::default();
            assert_eq!(event(&mut t, Phase::Began, dx, 0., false, ROUTE), Step::Pass);
            assert!(t.swiping());
            for _ in 0..4 {
                assert_eq!(event(&mut t, Phase::Changed, dx, 5., false, ROUTE), Step::Moved);
            }
            assert_eq!(t.arrow(), Some((2, side, 1.)));
            assert_eq!(event(&mut t, Phase::Ended, 0., 0., false, ROUTE), Step::Done(Some((ROUTE, side))));
            assert_eq!(event(&mut t, Phase::Momentum, dx, 0., false, ROUTE), Step::Swallow);
            assert_eq!(event(&mut t, Phase::Momentum, dx, 0., false, ROUTE), Step::Swallow);
            // The next gesture is judged afresh.
            assert_eq!(event(&mut t, Phase::Began, 0., 20., false, ROUTE), Step::Pass);
            assert_eq!(event(&mut t, Phase::Momentum, 0., 20., false, ROUTE), Step::Pass);
        }
    }

    #[test]
    fn short_returned_and_cancelled_swipes_stay_put() {
        let mut t = Tracker::default();
        event(&mut t, Phase::Began, 50., 0., false, ROUTE);
        assert_eq!(event(&mut t, Phase::Ended, 0., 0., false, ROUTE), Step::Done(None));
        event(&mut t, Phase::Began, 150., 0., false, ROUTE);
        event(&mut t, Phase::Changed, -120., 0., false, ROUTE);
        assert_eq!(event(&mut t, Phase::Ended, 0., 0., false, ROUTE), Step::Done(None));
        event(&mut t, Phase::Began, 150., 0., false, ROUTE);
        assert_eq!(event(&mut t, Phase::Cancelled, 0., 0., false, ROUTE), Step::Done(None));
        assert_eq!(event(&mut t, Phase::Momentum, 9., 0., false, ROUTE), Step::Swallow);
    }

    #[test]
    fn vertical_and_held_gestures_are_left_alone_to_their_end() {
        for (dy, held) in [(20., false), (0., true)] {
            let mut t = Tracker::default();
            event(&mut t, Phase::Began, 20., dy, held, ROUTE);
            for phase in [Phase::Changed, Phase::Changed, Phase::Ended, Phase::Momentum] {
                assert_eq!(event(&mut t, phase, 90., 0., false, ROUTE), Step::Pass);
                assert!(!t.swiping());
            }
        }
    }

    #[test]
    fn no_arrow_where_there_is_no_workspace() {
        let last = Route { from: 2, left: Some(1), right: None };
        let mut t = Tracker::default();
        event(&mut t, Phase::Began, -50., 0., false, last);
        assert!(!t.swiping());
        // Started the other way, then turned round past the start.
        event(&mut t, Phase::Began, 50., 0., false, last);
        event(&mut t, Phase::Changed, -250., 0., false, last);
        assert_eq!(t.arrow(), None);
        assert_eq!(event(&mut t, Phase::Ended, 0., 0., false, last), Step::Done(None));
    }

    #[test]
    fn scrollers_keep_only_what_they_can_use() {
        assert!(!can_scroll(0., 0., 5.) && !can_scroll(0., 0., -5.), "nothing overflows");
        assert!(can_scroll(0., 100., -5.) && !can_scroll(0., 100., 5.), "at the left end");
        assert!(can_scroll(-100., 100., 5.) && !can_scroll(-100., 100., -5.), "at the right end");
        assert!(!can_scroll(-50., 100., 0.), "a vertical event");
    }
}
