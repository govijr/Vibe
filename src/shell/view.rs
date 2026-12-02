//! The window's `Render`.

use super::*;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.overlay_drawn = self.switcher || self.cycler.is_some() || self.inbox.is_some();
        self.attention = self.attention_count(cx);
        let attention = self.attention;
        let inbox_shown = self.inbox.is_some();
        let vp = window.viewport_size();
        let area = Rect { x: 0., y: 0., w: f32::from(vp.width), h: f32::from(vp.height) };
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if self.zoomed && self.layout.contains(self.focused) {
            panes.push((self.focused, area));
        } else {
            self.layout.layout(area, &mut Vec::new(), &mut panes, &mut dividers);
        }
        let count = panes.len();
        // Native web views would show through these, so they step aside.
        let covered = self.switcher || self.cycler.is_some();
        let mut root = div().size_full().relative().bg(rgba(0x00000012)).child(self.swipe_watcher(cx));
        for (id, r) in &panes {
            let Some(v) = self.view(*id) else { continue };
            let focused = *id == self.focused;
            let (zoomed, multi) = (self.zoomed, self.shown_ids().len() > 1);
            v.gx.update(cx, |gx, _| {
                gx.shown = true;
                crate::wake::poke();
                gx.pane = gpui::Bounds::new(gpui::point(gpx(r.x), gpx(r.y)), gpui::size(gpx(r.w), gpx(r.h)));
                gx.pane_focused = focused || count == 1;
                gx.pane_multi = multi;
                gx.pane_zoomed = zoomed;
                gx.inbox_count = attention;
                gx.inbox_shown = inbox_shown;
                gx.covered = covered;
            });
            let id = *id;
            root = root.child(
                div()
                    .absolute()
                    .left(gpx(r.x))
                    .top(gpx(r.y))
                    .w(gpx(r.w))
                    .h(gpx(r.h))
                    .overflow_hidden()
                    .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                        if this.focused != id {
                            this.set_focus(id, window, cx);
                        }
                    }))
                    .child(v.gx.clone()),
            );
        }
        // Views out of the layout stop drawing their web views.
        let shown: Vec<u64> = panes.iter().map(|p| p.0).collect();
        for v in &self.views {
            if !shown.contains(&v.id) && v.gx.read(cx).shown {
                v.gx.update(cx, |gx, _| {
                    gx.shown = false;
                    gx.browser.hide();
                });
            }
        }
        for (i, d) in dividers.iter().enumerate() {
            let (path, axis, area) = (d.path.clone(), d.axis, d.area);
            // A wider strip than the line, so it's easy to grab.
            let grab = match d.axis {
                Axis::Row => Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                Axis::Column => Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
            };
            root = root.child(
                div()
                    .id(ElementId::NamedInteger("pane-divider".into(), i as u64))
                    .absolute()
                    .left(gpx(grab.x))
                    .top(gpx(grab.y))
                    .w(gpx(grab.w))
                    .h(gpx(grab.h))
                    .cursor(match d.axis {
                        Axis::Row => CursorStyle::ResizeLeftRight,
                        Axis::Column => CursorStyle::ResizeUpDown,
                    })
                    .hover(|s| s.bg(rgba(0x4a6cf722)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dragging = Some((path.clone(), axis, area));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        if let Some((_, axis, _)) = &self.dragging {
            // Catches the drag wherever the pointer goes, over panes or not.
            root = root.child(
                div()
                    .id("pane-drag")
                    .absolute()
                    .inset_0()
                    .cursor(match axis {
                        Axis::Row => CursorStyle::ResizeLeftRight,
                        Axis::Column => CursorStyle::ResizeUpDown,
                    })
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let Some((path, axis, area)) = this.dragging.clone() else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.dragging = None;
                        } else {
                            let r = match axis {
                                Axis::Row => (f32::from(ev.position.x) - area.x) / area.w,
                                Axis::Column => (f32::from(ev.position.y) - area.y) / area.h,
                            };
                            this.layout.set_ratio(&path, r);
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = None;
                            cx.notify();
                        }),
                    ),
            );
        }
        if !covered && crate::updates::showing(cx) {
            // The panes place their pages as they paint, so look again after
            // that, and move the notice if a page opened, moved or closed.
            let shell = cx.entity();
            root = root
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let pages = shell.read(cx).page_rects(window, cx);
                            if pages != shell.read(cx).pages {
                                let shell = shell.clone();
                                window.on_next_frame(move |_, cx| {
                                    shell.update(cx, |this, cx| {
                                        this.pages = pages;
                                        cx.notify();
                                    })
                                });
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
                .children(crate::updates::render_notice((area.w, area.h), &self.pages, cx));
        }
        if self.switcher {
            root = root.child(self.render_switcher(window, cx));
        }
        if self.cycler.is_some() {
            root = root.child(self.render_cycler(window, cx));
        }
        if self.inbox.is_some() {
            root = root.child(self.render_inbox(window, cx));
        }
        // ⌃Tab from the project switcher, which holds the keyboard itself.
        root.on_action(cx.listener(|this, _: &crate::actions::NextWorkspace, window, cx| this.cycle(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousWorkspace, window, cx| this.cycle(true, window, cx)))
    }
}
