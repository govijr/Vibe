//! The ⌃Tab workspace cards and trackpad swipes between workspaces.

use super::*;

impl Shell {
    /// Open the cards on the next (or previous) workspace, or move along
    /// when they're open.
    pub(super) fn cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = false;
        self.inbox = None;
        match &mut self.cycler {
            Some((order, i)) => {
                let n = order.len().max(1);
                *i = if back { (*i + n - 1) % n } else { (*i + 1) % n };
            }
            None => {
                // What's on screen now (the cards aren't drawn yet).
                self.snap_panes(window, cx);
                let mut order: Vec<u64> = vec![self.focused];
                for id in self.recent.iter().chain(self.views.iter().map(|v| &v.id)) {
                    if !order.contains(id) && self.view(*id).is_some() {
                        order.push(*id);
                    }
                }
                let n = order.len();
                let i = if n < 2 { 0 } else if back { n - 1 } else { 1 };
                self.cycler = Some((order, i));
                window.focus(&self.focus);
            }
        }
        cx.notify();
    }

    /// The cards with the current workspace picked (a pinch, the button).
    pub(crate) fn open_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cycler.is_some() {
            return;
        }
        self.cycle(false, window, cx);
        if let Some((_, i)) = self.cycler.as_mut() {
            *i = 0;
        }
    }

    /// Every few frames: a pinch on this window, and fresh snapshots now and then.
    pub(super) fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pinch) = crate::snapshot::window_number(window).and_then(crate::snapshot::take_pinch) {
            match pinch {
                crate::snapshot::Pinch::In => self.open_cards(window, cx),
                crate::snapshot::Pinch::Out if self.cycler.is_some() => self.cancel_cycler(window, cx),
                crate::snapshot::Pinch::Out => {}
            }
        }
        if self.inbox.is_some() {
            cx.notify();
        }
        let due = self.last_snapshot.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
        if due && window.is_window_active() {
            self.snap_panes(window, cx);
        }
    }

    /// The panes on screen and where, as drawn.
    pub(super) fn pane_rects(&self, window: &Window) -> Vec<(u64, Rect)> {
        let vp = window.viewport_size();
        let area = Rect { x: 0., y: 0., w: f32::from(vp.width), h: f32::from(vp.height) };
        let mut panes = Vec::new();
        if self.zoomed && self.layout.contains(self.focused) {
            panes.push((self.focused, area));
        } else {
            self.layout.layout(area, &mut Vec::new(), &mut panes, &mut Vec::new());
        }
        panes
    }

    /// The web pages on screen. They're native views over everything gx draws.
    pub(super) fn page_rects(&self, window: &Window, cx: &gpui::App) -> Vec<Rect> {
        let mut pages = Vec::new();
        for (id, _) in self.pane_rects(window) {
            let Some(v) = self.view(id) else { continue };
            let gx = v.gx.read(cx);
            pages.extend([gx.browser.page_bounds(), gx.ext_panels.page_bounds()].into_iter().flatten().map(|b| Rect {
                x: f32::from(b.origin.x),
                y: f32::from(b.origin.y),
                w: f32::from(b.size.width),
                h: f32::from(b.size.height),
            }));
        }
        pages
    }

    /// Photograph each pane on screen for its card (skipped while the
    /// switcher or cards cover them). Shrinking happens off the UI thread.
    pub(super) fn snap_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_drawn || self.switcher || self.cycler.is_some() || self.arrow.is_some() {
            return;
        }
        self.last_snapshot = Some(std::time::Instant::now());
        for (id, r) in self.pane_rects(window) {
            let Some((w, h, bgra)) = crate::snapshot::capture(window, (r.x, r.y, r.w, r.h)) else { continue };
            let max_w = (CARD_W * 2.) as u32;
            cx.spawn(async move |this, cx| {
                let thumb = cx.background_executor().spawn(async move { crate::snapshot::thumbnail(w, h, bgra, max_w) }).await;
                let Some(thumb) = thumb else { return };
                let _ = this.update(cx, |this, cx| {
                    let image = std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(thumb)]));
                    if let Some(v) = this.views.iter_mut().find(|v| v.id == id) {
                        if let Some(old) = v.snapshot.replace(image) {
                            this.retired.push(old);
                        }
                    }
                    if this.cycler.is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Where a swipe that starts at `at` can go: the workspaces before and
    /// after that pane's, in the order they were opened (last used would
    /// only ever swap two), past any showing in other panes. None while
    /// something is open over it.
    pub(super) fn swipe_route(&self, at: gpui::Point<gpui::Pixels>, window: &Window, cx: &gpui::App) -> Option<crate::swipe::Route> {
        if self.overlay_drawn || self.dragging.is_some() || !crate::swipe::enabled() {
            return None;
        }
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (from, _) = self.pane_rects(window).into_iter().find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)?;
        if self.view(from)?.gx.read(cx).page_covered(cx) {
            return None;
        }
        let shown = self.shown_ids();
        let order: Vec<u64> = self.views.iter().map(|v| v.id).filter(|id| *id == from || !shown.contains(id)).collect();
        let i = order.iter().position(|id| *id == from)?;
        Some(crate::swipe::Route { from, left: i.checked_sub(1).map(|i| order[i]), right: order.get(i + 1).copied() })
    }

    /// Every scroll event: before the panes see it, and again after. True
    /// if it's part of a swipe, so nothing else should get it.
    pub(super) fn on_swipe(&mut self, ev: &gpui::ScrollWheelEvent, after: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::swipe::{self, Phase, Step};
        let Some(phase) = swipe::phase() else {
            swipe::clear_held();
            return false;
        };
        let moved = ev.delta.pixel_delta(gpx(20.));
        let (dx, dy) = (f32::from(moved.x), f32::from(moved.y));
        if after {
            if !self.swipe.undecided() {
                return false;
            }
            let mut tracker = std::mem::take(&mut self.swipe);
            let began = tracker.judge(dx, dy, swipe::held(), || self.swipe_route(ev.position, window, cx));
            if began {
                // This pane's last look, before the arrow is in the picture.
                self.arrow = None;
                self.snap_panes(window, cx);
            }
            self.swipe = tracker;
            self.place_arrow(window);
            return began;
        }
        swipe::clear_held();
        if phase == Phase::Began && self.swipe.swiping() {
            // The last swipe never heard its fingers lift.
            self.arrow = None;
        }
        match self.swipe.step(phase, dx) {
            Step::Pass => false,
            Step::Swallow => true,
            Step::Moved => {
                self.place_arrow(window);
                true
            }
            Step::Done(target) => {
                if let Some((route, side)) = target {
                    if let Some(to) = route.to(side).filter(|to| self.layout.contains(route.from) && self.view(*to).is_some()) {
                        self.focused = route.from;
                        self.show(to, window, cx);
                    }
                }
                self.fade_arrow(cx);
                true
            }
        }
    }

    /// Put the arrow where the swipe has got to.
    pub(super) fn place_arrow(&mut self, window: &Window) {
        let Some((from, side, progress)) = self.swipe.arrow() else {
            if self.swipe.swiping() {
                self.arrow = None;
            }
            return;
        };
        if self.arrow.as_ref().is_none_or(|a| a.side() != side) {
            let Some((_, r)) = self.pane_rects(window).into_iter().find(|(id, _)| *id == from) else { return };
            self.arrow = crate::swipe::Arrow::new(window, side, (r.x, r.y, r.w, r.h));
            self.arrow_fades += 1;
        }
        if let Some(arrow) = &self.arrow {
            arrow.set(progress);
        }
    }

    pub(super) fn fade_arrow(&mut self, cx: &mut Context<Self>) {
        let Some(arrow) = &self.arrow else { return };
        arrow.fade();
        self.arrow_fades += 1;
        let fade = self.arrow_fades;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::swipe::FADE).await;
            let _ = this.update(cx, |this, _| {
                if this.arrow_fades == fade {
                    this.arrow = None;
                }
            });
        })
        .detach();
    }

    /// Watches scroll events for swipes. Drawn first, so it hears each one
    /// first on the way down and last on the way back up.
    pub(super) fn swipe_watcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |ev: &gpui::ScrollWheelEvent, phase, window, cx| {
                    let after = phase == gpui::DispatchPhase::Bubble;
                    if shell.update(cx, |this, cx| this.on_swipe(ev, after, window, cx)) {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Switch to the picked card.
    pub(super) fn commit_cycler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.cycler.take().and_then(|(order, i)| order.get(i).copied()) {
            Some(id) => self.show(id, window, cx),
            None => self.cancel_cycler(window, cx),
        }
    }

    pub(super) fn cancel_cycler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycler = None;
        if let Some(v) = self.view(self.focused) {
            window.focus(&v.gx.read(cx).focus);
        }
        cx.notify();
    }

    pub(super) fn render_cycler(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((order, picked)) = self.cycler.clone() else { return div().into_any_element() };
        let width = f32::from(window.viewport_size().width);
        let closable = self.views.len() > 1;
        let mut row = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(10.))
            .max_w(px((width - 48.).max(CARD_W + 16.)))
            .max_h_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, id) in order.iter().enumerate() {
            let Some(v) = self.view(*id) else { continue };
            row = row.child(self.render_card(v, i, i == picked, closable, cx));
        }
        row = row.child(self.render_new_card(cx));
        div()
            .id("cycler-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            // A frosted veil over the window, light or dark with the theme.
            .bg(rgba(0xffffffc4))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::actions::NextWorkspace, window, cx| this.cycle(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousWorkspace, window, cx| this.cycle(true, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.cancel_cycler(window, cx),
                    "enter" | "space" => this.commit_cycler(window, cx),
                    "right" | "down" => this.cycle(false, window, cx),
                    "left" | "up" => this.cycle(true, window, cx),
                    "tab" => this.cycle(ev.keystroke.modifiers.shift, window, cx),
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.cancel_cycler(window, cx)))
            .child(row)
            .into_any_element()
    }

    /// One workspace: a picture of it, its badge, and its name below.
    pub(super) fn render_card(&self, v: &View, index: usize, picked: bool, closable: bool, cx: &mut Context<Self>) -> AnyElement {
        let g = v.gx.read(cx);
        let id = v.id;
        let title = g
            .conv.title
            .clone()
            .or_else(|| g.conv.turns.first().map(|t| t.prompt.clone()).filter(|p| !p.trim().is_empty()))
            .unwrap_or_else(|| "New conversation".into());
        let title: String = title.lines().next().unwrap_or_default().to_string();
        let place = g.place.clone();
        let group: SharedString = format!("card-{id}").into();
        let mut thumb = div()
            .relative()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(10.))
            .overflow_hidden()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .child(match &v.snapshot {
                // How it last looked; else a sketch of its conversation.
                Some(shot) => gpui::img(gpui::ImageSource::Render(shot.clone()))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => card_preview(g),
            });
        if g.busy() {
            thumb = thumb.child(div().absolute().top(px(7.)).right(px(7.)).size(px(7.)).rounded_full().bg(rgb(ACCENT)));
        }
        thumb = thumb.child(
            div()
                .absolute()
                .left(px(7.))
                .bottom(px(7.))
                .size(px(26.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0xffffff))
                .border_1()
                .border_color(rgba(0x0000001a))
                .shadow_sm()
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(INK))
                .child(monogram(&g.place, &g.workspace)),
        );
        if closable {
            thumb = thumb.child(
                div()
                    .id(ElementId::NamedInteger("card-close".into(), id))
                    .absolute()
                    .top(px(5.))
                    .left(px(5.))
                    .size(px(18.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0xffffff))
                    .border_1()
                    .border_color(rgba(0x0000001a))
                    .text_size(px(9.))
                    .text_color(rgb(MUTED))
                    .opacity(0.)
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .hover(|s| s.text_color(rgb(INK)))
                    .child("✕")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_workspace(id, window, cx);
                        if let Some((order, i)) = this.cycler.as_mut() {
                            order.retain(|x| *x != id);
                            *i = (*i).min(order.len().saturating_sub(1));
                        }
                        window.focus(&this.focus);
                    })),
            );
        }
        div()
            .id(ElementId::NamedInteger("card".into(), id))
            .group(group)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(CARD_W + 10.))
            .cursor_pointer()
            .child(
                div()
                    .p(px(4.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(picked, |d| d.bg(rgba(0x00000017)).border_color(rgba(0x00000024)))
                    .child(thumb),
            )
            .child(
                div()
                    .w_full()
                    .px_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .text_color(rgb(if picked { INK } else { MUTED }))
                            .when(picked, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(rgb(FAINT))
                            .child(place),
                    ),
            )
            // Pointing at a card picks it; only a real move does, so the
            // pointer resting where the cards appear doesn't.
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                if let Some((_, i)) = this.cycler.as_mut() {
                    if *i != index {
                        *i = index;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some((_, i)) = this.cycler.as_mut() {
                    *i = index;
                }
                this.commit_cycler(window, cx);
            }))
            .into_any_element()
    }

    /// The last card: another workspace in the current folder.
    pub(super) fn render_new_card(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("card-new")
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(CARD_W + 10.))
            .cursor_pointer()
            .child(
                div().p(px(4.)).child(
                    div()
                        .w(px(CARD_W))
                        .h(px(CARD_H))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgba(0x00000014))
                        .bg(rgba(0xffffff99))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(22.))
                        .text_color(rgb(FAINT))
                        .hover(|s| s.bg(rgb(0xffffff)).text_color(rgb(MUTED)))
                        .child("+"),
                ),
            )
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("New workspace"))
            .child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child(crate::keymap::hint("ToggleSwitcher")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.cycler = None;
                let here = this.view(this.focused).map(|v| (v.path.clone(), v.machine.clone()));
                match here {
                    Some((path, None)) if path.is_dir() && path != Path::new("/") => this.new_workspace(path, window, cx),
                    Some((path, Some(host))) => {
                        let id = this.open_view(path, Some(host), window, cx);
                        this.show(id, window, cx);
                    }
                    _ => this.toggle_switcher(window, cx),
                }
            }))
            .into_any_element()
    }
}
