//! Opening, showing, splitting and closing workspaces and panes.

use super::*;

impl Shell {
    /// The window's root. With `restore`, it reopens the workspaces saved
    /// last time and keeps saving them; `workspace` is shown too.
    pub fn new(workspace: PathBuf, restore: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut shell = Shell {
            navigation: Default::default(),
            views: Vec::new(),
            next_id: 0,
            layout: Node::Leaf(0),
            focused: 0,
            zoomed: false,
            dragging: None,
            sidebar_drag: None,
            switcher: false,
            switcher_anchor: None,
            inbox: None,
            attention: 0,
            agent_states: HashMap::new(),
            agent_alert: None,
            alert_serial: 0,
            machine: None,
            machine_menu: false,
            folder_actions: None,
            saved_hosts: Vec::new(),
            remote_projects: load_remote_projects(),
            projects: load_projects(),
            tasks: HashMap::new(),
            external_worktrees: Vec::new(),
            worktree_scan: 0,
            worktree_loading: false,
            external_loading: false,
            branches: HashMap::new(),
            confirm_remove: None,
            working: None,
            error: None,
            notice: None,
            focus: cx.focus_handle(),
            recent: Vec::new(),
            cycler: None,
            persist: restore,
            last_saved: String::new(),
            _saver: Vec::new(),
            _save_loop: None,
            _watch_loop: None,
            storage: Default::default(),
            swipe: Default::default(),
            arrow: None,
            arrow_fades: 0,
            overlay_drawn: false,
            last_snapshot: None,
            pages: Vec::new(),
            retired: Vec::new(),
        };
        cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify()).detach();
        // GX_FRESH=1 starts without the saved workspaces (and doesn't overwrite them).
        let fresh = std::env::var_os("GX_FRESH").is_some();
        let saved = if restore && !fresh { Saved::load() } else { None };
        if restore && !fresh && crate::pty_host::enabled() {
            // Shells from the last launch that won't come back end now.
            let keep: Vec<u64> = saved.iter().flat_map(|s| s.views.iter().flat_map(|v| v.tools.terminal_ids.iter().copied())).collect();
            crate::pty_host::retain(&keep);
        }
        let restored = saved.is_some_and(|saved| shell.restore(saved, window, cx));
        if !restored {
            let id = shell.open_view(workspace.clone(), None, window, cx);
            shell.layout = Node::Leaf(id);
            shell.focused = id;
            shell.recent = vec![id];
        }
        shell.record_navigation(cx);
        // Branch worktrees from the last launch that nothing came back in.
        shell.sweep_worktrees(cx);
        let real_folder = workspace.is_dir() && workspace != Path::new("/");
        if restored {
            // A folder named on the command line opens beside what came back.
            let named = crate::EXPLICIT_WORKSPACE.load(std::sync::atomic::Ordering::Relaxed);
            let open = shell.views.iter().any(|v| v.machine.is_none() && v.path == workspace);
            if named && real_folder && !open {
                shell.activate_path(workspace.clone(), window, cx);
            }
        } else if real_folder {
            shell.remember_project(project_of(&workspace));
        }
        if restore && !fresh {
            shell.start_saving(cx);
        }
        crate::snapshot::watch_pinches();
        // Woken by a pinch; otherwise once a second for the pane snapshots.
        let pinches = crate::snapshot::pinch_signal();
        shell._watch_loop = Some(cx.spawn_in(window, async move |this, cx| loop {
            let _ = gpui::FutureExt::with_timeout(pinches.recv(), std::time::Duration::from_secs(1), cx.background_executor()).await;
            if this.update_in(cx, |this, window, cx| this.watch(window, cx)).is_err() {
                break;
            }
        }));
        // Test hooks, like Gx's: GX_SHOW=switcher opens the switcher;
        // GX_SPLIT=row|column opens a second pane.
        if std::env::var("GX_SHOW").as_deref() == Ok("switcher") {
            shell.switcher = true;
            shell.refresh_tasks(cx);
        }
        if std::env::var("GX_SHOW").as_deref() == Ok("inbox") {
            shell.inbox = Some(Default::default());
        }
        match std::env::var("GX_SPLIT").as_deref() {
            Ok("row") => shell.split(shell.focused, Axis::Row, window, cx),
            Ok("column") => shell.split(shell.focused, Axis::Column, window, cx),
            _ => {}
        }
        shell
    }

    pub(super) fn view(&self, id: u64) -> Option<&View> {
        self.views.iter().find(|v| v.id == id)
    }

    pub(super) fn shown_ids(&self) -> Vec<u64> {
        let mut l = Vec::new();
        self.layout.leaves(&mut l);
        l
    }

    /// A new view of `path`, with its own agent. It isn't in a pane yet.
    pub(super) fn open_view(&mut self, path: PathBuf, machine: Option<crate::remote::Host>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        self.open_saved_view(path, machine, None, window, cx)
    }

    /// A new view, reopening what `saved` had when there is one.
    pub(super) fn open_saved_view(
        &mut self,
        path: PathBuf,
        machine: Option<crate::remote::Host>,
        saved: Option<&SavedView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let chat = saved.map(|s| s.chat.clone());
        let gx = cx.new(|cx| Gx::new_restored(path.clone(), machine.clone(), chat, window, cx));
        if let Some(saved) = saved {
            gx.update(cx, |gx, cx| gx.restore_view(saved, window, cx));
        }
        let mut last_dialog_open = false;
        let subs = vec![
            cx.subscribe_in(&gx, window, move |this, _, ev: &ShellEvent, window, cx| {
                match ev {
                    ShellEvent::Navigate { back } => this.navigate(*back, window, cx),
                    ShellEvent::ToggleSwitcher => {
                        this.switcher_anchor = None;
                        this.set_focus(id, window, cx);
                        this.toggle_switcher(window, cx);
                    }
                    ShellEvent::ToggleSwitcherAt(bounds) => {
                        this.switcher_anchor = Some(*bounds);
                        this.set_focus(id, window, cx);
                        this.toggle_switcher(window, cx);
                    }
                    ShellEvent::ToggleInbox => this.toggle_inbox(window, cx),
                    ShellEvent::CloseInbox if this.inbox.is_some() => this.close_inbox(window, cx),
                    ShellEvent::CloseInbox => {}
                    ShellEvent::ChatFocusChanged => {}
                    ShellEvent::OpenPane(kind) => {
                        if let Some(view) = this.view(id) {
                            view.gx.update(cx, |gx, cx| gx.open_workspace_pane(kind.clone(), window, cx));
                        }
                    }
                    ShellEvent::TogglePane(kind) => {
                        if let Some(view) = this.view(id) {
                            view.gx.update(cx, |gx, cx| gx.toggle_workspace_pane(kind.clone(), window, cx));
                        }
                    }
                    ShellEvent::OpenSearchHit(hit) => {
                        if let Some(view) = this.view(id) {
                            view.gx.update(cx, |gx, cx| gx.open_search_hit_pane(hit.clone(), window, cx));
                        }
                    }
                    ShellEvent::OpenHistoryChat { agent, session, cwd, split } => {
                        this.open_history_chat(id, *split, (agent, session, cwd), window, cx);
                    }
                    ShellEvent::OpenProject(path) => this.open_local_project(id, path.clone(), window, cx),
                    ShellEvent::NewBlankWorkspace => this.new_blank_workspace(id, window, cx),
                    ShellEvent::SelectMachine(host) => {
                        this.set_focus(id, window, cx);
                        this.switcher = true;
                        this.saved_hosts = crate::remote::load_hosts().unwrap_or_default();
                        this.select_machine(Some(host.clone()), window, cx);
                    }
                    ShellEvent::OpenRemoteFolder(host, path) => {
                        this.set_focus(id, window, cx);
                        this.activate_remote(host.clone(), path.clone(), window, cx);
                    }
                    ShellEvent::CycleWorkspace { back } => this.cycle(*back, window, cx),
                    ShellEvent::OpenCards => {
                        this.set_focus(id, window, cx);
                        this.open_cards(window, cx);
                    }
                    ShellEvent::Split(axis) => this.split(id, *axis, window, cx),
                    ShellEvent::ToggleZoom => {
                        this.set_focus(id, window, cx);
                        this.zoomed = !this.zoomed;
                    }
                    ShellEvent::ClosePane => this.close_pane(id, window, cx),
                    ShellEvent::FolderChanged(path) => {
                        if let Some(v) = this.views.iter_mut().find(|v| v.id == id) {
                            v.path = path.clone();
                        }
                        this.refresh_tasks(cx);
                        this.set_focus(id, window, cx);
                        this.sweep_worktrees(cx);
                    }
                    ShellEvent::LeftFolder => this.sweep_worktrees(cx),
                    ShellEvent::PinsChanged => {}
                    ShellEvent::TopbarIconsChanged => this.redraw_chats(cx),
                    ShellEvent::TextSizeChanged(zoom) => {
                        crate::theme::set_zoom(*zoom);
                        for chat in this.chats(cx) {
                            chat.update(cx, |chat, cx| {
                                chat.zoom = *zoom;
                                cx.notify();
                            });
                        }
                    }
                    ShellEvent::ThemeChanged(appearance, palette) => {
                        for chat in this.chats(cx) {
                            chat.update(cx, |chat, cx| {
                                if chat.appearance != *appearance || chat.custom_theme != *palette {
                                    chat.appearance = *appearance;
                                    chat.custom_theme = *palette;
                                    cx.notify();
                                }
                                chat.theme_sent = (*appearance, *palette);
                            });
                        }
                    }
                    ShellEvent::OpenStorage => {
                        this.set_focus(id, window, cx);
                        this.open_storage(window, cx);
                    }
                }
                cx.notify();
            }),
            // Redraw the switcher's busy dots and the inbox while they're
            // open, and the inbox badge when what wants you changes.
            cx.observe(&gx, move |this, _, cx| {
                if this.focused == id { this.record_navigation(cx); }
                this.check_agent_alerts(cx);
                let attention = this.attention_count(cx);
                let dialog_open = this.view(id).is_some_and(|view| {
                    let gx = view.gx.read(cx);
                    gx.settings || gx.split_chats.iter().any(|(id, pane)| pane.read(cx).settings
                        && (gx.chat_tree.contains(*id) || gx.floating_chats.iter().any(|f| f.id == *id && !f.minimized)))
                });
                let dialog_changed = dialog_open != last_dialog_open;
                last_dialog_open = dialog_open;
                if this.switcher || this.inbox.is_some() || attention != this.attention
                    || dialog_changed {
                    this.attention = attention;
                    cx.notify();
                }
            }),
        ];
        self.views.push(View { id, path, machine, gx, _subs: subs, snapshot: None });
        id
    }

    pub(super) fn set_focus(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = id;
        self.recent.retain(|x| *x != id);
        self.recent.insert(0, id);
        if let Some(v) = self.view(id) {
            window.focus(&v.gx.read(cx).focus);
            if v.machine.is_none() {
                save_workspace(&v.path);
            }
        }
        self.record_navigation(cx);
        cx.notify();
    }

    /// Show view `id` in the focused pane (or focus the pane showing it).
    pub(super) fn show(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        // The pane's last look, for its card, before it's swapped out.
        self.snap_panes(window, cx);
        if !self.layout.contains(id) {
            let old = self.focused;
            self.layout.replace(old, id);
            self.hide(old, cx);
            self.zoomed = self.zoomed && self.shown_ids().len() > 1;
        }
        self.switcher = false;
        self.confirm_remove = None;
        self.set_focus(id, window, cx);
    }

    /// Stop drawing a view that left the layout; it keeps working.
    pub(super) fn hide(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(v) = self.view(id) {
            v.gx.update(cx, |gx, cx| {
                gx.hide_chat_view();
                for (_, chat) in &gx.split_chats {
                    chat.update(cx, |chat, _| chat.hide_chat_view());
                }
            });
        }
    }

    pub(super) fn open_local_project(&mut self, from: u64, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Reuse the initial chooser, but don't replace any open conversation.
        let empty = self.view(from).is_some_and(|v| v.machine.is_none() && matches!(v.gx.read(cx).conv.status, Status::NeedsFolder));
        if empty && path.is_dir() && path != Path::new("/") {
            let path = path.canonicalize().unwrap_or(path);
            if let Some(view) = self.views.iter_mut().find(|v| v.id == from) {
                view.gx.update(cx, |gx, cx| {
                    gx.open_workspace(path.clone());
                    cx.notify();
                });
                view.path = path.clone();
            }
            self.remember_project(project_of(&path));
            self.show(from, window, cx);
        } else {
            self.set_focus(from, window, cx);
            self.activate_path(path, window, cx);
        }
    }

    pub(super) fn new_blank_workspace(&mut self, from: u64, window: &mut Window, cx: &mut Context<Self>) {
        match crate::blank_workspace::create() {
            Ok(path) => {
                self.error = None;
                self.open_local_project(from, path, window, cx);
            }
            Err(e) => {
                let message = format!("Couldn't start a blank workspace: {e}");
                self.error = Some(message.clone());
                if let Some(view) = self.view(from) {
                    view.gx.update(cx, |gx, cx| {
                        gx.show_flash(message);
                        cx.notify();
                    });
                }
                cx.notify();
            }
        }
    }

    pub(super) fn activate_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.canonicalize().unwrap_or(path);
        if project_of(&path) == path {
            self.remember_project(path.clone());
        }
        let shown = self.shown_ids();
        // A pane already showing it; else a view of it that's out of sight
        // (a busy one first, so a working agent isn't lost); else a new one.
        let existing = self
            .views
            .iter()
            .filter(|v| v.path == path && v.machine.is_none())
            .max_by_key(|v| (shown.contains(&v.id), v.gx.read(cx).has_busy_chat(cx)))
            .map(|v| v.id);
        let id = existing.unwrap_or_else(|| self.open_view(path, None, window, cx));
        self.show(id, window, cx);
    }

    pub(super) fn split(&mut self, at: u64, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, machine)) = self.view(at).map(|v| (v.path.clone(), v.machine.clone())) else { return };
        let id = self.open_view(path, machine, window, cx);
        self.layout.split(at, axis, id);
        self.zoomed = false;
        self.set_focus(id, window, cx);
    }

    /// Remove, off the main thread, the branch worktrees that no pane in
    /// this window is in and that hold no work.
    pub(super) fn sweep_worktrees(&self, cx: &mut Context<Self>) {
        let mut in_use = Vec::new();
        for v in self.views.iter().filter(|v| v.machine.is_none()) {
            let g = v.gx.read(cx);
            in_use.push(g.workspace.clone());
            in_use.extend(g.split_chats.iter().map(|(_, c)| c.read(cx).workspace.clone()));
        }
        let in_use: Vec<PathBuf> = in_use.into_iter().map(|p| p.canonicalize().unwrap_or(p)).collect();
        cx.background_executor().spawn(async move { sweep_branch_worktrees(&in_use) }).detach();
    }

    pub(super) fn close_pane(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown_ids().len() < 2 {
            return;
        }
        let Some(layout) = self.layout.clone().remove(id) else { return };
        self.layout = layout;
        self.zoomed = false;
        self.hide(id, cx);
        // A spare idle conversation goes; one that's working, or the only
        // view of its folder, stays reachable from the switcher.
        let (path, machine, busy) = match self.view(id) {
            Some(v) => {
                let view = v.gx.read(cx);
                (v.path.clone(), v.machine.clone(), view.has_busy_chat(cx) || view.has_unsettled_file_edits()
                    || view.split_chats.iter().any(|(_, pane)| pane.read(cx).has_unsettled_file_edits()))
            }
            None => return,
        };
        if !busy && self.views.iter().filter(|v| v.path == path && same_machine(v.machine.as_ref(), machine.as_ref())).count() > 1 {
            self.views.retain(|v| v.id != id);
            self.sweep_worktrees(cx);
        }
        if self.focused == id {
            let next = self.shown_ids()[0];
            self.set_focus(next, window, cx);
        }
    }

    /// Another workspace (a whole gx: its chats and tools) in `path`, even
    /// if one is already open there.
    pub(super) fn new_workspace(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.open_view(path.canonicalize().unwrap_or(path), None, window, cx);
        self.show(id, window, cx);
    }

    /// Close a workspace; its agents stop. The last one stays.
    pub(super) fn close_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.views.len() < 2 {
            return;
        }
        if let Some(view) = self.view(id).map(|view| view.gx.clone())
            && !view.update(cx, |view, cx| {
                let ready = view.save_workspace_panes(cx);
                cx.notify();
                ready
            })
        {
            self.error = Some("Finish saving the workspace’s open files before closing it.".into());
            cx.notify();
            return;
        }
        self.hide(id, cx);
        if self.layout.contains(id) {
            if let Some(layout) = self.layout.clone().remove(id) {
                self.layout = layout;
                self.zoomed = self.zoomed && self.shown_ids().len() > 1;
            } else if let Some(other) = self.views.iter().rev().find(|v| v.id != id) {
                self.layout = Node::Leaf(other.id);
            }
            if self.focused == id {
                self.set_focus(self.shown_ids()[0], window, cx);
            }
        }
        self.views.retain(|v| v.id != id);
        cx.notify();
    }

    pub(super) fn remember_project(&mut self, path: PathBuf) {
        self.projects = load_projects();
        self.projects.retain(|p| *p != path);
        self.projects.insert(0, path);
        self.projects.truncate(MAX_PROJECTS);
        save_state("projects", &serde_json::to_string(&self.projects).unwrap_or_default());
    }

    pub(super) fn forget_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(machine) = &self.machine {
            self.remote_projects = load_remote_projects();
            if let Some(folders) = self.remote_projects.get_mut(&machine.target()) {
                folders.retain(|folder| folder != path);
            }
            save_state("remote-projects", &serde_json::to_string(&self.remote_projects).unwrap_or_default());
        } else {
            self.projects = load_projects();
            self.projects.retain(|project| project != path);
            save_state("projects", &serde_json::to_string(&self.projects).unwrap_or_default());
            self.branches.remove(path);
            self.tasks.remove(path);
        }
        self.folder_actions = None;
        self.confirm_remove = None;
        cx.notify();
    }

    pub(super) fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher {
            self.close_switcher(window, cx);
            return;
        }
        self.switcher = true;
        self.inbox = None;
        self.projects = load_projects();
        self.remote_projects = load_remote_projects();
        self.folder_actions = None;
        self.machine = self.view(self.focused).and_then(|view| view.machine.clone());
        self.machine_menu = false;
        self.saved_hosts = crate::remote::load_hosts().unwrap_or_default();
        self.confirm_remove = None;
        self.error = None;
        self.notice = None;
        if self.machine.is_none() {
            self.refresh_tasks(cx);
        }
        window.focus(&self.focus);
        cx.notify();
    }
}
