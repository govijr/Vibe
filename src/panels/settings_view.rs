//! Drawing the settings card: general, editor and MCP settings, and the context meter.

use super::*;

impl Gx {
    pub fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.cookie_import.open {
            return self.render_cookie_import(cx);
        }
        if self.pair_phone.open {
            return self.render_pair_phone(cx);
        }
        if self.exts.open {
            return self.render_extensions(cx);
        }
        if self.agent_reg.open {
            return self.render_agent_registry(cx);
        }
        let width = 760_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let padding = if width < 420. { 16. } else { 24. };
        let sidebar_width = if width < 500. { 96. } else { 145. };
        let content_width = (width - sidebar_width - 2. * padding - 2.).max(0.);

        let size = div()
            .flex()
            .items_center()
            .gap_1()
            .child(segment("zoom-out".into(), "A−", false).on_click(cx.listener(|this, _, _, cx| {
                this.set_zoom(theme::step_zoom(false), cx)
            })))
            .child(div().w(px(52.)).text_center().text_color(rgb(BODY)).child(format!("{}%", (self.zoom * 100.).round())))
            .child(segment("zoom-in".into(), "A+", false).on_click(cx.listener(|this, _, _, cx| {
                this.set_zoom(theme::step_zoom(true), cx)
            })));
        let notify = div()
            .flex()
            .gap_1()
            .child(segment("notify-on".into(), "On", self.notify).on_click(cx.listener(|this, _, _, cx| {
                this.set_notify(true);
                cx.notify();
            })))
            .child(segment("notify-off".into(), "Off", !self.notify).on_click(cx.listener(|this, _, _, cx| {
                this.set_notify(false);
                cx.notify();
            })));
        let sounds_on = crate::app_state::load_state("agent_sounds").as_deref() != Some("off");
        let sounds = div().flex().gap_1()
            .child(segment("agent-sounds-on".into(), "On", sounds_on).on_click(cx.listener(|_, _, _, cx| {
                crate::app_state::save_state("agent_sounds", "on");
                cx.notify();
            })))
            .child(segment("agent-sounds-off".into(), "Off", !sounds_on).on_click(cx.listener(|_, _, _, cx| {
                crate::app_state::save_state("agent_sounds", "off");
                cx.notify();
            })));
        let topbar_hidden = crate::app_state::topbar_icons_auto_hide();
        let topbar = div()
            .flex()
            .gap_1()
            .child(segment("topbar-autohide-on".into(), "On", topbar_hidden).on_click(cx.listener(|this, _, _, cx| {
                this.set_topbar_icons_auto_hide(true, cx);
            })))
            .child(segment("topbar-autohide-off".into(), "Off", !topbar_hidden).on_click(cx.listener(|this, _, _, cx| {
                this.set_topbar_icons_auto_hide(false, cx);
            })));
        let topbar_hint = crate::keymap::hint("ToggleTopbarIcons");
        let topbar_detail = if topbar_hint.is_empty() {
            "Toolbar buttons appear only while you hover over the top bar.".to_string()
        } else {
            format!("Toolbar buttons appear only while you hover over the top bar. {topbar_hint} toggles this setting.")
        };
        let mut agents = div().flex().flex_wrap().gap_1();
        for a in Agent::all() {
            let selected = a.id() == self.conv.agent.id();
            agents = agents.child(segment(ElementId::Name(format!("agent-{}", a.id()).into()), a.label(), selected).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_agent(a.clone());
                    cx.notify();
                }),
            ));
        }
        let folder = div()
            .id("settings-folder")
            .text_color(rgb(BODY))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(format!("{}  ·  Change {}", self.workspace.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), crate::keymap::hint("OpenFolder")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings = false;
                this.choose_folder(cx);
                cx.notify();
            }));
        let context = match self.conv.context {
            Some((used, size)) => format!("{} of {} tokens", short_count(used), short_count(size)),
            None => "Shows after the first reply".into(),
        };

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(padding))
            .h(px(46.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(INK))
                    .child("Settings"),
            )
            .child(
                self.topbar_icon("settings-close", "icons/close.svg", false, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings = false;
                        cx.notify();
                    })),
            );
        let mut sidebar = div().w(px(sidebar_width)).flex_none().flex().flex_col().gap_1()
            .p(px(10.)).border_r_1().border_color(rgba(0x00000010));
        for (index, label) in ["Appearance", "General", "Editor", "Tools"].iter().enumerate() {
            let active = self.settings_section == index;
            sidebar = sidebar.child(div().id(ElementId::NamedInteger("settings-category".into(), index as u64))
                .px(px(10.)).py(px(7.)).rounded_md().cursor_pointer()
                .text_color(rgb(if active { INK } else { MUTED }))
                .when(active, |d| d.bg(rgb(HOVER_BG)).font_weight(FontWeight::MEDIUM))
                .hover(|d| d.bg(rgb(HOVER_BG)))
                .child(*label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_section = index;
                    this.picker.slot = None;
                    this.picker.editing_hex = false;
                    cx.notify();
                })));
        }
        let body = div()
            .id("settings-body")
            .min_h_0()
            .overflow_y_scroll()
            .px(px(padding))
            .pt(px(4.))
            .pb(px(20.))
            .when(self.settings_section == 0, |body| body
                .child(settings_heading("Appearance").mb_2())
                .child(self.render_theme_settings(content_width, cx))
                .child(settings_row("Text size").mt_2().child(size)))
            .when(self.settings_section == 1, |body| body.child(settings_section().child(settings_heading("General"))
                .child(settings_row("Notify when done").child(notify))
                .child(settings_row("Agent sounds").child(sounds))
                .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child("Play a sound when an agent finishes, needs you, or encounters an error."))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(MUTED))
                        .child("Notifications appear when a reply finishes or needs your OK while gx is in the background."),
                )
                .child(settings_row("Hide top bar icons").child(topbar))
                .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child(topbar_detail))
                .child(settings_row("Agent").child(agents))
                .child(settings_row("Folder").child(folder))
                .child(
                    settings_row("Keyboard shortcuts").child(
                        div()
                            .id("settings-shortcuts")
                            .text_color(rgb(ACCENT))
                            .hover(|s| s.text_color(rgb(INK)))
                            .cursor_pointer()
                            .child("Customize…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_shortcuts();
                                cx.notify();
                            })),
                    ),
                )
                .child(
                    settings_row("Setup").child(
                        div()
                            .id("settings-onboarding")
                            .text_color(rgb(ACCENT))
                            .hover(|s| s.text_color(rgb(INK)))
                            .cursor_pointer()
                            .child("Run setup again…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_onboarding(None, cx);
                            })),
                    ),
                )
                .when(cfg!(unix), |section| section.child(
                    settings_row("Phone").child(
                        div()
                            .id("settings-pair-phone")
                            .text_color(rgb(ACCENT))
                            .hover(|s| s.text_color(rgb(INK)))
                            .cursor_pointer()
                            .child("Pair a phone…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_pair_phone(cx);
                                cx.notify();
                            })),
                    ),
                ))
                .child(settings_row("Context used").child(div().text_color(rgb(BODY)).child(context)))))
            .when(self.settings_section == 2, |body| body.child(self.render_editor_settings(cx)))
            .when(self.settings_section == 3, |body| body.child(self.render_mcp_settings(cx)));

        let card = div()
            .id("settings")
            .w(px(width))
            .max_h(gpui::px((self.window_size.1 - 48.).max(0.)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000013))
            .shadow_lg()
            .occlude()
            .text_size(px(11.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings = false;
                cx.notify();
            }))
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(body.flex_1().min_w_0()));
        self.overlay(fade_in(card, "settings-in".into()).into_any_element(), None)
    }

    pub(super) fn render_editor_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::workbench::{AutoSave, Indentation};

        let settings = self.editor_settings;
        settings_section()
            .child(settings_heading("Editor"))
            .child(editor_setting_row("auto-save", "Auto Save", settings.auto_save, &[
                ("When leaving file", AutoSave::OnNavigation),
                ("After 1 second", AutoSave::AfterDelay),
            ], cx, |s, value| s.auto_save = value))
            .child(editor_setting_row("indentation", "Indentation", settings.indentation, &[
                ("Detect", Indentation::Detect),
                ("2 spaces", Indentation::TwoSpaces),
                ("4 spaces", Indentation::FourSpaces),
                ("Tabs", Indentation::Tabs),
            ], cx, |s, value| s.indentation = value))
            .child(editor_setting_row("line-numbers", "Line numbers", settings.line_numbers, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.line_numbers = value))
            .child(editor_setting_row("word-wrap", "Word wrap", settings.word_wrap, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.word_wrap = value))
            .child(editor_setting_row("auto-pairs", "Auto-close pairs", settings.auto_pairs, &[
                ("On", true), ("Off", false),
            ], cx, |s, value| s.auto_pairs = value))
    }
}

impl Gx {
    pub(crate) fn render_mcp_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = settings_section();
        col = col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(settings_heading("Tools (MCP servers)"))
                .child(
                    div()
                        .id("edit-mcp")
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                        .cursor_pointer()
                        .child("Edit servers…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_mcp(cx);
                            cx.notify();
                        })),
                ),
        );
        // gx's own browser tools come first.
        let on = self.builtin_browser_on();
        let detail = if matches!(self.conv.status, Status::Ready) && !self.mcp_http {
            format!("{} can't connect to it", self.conv.agent.label())
        } else {
            "Lets the agent open, read, click and type in the browser panel".to_string()
        };
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_h(px(38.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(div().text_color(rgb(BODY)).child("Browser"))
                                .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("built in")),
                        )
                        .child(div().text_size(px(11.)).text_color(rgb(FAINT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail)),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(segment("builtin-browser-on".into(), "On", on).on_click(cx.listener(|this, _, _, cx| {
                            this.set_builtin_browser(true);
                            cx.notify();
                        })))
                        .child(segment("builtin-browser-off".into(), "Off", !on).on_click(cx.listener(|this, _, _, cx| {
                            this.set_builtin_browser(false);
                            cx.notify();
                        }))),
                ),
        );
        // Computer use: off until turned on, and asks before touching each app.
        let desktop_on = self.desktop_on();
        let installed = crate::desktop::find_bin().is_some();
        let detail = if !installed {
            format!("Needs agent-desktop: {}", crate::desktop::INSTALL_HINT)
        } else if matches!(self.conv.status, Status::Ready) && !self.mcp_http {
            format!("{} can't connect to it", self.conv.agent.label())
        } else {
            "Lets the agent see and use other apps. It asks you before touching each one".to_string()
        };
        col = col.child(builtin_row("desktop", "Computer use", detail, desktop_on, cx, |this, on| {
            save_state("desktop", if on { "on" } else { "off" });
            this.apply_desktop_setting();
        }));
        if desktop_on {
            col = col.child(builtin_row(
                "desktop-headed",
                "Real mouse and keyboard",
                "Off: the agent works through accessibility only, without moving your pointer".into(),
                self.desktop_headed(),
                cx,
                |this, on| {
                    save_state("desktop_headed", if on { "on" } else { "off" });
                    this.apply_desktop_setting();
                },
            ));
        }
        if self.mcp_servers.is_empty() && self.mcp_errors.is_empty() {
            col = col.child(
                div()
                    .text_size(px(11.5))
                    .line_height(relative(1.5))
                    .text_color(rgb(FAINT))
                    .child("Add your own with Edit servers… Every agent gets the same tools."),
            );
        }
        let pinned = crate::ext_panel::pinned();
        for (i, server) in self.mcp_servers.iter().enumerate() {
            let allowed = self.mcp_state.is_allowed(server, &self.workspace);
            let on = self.mcp_state.is_on(server, &self.workspace);
            let unsupported = match &server.spec {
                mcp::Spec::Stdio { .. } => false,
                mcp::Spec::Http { sse, .. } => matches!(self.conv.status, Status::Ready) && !(if *sse { self.mcp_sse } else { self.mcp_http }),
            };
            let mut name = div().flex().items_center().gap_1p5().child(div().text_color(rgb(BODY)).child(server.name.clone()));
            if server.source == mcp::Source::Project {
                name = name.child(
                    div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child("this project"),
                );
            }
            let detail = if unsupported {
                format!("{} can't connect to this kind of server", self.conv.agent.label())
            } else {
                server.summary()
            };
            let ix = i;
            let control = if allowed {
                div()
                    .flex()
                    .gap_1()
                    .child(segment(ElementId::NamedInteger("mcp-on".into(), i as u64), "On", on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.toggle_mcp(ix, true);
                            cx.notify();
                        },
                    )))
                    .child(segment(ElementId::NamedInteger("mcp-off".into(), i as u64), "Off", !on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.toggle_mcp(ix, false);
                            cx.notify();
                        },
                    )))
                    .into_any_element()
            } else {
                segment(ElementId::NamedInteger("mcp-allow".into(), i as u64), "Allow", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_mcp(ix, true);
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let open = (server.source == mcp::Source::Global && self.ext_panels.installed.contains_key(&server.name)).then(|| {
                let id = server.name.clone();
                segment(ElementId::NamedInteger("mcp-open".into(), i as u64), "Open", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_ext_from_card(&id);
                        cx.notify();
                    }))
            });
            // Pinning puts a button for the panel in the top bar, which
            // needs an icon: without one, Pin says how to add it.
            let manifest = (server.source == mcp::Source::Global).then(|| self.ext_panels.installed.get(&server.name)).flatten();
            let pin = manifest.map(|m| {
                let id = server.name.clone();
                let is_pinned = pinned.contains(&id);
                segment(ElementId::NamedInteger("mcp-pin".into(), i as u64), if is_pinned { "Unpin" } else { "Pin" }, is_pinned)
                    .when(m.icon.is_none() && !is_pinned, |d| d.text_color(rgb(FAINT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_pin_extension(&id);
                        cx.notify();
                    }))
            });
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(38.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(name)
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if unsupported { DANGER } else { FAINT }))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(detail),
                            ),
                    )
                    .children(pin)
                    .children(open)
                    .child(control),
            );
        }
        for e in &self.mcp_errors {
            col = col.child(div().text_size(px(11.)).text_color(rgb(DANGER)).child(e.clone()));
        }
        {
            col = col.child(
                div()
                    .pt_1()
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Browser access turns off immediately. Other connection changes apply to your next conversation. Project servers stay off until you allow them."),
            );
        }
        col.into_any_element()
    }
}

impl Gx {
    /// "62% context" near the model picker once the window is half full.
    pub fn render_context_meter(&self) -> Option<AnyElement> {
        let (used, size) = self.conv.context?;
        if size == 0 {
            return None;
        }
        let ratio = used as f64 / size as f64;
        if ratio < 0.5 {
            return None;
        }
        let color = if ratio >= 0.85 { DANGER } else { 0xa5a5aa };
        Some(
            div()
                .px_2()
                .py_1()
                .text_size(px(11.5))
                .text_color(rgb(color))
                .child(format!("{}% context", (ratio * 100.).round()))
                .into_any_element(),
        )
    }
}
