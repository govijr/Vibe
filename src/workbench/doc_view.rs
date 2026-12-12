//! Drawing what opens in the main pane: diffs, files, media, markdown and the find bar.

use super::*;

impl Gx {
    /// The diff or file open in the main pane, in place of the conversation.
    pub fn render_doc(&self, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = &self.bench;
        let (path, staged_note) = match b.doc.as_ref()? {
            Doc::Tool(_) => return None,
            Doc::Diff { change, .. } => (change.path.clone(), Some(change.staged)),
            Doc::File => (b.file.viewing.as_ref()?.path.clone(), None),
            Doc::TurnDiff(diff) => return Some(self.render_turn_diff(diff, width, cx)),
        };
        let close = icon_button("doc-close", "✕").on_click(cx.listener(|this, _, _, cx| {
            this.close_doc();
            cx.notify();
        }));
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgba(0x0000000d));
        if let Some(staged) = staged_note {
            header = header.h(px(40.)).px_4().child(file_icons::icon(file_name(&path))).child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().flex_none().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(file_name(&path).to_string()))
                    .child(div().flex_1().min_w_0().one_line_ellipsis().text_size(px(11.5)).text_color(rgb(FAINT)).child(path.clone()))
                    .child(div().flex_none().text_size(px(11.)).text_color(rgb(MUTED)).child(if staged { "Staged" } else { "Working tree" })),
            );
        }
        let body = match b.doc.as_ref()? {
            Doc::Diff { change, lines } => {
                let deleted = change.status == 'D';
                let open_path = path.clone();
                header = header
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_1()
                            .font_family(crate::platform::MONO_FONT)
                            .text_size(px(11.))
                            .when(change.added > 0, |d| d.child(div().text_color(rgb(ADD_FG)).child(format!("+{}", change.added))))
                            .when(change.removed > 0, |d| d.child(div().text_color(rgb(DEL_FG)).child(format!("−{}", change.removed)))),
                    )
                    .when(!deleted, |d| {
                        d.child(text_button("doc-open-file", "Edit file").on_click(cx.listener(move |this, _, _, cx| {
                            this.view_file(&open_path, cx);
                            cx.notify();
                        })))
                    })
                    .child({
                        let c = change.clone();
                        text_button("doc-stage", if change.staged { "Unstage" } else { "Stage" }).on_click(cx.listener(move |this, _, _, cx| {
                            let p = vec![c.path.clone()];
                            if c.staged {
                                this.git_action(cx, move |dir| unstage(dir, &p));
                            } else {
                                this.git_action(cx, move |dir| stage(dir, &p));
                            }
                            this.close_doc();
                            cx.notify();
                        }))
                    });
                match b.diff_images.as_ref().filter(|images| images.key == change.key()) {
                    Some(images) => self.render_image_diff(images, change, width),
                    None => self.render_diff_view(lines, &lang_for(&path), width, None, cx),
                }
            }
            Doc::File => {
                let v = b.file.viewing.as_ref()?;
                self.render_file_body(v, width, cx)
            }
            Doc::TurnDiff(_) | Doc::Tool(_) => return None,
        };
        if staged_note.is_some() {
            header = header.child(close);
        }
        let top = if self.pane_kind == crate::chat::PaneKind::Editor {
            crate::chat::editor_header_top(self.under_bar)
        } else if self.chat_only && self.under_bar { 76. } else { 38. };
        let mut col = div().id("editor-drop-target").size_full().flex().flex_col().pt(px(top)).bg(rgb(0xffffff))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import_dropped_paths(paths.paths(), String::new(), cx);
                cx.stop_propagation();
            }))
            .child(self.render_editor_tab_bar(cx))
            .when(staged_note.is_some(), |d| d.child(header))
            .child(body);
        if let Some((n, _)) = &b.notice {
            col = col.child(
                div()
                    .flex_none()
                    .px_4()
                    .py_1p5()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(n.clone()),
            );
        }
        Some(col.into_any_element())
    }

    pub(crate) fn render_editor_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let mut header = div().flex().flex_none().items_center().gap_1();
        let Some(v) = b.file.viewing.as_ref() else { return header.into_any_element() };
        if b.dirty() {
            header = header.child(
                text_button("save-file", format!("Save  {}", crate::keymap::hint("SaveFile"))).on_click(cx.listener(|this, _, _, cx| {
                    this.save_file();
                    cx.notify();
                })),
            );
        }
        if b.file.save_conflict && b.dirty() && b.file.remote_save.is_none() {
            let rel = v.path.clone();
            header = header.child(text_button("reload-edits", "Copy edits & reload").on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(this.bench.file.code.text.clone()));
                this.bench.file.code.set_text(&this.bench.file.saved);
                let id = this.bench.file.id;
                this.load_file_tab(rel.clone(), id, true, None, cx);
                cx.notify();
            })));
        }
        if v.note.is_none() && is_markdown_file(&v.path) {
            let label = if b.file.markdown_preview { "Edit" } else { "Preview" };
            header = header.child(text_button("markdown-preview-toggle", label).on_click(cx.listener(|this, _, _, cx| {
                this.toggle_markdown_preview(cx);
            })));
        }
        if v.note.is_none() && !b.file.markdown_preview {
            header = header.child(icon_button("doc-find", "⌕").on_click(cx.listener(|this, _, _, cx| {
                if this.bench.find_open {
                    this.close_find();
                } else {
                    this.open_find(false);
                }
                cx.notify();
            })));
        }
        header.into_any_element()
    }

    /// Switch between workspace surfaces; each surface owns its own tabs.
    pub(crate) fn render_view_switcher(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let title = match &b.doc {
            None => "Agent".to_string(),
            Some(Doc::File) => "Editor".to_string(),
            Some(Doc::Tool(t)) => t.label().to_string(),
            Some(Doc::Diff { change, .. }) => file_name(&change.path).to_string(),
            Some(Doc::TurnDiff(_)) => "Changes".to_string(),
        };
        let close_button = |id: ElementId| div().id(id)
            .flex_none().flex().items_center().justify_center().size(px(22.))
            .rounded_sm().text_size(px(13.)).text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK))).child("×");
        let row = |id: ElementId, active: bool| div().id(id)
            .flex().items_center().gap_2().h(px(30.)).px_2().rounded_md().cursor_pointer()
            .when(active, |d| d.bg(rgb(0xf0f0f2)))
            .hover(|d| d.bg(rgb(HOVER_BG)));
        let mut menu = crate::ui::menu_panel().id("workspace-view-menu")
            .w(px(300.)).max_h(px(400.)).overflow_y_scroll().gap_0().p_1()
            .rounded_lg().bg(rgb(0xffffff)).shadow_md().occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bench.view_switcher_open = false;
                cx.notify();
            }))
            .child(div().px_2().py_1().text_size(px(10.)).text_color(rgb(FAINT)).child("OPEN VIEWS"));
        let agent_active = b.doc.is_none();
        menu = menu.child(row("view-agent".into(), agent_active)
            .child(div().flex_1().text_size(px(12.)).text_color(rgb(INK))
                .child(if b.agent_tab_closed { "Open Agent" } else { "Agent" }))
            .when(self.busy(), |d| d.child(div().text_size(px(10.)).text_color(rgb(FAINT)).child("Running")))
            .when(!b.agent_tab_closed, |d| d.child(close_button("view-agent-close".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_agent_tab();
                    this.bench.view_switcher_open = false;
                    cx.notify();
                }))))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus);
                this.browser.release_focus();
                this.term.focused = false;
                this.show_conversation_with_tabs();
                this.bench.view_switcher_open = false;
                this.touch_caret();
                cx.notify();
            })));
        if let Some(file) = b.files().find(|file| file.path().is_some()) {
            let id = if b.file.path().is_some() { b.file.id } else { file.id };
            menu = menu.child(row("view-editor".into(), matches!(b.doc, Some(Doc::File)))
                .child(div().flex_1().text_size(px(12.)).text_color(rgb(INK)).child("Editor"))
                .when(b.files().any(|file| file.dirty()), |d| d.child(
                    div().size(px(5.)).rounded_full().bg(rgb(ACCENT))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus);
                    this.activate_file_tab(id);
                    this.bench.view_switcher_open = false;
                    cx.notify();
                })));
        }
        for t in self.docks.tabbed.iter().copied().filter(|t| self.tool_open(*t)) {
            let icon = match t {
                crate::docks::Tool::Browser => "icons/globe.svg",
                crate::docks::Tool::Terminal => "icons/terminal.svg",
                _ => "icons/extensions.svg",
            };
            menu = menu.child(row(SharedString::from(format!("view-tool-{}", t.id())).into(), self.active_tool_tab() == Some(t))
                .child(gpui::svg().path(icon).size(px(13.)).text_color(rgb(MUTED)))
                .child(div().flex_1().text_size(px(12.)).text_color(rgb(INK)).child(t.label()))
                .child(close_button(SharedString::from(format!("view-tool-close-{}", t.id())).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_tool(t);
                        cx.notify();
                    })))
                .on_drag(t.dragged(), |d, _, _, cx| cx.new(|_| d.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus);
                    this.activate_tool_tab(t);
                    this.bench.view_switcher_open = false;
                    cx.notify();
                })));
        }
        div().relative().flex().flex_none().h_full().items_center().px_1()
            .child(div().id("workspace-view-switcher").flex().items_center().gap_2()
                .max_w(px(260.)).px_2().h(px(27.)).rounded_md().cursor_pointer()
                .text_color(rgb(if self.pane_multi && self.pane_focused { BODY } else { 0xb0b0b5 }))
                .hover(|d| d.bg(rgb(HOVER_BG)).text_color(rgb(BODY)))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                    .text_size(px(12.)).child(title))
                .child(crate::ui::dropdown_chevron(FAINT))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.bench.view_switcher_open = !this.bench.view_switcher_open;
                    cx.notify();
                })))
            .when(b.view_switcher_open, |d| d.child(
                gpui::deferred(div().absolute().top(px(33.)).left(px(8.)).child(menu)).with_priority(2)))
            .into_any_element()
    }

    pub(crate) fn render_file_tabs(&self, showing_file: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut strip = div().id("editor-file-tabs").flex().flex_shrink().min_w_0().h_full()
            .items_center().gap_1().overflow_x_scroll().track_scroll(&self.bench.file_tab_scroll);
        if showing_file {
            let mut names = HashMap::new();
            for path in self.bench.files().filter_map(FileBuffer::path) {
                *names.entry(file_name(path)).or_insert(0) += 1;
            }
            for file in self.bench.files() {
                let Some(path) = file.path() else { continue };
                let id = file.id;
                let name = file_name(path);
                let active = id == self.bench.file.id && matches!(self.bench.doc, Some(Doc::File));
                strip = strip.child(div().id(ElementId::NamedInteger("editor-file-tab".into(), id))
                    .flex().flex_none().items_center().gap_1p5().max_w(px(230.)).h(px(27.))
                    .pl_2().pr_1().rounded_md().cursor_pointer()
                    .when(active, |d| d.bg(rgb(0xf0f0f2)))
                    .hover(|d| d.bg(rgb(HOVER_BG)))
                    .child(file_icons::icon(name))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .text_size(px(11.5)).text_color(rgb(if active { INK } else { MUTED })).child(name.to_string()))
                    .when(names.get(name).copied().unwrap_or(0) > 1, |d| d.child(
                        div().max_w(px(82.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
                            .text_size(px(10.)).text_color(rgb(FAINT)).child(parent_path(path).to_string())))
                    .when(file.dirty(), |d| d.child(div().size(px(5.)).rounded_full().bg(rgb(ACCENT))))
                    .child(div().id(ElementId::NamedInteger("editor-file-tab-close".into(), id))
                        .size(px(17.)).flex().items_center().justify_center().rounded_sm()
                        .text_size(px(10.)).text_color(rgb(MUTED)).hover(|d| d.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                        .child("×").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_file_tab(id);
                            cx.notify();
                        })))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.activate_file_tab(id);
                        cx.notify();
                    })));
            }
        }
        div().flex().flex_shrink().min_w_0().h_full().items_center()
            .child(strip)
            .child(crate::swipe::keep_for(self.bench.file_tab_scroll.clone())).into_any_element()
    }

    pub(crate) fn render_editor_tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        div().flex().flex_none().items_center().h(px(44.)).pl_2().pr(px(88.))
            .border_b_1().border_color(rgba(0x0000000d))
            .child(div().flex_1().min_w_0().h_full().child(self.render_file_tabs(true, cx)))
            .when(matches!(self.bench.doc, Some(Doc::File)), |d| d.child(self.render_editor_actions(cx)))
            .into_any_element()
    }

    pub(super) fn render_diff_view(&self, lines: &[DiffLine], lang: &str, width: f32, revert: Option<(usize, String, String)>, cx: &mut Context<Self>) -> AnyElement {
        if lines.is_empty() {
            return empty_state("No differences to show.", None);
        }
        let lang = lang.to_string();
        let content_width = diff_content_width(lines, width);
        let offset = f32::from(self.bench.diff_scroll.0.borrow().base_handle.offset().x);
        let rows = align_diff(lines);
        let count = rows.len();
        let list = gpui::uniform_list(
            "doc-diff",
            count,
            cx.processor(move |_: &mut Gx, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| rows.get(i).map(|row| {
                    let rendered = diff_row(row, &lang, width, content_width, offset);
                    let Some((turn, path, displayed)) = &revert else { return rendered };
                    let DiffRow::Sides { old, new } = row else { return rendered };
                    let old_number = old.as_ref().filter(|c| c.kind == LineKind::Del).map(|c| c.number);
                    let new_number = new.as_ref().filter(|c| c.kind == LineKind::Add).map(|c| c.number);
                    if old_number.is_none() && new_number.is_none() { return rendered; }
                    let insertion = rows.iter().skip(i + 1).find_map(|r| match r { DiffRow::Sides { new: Some(c), .. } => Some(c.number.saturating_sub(1)), _ => None })
                        .or_else(|| rows[..i].iter().rev().find_map(|r| match r { DiffRow::Sides { new: Some(c), .. } => Some(c.number), _ => None })).unwrap_or(0);
                    let (turn, path, displayed) = (*turn, path.clone(), displayed.clone());
                    div().relative().child(rendered).child(
                        div().id(ElementId::NamedInteger("discard-diff-line".into(), i as u64))
                            .absolute().left(px(width / 2. - 20.)).top_0().w(px(20.)).h(px(22.))
                            .flex().items_center().justify_center().cursor_pointer().rounded_md()
                            .bg(rgb(HOVER_BG)).text_color(rgb(INK)).child("←")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.discard_turn_line(turn, path.clone(), displayed.clone(), old_number, new_number, insertion);
                                cx.notify();
                            }))
                    ).into_any_element()
                })).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.bench.diff_scroll.clone())
        .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
        .flex_1()
        .min_h_0()
        .py_2()
        .font_family(crate::platform::MONO_FONT)
        .text_size(px(11.5));
        let side_width = (width / 2.).max(1.);
        div().flex_1().min_h_0().flex().flex_col()
            .child(div().w(px(side_width * 2.)).h(px(26.)).flex().flex_none().items_center()
                .bg(rgb(0xf7f7f8)).border_b_1().border_color(rgba(0x0000000d))
                .font_family(crate::platform::MONO_FONT).text_size(px(10.)).text_color(rgb(FAINT))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().border_r_1().border_color(rgba(0x0000000d)).child("OLD"))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().child("NEW")))
            .child(list)
            .child(crate::swipe::keep_for_list(self.bench.diff_scroll.clone()))
            .into_any_element()
    }

    /// An image's diff: the old and new pictures side by side, under the
    /// same OLD and NEW columns as a text diff.
    fn render_image_diff(&self, images: &DiffImages, change: &Change, width: f32) -> AnyElement {
        let side_width = (width / 2.).max(1.);
        let format = change.path.rsplit('.').next().unwrap_or("image").to_ascii_uppercase();
        let (max_w, max_h) = ((side_width - 32.).max(40.), 640.);
        let side = |image: &Option<DiffImage>, missing: &'static str| {
            let body = match image {
                Some(side) => {
                    // Size the box to the scaled picture, so it isn't left
                    // its full height with the picture centred in it.
                    let picture = gpui::img(side.image.clone()).object_fit(gpui::ObjectFit::Contain);
                    let picture = match side.size.filter(|(w, h)| *w > 0. && *h > 0.) {
                        Some((w, h)) => {
                            let scale = (max_w / w).min(max_h / h).min(1.);
                            picture.w(px(w * scale)).h(px(h * scale))
                        }
                        None => picture.max_w(px(max_w)).max_h(px(max_h)),
                    };
                    div().flex().flex_col().items_center().gap_3()
                        .child(picture)
                        .child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(format!("{format} · {}", byte_size(side.bytes))))
                }
                None => div().pt_6().text_size(px(12.)).text_color(rgb(FAINT)).child(missing),
            };
            div().w(px(side_width)).flex().flex_col().items_center().py_5().px_4().child(body)
        };
        let old_missing = if matches!(change.status, '?' | 'A') { "New file" } else { "Couldn't read the old version" };
        let new_missing = if change.status == 'D' { "Deleted" } else { "Couldn't read the new version" };
        div().flex_1().min_h_0().flex().flex_col()
            .child(div().w(px(side_width * 2.)).h(px(26.)).flex().flex_none().items_center()
                .bg(rgb(0xf7f7f8)).border_b_1().border_color(rgba(0x0000000d))
                .font_family(crate::platform::MONO_FONT).text_size(px(10.)).text_color(rgb(FAINT))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().border_r_1().border_color(rgba(0x0000000d)).child("OLD"))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().child("NEW")))
            .child(div().id("image-diff-scroll").flex_1().min_h_0().overflow_y_scroll()
                .child(div().flex().items_start()
                    .child(side(&images.old, old_missing).border_r_1().border_color(rgba(0x0000000d)))
                    .child(side(&images.new, new_missing))))
            .into_any_element()
    }

    pub(super) fn render_file_body(&self, v: &Viewed, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        if let Some(media) = &b.file.media_preview {
            return self.render_media_preview(media, &v.path, width, cx);
        }
        if let Some(n) = &v.note {
            return div().px_5().pt_4().text_size(px(12.)).text_color(rgb(FAINT)).child(n.clone()).into_any_element();
        }
        if b.file.markdown_preview && is_markdown_file(&v.path) {
            return self.render_markdown_preview(&v.path, width, cx);
        }
        // Syntax colours for the whole file, as byte ranges.
        let mut colors: Vec<(std::ops::Range<usize>, Hsla)> = Vec::new();
        let mut at = 0;
        for line in b.file.code.text.split('\n') {
            for (r, t) in md::highlight(line, &v.lang) {
                if let Some(c) = token_style(t).color {
                    colors.push((at + r.start..at + r.end, c));
                }
            }
            at += line.len() + 1;
        }
        let matches = b.matches();
        let (sel_a, sel_b) = b.file.code.selection_range();
        let current = matches.iter().position(|r| r.start == sel_a && r.end == sel_b);
        let marks: Vec<(std::ops::Range<usize>, Hsla)> =
            matches.iter().map(|r| (r.clone(), rgba(0xf5c54266).into())).collect();
        let lines = b.file.code.text.matches('\n').count() + 1;
        let gutter = if self.editor_settings.line_numbers { 30. + lines.to_string().len() as f32 * 7.5 } else { 16. };
        let element = CodeElement {
            view: cx.entity(),
            pick: |g: &Gx| &g.bench.file.code,
            pick_mut: |g: &mut Gx| &mut g.bench.file.code,
            takes_input: b.editing_code && self.palette.is_none(),
            caret_on: self.caret_on,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            line_bg: rgba(0x00000008).into(),
            number: rgb(0xc7c7cc).into(),
            number_active: rgb(MUTED).into(),
            line_numbers: self.editor_settings.line_numbers,
            colors,
            marks,
            gutter: px(gutter),
            viewport_width: px(width),
            word_wrap: self.editor_settings.word_wrap,
            scroll: b.file.code_scroll.clone(),
        };
        let scroller = div()
            .id("code-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .flex()
            .items_start()
            .pt_2()
            .overflow_scroll()
            .track_scroll(&b.file.code_scroll)
            .cursor(gpui::CursorStyle::IBeam)
            .font_family(crate::platform::MONO_FONT)
            .text_size(px(12.))
            .line_height(px(20.))
            .text_color(rgb(BODY))
            .child(element)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_code_mouse_down));
        let mut col = div().relative().flex_1().min_h_0().min_w_0().flex().flex_col().child(scroller)
            .child(crate::swipe::keep_for(b.file.code_scroll.clone()));
        if b.find_open {
            col = col.child(self.render_find_bar(matches.len(), current, cx));
        }
        col.into_any_element()
    }

    pub(super) fn render_media_preview(&self, media: &MediaPreview, path: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        if let MediaPreview::Font { family } = media {
            return div().id("font-preview").flex_1().overflow_y_scroll().px_6().py_5()
                .child(div().text_size(px(13.)).text_color(rgb(MUTED)).child(family.clone()))
                .child(div().mt_4().font_family(family.clone()).text_size(px(38.)).line_height(relative(1.4)).text_color(rgb(INK))
                    .child("The quick brown fox jumps over the lazy dog.\nABCDEFGHIJKLMNOPQRSTUVWXYZ\nabcdefghijklmnopqrstuvwxyz\n0123456789"))
                .into_any_element();
        }
        let play_in_browser = matches!(media, MediaPreview::External { kind: MediaKind::Audio | MediaKind::Video });
        let open_button = || {
            let path = path.to_string();
            let label = if play_in_browser { "Play in Vibe Browser" } else { "Open in system viewer" };
            text_button("media-open-external", label).on_click(cx.listener(move |this, _, _, cx| {
                if this.remote_host.is_some() {
                    this.set_notice("Open this media file on its remote host.");
                } else if let Ok(url) = url::Url::from_file_path(this.workspace.join(&path)) {
                    if play_in_browser {
                        this.open_browser(Some(url.as_str()));
                    } else {
                        cx.open_url(url.as_str());
                    }
                }
            }))
        };
        let content = match media {
            MediaPreview::Font { .. } => unreachable!(),
            MediaPreview::Image { image, bytes } => {
                let format = path.rsplit('.').next().unwrap_or("image").to_ascii_uppercase();
                div().flex().flex_col().items_center().gap_3().py_5().px_5()
                    .child(gpui::img(image.clone())
                        .max_w(px((width - 48.).max(220.)))
                        .max_h(px(760.))
                        .object_fit(gpui::ObjectFit::Contain))
                    .child(div().text_size(px(11.5)).text_color(rgb(FAINT))
                        .child(format!("{format} · {}", byte_size(*bytes))))
                    .when(self.remote_host.is_none(), |d| d.child(open_button()))
            }
            MediaPreview::External { kind } => {
                let (label, glyph) = match kind {
                    MediaKind::Audio => ("Audio file", "♫"),
                    MediaKind::Video => ("Video file", "▶"),
                    MediaKind::Image(_) => ("Image file", "▧"),
                };
                div().flex().flex_col().items_center().justify_center().flex_1().gap_3().px_6()
                    .child(div().size(px(56.)).rounded_full().bg(rgb(0xf1f1f3)).flex().items_center().justify_center()
                        .text_size(px(22.)).text_color(rgb(MUTED)).child(glyph))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(file_name(path).to_string()))
                    .child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(label))
                    .when(self.remote_host.is_none(), |d| d.child(open_button()))
                    .when(self.remote_host.is_some(), |d| d.child(
                        div().text_size(px(11.5)).text_color(rgb(FAINT)).child("Open this file on its remote host to play it."),
                    ))
            }
        };
        div().id("media-preview-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(content).into_any_element()
    }

    /// Reads a file of this workspace, wherever it is, off the main thread.
    pub(crate) fn file_reader(&self, rel: String) -> impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static {
        let dir = Directory::from_view(self);
        move || dir.read_file_preview(&rel)
    }

    pub(super) fn render_markdown_preview(&self, path: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let source = &self.bench.file.code.text;
        let mut content = div().mx_auto().w_full().max_w(px(width.min(900.))).flex().flex_col().gap_3().px_6().py_5();
        for (index, block) in md::parse(source).into_iter().enumerate().take(5000) {
            match block {
                md::MdBlock::Para { text, spans, kind, links } => {
                    let styled = StyledText::new(SharedString::from(text.clone())).with_highlights(markdown_span_styles(&spans));
                    let ranges: Vec<_> = links.iter().map(|(range, _)| range.clone()).collect();
                    let targets: Vec<_> = links.into_iter().map(|(_, target)| target).collect();
                    let view = cx.entity().downgrade();
                    let current_path = path.to_string();
                    let paragraph = InteractiveText::new(
                        ElementId::Name(format!("markdown-{index}").into()),
                        styled,
                    ).on_click(ranges, move |which, window, app| {
                        let Some(target) = targets.get(which).cloned() else { return };
                        let position = window.mouse_position();
                        let _ = view.update(app, |this, cx| {
                            let base = this.workspace.join(parent_path(&current_path));
                            if let Some(path) = crate::chat::transcript::file_link_path(&target, &base) {
                                this.open_link_file(&path, cx);
                            } else if !target.starts_with('#') && !target.is_empty() {
                                this.open_link(&target, false, position, cx);
                            }
                        });
                    });
                    let mut row = div().text_color(rgb(BODY)).child(paragraph);
                    match kind {
                        md::ParaKind::Heading => {
                            row = row.text_size(px(19.)).line_height(relative(1.35)).font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK)).mt_2().mb_1();
                        }
                        md::ParaKind::Quote => {
                            row = row.pl_3().border_l_2().border_color(rgb(0xd7d7dc)).text_color(rgb(0x68686e))
                                .text_size(px(13.)).line_height(relative(1.55));
                        }
                        md::ParaKind::Body => {
                            row = row.text_size(px(13.)).line_height(relative(1.6));
                        }
                    }
                    content = content.child(row);
                }
                md::MdBlock::Code { text, lang } => {
                    let mut lines = div().flex().flex_col().gap_0p5().px_3().py_2();
                    for line in text.lines().take(4000) {
                        let shown = if line.is_empty() { " ".to_string() } else { line.to_string() };
                        let highlights: Vec<_> = md::highlight(&shown, &lang).into_iter()
                            .map(|(range, token)| (range, token_style(token))).collect();
                        lines = lines.child(div().whitespace_nowrap().font_family(crate::platform::MONO_FONT)
                            .text_size(px(11.5)).line_height(px(19.)).text_color(rgb(BODY))
                            .child(StyledText::new(SharedString::from(shown)).with_highlights(highlights)));
                    }
                    content = content.child(div().rounded_md().border_1().border_color(rgb(0xe8e8eb)).bg(rgb(0xf7f7f8))
                        .when(!lang.is_empty(), |d| d.child(div().px_3().pt_2().text_size(px(10.)).text_color(rgb(FAINT)).child(lang)))
                        .child(lines));
                }
                md::MdBlock::Table { rows, header } => {
                    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                    // A grid gives every column a definite width before its text wraps.
                    let mut table = div().grid().grid_cols(columns as u16).text_size(px(12.5)).line_height(relative(1.5)).text_color(rgb(BODY));
                    for (row_index, cells) in rows.into_iter().enumerate() {
                        let is_header = header && row_index == 0;
                        let mut cells = cells.into_iter();
                        for _ in 0..columns {
                            let (text, spans) = cells.next().unwrap_or_default();
                            let styled = StyledText::new(SharedString::from(text)).with_highlights(markdown_span_styles(&spans));
                            table = table.child(div().min_w_0().pr_3().py_1p5().border_b_1()
                                .border_color(rgb(if is_header { 0xdedee2 } else { 0xf0f0f2 }))
                                .when(is_header, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)))
                                .child(styled));
                        }
                    }
                    content = content.child(table);
                }
                md::MdBlock::Media { alt, src } => {
                    let base = self.workspace.join(parent_path(path));
                    let mut seen = self.doc_media.borrow_mut();
                    if seen.0 != path {
                        *seen = (path.to_string(), Default::default());
                    }
                    let media = crate::media::Media::cached(&seen.1, 0, &alt, &src);
                    let media = self.render_media(format!("markdown-media-{index}"), &media, &base, width.min(900.) - 48., cx);
                    content = content.child(div().flex().child(media));
                }
                md::MdBlock::Rule => {
                    content = content.child(div().my_1().h(px(1.)).bg(rgb(0xe8e8eb)));
                }
            }
        }
        // A definite width: with none, taffy also sizes the column at the pane's width, ignoring
        // its max_w, and text can keep the lines and bounds from that pass instead of the final one.
        div().id("markdown-preview-scroll").flex_1().min_h_0().min_w_0().w_full().overflow_y_scroll().track_scroll(&self.bench.file.code_scroll)
            .child(content).into_any_element()
    }

    /// The floating find (and replace) box at the editor's top right.
    pub(super) fn render_find_bar(&self, total: usize, current: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let field = |id: &'static str, placeholder: &'static str, which: u8, editing: bool| {
            let input = PromptElement {
                view: cx.entity(),
                placeholder: placeholder.into(),
                width: px(190.),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
                caret_on: self.caret_on && editing,
                caret: rgb(ACCENT).into(),
                selection: rgba(0x4a6cf733).into(),
                placeholder_color: rgb(0xb0b0b5).into(),
                chips: Vec::new(),
                pick: if which == 0 { |g: &Gx| &g.bench.find } else { |g: &Gx| &g.bench.replace },
                pick_mut: if which == 0 { |g: &mut Gx| &mut g.bench.find } else { |g: &mut Gx| &mut g.bench.replace },
                takes_input: editing && self.palette.is_none(),
            };
            div()
                .id(id)
                .w(px(206.))
                .px_2()
                .py(px(4.))
                .rounded_md()
                .bg(rgb(0xf5f5f7))
                .border_1()
                .border_color(rgb(if editing { 0xcfcfd4 } else { 0xf5f5f7 }))
                .cursor(gpui::CursorStyle::IBeam)
                .text_size(px(12.))
                .line_height(relative(1.4))
                .text_color(rgb(INK))
                .overflow_hidden()
                .child(input)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.bench.blur();
                        if which == 0 {
                            this.bench.editing_find = true;
                        } else {
                            this.bench.editing_replace = true;
                        }
                        this.touch_caret();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
        };
        let count = if b.find.text.is_empty() {
            String::new()
        } else if total == 0 {
            "No results".into()
        } else {
            match current {
                Some(i) => format!("{} of {total}", i + 1),
                None => format!("{total} found"),
            }
        };
        let small = |id: &'static str, label: &'static str| icon_button(id, label).text_size(px(12.));
        let find_row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                small("find-toggle-replace", "").child(crate::ui::disclosure_chevron(MUTED, if b.replace_open { std::f32::consts::FRAC_PI_2 } else { 0. })).on_click(cx.listener(|this, _, _, cx| {
                    this.bench.replace_open = !this.bench.replace_open;
                    cx.notify();
                })),
            )
            .child(field("find-field", "Find", 0, b.editing_find))
            .child(
                div()
                    .id("find-case")
                    .h(px(22.))
                    .px_1()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if b.find_case { ACCENT } else { MUTED }))
                    .when(b.find_case, |d| d.bg(rgba(0x4a6cf71a)))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child("Aa")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bench.find_case = !this.bench.find_case;
                        cx.notify();
                    })),
            )
            .child(div().w(px(64.)).text_size(px(11.)).text_color(rgb(if total == 0 && !b.find.text.is_empty() { DEL_FG } else { MUTED })).child(count))
            .child(small("find-prev", "↑").on_click(cx.listener(|this, _, _, cx| {
                this.find_step(false);
                cx.notify();
            })))
            .child(small("find-next", "↓").on_click(cx.listener(|this, _, _, cx| {
                this.find_step(true);
                cx.notify();
            })))
            .child(small("find-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_find();
                cx.notify();
            })));
        let mut bar = div()
            .absolute()
            .top(px(8.))
            .right(px(18.))
            .flex()
            .flex_col()
            .gap_1()
            .p_1p5()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .child(find_row);
        if b.replace_open {
            let btn = |id: &'static str, label: &'static str| text_button(id, label).py_0p5();
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(26.))
                    .child(field("replace-field", "Replace", 1, b.editing_replace))
                    .child(btn("replace-one", "Replace").on_click(cx.listener(|this, _, _, cx| {
                        this.replace_one();
                        cx.notify();
                    })))
                    .child(btn("replace-all", "All").on_click(cx.listener(|this, _, _, cx| {
                        this.replace_all();
                        cx.notify();
                    }))),
            );
        }
        bar.into_any_element()
    }
}
