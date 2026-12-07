//! Drawing the window chrome: minimap, model picker and top bar.

use super::*;

impl Gx {
    // ---------- rendering: chrome ----------

    pub(crate) fn goto_turn(&mut self, i: usize) {
        self.active = i;
        self.follow = i + 1 == self.conv.turns.len();
        self.selection.clear();
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// Left rail: one short dash per turn. On hover the dashes swell like a
    /// dock around the pointer, and a card previews that turn's prompt and
    /// the start of its reply.
    pub(crate) fn render_minimap(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const ROW: f32 = 11.;
        let open = self.minimap_hovered || self.minimap_card_hovered;
        let hover = if open { self.minimap_hover } else { None };

        let mut bars = div().flex().flex_col().w(px(RAIL_W));
        for (i, _) in self.conv.turns.iter().enumerate() {
            let active = i == self.active;
            let (w, color) = match hover {
                Some(h) => match h.abs_diff(i) {
                    0 => (26., INK),
                    1 => (20., FAINT),
                    2 => (15., FAINT),
                    _ => (11., FAINT),
                },
                None => (11., if active { MUTED } else { FAINT }),
            };
            bars = bars.child(
                div()
                    .id(ElementId::NamedInteger("turn-dash".into(), i as u64))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.minimap_hover = Some(i);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.goto_turn(i);
                        cx.notify();
                    }))
                    .child(div().w(px(w)).h(px(2.)).rounded_full().bg(rgb(color))),
            );
        }

        let mut wrap = div().relative().child(
            div()
                .id("minimap")
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.minimap_hovered = *hovered;
                    cx.notify();
                }))
                .child(bars),
        );

        if let Some(i) = hover.filter(|i| *i < self.conv.turns.len()) {
            let turn = &self.conv.turns[i];
            let reply = turn
                .items
                .iter()
                .find_map(|it| if let Item::Text { text, .. } = it { Some(preview_text(text)) } else { None })
                .unwrap_or_default();
            let mut card = div()
                .w(px(300.))
                .flex()
                .flex_col()
                .gap_1p5()
                .px_3()
                .py(px(10.))
                .rounded_xl()
                .bg(rgba(0xffffffee))
                .border_1()
                .border_color(rgba(0x0000000d))
                .shadow_lg()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(INK))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(if turn.prompt.is_empty() { "(attachment)".to_string() } else { turn.prompt.clone() }),
                );
            if !reply.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .line_height(relative(1.45))
                        .text_color(rgb(MUTED))
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(reply),
                );
            } else if turn.running {
                card = card.child(div().text_size(px(12.)).text_color(rgb(FAINT)).child("Working…"));
            }
            // The transparent left padding bridges the rail and the card, so
            // the pointer can travel onto the card without it closing.
            let holder = div()
                .id("minimap-card")
                .absolute()
                .left(px(RAIL_W - 6.))
                .top(px(i as f32 * ROW - 12.))
                .pl(px(10.))
                .cursor_pointer()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.minimap_card_hovered = *hovered;
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.goto_turn(i);
                    cx.notify();
                }))
                .child(swing_x(card, "minimap-card-in".into(), -8.));
            wrap = wrap.child(holder);
        }
        wrap
    }

    pub(crate) fn model_label(&self) -> String {
        let agent = self.conv.agent.label();
        let Some(m) = &self.conv.model else { return agent.into() };
        let name = self.conv.models.iter().find(|o| &o.value == m).map(|o| o.name.clone()).unwrap_or_else(|| m.clone());
        match self.conv.effort.as_ref().and_then(ConfigSelect::current_name) {
            Some(e) => format!("{agent}  ·  {name}  ·  {e}"),
            None => format!("{agent}  ·  {name}"),
        }
    }

    pub(crate) fn render_model_picker(&self, compact: bool, pane_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let trigger = div()
            .id("model-trigger")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(11.5))
            .text_color(rgb(if self.model_menu { BODY } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(BODY)).bg(rgb(0xf6f6f7)))
            .cursor_pointer()
            .when(compact, |d| d
                .flex_none()
                .child(svg().path("icons/brain.svg").size(px(15.)).flex_none().text_color(rgb(if self.model_menu { BODY } else { MUTED })))
                .child("Agent"))
            .when(!compact, |d| d.child(self.model_label()).child(div().text_size(px(9.)).child("⌃")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.model_menu = !this.model_menu;
                this.dismiss_sidebar();
                cx.notify();
            }));

        let mut col = div().flex().flex_col().items_end().gap_1p5();
        if let Some((f, _)) = &self.flash {
            col = col.child(div().max_w(px(320_f32.min((pane_width - 28.).max(120.)))).text_size(px(11.5)).text_color(rgb(MUTED)).child(f.clone()));
        }
        if self.model_menu {
            let mut list = div().id("model-list").flex().flex_col().max_h(px(420.)).overflow_y_scroll();
            if compact {
                list = list.child(div().px_2().pt_1().pb_1().text_size(px(10.5)).text_color(rgb(MUTED))
                    .overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.model_label()));
                if let Some((used, size)) = self.conv.context.filter(|(_, size)| *size > 0) {
                    let percent = (used as f64 * 100. / size as f64).round();
                    list = list.child(div().px_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(format!("{percent}% context used")));
                }
                if self.mode_name().is_some() {
                    list = list.child(div().px_2().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Mode"));
                    for (i, mode) in self.conv.modes.iter().enumerate() {
                        let selected = self.conv.mode.as_deref() == Some(mode.value.as_str());
                        let value = mode.value.clone();
                        list = list.child(menu_row(ElementId::NamedInteger("compact-mode".into(), i as u64), selected)
                            .flex().justify_between().gap_2()
                            .child(mode.name.clone()).child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                            .on_click(cx.listener(move |this, _, _, cx| { this.set_mode(value.clone()); cx.notify(); })));
                    }
                }
                if self.access_applies() {
                    list = list.child(div().px_2().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Access"));
                    for (i, access) in crate::access::Access::ALL.into_iter().enumerate() {
                        let selected = self.conv.access == access;
                        list = list.child(menu_row(ElementId::NamedInteger("compact-access".into(), i as u64), selected)
                            .flex().flex_col().gap_0p5()
                            .child(div().flex().justify_between().gap_2()
                                .child(div().text_color(rgb(if access == crate::access::Access::Full { DANGER } else { INK })).child(access.label()))
                                .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" })))
                            .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child(access.description()))
                            .on_click(cx.listener(move |this, _, _, cx| { this.set_access(access); cx.notify(); })));
                    }
                    let is_default = self.project_access() == self.conv.access;
                    list = list.child(menu_row("compact-access-default".into(), false)
                        .text_color(rgb(if is_default { FAINT } else { ACCENT }))
                        .child(if is_default { "Current access is the project default" } else { "Use current access for new conversations" })
                        .on_click(cx.listener(move |this, _, _, cx| { if !is_default { this.set_project_access(); } cx.notify(); })));
                }
                list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000f)));
            }
            list = list.child(div().px_2().pt_1().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Agent"));
            for (i, agent) in Agent::all().into_iter().enumerate() {
                let installed = self.remote_host.is_some() || agent.installed();
                let selected = agent.id() == self.conv.agent.id();
                list = list.child(
                    menu_row(ElementId::NamedInteger("agent".into(), i as u64), selected)
                        .flex()
                        .justify_between()
                        .gap_4()
                        .when(!installed, |d| d.text_color(rgb(FAINT)))
                        .child(agent.label().to_string())
                        .child(div().text_color(rgb(if selected { ACCENT } else { FAINT })).child(if selected {
                            "✓"
                        } else if installed {
                            ""
                        } else {
                            "not installed"
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_agent(agent.clone());
                            cx.notify();
                        })),
                );
            }
            list = list.child(
                menu_row("agent-browse".into(), false).text_color(rgb(MUTED)).child("Browse agents…").on_click(cx.listener(|this, _, _, cx| {
                    this.open_agent_registry(cx);
                    cx.notify();
                })),
            );
            if !self.conv.turns.is_empty() {
                list = list.child(div().px_2().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Continue conversation with"));
                for (i, agent) in Agent::all().into_iter().enumerate().filter(|(_, a)| a.id() != self.conv.agent.id()) {
                    let installed = self.remote_host.is_some() || agent.installed();
                    list = list.child(menu_row(ElementId::NamedInteger("handoff-agent".into(), i as u64), false)
                        .flex().justify_between().gap_4()
                        .when(!installed, |d| d.text_color(rgb(FAINT)))
                        .child(agent.label().to_string())
                        .child(div().text_color(rgb(FAINT)).child(if installed { "" } else { "not installed" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.handoff_agent(agent.clone());
                            cx.notify();
                        })));
                }
            }
            list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000f)));
            if self.conv.models.is_empty() {
                list = list.child(div().px_2().py_1p5().text_color(rgb(FAINT)).child("Models load once the agent starts"));
            }
            let mut last_group: Option<String> = None;
            for (i, m) in self.conv.models.iter().enumerate() {
                if m.group != last_group {
                    if let Some(g) = &m.group {
                        list = list.child(div().px_2().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(g.clone()));
                    }
                    last_group = m.group.clone();
                }
                let selected = self.conv.model.as_deref() == Some(m.value.as_str());
                let value = m.value.clone();
                list = list.child(
                    menu_row(ElementId::NamedInteger("model".into(), i as u64), selected)
                        .flex()
                        .justify_between()
                        .gap_4()
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(m.name.clone()))
                        .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_model(value.clone());
                            cx.notify();
                        })),
                );
            }
            if let Some(effort) = &self.conv.effort {
                list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000f)));
                list = list.child(div().px_2().pt_1().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Reasoning"));
                for (i, (value, name)) in effort.options.iter().enumerate() {
                    let selected = effort.current.as_deref() == Some(value.as_str());
                    let value = value.clone();
                    list = list.child(
                        menu_row(ElementId::NamedInteger("effort".into(), i as u64), selected)
                            .flex()
                            .justify_between()
                            .gap_4()
                            .child(name.clone())
                            .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_effort(value.clone());
                                cx.notify();
                            })),
                    );
                }
            }
            col = col.child(fade_in(
                menu_panel()
                    .id("model-menu")
                    .w(px(280_f32.min((pane_width - 28.).max(120.))))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.model_menu = false;
                        cx.notify();
                    }))
                    .child(list),
                "model-menu-in".into(),
            ));
        }
        let reading = self.usage_reading.as_ref().filter(|(id, _)| id == self.conv.agent.id()).map(|(_, reading)| reading);
        let windows = match reading {
            Some(crate::agent_usage::Reading::Ready(windows)) => Some(windows),
            _ => None,
        };
        // The most constrained reported window is the useful aggregate: it
        // tells you when any limit will run out without averaging unlike periods.
        let remaining = windows.and_then(|windows| windows.iter().map(|w| w.left).min());
        let mut indicator = div().id("agent-usage-indicator").relative().size(px(24.))
            .flex().items_center().justify_center()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.usage_hovered != *hovered {
                    this.usage_hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(div().size(px(15.)).rounded_full().border_1().border_color(rgb(0xd9d9dd))
                .when_some(remaining, |d, remaining| d.child(
                    svg().path(SharedString::from(format!("usage-ring/{remaining}.svg"))).size(px(13.)).text_color(rgb(MUTED))
                )));
        if self.usage_hovered {
            let mut card = div().flex().flex_col().gap(px(3.)).w(px(150.))
                .px_2().py_1p5().rounded_md().bg(rgb(0xffffff))
                .border_1().border_color(rgba(0x00000012)).shadow_lg()
                .text_size(px(10.5));
            if let Some(windows) = windows {
                card = card.child(div().text_color(rgb(FAINT)).child("Lowest remaining"));
                for window in windows {
                    card = card.child(div().flex().justify_between().gap_2()
                        .child(div().text_color(rgb(MUTED)).child(window.label.clone()))
                        .child(div().text_color(rgb(INK)).child(format!("{}% left", window.left))));
                }
            } else {
                let message = if matches!(reading, Some(crate::agent_usage::Reading::Loading)) {
                    "Loading usage…"
                } else { "Usage unavailable" };
                card = card.child(div().text_color(rgb(MUTED)).child(message));
            }
            indicator = indicator.child(div().absolute().bottom(px(24.))
                .when(compact, |d| d.right_0()).when(!compact, |d| d.left_0())
                .pb_1().child(card));
        }
        col.child(div().flex().items_center().gap_1().child(indicator).child(trigger)).into_any_element()
    }

    /// `title_w`: with a side panel open, the width of the chat column, in
    /// window pixels. The bar then spans the whole pane: the title stays
    /// centred over the chat and the buttons sit at the far right, above the
    /// panel, rather than leaving the panel's top empty.
    /// `fade`: where the chat area is (left and width, in window pixels
    /// within the pane), so text scrolling under the bar fades there only.
    pub(crate) fn render_topbar(&self, fade: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let hide_icons = crate::app_state::topbar_icons_auto_hide() && !(self.topbar_hovered || self.pane_controls_hovered);
        let label = self
            .conv.title
            .clone()
            .unwrap_or_else(|| self.workspace.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
        // Room for the window's traffic lights, in the pane that has them.
        let lights = f32::from(self.pane.origin.x) < 1. && f32::from(self.pane.origin.y) < 1.;
        // A pane against a pinned sidebar leaves the chat buttons to the
        // sidebar's header, which shows them for the pane with the keyboard.
        let tools = !(self.docked_w > 0. && f32::from(self.pane.origin.x) <= self.docked_w + 2.);
        let switcher_bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let measured_bounds = switcher_bounds.clone();
        let switcher =
                div()
                    .id("place-switcher")
                    .relative()
                    .flex()
                    .flex_shrink()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .max_w(px(125.))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_size(px(12.))
                    // With several panes, the one with the keyboard reads darker.
                    .text_color(rgb(if self.pane_multi && self.pane_focused { BODY } else { 0xb0b0b5 }))
                    .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(BODY)))
                    .cursor_pointer()
                    .when(!self.place.is_empty(), |d| {
                        d.child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(rgb(if self.pane_multi && self.pane_focused { INK } else { MUTED })).child(self.place.clone()))
                    })
                    .when(self.conv.title.is_some() || self.place.is_empty(), |d| {
                        d.when(!self.place.is_empty(), |d| d.child(div().flex_none().text_color(rgb(FAINT)).child("·")))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                    })
                    .child(div().flex_none().text_size(px(9.)).text_color(rgb(FAINT)).child("⌄"))
                    .child(gpui::canvas(move |bounds: Bounds<Pixels>, _, _| measured_bounds.set(Some(bounds)), |_, _, _, _| {})
                        .absolute().inset_0())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(bounds) = switcher_bounds.get() {
                            cx.emit(shell::ShellEvent::ToggleSwitcherAt(bounds));
                        } else {
                            cx.emit(shell::ShellEvent::ToggleSwitcher);
                        }
                    }));
        let context = match self.active_tool_tab() {
            Some(docks::Tool::Terminal) => self.render_terminal_header(cx),
            Some(docks::Tool::Browser) => {
                let selector = self.render_view_switcher(cx);
                let tabs = self.render_browser_tabs(cx);
                div().flex().flex_shrink().min_w_0().items_center().h_full()
                    .child(selector).children(tabs).into_any_element()
            }
            Some(docks::Tool::Extension) => self.render_ext_toolbar(cx),
            Some(_) => self.render_file_tabs(false, cx),
            None => {
                let editing = matches!(self.bench.doc, Some(workbench::Doc::File));
                let tabs = self.render_file_tabs(editing, cx);
                let actions = editing.then(|| self.render_editor_actions(cx));
                div().flex().flex_shrink().min_w_0().items_center().h_full()
                    .child(tabs).children(actions).into_any_element()
            }
        };
        // Three columns: the two sides share what's left equally, so the
        // title stays centred, but the controls never get less than they
        // need and the title gives way instead.
        div()
            .id("chat-topbar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(38.))
            .flex()
            .items_center()
            // Text scrolling up passes under the bar and fades out, rather
            // than running into its title and buttons.
            .bg(page_fade(0., 1.))
            // Clicking the bar leaves the keyboard in the chat pane it was in,
            // so its buttons act on that pane.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.topbar_hovered != *hovered {
                    this.topbar_hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(div().absolute().top(px(38.)).left(gpui::px(fade.0)).w(gpui::px(fade.1)).h(px(22.)).bg(page_fade(180., 0.)))
            // History, the inbox, search and a new chat, beside the traffic lights; they
            // act on the chat pane with the keyboard.
            .child(div().flex_1().min_w(gpui::px(if lights { LIGHTS_W } else { 8. }) + if tools { px(7. * 24. + 6. * 2. + 12.) } else { px(0.) }))
            .when(tools, |d| d.child(self.render_chat_tools(self.focused_chat_sidebar(cx), lights, hide_icons, cx)))
            // The workspace picker.
            .child(div().flex().flex_shrink().min_w_0().max_w_full().h_full().items_center()
                .child(switcher).child(context))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_0p5()
                    .pl_2()
                    .pr(px(12.))
                    .when(hide_icons, |d| d.opacity(0.))
                    .child(self.topbar_icon("top-files", "icons/files.svg", self.bench.open && self.bench.tab == Some(workbench::Tab::Files), false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toggle_workbench(workbench::Tab::Files, cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        self.topbar_icon(
                            "top-changes",
                            "icons/branch.svg",
                            self.bench.open && self.bench.tab != Some(workbench::Tab::Files),
                            self.bench.change_count() > 0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_workbench(workbench::Tab::Changes, cx);
                            cx.notify();
                        })),
                    )
                    .child(self.topbar_icon("top-terminal", "icons/terminal.svg", self.term.open, false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.tool_visible(docks::Tool::Terminal) {
                                this.close_tool(docks::Tool::Terminal);
                            } else {
                                this.open_terminal();
                            }
                            cx.notify();
                        },
                    )))
                    .child(self.topbar_icon("top-browser", "icons/globe.svg", self.browser.open, false).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_browser();
                        cx.notify();
                    })))
                    .children(self.render_pinned_extensions(cx))
                    .child(self.topbar_icon("top-extensions", "icons/extensions.svg", self.extensions_shown(), false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.extensions_shown() {
                                this.settings = false;
                            } else {
                                this.open_extensions(cx);
                            }
                            cx.notify();
                        },
                    )))

                    .when(self.pane_multi, |d| {
                        d.child(
                            self.topbar_icon(
                                "pane-zoom",
                                if self.pane_zoomed { "icons/restore.svg" } else { "icons/maximize.svg" },
                                self.pane_zoomed,
                                false,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleZoom))),
                        )
                        .when(!self.pane_zoomed, |d| {
                            d.child(
                                self.topbar_icon("pane-close", "icons/close.svg", false, false)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ClosePane))),
                            )
                        })
                    }),
            )
            .into_any_element()
    }
}
