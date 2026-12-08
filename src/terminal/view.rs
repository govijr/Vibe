//! Drawing the drawer: panes, headers and mouse reports.

use super::*;

impl Gx {
    pub(crate) fn set_floating_terminal_rect(&mut self, id: u64, rect: crate::shell::Rect) {
        if let Some(pane) = self.term.floating.iter_mut().find(|pane| pane.id == id && !pane.minimized) { pane.rect = rect; }
    }

    pub(crate) fn focus_floating_terminal(&mut self, id: u64, window: &mut Window) {
        self.term.focus_floating_session(id);
        self.term.focused = true;
        window.focus(&self.focus);
    }

    fn float_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.term.by_id(id).is_none() || self.term.floating.iter().any(|pane| pane.id == id) { return; }
        let (_, _, w, h) = self.pane_rect(window);
        let offset = self.term.floating.len() as f32 * 24.;
        if self.term.dock_front.is_none() { self.term.dock_front = self.term.active_id(); }
        self.term.floating.push(FloatingTerminal {
            id,
            rect: crate::shell::Rect { x: 80. + offset, y: 90. + offset, w: (w * 0.48).clamp(320., 640.), h: (h * 0.65).clamp(240., 620.) },
            minimized: false,
        });
        self.term.focus_floating_session(id);
        self.term.focused = true;
        window.focus(&self.focus);
        cx.notify();
    }

    pub(crate) fn floating_terminal_focused(&self) -> bool {
        self.term.active_id().is_some_and(|id| self.term.floating.iter().any(|pane| pane.id == id && !pane.minimized))
    }

    pub(crate) fn move_floating_terminal(&mut self, ev: &MouseMoveEvent, window: &Window) -> bool {
        let Some((id, start, rect)) = self.term.floating_drag else { return false };
        if !ev.dragging() { self.term.floating_drag = None; return false; }
        let (_, _, w, h) = self.pane_rect(window);
        if let Some(pane) = self.term.floating.iter_mut().find(|pane| pane.id == id) {
            pane.rect.x = (rect.x + f32::from(ev.position.x - start.x)).clamp(0., (w - 80.).max(0.));
            pane.rect.y = (rect.y + f32::from(ev.position.y - start.y)).clamp(35., (h - 40.).max(35.));
        }
        true
    }

    pub(crate) fn stop_floating_terminal_drag(&mut self) { self.term.floating_drag = None; }

    /// Draw each detached shell from the same session used by the terminal tab.
    pub(crate) fn render_floating_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>, mut chip_index: usize) -> Vec<gpui::AnyElement> {
        let zoom = theme::zoom();
        let font_size = FONT_SIZE * zoom;
        let line_h = (font_size * LINE_HEIGHT).round();
        let font = gpui::font(FONT);
        let ts = window.text_system();
        let cell_w = ts.advance(ts.resolve_font(&font), gpui::px(font_size), 'm').map(|s| f32::from(s.width)).unwrap_or(font_size * 0.6);
        let scale = window.scale_factor();
        let mut elements = Vec::new();
        for pane in self.term.floating.clone() {
            let id = pane.id;
            let Some(session) = self.term.by_id(id) else { continue };
            let Identity { icon, name, .. } = identity(session);
            if pane.minimized {
                let bottom = 12. + chip_index as f32 * 54.;
                chip_index += 1;
                elements.push(div().id(ElementId::NamedInteger("floating-terminal-chip".into(), id))
                    .absolute().right(px(14.)).bottom(px(bottom)).px_3().h(px(30.))
                    .flex().items_center().gap_2().rounded_md().bg(rgb(0xffffff)).shadow_md()
                    .text_size(px(11.)).text_color(rgb(INK)).cursor_pointer()
                    .child(crate::ui::line_icon(icon, MUTED)).child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(pane) = this.term.floating.iter_mut().find(|pane| pane.id == id) { pane.minimized = false; }
                        this.term.focus_floating_session(id);
                        this.term.focused = true;
                        window.focus(&this.focus);
                        cx.notify();
                    })).into_any_element());
                continue;
            }
            let r = pane.rect;
            let pad = 8. * zoom;
            let header = 34. * zoom;
            let grid_rect = crate::shell::Rect { x: pad, y: header, w: (r.w - 2. * pad).max(cell_w), h: (r.h - header - pad).max(line_h) };
            if let Some(session) = self.term.by_id_mut(id) {
                session.logical_cell = (cell_w, line_h);
                session.resize(((grid_rect.w / cell_w).floor() as usize).max(2), ((grid_rect.h / line_h).floor() as usize).max(1), (cell_w * scale, line_h * scale));
                session.refresh_front();
            }
            let active = self.term.active_id() == Some(id);
            let grid = self.render_terminal_pane(id, grid_rect, active, cell_w, line_h, font_size, scale, cx);
            let title = div().id(ElementId::NamedInteger("floating-terminal-title".into(), id))
                .absolute().top_0().left_0().right_0().h(px(34.)).px_2().flex().items_center().gap_1().cursor(gpui::CursorStyle::OpenHand)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.term.floating_drag = Some((id, ev.position, r));
                    this.term.focus_floating_session(id);
                    this.term.focused = true;
                    window.focus(&this.focus);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(crate::ui::line_icon(icon, MUTED))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(rgb(MUTED)).child(name))
                .child(self.topbar_icon("floating-terminal-minimize", "icons/minimize-pane.svg", false, false).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(pane) = this.term.floating.iter_mut().find(|pane| pane.id == id) { pane.minimized = true; }
                    if this.term.active_id() == Some(id) { this.term.focused = false; }
                    cx.notify();
                })))
                .child(self.topbar_icon("floating-terminal-dock", "icons/restore.svg", false, false).on_click(cx.listener(move |this, _, window, cx| {
                    this.term.floating.retain(|pane| pane.id != id);
                    this.term.focus_session(id);
                    this.make_room(crate::docks::Tool::Terminal);
                    this.term.open = true;
                    this.term.focused = true;
                    window.focus(&this.focus);
                    cx.notify();
                })));
            let resize_handles = self.floating_resize_handles(crate::chat::FloatingPaneKind::Terminal, id, r, cx);
            elements.push(div().id(ElementId::NamedInteger("floating-terminal".into(), id))
                .absolute().left(gpui::px(r.x)).top(gpui::px(r.y)).w(gpui::px(r.w)).h(gpui::px(r.h))
                .rounded_lg().overflow_hidden().bg(rgb(0xfcfcfd)).border_1().border_color(rgba(0x00000038)).shadow(crate::ui::floating_shadow())
                .occlude()
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                    this.term.focus_session(id);
                    this.term.focused = true;
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child(grid).child(title).children(resize_handles).into_any_element());
        }
        elements
    }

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
        let in_toolbar = self.active_tool_tab() == Some(crate::docks::Tool::Terminal);
        let pane_tabs = self.pane_kind == crate::chat::PaneKind::Terminal;
        let grid_h = height * zoom - if in_toolbar && !pane_tabs { 0. } else { HEADER_H * zoom } - 8. * zoom;
        let grid_w = main_w - 2. * PAD_X * zoom;
        self.term.avail_w = grid_w;
        let scale = window.scale_factor();
        for old in self.term.pictures.retired.drain(..) {
            let _ = window.drop_image(old);
        }

        // The tab in front, split into panes.
        let area = crate::shell::Rect { x: 0., y: 0., w: grid_w, h: grid_h };
        let (mut leaves, mut dividers) = (Vec::new(), Vec::new());
        if self.term.pane_drag.is_none() && self.term.floating.is_empty() {
            if let Some(index) = self.term.front_group_index() {
                self.term.groups[index].tree.independent_grid_columns();
            }
        }
        if let Some(g) = self.term.front_group() {
            let mut tree = Some(g.tree.clone());
            for floating in &self.term.floating {
                tree = tree.and_then(|tree| tree.remove(floating.id));
            }
            if let Some(tree) = tree {
                tree.layout(area, &mut Vec::new(), &mut leaves, &mut dividers);
            }
        }
        let target_leaves = leaves.clone();
        let animating = self.term.layout_motion.update(area, &mut leaves, &mut dividers, self.term.pane_drag.is_some(), Instant::now());
        if animating {
            window.request_animation_frame();
        }
        // Keep the grid dimensions in sync with the inset and the pane header.
        // Mouse coordinates are captured by the grid itself, below the header.
        let inset = 4. * zoom;
        // A pane opened on its own already names its shell in the header
        // line; only split panes need a title each to tell them apart.
        let card_titles = !pane_tabs || leaves.len() > 1;
        let header_h = if card_titles { 28. } else { 2. } * zoom;
        let padding = 8. * zoom;
        let mut cards = Vec::new();
        for (id, r) in &mut leaves {
            let card = crate::shell::Rect { x: r.x + inset, y: r.y + inset, w: (r.w - 2. * inset).max(0.), h: (r.h - 2. * inset).max(0.) };
            cards.push((*id, card));
            *r = crate::shell::Rect { x: card.x + padding, y: card.y + header_h, w: (card.w - 2. * padding).max(cell_w), h: (card.h - header_h - padding).max(line_h) };
            // Resize the PTY to its final grid once, rather than making a
            // running TUI redraw for every animation frame.
            let target = target_leaves.iter().find(|(target_id, _)| target_id == id).map(|(_, target)| *target).unwrap_or(*r);
            let grid_w = (target.w - 2. * inset - 2. * padding).max(cell_w);
            let grid_h = (target.h - 2. * inset - header_h - padding).max(line_h);
            let cols = ((grid_w / cell_w).floor() as usize).max(2);
            let rows = ((grid_h / line_h).floor() as usize).max(1);
            if let Some(s) = self.term.by_id_mut(*id) {
                s.logical_cell = (cell_w, line_h);
                s.resize(cols, rows, (cell_w * scale, line_h * scale));
                s.refresh_front();
            }
        }

        let header = (!in_toolbar || pane_tabs).then(|| self.render_terminal_header(cx));
        let active = self.term.active_id();
        let mut panes: Vec<gpui::AnyElement> = Vec::new();
        for (id, r) in cards {
            if let Some(s) = self.term.by_id(id) {
                let Identity { icon, name, dir } = identity(s);
                panes.push(div().id(ElementId::NamedInteger("term-pane-card".into(), id))
                    .absolute().left(gpui::px(r.x)).top(gpui::px(r.y))
                    .w(gpui::px(r.w)).h(gpui::px(r.h))
                    .bg(rgb(0xfcfcfd))
                    .overflow_hidden()
                    .when(card_titles, |d| d.child(div().h(px(28.)).px(px(9.)).flex().items_center().gap(px(6.))
                        .text_size(px(11.)).text_color(rgb(MUTED))
                        .child(crate::ui::line_icon(icon, MUTED))
                        .child(div().flex_shrink().min_w_0().max_w(px(220.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(INK)).child(name))
                        .children(dir.map(|d| div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(FAINT)).child(d)))
                        .child(div().flex_1())
                        .when(self.pane_kind != crate::chat::PaneKind::Terminal, |d| d.child(self.topbar_icon("term-detach", "icons/float-pane.svg", false, false)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.float_terminal(id, window, cx);
                                cx.stop_propagation();
                            }))))))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.term.focus_session(id);
                        this.term.focused = true;
                        cx.notify();
                    }))
                    .into_any_element());
            }
        }
        for (id, r) in leaves.clone() {
            panes.push(self.render_terminal_pane(id, r, active == Some(id), cell_w, line_h, font_size, scale, cx));
        }
        if panes.is_empty() {
            panes.push(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(self.term.error.clone().unwrap_or_else(|| if !self.term.floating.is_empty() { "Terminal detached".into() } else { "No shell running".into() }))
                    .into_any_element(),
            );
        }
        let lines: Vec<gpui::AnyElement> = dividers
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let hidden: Vec<u64> = self.term.floating.iter().map(|pane| pane.id).collect();
                let path = self.term.front_group().and_then(|g| super::panes::visible_divider_path(&g.tree, &hidden, &d.path)).unwrap_or_else(|| d.path.clone());
                let (axis, area) = (d.axis, d.area);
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
                    // A hairline between panes, as in a terminal app.
                    .child(match axis {
                        crate::shell::Axis::Row => div().w(px(1.)).h_full(),
                        crate::shell::Axis::Column => div().h(px(1.)).w_full(),
                    }.bg(rgba(0x00000014)))
                    .cursor(match axis {
                        crate::shell::Axis::Row => gpui::CursorStyle::ResizeLeftRight,
                        crate::shell::Axis::Column => gpui::CursorStyle::ResizeUpDown,
                    })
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
                    if let Some(g) = this.term.front_group_index() {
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
            .children(header)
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
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            window.focus(&this.focus);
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
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            window.focus(&this.focus);
                            this.report_mouse(id, ev.position, Some(MouseButton::Middle), true, ev.modifiers, cell_w, line_h);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            window.focus(&this.focus);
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

    pub(crate) fn render_terminal_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.pane_kind == crate::chat::PaneKind::Terminal {
            return self.render_terminal_pane_header(cx);
        }
        let mut tabs = div().id("terminal-session-tabs").flex().items_center().gap_0p5().min_w_0().overflow_x_scroll();
        let front = self.term.front_group_index();
        for (gi, g) in self.term.groups.iter().enumerate() {
            let on = front == Some(gi);
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            leaves.retain(|id| !self.term.floating.iter().any(|pane| pane.id == *id));
            if leaves.is_empty() { continue; }
            let panes = leaves.len();
            let focus = if leaves.contains(&g.focus) { g.focus } else { leaves[0] };
            let Some(s) = self.term.by_id(focus) else { continue };
            let gid = s.id;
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
                    .child(crate::ui::line_icon(identity(s).icon, MUTED))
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
                    .child(div().max_w(px(160.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(identity(s).name))
                    .children(identity(s).dir.map(|dir| div().max_w(px(180.)).overflow_hidden().whitespace_nowrap()
                        .text_ellipsis().text_color(rgb(FAINT)).child(dir)))
                    // How many panes the tab is split into.
                    .when(panes > 1, |d| d.child(div().text_size(px(10.)).text_color(rgb(FAINT)).child(format!("{panes}"))))
                    .when(self.term.groups.len() > 1, |d| d.child(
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
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.term.focus_session(focus);
                        this.term.focused = true;
                        cx.notify();
                    })),
            );
        }
        let split_in_front = self.term.front_group().is_some_and(|g| {
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            leaves.iter().filter(|id| !self.term.floating.iter().any(|pane| pane.id == **id)).count() > 1
        });
        let in_toolbar = self.active_tool_tab() == Some(crate::docks::Tool::Terminal);
        let workspace_switcher = in_toolbar
            .then(|| self.render_view_switcher(cx));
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
            .min_w_0()
            .items_center()
            .gap_1()
            .h(px(HEADER_H))
            .when(in_toolbar, |d| d.flex_shrink())
            .when(!in_toolbar, |d| d.flex_none())
            .px(px(PAD_X - 6.))
            .child(self.tool_grip(crate::docks::Tool::Terminal))
            .children(workspace_switcher)
            .when(self.active_tool_tab() != Some(crate::docks::Tool::Terminal), |d| d
                .child(div().pl_1().pr_1().text_size(px(11.)).text_color(rgb(FAINT)).child("Terminal")))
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
                    let id = this.term.front_group().and_then(|group| {
                        let mut leaves = Vec::new();
                        group.tree.leaves(&mut leaves);
                        leaves.retain(|id| !this.term.floating.iter().any(|pane| pane.id == *id));
                        if leaves.contains(&group.focus) { Some(group.focus) } else { leaves.first().copied() }
                    });
                    if let Some(i) = id.and_then(|id| this.term.index_of(id)) { this.close_terminal_tab(i); }
                    cx.notify();
                })))
            })
            .child(button("term-hosts", "Hosts").w(px(44.)).flex_none().text_size(px(11.))
                .on_click(cx.listener(|this, _, _, cx| this.open_remote_hosts(cx))))
            .child(button("term-hide", "").child(crate::ui::dropdown_chevron(MUTED)).on_click(cx.listener(|this, _, _, cx| {
                this.term.open = false;
                this.term.focused = false;
                cx.notify();
            })))
            .into_any_element()
    }

    /// The one header line of a terminal opened as a workspace pane, on the
    /// same row as the pane's own controls (which float at its right end).
    /// One shell: its icon, name and folder, quietly. Several tabs: pills in
    /// a soft track. A tab split into panes leaves the names to the panes.
    fn render_terminal_pane_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let front = self.term.front_group_index();
        let mut tabs: Vec<(usize, u64, Vec<u64>)> = Vec::new();
        for (gi, g) in self.term.groups.iter().enumerate() {
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            leaves.retain(|id| !self.term.floating.iter().any(|pane| pane.id == *id));
            if leaves.is_empty() { continue; }
            let focus = if leaves.contains(&g.focus) { g.focus } else { leaves[0] };
            tabs.push((gi, focus, leaves));
        }
        let split = tabs.iter().find(|(gi, _, _)| Some(*gi) == front).is_some_and(|(_, _, leaves)| leaves.len() > 1);
        let status = |s: &Session| s.command.as_ref().map(|_| {
            let color = match (s.exited, s.exit_code) {
                (false, _) => ACCENT,
                (true, Some(0)) => 0x2f7d32,
                _ => 0xc0392b,
            };
            div().size(px(6.)).flex_none().rounded_full().bg(rgb(color))
        });
        let new_tab = div().id("terminal-new-tab").size(px(24.)).flex_none().flex().items_center().justify_center()
            .rounded_md().cursor_pointer().hover(|d| d.bg(rgb(HOVER_BG)))
            .child(gpui::svg().path("icons/new-chat.svg").size(px(13.)).text_color(rgb(MUTED)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.new_terminal_tab();
                this.term.focused = true;
                window.focus(&this.focus);
                cx.notify();
            }));
        // Room on the right for the pane's grip, float, expand, split and close.
        let row = div().id("terminal-pane-header").flex().flex_none().items_center().gap(px(6.))
            .h(px(HEADER_H)).pr(px(176.)).min_w_0().text_size(px(12.))
            .border_b_1().border_color(rgba(0x0000000f));

        if tabs.len() <= 1 {
            let lone = tabs.first().filter(|_| !split).and_then(|(_, focus, _)| self.term.by_id(*focus));
            return row.pl(px(PAD_X + 12.))
                .children(lone.map(|s| {
                    let Identity { icon, name, dir } = identity(s);
                    div().flex().items_center().gap(px(6.)).min_w_0()
                        .child(crate::ui::line_icon(icon, MUTED))
                        .children(status(s))
                        .child(div().flex_shrink().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(INK)).child(name))
                        .children(dir.map(|d| div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(FAINT)).child(d)))
                        .when(s.remote.is_some() && s.exited, |d| d.child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child("Closed")))
                }))
                .child(new_tab)
                .into_any_element();
        }

        let mut track = div().id("terminal-session-tabs").flex().items_center().gap(px(2.)).p(px(2.))
            .min_w_0().overflow_x_scroll().rounded_lg().bg(rgba(0x00000008))
            .border_1().border_color(rgba(0x0000000d));
        for (gi, focus, leaves) in tabs {
            let Some(s) = self.term.by_id(focus) else { continue };
            let on = front == Some(gi);
            let Identity { icon, name, dir } = identity(s);
            let group: SharedString = format!("term-pill-{focus}").into();
            let panes = leaves.len();
            track = track.child(
                div()
                    .id(ElementId::NamedInteger("term-pill".into(), focus))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(24.))
                    .pl(px(9.))
                    .pr(px(22.))
                    .min_w(px(96.))
                    .max_w(px(260.))
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .border_1()
                    .border_color(if on { rgba(0x00000014) } else { rgba(0x00000000) })
                    .when(on, |d| d.bg(rgb(0xffffff)).shadow(vec![gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.08),
                        offset: gpui::point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                    }]))
                    .when(!on, |d| d.hover(|d| d.bg(rgba(0x0000000a)).text_color(rgb(INK))))
                    .child(crate::ui::line_icon(icon, if on { INK } else { MUTED }))
                    .children(status(s))
                    .child(div().flex_shrink().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                    .children(dir.map(|d| div().flex_shrink().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(FAINT)).child(d)))
                    .when(panes > 1, |d| d.child(div().flex_none().text_size(px(10.5)).text_color(rgb(FAINT)).child(format!("{panes}"))))
                    .child(
                        div()
                            .id(ElementId::NamedInteger("term-pill-close".into(), focus))
                            .absolute()
                            .right(px(4.))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .opacity(0.)
                            .group_hover(group, |d| d.opacity(1.))
                            .hover(|d| d.bg(rgba(0x0000000f)))
                            .child(gpui::svg().path("icons/close.svg").size(px(10.)).text_color(rgb(MUTED)))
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.term.focus_session(focus);
                        this.term.focused = true;
                        window.focus(&this.focus);
                        cx.notify();
                    })),
            );
        }
        row.pl(px(PAD_X + 2.)).child(track).child(new_tab).into_any_element()
    }
}

/// What a pane shows it's running: an icon, a name, and the folder it's in.
struct Identity {
    icon: &'static str,
    name: String,
    dir: Option<String>,
}

const GENERIC_ICON: &str = "icons/terminal.svg";

/// Programs that only carry another: what runs inside names itself in the title.
const CARRIERS: &[&str] = &["ssh", "mosh", "mosh-client", "tmux", "screen", "et"];

/// The program in front of the pane's shell, as the system sees it. The title
/// is only used where the system can't see in (SSH, tmux) or hasn't looked yet:
/// a title is whatever a program last wrote, and outlives the program.
fn identity(s: &Session) -> Identity {
    let titled = || {
        let (icon, label) = terminal_identity(&s.title);
        Identity { icon, name: if label.is_empty() { s.title.clone() } else { label.to_string() }, dir: None }
    };
    let Some(f) = s.front().filter(|f| !CARRIERS.contains(&f.name.as_str())) else { return titled() };
    let (icon, label) = program_identity(&f.name);
    let dir = f.cwd.as_deref().map(tilde);
    // A program the system can't name well (Claude Code's process is called
    // by its version, "2.1.339") still names itself in the title it sets.
    if s.command.is_none() && icon == GENERIC_ICON {
        let (title_icon, title_label) = terminal_identity(&s.title);
        if title_icon != GENERIC_ICON {
            let name = if title_label.is_empty() { f.name.clone() } else { title_label.to_string() };
            return Identity { icon: title_icon, name, dir };
        }
        if f.name.starts_with(|c: char| c.is_ascii_digit()) && !s.title.trim().is_empty() {
            return Identity { icon, name: s.title.trim().to_string(), dir };
        }
    }
    // An agent's command tab keeps the command as its name.
    let name = match (&s.command, label) {
        (Some(_), _) => s.title.clone(),
        (None, "") => f.name.clone(),
        (None, label) => label.to_string(),
    };
    Identity { icon, name, dir }
}

/// `~/x` for a folder under home.
fn tilde(path: &std::path::Path) -> String {
    if let Some(rest) = crate::platform::home_dir().and_then(|home| path.strip_prefix(home).ok().map(|p| p.to_path_buf())) {
        return if rest.as_os_str().is_empty() { "~".into() } else { format!("~/{}", rest.display()) };
    }
    path.display().to_string()
}

/// A program's name, as the system gives it: `claude-code` falls back to `claude`.
fn program_identity(name: &str) -> (&'static str, &'static str) {
    let name = name.to_ascii_lowercase();
    match known(&name) {
        (GENERIC_ICON, _) => name.split_once('-').map(|(head, _)| known(head)).unwrap_or((GENERIC_ICON, "")),
        found => found,
    }
}

/// Identify the program named by a terminal-reported title or launched command.
/// Unknown programs keep their actual title and the generic terminal icon.
fn terminal_identity(title: &str) -> (&'static str, &'static str) {
    let token = title.split_whitespace().find(|part| part.chars().any(|c| c.is_ascii_alphanumeric())).unwrap_or("");
    let token = token.rsplit(['/', '\\']).next().unwrap_or(token)
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '+' && c != '-' && c != '_')
        .to_ascii_lowercase();
    known(&token)
}

fn known(token: &str) -> (&'static str, &'static str) {
    match token {
        "codex" => ("terminal-program/codex.svg", "Codex"),
        "grok" => ("terminal-program/grok.svg", "Grok"),
        "claude" => ("simple-icons/claude.svg", "Claude Code"),
        "alacritty" => ("simple-icons/alacritty.svg", ""),
        "ansible" => ("simple-icons/ansible.svg", ""),
        "anthropic" => ("simple-icons/anthropic.svg", ""),
        "apachemaven" => ("simple-icons/apachemaven.svg", ""),
        "apple" => ("simple-icons/apple.svg", ""),
        "astro" => ("simple-icons/astro.svg", ""),
        "bash" => ("simple-icons/gnubash.svg", ""),
        "brew" => ("simple-icons/homebrew.svg", ""),
        "bun" => ("simple-icons/bun.svg", ""),
        "bunx" => ("simple-icons/bun.svg", ""),
        "c" => ("simple-icons/c.svg", ""),
        "c++" => ("simple-icons/cplusplus.svg", ""),
        "cargo" => ("simple-icons/rust.svg", ""),
        "cc" => ("simple-icons/c.svg", ""),
        "cloudflare" => ("simple-icons/cloudflare.svg", ""),
        "cmake" => ("simple-icons/cmake.svg", ""),
        "cplusplus" => ("simple-icons/cplusplus.svg", ""),
        "curl" => ("simple-icons/curl.svg", ""),
        "cursor" => ("simple-icons/cursor.svg", ""),
        "deno" => ("simple-icons/deno.svg", ""),
        "django" => ("simple-icons/django.svg", ""),
        "docker" => ("simple-icons/docker.svg", ""),
        "docker-compose" => ("simple-icons/docker.svg", ""),
        "dotnet" => ("simple-icons/dotnet.svg", ""),
        "electron" => ("simple-icons/electron.svg", ""),
        "elixir" => ("simple-icons/elixir.svg", ""),
        "erlang" => ("simple-icons/erlang.svg", ""),
        "fastapi" => ("simple-icons/fastapi.svg", ""),
        "ffmpeg" => ("simple-icons/ffmpeg.svg", ""),
        "figma" => ("simple-icons/figma.svg", ""),
        "firebase" => ("simple-icons/firebase.svg", ""),
        "fish" => ("simple-icons/fishshell.svg", ""),
        "fishshell" => ("simple-icons/fishshell.svg", ""),
        "flask" => ("simple-icons/flask.svg", ""),
        "g++" => ("simple-icons/cplusplus.svg", ""),
        "gem" => ("simple-icons/rubygems.svg", ""),
        "gemini" => ("simple-icons/googlegemini.svg", ""),
        "gh" => ("simple-icons/github.svg", ""),
        "ghostty" => ("simple-icons/ghostty.svg", ""),
        "git" => ("simple-icons/git.svg", ""),
        "github" => ("simple-icons/github.svg", ""),
        "gitlab" => ("simple-icons/gitlab.svg", ""),
        "glab" => ("simple-icons/gitlab.svg", ""),
        "gnometerminal" => ("simple-icons/gnometerminal.svg", ""),
        "gnu" => ("simple-icons/gnu.svg", ""),
        "gnubash" => ("simple-icons/gnubash.svg", ""),
        "go" => ("simple-icons/go.svg", ""),
        "googlecloud" => ("simple-icons/googlecloud.svg", ""),
        "googlegemini" => ("simple-icons/googlegemini.svg", ""),
        "gradle" => ("simple-icons/gradle.svg", ""),
        "homebrew" => ("simple-icons/homebrew.svg", ""),
        "huggingface" => ("simple-icons/huggingface.svg", ""),
        "java" => ("simple-icons/openjdk.svg", ""),
        "javac" => ("simple-icons/openjdk.svg", ""),
        "javascript" => ("simple-icons/javascript.svg", ""),
        "jest" => ("simple-icons/jest.svg", ""),
        "k8s" => ("simple-icons/kubernetes.svg", ""),
        "kotlin" => ("simple-icons/kotlin.svg", ""),
        "kubectl" => ("simple-icons/kubernetes.svg", ""),
        "kubernetes" => ("simple-icons/kubernetes.svg", ""),
        "laravel" => ("simple-icons/laravel.svg", ""),
        "linux" => ("simple-icons/linux.svg", ""),
        "mongodb" => ("simple-icons/mongodb.svg", ""),
        "mongosh" => ("simple-icons/mongodb.svg", ""),
        "mvn" => ("simple-icons/apachemaven.svg", ""),
        "mysql" => ("simple-icons/mysql.svg", ""),
        "neovim" => ("simple-icons/neovim.svg", ""),
        "next" => ("simple-icons/nextdotjs.svg", ""),
        "nextdotjs" => ("simple-icons/nextdotjs.svg", ""),
        "nginx" => ("simple-icons/nginx.svg", ""),
        "node" => ("simple-icons/nodedotjs.svg", ""),
        "node.exe" => ("simple-icons/nodedotjs.svg", ""),
        "nodedotjs" => ("simple-icons/nodedotjs.svg", ""),
        "nodejs" => ("simple-icons/nodedotjs.svg", ""),
        "npm" => ("simple-icons/npm.svg", ""),
        "npx" => ("simple-icons/npm.svg", ""),
        "nvidia" => ("simple-icons/nvidia.svg", ""),
        "nvim" => ("simple-icons/neovim.svg", ""),
        "ollama" => ("simple-icons/ollama.svg", ""),
        "openjdk" => ("simple-icons/openjdk.svg", ""),
        "openrouter" => ("simple-icons/openrouter.svg", ""),
        "php" => ("simple-icons/php.svg", ""),
        "pip" => ("simple-icons/python.svg", ""),
        "pip3" => ("simple-icons/python.svg", ""),
        "pnpm" => ("simple-icons/pnpm.svg", ""),
        "postgres" => ("simple-icons/postgresql.svg", ""),
        "postgresql" => ("simple-icons/postgresql.svg", ""),
        "psql" => ("simple-icons/postgresql.svg", ""),
        "pytest" => ("simple-icons/pytest.svg", ""),
        "python" => ("simple-icons/python.svg", ""),
        "python3" => ("simple-icons/python.svg", ""),
        "react" => ("simple-icons/react.svg", ""),
        "redis" => ("simple-icons/redis.svg", ""),
        "redis-server" => ("simple-icons/redis.svg", ""),
        "ruby" => ("simple-icons/ruby.svg", ""),
        "rubygems" => ("simple-icons/rubygems.svg", ""),
        "rust" => ("simple-icons/rust.svg", ""),
        "rustc" => ("simple-icons/rust.svg", ""),
        "sh" => ("simple-icons/gnubash.svg", ""),
        "sqlite" => ("simple-icons/sqlite.svg", ""),
        "supabase" => ("simple-icons/supabase.svg", ""),
        "svelte" => ("simple-icons/svelte.svg", ""),
        "swift" => ("simple-icons/swift.svg", ""),
        "tauri" => ("simple-icons/tauri.svg", ""),
        "terraform" => ("simple-icons/terraform.svg", ""),
        "tmux" => ("simple-icons/tmux.svg", ""),
        "tofu" => ("simple-icons/terraform.svg", ""),
        "tsc" => ("simple-icons/typescript.svg", ""),
        "typescript" => ("simple-icons/typescript.svg", ""),
        "uv" => ("simple-icons/uv.svg", ""),
        "vercel" => ("simple-icons/vercel.svg", ""),
        "vim" => ("simple-icons/vim.svg", ""),
        "vite" => ("simple-icons/vite.svg", ""),
        "vitest" => ("simple-icons/vitest.svg", ""),
        "vue" => ("simple-icons/vuedotjs.svg", ""),
        "vuedotjs" => ("simple-icons/vuedotjs.svg", ""),
        "wezterm" => ("simple-icons/wezterm.svg", ""),
        "x" => ("simple-icons/x.svg", ""),
        "yarn" => ("simple-icons/yarn.svg", ""),
        "zedindustries" => ("simple-icons/zedindustries.svg", ""),
        "zsh" => ("simple-icons/zsh.svg", ""),
        _ => (GENERIC_ICON, ""),
    }
}

#[cfg(test)]
mod identity_tests {
    use super::terminal_identity;

    #[test]
    fn resolves_programs_and_aliases_without_matching_directory_names() {
        assert_eq!(terminal_identity("bun run dev").0, "simple-icons/bun.svg");
        assert_eq!(terminal_identity("/usr/local/bin/node server.js").0, "simple-icons/nodedotjs.svg");
        assert_eq!(terminal_identity("✳ Claude Code").1, "Claude Code");
        assert_eq!(terminal_identity("zsh ~/projects/bun").0, "simple-icons/zsh.svg");
        assert_eq!(terminal_identity("unknown ~/projects/bun").0, "icons/terminal.svg");
        assert_eq!(super::program_identity("claude-code").1, "Claude Code");
        assert_eq!(super::program_identity("npx-cli").0, super::program_identity("npx").0);
        assert_eq!(super::program_identity("vibe").0, super::GENERIC_ICON);
    }
}
