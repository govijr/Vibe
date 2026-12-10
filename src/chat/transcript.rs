//! Drawing a turn: replies, markdown, code, tables, diffs and turn actions.

use super::*;

/// Resolve a Markdown file target against the conversation's workspace.
pub(crate) fn file_link_path(target: &str, base: &std::path::Path) -> Option<std::path::PathBuf> {
    let target = target.strip_prefix("sandbox:").unwrap_or(target);
    if target.is_empty() || target.starts_with('#') || target.starts_with("//") || target.starts_with("\\\\") {
        return None;
    }
    let base_url = url::Url::from_directory_path(base).ok()?;
    let url = base_url.join(target).ok()?;
    if url.scheme() != "file" || url.host_str().is_some_and(|h| !h.is_empty() && h != "localhost") {
        return None;
    }
    url.to_file_path().ok()
}

#[cfg(test)]
mod link_tests {
    use super::file_link_path;
    use std::path::Path;

    #[test]
    fn resolves_local_targets_and_keeps_web_links_separate() {
        #[cfg(unix)]
        let (base, cases) = (Path::new("/work/project"), [
            ("assets/my%20font.ttf", "/work/project/assets/my font.ttf"),
            ("../image.png#preview", "/work/image.png"),
            ("sandbox:/tmp/result.mp4", "/tmp/result.mp4"),
            ("file:///tmp/my%20file.txt", "/tmp/my file.txt"),
        ]);
        #[cfg(windows)]
        let (base, cases) = (Path::new(r"C:\work\project"), [
            ("assets/my%20font.ttf", r"C:\work\project\assets\my font.ttf"),
            ("../image.png#preview", r"C:\work\image.png"),
            ("sandbox:file:///C:/tmp/result.mp4", r"C:\tmp\result.mp4"),
            ("file:///C:/tmp/my%20file.txt", r"C:\tmp\my file.txt"),
        ]);
        for (target, expected) in cases {
            assert_eq!(file_link_path(target, base).as_deref(), Some(Path::new(expected)), "{target}");
        }
        for target in ["https://example.com/a", "mailto:a@example.com", "#section", "//server/share"] {
            assert!(file_link_path(target, base).is_none(), "{target}");
        }
    }
}

impl Gx {
    // ---------- rendering: turn ----------

    pub(crate) fn render_turn(&self, t: usize, prompt_width: f32, canvas_height: f32, fit_height: f32, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.conv.turns[t];
        let mut col = div().flex().flex_col().items_center().gap_5();
        let group: SharedString = format!("prompt-{t}").into();
        let edit = div()
            .id(ElementId::NamedInteger("edit-prompt".into(), t as u64))
            .text_size(px(11.5))
            .text_color(rgb(0xa5a5aa))
            .opacity(0.)
            .group_hover(group.clone(), |s| s.opacity(1.))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child("Edit")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_prompt(t);
                cx.notify();
            }))
            .into_any_element();
        col = col.child(
            div().group(group).child(row(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.4))
                    .text_color(rgb(INK))
                    .children((!turn.prompt.is_empty()).then(|| {
                        let text = turn.prompt.as_str();
                        self.selectable((0, 0, 0), "\n\n", text, self.marked(t, (0, 0, 0), text, text, Vec::new()))
                    })),
                (!turn.prompt.is_empty() || !turn.attachments.is_empty()).then_some(edit),
            )),
        );
        if !turn.attachments.is_empty() {
            col = col.child(row(render_chips(&turn.attachments, None, cx), None));
        }

        let mut i = 0;
        while i < turn.items.len() {
            match &turn.items[i] {
                Item::Tool(_) | Item::Thought { .. } => {
                    let start = i;
                    while i < turn.items.len() && matches!(turn.items[i], Item::Tool(_) | Item::Thought { .. }) {
                        i += 1;
                    }
                    let is_tail = i == turn.items.len();
                    col = col.child(self.render_steps(t, start..i, turn.running && is_tail, cx));
                    // What a tool made is part of the reply, unless the reply shows it itself.
                    for (n, item) in turn.items[start..i].iter().enumerate() {
                        let Item::Tool(tool) = item else { continue };
                        for (m, media) in tool.media.iter().enumerate().filter(|_| tool.makes_media()) {
                            let in_reply = turn.items.iter().any(|i| matches!(i, Item::Text { text, .. } if media.shown_in(text)));
                            if !in_reply {
                                let id = format!("made-{t}-{}-{m}", start + n);
                                let el = self.render_media(id, media, &self.workspace, theme::content_w(), cx);
                                col = col.child(row(div().flex().child(el), None));
                            }
                        }
                    }
                    continue;
                }
                Item::Text { text, shown, .. } => {
                    let streaming = *shown < text.len();
                    for el in self.render_text(t, i, &text[..*shown], streaming, cx) {
                        col = col.child(el);
                    }
                }
                Item::Media(media) => {
                    let el = self.render_media(format!("media-{t}-{i}"), media, &self.workspace, theme::content_w(), cx);
                    col = col.child(row(div().flex().child(el), None));
                }
                Item::Diff { path, old, new, .. } => {
                    let open = turn.is_expanded(DIFF_FOLD + i);
                    let (el, total) = self.render_diff(t, i + 1, path, old, new, open);
                    let mut block = div().flex().flex_col().child(el);
                    if total > FOLD_AT {
                        block = block.child(self.fold_toggle(t, DIFF_FOLD + i, total - FOLD_PREVIEW, open, cx));
                    }
                    col = col.child(row(block, None));
                }
                Item::Ask { title, options, chosen, auto, .. } => {
                    col = col.child(self.render_ask(t, i, title, options, chosen.as_deref(), *auto, cx))
                }
                Item::Notice(_) => {}
                Item::Plan(entries) => col = col.child(render_plan(entries)),
            }
            i += 1;
        }

        if turn.running {
            let waiting = turn.items.iter().any(|it| matches!(it, Item::Ask { chosen: None, .. }));
            let stop = div()
                .id("stop")
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(rgb(0xe6e6e9))
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .hover(|s| s.text_color(rgb(INK)).border_color(rgb(0xcfcfd4)))
                .cursor_pointer()
                .child(div().size(px(7.)).rounded(px(1.5)).bg(rgb(BODY)))
                .child("Stop")
                .child(div().text_color(rgb(FAINT)).child("esc"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel();
                    cx.notify();
                }));
            let mut line = div().flex().items_center().gap_3();
            if !waiting {
                line = line.child(working_dot(self.pulse));
            }
            col = col.child(row(line.child(stop), None));
        }
        if !turn.running && (!turn.items.is_empty() || turn.stopped.is_some()) {
            col = col.child(self.render_turn_actions(t, cx));
        }
        if t + 1 == self.conv.turns.len() && !turn.running {
            col = if canvas_height > 0. {
                col.child(self.render_empty(prompt_width, canvas_height, fit_height, cx))
            } else {
                col.child(div().w(px(prompt_width)).max_w_full().child(self.render_input(prompt_width, 0., fit_height, cx)))
            };
        }
        col.into_any_element()
    }

    pub(crate) fn render_text(&self, t: usize, item: usize, visible: &str, streaming: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let blocks = md::parse_cached(visible);
        let count = blocks.len();
        let mut out = Vec::new();
        for (b, block) in blocks.iter().cloned().enumerate() {
            let tail = streaming && b + 1 == count;
            match block {
                md::MdBlock::Code { text, lang } => {
                    out.push(row(self.render_code(format!("code-{t}-{item}-{b}"), (item + 1, b), &text, &lang, (t, CODE_FOLD + item * 1000 + b), cx), None))
                }
                md::MdBlock::Para { text, spans, kind, links } => {
                    // Media that's only linked to is shown under the paragraph:
                    // video and audio, and an image linked on a line of its own.
                    let linked: Vec<_> = links
                        .iter()
                        .filter(|(range, target)| match media::kind(target) {
                            Some(media::Kind::Image) => {
                                let before = text[..range.start].rsplit('\n').next().unwrap_or_default();
                                let after = text[range.end..].split('\n').next().unwrap_or_default();
                                !streaming && before.trim_matches([' ', '•']).is_empty() && after.trim().is_empty()
                            }
                            Some(_) => !streaming,
                            None => false,
                        })
                        .map(|(range, target)| (text[range.clone()].to_string(), target.clone()))
                        .collect();
                    out.push(self.render_para(t, item, b, text, spans, links, kind, tail, cx));
                    for (n, (alt, target)) in linked.into_iter().enumerate() {
                        out.push(self.render_text_media(t, item, (b, n + 1), &alt, &target, cx));
                    }
                }
                md::MdBlock::Media { alt, src } => out.push(self.render_text_media(t, item, (b, 0), &alt, &src, cx)),
                md::MdBlock::Table { rows, header } => out.push(row(self.render_table(t, (item + 1, b), rows, header), None)),
                md::MdBlock::Rule => out.push(row(div().my_1().h(px(1.)).bg(rgb(0xebebed)), None)),
            }
        }
        out
    }

    pub(crate) fn render_text_media(&self, t: usize, item: usize, at: (usize, usize), alt: &str, target: &str, cx: &mut Context<Self>) -> AnyElement {
        let media = media::Media::cached(&self.conv.turns[t].media, item, alt, target);
        let id = format!("media-{t}-{item}-{}-{}", at.0, at.1);
        row(div().flex().child(self.render_media(id, &media, &self.workspace, theme::content_w(), cx)), None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_para(
        &self,
        t: usize,
        item: usize,
        b: usize,
        text: String,
        spans: Vec<(Range<usize>, md::Span)>,
        links: md::Links,
        kind: md::ParaKind,
        tail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut highlights = span_styles(&spans);
        if tail {
            let len = text.len();
            let mid = floor_boundary(&text, len.saturating_sub(FADE));
            let near = floor_boundary(&text, len.saturating_sub(FADE / 2));
            highlights.push((mid..near, color(0xa0a0a4)));
            highlights.push((near..len, color(0xd4d4d8)));
        }
        let key = (item + 1, b, 0);
        let styled = self.marked(t, key, &text, &text, highlights);
        let layout = styled.layout().clone();
        let (ranges, targets): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        let view = cx.entity().downgrade();
        let paragraph = InteractiveText::new(ElementId::Name(format!("p-{t}-{item}-{b}").into()), styled).on_click(ranges, move |ix, window, cx| {
            let external = window.modifiers().secondary();
            let position = window.mouse_position();
            view.update(cx, |this, cx| {
                // The end of a drag over the link, not a click on it.
                if this.selection.span().is_none() {
                    this.open_link(&targets[ix], external, position, cx);
                }
            })
            .ok();
        });
        let paragraph = self.selection.block(key, "\n\n", text, layout, paragraph);

        let heading = kind == md::ParaKind::Heading;
        let size = if heading { 16. } else { 15. };
        let mut el = div().text_size(px(size)).line_height(relative(1.65)).text_color(rgb(BODY)).child(paragraph);
        match kind {
            md::ParaKind::Heading => el = el.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)),
            md::ParaKind::Quote => el = el.pl_3().border_l_2().border_color(rgb(0xe3e3e6)).text_color(rgb(0x6b6b70)),
            md::ParaKind::Body => {}
        }
        row(el, None)
    }

    /// A link opens a small menu: in gx's browser, in the default browser,
    /// or copied. ⌘-click keeps the old shortcut to the default browser.
    pub(crate) fn open_link(&mut self, url: &str, external: bool, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        if let Some(path) = file_link_path(url, &self.workspace) {
            self.open_link_file(&path, cx);
            return;
        }
        if external {
            cx.open_url(url);
            cx.notify();
            return;
        }
        self.model_menu = false;
        self.mode_menu = false;
        self.access_menu = false;
        self.run.menu = false;
        let menu = LinkMenu { url: url.to_string(), position };
        if !self.on_host(cx, |host, _| host.link_menu = Some(menu.clone())) {
            self.link_menu = Some(menu);
        }
        cx.notify();
    }

    /// The link menu itself, opened where the link was clicked.
    pub(crate) fn render_link_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.link_menu.as_ref()?;
        let web = menu.url.starts_with("http://") || menu.url.starts_with("https://");
        let mut panel = menu_panel()
            .id("link-menu")
            .w(px(190.))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.link_menu = None;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        if web {
            panel = panel.child(menu_row("link-open-app".into(), false).child("Open in app").on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.link_menu.take() {
                    this.show_in_browser(&menu.url, cx);
                }
                cx.notify();
            })));
        }
        panel = panel
            .child(menu_row("link-open-browser".into(), false).child("Open").on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.link_menu.take() {
                    cx.open_url(&menu.url);
                }
                cx.notify();
            })))
            .child(menu_row("link-copy".into(), false).child("Copy link").on_click(cx.listener(|this, _, _, cx| {
                if let Some(menu) = this.link_menu.take() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(menu.url));
                    this.flash = Some(("Link copied".into(), Instant::now()));
                }
                cx.notify();
            })));
        Some(gpui::deferred(gpui::anchored().position(menu.position).snap_to_window().child(panel)).with_priority(2).into_any_element())
    }

    /// Open `url` in the browser panel; a split-off chat uses its workspace's.
    pub(crate) fn show_in_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        if !self.on_host(cx, |host, _| host.open_browser(Some(url))) {
            self.open_browser(Some(url));
        }
    }

    pub(crate) fn open_link_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        let open = |host: &mut Gx, cx: &mut Context<Gx>| {
            let workspace = if host.remote_host.is_none() { host.workspace.canonicalize().unwrap_or_else(|_| host.workspace.clone()) } else { host.workspace.clone() };
            let path = if host.remote_host.is_none() { path.canonicalize().unwrap_or_else(|_| path.clone()) } else { path.clone() };
            let name = match path.strip_prefix(&workspace) {
                Ok(rel) => rel.to_string_lossy().into_owned(),
                Err(_) if host.remote_host.is_none() => path.to_string_lossy().into_owned(),
                Err(_) => { host.flash = Some(("File is outside the remote workspace".into(), Instant::now())); return; }
            };
            if !host.view_file(&name, cx) { host.flash = Some(("A file is already opening".into(), Instant::now())); }
            cx.notify();
        };
        if !self.on_host(cx, open) { open(self, cx); }
    }

    /// `shown` with `highlights`, plus whatever is selected or quoted of its
    /// `text` (an empty line of code is shown as a space).
    pub(crate) fn marked(&self, t: usize, key: select::Key, text: &str, shown: &str, mut highlights: Vec<(Range<usize>, HighlightStyle)>) -> StyledText {
        let background = |c: gpui::Hsla| HighlightStyle { background_color: Some(c), ..Default::default() };
        if let Some(range) = self.quote.as_ref().filter(|q| q.turn == t).and_then(|q| select::covered(key, text, q.span)) {
            highlights.push((range, background(rgb(LIME).into())));
        }
        if let Some(range) = self.selection.span().and_then(|span| select::covered(key, text, span)) {
            highlights.push((range, background(rgba(0x4a6cf733).into())));
        }
        StyledText::new(SharedString::from(shown.to_string())).with_highlights(normalize(highlights))
    }

    /// Quote and Copy, beside the selected text.
    pub(crate) fn render_selection_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.selection.span().filter(|_| !self.selection.dragging)?;
        let item = |id: &'static str, label: &'static str| {
            div().id(id).px_2p5().py_1().rounded_md().hover(|s| s.bg(rgb(HOVER_BG))).cursor_pointer().child(label)
        };
        let copied = self.was_copied("selection");
        let bar = div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .font_family(".SystemUIFont")
            .text_size(px(12.5))
            .text_color(rgb(INK))
            .whitespace_nowrap()
            .occlude()
            // Pressing a button keeps the selection.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(item("quote-selection", "Quote").on_click(cx.listener(|this, _, window, cx| this.quote_selection(window, cx))))
            .child(item("copy-selection", if copied { "Copied" } else { "Copy" }).on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))));
        self.selection.floating(bar, 124.)
    }

    /// A small text button that copies `text` and says so for a moment.
    pub(crate) fn copy_button(&self, key: String, text: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let copied = self.was_copied(&key);
        div()
            .id(ElementId::Name(format!("copy-{key}").into()))
            .text_size(px(11.5))
            .text_color(rgb(if copied { ACCENT } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child(if copied { "Copied" } else { "Copy" })
            .on_click(cx.listener(move |this, _, _, cx| this.copy_text(key.clone(), text.clone(), cx)))
    }

    pub(crate) fn render_code(&self, key: String, at: (usize, usize), text: &str, lang: &str, fold: (usize, usize), cx: &mut Context<Self>) -> AnyElement {
        let mut lines = div().flex().flex_col().py_2().px_3();
        let total = text.lines().count();
        let (t, fold_key) = fold;
        let open = self.conv.turns[t].is_expanded(fold_key);
        let shown_lines = if total > FOLD_AT && !open { FOLD_PREVIEW } else { total };
        for (n, line) in text.lines().take(shown_lines).enumerate() {
            let shown = if line.is_empty() { " " } else { line };
            let hl: Vec<_> = md::highlight(shown, lang).into_iter().map(|(r, t)| (r, token_style(t))).collect();
            let place = (at.0, at.1, n);
            let sep = if n == 0 { "\n\n" } else { "\n" };
            lines = lines.child(
                div()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(11.5))
                    .line_height(relative(1.7))
                    .text_color(rgb(BODY))
                    .whitespace_nowrap()
                    .child(self.selectable(place, sep, line, self.marked(t, place, line, shown, hl))),
            );
        }
        let group: SharedString = format!("g-{key}").into();
        let bar = div()
            .absolute()
            .top(px(6.))
            .right(px(10.))
            .flex()
            .gap_3()
            .items_center()
            .opacity(if self.was_copied(&key) { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .when(!lang.is_empty(), |d| d.child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(lang.to_string())))
            .child(self.copy_button(key.clone(), text.to_string(), cx));
        div()
            .group(group)
            .relative()
            .rounded_md()
            .bg(rgb(0xf7f7f8))
            .border_1()
            .border_color(rgba(0x0000000a))
            .child(div().id(ElementId::Name(format!("{key}-scroll").into())).overflow_x_scroll().child(lines.child(swipe::keep_for_content())))
            .child(bar)
            .when(total > FOLD_AT, |d| d.child(self.fold_toggle(t, fold_key, total - FOLD_PREVIEW, open, cx)))
            .into_any_element()
    }

    pub(crate) fn render_table(&self, t: usize, at: (usize, usize), rows: Vec<Vec<(String, md::Spans)>>, header: bool) -> AnyElement {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mut table = div().flex().flex_col().text_size(px(13.5)).line_height(relative(1.5)).text_color(rgb(BODY));
        for (r, cells) in rows.into_iter().enumerate() {
            let is_head = header && r == 0;
            let mut line = div().flex().gap_4().py_1p5().border_b_1().border_color(rgb(if is_head { 0xdedee2 } else { 0xf0f0f2 }));
            if is_head {
                line = line.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK));
            }
            let mut cells = cells.into_iter();
            for c in 0..cols {
                let (text, spans) = cells.next().unwrap_or_default();
                let key = (at.0, at.1, r * cols + c);
                let sep = if c > 0 { "\t" } else if r > 0 { "\n" } else { "\n\n" };
                let styled = self.selectable(key, sep, &text, self.marked(t, key, &text, &text, span_styles(&spans)));
                line = line.child(div().flex_1().flex_basis(px(0.)).min_w_0().child(styled));
            }
            table = table.child(line);
        }
        table.into_any_element()
    }

    /// The diff, and how many changed lines it has. Long ones show a preview
    /// until `open`.
    pub(crate) fn render_diff(&self, t: usize, item: usize, path: &str, old: &str, new: &str, open: bool) -> (AnyElement, usize) {
        let workspace = self.workspace.as_path();
        const MAX_OPEN: usize = 400;
        let old_lines: Vec<&str> = old.lines().collect();
        let new_lines: Vec<&str> = new.lines().collect();
        let prefix = old_lines.iter().zip(&new_lines).take_while(|(a, b)| a == b).count();
        let suffix = old_lines[prefix..]
            .iter()
            .rev()
            .zip(new_lines[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed = &old_lines[prefix..old_lines.len() - suffix];
        let added = &new_lines[prefix..new_lines.len() - suffix];

        let mut lines: Vec<(char, &str)> = Vec::new();
        lines.extend(removed.iter().map(|l| ('-', *l)));
        lines.extend(added.iter().map(|l| ('+', *l)));
        let total = lines.len();
        let max = if open { MAX_OPEN } else if total > FOLD_AT { FOLD_PREVIEW } else { total };
        let hidden = if open { total.saturating_sub(MAX_OPEN) } else { 0 };
        lines.truncate(max);

        let mut code = div().flex().flex_col().py_2().font_family(crate::platform::MONO_FONT).text_size(px(11.5)).line_height(relative(1.7));
        for (n, (sign, line)) in lines.iter().enumerate() {
            let (bg, fg) = if *sign == '+' { (rgba(0x34c75914), rgb(0x2d6a3e)) } else { (rgba(0xff3b3012), rgb(0x9b2c2c)) };
            let key = (item, 0, n);
            let text = format!("{sign} {line}");
            let sep = if n == 0 { "\n\n" } else { "\n" };
            let text = self.selectable(key, sep, &text, self.marked(t, key, &text, &text, Vec::new()));
            code = code.child(div().px_3().bg(bg).text_color(fg).whitespace_nowrap().child(text));
        }
        if hidden > 0 {
            code = code.child(div().px_3().text_color(rgb(MUTED)).child(format!("… {hidden} more lines")));
        }
        // Show paths relative to the project; agents send absolute or relative ones.
        let short = std::path::Path::new(path)
            .strip_prefix(workspace)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| {
                // macOS reports /private/tmp for /tmp and the like, so fall back to a short tail.
                let ws_name = workspace.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match path.split_once(&format!("/{ws_name}/")) {
                    Some((_, rest)) if !ws_name.is_empty() => rest.to_string(),
                    _ => path.to_string(),
                }
            });
        let stats = format!("+{}  −{}", added.len(), removed.len());
        let el = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .text_size(px(11.5))
                    .child(div().text_color(rgb(MUTED)).child(short))
                    .child(div().text_color(rgb(FAINT)).child(stats)),
            )
            .child(div().rounded_md().bg(rgb(0xf9f9fa)).border_1().border_color(rgba(0x0000000a)).overflow_hidden().child(code));
        (fade_in(el, format!("diff-{path}")).into_any_element(), total)
    }

    /// "Show N more lines" / "Show less" under a long block.
    pub(crate) fn fold_toggle(&self, t: usize, key: usize, hidden: usize, open: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(ElementId::NamedInteger(format!("fold-{t}").into(), key as u64))
            .px_3()
            .pb_2()
            .text_size(px(11.5))
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(ACCENT)))
            .cursor_pointer()
            .child(if open { "Show less".to_string() } else { format!("Show {hidden} more line{}", if hidden == 1 { "" } else { "s" }) })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.conv.turns[t].toggle(key);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Copy and Retry under a finished reply.
    pub(crate) fn render_turn_actions(&self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.conv.turns[t];
        let reply: Vec<&str> = turn
            .items
            .iter()
            .filter_map(|i| if let Item::Text { text, .. } = i { Some(text.as_str()) } else { None })
            .collect();
        let mut bar = div().flex().gap_4().items_center();
        if let Some(why) = &turn.stopped {
            bar = bar.child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(why.clone()));
            if t + 1 == self.conv.turns.len() && matches!(self.conv.status, Status::Ready) {
                bar = bar.child(
                    div()
                        .id("continue")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(0xe6e6e9))
                        .text_size(px(11.5))
                        .text_color(rgb(BODY))
                        .hover(|s| s.text_color(rgb(INK)).border_color(rgb(0xcfcfd4)))
                        .cursor_pointer()
                        .child(div().text_size(px(9.)).text_color(rgb(ACCENT)).child("▶"))
                        .child("Continue")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resume(cx);
                            cx.notify();
                        })),
                );
            }
        }
        if !reply.is_empty() {
            bar = bar.child(self.copy_button(format!("turn-{t}"), reply.join("\n\n"), cx));
        }
        if (!turn.prompt.is_empty() || !turn.attachments.is_empty()) && matches!(self.conv.status, Status::Ready) {
            bar = bar.child(
                div()
                    .id(ElementId::NamedInteger("retry-turn".into(), t as u64))
                    .text_size(px(11.5))
                    .text_color(rgb(0xa5a5aa))
                    .hover(|s| s.text_color(rgb(INK)))
                    .cursor_pointer()
                    .child("Retry")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry(t, cx);
                        cx.notify();
                    })),
            );
        }
        bar = self.render_turn_checkpoint(bar, t, cx);
        row(bar, None)
    }

    /// What a turn changed ("3 files +12 −4", opening its diff) and its
    /// Undo, or Redo while undone. Undo and Redo ask for a second click.
    fn render_turn_checkpoint(&self, mut bar: gpui::Div, t: usize, cx: &mut Context<Self>) -> gpui::Div {
        let c = &self.conv.turns[t].checkpoint;
        let Some(files) = c.files.as_ref().filter(|f| !f.is_empty()) else { return bar };
        let (added, removed) = files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
        let n = files.len();
        bar = bar.child(
            div()
                .id(ElementId::NamedInteger("turn-files".into(), t as u64))
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(rgb(0xe6e6e9))
                .text_size(px(11.5))
                .text_color(rgb(BODY))
                .hover(|s| s.text_color(rgb(INK)).border_color(rgb(0xcfcfd4)))
                .cursor_pointer()
                .when(c.undone.is_some(), |d| d.opacity(0.55))
                .child(format!("{n} file{}", if n == 1 { "" } else { "s" }))
                .child(workbench::diff_counts(added, removed))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_turn_diff(t);
                    cx.notify();
                })),
        );
        if c.before.is_none() || self.busy() {
            return bar;
        }
        let armed = self.checkpoint_armed(t);
        let label = match (c.undone.is_some(), armed) {
            (true, false) => "Redo".to_string(),
            (true, true) => "Redo changes? Click again".into(),
            (false, false) => "Undo".into(),
            (false, true) if self.later_turns_changed(t) => "Undo this and later changes? Click again".into(),
            (false, true) => "Undo these changes? Click again".into(),
        };
        bar.child(
            div()
                .id(ElementId::NamedInteger("undo-turn".into(), t as u64))
                .text_size(px(11.5))
                .text_color(rgb(if armed { DANGER } else { 0xa5a5aa }))
                .hover(|s| s.text_color(rgb(if armed { DANGER } else { INK })))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.undo_or_redo(t);
                    cx.notify();
                })),
        )
    }
}
