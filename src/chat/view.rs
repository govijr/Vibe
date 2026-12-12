//! The conversation view's `Render`.

use super::*;

impl Render for Gx {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_onboarding(window, cx);
        let system_dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
        // Publish the desktop's resolved system appearance for paired phones.
        // Avoid writing on every render, and leave the last value for offline use.
        thread_local! { static LAST_SYSTEM_DARK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) }; }
        LAST_SYSTEM_DARK.with(|last| {
            if last.get() != Some(system_dark) {
                crate::app_state::save_state("theme_system_dark", if system_dark { "dark" } else { "light" });
                last.set(Some(system_dark));
            }
        });
        // A change made here (typing a hex code, say) reaches the other panes.
        if self.theme_sent != (self.appearance, self.custom_theme) {
            self.broadcast_theme(cx);
        }
        match self.appearance {
            Appearance::Light => { theme::set_palette(None); theme::set_dark(false); }
            Appearance::Dark => { theme::set_palette(None); theme::set_dark(true); }
            Appearance::System => { theme::set_palette(None); theme::set_dark(system_dark); }
            Appearance::Preset(i) => theme::set_palette(Some(theme::PRESETS[i.min(theme::PRESETS.len() - 1)].palette)),
            Appearance::Custom => theme::set_palette(Some(self.live_custom_theme())),
        }
        theme::set_zoom(self.zoom);
        self.fullscreen = window.is_fullscreen();
        let vp = window.viewport_size();
        self.window_size = (f32::from(vp.width), f32::from(vp.height));
        // Drawn in a window in front: whatever finished here has been seen.
        let editor_pane = self.pane_kind == PaneKind::Editor;
        let agent_visible = self.bench.doc.is_none() && !editor_pane;
        let root_floating_visible = self.floating_chats.iter().any(|f| f.id == 0 && !f.minimized);
        if (agent_visible || root_floating_visible) && !self.floating_chats.iter().any(|f| f.id == 0 && f.minimized) && self.unread && window.is_window_active() && !self.busy() {
            self.unread = false;
            cx.defer_in(window, |this, _, cx| {
                cx.notify();
                this.on_host(cx, |_, _| {});
            });
        }
        // Split-off chats sit inside this view, so "contains" would count
        // their focus as ours: the workspace's own chat needs the exact handle.
        self.has_focus = if self.chat_only { self.focus.contains_focused(window, cx) } else { self.focus.is_focused(window) };
        // The chat pane with the keyboard is the one the top bar acts on.
        if !self.chat_only {
            let previous_focus = self.chat_focus;
            if let Some(id) = self.split_chats.iter().find(|(_, g)| g.read(cx).focus.contains_focused(window, cx)).map(|(id, _)| *id) {
                self.chat_focus = id;
            } else if self.has_focus {
                self.chat_focus = 0;
            }
            if self.chat_focus != previous_focus {
                cx.emit(shell::ShellEvent::ChatFocusChanged);
            }
        }
        let (pane_x, pane_y, pane_w, pane_h) = self.pane_rect(window);
        let z = self.zoom;
        if let Some(t) = self.active_tool_tab().filter(|t| !self.tool_open(*t)) {
            self.dismiss_tool_tab(t);
        }

        // The docks around the chat area (a split-off chat has none).
        let host = !self.chat_only;
        let at = |side| if editor_pane {
            (side == docks::Side::Left && self.bench.open).then_some(docks::Tool::Workbench)
        } else if host { self.tool_at(side) } else { None };
        let (left, right, bottom) = (at(docks::Side::Left), at(docks::Side::Right), at(docks::Side::Bottom));
        let side_min = if editor_pane { 120. } else { 240. };
        let side_max = if editor_pane { (pane_w / z * 0.45).max(side_min) } else { (pane_w / z - 380.).max(side_min) };
        let default_w = browser::panel_width(pane_w) / z;
        // An editor with nothing open is just its file list; the workspace
        // puts the agent beside it rather than an empty page.
        let list_only = editor_pane && self.bench.open && self.bench.doc.is_none() && self.active_tool_tab().is_none();
        let left_w = left.map(|_| if list_only { pane_w / z } else { self.docks.left_w.unwrap_or(default_w).clamp(side_min, side_max) });
        let right_w = right.map(|_| self.docks.right_w.unwrap_or(default_w).clamp(240., side_max));
        let bottom_h = bottom.map(|_| self.docks.bottom_h.unwrap_or(260.).clamp(120., (pane_h / z - 160.).max(120.)));
        let chat_x = left_w.unwrap_or(0.) * z;
        let chat_w = pane_w - (left_w.unwrap_or(0.) + right_w.unwrap_or(0.)) * z;
        let chat_h = pane_h - bottom_h.unwrap_or(0.) * z;

        // Workspace selection and view tabs live in the window toolbar.
        let chat_top = 0. * z;
        let chat_body_h = (chat_h - chat_top).max(0.);
        let chat_rect = shell::Rect { x: 0., y: 0., w: chat_w, h: chat_body_h };
        let mut leaves = Vec::new();
        let mut dividers = Vec::new();
        let mut stand_in = None;
        if host && agent_visible {
            if self.chat_drag.is_none() { self.chat_tree.independent_grid_columns(); }
            if let Some(id) = self.expanded_chat.filter(|id| self.chat_tree.contains(*id)) {
                leaves.push((id, chat_rect));
            } else {
                self.chat_tree.layout(chat_rect, &mut Vec::new(), &mut leaves, &mut dividers);
            }
            if self.chat_layout_motion.update(chat_rect, &mut leaves, &mut dividers, self.chat_drag.is_some(), Instant::now()) {
                window.request_animation_frame();
            }
            stand_in = self.agent_stand_in(&mut leaves, z, cx);
        } else {
            leaves.push((0, chat_rect));
        }
        for (id, chat) in &self.split_chats {
            if chat.read(cx).shown && !leaves.iter().any(|(visible, _)| visible == id) && !self.floating_chats.iter().any(|f| f.id == *id && !f.minimized) {
                chat.update(cx, |chat, _| chat.hide_chat_view());
            }
        }
        // Track pane bounds in this view's coordinates, including the tab strip.
        if host {
            self.chat_pane_rects = leaves.iter().map(|(id, r)| (*id, shell::Rect { x: chat_x + r.x, y: chat_top + r.y, ..*r })).collect();
        } else {
            self.chat_pane_rects.clear();
        }
        let own_rect = self.floating_chats.iter().find(|f| f.id == 0).map(|f| f.rect).or_else(|| leaves.iter().find(|l| l.0 == 0).map(|l| l.1)).unwrap_or(chat_rect);
        let own_w = own_rect.w;
        // A narrow pane narrows the column, and drops the notes margin once
        // it can't hang beside the column.
        let pane = own_w / z;
        // The two footer groups have independent anchors. Switch before the
        // longest labels can meet, including at non-default zoom levels.
        let footer_compact = pane < (360. + self.model_label().chars().count() as f32 * 7.).max(560.);
        let (content, margin, rail_fits) = chat_columns(pane);
        theme::set_columns(content, margin);
        // Where this pane's split and close buttons end (see `pane_controls`).
        let under_bar = if host { chat_top + own_rect.y < 1. } else { self.under_bar };
        let controls_end = controls_top(under_bar) + 24.;

        self.selection.begin_frame();
        let prompt_width = if self.prompt_expanded { (pane - 2. * CHAT_GUTTER_NARROW).max(content) } else { content };
        let canvas = self.prompt_expanded && !self.conv.replaying && (self.conv.turns.is_empty() || (self.active + 1 == self.conv.turns.len() && !self.busy()));
        let canvas_top = controls_top(under_bar) + 8.;
        let canvas_height = if canvas { (own_rect.h / z - canvas_top - 96.).max(0.) } else { 0. };
        let fit_height = if canvas { canvas_height } else if self.conv.turns.is_empty() {
            (own_rect.h / z - 180. - 125.).max(20.)
        } else { (own_rect.h / z - controls_end - 120.).max(20.) };
        let page = if self.conv.turns.is_empty() || self.conv.replaying {
            if self.conv.replaying {
                row(div().text_size(px(13.)).text_color(rgb(FAINT)).child("Opening conversation…"), None)
            } else {
                self.render_empty(prompt_width, canvas_height, fit_height, cx)
            }
        } else {
            self.render_turn(self.active.min(self.conv.turns.len() - 1), prompt_width, canvas_height, fit_height, cx)
        };
        let top_pad: f32 = if canvas && self.conv.turns.is_empty() { canvas_top } else if self.conv.turns.is_empty() { 180. } else { 96. };
        let top_pad = (top_pad - chat_top / z).max(48.);
        let fade_top = if canvas { controls_top(under_bar) } else { controls_end + 4. };
        let fade_height = if canvas { 8. } else { 16. };

        let doc = if let Some(t) = self.active_tool_tab() {
            Some(self.render_tool_tab(t, chat_w / z, chat_body_h / z, window, cx))
        } else {
            self.render_doc(chat_w / z, cx).or_else(|| (editor_pane && list_only).then(|| div().into_any_element())).or_else(|| editor_pane.then(||
                div().size_full().flex().flex_col().pt(px(editor_header_top(self.under_bar)))
                    .child(self.render_editor_tab_bar(cx))
                    .child(div().flex_1().flex().items_center().justify_center().text_size(px(12.))
                        .text_color(rgb(FAINT)).child("Select a file or change")).into_any_element()))
        };
        // The workspace conversation can float while the workspace itself
        // renders a file or tool tab. Build both independently.
        let agent_main = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(div()
                    .id("page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll_wheel(cx.listener(|this, _, _, _| this.follow = false))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_page_mouse_down))
                    // Moving between turns swings the new one in.
                    .child(div().flex().justify_center().min_w_0().pt(px(top_pad)).pb(px(if canvas { 64. } else { 140. })).child(swing_in(
                        div().min_w_0().max_w_full().child(page),
                        format!("turn-in-{}", if self.conv.turns.is_empty() { usize::MAX } else { self.active }),
                        12.,
                    )))
                    .into_any_element())
            // Text scrolling up fades out before it reaches the pane's buttons.
            .child(div().absolute().top_0().left_0().right_0().h(px(fade_top)).bg(rgb(0xffffff)))
            .child(div().absolute().top(px(fade_top)).left_0().right_0().h(px(fade_height)).bg(page_fade(180., 0.)))
            .when(rail_fits && self.conv.turns.len() > 1, |d| {
                d.child(div().absolute().left(px(RAIL_X)).top(relative(0.36)).child(self.render_minimap(cx)))
            })
            // Same at the bottom, under the model and mode pickers.
            .child(div().absolute().bottom_0().left_0().right_0().h(px(64.)).bg(linear_gradient(
                180.,
                linear_color_stop(page_alpha(0.), 0.),
                linear_color_stop(page_alpha(1.), 0.62),
            )))
            .children(self.render_selection_bar(cx))
            // Run lives bottom left, opposite the pickers. A split chat has
            // its own folder and Run targets, and an open file its own tools.
            .child(div().absolute().left(px(14.)).bottom(px(12.)).child(self.render_run_controls(footer_compact, pane, cx)))
            .child(
                div()
                    .absolute()
                    .right(px(14.))
                    .bottom(px(12.))
                    .flex()
                    .items_end()
                    .gap_1()
                    .when(!footer_compact, |d| d.children(self.render_context_meter())
                        .children(self.render_mode_picker(cx))
                        .children(self.render_access_picker(cx)))
                    .child(self.render_model_picker(footer_compact, pane, cx)),
            );
        let agent_main = div().size_full().flex().flex_col().child(agent_main).into_any_element();

        // The chat area: one pane, or the split panes with dividers.
        let mut main = Some(agent_main);
        let mut doc = doc;
        let chat_area = {
            let mut area = div().relative().flex_1().min_h_0().w_full();
            for (id, r) in &leaves {
                let id = *id;
                let el = if id == 0 {
                    if !agent_visible { doc.take().unwrap_or_else(|| div().into_any_element()) }
                    else { main.take().unwrap_or_else(|| div().into_any_element()) }
                } else if let Some((_, g)) = self.split_chats.iter().find(|(c, _)| *c == id) {
                    let bounds = Bounds::new(point(gpui::px(pane_x + chat_x + r.x), gpui::px(pane_y + chat_top + r.y)), size(gpui::px(r.w), gpui::px(r.h)));
                    g.update(cx, |g, child_cx| {
                        let under_bar = chat_top + r.y < 1.;
                        let needs_layout = g.pane != bounds || g.zoom != z || g.appearance != self.appearance
                            || g.under_bar != under_bar || !g.shown || g.custom_theme != self.live_custom_theme()
                            || g.covered != self.covered;
                        g.pane = bounds;
                        g.shown = true;
                        g.under_bar = under_bar;
                        wake::poke();
                        g.zoom = z;
                        g.appearance = self.appearance;
                        g.custom_theme = self.live_custom_theme();
                        g.inbox_count = self.inbox_count;
                        g.inbox_shown = self.inbox_shown;
                        g.dock_left = self.dock_left;
                        g.docked_w = self.docked_w;
                        g.covered = self.covered;
                        if needs_layout { child_cx.notify(); }
                    });
                    g.clone().into_any_element()
                } else {
                    continue;
                };
                area = area.child(
                    div()
                        .absolute()
                        .left(gpui::px(r.x))
                        .top(gpui::px(r.y))
                        .w(gpui::px(r.w))
                        .h(gpui::px(r.h))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        // A click in a pane gives it the keyboard; only it shows a caret.
                        .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                            if this.chat_focus != id {
                                cx.emit(shell::ShellEvent::ChatFocusChanged);
                            }
                            this.chat_focus = id;
                            match this.split_chats.iter().find(|(c, _)| *c == id) {
                                Some((_, g)) => {
                                    let f = g.read(cx).focus.clone();
                                    window.focus(&f);
                                }
                                None => window.focus(&this.focus),
                            }
                            cx.notify();
                        }))
                        .child(el),
                );
            }
            for (i, d) in dividers.iter().enumerate() {
                let (path, axis) = (d.path.clone(), d.axis);
                let win_area = shell::Rect { x: pane_x + chat_x + d.area.x, y: pane_y + chat_top + d.area.y, ..d.area };
                let grab = match axis {
                    shell::Axis::Row => shell::Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                    shell::Axis::Column => shell::Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
                };
                area = area.child(div().absolute().left(gpui::px(d.line.x)).top(gpui::px(d.line.y)).w(gpui::px(d.line.w)).h(gpui::px(d.line.h)).bg(rgba(0x00000014))).child(
                    div()
                        .id(ElementId::NamedInteger("chat-divider".into(), i as u64))
                        .absolute()
                        .left(gpui::px(grab.x))
                        .top(gpui::px(grab.y))
                        .w(gpui::px(grab.w))
                        .h(gpui::px(grab.h))
                        .cursor(match axis {
                            shell::Axis::Row => CursorStyle::ResizeLeftRight,
                            shell::Axis::Column => CursorStyle::ResizeUpDown,
                        })
                        .hover(|s| s.bg(rgba(0x4a6cf722)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.chat_drag = Some((path.clone(), axis, win_area));
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            area
        };

        let dock = |this: &mut Self, side: docks::Side, t: docks::Tool, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>| -> AnyElement {
            let tool = if this.pane_kind == PaneKind::Editor && t == docks::Tool::Workbench {
                let top = editor_header_top(this.under_bar);
                div().size_full().pt(px(top)).child(this.render_workbench(w, false, cx)).into_any_element()
            } else { this.render_tool(t, side, w, h, window, cx) };
            let fills_pane = this.pane_kind == PaneKind::Editor && side == docks::Side::Left
                && this.bench.doc.is_none() && this.active_tool_tab().is_none();
            let edge = if fills_pane { div().into_any_element() } else { this.render_dock_edge(side, cx) };
            let el = div().relative().flex_none().bg(rgb(0xffffff)).border_color(rgba(0x00000012));
            match side {
                docks::Side::Left => el.w(px(w)).h_full().border_r_1().child(swing_x(div().size_full().child(tool), "dock-left-in".into(), -36.)),
                docks::Side::Right => el.w(px(w)).h_full().border_l_1().child(swing_x(div().size_full().child(tool), "dock-right-in".into(), 36.)),
                docks::Side::Bottom => el.w_full().h(px(h)).border_t_1().child(swing_in(div().size_full().child(tool), "dock-bottom-in".into(), 24.)),
            }
            .child(edge)
            .into_any_element()
        };
        let full_h = pane_h / z;
        let left_el = match (left, left_w) {
            (Some(t), Some(w)) => Some(dock(self, docks::Side::Left, t, w, full_h, window, cx)),
            _ => None,
        };
        let right_el = match (right, right_w) {
            (Some(t), Some(w)) => Some(dock(self, docks::Side::Right, t, w, full_h, window, cx)),
            _ => None,
        };
        let bottom_el = match (bottom, bottom_h) {
            (Some(t), Some(h)) => Some(dock(self, docks::Side::Bottom, t, chat_w / z, h, window, cx)),
            _ => None,
        };
        // The browser's page only streams while it's showing.
        if !self.tool_visible(docks::Tool::Browser) {
            self.browser.hide();
            self.browser.editing_address = false;
            if self.browser.page_focused { self.browser.release_focus(); }
        }
        if !self.tool_visible(docks::Tool::Extension) {
            self.ext_panels.hide();
            if self.ext_panels.focused { self.ext_panels.release_focus(); }
        }
        if !self.tool_visible(docks::Tool::Terminal) && !self.floating_terminal_focused() {
            self.term.focused = false;
        }
        let tab_content = div().relative().flex_1().min_h_0().flex().flex_col()
            .pt(gpui::px(chat_top)).child(chat_area);
        let center = div().flex_1().min_w_0().h_full().flex().flex_col().child(tab_content).children(bottom_el);

        let hide_pane_controls = crate::app_state::topbar_icons_auto_hide() && !(self.topbar_hovered || self.pane_controls_hovered);
        // Each chat pane's own controls, in its top-right corner: split it,
        // and close it if it was split off.
        let mut pane_controls = Vec::new();
        if host && agent_visible {
            for (id, r) in &leaves {
                let id = *id;
                if id == EMPTY_CHAT { continue; }
                // The stand-in agent isn't a pane of the layout; the editor's
                // controls sit at the far corner of the space it shares.
                if id == 0 && stand_in.is_some() { continue; }
                let r = match stand_in { Some((editor, whole)) if editor == id => whole, _ => *r };
                let r = &r;
                let y = chat_top + r.y;
                let right = pane_w - (chat_x + r.x + r.w) + 10. * z;
                let can_split = id == 0 || self.split_chats.iter().find(|(pane_id, _)| *pane_id == id)
                    .is_some_and(|(_, pane)| matches!(pane.read(cx).pane_kind, PaneKind::Agent | PaneKind::Terminal));
                let is_editor = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id)
                    .is_some_and(|(_, pane)| pane.read(cx).pane_kind == PaneKind::Editor);
                // Align 24-point pane buttons with the 44-point editor header.
                let is_terminal = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id)
                    .is_some_and(|(_, pane)| pane.read(cx).pane_kind == PaneKind::Terminal);
                let top = y.max(0.) + (if is_editor { editor_header_top(y < 1.) + 10. }
                    else if is_terminal { terminal_controls_top(y < 1.) }
                    else { controls_top(y < 1.) }) * z;
                let split = |this: &Self, key: &'static str, icon: &'static str, axis: shell::Axis| {
                    this.topbar_icon(key, icon, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.split_workspace_pane(id, axis, window, cx);
                    }))
                };
                let grip = self
                    .topbar_icon("pane-drag", "icons/grip.svg", false, false)
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.chat_focus = id;
                        match this.split_chats.iter().find(|(c, _)| *c == id) {
                            Some((_, g)) => {
                                let f = g.read(cx).focus.clone();
                                window.focus(&f);
                            }
                            None => window.focus(&this.focus),
                        }
                        this.chat_pane_drag = Some(ChatPaneDrag { id, start: ev.position, position: ev.position, target: None, active: false });
                        cx.stop_propagation();
                        cx.notify();
                    }));
                let mut el = div()
                    .id(ElementId::NamedInteger("pane-controls".into(), id))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(gpui::px(top))
                    .right(gpui::px(right))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .when(hide_pane_controls, |d| d.opacity(0.))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if this.pane_controls_hovered != *hovered {
                            this.pane_controls_hovered = *hovered;
                            cx.notify();
                        }
                    }))
                    .child(grip)
                    .when(!is_editor, |d| d.child(self.topbar_icon("pane-float", "icons/float-pane.svg", false, false).on_click(cx.listener(move |this, _, window, cx| this.float_chat(id, window, cx)))))
                    .child(self.topbar_icon("pane-expand", if self.expanded_chat == Some(id) { "icons/restore.svg" } else { "icons/maximize.svg" }, self.expanded_chat == Some(id), false)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.expanded_chat = if this.expanded_chat == Some(id) { None } else { Some(id) };
                            this.chat_focus = id;
                            cx.notify();
                        })))
                    .when(can_split, |d| d
                        .child(split(self, "pane-split-right", "icons/split-right.svg", shell::Axis::Row))
                        .child(split(self, "pane-split-down", "icons/split-down.svg", shell::Axis::Column)));
                el = el.child(self.topbar_icon("pane-close", "icons/close.svg", false, false).on_click(cx.listener(move |this, _, window, cx| {
                    this.close_chat(id, window, cx);
                    cx.notify();
                })));
                pane_controls.push(el.into_any_element());
            }
        }
        if pane_controls.is_empty() {
            self.pane_controls_hovered = false;
        }
        let mut floating_elements = Vec::new();
        let mut minimized_index = 0;
        for floating in self.floating_chats.clone() {
            let id = floating.id;
            if floating.minimized {
                let (title, agent) = if id == 0 { self.floating_chat_label() } else {
                    self.split_chats.iter().find(|(chat_id, _)| *chat_id == id)
                        .map(|(_, chat)| chat.read(cx).floating_chat_label())
                        .unwrap_or_else(|| ("New conversation".into(), "Agent".into()))
                };
                let bottom = 12. + minimized_index as f32 * 54.;
                minimized_index += 1;
                let pill_width = (pane_w / z - 28.).clamp(80., 240.);
                // GPUI can measure text with zero available width before the
                // absolute pill is laid out, caching an ellipsis as the text.
                // Clip the full text instead so the label survives that pass.
                let label_width = (pill_width - 48.).max(0.);
                floating_elements.push(div().id(ElementId::NamedInteger("floating-chat-chip".into(), id))
                    .absolute().right(px(14.)).bottom(px(bottom)).w(px(pill_width)).px_3().h(px(46.))
                    .flex().items_center().gap_2().rounded_md().bg(rgb(0xf7f7f8))
                    .border_1().border_color(rgba(0x00000038)).shadow(crate::ui::floating_shadow()).cursor_pointer()
                    .child(div().w(px(label_width)).flex_none().flex().flex_col().gap_0p5()
                        .child(div().w_full().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(11.5)).text_color(rgb(INK)).child(title))
                        .child(div().w_full().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(10.)).text_color(rgb(MUTED)).child(agent)))
                    .child(svg().path("icons/maximize.svg").size(px(12.)).flex_none().text_color(rgb(MUTED)))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_chat(id, window, cx)))
                    .into_any_element());
                continue;
            }
            let r = floating.rect;
            let body = if id == 0 {
                main.take()
            } else if let Some((_, chat)) = self.split_chats.iter().find(|(chat_id, _)| *chat_id == id) {
                chat.update(cx, |g, child_cx| {
                    let bounds = Bounds::new(point(gpui::px(pane_x + r.x), gpui::px(pane_y + r.y + 34. * z)), size(gpui::px(r.w), gpui::px((r.h - 34. * z).max(1.))));
                    let needs_layout = g.pane != bounds || g.zoom != z || g.appearance != self.appearance
                        || g.under_bar || !g.shown || g.custom_theme != self.live_custom_theme()
                        || g.covered != self.covered;
                    g.pane = bounds;
                    g.shown = true;
                    g.under_bar = false;
                    g.zoom = z;
                    g.appearance = self.appearance;
                    g.custom_theme = self.live_custom_theme();
                    g.covered = self.covered;
                    if needs_layout { child_cx.notify(); }
                });
                Some(chat.clone().into_any_element())
            } else { None };
            let Some(body) = body else { continue };
            let title = div().id(ElementId::NamedInteger("floating-title".into(), id))
                .h(px(34.)).w_full().flex().items_center().px_2().gap_1().cursor(CursorStyle::OpenHand)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.chat_focus = id;
                    this.floating_drag = Some((id, ev.position, r));
                    let focus = this.split_chats.iter().find(|(i, _)| *i == id).map(|(_, g)| g.read(cx).focus.clone()).unwrap_or_else(|| this.focus.clone());
                    window.focus(&focus);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(div().flex_1())
                .child(self.topbar_icon("float-expand", if floating.restore_rect.is_some() { "icons/restore.svg" } else { "icons/maximize.svg" }, floating.restore_rect.is_some(), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.floating_chats.iter_mut().find(|f| f.id == id) {
                            if let Some(saved) = f.restore_rect.take() { f.rect = saved; }
                            else {
                                f.restore_rect = Some(f.rect);
                                f.rect = shell::Rect { x: 8. * z, y: 38. * z, w: (pane_w - 16. * z).max(1.), h: (pane_h - 46. * z).max(1.) };
                            }
                        }
                        cx.notify();
                    })))
                .child(self.topbar_icon("float-minimize", "icons/minimize-pane.svg", false, false).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = this.floating_chats.iter_mut().find(|f| f.id == id) { f.minimized = true; }
                    cx.notify();
                })))
                .child(self.topbar_icon("float-dock", "icons/restore.svg", false, false).on_click(cx.listener(move |this, _, window, cx| this.dock_chat(id, window, cx))));
            let resize_handles = self.floating_resize_handles(FloatingPaneKind::Chat, id, r, cx);
            floating_elements.push(div().id(ElementId::NamedInteger("floating-chat".into(), id))
                .absolute().left(gpui::px(r.x)).top(gpui::px(r.y)).w(gpui::px(r.w)).h(gpui::px(r.h))
                .flex().flex_col().rounded_lg().overflow_hidden().bg(rgb(0xf7f7f8)).shadow(crate::ui::floating_shadow())
                // Clicks stop here: a pane underneath (the agent's prompt)
                // would otherwise take the keyboard in its own mouse-down.
                .occlude()
                // Occluding hides this pane from the window's own move and
                // up handlers, so dragging or resizing it is handled here.
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                    this.chat_focus = id;
                    let focus = this.split_chats.iter().find(|(pane_id, _)| *pane_id == id)
                        .map(|(_, pane)| pane.read(cx).focus.clone()).unwrap_or_else(|| this.focus.clone());
                    window.focus(&focus);
                    cx.notify();
                }))
                // Let the pane's own scrollable children handle the event,
                // then keep it from reaching conversations underneath.
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .border_1().border_color(rgba(0x00000038)).child(title).child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(body)).children(resize_handles)
                .into_any_element());
        }
        if host {
            floating_elements.extend(self.render_floating_terminals(window, cx, minimized_index));
        }
        let root = self.with_actions(div(), cx);
        root
            .size_full()
            .relative()
            .flex()
            .bg(rgb(0xffffff))
            .font_family(".SystemUIFont")
            // While a web page has focus, gx's editing keys step aside so
            // typing, Backspace and ⌘C reach the page. App shortcuts stay.
            .key_context(if host && self.split_chats.iter().any(|(_, pane)| pane.read(cx).focus.contains_focused(window, cx)) {
                // The outer workspace must not contribute agent editing
                // bindings while a child pane owns the keyboard.
                "GxHost"
            } else if self.browser_has_focus() || self.ext_has_focus() {
                "GxPage"
            } else if self.terminal_has_focus() {
                // Keys go to the shell; only app shortcuts stay.
                "GxTerm"
            } else if self.bench.editing_code && self.bench.field_ref().is_none() && self.palette.is_none() && !self.settings {
                // The file editor: VS Code's keys on top of the usual ones.
                "Gx Code"
            } else {
                "Gx"
            })
            .on_key_down(cx.listener(Self::terminal_key_down))
            .on_key_down(cx.listener(Self::browser_key_down))
            .on_key_down(cx.listener(Self::ext_key_down))
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_attachments(paths.paths());
                cx.notify();
            }))
            // A click anywhere in gx takes keyboard focus back from the page.
            .capture_any_mouse_down(cx.listener(|this, _, window, _| {
                // The terminal takes focus back in its own mouse-down.
                this.term.focused = false;
                if this.ext_panels.focused {
                    this.ext_panels.release_focus();
                }
                if this.browser.open {
                    this.browser.release_focus();
                    window.focus(&this.focus);
                }
            }))
            .children(left_el)
            .child(center)
            .children(right_el)
            .when(host, |d| d.child(self.render_topbar((chat_x, chat_w), cx)))
            .when(host, |d| d.children(self.render_chat_pane_drag(cx)))
            .children(pane_controls)
            .children(self.render_link_menu(cx))
            .when(self.sidebar, |d| d.child(self.render_sidebar(cx)))
            .children(self.render_onboarding(cx))
            .when(self.palette.is_some(), |d| d.child(self.render_palette(cx)))
            .when(self.settings, |d| d.child(self.render_settings(cx)))
            .when(self.shortcuts, |d| d.child(self.render_shortcuts(cx)))
            .when(host, |d| d.children(floating_elements))
    }
}
