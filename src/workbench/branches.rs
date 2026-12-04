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
            .when(b.linked_worktree == Some(true), |d| {
                d.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgba(0xffffff1f))
                        .text_size(px(10.5))
                        .text_color(rgb(FAINT))
                        .child("worktree"),
                )
            })
            .child(div().text_size(px(9.)).text_color(rgb(FAINT)).child("⌄"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_branch_menu(false, cx);
                cx.notify();
            }));
        let holder = div().relative().child(button);
        Some(holder.children(self.render_branch_menu(false, cx)).into_any_element())
    }

    /// The branch menu, below whichever button opened it: the one by the
    /// prompt, or the one in the Changes tab (`in_panel`).
    pub(super) fn render_branch_menu(&self, in_panel: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = &self.bench;
        let current = b.status.branch.clone();
        if let Some(branches) = b.branch_menu.as_ref().filter(|_| b.branch_menu_in_panel == in_panel) {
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
                            this.new_worktree(cx);
                            cx.notify();
                        })),
                );
            }
            list = list.child(div().mx_2().my_1().h(px(1.)).bg(rgba(0x0000000d)));
            for (i, item) in branches.iter().enumerate() {
                let on = item.name == current;
                let target = item.name.clone();
                let elsewhere = item.elsewhere.clone();
                // Where the branch is already open: picking it moves this pane there.
                let mark = if on {
                    div().text_color(rgb(ACCENT)).child("✓")
                } else if let Some(folder) = &item.elsewhere {
                    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    div().flex_none().max_w(px(110.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(rgb(FAINT)).child(name)
                } else {
                    div()
                };
                list = list.child(
                    crate::ui::menu_row(ElementId::NamedInteger("branch".into(), i as u64), false)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(INK)).child(item.name.clone()))
                        .child(mark)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.bench.branch_menu = None;
                            if target != this.bench.status.branch {
                                if this.busy() && this.remote_host.is_none() {
                                    let branch = target.clone();
                                    let path = elsewhere.clone();
                                    if !this.on_host(cx, |host, cx| {
                                        host.open_branch_in_new_chat(branch, path, window, cx);
                                    }) {
                                        this.open_branch_in_new_chat(target.clone(), elsewhere.clone(), window, cx);
                                    }
                                } else {
                                    this.pick_branch(target.clone(), elsewhere.clone(), cx);
                                }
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
            let top = if in_panel { 28. } else { 22. };
            return Some(gpui::deferred(div().absolute().top(px(top)).left_0().child(crate::ui::fade_in(menu, "branch-menu-in".into()))).with_priority(1).into_any_element());
        }
        None
    }

    /// `git switch -c`: a new branch from the current one, off the main
    /// thread. The name prompt stays open with git's message if it fails.
    pub(super) fn create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            self.bench.file_error = Some("Type a name for the branch".into());
            return;
        }
        // Other panes share this folder: give the new branch a worktree of
        // its own, so they stay on theirs.
        let shared = self.checkout_shared(cx);
        if shared && self.busy() {
            self.bench.file_error = Some(self.wait_message());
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
                    if shared {
                        let here = dir.path.clone();
                        return crate::shell::branch_worktree(&crate::shell::project_of(&here), &here, &n, true).map(Some);
                    }
                    git(&dir, &["check-ref-format", "--branch", &n]).map_err(|_| format!("“{n}” isn't a valid branch name"))?;
                    git(&dir, &["switch", "-c", &n]).map(|_| None)
                })
                .await;
            this.update(cx, |this, cx| {
                this.bench.file_busy = false;
                match result {
                    Ok(Some(path)) => {
                        this.palette = None;
                        this.move_to_checkout(path, format!("On new branch {name}, in its own worktree"), cx);
                    }
                    Ok(None) => {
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

    pub(super) fn toggle_branch_menu(&mut self, in_panel: bool, cx: &mut Context<Self>) {
        let was = self.bench.branch_menu_in_panel;
        self.bench.branch_menu_in_panel = in_panel;
        // The other button's menu closes; this one's opens.
        if self.bench.branch_menu.take().is_some() && was == in_panel {
            return;
        }
        let dir = Directory::from_view(self);
        let load = move || -> Result<Vec<BranchItem>, String> {
            let names = git(&dir, &["branch", "--format=%(refname:short)", "--sort=-committerdate"])?;
            // Worktrees are local: a remote folder only has its own checkout.
            let open = if dir.host.is_none() { crate::shell::checkouts(&dir.path) } else { Vec::new() };
            let here = dir.path.canonicalize().unwrap_or_else(|_| dir.path.clone());
            Ok(names
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|name| BranchItem {
                    name: name.to_string(),
                    elsewhere: open
                        .iter()
                        .find(|(path, b)| b.as_deref() == Some(name) && *path != here)
                        .map(|(path, _)| path.clone()),
                })
                .collect())
        };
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

    /// Another chat pane in this window works in the same folder, so
    /// switching its branch there would switch theirs too.
    pub(crate) fn checkout_shared(&self, cx: &Context<Self>) -> bool {
        if self.remote_host.is_some() {
            return false;
        }
        let me = cx.entity_id();
        let same = |g: &gpui::Entity<Gx>| g.entity_id() != me && g.read(cx).workspace == self.workspace;
        match self.host.as_ref().and_then(|h| h.upgrade()) {
            Some(host) => same(&host) || host.read(cx).split_chats.iter().any(|(_, g)| same(g)),
            None => self.split_chats.iter().any(|(_, g)| same(g)),
        }
    }

    /// Put this pane on `branch` without moving the others: to the folder
    /// it's already open in, or a new worktree of it when this folder is
    /// shared. Only a pane alone in its folder switches the folder itself.
    fn pick_branch(&mut self, branch: String, elsewhere: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(path) = elsewhere {
            let folder = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.move_to_checkout(path, format!("On {branch}, in {folder}"), cx);
        } else if self.checkout_shared(cx) {
            self.open_branch_worktree(branch, cx);
        } else {
            self.switch_branch(branch, cx);
        }
    }

    /// Keep a running conversation in place and open the selected branch in
    /// another pane, using an existing or newly created worktree.
    fn open_branch_in_new_chat(&mut self, branch: String, elsewhere: Option<PathBuf>, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let id = self.add_chat(None, window, cx);
        self.chat_tree.split(self.chat_focus, crate::shell::Axis::Row, id);
        self.show_chat(id, window, cx);
        if let Some((_, chat)) = self.split_chats.iter().find(|(chat_id, _)| *chat_id == id) {
            chat.update(cx, |chat, cx| {
                if let Some(path) = elsewhere {
                    let folder = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    chat.move_to_checkout(path, format!("On {branch}, in {folder}"), cx);
                } else {
                    chat.open_branch_worktree(branch, cx);
                }
            });
        }
    }

    /// A worktree on the existing `branch`, for this pane alone.
    fn open_branch_worktree(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        self.show_flash(format!("Opening {branch} in its own worktree…"));
        let here = self.workspace.clone();
        let b = branch.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::shell::branch_worktree(&crate::shell::project_of(&here), &here, &b, false) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(path) => this.move_to_checkout(path, format!("On {branch}, in its own worktree"), cx),
                    Err(e) => this.show_flash(e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("Couldn't open the branch").to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A new worktree on a new branch from this pane's, for this pane alone.
    fn new_worktree(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        self.show_flash("Creating a worktree…");
        let here = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::shell::create_worktree(&crate::shell::project_of(&here), &here) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(path) => this.move_to_checkout(path, "In a new worktree. Apply it from the switcher when it's done.".to_string(), cx),
                    Err(e) => this.show_flash(format!("Couldn't create a worktree: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Move this pane, and only this pane, to another checkout. Its agent
    /// starts over there: a conversation can't change folders midway.
    pub(crate) fn move_to_checkout(&mut self, path: PathBuf, note: String, cx: &mut Context<Self>) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let had_chat = !self.conv.turns.is_empty();
        self.open_workspace(path);
        cx.emit(if self.chat_only {
            crate::shell::ShellEvent::LeftFolder
        } else {
            crate::shell::ShellEvent::FolderChanged(self.workspace.clone())
        });
        self.show_flash(if had_chat { format!("{note}. A new chat; the earlier one is in History.") } else { note });
        self.poll_git(cx);
        cx.notify();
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
