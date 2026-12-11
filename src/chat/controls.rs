//! Drawing the controls around the prompt: completions, pickers, steps, asks and empty states.

use super::*;

/// Give short drafts a display-sized voice, then make room as they grow.
fn prompt_font_size(text: &str, width: f32) -> f32 {
    if text.is_empty() {
        return 15.;
    }
    let max_size = (156. * (width / 580.).clamp(0., 1.).sqrt()).clamp(48., 156.);
    // Newlines take up vertical space even when the lines themselves are short.
    let length = text.chars().map(|c| if c == '\n' { 20 } else { 1 }).sum::<usize>() as f32;
    (max_size * (40. / length.max(40.)).sqrt()).clamp(15., max_size)
}

impl Gx {
    pub(crate) fn render_completion(&self, c: &Completion, width: Pixels, max_height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let commands = c.trigger == Trigger::Slash;
        let mut list = div().id("completion-list").flex().flex_col().max_h(max_height).overflow_y_scroll().track_scroll(&self.completion_scroll);
        let mut last = None;
        for (i, ch) in c.choices.iter().enumerate() {
            if last != Some(ch.kind) {
                last = Some(ch.kind);
                list = list.child(
                    div()
                        .flex_none()
                        .px_2()
                        .pt(px(if i == 0 { 4. } else { 10. }))
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(FAINT))
                        .child(ch.kind.heading()),
                );
            }
            let selected = i == c.selected;
            let label = div()
                .flex_none()
                .max_w(px(if commands { 360. } else { 260. }))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(rgb(INK))
                .child(ch.label.clone());
            let detail = div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child(ch.detail.clone());
            let row = menu_row(ElementId::NamedInteger("complete".into(), i as u64), selected).flex_none().on_click(cx.listener(move |this, _, _, cx| {
                this.accept_completion(Some(i), cx);
                cx.notify();
            }));
            // Commands read as name over description; files as icon, name, folder.
            let row = if commands {
                row.flex().flex_col().gap_0p5().child(label).when(!ch.detail.is_empty(), |d| d.child(detail))
            } else {
                row.flex().items_center().gap_2().child(mention_icon(ch.kind, &ch.label)).child(label).child(detail)
            };
            list = list.child(row);
        }
        let panel = menu_panel().w(width).border_0().child(list);
        fade_in(panel, format!("complete-{}", c.range.start)).into_any_element()
    }

    pub(crate) fn render_mode_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.mode_name()?;
        let trigger = div()
            .id("mode-trigger")
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(11.5))
            .text_color(rgb(if self.mode_menu { BODY } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(BODY)).bg(rgb(0xf6f6f7)))
            .cursor_pointer()
            .child(name)
            .on_click(cx.listener(|this, _, _, cx| {
                this.mode_menu = !this.mode_menu;
                this.model_menu = false;
                this.dismiss_sidebar();
                cx.notify();
            }));
        let mut col = div().relative().child(trigger);
        if self.mode_menu {
            let mut panel = menu_panel().id("mode-menu").w(px(300.)).on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.mode_menu = false;
                this.access_menu = false;
                cx.notify();
            }));
            for (i, m) in self.conv.modes.iter().enumerate() {
                let selected = self.conv.mode.as_deref() == Some(m.value.as_str());
                let value = m.value.clone();
                panel = panel.child(
                    menu_row(ElementId::NamedInteger("mode".into(), i as u64), selected)
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(m.name.clone())
                                .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" })),
                        )
                        .when(!m.description.is_empty(), |d| {
                            d.child(div().text_size(px(11.)).line_height(relative(1.4)).text_color(rgb(MUTED)).child(m.description.clone()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_mode(value.clone());
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(div().px_2().pt_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("⇧tab switches modes"));
            col = col.child(div().absolute().bottom(px(30.)).right_0().child(fade_in(panel, "mode-menu-in".into())));
        }
        Some(col.into_any_element())
    }

    /// What the next message quotes, above the prompt box.
    pub(crate) fn render_quote_note(&self, quote: &Quote, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap_3()
            .pl_3()
            .border_l_2()
            .border_color(rgb(LIME))
            .text_size(px(13.))
            .line_height(relative(1.5))
            .text_color(rgb(0x6b6b70))
            .child(div().flex_1().min_w_0().line_clamp(3).child(clip(&quote.text.split_whitespace().collect::<Vec<_>>().join(" "), 240)))
            .child(
                div()
                    .id("quote-close")
                    .text_color(rgb(FAINT))
                    .hover(|s| s.text_color(rgb(MUTED)))
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.quote = None;
                        cx.notify();
                    })),
            )
            .with_animation("quote-in", Animation::new(Duration::from_millis(220)), |el, d| el.opacity(d))
            .into_any_element()
    }

    pub(crate) fn render_steps(&self, t: usize, range: Range<usize>, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.conv.turns[t];
        let key = range.start;
        let open = turn.is_expanded(key);
        let items = &turn.items[range.clone()];
        let tools: Vec<&ToolCall> = items.iter().filter_map(|i| if let Item::Tool(tc) = i { Some(tc) } else { None }).collect();
        let failed = tools.iter().filter(|tc| tc.status == "failed").count();

        let label = if live {
            match items.last() {
                Some(Item::Tool(tc)) => format!("{}…", tc.title),
                _ => "Thinking…".to_string(),
            }
        } else if tools.is_empty() {
            "Thought".to_string()
        } else {
            let n = tools.len();
            let mut s = format!("{n} step{}", if n == 1 { "" } else { "s" });
            if let Some(last) = tools.last() {
                s.push_str(&format!("  ·  {}", last.title));
            }
            if failed > 0 {
                s.push_str(&format!("  ·  {failed} failed"));
            }
            s
        };

        let header = div()
            .id(ElementId::Name(format!("steps-{t}-{key}").into()))
            .flex()
            .items_center()
            .gap_2()
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(BODY)))
            .cursor_pointer()
            .child(crate::ui::disclosure_chevron(FAINT, if open { std::f32::consts::FRAC_PI_2 } else { 0. }))
            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.conv.turns[t].toggle(key);
                cx.notify();
            }));

        let mut col = div().flex().flex_col().gap_1p5().text_size(px(12.5)).child(header);
        if open {
            for (offset, item) in items.iter().enumerate() {
                let ix = range.start + offset;
                col = col.child(self.render_step(t, ix, item, cx));
            }
        }
        row(col, None)
    }

    pub(crate) fn render_step(&self, t: usize, ix: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        // Detail keys live above item indices so they never clash with group keys.
        let key = 1_000_000 + ix;
        let open = self.conv.turns[t].is_expanded(key);
        let (mark, mark_color, title, details): (&str, u32, String, Vec<String>) = match item {
            Item::Tool(tc) => {
                let (m, c) = match tc.status.as_str() {
                    "completed" => ("✓", 0x9fb59f),
                    "failed" => ("×", DANGER),
                    _ => ("·", FAINT),
                };
                (m, c, tc.title.clone(), tc.details.clone())
            }
            Item::Thought { text } => ("~", FAINT, "Thinking".into(), text.lines().map(|l| clip(l, 140)).collect()),
            _ => return div().into_any_element(),
        };
        let media: &[media::Media] = match item {
            // Already under the steps.
            Item::Tool(tc) if !tc.makes_media() => &tc.media,
            _ => &[],
        };
        let mut col = div().flex().flex_col().pl_4().gap_1().child(
            div()
                .id(ElementId::Name(format!("step-{t}-{ix}").into()))
                .flex()
                .gap_2()
                .text_color(rgb(0x7a7a7f))
                .hover(|s| s.text_color(rgb(BODY)))
                .when(!details.is_empty() || !media.is_empty(), |d| d.cursor_pointer())
                .child(div().w(px(10.)).text_color(rgb(mark_color)).child(mark))
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.conv.turns[t].toggle(key);
                    cx.notify();
                })),
        );
        if open && !details.is_empty() {
            let mut box_ = div().ml_4().flex().flex_col().py_1p5().px_2p5().rounded_md().bg(rgb(0xf7f7f8));
            for (n, d) in details.iter().enumerate() {
                let place = (ix + 1, 0, n);
                let sep = if n == 0 { "\n\n" } else { "\n" };
                let shown = if d.is_empty() { " " } else { d };
                let line = self.selectable(place, sep, d, self.marked(t, place, d, shown, Vec::new()));
                box_ = box_.child(div().font_family(crate::platform::MONO_FONT).text_size(px(11.)).text_color(rgb(0x6b6b70)).child(line));
            }
            col = col.child(box_);
        }
        if open {
            for (n, media) in media.iter().enumerate() {
                let el = self.render_media(format!("step-media-{t}-{ix}-{n}"), media, &self.workspace, theme::content_w() - 40., cx);
                col = col.child(div().ml_4().flex().child(el));
            }
        }
        col.into_any_element()
    }

    pub(crate) fn render_ask(
        &self,
        t: usize,
        i: usize,
        title: &str,
        options: &[AskOption],
        chosen: Option<&str>,
        auto: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = div().flex().flex_wrap().items_center().gap_2().text_size(px(13.5)).text_color(rgb(BODY));
        let el = match chosen {
            Some(choice) => {
                let name = if auto {
                    format!("Allowed ({})", self.conv.access.short().to_lowercase())
                } else {
                    options.iter().find(|o| o.id == choice).map(|o| o.name.clone()).unwrap_or_default()
                };
                base.text_color(rgb(MUTED)).child(format!("{name}  ·  {title}"))
            }
            None => {
                let mut el = base
                    .child(format!("{} wants to", self.conv.agent.label()))
                    .child(div().font_family(crate::platform::MONO_FONT).text_size(px(12.5)).px_1p5().rounded_sm().bg(rgb(HOVER_BG)).child(title.to_string()));
                for o in options {
                    let id = o.id.clone();
                    let c = if o.kind.starts_with("allow") { INK } else { MUTED };
                    el = el.child(button(
                        ElementId::Name(format!("ask-{t}-{i}-{}", o.id).into()),
                        o.name.clone(),
                        c,
                        cx.listener(move |this, _, _, cx| {
                            this.answer_permission(t, i, id.clone());
                            cx.notify();
                        }),
                    ));
                }
                el
            }
        };
        row(fade_in(el, format!("ask-in-{t}-{i}")), None)
    }

    /// "Starting Claude Code…", or why it's taking longer.
    pub(crate) fn starting_label(&self) -> String {
        if self.conv.acp.as_ref().is_some_and(Acp::installing) {
            format!("Taking longer on the first start: installing {} on the remote host…", self.conv.agent.label())
        } else {
            format!("Starting {}…", self.conv.agent.label())
        }
    }

    fn prompt_expand_button(&self, cx: &mut Context<Self>) -> AnyElement {
        div().id("prompt-expand").cursor_pointer().flex().items_center()
            .text_color(rgb(MUTED)).hover(|s| s.text_color(rgb(INK)))
            .child(svg().path(if self.prompt_expanded { "icons/restore.svg" } else { "icons/maximize.svg" }).size(px(13.)).text_color(rgb(MUTED)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.prompt_expanded = !this.prompt_expanded;
                if !this.conv.turns.is_empty() {
                    this.scroll.scroll_to_bottom();
                }
                window.focus(&this.focus);
                cx.notify();
            })).into_any_element()
    }

    pub(crate) fn render_input(&self, width: f32, canvas_height: f32, fit_height: f32, cx: &mut Context<Self>) -> AnyElement {
        let placeholder = match (&self.conv.status, self.quote.is_some(), self.conv.turns.is_empty()) {
            (Status::Starting, _, _) => self.starting_label(),
            (Status::Failed(_) | Status::NeedsAuth(_) | Status::NeedsFolder, _, _) => String::new(),
            (_, true, _) => "Ask about the quoted text".into(),
            (_, _, true) => format!("What should {} do?", self.conv.agent.label()),
            _ => "Ask a follow-up".into(),
        };
        let prompt = PromptElement {
            view: cx.entity(),
            placeholder: placeholder.into(),
            width: px((width - if self.prompt_expanded { 24. } else { 0. }).max(1.)),
            fit_height: (fit_height > 0.).then(|| {
                let extras = if self.quote.is_some() { 56. } else { 0. }
                    + if self.attachments.is_empty() { 0. } else { 48. };
                (px((fit_height - extras - 12.).max(20.)), px(15.))
            }),
            reveal_scroll: (fit_height > 0.).then(|| self.scroll.clone()),
            track_caret: self.completion.is_some(),
            // Only the chat pane with the keyboard shows a caret.
            caret_on: self.caret_on && self.has_focus && !self.side_input(),
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            pick: |g: &Gx| &g.editor,
            pick_mut: |g: &mut Gx| &mut g.editor,
            takes_input: self.palette.is_none() && !self.side_input(),
            chips: self.prompt_chips(),
        };
        let font_size = if self.prompt_expanded { prompt_font_size(&self.editor.text, width) } else { 15. };
        let box_ = div()
            .id("prompt")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .when(self.prompt_expanded, |d| d.px(px(12.)))
            .min_h(px(canvas_height))
            .cursor(CursorStyle::IBeam)
            .text_size(px(font_size))
            .font_weight(FontWeight::NORMAL)
            .when(cfg!(target_os = "macos") && self.prompt_expanded && !self.editor.text.is_empty(), |d| d.font_family("Helvetica Neue"))
            .line_height(relative(if !self.prompt_expanded || self.editor.text.is_empty() { 1.6 } else { 1.08 }))
            .text_color(rgb(INK))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down_input))
            .child(prompt);
        let mut col = div().w_full().min_w_0().flex().flex_col().gap_2();
        if !self.conv.turns.is_empty() && canvas_height == 0. {
            col = col.child(self.prompt_expand_button(cx));
        }
        if let Some(quote) = &self.quote {
            col = col.child(self.render_quote_note(quote, cx));
        }
        if !self.attachments.is_empty() {
            col = col.child(render_chips(&self.attachments, Some(()), cx));
        }
        col = col.child(box_);
        if let (Some(c), Some(caret)) = (&self.completion, self.editor.caret_bounds()) {
            let viewport = self.scroll.bounds();
            let panel_width = px(theme::content_w()).min((viewport.size.width - px(16.)).max(px(80.)));
            let x = caret.left().max(viewport.left() + px(8.))
                .min((viewport.right() - panel_width - px(8.)).max(viewport.left() + px(8.)));
            let below = (viewport.bottom() - px(64.) - caret.bottom()).max(px(0.));
            let above = (caret.top() - viewport.top() - px(64.)).max(px(0.));
            let show_above = below < px(100.) && above > below;
            let space = if show_above { above } else { below };
            let max_height = (space - px(16.)).clamp(px(40.), px(330.));
            let y = if show_above { caret.top() - px(6.) } else { caret.bottom() + px(6.) };
            let anchor = if show_above { gpui::Corner::BottomLeft } else { gpui::Corner::TopLeft };
            let menu = self.render_completion(c, panel_width, max_height, cx);
            col = col.child(gpui::deferred(gpui::anchored().position(point(x, y)).anchor(anchor).snap_to_window().child(menu)).with_priority(2));
        }
        col.into_any_element()
    }

    pub(crate) fn render_empty(&self, prompt_width: f32, canvas_height: f32, fit_height: f32, cx: &mut Context<Self>) -> AnyElement {
        let needs_folder = matches!(self.conv.status, Status::NeedsFolder);
        let blank = self.remote_host.is_none() && blank_workspace::is_managed(&self.workspace);
        let folder = if needs_folder {
            "Open folder…".to_string()
        } else if blank {
            "Blank workspace".to_string()
        } else if self.remote_host.is_none() && !self.place.is_empty() {
            // A worktree's folder is named after its branch, which the branch
            // button beside this already shows: name the project instead.
            self.place.split(" › ").next().unwrap_or_default().to_string()
        } else {
            self.workspace.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
        };
        let picker = div()
            .id("folder")
            .flex()
            .gap_1p5()
            .text_size(px(12.5))
            .text_color(rgb(if needs_folder { INK } else { MUTED }))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child(folder)
            .child(div().text_color(rgb(FAINT)).child(keymap::hint("OpenFolder")))
            .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx)));
        let picker = div().flex().items_center().gap_3().child(picker)
            .when(!needs_folder, |picker| picker.child(self.prompt_expand_button(cx)))
            .when(needs_folder, |picker| picker.child(
                div().id("no-folder").text_size(px(12.5)).text_color(rgb(INK))
                    .cursor_pointer().hover(|s| s.text_color(rgb(ACCENT))).child("No folder")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::NewBlankWorkspace))),
            ))
            .children((!needs_folder).then(|| self.render_branch_picker(cx)).flatten());
        let mut col = div().w(px(prompt_width)).max_w_full().flex().flex_col().gap_3().child(picker);
        if !needs_folder {
            col = col.child(self.render_input(prompt_width, canvas_height, fit_height, cx));
        }
        if let Status::NeedsAuth(msg) = &self.conv.status {
            col = col.child(row(self.render_auth(msg, cx), None));
        }
        if let Status::Failed(msg) = &self.conv.status {
            col = col.child(row(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(13.))
                    .line_height(relative(1.55))
                    .child(div().text_color(rgb(DANGER)).child(msg.clone()))
                    .child(
                        div()
                            .id("retry")
                            .text_color(rgb(INK))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(ACCENT)))
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connect();
                                cx.notify();
                            })),
                    ),
                None,
            ));
        }
        col.into_any_element()
    }

    pub(crate) fn render_auth(&self, msg: &str, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .line_height(relative(1.55))
            .child(div().text_color(rgb(INK)).child(format!("Log in to {}", self.conv.agent.label())))
            .child(div().text_color(rgb(MUTED)).child(msg.to_string()));
        if self.auth_tab.is_none() {
            for (i, m) in self.conv.auth_methods.iter().enumerate() {
                let method = m.clone();
                let mut btn = div()
                    .id(ElementId::NamedInteger("auth".into(), i as u64))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .text_color(rgb(INK))
                    .hover(|s| s.text_color(rgb(ACCENT)))
                    .child(m.name.clone());
                if !m.description.is_empty() {
                    btn = btn.child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(m.description.clone()));
                }
                col = col.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.start_auth(method.clone());
                    cx.notify();
                })));
            }
        }
        let retry = div()
            .id("auth-retry")
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(ACCENT)))
            .child(if self.auth_tab.is_some() { "I've logged in" } else { "Try again" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.auth_tab = None;
                this.conv.status = Status::Starting;
                if this.conv.acp.is_some() {
                    this.new_session();
                } else {
                    this.connect();
                }
                cx.notify();
            }));
        col.child(retry).into_any_element()
    }
}
