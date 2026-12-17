//! Drawing the panel: the changes list, the file tree and the file menu.

use super::*;

impl Gx {
    /// `inset`: leave room for the top bar (in the left and right docks).
    pub fn render_workbench(&self, width: f32, inset: bool, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let tab = b.tab();
        let tab_btn = |id: &'static str, label: &'static str, count: Option<usize>, t: Tab| {
            let on = tab == t;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_md()
                .text_size(px(12.5))
                .text_color(rgb(if on { INK } else { MUTED }))
                .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                .hover(|s| s.text_color(rgb(INK)))
                .cursor_pointer()
                .child(label)
                .children(count.filter(|n| *n > 0).map(|n| {
                    div().text_size(px(10.5)).text_color(rgb(if on { MUTED } else { FAINT })).child(n.to_string())
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_workbench(t, cx);
                    cx.notify();
                }))
        };
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(44.))
            .px_2()
            .flex_none()
            .when(!self.chat_only, |d| d.child(self.tool_grip(crate::docks::Tool::Workbench)))
            .child(tab_btn("bench-changes", "Changes", Some(b.change_count()), Tab::Changes))
            .child(tab_btn("bench-files", "Files", None, Tab::Files))
            .child(div().flex_1())
            .when(tab == Tab::Files, |header| header.child(
                icon_button("bench-file-actions", "+").on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                    this.open_file_menu(String::new(), true, event.position(), window);
                    cx.notify();
                })),
            ))
            .when(!self.chat_only, |d| d.child(icon_button("bench-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_workbench();
                cx.notify();
            }))));

        let body = match tab {
            Tab::Changes => self.render_changes(width, cx),
            Tab::Files => self.render_files(cx),
        };

        div()
            .id("workbench")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .when(tab == Tab::Files, |pane| pane
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.import_dropped_paths(paths.paths(), String::new(), cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(|this, item: &DraggedTreeItem, _, cx| {
                    this.move_tree_item(&item.path, "", cx);
                    cx.stop_propagation();
                })))
            .when(inset, |d| d.pt(px(38.)))
            .child(header)
            // Switching tab, or opening a file, swings the new view in.
            .child(crate::ui::swing_x(
                div().flex_1().min_h_0().flex().flex_col().child(body),
                format!(
                    "bench-body-{}-{}",
                    if tab == Tab::Files { "files" } else { "changes" },
                    b.file.viewing.as_ref().map(|v| v.path.as_str()).unwrap_or("")
                ),
                14.,
            ))
            .when(tab == Tab::Files, |pane| pane
                .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.open_file_menu(String::new(), true, ev.position, window);
                    cx.notify();
                }))
                .children(b.file_menu.as_ref().filter(|_| !self.settings && !self.shortcuts && self.palette.is_none())
                    .map(|menu| self.render_file_menu(menu, cx)))
                .when(b.doc.is_none(), |pane| pane.children(b.notice.as_ref().map(|(notice, _)| {
                    div().flex_none().px_3().py_2().text_size(px(11.)).text_color(rgb(MUTED)).child(notice.clone())
                }))))
            .into_any_element()
    }

    /// Above the commit box: the branch, which switches branches, and Sync,
    /// which pulls what the upstream has and pushes what this has.
    fn render_branch_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (b, s) = (&self.bench, &self.bench.status);
        if s.branch.is_empty() {
            return None;
        }
        let open = b.branch_menu.is_some() && b.branch_menu_in_panel;
        let button = div()
            .id("changes-branch")
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .overflow_hidden()
            .h(px(26.))
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(rgba(0x00000014))
            .when(open, |d| d.bg(rgb(HOVER_BG)))
            .hover(|d| d.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(svg().path("icons/branch.svg").flex_none().size(px(13.)).text_color(rgb(MUTED)))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).text_color(rgb(INK)).child(s.branch.clone()))
            .when(b.linked_worktree == Some(true), |d| {
                d.child(div().flex_none().px_1().rounded_sm().border_1().border_color(rgba(0x00000014)).text_size(px(10.5)).text_color(rgb(MUTED)).child("worktree"))
            })
            .child(crate::ui::dropdown_chevron(FAINT))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_branch_menu(true, cx);
                cx.notify();
            }));
        // Only with somewhere to sync to; without a remote the commit
        // button offers to publish.
        let sync_btn = s.has_remote.then(|| {
            let enabled = !b.busy && s.has_commits;
            let label = if !s.upstream {
                "Publish branch".to_string()
            } else {
                let mut l = "Sync".to_string();
                if s.behind > 0 {
                    l.push_str(&format!("  ↓{}", s.behind));
                }
                if s.ahead > 0 {
                    l.push_str(&format!("  ↑{}", s.ahead));
                }
                l
            };
            div()
                .id("changes-sync")
                .flex_none()
                .flex()
                .items_center()
                .gap_1p5()
                .h(px(26.))
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(rgba(0x00000014))
                .text_size(px(12.))
                .text_color(rgb(if enabled { BODY } else { FAINT }))
                .child(svg().path("icons/sync.svg").size(px(13.)).text_color(rgb(if enabled { MUTED } else { FAINT })))
                .child(label)
                .when(enabled, |d| {
                    d.hover(|d| d.bg(rgb(HOVER_BG))).cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.git_action(cx, sync);
                        cx.notify();
                    }))
                })
        });
        // Wraps Sync onto its own line when the branch button would get under ~55px for its name
        // (the worktree badge needs 55px more); flex_1's zero basis would squeeze the name away first.
        let basis = if b.linked_worktree == Some(true) { 165. } else { 110. };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .pb_2()
                .child(div().relative().flex_basis(px(basis)).flex_grow().flex_shrink().min_w_0().flex().child(button).children(self.render_branch_menu(true, cx)))
                .children(sync_btn)
                .into_any_element(),
        )
    }

    pub(super) fn open_file_menu(&mut self, path: String, directory: bool, position: gpui::Point<gpui::Pixels>, window: &mut gpui::Window) {
        self.browser.release_focus();
        self.term.focused = false;
        self.chat_focus = 0;
        window.focus(&self.focus);
        self.bench.file_menu = Some(FileMenu { path, directory, position });
    }

    pub(super) fn file_menu_action(&mut self, action: FileMenuAction, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(menu) = self.bench.file_menu.take() else { return };
        let folder = if menu.directory { &menu.path } else { parent_path(&menu.path) };
        match action {
            FileMenuAction::NewFile => self.begin_file_name(FileNameEdit::NewFile(folder.into())),
            FileMenuAction::NewFolder => self.begin_file_name(FileNameEdit::NewFolder(folder.into())),
            FileMenuAction::Rename => self.begin_file_name(FileNameEdit::Rename(menu.path)),
            FileMenuAction::Delete => self.delete_tree_item(menu.path, window, cx),
            FileMenuAction::CopyPath => {
                let path = if self.remote_host.is_some() && !menu.path.is_empty() {
                    format!("{}/{}", self.workspace.to_string_lossy().trim_end_matches('/'), menu.path)
                } else {
                    self.workspace.join(&menu.path).to_string_lossy().into_owned()
                };
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
            }
            FileMenuAction::CopyRelativePath => cx.write_to_clipboard(gpui::ClipboardItem::new_string(menu.path)),
            FileMenuAction::Reveal => cx.reveal_path(&self.workspace.join(&menu.path)),
            FileMenuAction::Refresh => self.refresh_file_tree(cx),
        }
        cx.notify();
    }

    pub(super) fn render_file_menu(&self, menu: &FileMenu, cx: &mut Context<Self>) -> AnyElement {
        use FileMenuAction::*;
        let mut panel = crate::ui::menu_panel()
            .w(px(150.)).gap_0().p_1().rounded_lg().bg(rgb(0xffffff)).shadow_md().text_size(px(11.5))
            .id("file-context-menu").occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.dismiss_file_menu();
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        let in_root = menu.path.is_empty();
        let reveal = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Reveal in File Manager" };
        for (action, label, _) in [
            (NewFile, "New File…", true),
            (NewFolder, "New Folder…", true),
            (CopyPath, "Copy Path", true),
            (CopyRelativePath, "Copy Relative Path", !in_root),
            (Reveal, reveal, self.remote_host.is_none()),
            (Refresh, "Refresh Files", in_root),
            (Rename, "Rename…", !in_root),
            (Delete, if self.remote_host.is_some() { "Delete…" } else { "Move to Trash…" }, !in_root),
        ].into_iter().filter(|(_, _, visible)| *visible) {
            if matches!(action, CopyPath | Rename) {
                panel = panel.child(div().my(px(3.)).mx_1().h(px(1.)).bg(rgba(0x0000000d)));
            }
            panel = panel.child(crate::ui::menu_row(label.into(), false)
                .px(px(7.)).py(px(2.5)).line_height(px(15.)).rounded_sm()
                .when(matches!(action, Delete), |row| row.text_color(rgb(crate::ui::DANGER)))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.file_menu_action(action, window, cx))));
        }
        gpui::deferred(gpui::anchored().position(menu.position).snap_to_window().child(panel))
            .with_priority(2).into_any_element()
    }

    pub(super) fn render_changes(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        match b.repo {
            None => return empty_state("Reading git status…", None),
            Some(false) => {
                let init = text_button("git-init", "Initialize repository").on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_publish();
                    this.git_action(cx, |dir| git(dir, &["init", "-q", "-b", "main"]).map(|_| "Initialized a git repository".into()));
                    cx.notify();
                }));
                let publish = div()
                    .id("git-publish")
                    .flex_none()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(ACCENT))
                    .text_size(px(11.5))
                    .text_color(gpui::rgb(0xffffff))
                    .hover(|s| s.opacity(0.9))
                    .cursor_pointer()
                    .child("Publish to GitHub")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_publish();
                        cx.notify();
                    }));
                let mut col = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .pt(px(48.))
                    .px_6()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("This folder isn't a git repository yet.")
                    .child(div().flex().gap_2().child(init).child(publish));
                if b.publish_open {
                    col = col.child(div().w_full().pt_2().child(self.render_publish_form(width, cx)));
                }
                return col.into_any_element();
            }
            Some(true) => {}
        }
        let s = &b.status;
        let has_staged = s.changes.iter().any(|c| c.staged);

        // ----- commit box -----
        let branch = if s.branch.is_empty() { "this branch".to_string() } else { s.branch.clone() };
        // ✦ asks the agent for a message; only when there's something to describe.
        let can_write = !s.changes.is_empty() && matches!(self.conv.status, crate::chat::Status::Ready);
        let writing = b.writing_message;
        let input = PromptElement {
            view: cx.entity(),
            placeholder: SharedString::from(if writing { "Writing a message…".to_string() } else { format!("↵ to commit on \"{branch}\"") }),
            width: px(width - if can_write || writing { 74. } else { 48. }),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
            caret_on: self.caret_on && b.editing_message,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xb0b0b5).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.bench.message,
            pick_mut: |g: &mut Gx| &mut g.bench.message,
            takes_input: b.editing_message && self.palette.is_none(),
        };
        let field = div()
            .id("commit-message")
            .min_h(px(32.))
            .px_2p5()
            .py(px(7.))
            .flex()
            .items_center()
            .rounded_md()
            .bg(rgb(if b.editing_message { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_message { 0xcfcfd4 } else { 0xf5f5f7 }))
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(12.5))
            .line_height(relative(1.4))
            .text_color(rgb(INK))
            .child(input)
            .when(can_write || writing, |d| {
                d.child(div().flex_1()).child(
                    div()
                        .id("write-commit-message")
                        .flex_none()
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .text_size(px(13.))
                        .text_color(rgb(if writing { FAINT } else { ACCENT }))
                        .when(!writing, |d| d.cursor_pointer().hover(|s| s.bg(rgb(0xe8ebfd))))
                        .child(if writing { "…" } else { "✦" })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.write_commit_message(cx);
                            cx.notify();
                        })),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.browser.editing_address = false;
                    this.bench.editing_code = false;
                    this.bench.editing_message = true;
                    this.touch_caret();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let nothing = s.changes.is_empty();
        let publish = !s.upstream && s.has_remote && s.has_commits;
        let (label, enabled) = if b.busy {
            ("Working…".to_string(), false)
        } else if !nothing {
            (if !has_staged { "Commit all".to_string() } else { "Commit".to_string() }, true)
        } else if s.ahead > 0 {
            (format!("Push  ↑{}", s.ahead), true)
        } else if publish {
            ("Publish branch".to_string(), true)
        } else if !s.has_remote && s.has_commits {
            ("Publish to GitHub".to_string(), true)
        } else {
            ("Commit".to_string(), false)
        };
        let main_btn = div()
            .id("commit")
            .flex_1()
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .rounded_l_md()
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .when(!nothing && !b.busy, |d| d.child("✓"))
            .child(label)
            .when(enabled, |d| {
                d.bg(rgb(ACCENT)).text_color(gpui::rgb(0xffffff)).hover(|s| s.opacity(0.9)).cursor_pointer().on_click(
                    cx.listener(|this, _, _, cx| {
                        this.commit_changes(false, cx);
                        cx.notify();
                    }),
                )
            })
            .when(!enabled, |d| d.bg(rgb(0xf0f0f2)).text_color(rgb(FAINT)));
        let chevron_btn = div()
            .id("commit-more")
            .w(px(30.))
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_r_md()
            .border_l_1()
            .border_color(gpui::rgba(0xffffff40))
            .bg(rgb(if b.busy { 0xf0f0f2 } else { ACCENT }))
            .hover(|s| s.opacity(0.9))
            .cursor_pointer()
            .child(svg().path("icons/chevron.svg").size(px(10.)).text_color(if b.busy { rgb(FAINT) } else { gpui::rgb(0xffffff) }).with_transformation(
                gpui::Transformation::rotate(gpui::radians(std::f32::consts::FRAC_PI_2)),
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.bench.commit_menu = !this.bench.commit_menu;
                cx.notify();
            }));
        let mut commit_area = div()
            .relative()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pb_3()
            .flex_none()
            .when(b.publish_open, |d| d.child(self.render_publish_form(width, cx)))
            .child(field)
            .child(div().flex().child(main_btn).child(chevron_btn));
        if b.commit_menu {
            let item = |id: &'static str, label: String, on: bool| {
                div()
                    .id(id)
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .text_size(px(12.5))
                    .text_color(rgb(if on { INK } else { FAINT }))
                    .when(on, |d| d.hover(|s| s.bg(rgb(HOVER_BG))).cursor_pointer())
                    .child(label)
            };
            let menu = crate::ui::menu_panel()
                .absolute()
                .top(px(78.))
                .right(px(12.))
                .w(px(200.))
                .child(item("m-commit", "Commit".into(), !nothing).on_click(cx.listener(|this, _, _, cx| {
                    this.commit_changes(false, cx);
                    cx.notify();
                })))
                .child(item("m-commit-push", "Commit & Push".into(), !nothing).on_click(cx.listener(|this, _, _, cx| {
                    this.commit_changes(true, cx);
                    cx.notify();
                })))
                .child(if s.has_remote {
                    item("m-push", if s.ahead > 0 { format!("Push  ↑{}", s.ahead) } else { "Push".into() }, s.has_commits).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.git_action(cx, push);
                            cx.notify();
                        }),
                    )
                } else {
                    item("m-publish", "Publish to GitHub…".into(), true).on_click(cx.listener(|this, _, _, cx| {
                        this.open_publish();
                        cx.notify();
                    }))
                })
                .child(
                    item("m-pull", if s.behind > 0 { format!("Pull  ↓{}", s.behind) } else { "Pull".into() }, s.upstream)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_action(cx, pull);
                            cx.notify();
                        })),
                );
            // Deferred so it paints, and takes clicks, above the list below it.
            commit_area = commit_area.child(gpui::deferred(menu).with_priority(1));
        }

        // ----- lists -----
        let list = if nothing {
            div().flex_1().min_h_0().px_4().pt_4().text_size(px(12.)).text_color(rgb(FAINT)).child(if s.ahead > 0 {
                format!("No changes. {} commit{} to push.", s.ahead, if s.ahead == 1 { "" } else { "s" })
            } else { "No changes since the last commit.".into() }).into_any_element()
        } else {
            let rows = b.change_rows.clone();
            gpui::uniform_list("changes-list", rows.len(), cx.processor(move |this: &mut Gx, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| match rows.get(i)? {
                    ChangeRow::Section(staged, count) => Some(this.render_section(*staged, *count, cx)),
                    ChangeRow::Directory(staged, node, depth) => Some(this.render_change_dir(*staged, node, *depth, i, cx)),
                    ChangeRow::File(index, depth) => this.bench.status.changes.get(*index).map(|c| this.render_change_file(c, *depth, i, cx)),
                }).collect::<Vec<_>>()
            })).track_scroll(b.changes_scroll.clone()).flex_1().min_h_0().px_1p5().into_any_element()
        };

        let mut col = div().flex().flex_col().size_full().children(self.render_branch_bar(cx)).child(commit_area).child(list);
        if let (Some((n, _)), None) = (&b.notice, &b.doc) {
            col = col.child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(n.clone()),
            );
        }
        col.into_any_element()
    }

    pub(super) fn render_section(&self, staged: bool, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let section_key = key(staged, "");
        let open = !self.bench.collapsed.contains(&section_key);
        let group: SharedString = format!("section-{staged}").into();
        let actions = self.row_actions(&group, staged, &section_key, None, None, cx);
        let toggle_key = section_key.clone();
        div().id(ElementId::Name(format!("section-head-{staged}").into())).group(group)
            .relative().w_full().flex().items_center().gap_1().h(px(26.)).px_1p5().rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG))).cursor_pointer().child(chevron(open))
            .child(div().flex_1().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(BODY))
                .child(if staged { "Staged Changes" } else { "Changes" }))
            .child(actions).child(div().w(px(26.)).flex_none().flex().justify_center().text_size(px(10.5)).text_color(rgb(FAINT)).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.bench.collapsed.remove(&toggle_key) { this.bench.collapsed.insert(toggle_key.clone()); }
                this.bench.change_rows = Arc::new(visible_change_rows(&this.bench.all_change_rows, &this.bench.collapsed));
                cx.notify();
            })).into_any_element()
    }

    /// The hover actions on a section, folder or file row: open, discard
    /// (a second click confirms), and stage or unstage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn row_actions(
        &self,
        group: &SharedString,
        staged: bool,
        confirm_key: &str,
        target: Option<String>,
        open_path: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let confirming = self.bench.confirm.as_deref() == Some(confirm_key);
        let discard_target = target.clone();
        let id = |name: &str| ElementId::Name(format!("{name}-{confirm_key}").into());
        // Over the end of the row, left of the status column, so a hidden
        // set doesn't take room from the names.
        let mut row = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(32.))
            .pl_1()
            .rounded_md()
            .bg(rgb(HOVER_BG))
            .flex()
            .items_center()
            .opacity(if confirming { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.));
        if let Some(p) = open_path {
            row = row.child(icon_button(id("open"), "↗").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.view_file(&p, cx);
                cx.notify();
            })));
        }
        if !staged {
            let k = confirm_key.to_string();
            row = row.child(
                div()
                    .id(id("discard"))
                    .h(px(22.))
                    .min_w(px(22.))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_size(px(if confirming { 11.5 } else { 13. }))
                    .text_color(rgb(if confirming { DEL_FG } else { MUTED }))
                    .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(DEL_FG)))
                    .cursor_pointer()
                    .child(if confirming { "Discard?" } else { "↺" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.bench.confirm.as_deref() == Some(k.as_str()) {
                            let set: Vec<Change> = this.bench.status.changes.iter().filter(|c| !c.staged && matches_change_target(&c.path, discard_target.as_deref())).cloned().collect();
                            this.git_action(cx, move |dir| discard(dir, &set));
                        } else {
                            this.bench.confirm = Some(k.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        row = row.child(icon_button(id("stage"), if staged { "−" } else { "+" }).on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            let p: Vec<String> = match &target {
                Some(path) => vec![path.clone()],
                None => vec![".".to_string()],
            };
            if staged {
                this.git_action(cx, move |dir| unstage(dir, &p));
            } else {
                this.git_action(cx, move |dir| stage(dir, &p));
            }
            cx.notify();
        })));
        row.into_any_element()
    }

    pub(super) fn render_change_dir(&self, staged: bool, node: &Node, depth: usize, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let k = key(staged, &node.path);
        let open = !self.bench.collapsed.contains(&k);
        let group: SharedString = format!("cdir-{staged}-{i}").into();
        let actions = self.row_actions(&group, staged, &k, Some(node.path.clone()), None, cx);
        let toggle = k.clone();
        div()
            .id(ElementId::Name(format!("cdir-{k}").into()))
            .group(group)
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap_1()
            .h(px(26.))
            .pl(px(6. + depth as f32 * 12.))
            .pr_1p5()
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(chevron(open))
            .child(dir_label(&node.name))
            .child(actions)
            .child(div().w(px(26.)).flex_none().flex().justify_center().child(div().size(px(6.)).rounded_full().bg(rgb(0xc7c7cc))))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.bench.collapsed.remove(&toggle) {
                    this.bench.collapsed.insert(toggle.clone());
                }
                this.bench.change_rows = Arc::new(visible_change_rows(&this.bench.all_change_rows, &this.bench.collapsed));
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn render_change_file(&self, c: &Change, depth: usize, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let open = matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if change.key() == c.key());
        let group: SharedString = format!("cfile-{}-{i}", c.staged).into();
        let (letter, color) = status_style(c);
        let deleted = c.status == 'D';
        let actions = self.row_actions(&group, c.staged, &c.key(), Some(c.path.clone()), (!deleted).then(|| c.path.clone()), cx);
        let change = c.clone();
        div()
            .id(ElementId::Name(format!("cfile-{}", c.key()).into()))
            .group(group)
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(26.))
            .pl(px(6. + depth as f32 * 12. + 14.))
            .pr_1p5()
            .rounded_md()
            .when(open, |d| d.bg(rgb(0xf6f6f7)))
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(file_icons::icon(file_name(&c.path)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line_ellipsis()
                            .text_size(px(12.5))
                            .text_color(rgb(if deleted { MUTED } else { INK }))
                            .when(deleted, |d| d.line_through())
                            .child(file_name(&c.path).to_string()),
                    )
                    .when(c.added + c.removed > 0, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .gap_1()
                                .font_family(crate::platform::MONO_FONT)
                                .text_size(px(10.))
                                .when(c.added > 0, |d| d.child(div().text_color(rgb(ADD_FG)).child(format!("+{}", c.added))))
                                .when(c.removed > 0, |d| d.child(div().text_color(rgb(DEL_FG)).child(format!("−{}", c.removed)))),
                        )
                    }),
            )
            .child(actions)
            .child(
                div()
                    .w(px(26.))
                    .flex()
                    .flex_none()
                    .justify_center()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color))
                    .child(letter),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bench.confirm = None;
                this.open_diff(&change, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let Some(tree) = &b.tree else {
            if self.remote_host.is_some() && b.tree_requested && !b.loading_tree {
                let retry = text_button("retry-files", "Retry").on_click(cx.listener(|this, _, _, cx| {
                    this.load_tree(cx);
                    cx.notify();
                }));
                return empty_state("Couldn’t read remote files.", Some(retry.into_any_element()));
            }
            return empty_state("Reading files…", None);
        };
        if tree.is_empty() {
            return empty_state("No files here yet.", None);
        }
        let rows = b.file_rows.clone();
        let list = gpui::uniform_list("file-tree", rows.len(), cx.processor(move |this: &mut Gx, range: std::ops::Range<usize>, _, cx| {
            range.filter_map(|i| rows.get(i).map(|(node, depth)| this.render_file_tree_row(node, *depth, i, cx))).collect::<Vec<_>>()
        })).track_scroll(b.files_scroll.clone()).flex_1().min_h_0().px_1p5();
        let mut panel = div().flex_1().min_h_0().flex().flex_col().child(list);
        if b.tree_partial.contains("") {
            panel = panel.child(div().px_3().py_2().text_size(px(11.5)).text_color(rgb(FAINT)).child(format!(
                "This remote listing is incomplete ({} items). Open a subfolder to load more.", group_thousands(compose::LIST_LIMIT))));
        }
        panel.into_any_element()
    }

    fn render_file_tree_row(&self, node: &Node, depth: usize, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let showing = match (&b.doc, &b.file.viewing) {
            (Some(Doc::File), Some(v)) => Some(v.path.as_str()),
            _ => None,
        };
        let path = node.path.clone();
        let menu_path = path.clone();
        let drag_path = path.clone();
        let drop_folder = if node.dir { path.clone() } else { parent_path(&path).to_string() };
        let external_folder = drop_folder.clone();
        let is_dir = node.dir;
        let open = is_dir && b.dirs_open.contains(&node.path);
        let mark: Option<(&str, u32)> = if is_dir {
            let pre = format!("{}/", node.path);
            let index = b.status.changes.partition_point(|c| c.path.as_str() < pre.as_str());
            b.status.changes.get(index).is_some_and(|c| c.path.starts_with(&pre)).then_some(("●", 0xb0b0b5))
        } else {
            let index = b.status.changes.partition_point(|c| c.path.as_str() < node.path.as_str());
            b.status.changes.get(index).filter(|c| c.path == node.path).map(status_style)
        };
        let name_color = match mark {
            Some((_, c)) if !is_dir => c,
            _ => INK,
        };
        div()
                .id(ElementId::NamedInteger("tree".into(), i as u64))
                .w_full()
                .flex()
                .items_center()
                .gap_1p5()
                .h(px(26.))
                .pl(px(6. + depth as f32 * 12.))
                .pr_1p5()
                .rounded_md()
                .when(showing == Some(node.path.as_str())
                    || b.file_menu.as_ref().is_some_and(|menu| menu.path == node.path), |d| d.bg(rgb(0xf0f0f2)))
                .hover(|s| s.bg(rgb(HOVER_BG)))
                .drag_over::<DraggedTreeItem>(|s, _, _, _| s.bg(rgba(0x4a6cf726)))
                .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgba(0x4a6cf726)))
                .on_drag(DraggedTreeItem { path: drag_path }, |item, _, _, cx| cx.new(|_| item.clone()))
                .on_drop(cx.listener(move |this, item: &DraggedTreeItem, _, cx| {
                    this.move_tree_item(&item.path, &drop_folder, cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                    this.import_dropped_paths(paths.paths(), external_folder.clone(), cx);
                    cx.stop_propagation();
                }))
                .cursor_pointer()
                .map(|d| {
                    if is_dir {
                        d.child(chevron(open))
                    } else {
                        d.child(div().w(px(6.)).flex_none()).child(file_icons::icon(&node.name))
                    }
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .text_color(rgb(name_color))
                        .child(node.name.clone()),
                )
                .children(mark.map(|(m, c)| {
                    div()
                        .w(px(22.))
                        .flex()
                        .flex_none()
                        .justify_center()
                        .font_family(crate::platform::MONO_FONT)
                        .text_size(px(if is_dir { 8. } else { 11. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(c))
                        .child(m.to_string())
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.open_file_menu(menu_path.clone(), is_dir, ev.position, window);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if is_dir {
                        if !this.bench.dirs_open.remove(&path) {
                            this.bench.dirs_open.insert(path.clone());
                            if this.bench.tree_partial.contains(&path) {
                                this.load_tree_dir(path.clone(), cx);
                            }
                        }
                    } else {
                        this.view_file(&path, cx);
                    }
                    if is_dir {
                        if let Some(tree) = &this.bench.tree {
                            this.bench.file_rows = Arc::new(visible_file_rows(tree, &this.bench.dirs_open));
                        }
                    }
                    cx.notify();
                }))
        .into_any_element()
    }
}

fn matches_change_target(path: &str, target: Option<&str>) -> bool {
    target.is_none_or(|target| path == target || path.strip_prefix(target).is_some_and(|rest| rest.starts_with('/')))
}
