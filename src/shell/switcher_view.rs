//! Drawing the workspace switcher: folders and task rows.

use super::*;

impl Shell {
    pub(super) fn render_switcher(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active_path = self.view(self.focused)
            .filter(|view| same_machine(view.machine.as_ref(), self.machine.as_ref()))
            .map(|view| &view.path);
        let active_project = active_path.filter(|_| self.machine.is_none()).and_then(|path| {
            self.tasks.iter().find(|(_, tasks)| tasks.iter().any(|task| task.path == *path))
                .map(|(project, _)| project)
        });
        let mut folders = match &self.machine {
            Some(host) => self.remote_projects.get(&host.target()).cloned().unwrap_or_default(),
            None => self.projects.clone(),
        };
        if let Some(index) = folders.iter().position(|path| Some(path) == active_project.or(active_path)) {
            folders[..=index].rotate_right(1);
        }
        let max_list_height = (window.viewport_size().height - px(132.)).max(px(60.)).min(px(400.));
        let mut list = div().id("switcher-list").flex().flex_col().gap_0p5().min_h_0()
            .max_h(max_list_height).overflow_y_scroll();

        // The open workspaces on the selected machine.
        let views: Vec<_> = self.views.iter()
            .filter(|view| same_machine(view.machine.as_ref(), self.machine.as_ref())).collect();
        let active_saved = active_project.or(active_path).is_some_and(|path| folders.contains(path));
        if !views.is_empty() && (views.len() > 1 || !active_saved) {
            list = list.child(switcher_label("Open workspaces"));
            for v in views {
                let g = v.gx.read(cx);
                let id = v.id;
                let busy = g.busy();
                let title = g
                    .conv.title
                    .clone()
                    .or_else(|| g.conv.turns.first().map(|t| t.prompt.clone()).filter(|p| !p.trim().is_empty()))
                    .unwrap_or_else(|| "New conversation".into());
                let group: SharedString = format!("ws-{id}").into();
                list = list.child(
                    menu_row(ElementId::NamedInteger("workspace".into(), id), id == self.focused)
                        .group(group.clone())
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .child(div().w(px(10.)).flex().justify_center().child(div().size(px(7.)).rounded_full().when(busy, |d| d.bg(rgb(ACCENT))).when(!busy, |d| d.border_1().border_color(rgb(MUTED)))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().text_color(rgb(INK)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                                .child(div().flex_none().max_w(px(106.)).text_size(px(11.)).text_color(rgb(MUTED)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(folder_name(&v.path))),
                        )
                        .when(self.views.len() > 1, |row| row.child(
                            div()
                                .id(ElementId::NamedInteger("workspace-close".into(), id))
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .text_size(px(11.))
                                .text_color(rgb(FAINT))
                                .opacity(0.)
                                .group_hover(group, |s| s.opacity(1.))
                                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                                .child("✕")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_workspace(id, window, cx);
                                })),
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| this.show(id, window, cx))),
                );
            }
            list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000d)));
        }

        list = list.child(switcher_label("Folders"));
        if folders.is_empty() {
            list = list.child(div().px_2().py_2().text_size(px(12.)).text_color(rgb(MUTED)).child("No saved folders"));
        }
        for (index, path) in folders.iter().enumerate() {
            list = list.child(self.render_folder_row(index, path, active_path == Some(path), cx));
        }

        let external = |wt: &Worktree| self.external_worktrees.iter().any(|w| w.tree.path == wt.path);
        if self.machine.is_none() && folders.iter().any(|path| self.tasks.get(path).is_some_and(|tasks| tasks.iter().any(|wt| !external(wt)))) {
            list = list.child(switcher_label("Worktrees").mt_2());
            for (pi, project) in folders.iter().enumerate() {
                for (ti, wt) in self.tasks.get(project).into_iter().flatten().enumerate() {
                    if external(wt) { continue; }
                    let detail = if wt.uncommitted > 0 {
                        format!("{} changed file{}", wt.uncommitted, plural(wt.uncommitted))
                    } else if wt.unapplied > 0 {
                        format!("{} unapplied commit{}", wt.unapplied, plural(wt.unapplied))
                    } else {
                        "Up to date".into()
                    };
                    list = list.child(self.render_worktree_row(
                        ElementId::Name(format!("task-{pi}-{ti}").into()),
                        project,
                        wt,
                        detail,
                        active_path == Some(&wt.path),
                        cx,
                    ));
                }
            }
        }

        if self.machine.is_none() {
            for source in [WorktreeSource::Codex, WorktreeSource::Claude] {
                let entries: Vec<_> = self.external_worktrees.iter().filter(|w| w.source == source).collect();
                if entries.is_empty() { continue; }
                list = list.child(switcher_label(source.label()).mt_2());
                for (index, entry) in entries.into_iter().enumerate() {
                    let path = entry.tree.path.clone();
                    let name = if source == WorktreeSource::Codex {
                        format!("{}/{}", path.parent().map(folder_name).unwrap_or_default(), folder_name(&path))
                    } else { folder_name(&path) };
                    let title = format!("{} › {name}", folder_name(&entry.project));
                    let branch = if entry.tree.branch == "detached" { "Detached HEAD" } else { &entry.tree.branch };
                    list = list.child(menu_row(ElementId::Name(format!("external-{source:?}-{index}").into()), active_path == Some(&path))
                        .flex().items_center().gap_2p5()
                        .child(line_icon("icons/branch.svg", MUTED))
                        .child(div().flex_1().min_w_0().flex().flex_col()
                            .child(div().text_color(rgb(INK)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                            .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(branch.to_string()))
                            .child(div().text_size(px(10.)).text_color(rgb(FAINT)).overflow_hidden().whitespace_nowrap().text_ellipsis()
                                .child(path.to_string_lossy().to_string())))
                        .child(div().flex_none().text_size(px(11.)).text_color(rgb(ACCENT)).child("Open"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if path.is_dir() {
                                this.activate_path(path.clone(), window, cx);
                            } else {
                                this.error = Some("This worktree no longer exists.".into());
                                this.refresh_tasks(cx);
                                cx.notify();
                            }
                        })));
                }
            }
            if self.external_loading {
                list = list.child(div().px_2().py_1().text_size(px(11.)).text_color(rgb(MUTED)).child("Looking for Codex and Claude worktrees…"));
            }
        }

        let status = self
            .working
            .clone()
            .map(|w| (w, MUTED))
            .or_else(|| self.error.clone().map(|e| (e, DANGER)))
            .or_else(|| self.notice.clone().map(|n| (n, BODY)));
        let open_machine = self.machine.clone();
        let local = open_machine.is_none();
        let open_label = if local { "Open folder…" } else { "Open remote folder…" };
        // Free space on this Mac, at a glance; amber, then red, as it runs out.
        let disk = local
            .then(|| crate::platform::home_dir().and_then(|h| crate::storage::disk_space(&h)))
            .flatten()
            .filter(|d| d.0 > 0);
        let footer = div()
            .flex()
            .flex_col()
            .mt_1()
            .pt_1p5()
            .border_t_1()
            .border_color(rgba(0x0000000d))
            .children(status.map(|(text, color)| {
                div().px_2().pb_1p5().text_size(px(11.5)).line_height(gpui::relative(1.4)).text_color(rgb(color)).child(text)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(local, |row| {
                        let (free_text, free_color) = match disk {
                            Some((total, free)) => {
                                let frac = free as f32 / total as f32;
                                (format!("{} free", crate::storage::format_bytes(free)), if frac < 0.1 { DANGER } else if frac < 0.2 { AMBER } else { MUTED })
                            }
                            None => ("Storage".into(), MUTED),
                        };
                        row.child(
                            footer_button("open-storage".into(), false)
                                .gap_1p5()
                                .child(line_icon("icons/disk.svg", free_color))
                                .child(div().text_color(rgb(free_color)).child(free_text))
                                .on_click(cx.listener(|this, _, window, cx| this.open_storage(window, cx))),
                        )
                    })
                    .child(div().flex_1())
                    .when(local, |row| {
                        row.child(
                            footer_button("new-blank-workspace".into(), false)
                                .child("No folder")
                                .on_click(cx.listener(|this, _, window, cx| this.new_blank_workspace(this.focused, window, cx))),
                        )
                    })
                    .child(footer_button("open-project".into(), true).child(open_label).on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(machine) = open_machine.clone() {
                            this.choose_remote_folder(machine, window, cx);
                        } else {
                            this.close_switcher(window, cx);
                            this.choose_project(window, cx);
                        }
                    }))),
            );

        let panel = div()
            .id("switcher")
            .w(px(376.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .p_1p5()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000020))
            .shadow_lg()
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_machine_selector(cx))
            .child(list)
            .child(footer);

        let menu_left = self.switcher_anchor.map(|bounds| {
            let width = window.viewport_size().width;
            bounds.origin.x.max(gpx(8.)).min((width - px(376.) - gpx(8.)).max(gpx(8.)))
        });
        let menu_top = self.switcher_anchor.map(|bounds| bounds.origin.y + bounds.size.height + gpx(4.));
        div()
            .id("switcher-scrim")
            .absolute()
            .inset_0()
            .flex()
            .when(menu_left.is_none(), |d| d.justify_center())
            .items_start()
            .when(menu_top.is_none(), |d| d.pt(px(40.)))
            .px_2()
            .pb_2()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.folder_actions.take().is_some() {
                        cx.notify();
                    } else {
                        this.close_switcher(window, cx);
                    }
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_switcher(window, cx)),
            )
            .child(div().when_some(menu_left, |d, left| d.absolute().left(left))
                .when_some(menu_top, |d, top| d.top(top))
                .max_w_full().max_h_full().child(panel))
            .into_any_element()
    }

    pub(super) fn render_folder_row(&self, index: usize, path: &Path, current: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.folder_actions.as_deref() == Some(path);
        let folder = path.to_path_buf();
        let actions_path = folder.clone();
        let machine = self.machine.clone();
        let icon = crate::ui::line_icon("icons/files.svg", if current { INK } else { MUTED });
        let group: SharedString = format!("folder-{index}").into();
        let row = menu_row(ElementId::NamedInteger("folder".into(), index as u64), current)
            .group(group.clone())
            .flex()
            .items_center()
            .gap_2()
            .child(icon)
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                .text_color(rgb(INK)).child(folder_name(path)))
            .when_some(self.branches.get(path), |row, branch| {
                row.child(div().max_w(px(100.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
                    .text_size(px(11.)).text_color(rgb(MUTED)).child(branch.clone()))
            })
            .child(
                small_button(ElementId::NamedInteger("folder-actions".into(), index as u64), "⋯", MUTED)
                    .flex_none()
                    .text_size(px(16.))
                    .line_height(px(16.))
                    .when(expanded, |button| button.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                    .when(!expanded, |button| button.opacity(0.).group_hover(group, |s| s.opacity(1.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.folder_actions = (!expanded).then(|| actions_path.clone());
                        this.confirm_remove = None;
                        cx.notify();
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(host) = machine.clone() {
                    this.activate_remote(host, folder.clone(), window, cx);
                } else {
                    this.activate_path(folder.clone(), window, cx);
                }
            }));
        let mut entry = div().flex().flex_col().child(row);
        if expanded {
            let chat_path = path.to_path_buf();
            let worktree_path = chat_path.clone();
            let remove_path = chat_path.clone();
            let machine = self.machine.clone();
            entry = entry.child(
                div().flex().items_center().gap_1().px_2().pb_1().flex_wrap()
                    .child(small_button("folder-new-chat".into(), "New chat", BODY).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if let Some(host) = machine.clone() {
                                let id = this.open_view(chat_path.clone(), Some(host), window, cx);
                                this.show(id, window, cx);
                            } else {
                                this.new_chat(chat_path.clone(), false, window, cx);
                            }
                        },
                    )))
                    .when(self.branches.contains_key(path), |actions| {
                        actions.child(small_button("folder-new-worktree".into(), "New worktree", BODY)
                            .on_click(cx.listener(move |this, _, window, cx| this.new_chat(worktree_path.clone(), true, window, cx))))
                    })
                    .child(small_button("folder-forget".into(), "Remove from list", MUTED)
                        .on_click(cx.listener(move |this, _, _, cx| this.forget_folder(&remove_path, cx)))),
            );
        }
        entry
    }

    pub(super) fn render_worktree_row(
        &self,
        id: ElementId,
        project: &Path,
        wt: &Worktree,
        detail: String,
        current: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = wt.path.clone();
        let views: Vec<&Gx> = self.views.iter().filter(|v| v.machine.is_none() && v.path == path).map(|v| v.gx.read(cx)).collect();
        let busy = views.iter().any(|g| g.busy());
        let title = views.iter().find_map(|g| g.conv.title.clone()).unwrap_or_else(|| {
            if wt.branch.starts_with("gx/task-") {
                "New chat".into()
            } else {
                wt.branch.trim_start_matches("gx/").replace('-', " ")
            }
        });
        let detail = format!("{} · {detail}", folder_name(project));
        let detail = if busy { format!("Working · {detail}") } else { detail };
        let group: SharedString = format!("place-{}", path.display()).into();
        let mut row = menu_row(id.clone(), current)
            .group(group.clone())
            .flex()
            .items_center()
            .gap_2p5()
            .child(crate::ui::line_icon("icons/branch.svg", if busy { ACCENT } else { MUTED }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_color(rgb(INK)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(detail),
                    ),
            );
        let confirming = self.confirm_remove.as_ref() == Some(&wt.path);
        // Worktrees owned by other apps are Open targets. GX's apply/discard
        // actions remain scoped to the task checkouts GX creates itself.
        if !wt.managed() {
            return row.on_click(cx.listener(move |this, _, window, cx| this.activate_path(path.clone(), window, cx)))
                .into_any_element();
        }
        let into = wt.base.clone().or_else(|| self.branches.get(project).cloned()).unwrap_or_else(|| "project".into());
        // What Discard would lose, said on the second click.
        let discard = match (confirming, wt.uncommitted, wt.unapplied) {
            (false, 0, 0) => "Clear".to_string(),
            (false, ..) => "Discard".to_string(),
            (true, 0, 0) => "Clear?".to_string(),
            (true, 0, n) => format!("Discard {n} unapplied commit{}?", plural(n)),
            (true, n, _) => format!("Discard {n} changed file{}?", plural(n)),
        };
        let (p1, w1, p2, w2) = (project.to_path_buf(), wt.clone(), project.to_path_buf(), wt.clone());
        let mut buttons = div().flex().gap_0p5().when(!confirming, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)));
        if wt.has_work() && !confirming {
            buttons = buttons.child(
                small_button(ElementId::Name(format!("{id:?}-apply").into()), &format!("Apply to {into}"), ACCENT).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.merge_task(p1.clone(), w1.clone(), cx);
                    },
                )),
            );
        }
        buttons = buttons.child(
            small_button(ElementId::Name(format!("{id:?}-discard").into()), &discard, if confirming && wt.has_work() { DANGER } else { MUTED })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.remove_task(p2.clone(), w2.clone(), window, cx);
                })),
        );
        row = row.child(buttons);
        row.on_click(cx.listener(move |this, _, window, cx| this.activate_path(path.clone(), window, cx)))
            .into_any_element()
    }
}
