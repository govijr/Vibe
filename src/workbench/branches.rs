//! The branch picker: listing, creating and switching branches.

use super::*;

impl Gx {
    /// The current branch, beside the folder name above the prompt, which
    /// switches branches.
    pub fn render_branch_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = &self.bench;
        if b.repo != Some(true) || b.status.branch.is_empty() {
            return None;
        }
        let current = b.status.branch.clone();
        let button = div()
            .id("branch-picker")
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(12.5))
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child(gpui::svg().path("icons/branch.svg").size(px(13.)).text_color(rgb(FAINT)))
            .child(current.clone())
            .child(div().text_size(px(9.)).text_color(rgb(FAINT)).child("⌄"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_branch_menu(cx);
                cx.notify();
            }));
        let mut holder = div().relative().child(button);
        if let Some(branches) = &b.branch_menu {
            let new_branch = crate::ui::menu_row("branch-new".into(), false)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().text_color(rgb(INK)).child("New branch"))
                .child(gpui::svg().path("icons/branch.svg").size(px(13.)).text_color(rgb(MUTED)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.bench.branch_menu = None;
                    this.begin_file_name(FileNameEdit::NewBranch);
                    cx.notify();
                }));
            let mut list = div()
                .id("branch-list")
                .flex()
                .flex_col()
                .max_h(px(280.))
                .overflow_y_scroll()
                .child(new_branch);
            // Worktrees are local: a remote folder doesn't offer one.
            if self.remote_host.is_none() {
                list = list.child(
                    crate::ui::menu_row("branch-new-worktree".into(), false)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(div().text_color(rgb(INK)).child("New worktree"))
                        .child(div().text_color(rgb(MUTED)).child("+"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bench.branch_menu = None;
                            cx.emit(crate::shell::ShellEvent::NewWorktreeChat);
                            cx.notify();
                        })),
                );
            }
            list = list.child(div().mx_2().my_1().h(px(1.)).bg(rgba(0x0000000d)));
            for (i, name) in branches.iter().enumerate() {
                let on = *name == current;
                let target = name.clone();
                list = list.child(
                    crate::ui::menu_row(ElementId::NamedInteger("branch".into(), i as u64), false)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(INK)).child(name.clone()))
                        .child(div().text_color(rgb(ACCENT)).child(if on { "✓" } else { "" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bench.branch_menu = None;
                            if target != this.bench.status.branch {
                                this.switch_branch(target.clone(), cx);
                            }
                            cx.notify();
                        })),
                );
            }
            let menu = crate::ui::menu_panel()
                .id("branch-menu")
                .w(px(260.))
                .border_0()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.bench.branch_menu = None;
                    cx.notify();
                }))
                .child(list);
            holder = holder.child(gpui::deferred(div().absolute().top(px(22.)).left_0().child(crate::ui::fade_in(menu, "branch-menu-in".into()))).with_priority(1));
        }
        Some(holder.into_any_element())
    }

    /// `git switch -c`: a new branch from the current one, off the main
    /// thread. The name prompt stays open with git's message if it fails.
    pub(super) fn create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            self.bench.file_error = Some("Type a name for the branch".into());
            return;
        }
        let dir = Directory::from_view(self);
        self.bench.file_busy = true;
        self.bench.file_error = None;
        cx.spawn(async move |this, cx| {
            let n = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    git(&dir, &["check-ref-format", "--branch", &n]).map_err(|_| format!("“{n}” isn't a valid branch name"))?;
                    git(&dir, &["switch", "-c", &n])
                })
                .await;
            this.update(cx, |this, cx| {
                this.bench.file_busy = false;
                match result {
                    Ok(_) => {
                        this.palette = None;
                        this.show_flash(format!("On new branch {name}"));
                        this.bench.last_poll = None;
                        this.poll_git(cx);
                    }
                    Err(e) => {
                        this.bench.file_error =
                            Some(e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("Couldn't create the branch").to_string())
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn toggle_branch_menu(&mut self, cx: &mut Context<Self>) {
        if self.bench.branch_menu.take().is_some() {
            return;
        }
        let dir = Directory::from_view(self);
        let load = move || git(&dir, &["branch", "--format=%(refname:short)", "--sort=-committerdate"])
            .map(|out| out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect());
        if self.remote_host.is_none() {
            self.bench.branch_menu = Some(load().unwrap_or_default());
            return;
        }
        self.bench.branch_menu = Some(Vec::new());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { load() }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(branches) = &mut this.bench.branch_menu {
                    match result {
                        Ok(list) => *branches = list,
                        Err(error) => { this.bench.branch_menu = None; this.set_notice(error); }
                    }
                    cx.notify();
                }
            });
        }).detach();
    }

    /// `git switch`, off the main thread. Git refuses when uncommitted
    /// changes would be overwritten; its message shows.
    pub(super) fn switch_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let dir = Directory::from_view(self);
        self.show_flash(format!("Switching to {branch}…"));
        cx.spawn(async move |this, cx| {
            let b = branch.clone();
            let result = cx.background_executor().spawn(async move { git(&dir, &["switch", &b]) }).await;
            this.update(cx, |this, cx| {
                this.show_flash(match result {
                    Ok(_) => format!("On {branch}"),
                    Err(e) => e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("Couldn't switch branch").to_string(),
                });
                this.bench.last_poll = None;
                this.bench.tree = None;
                this.invalidate_file_tree();
                this.poll_git(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
