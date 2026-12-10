//! Drawing the palette and code search results.

use super::*;

impl Gx {
    pub fn render_palette(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = &self.palette else { return div().into_any_element() };
        let renaming = matches!(p.mode, PaletteMode::Rename { .. });
        let remote_hosts = matches!(p.mode, PaletteMode::RemoteHosts);
        let code_search = matches!(p.mode, PaletteMode::CodeSearch);
        let placeholder = match p.mode {
            PaletteMode::Rename { .. } => "Name this conversation",
            PaletteMode::RemoteHosts => "Search remote hosts",
            PaletteMode::RemoteEdit { .. } => "user@host[:port] [local:remote]",
            PaletteMode::RemoteFolder { .. } => "Remote folder path, e.g. ~/projects/my-app",
            PaletteMode::Search => "Search files, conversations, and commands",
            PaletteMode::FileSearch => "Search workspace files by name or path",
            PaletteMode::CodeSearch => "Search code in this workspace",
            PaletteMode::FileName(ref edit) => edit.title(),
        };
        let width = if code_search {
            640_f32.min((self.window_size.0 / self.zoom - 40.).max(0.))
        } else {
            560.
        };
        let field = PromptElement {
            view: cx.entity(),
            placeholder: placeholder.into(),
            width: px((width - 60.).max(0.)),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
            caret_on: self.caret_on,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.query,
            pick_mut: |g: &mut Gx| &mut g.query,
            takes_input: true,
        };
        let mut card = div()
            .id("palette")
            .w(px(width))
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgba(0xffffffee))
            .border_1()
            .border_color(rgba(0x00000012))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.palette = None;
                cx.notify();
            }))
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .text_size(px(15.))
                    .line_height(relative(1.5))
                    .text_color(rgb(INK))
                    .child(field),
            );
        if code_search {
            card = card.child(self.render_code_search(p.selected, cx));
        } else if let PaletteMode::FileName(edit) = &p.mode {
            card = card.child(div().flex().items_center().gap_2().px_4().pb_3().text_size(px(12.))
                .child(div().flex_1().min_w_0().text_color(rgb(DANGER))
                    .child(self.bench.file_error.clone().unwrap_or_default()))
                .child(menu_row("file-name-cancel".into(), false).child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.palette = None;
                        cx.notify();
                    })))
                .child(menu_row("file-name-submit".into(), false)
                    .child(if self.bench.file_busy { "Working…" } else { edit.title() })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_palette(None, window, cx);
                        cx.notify();
                    }))));
        } else if renaming {
            card = card.child(
                div()
                    .px(px(20.))
                    .pb(px(12.))
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .child("Enter to save  ·  esc to cancel  ·  names stay on this Mac"),
            );
        } else if let PaletteMode::RemoteFolder { host } = &p.mode {
            let machine = host.clone();
            card = card.child(div().px(px(20.)).pb_3().flex().items_center().justify_between()
                .text_size(px(11.5)).text_color(rgb(MUTED))
                .child(host.target())
                .when(!self.remote.resolving_folder, |row| row.child(div().flex().gap_2()
                    .child(menu_row("remote-verify".into(), false).px_2().child("SSH terminal")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.connect_remote(machine.shell_only()) {
                                Ok(()) => this.palette = None,
                                Err(error) => this.remote.message = Some(error),
                            }
                            cx.notify();
                        })))
                    .child(menu_row("remote-open".into(), false).px_2().child("Open folder")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_palette(None, window, cx);
                            cx.notify();
                        })))))
                .when(self.remote.resolving_folder, |row| row.child("Connecting…")));
        } else if let PaletteMode::RemoteEdit { index } = p.mode {
            let save = if index.is_some() { "Save changes" } else if self.remote.select_machine { "Save host" } else { "Save and connect" };
            card = card.child(
                div().px(px(20.)).pb_3().flex().flex_col().gap_2().text_size(px(11.5)).text_color(rgb(MUTED))
                    .child("Enter a hostname, IP, or SSH config alias. Add optional port pairs separated by spaces.")
                    .child("For example, dev@buildbox 4000:3000 opens remote port 3000 at localhost:4000.")
                    .child(div().flex().items_center().gap_2()
                        .child(menu_row("remote-save".into(), false).px_2().child(save)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_palette(None, window, cx);
                                cx.notify();
                            })))
                        .child(menu_row("remote-back".into(), false).px_2().child("Back")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remote.message = None;
                                this.open_palette(PaletteMode::RemoteHosts, "");
                                cx.notify();
                            })))
                        .when(index.is_some(), |d| d.child(
                            menu_row("remote-remove".into(), false).px_2().text_color(rgb(DANGER)).child("Remove host")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = this.update_remote_host(index, true, cx) {
                                        this.remote.message = Some(error);
                                    }
                                    cx.notify();
                                })),
                        ))),
            );
        } else {
            let entries = self.filtered();
            let mut list = div()
                .id("palette-list")
                .flex()
                .flex_col()
                .gap_0p5()
                .p_1p5()
                .max_h(px(380.))
                .overflow_y_scroll()
                .track_scroll(&p.scroll)
                .border_t_1()
                .border_color(rgba(0x0000000d));
            if entries.is_empty() {
                let message = if matches!(p.mode, PaletteMode::FileSearch) {
                    match &p.files {
                        None => "Loading workspace files…",
                        Some(Err(error)) => error,
                        Some(Ok(files)) if files.is_empty() => "No workspace files",
                        Some(Ok(_)) => "No matching files",
                    }
                } else {
                    "Nothing matches"
                };
                list = list.child(div().px_3().py_3().text_size(px(12.5)).text_color(rgb(FAINT)).child(message.to_string()));
            }
            let mut last_group = "";
            for (i, e) in entries.iter().enumerate() {
                let mut item = div();
                if e.group != last_group {
                    item = item.child(div().px_3().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(e.group));
                    last_group = e.group;
                }
                let action = e.act.clone();
                list = list.child(item.child(
                    menu_row(ElementId::NamedInteger("palette".into(), i as u64), i == p.selected)
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .text_size(px(13.))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(e.label.clone()))
                        .child(div().max_w(px(230.)).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                            .text_size(px(11.5)).text_color(rgb(FAINT)).child(e.detail.clone()))
                        .children(match e.act {
                            Act::ConnectHost(index) if e.group == "Saved hosts" => Some(
                                menu_row(ElementId::NamedInteger("remote-edit".into(), index as u64), false)
                                    .px_2().flex_none().text_size(px(11.)).child("Edit")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let input = this.remote.hosts[index].profile();
                                        this.edit_remote_host(Some(index), &input);
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            ),
                            _ => None,
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_palette_action(action.clone(), window, cx);
                            cx.notify();
                        })),
                ));
            }
            card = card.child(list);
        }
        if remote_hosts || matches!(p.mode, PaletteMode::RemoteEdit { .. } | PaletteMode::RemoteFolder { .. }) {
            let issue = self.remote.message.as_ref().or(self.remote.profile_error.as_ref());
            let note = if remote_hosts { self.remote.discovery_error.as_ref() } else { None };
            for (message, color) in [(issue, DANGER), (note, MUTED)] {
                if let Some(message) = message {
                    card = card.child(div().px(px(20.)).pb_3().text_size(px(11.5)).text_color(rgb(color)).child(message.clone()));
                }
            }
        }
        self.overlay(fade_in(card, "palette-in".into()).into_any_element(), Some(110.))
    }

    pub(super) fn render_code_search(&self, selected: usize, cx: &mut Context<Self>) -> gpui::Div {
        let search = &self.code_search;
        let toolbar = div().flex().items_center().justify_between().gap_2().px_4().pb_2()
            .text_size(px(11.)).text_color(rgb(MUTED))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.place.clone()))
            .child(div().flex().flex_none().gap_1()
                .child(segment("search-match-case".into(), "Match case", search.case).on_click(cx.listener(|this, _, _, cx| {
                    this.code_search.case = !this.code_search.case;
                    this.queue_code_search();
                    cx.notify();
                })))
                .child(segment("search-regex".into(), "Regex", search.regex).on_click(cx.listener(|this, _, _, cx| {
                    this.code_search.regex = !this.code_search.regex;
                    this.queue_code_search();
                    cx.notify();
                }))));

        let mut list = div().id("workspace-search-results").flex().flex_col().gap_0p5().p_1p5()
            .max_h(px((self.window_size.1 / self.zoom - 255.).clamp(80., 395.)))
            .overflow_y_scroll().track_scroll(&search.scroll);
        for (i, hit) in search.results.hits.iter().enumerate() {
            list = list.child(
                menu_row(ElementId::NamedInteger("workspace-match".into(), i as u64), i == selected)
                    .flex().flex_col().items_start().gap_0p5().px_3().py_1p5()
                    .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .font_family(crate::platform::MONO_FONT).text_size(px(12.)).text_color(rgb(BODY))
                        .child(hit.preview.clone()))
                    .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .text_size(px(11.)).text_color(rgb(MUTED)).child(format!("{}:{}", hit.path, hit.line)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette(Some(i), window, cx);
                        cx.notify();
                    })),
            );
        }
        let status = if let Some(error) = &search.error {
            Some(error.clone())
        } else if search.query.trim().is_empty() {
            None
        } else if search.job.is_some() || search.due.is_some() {
            Some("Searching…".to_string())
        } else if search.results.limited {
            Some(format!("Showing the first {} matching lines. Refine your search for more.", search.results.hits.len()))
        } else if search.results.hits.is_empty() {
            Some("No matching lines".to_string())
        } else {
            None
        };

        div().flex().flex_col().child(toolbar)
            .when(!search.results.hits.is_empty(), |d| d.child(list))
            .when_some(status, |d, status| d.child(
                div().px_4().pb_3().text_size(px(11.)).text_color(rgb(if search.error.is_some() { DANGER } else { MUTED }))
                    .max_h(px(96.)).overflow_hidden().child(status),
            ))
    }
}
