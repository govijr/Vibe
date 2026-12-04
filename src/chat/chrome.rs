//! Drawing the window chrome: minimap, model picker, sidebar and top bar.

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

    pub(crate) fn render_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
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
            .child(self.model_label())
            .child(div().text_size(px(9.)).child("⌃"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.model_menu = !this.model_menu;
                this.dismiss_sidebar();
                cx.notify();
            }));

        let mut col = div().flex().flex_col().items_end().gap_1p5();
        if let Some((f, _)) = &self.flash {
            col = col.child(div().max_w(px(320.)).text_size(px(11.5)).text_color(rgb(MUTED)).child(f.clone()));
        }
        if self.model_menu {
            let mut list = div().id("model-list").flex().flex_col().max_h(px(420.)).overflow_y_scroll();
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
                    .w(px(280.))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.model_menu = false;
                        cx.notify();
                    }))
                    .child(list),
                "model-menu-in".into(),
            ));
        }
        col.child(trigger).into_any_element()
    }

    pub(crate) fn render_session_row(&self, s: &SessionRow, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.conv.session_id.as_deref() == Some(s.id.as_str());
        let folder = s.cwd.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
        let when = s.updated.as_deref().map(relative_time).unwrap_or_default();
        let meta = [folder, when].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  ");
        let (id, cwd) = (s.id.clone(), s.cwd.clone());
        let group: SharedString = format!("session-{}", s.id).into();
        let confirming = self.confirm_delete.as_deref() == Some(s.id.as_str());
        let small = |id: &'static str, label: &str, color: u32| {
            div()
                .id(id)
                .px_1p5()
                .rounded_sm()
                .text_size(px(11.))
                .text_color(rgb(color))
                .hover(|d| d.text_color(rgb(INK)).bg(rgba(0x0000000a)))
                .cursor_pointer()
                .child(label.to_string())
        };
        let (rename_id, delete_id) = (s.id.clone(), s.id.clone());
        let tools = div()
            .flex()
            .gap_0p5()
            .when(!confirming, |d| d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.)))
            .child(small("rename", "Rename", MUTED).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.start_rename(rename_id.clone());
                    cx.notify();
                },
            )))
            .child(
                small("delete", if confirming { "Delete?" } else { "Delete" }, if confirming {
                    DANGER
                } else {
                    MUTED
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.confirm_delete.as_deref() == Some(delete_id.as_str()) {
                        this.delete_session(delete_id.clone());
                    } else {
                        this.confirm_delete = Some(delete_id.clone());
                    }
                    cx.notify();
                })),
        );
        div()
            .id(group.clone())
            .group(group)
            .flex()
            .flex_col()
            .gap_0p5()
            .px_3()
            .py_2()
            .rounded_lg()
            .when(selected, |d| d.bg(rgb(HOVER_BG)))
            .hover(|d| d.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(INK))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(s.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(rgb(0xa5a5aa)).child(meta))
                    .child(tools),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_delete = None;
                // The history panel can belong to the workspace Gx while a
                // split chat has focus. Route the selection the same way as
                // the toolbar actions so reopening history follows that chat.
                this.dismiss_sidebar();
                if !this.on_focused_chat(cx, |g, _| g.load_session(id.clone(), cwd.clone())) {
                    this.load_session(id.clone(), cwd.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let all_folders = self.remote_host.is_none() && self.all_history_folders;
        let rows: Vec<_> = self.sessions.iter().enumerate().filter_map(|(i, s)| {
            (all_folders || s.cwd.is_empty() || std::path::Path::new(&s.cwd) == self.workspace).then_some(i)
        }).collect();
        let scope = div().flex().gap_1().px_2().mb_2().children([
            (false, "This folder"),
            (true, "All folders"),
        ].into_iter().map(|(all, label)| {
            div().id(label).px_2().py_1().rounded_md().text_size(px(11.)).text_color(rgb(MUTED))
                .when(all == all_folders, |d| d.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                .hover(|d| d.bg(rgb(HOVER_BG))).cursor_pointer().child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.all_history_folders = all;
                    this.confirm_delete = None;
                    cx.notify();
                }))
        }));
        let list = if rows.is_empty() {
            let message = if self.sessions_loading || matches!(self.conv.status, Status::Starting) {
                "Loading…"
            } else if all_folders {
                "No conversations yet"
            } else {
                "No conversations in this folder yet"
            };
            div().px_4().py_2().text_size(px(12.5)).text_color(rgb(FAINT)).child(message).into_any_element()
        } else {
            let list_id = if all_folders { "all-folder-sessions" } else { "current-folder-sessions" };
            gpui::uniform_list(
                list_id,
                rows.len(),
                cx.processor(move |this: &mut Gx, range: Range<usize>, _, cx| {
                    range.filter_map(|row| {
                        let i = *rows.get(row)?;
                        Some(this.render_session_row(this.sessions.get(i)?, cx))
                    }).collect::<Vec<_>>()
                }),
            )
            .px_2().flex_1().min_h_0().into_any_element()
        };

        // The header repeats the top bar's left buttons in the same spot, so
        // they stay put while the list is open; the clock closes it. Beside
        // a pinned inbox they sit where that leaves room.
        let docked = self.history_docked();
        let header = div()
            .relative()
            .flex_none()
            .h(gpui::px(LIGHTS_Y * 2.))
            .mb_2()
            // Beside a pinned inbox, whose header has them already, it
            // doesn't repeat them.
            .when(self.dock_left < 1., |d| d.child(self.render_chat_tools(true, true, false, cx)))
            .child(
                div()
                    .absolute()
                    .right(px(10.))
                    .top(gpui::px(LIGHTS_Y - 12. * self.zoom))
                    .child(pin_button("history-pin", docked).on_click(cx.listener(|_, _, _, cx| {
                        let pin = !sidebar_pinned(Sidebar::History);
                        set_sidebar_pinned(Sidebar::History, pin);
                        cx.emit(shell::ShellEvent::PinsChanged);
                        cx.notify();
                    }))),
            );

        // The whole window's height on its left edge, over every pane and
        // dock, wherever this chat pane sits in the window. Pinned, it sits
        // in the room the shell keeps for it beside the panes.
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let panel = div()
            .id("sidebar")
            .absolute()
            .left(gpui::px(self.dock_left - x))
            .top(gpui::px(-y))
            .h(gpui::px(self.window_size.1))
            .w(px(sidebar_width(Sidebar::History)))
            .flex()
            .flex_col()
            .pb_4()
            .bg(rgb(0xfcfcfd))
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .when(!docked, |d| d.shadow_lg())
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.dismiss_sidebar();
                cx.notify();
            }))
            .child(header)
            .when(self.remote_host.is_none(), |d| d.child(scope))
            .child(list)
            .with_animation("sidebar-in", Animation::new(Duration::from_millis(SWING_MS)), |el, t| {
                el.opacity((t * 2.2).min(1.)).ml(px(-28. * (1. - theme::swing(t))))
            });
        gpui::deferred(panel).with_priority(2).into_any_element()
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
        let switcher =
                div()
                    .id("place-switcher")
                    .flex()
                    .flex_shrink()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .max_w(px(460.))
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
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleSwitcher)));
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
            .child(div().flex_1().min_w(gpui::px(if lights { LIGHTS_W } else { 8. }) + if tools { px(5. * 24. + 4. * 2. + 12.) } else { px(0.) }))
            .when(tools, |d| d.child(self.render_chat_tools(self.focused_chat_sidebar(cx), lights, hide_icons, cx)))
            // The workspace picker.
            .child(switcher)
            .child(
                div()
                    .flex_1()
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
