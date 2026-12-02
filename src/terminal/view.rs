//! Drawing the drawer: panes, headers and mouse reports.

use super::*;

impl Gx {
    /// Drawer under the conversation. `main_w` is the width it gets, in window pixels.
    /// `fill_h`: the height to fill, in points, when a dock sizes it.
    pub fn render_terminal(&mut self, main_w: f32, fill_h: Option<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let zoom = theme::zoom();
        let font_size = FONT_SIZE * zoom;
        let line_h = (font_size * LINE_HEIGHT).round();
        let font = gpui::font(FONT);
        let ts = window.text_system();
        let cell_w = ts.advance(ts.resolve_font(&font), gpui::px(font_size), 'm').map(|s| f32::from(s.width)).unwrap_or(font_size * 0.6);

        let window_h = self.pane_rect(window).3;
        let height = fill_h.unwrap_or_else(|| self.term.height.unwrap_or(260.).clamp(MIN_H, (window_h / zoom - 140.).max(MIN_H)));
        let grid_h = height * zoom - HEADER_H * zoom - 8. * zoom;
        let grid_w = main_w - 2. * PAD_X * zoom;
        self.term.avail_w = grid_w;
        let scale = window.scale_factor();
        for old in self.term.pictures.retired.drain(..) {
            let _ = window.drop_image(old);
        }

        // The tab in front, split into panes.
        let area = crate::shell::Rect { x: 0., y: 0., w: grid_w, h: grid_h };
        let (mut leaves, mut dividers) = (Vec::new(), Vec::new());
        if let Some(g) = self.term.front_group() {
            g.tree.layout(area, &mut Vec::new(), &mut leaves, &mut dividers);
        }
        // A little room around each pane when there are several.
        let inset = if leaves.len() > 1 { 4. * zoom } else { 0. };
        for (id, r) in &mut leaves {
            *r = crate::shell::Rect { x: r.x + inset, y: r.y + inset, w: (r.w - 2. * inset).max(cell_w), h: (r.h - 2. * inset).max(line_h) };
            let cols = ((r.w / cell_w).floor() as usize).max(2);
            let rows = ((r.h / line_h).floor() as usize).max(1);
            if let Some(s) = self.term.by_id_mut(*id) {
                s.logical_cell = (cell_w, line_h);
                s.resize(cols, rows, (cell_w * scale, line_h * scale));
            }
        }

        let header = self.render_terminal_header(cx);
        let active = self.term.active_id();
        let mut panes: Vec<gpui::AnyElement> = Vec::new();
        for (id, r) in leaves.clone() {
            panes.push(self.render_terminal_pane(id, r, active == Some(id), cell_w, line_h, font_size, scale, cx));
        }
        if panes.is_empty() {
            panes.push(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(self.term.error.clone().unwrap_or_else(|| "No shell running".into()))
                    .into_any_element(),
            );
        }
        let lines: Vec<gpui::AnyElement> = dividers
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (path, axis, area) = (d.path.clone(), d.axis, d.area);
                let grab = match d.axis {
                    crate::shell::Axis::Row => crate::shell::Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                    crate::shell::Axis::Column => crate::shell::Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
                };
                div()
                    .id(ElementId::NamedInteger("term-pane-divider".into(), i as u64))
                    .absolute()
                    .left(gpui::px(grab.x))
                    .top(gpui::px(grab.y))
                    .w(gpui::px(grab.w))
                    .h(gpui::px(grab.h))
                    .flex()
                    .justify_center()
                    .items_center()
                    .cursor(match axis {
                        crate::shell::Axis::Row => gpui::CursorStyle::ResizeLeftRight,
                        crate::shell::Axis::Column => gpui::CursorStyle::ResizeUpDown,
                    })
                    .child(
                        div()
                            .bg(rgba(0x0000001a))
                            .when(axis == crate::shell::Axis::Row, |d| d.w(gpui::px(1.)).h_full())
                            .when(axis == crate::shell::Axis::Column, |d| d.h(gpui::px(1.)).w_full()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.term.pane_drag = Some((path.clone(), axis, area));
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element()
            })
            .collect();

        let origin = self.term.grid_origin.clone();
        let divider = div()
            .id("term-divider")
            .absolute()
            .top(px(-3.))
            .left_0()
            .right_0()
            .h(px(6.))
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.term.dragging_divider = true;
                    cx.stop_propagation();
                }),
            );

        div()
            .id("terminal")
            .relative()
            .flex_none()
            .h(px(height))
            .w_full()
            .flex()
            .flex_col()
            .when(fill_h.is_none(), |d| d.border_t_1().border_color(rgba(0x00000014)))
            .bg(rgb(0xfcfcfd))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, window, cx| {
                if this.term.dragging_divider {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.term.dragging_divider = false;
                        return;
                    }
                    let (_, top, _, h) = this.pane_rect(window);
                    this.term.height = Some((top + h - f32::from(ev.position.y)) / theme::zoom());
                    cx.notify();
                }
                // Resizing panes.
                if let Some((path, axis, area)) = this.term.pane_drag.clone() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.term.pane_drag = None;
                        return;
                    }
                    let o = this.term.grid_origin.get();
                    let r = match axis {
                        crate::shell::Axis::Row => (f32::from(ev.position.x - o.x) - area.x) / area.w,
                        crate::shell::Axis::Column => (f32::from(ev.position.y - o.y) - area.y) / area.h,
                    };
                    if let Some(g) = this.term.active_id().and_then(|a| this.term.group_of(a)) {
                        this.term.groups[g].tree.set_ratio(&path, r);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.term.dragging_divider = false;
                    this.term.pane_drag = None;
                }),
            )
            .when(fill_h.is_none(), |d| d.child(divider))
            .child(header)
            .child(
                div()
                    .id("term-grid")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(PAD_X))
                    .overflow_hidden()
                    .cursor(gpui::CursorStyle::IBeam)
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(
                                canvas(move |b: Bounds<Pixels>, _, _| origin.set(b.origin), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                            .children(panes)
                            .children(lines),
                    ),
            )
            .into_any_element()
    }

    /// One pane: a shell's screen, where the mouse selects, scrolls or goes
    /// to the program.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_terminal_pane(
        &mut self,
        id: u64,
        r: crate::shell::Rect,
        active: bool,
        cell_w: f32,
        line_h: f32,
        font_size: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(i) = self.term.index_of(id) else { return div().into_any_element() };
        let focused = self.term.focused && active;
        let grid = render_grid(&mut self.term.tabs[i], focused, cell_w, line_h, font_size, scale, &mut self.term.pictures);
        let origin = self.term.tabs[i].origin.clone();
        let pill = if active { self.render_add_to_chat(cell_w, line_h, r.w, cx) } else { None };
        let input_entity = cx.entity().clone();
        let entity = input_entity.downgrade();
        let focus = self.focus.clone();
        div()
            .id(ElementId::NamedInteger("term-pane".into(), id))
            .absolute()
            .left(gpui::px(r.x))
            .top(gpui::px(r.y))
            .w(gpui::px(r.w))
            .h(gpui::px(r.h))
            .overflow_hidden()
            .child(canvas(
                move |b: Bounds<Pixels>, _, _| origin.set(b.origin),
                move |bounds, _, window, cx| {
                    if focused {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, input_entity.clone()), cx);
                    }
                    // The pane's ordinary mouse-move handler only sees hovered events.
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(s) = this.term.by_id_mut(id) {
                                if s.selection_pointer.is_none() {
                                    return;
                                }
                                let changed = if ev.pressed_button == Some(MouseButton::Left) {
                                    s.selection_pointer = Some(ev.position);
                                    s.extend_selection(ev.position)
                                } else {
                                    s.finish_selection()
                                };
                                if changed {
                                    cx.notify();
                                }
                            }
                        });
                    });
                },
            ).absolute().size_full())
            .child(grid)
            .children(pill)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            if this.report_mouse(id, ev.position, Some(MouseButton::Left), true, ev.modifiers, cell_w, line_h) {
                                cx.notify();
                                return;
                            }
                            if let Some(s) = this.term.by_id_mut(id) {
                                let mut t = s.term.lock();
                                let (point, side) = s.selection_point(ev.position, &t);
                                let kind = match ev.click_count {
                                    2 => SelectionType::Semantic,
                                    3 => SelectionType::Lines,
                                    _ => SelectionType::Simple,
                                };
                                t.selection = Some(Selection::new(kind, point, side));
                                drop(t);
                                s.selection_pointer = Some(ev.position);
                                s.sel_last = Some((point, side));
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            this.report_mouse(id, ev.position, Some(MouseButton::Middle), true, ev.modifiers, cell_w, line_h);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            this.report_mouse(id, ev.position, Some(MouseButton::Right), true, ev.modifiers, cell_w, line_h);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, _| {
                            this.report_mouse(id, ev.position, Some(MouseButton::Middle), false, ev.modifiers, cell_w, line_h);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, _| {
                            this.report_mouse(id, ev.position, Some(MouseButton::Right), false, ev.modifiers, cell_w, line_h);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, _| {
                        if !this.term.by_id(id).is_some_and(|s| s.selection_pointer.is_some()) {
                            this.report_mouse(id, ev.position, ev.pressed_button, true, ev.modifiers, cell_w, line_h);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                            if this.term.by_id_mut(id).is_some_and(|s| s.finish_selection()) {
                                cx.notify();
                            } else {
                                this.report_mouse(id, ev.position, Some(MouseButton::Left), false, ev.modifiers, cell_w, line_h);
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.term.by_id_mut(id).is_some_and(|s| s.finish_selection()) {
                                cx.notify();
                            }
                        }),
                    )
                    .on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, _, cx| {
                        let moved = ev.delta.pixel_delta(gpui::px(line_h));
                        // Sideways isn't the terminal's: it may be a swipe between workspaces.
                        if moved.x.abs() > moved.y.abs() {
                            return;
                        }
                        let delta = f32::from(moved.y) / line_h;
                        cx.stop_propagation();
                        if delta == 0. {
                            return;
                        }
                        let cell = this.screen_cell(id, ev.position, cell_w, line_h);
                        if let Some(s) = this.term.by_id_mut(id) {
                            let mode = *s.term.lock().mode();
                            let mouse = mode.intersects(TermMode::MOUSE_MODE) && !ev.modifiers.shift;
                            let alternate = mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL);
                            if s.selection_pointer.is_some() || !(mouse || alternate) {
                                s.program_scroll = 0.;
                                if s.scroll_viewport(delta) {
                                    if s.selection_pointer.is_some() {
                                        s.selection_pointer = Some(ev.position);
                                        s.extend_selection(ev.position);
                                    }
                                    cx.notify();
                                }
                                return;
                            }
                            s.program_scroll += delta;
                            let lines = s.program_scroll.trunc() as i32;
                            if lines == 0 {
                                return;
                            }
                            s.program_scroll -= lines as f32;
                            let n = lines.unsigned_abs().min(10);
                            if mouse {
                                // The wheel as mouse buttons 4 and 5.
                                if let Some((col, row)) = cell {
                                    let button = if lines > 0 { 64 } else { 65 };
                                    for _ in 0..n {
                                        if let Some(b) = mouse_bytes(mode, button, col, row, true, ev.modifiers) {
                                            s.write(b);
                                        }
                                    }
                                }
                            } else {
                                // Full-screen programs (less, man) scroll with arrow keys.
                                let app = mode.contains(TermMode::APP_CURSOR);
                                let key: &'static [u8] = match (lines > 0, app) {
                                    (true, true) => b"\x1bOA",
                                    (true, false) => b"\x1b[A",
                                    (false, true) => b"\x1bOB",
                                    (false, false) => b"\x1b[B",
                                };
                                for _ in 0..n {
                                    s.write(key);
                                }
                            }
                        }
                    }))
            .into_any_element()
    }

    /// The cell under `pos` on screen (scrollback not counted), for mouse reports.
    pub(super) fn screen_cell(&self, id: u64, pos: Point<Pixels>, cell_w: f32, line_h: f32) -> Option<(usize, usize)> {
        let s = self.term.tabs.iter().find(|s| s.id == id)?;
        let o = s.origin.get();
        let x = f32::from(pos.x - o.x).max(0.);
        let y = f32::from(pos.y - o.y).max(0.);
        let (cols, rows) = s.size;
        Some((((x / cell_w) as usize).min(cols.saturating_sub(1)), ((y / line_h) as usize).min(rows.saturating_sub(1))))
    }

    /// Send a mouse press, release or move to a program that turned on mouse
    /// reporting. False when it didn't (or Shift is held, which always
    /// selects text), so the caller selects instead.
    pub(super) fn report_mouse(
        &mut self,
        id: u64,
        pos: Point<Pixels>,
        button: Option<MouseButton>,
        pressed: bool,
        mods: gpui::Modifiers,
        cell_w: f32,
        line_h: f32,
    ) -> bool {
        if mods.shift {
            return false;
        }
        let cell = self.screen_cell(id, pos, cell_w, line_h);
        let Some(s) = self.term.by_id_mut(id) else { return false };
        let mode = *s.term.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        let Some((col, row)) = cell else { return true };
        let code = match button {
            Some(MouseButton::Left) => 0,
            Some(MouseButton::Middle) => 1,
            Some(MouseButton::Right) => 2,
            Some(_) => return true,
            None => 3,
        };
        // A move is a press with 32 added: with a button held (drag) or without (motion).
        let moving = s.mouse_last.is_some_and(|(_, _, b)| b == code) && pressed || button.is_none();
        let wanted = if !moving {
            true
        } else if button.is_some() {
            mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        } else {
            mode.contains(TermMode::MOUSE_MOTION)
        };
        if moving && s.mouse_last == Some((col, row, code)) {
            return true;
        }
        if wanted {
            let b = if moving { code + 32 } else { code };
            if let Some(bytes) = mouse_bytes(mode, b, col, row, pressed, mods) {
                s.write(bytes);
            }
        }
        s.mouse_last = if pressed { Some((col, row, code)) } else { None };
        s.term.lock().selection = None;
        true
    }

    pub(super) fn render_terminal_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut tabs = div().flex().items_center().gap_0p5().min_w_0().overflow_hidden();
        let front = self.term.active_id().and_then(|a| self.term.group_of(a));
        for (gi, g) in self.term.groups.iter().enumerate() {
            let Some(s) = self.term.tabs.iter().find(|s| s.id == g.focus) else { continue };
            let on = front == Some(gi);
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            let panes = leaves.len();
            let (focus, gid) = (g.focus, s.id);
            let group: SharedString = format!("term-tab-{gid}").into();
            tabs = tabs.child(
                div()
                    .id(ElementId::NamedInteger("term-tab".into(), gid))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pr_1()
                    .h(px(22.))
                    .rounded_md()
                    .text_size(px(11.5))
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .hover(|d| d.text_color(rgb(INK)))
                    .cursor_pointer()
                    .children(s.command.as_ref().map(|_| {
                        let color = match (s.exited, s.exit_code) {
                            (false, _) => ACCENT,
                            (true, Some(0)) => 0x2f7d32,
                            _ => 0xc0392b,
                        };
                        div().size(px(6.)).rounded_full().bg(rgb(color))
                    }))
                    .when(s.remote.is_some() && s.exited, |d| d.child(
                        div().text_size(px(10.)).text_color(rgb(FAINT)).child("Closed"),
                    ))
                    .child(div().max_w(px(160.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.title.clone()))
                    // How many panes the tab is split into.
                    .when(panes > 1, |d| d.child(div().text_size(px(10.)).text_color(rgb(FAINT)).child(format!("{panes}"))))
                    .child(
                        div()
                            .id(ElementId::NamedInteger("term-tab-close".into(), gid))
                            .size(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_size(px(9.))
                            .text_color(rgb(FAINT))
                            .opacity(if on { 1. } else { 0. })
                            .group_hover(group, |d| d.opacity(1.))
                            .hover(|d| d.text_color(rgb(INK)))
                            .child("✕")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // The whole tab: every pane in it.
                                for id in &leaves {
                                    if let Some(i) = this.term.index_of(*id) {
                                        this.close_terminal_tab(i);
                                    }
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.term.focus_session(focus);
                        this.term.focused = true;
                        cx.notify();
                    })),
            );
        }
        let split_in_front = self.term.front_group().is_some_and(|g| matches!(g.tree, crate::shell::Node::Split { .. }));
        let split = |this: &Self, key: &'static str, icon: &'static str, axis: crate::shell::Axis| {
            this.topbar_icon(key, icon, false, false).on_click(cx.listener(move |this, _, _, cx| {
                this.split_terminal(axis);
                this.term.focused = true;
                cx.notify();
            }))
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_size(px(13.))
                .text_color(rgb(MUTED))
                .hover(|d| d.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor_pointer()
                .child(label)
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(HEADER_H))
            .flex_none()
            .px(px(PAD_X - 6.))
            .child(self.tool_grip(crate::docks::Tool::Terminal))
            .child(div().pl_1().pr_1().text_size(px(11.)).text_color(rgb(FAINT)).child("Terminal"))
            .child(tabs)
            .child(button("term-new", "+").on_click(cx.listener(|this, _, _, cx| {
                this.new_terminal_tab();
                cx.notify();
            })))
            .child(div().flex_1())
            .child(split(self, "term-split-right", "icons/split-right.svg", crate::shell::Axis::Row))
            .child(split(self, "term-split-down", "icons/split-down.svg", crate::shell::Axis::Column))
            // Close the pane with the keyboard, when the tab has several.
            .when(split_in_front, |d| {
                d.child(self.topbar_icon("term-close-pane", "icons/close.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                    let i = this.term.active;
                    this.close_terminal_tab(i);
                    cx.notify();
                })))
            })
            .child(button("term-hosts", "Hosts").w(px(44.)).flex_none().text_size(px(11.))
                .on_click(cx.listener(|this, _, _, cx| this.open_remote_hosts(cx))))
            .child(button("term-hide", "⌄").on_click(cx.listener(|this, _, _, cx| {
                this.term.open = false;
                this.term.focused = false;
                cx.notify();
            })))
            .into_any_element()
    }
}
