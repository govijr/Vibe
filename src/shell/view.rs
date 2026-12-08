//! The window's `Render`.

use super::*;

impl Shell {
    /// Every conversation in the window: each workspace's own and the ones
    /// split off beside it.
    pub(super) fn chats(&self, cx: &gpui::App) -> Vec<Entity<Gx>> {
        let mut out = Vec::new();
        for v in &self.views {
            out.push(v.gx.clone());
            out.extend(v.gx.read(cx).split_chats.iter().map(|(_, c)| c.clone()));
        }
        out
    }

    /// Draw every conversation again: a sidebar one of them shows changed size.
    pub(super) fn redraw_chats(&self, cx: &mut Context<Self>) {
        for c in self.chats(cx) {
            c.update(cx, |_, cx| cx.notify());
        }
    }

    /// With the chat history pinned, whether it's open; it shows the focused
    /// conversation's, so it moves there when the keyboard does.
    fn dock_history(&mut self, cx: &mut Context<Self>) -> bool {
        if !sidebar_pinned(Sidebar::History) {
            return false;
        }
        // Every conversation in the window, and the one with the keyboard.
        let mut chats: Vec<Entity<Gx>> = Vec::new();
        let mut focused = None;
        for v in &self.views {
            let g = v.gx.read(cx);
            chats.push(v.gx.clone());
            for (id, c) in &g.split_chats {
                chats.push(c.clone());
                if v.id == self.focused && *id == g.chat_focus {
                    focused = Some(c.clone());
                }
            }
            if v.id == self.focused && focused.is_none() {
                focused = Some(v.gx.clone());
            }
        }
        let Some(focused) = focused else { return false };
        if !chats.iter().any(|c| c.read(cx).sidebar) {
            return false;
        }
        let others: Vec<Entity<Gx>> = chats.into_iter().filter(|c| c.entity_id() != focused.entity_id() && c.read(cx).sidebar).collect();
        let scroll = others.first().map(|c| c.read(cx).history_scroll());
        for c in others {
            c.update(cx, |g, _| g.sidebar = false);
        }
        if !focused.read(cx).sidebar {
            focused.update(cx, |g, _| {
                match scroll {
                    Some(scroll) => g.take_over_history(scroll),
                    None => g.sidebar = true,
                }
                if matches!(g.conv.status, Status::Ready) && !g.busy() {
                    g.refresh_sessions();
                }
            });
        }
        true
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.overlay_drawn = self.switcher || self.cycler.is_some() || self.inbox.is_some() || self.storage.open;
        self.attention = self.attention_count(cx);
        let attention = self.attention;
        let inbox_shown = self.inbox.is_some();
        let vp = window.viewport_size();
        // Pinned sidebars take room on the left, and the panes the rest: the
        // inbox at the edge, then the focused conversation's history.
        let zoom = crate::theme::zoom();
        let history_w = sidebar_width(Sidebar::History) * zoom;
        let inbox_w = history_w;
        let inbox_dock = if inbox_shown && sidebar_pinned(Sidebar::History) { inbox_w } else { 0. };
        let history_dock = if self.dock_history(cx) { history_w } else { 0. };
        let left = (inbox_dock + history_dock).min(f32::from(vp.width) * 0.6);
        let area = Rect { x: left, y: 0., w: f32::from(vp.width) - left, h: f32::from(vp.height) };
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if self.zoomed && self.layout.contains(self.focused) {
            panes.push((self.focused, area));
        } else {
            self.layout.layout(area, &mut Vec::new(), &mut panes, &mut dividers);
        }
        let count = panes.len();
        let navigation_back = !self.navigation.entries.is_empty() && self.navigation.current > 0;
        let navigation_forward = self.navigation.current + 1 < self.navigation.entries.len();
        // Native web views would show through these, so they step aside.
        let settings_open = panes.iter().filter_map(|(id, _)| self.view(*id)).any(|view| {
            let gx = view.gx.read(cx);
            gx.settings || gx.split_chats.iter().any(|(id, child)| {
                let child = child.read(cx);
                child.settings && (gx.chat_tree.contains(*id) || gx.floating_chats.iter().any(|f| f.id == *id && !f.minimized))
            })
        });
        let covered = self.switcher || self.cycler.is_some() || self.storage.open || settings_open;
        let mut root = div().size_full().relative().bg(rgba(0x00000012)).child(self.swipe_watcher(cx));
        for (id, r) in &panes {
            let Some(v) = self.view(*id) else { continue };
            let focused = *id == self.focused;
            let (zoomed, multi) = (self.zoomed, self.shown_ids().len() > 1);
            v.gx.update(cx, |gx, child_cx| {
                let coverage_changed = gx.covered != covered;
                gx.shown = true;
                crate::wake::poke();
                gx.pane = gpui::Bounds::new(gpui::point(gpx(r.x), gpx(r.y)), gpui::size(gpx(r.w), gpx(r.h)));
                gx.pane_focused = focused || count == 1;
                gx.navigation_back = navigation_back;
                gx.navigation_forward = navigation_forward;
                gx.pane_multi = multi;
                gx.pane_zoomed = zoomed;
                gx.inbox_count = attention;
                gx.inbox_shown = inbox_shown;
                gx.dock_left = inbox_dock;
                gx.docked_w = left;
                gx.covered = covered;
                if coverage_changed { child_cx.notify(); }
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
        // The switcher and cards are window-wide overlays. Deferred draws
        // (the history sidebar, the inbox, pane drag handles) paint after the
        // normal tree, so these too must be deferred to stay above them.
        if self.switcher {
            root = root.child(gpui::deferred(self.render_switcher(window, cx)).with_priority(OVERLAY_PRIORITY));
        }
        if self.cycler.is_some() {
            root = root.child(gpui::deferred(self.render_cycler(window, cx)).with_priority(OVERLAY_PRIORITY));
        }
        if self.inbox.is_some() {
            root = root.child(self.render_inbox(window, cx));
        }
        if self.storage.open {
            root = root.child(gpui::deferred(self.render_storage(window, cx)).with_priority(OVERLAY_PRIORITY));
        }
        if let Some(alert) = self.render_agent_alert(cx) {
            root = root.child(gpui::deferred(alert).with_priority(6));
        }
        // Each open sidebar's right edge widens or narrows it. The history's
        // starts past a pinned inbox, and hides under an inbox over it.
        let history_open = self.chats(cx).iter().any(|c| c.read(cx).sidebar);
        let mut edges = Vec::new();
        if inbox_shown {
            edges.push((Sidebar::History, 0., inbox_w));
        }
        if history_open && (!inbox_shown || inbox_dock > 0.) {
            edges.push((Sidebar::History, inbox_dock, history_w));
        }
        for (which, start, w) in edges {
            let edge = start + w;
            let handle = div()
                .id(if which == Sidebar::Inbox { "inbox-edge" } else { "history-edge" })
                .absolute()
                // Just inside the sidebar, so grabbing it isn't a click
                // outside that would close it.
                .left(gpx(edge - 6.))
                .top_0()
                .w(gpx(6.))
                .h(vp.height)
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|s| s.bg(rgba(0x4a6cf722)))
                .when(self.sidebar_drag.is_some_and(|(s, _)| s == which), |d| d.bg(rgba(0x4a6cf733)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.sidebar_drag = Some((which, start));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                );
            root = root.child(gpui::deferred(handle).with_priority(3));
        }
        if self.sidebar_drag.is_some() {
            // Catches the drag wherever the pointer goes.
            let catcher = div()
                .id("sidebar-drag")
                .absolute()
                .inset_0()
                .cursor(CursorStyle::ResizeLeftRight)
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    let Some((which, start)) = this.sidebar_drag else { return };
                    let w = (f32::from(ev.position.x) - start) / zoom;
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.sidebar_drag = None;
                        set_sidebar_width(which, w, true);
                    } else {
                        set_sidebar_width(which, w, false);
                    }
                    this.redraw_chats(cx);
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                        if let Some((which, start)) = this.sidebar_drag.take() {
                            set_sidebar_width(which, (f32::from(ev.position.x) - start) / zoom, true);
                        }
                        this.redraw_chats(cx);
                        cx.notify();
                    }),
                );
            root = root.child(gpui::deferred(catcher).with_priority(4));
        }
        // ⌃Tab from the project switcher, which holds the keyboard itself.
        root.on_action(cx.listener(|this, _: &crate::actions::NavigateBack, window, cx| this.navigate(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::NavigateForward, window, cx| this.navigate(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::NextWorkspace, window, cx| this.cycle(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousWorkspace, window, cx| this.cycle(true, window, cx)))
    }
}
