//! Projects and parallel tasks.
//!
//! The window's root view. It holds a `Gx` per open conversation, each with
//! its own agent, folder, terminals and Run targets; those in a pane are
//! drawn, and the rest keep working out of sight.
//!
//! A task is a git worktree of a project on its own `gx/…` branch, under
//! ~/.gx/worktrees, so several agents can change the same project at once
//! without stepping on each other. When a task is done, Merge brings its
//! branch into the project's checkout; Remove deletes the worktree.
//!
//! The switcher opens from the title at the top of the window. Panes split
//! the window (side by side or stacked, any number deep) so several
//! conversations, each with its own terminals and browser, show at once;
//! the switcher fills whichever pane has the keyboard.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    div, prelude::*, px as gpx, AnyElement, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseMoveEvent, SharedString, Subscription, Window,
};

use crate::{
    load_state, menu_row, save_state, save_workspace,
    theme::{px, rgb, rgba},
    Gx, Status, ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED,
};

/// What a `Gx` asks of the window around it.
pub enum ShellEvent {
    ToggleSwitcher,
    OpenProject(PathBuf),
    SelectMachine(crate::remote::Host),
    OpenRemoteFolder(crate::remote::Host, PathBuf),
    /// Split this pane, opening a new conversation in the same folder.
    Split(Axis),
    /// Fill the window with this pane, or put the layout back.
    ToggleZoom,
    ClosePane,
}

impl EventEmitter<ShellEvent> for Gx {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    /// Side by side.
    Row,
    /// One above the other.
    Column,
}

struct View {
    id: u64,
    path: PathBuf,
    machine: Option<crate::remote::Host>,
    gx: Entity<Gx>,
    _subs: Vec<Subscription>,
}

#[derive(Clone)]
struct Worktree {
    path: PathBuf,
    branch: String,
}

/// The window's panes: a binary tree of splits whose leaves are views.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Leaf(u64),
    Split { axis: Axis, ratio: f32, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A divider between two panes, for drawing and dragging.
pub(crate) struct Divider {
    /// Which split: the turns from the root (false = first child).
    pub path: Vec<bool>,
    pub axis: Axis,
    /// The area the split divides.
    pub area: Rect,
    /// Where the divider line sits.
    pub line: Rect,
}

impl Node {
    pub(crate) fn leaves(&self, out: &mut Vec<u64>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub(crate) fn contains(&self, id: u64) -> bool {
        let mut l = Vec::new();
        self.leaves(&mut l);
        l.contains(&id)
    }

    pub(crate) fn replace(&mut self, old: u64, new: u64) {
        match self {
            Node::Leaf(id) if *id == old => *id = new,
            Node::Leaf(_) => {}
            Node::Split { a, b, .. } => {
                a.replace(old, new);
                b.replace(old, new);
            }
        }
    }

    pub(crate) fn split(&mut self, at: u64, axis: Axis, new: u64) {
        match self {
            Node::Leaf(id) if *id == at => {
                *self = Node::Split { axis, ratio: 0.5, a: Box::new(Node::Leaf(at)), b: Box::new(Node::Leaf(new)) };
            }
            Node::Leaf(_) => {}
            Node::Split { a, b, .. } => {
                a.split(at, axis, new);
                b.split(at, axis, new);
            }
        }
    }

    /// The tree without leaf `id`; its sibling takes the split's place.
    pub(crate) fn remove(self, id: u64) -> Option<Node> {
        match self {
            Node::Leaf(x) if x == id => None,
            Node::Leaf(_) => Some(self),
            Node::Split { axis, ratio, a, b } => match (a.remove(id), b.remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    pub(crate) fn set_ratio(&mut self, path: &[bool], r: f32) {
        if let Node::Split { ratio, a, b, .. } = self {
            match path.split_first() {
                None => *ratio = r.clamp(0.15, 0.85),
                Some((false, rest)) => a.set_ratio(rest, r),
                Some((true, rest)) => b.set_ratio(rest, r),
            }
        }
    }

    pub(crate) fn layout(&self, area: Rect, path: &mut Vec<bool>, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => panes.push((*id, area)),
            Node::Split { axis, ratio, a, b } => {
                let (ra, rb, line) = match axis {
                    Axis::Row => {
                        let wa = (area.w * ratio).round();
                        (
                            Rect { w: wa, ..area },
                            Rect { x: area.x + wa + GAP, w: area.w - wa - GAP, ..area },
                            Rect { x: area.x + wa, w: GAP, ..area },
                        )
                    }
                    Axis::Column => {
                        let ha = (area.h * ratio).round();
                        (
                            Rect { h: ha, ..area },
                            Rect { y: area.y + ha + GAP, h: area.h - ha - GAP, ..area },
                            Rect { y: area.y + ha, h: GAP, ..area },
                        )
                    }
                };
                dividers.push(Divider { path: path.clone(), axis: *axis, area, line });
                path.push(false);
                a.layout(ra, path, panes, dividers);
                path.pop();
                path.push(true);
                b.layout(rb, path, panes, dividers);
                path.pop();
            }
        }
    }
}

/// Width of the line between panes.
const GAP: f32 = 1.;

pub struct Shell {
    views: Vec<View>,
    next_id: u64,
    layout: Node,
    /// The pane the keyboard and the switcher act on.
    focused: u64,
    /// The focused pane fills the window.
    zoomed: bool,
    /// A divider being dragged.
    dragging: Option<(Vec<bool>, Axis, Rect)>,
    switcher: bool,
    machine: Option<crate::remote::Host>,
    machine_menu: bool,
    saved_hosts: Vec<crate::remote::Host>,
    remote_projects: HashMap<String, Vec<PathBuf>>,
    /// Projects opened before, most recent first; kept in ~/.gx/projects.
    projects: Vec<PathBuf>,
    /// Each git project's task worktrees, read when the switcher opens.
    tasks: HashMap<PathBuf, Vec<Worktree>>,
    /// Each git project's current branch.
    branches: HashMap<PathBuf, String>,
    /// A task whose Remove was clicked once and waits for the second click.
    confirm_remove: Option<PathBuf>,
    /// A git operation in progress, shown in the switcher.
    working: Option<String>,
    error: Option<String>,
    /// Holds the keyboard while the switcher is open, so Escape closes it
    /// rather than reaching the conversation behind (where it would stop
    /// the agent).
    focus: FocusHandle,
}

const MAX_PROJECTS: usize = 12;
const LOCAL_MACHINE: &str = if cfg!(target_os = "macos") { "This Mac" } else { "This computer" };

impl Shell {
    pub fn new(workspace: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let projects: Vec<PathBuf> = load_state("projects")
            .and_then(|s| serde_json::from_str::<Vec<PathBuf>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        let mut shell = Shell {
            views: Vec::new(),
            next_id: 0,
            layout: Node::Leaf(0),
            focused: 0,
            zoomed: false,
            dragging: None,
            switcher: false,
            machine: None,
            machine_menu: false,
            saved_hosts: Vec::new(),
            remote_projects: load_state("remote-projects")
                .and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default(),
            projects,
            tasks: HashMap::new(),
            branches: HashMap::new(),
            confirm_remove: None,
            working: None,
            error: None,
            focus: cx.focus_handle(),
        };
        let id = shell.open_view(workspace.clone(), None, window, cx);
        shell.layout = Node::Leaf(id);
        shell.focused = id;
        if workspace.is_dir() && workspace != Path::new("/") {
            shell.remember_project(&workspace);
        }
        // Test hooks, like Gx's: GX_SHOW=switcher opens the switcher;
        // GX_SPLIT=row|column opens a second pane.
        if std::env::var("GX_SHOW").as_deref() == Ok("switcher") {
            shell.switcher = true;
            shell.refresh_tasks();
        }
        match std::env::var("GX_SPLIT").as_deref() {
            Ok("row") => shell.split(id, Axis::Row, window, cx),
            Ok("column") => shell.split(id, Axis::Column, window, cx),
            _ => {}
        }
        shell
    }

    fn view(&self, id: u64) -> Option<&View> {
        self.views.iter().find(|v| v.id == id)
    }

    fn shown_ids(&self) -> Vec<u64> {
        let mut l = Vec::new();
        self.layout.leaves(&mut l);
        l
    }

    /// A new view of `path`, with its own agent. It isn't in a pane yet.
    fn open_view(&mut self, path: PathBuf, machine: Option<crate::remote::Host>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let gx = cx.new(|cx| Gx::new(path.clone(), machine.clone(), window, cx));
        let subs = vec![
            cx.subscribe_in(&gx, window, move |this, gx, ev: &ShellEvent, window, cx| {
                match ev {
                    ShellEvent::ToggleSwitcher => {
                        this.set_focus(id, window, cx);
                        this.toggle_switcher(window, cx);
                    }
                    ShellEvent::OpenProject(path) => {
                        // A pane still asking for a folder just takes it.
                        let empty = matches!(gx.read(cx).status, Status::NeedsFolder);
                        if empty {
                            let path = path.canonicalize().unwrap_or(path.clone());
                            gx.update(cx, |gx, cx| {
                                gx.open_workspace(path.clone());
                                gx.place = place_label(&path);
                                cx.notify();
                            });
                            if let Some(v) = this.views.iter_mut().find(|v| v.id == id) {
                                v.path = path.clone();
                            }
                            this.remember_project(&path);
                        } else {
                            this.set_focus(id, window, cx);
                            this.activate_path(path.clone(), window, cx);
                        }
                    }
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
                    ShellEvent::Split(axis) => this.split(id, *axis, window, cx),
                    ShellEvent::ToggleZoom => {
                        this.set_focus(id, window, cx);
                        this.zoomed = !this.zoomed;
                    }
                    ShellEvent::ClosePane => this.close_pane(id, window, cx),
                }
                cx.notify();
            }),
            // Redraw the switcher's busy dots while it's open.
            cx.observe(&gx, |this, _, cx| {
                if this.switcher {
                    cx.notify();
                }
            }),
        ];
        self.views.push(View { id, path, machine, gx, _subs: subs });
        id
    }

    fn set_focus(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = id;
        if let Some(v) = self.view(id) {
            window.focus(&v.gx.read(cx).focus);
            if v.machine.is_none() {
                save_workspace(&v.path);
            }
        }
        cx.notify();
    }

    /// Show view `id` in the focused pane (or focus the pane showing it).
    fn show(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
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
    fn hide(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(v) = self.view(id) {
            v.gx.update(cx, |gx, _| {
                gx.shown = false;
                gx.browser.hide();
                gx.browser.release_focus();
            });
        }
    }

    fn activate_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.canonicalize().unwrap_or(path);
        if project_of(&path) == path {
            self.remember_project(&path);
        }
        let shown = self.shown_ids();
        // A pane already showing it; else a view of it that's out of sight
        // (a busy one first, so a working agent isn't lost); else a new one.
        let existing = self
            .views
            .iter()
            .filter(|v| v.path == path && v.machine.is_none())
            .max_by_key(|v| (shown.contains(&v.id), v.gx.read(cx).busy()))
            .map(|v| v.id);
        let id = existing.unwrap_or_else(|| self.open_view(path, None, window, cx));
        self.show(id, window, cx);
    }

    fn split(&mut self, at: u64, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, machine)) = self.view(at).map(|v| (v.path.clone(), v.machine.clone())) else { return };
        let id = self.open_view(path, machine, window, cx);
        self.layout.split(at, axis, id);
        self.zoomed = false;
        self.set_focus(id, window, cx);
    }

    fn close_pane(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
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
            Some(v) => (v.path.clone(), v.machine.clone(), v.gx.read(cx).busy()),
            None => return,
        };
        if !busy && self.views.iter().filter(|v| v.path == path && same_machine(v.machine.as_ref(), machine.as_ref())).count() > 1 {
            self.views.retain(|v| v.id != id);
        }
        if self.focused == id {
            let next = self.shown_ids()[0];
            self.set_focus(next, window, cx);
        }
    }

    /// Another workspace (a whole gx: its chats and tools) in `path`, even
    /// if one is already open there.
    fn new_workspace(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.open_view(path.canonicalize().unwrap_or(path), None, window, cx);
        self.show(id, window, cx);
    }

    /// Close a workspace; its agents stop. The last one stays.
    fn close_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.views.len() < 2 {
            return;
        }
        self.hide(id, cx);
        if self.layout.contains(id) {
            if let Some(other) = self.views.iter().rev().find(|v| v.id != id).map(|v| v.id) {
                self.layout.replace(id, other);
                if self.focused == id {
                    self.set_focus(other, window, cx);
                }
            }
        }
        self.views.retain(|v| v.id != id);
        cx.notify();
    }

    fn remember_project(&mut self, path: &Path) {
        let path = project_of(path);
        self.projects.retain(|p| *p != path);
        self.projects.insert(0, path);
        self.projects.truncate(MAX_PROJECTS);
        save_state("projects", &serde_json::to_string(&self.projects).unwrap_or_default());
    }

    fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher {
            self.close_switcher(window, cx);
            return;
        }
        self.switcher = true;
        self.machine = self.view(self.focused).and_then(|view| view.machine.clone());
        self.machine_menu = false;
        self.saved_hosts = crate::remote::load_hosts().unwrap_or_default();
        self.confirm_remove = None;
        self.error = None;
        if self.machine.is_none() {
            self.refresh_tasks();
        }
        window.focus(&self.focus);
        cx.notify();
    }

    fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = false;
        if let Some(v) = self.view(self.focused) {
            window.focus(&v.gx.read(cx).focus);
        }
        cx.notify();
    }

    /// Read each project's worktrees and branch from git.
    fn refresh_tasks(&mut self) {
        self.tasks.clear();
        self.branches.clear();
        for p in &self.projects {
            if let Ok(branch) = git(p, &["rev-parse", "--abbrev-ref", "HEAD"]) {
                self.branches.insert(p.clone(), branch.trim().to_string());
                self.tasks.insert(p.clone(), list_worktrees(p));
            }
        }
    }

    fn new_task(&mut self, project: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.working = Some("Creating a worktree…".into());
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { create_worktree(&project) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                match result {
                    Ok(path) => {
                        this.refresh_tasks();
                        this.activate_path(path, window, cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Commit what the task changed and merge its branch into the project.
    fn merge_task(&mut self, project: PathBuf, wt: Worktree, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let title = self
            .views
            .iter()
            .filter(|v| v.machine.is_none() && v.path == wt.path)
            .find_map(|v| v.gx.read(cx).title.clone())
            .unwrap_or_else(|| wt.branch.clone());
        if self.views.iter().any(|v| v.machine.is_none() && v.path == wt.path && v.gx.read(cx).busy()) {
            self.error = Some("That task's agent is still working. Merge once it's done.".into());
            cx.notify();
            return;
        }
        self.working = Some(format!("Merging {}…", wt.branch));
        self.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { merge_worktree(&project, &wt, &title) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.working = None;
                match result {
                    Ok(msg) => this.error = Some(msg),
                    Err(e) => this.error = Some(e),
                }
                this.refresh_tasks();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_task(&mut self, project: PathBuf, wt: Worktree, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_remove.as_ref() != Some(&wt.path) {
            self.confirm_remove = Some(wt.path.clone());
            cx.notify();
            return;
        }
        self.confirm_remove = None;
        // Close its views first, so their agents and terminals stop. A pane
        // showing it shows the project instead.
        let gone: Vec<u64> = self.views.iter().filter(|v| v.machine.is_none() && v.path == wt.path).map(|v| v.id).collect();
        if !gone.is_empty() {
            let fallback = self
                .views
                .iter()
                .find(|v| v.machine.is_none() && v.path == project && !self.layout.contains(v.id))
                .map(|v| v.id)
                .unwrap_or_else(|| self.open_view(project.clone(), None, window, cx));
            let mut used_fallback = false;
            for id in &gone {
                if self.layout.contains(*id) {
                    if used_fallback {
                        if let Some(l) = self.layout.clone().remove(*id) {
                            self.layout = l;
                        }
                    } else {
                        self.layout.replace(*id, fallback);
                        used_fallback = true;
                    }
                }
                self.hide(*id, cx);
            }
            self.views.retain(|v| !gone.contains(&v.id));
            if gone.contains(&self.focused) {
                self.focused = self.shown_ids()[0];
            }
            self.switcher = true;
            window.focus(&self.focus);
        }
        self.working = Some(format!("Removing {}…", wt.branch));
        cx.notify();
        let task = cx.background_executor().spawn(async move { remove_worktree(&project, &wt) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.working = None;
                if let Err(e) = result {
                    this.error = Some(e);
                }
                this.refresh_tasks();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    this.update_in(cx, |this, window, cx| this.activate_path(path, window, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn activate_remote(&mut self, host: crate::remote::Host, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let projects = self.remote_projects.entry(host.target()).or_default();
        projects.retain(|saved| *saved != path);
        projects.insert(0, path.clone());
        projects.truncate(MAX_PROJECTS);
        if let Ok(text) = serde_json::to_string(&self.remote_projects) {
            save_state("remote-projects", &text);
        }
        let existing = self.views.iter().rev()
            .find(|view| view.path == path && same_machine(view.machine.as_ref(), Some(&host)))
            .map(|view| view.id);
        let id = existing.unwrap_or_else(|| self.open_view(path, Some(host), window, cx));
        self.show(id, window, cx);
    }

    fn choose_remote_folder(&mut self, host: crate::remote::Host, window: &mut Window, cx: &mut Context<Self>) {
        self.close_switcher(window, cx);
        if let Some(view) = self.view(self.focused) {
            view.gx.update(cx, |gx, cx| {
                gx.open_remote_folder_input(host);
                cx.notify();
            });
        }
    }

    fn select_machine(&mut self, host: Option<crate::remote::Host>, window: &mut Window, cx: &mut Context<Self>) {
        if host.is_none() && self.machine.is_some() {
            self.refresh_tasks();
        }
        self.machine = host.clone();
        self.machine_menu = false;
        if let Some(host) = host.filter(|host| {
            !self.remote_projects.contains_key(&host.target())
                && !self.views.iter().any(|view| same_machine(view.machine.as_ref(), Some(host)))
        }) {
            self.choose_remote_folder(host, window, cx);
        } else {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    fn render_machine_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.machine.as_ref().map(|host| host.target()).unwrap_or_else(|| LOCAL_MACHINE.into());
        let mut header = div().flex().flex_col().pb_1p5().mb_1().border_b_1().border_color(rgba(0x0000000d))
            .child(menu_row("machine-picker".into(), false).flex().items_center().justify_between()
                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child("Machine"))
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("{choice}  ⌄")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.machine_menu = !this.machine_menu;
                    cx.notify();
                })));
        if self.machine_menu {
            let mut hosts = self.saved_hosts.clone();
            for view in &self.views {
                if let Some(host) = &view.machine {
                    if !hosts.iter().any(|other| same_machine(Some(other), Some(host))) {
                        hosts.push(host.clone());
                    }
                }
            }
            for (index, host) in std::iter::once(None).chain(hosts.into_iter().map(Some)).enumerate() {
                let selected = same_machine(self.machine.as_ref(), host.as_ref());
                let name = host.as_ref().map(|host| host.target()).unwrap_or_else(|| LOCAL_MACHINE.into());
                header = header.child(menu_row(ElementId::NamedInteger("machine".into(), index as u64), selected)
                    .flex().justify_between().child(name)
                    .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_machine(host.clone(), window, cx);
                    })));
            }
            header = header.child(menu_row("machine-add".into(), false).child("Add or discover host…")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_switcher(window, cx);
                    if let Some(view) = this.view(this.focused) {
                        view.gx.update(cx, |gx, cx| gx.show_remote_hosts(true, cx));
                    }
                })));
        }
        header
    }

    // ---------- drawing ----------

    fn render_switcher(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active_path = self.view(self.focused).map(|v| v.path.clone());
        let mut list = div().id("switcher-list").flex().flex_col().gap_0p5().max_h(px(480.)).overflow_y_scroll();

        // The open workspaces on the selected machine.
        let views: Vec<_> = self.views.iter()
            .filter(|view| same_machine(view.machine.as_ref(), self.machine.as_ref())).collect();
        if !views.is_empty() && (self.views.len() > 1 || self.machine.is_some()) {
            list = list.child(div().px_2().pt_1().pb_1().text_size(px(11.)).font_weight(FontWeight::MEDIUM).text_color(rgb(FAINT)).child("Open workspaces"));
            for v in views {
                let g = v.gx.read(cx);
                let id = v.id;
                let busy = g.busy();
                let title = g
                    .title
                    .clone()
                    .or_else(|| g.turns.first().map(|t| t.prompt.clone()).filter(|p| !p.trim().is_empty()))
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
                                .flex_col()
                                .child(div().text_color(rgb(INK)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                                .child(div().text_size(px(11.)).text_color(rgb(MUTED)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(if v.machine.is_some() { v.path.display().to_string() } else { place_label(&v.path) })),
                        )
                        .child(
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
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.show(id, window, cx))),
                );
            }
            list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000d)));
        }

        // Projects, the active one first.
        let mut projects = if self.machine.is_none() { self.projects.clone() } else { Vec::new() };
        if self.machine.is_none() {
            if let Some(a) = active_path.as_ref().map(|p| project_of(p)) {
                if let Some(i) = projects.iter().position(|p| *p == a) {
                    let p = projects.remove(i);
                    projects.insert(0, p);
                }
            }
        }
        for (pi, project) in projects.iter().enumerate() {
            let is_git = self.branches.contains_key(project);
            let name = folder_name(project);
            let p2 = project.clone();
            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .pt(px(if pi == 0 { 4. } else { 12. }))
                .pb_1()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .min_w_0()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child(name))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(FAINT))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(tilde(project)),
                        ),
                )
                .child({
                    let p3 = project.clone();
                    let mut buttons = div().flex().gap_0p5().child(
                        small_button(ElementId::NamedInteger("new-workspace".into(), pi as u64), "+ Workspace", MUTED).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.new_workspace(p3.clone(), window, cx);
                            },
                        )),
                    );
                    if is_git {
                        buttons = buttons.child(
                            small_button(ElementId::NamedInteger("new-task".into(), pi as u64), "+ New task", ACCENT).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.new_task(p2.clone(), window, cx);
                                },
                            )),
                        );
                    }
                    buttons
                });
            list = list.child(header);

            // The project's own checkout.
            let branch = self.branches.get(project).cloned();
            list = list.child(self.render_place_row(
                ElementId::NamedInteger("project".into(), pi as u64),
                project.clone(),
                branch.map(|b| format!("{b} · main checkout")).unwrap_or_else(|| "Folder".into()),
                active_path.as_ref() == Some(project),
                None,
                cx,
            ));
            for (ti, wt) in self.tasks.get(project).into_iter().flatten().enumerate() {
                list = list.child(self.render_place_row(
                    ElementId::Name(format!("task-{pi}-{ti}").into()),
                    wt.path.clone(),
                    wt.branch.clone(),
                    active_path.as_ref() == Some(&wt.path),
                    Some((project.clone(), wt.clone())),
                    cx,
                ));
            }
        }

        if let Some(machine) = &self.machine {
            let projects = self.remote_projects.get(&machine.target()).map(Vec::as_slice).unwrap_or_default();
            for (index, path) in projects.iter().enumerate() {
                let detail = path.display().to_string();
                let name = folder_name(path);
                let path = path.clone();
                let machine = machine.clone();
                let new_path = path.clone();
                let new_machine = machine.clone();
                list = list.child(menu_row(ElementId::NamedInteger("remote-project".into(), index as u64), false)
                    .flex().items_center().gap_2()
                    .child(div().flex_1().min_w_0().flex().flex_col()
                        .child(div().text_color(rgb(INK)).child(name))
                        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).overflow_hidden().text_ellipsis().child(detail)))
                    .child(small_button(ElementId::NamedInteger("remote-new-workspace".into(), index as u64), "+ Workspace", ACCENT)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let id = this.open_view(new_path.clone(), Some(new_machine.clone()), window, cx);
                            this.show(id, window, cx);
                        })))
                    .on_click(cx.listener(move |this, _, window, cx| this.activate_remote(machine.clone(), path.clone(), window, cx))));
            }
        }

        let mut footer = div().flex().items_center().justify_between().gap_2().px_2().pt_2().mt_1().border_t_1().border_color(rgba(0x0000000d));
        let status = self.working.clone().map(|w| (w, MUTED)).or_else(|| self.error.clone().map(|e| (e, BODY)));
        let open_machine = self.machine.clone();
        let open_label = if open_machine.is_some() { "Open remote folder…" } else { "Open folder…" };
        footer = footer
            .child(
                div()
                    .min_w_0()
                    .text_size(px(11.5))
                    .text_color(rgb(status.as_ref().map(|s| s.1).unwrap_or(FAINT)))
                    .child(status.map(|s| s.0).unwrap_or_else(|| if self.machine.is_some() { String::new() } else { "Tasks run side by side, each on its own branch".into() })),
            )
            .child(small_button("open-project".into(), open_label, BODY).on_click(cx.listener(move |this, _, window, cx| {
                if let Some(machine) = open_machine.clone() {
                    this.choose_remote_folder(machine, window, cx);
                } else {
                    this.close_switcher(window, cx);
                    this.choose_project(window, cx);
                }
            })));

        let panel = div()
            .id("switcher")
            .w(px(460.))
            .flex()
            .flex_col()
            .p_1p5()
            .rounded_xl()
            .bg(rgba(0xffffffee))
            .border_1()
            .border_color(rgba(0x0000000d))
            .shadow_lg()
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_machine_selector(cx))
            .child(list)
            .child(footer);

        let _ = window;
        div()
            .id("switcher-scrim")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(40.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.close_switcher(window, cx);
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_switcher(window, cx)),
            )
            .child(panel)
            .into_any_element()
    }

    /// One place to switch to: a project's checkout or one of its tasks.
    fn render_place_row(
        &self,
        id: ElementId,
        path: PathBuf,
        detail: String,
        current: bool,
        task: Option<(PathBuf, Worktree)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let views: Vec<&Gx> = self.views.iter().filter(|v| v.machine.is_none() && v.path == path).map(|v| v.gx.read(cx)).collect();
        let busy = views.iter().any(|g| g.busy());
        let loaded = !views.is_empty();
        let title = views.iter().find_map(|g| g.title.clone()).unwrap_or_else(|| match &task {
            Some((_, wt)) => wt.branch.trim_start_matches("gx/").to_string(),
            None => "Main".into(),
        });
        let group: SharedString = format!("place-{}", path.display()).into();
        let dot = div().size(px(7.)).rounded_full().when(busy, |d| d.bg(rgb(ACCENT))).when(!busy && loaded, |d| d.border_1().border_color(rgb(MUTED)));
        let mut row = menu_row(id.clone(), current)
            .group(group.clone())
            .flex()
            .items_center()
            .gap_2p5()
            .child(div().w(px(10.)).flex().justify_center().child(dot))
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
                            .child(if busy { format!("Working · {detail}") } else { detail }),
                    ),
            );
        if let Some((project, wt)) = task {
            let confirming = self.confirm_remove.as_ref() == Some(&wt.path);
            let (p1, w1, p2, w2) = (project.clone(), wt.clone(), project, wt);
            row = row.child(
                div()
                    .flex()
                    .gap_0p5()
                    .when(!confirming, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)))
                    .child(small_button(ElementId::Name(format!("{id:?}-merge").into()), "Merge", MUTED).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.merge_task(p1.clone(), w1.clone(), cx);
                        },
                    )))
                    .child(
                        small_button(ElementId::Name(format!("{id:?}-remove").into()), if confirming { "Remove?" } else { "Remove" }, if confirming {
                            DANGER
                        } else {
                            MUTED
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.remove_task(p2.clone(), w2.clone(), window, cx);
                        })),
                    ),
            );
        }
        row.on_click(cx.listener(move |this, _, window, cx| this.activate_path(path.clone(), window, cx)))
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let area = Rect { x: 0., y: 0., w: f32::from(vp.width), h: f32::from(vp.height) };
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if self.zoomed && self.layout.contains(self.focused) {
            panes.push((self.focused, area));
        } else {
            self.layout.layout(area, &mut Vec::new(), &mut panes, &mut dividers);
        }
        let count = panes.len();
        let mut root = div().size_full().relative().bg(rgba(0x00000012));
        for (id, r) in &panes {
            let Some(v) = self.view(*id) else { continue };
            let focused = *id == self.focused;
            let (zoomed, multi) = (self.zoomed, self.shown_ids().len() > 1);
            v.gx.update(cx, |gx, _| {
                gx.shown = true;
                gx.pane = gpui::Bounds::new(gpui::point(gpx(r.x), gpx(r.y)), gpui::size(gpx(r.w), gpx(r.h)));
                gx.pane_focused = focused || count == 1;
                gx.pane_multi = multi;
                gx.pane_zoomed = zoomed;
            });
            let id = *id;
            root = root.child(
                div()
                    .absolute()
                    .left(gpx(r.x))
                    .top(gpx(r.y))
                    .w(gpx(r.w))
                    .h(gpx(r.h))
                    .overflow_hidden()
                    .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                        if this.focused != id {
                            this.set_focus(id, window, cx);
                        }
                    }))
                    .child(v.gx.clone()),
            );
        }
        // Views out of the layout stop drawing their web views.
        let shown: Vec<u64> = panes.iter().map(|p| p.0).collect();
        for v in &self.views {
            if !shown.contains(&v.id) && v.gx.read(cx).shown {
                v.gx.update(cx, |gx, _| {
                    gx.shown = false;
                    gx.browser.hide();
                });
            }
        }
        for (i, d) in dividers.iter().enumerate() {
            let (path, axis, area) = (d.path.clone(), d.axis, d.area);
            // A wider strip than the line, so it's easy to grab.
            let grab = match d.axis {
                Axis::Row => Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                Axis::Column => Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
            };
            root = root.child(
                div()
                    .id(ElementId::NamedInteger("pane-divider".into(), i as u64))
                    .absolute()
                    .left(gpx(grab.x))
                    .top(gpx(grab.y))
                    .w(gpx(grab.w))
                    .h(gpx(grab.h))
                    .cursor(match d.axis {
                        Axis::Row => CursorStyle::ResizeLeftRight,
                        Axis::Column => CursorStyle::ResizeUpDown,
                    })
                    .hover(|s| s.bg(rgba(0x4a6cf722)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dragging = Some((path.clone(), axis, area));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        if let Some((_, axis, _)) = &self.dragging {
            // Catches the drag wherever the pointer goes, over panes or not.
            root = root.child(
                div()
                    .id("pane-drag")
                    .absolute()
                    .inset_0()
                    .cursor(match axis {
                        Axis::Row => CursorStyle::ResizeLeftRight,
                        Axis::Column => CursorStyle::ResizeUpDown,
                    })
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let Some((path, axis, area)) = this.dragging.clone() else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.dragging = None;
                        } else {
                            let r = match axis {
                                Axis::Row => (f32::from(ev.position.x) - area.x) / area.w,
                                Axis::Column => (f32::from(ev.position.y) - area.y) / area.h,
                            };
                            this.layout.set_ratio(&path, r);
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = None;
                            cx.notify();
                        }),
                    ),
            );
        }
        if self.switcher {
            root = root.child(self.render_switcher(window, cx));
        }
        root
    }
}

fn small_button(id: ElementId, label: &str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .text_size(px(11.))
        .text_color(rgb(color))
        .hover(|d| d.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.to_string())
}

// ---------- git ----------

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = crate::platform::background_command("git").arg("-C").arg(dir).args(args).output().map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("git {} failed", args.join(" ")) } else { err })
    }
}

/// The project a folder belongs to: for a git worktree, the main checkout.
pub fn project_of(path: &Path) -> PathBuf {
    let common = git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok();
    common
        .map(|c| PathBuf::from(c.trim()))
        .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
        .and_then(|c| c.parent().map(Path::to_path_buf))
        .map(|p| p.canonicalize().unwrap_or(p))
        .unwrap_or_else(|| path.to_path_buf())
}

/// A project's worktrees other than its main checkout.
fn list_worktrees(project: &Path) -> Vec<Worktree> {
    let Ok(out) = git(project, &["worktree", "list", "--porcelain"]) else { return Vec::new() };
    let mut all = Vec::new();
    for block in out.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                branch = Some(b.to_string());
            }
        }
        if let Some(path) = path {
            let path = path.canonicalize().unwrap_or(path);
            all.push(Worktree { branch: branch.unwrap_or_else(|| "detached".into()), path });
        }
    }
    all.into_iter().skip(1).filter(|w| w.path.is_dir()).collect()
}

fn worktrees_root() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("worktrees"))
}

fn create_worktree(project: &Path) -> Result<PathBuf, String> {
    let root = worktrees_root().ok_or("No home folder")?;
    create_worktree_at(project, &root)
}

fn create_worktree_at(project: &Path, root: &Path) -> Result<PathBuf, String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let slug = format!("task-{}", base36(stamp % 36u64.pow(5)));
    let dir = root.join(format!("{}-{}", folder_name(project), base36(hash(&project.to_string_lossy()) % 36u64.pow(4)))).join(&slug);
    std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| format!("Couldn't create {}: {e}", root.display()))?;
    git(project, &["rev-parse", "--verify", "HEAD"]).map_err(|_| "This project has no commits yet. Commit once, then tasks can branch from it.".to_string())?;
    let branch = format!("gx/{slug}");
    git(project, &["worktree", "add", "-b", &branch, &dir.to_string_lossy()])?;
    // Files a fresh checkout lacks but the task needs to run: gx's Run
    // targets and local env files, when git doesn't track them.
    for rel in [".gx/run.json", ".env", ".env.local", ".env.development.local"] {
        let (from, to) = (project.join(rel), dir.join(rel));
        if from.is_file() && !to.exists() {
            if let Some(parent) = to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&from, &to);
        }
    }
    Ok(dir.canonicalize().unwrap_or(dir))
}

fn merge_worktree(project: &Path, wt: &Worktree, title: &str) -> Result<String, String> {
    if wt.branch == "detached" {
        return Err("That task isn't on a branch, so there's nothing to merge.".into());
    }
    // Commit what the agent left uncommitted in the task.
    if !git(&wt.path, &["status", "--porcelain"])?.trim().is_empty() {
        git(&wt.path, &["add", "-A"])?;
        git(&wt.path, &["commit", "-m", title])?;
    }
    let ahead = git(project, &["rev-list", "--count", &format!("HEAD..{}", wt.branch)])?;
    if ahead.trim() == "0" {
        return Ok(format!("{} has nothing new to merge.", wt.branch));
    }
    match git(project, &["merge", "--no-ff", "-m", &format!("Merge task: {title}"), &wt.branch]) {
        Ok(_) => Ok(format!("Merged {} into {}.", wt.branch, folder_name(project))),
        Err(e) => {
            let _ = git(project, &["merge", "--abort"]);
            let why = e.lines().find(|l| l.contains("CONFLICT") || l.contains("overwritten") || l.contains("error")).unwrap_or(&e).to_string();
            Err(format!("Couldn't merge {}: {why}. Ask the task's agent to merge the project's branch into it and fix the conflicts, then try again.", wt.branch))
        }
    }
}

fn remove_worktree(project: &Path, wt: &Worktree) -> Result<(), String> {
    git(project, &["worktree", "remove", "--force", &wt.path.to_string_lossy()])?;
    if wt.branch.starts_with("gx/") {
        let _ = git(project, &["branch", "-D", &wt.branch]);
    }
    Ok(())
}

// ---------- helpers ----------

fn folder_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

fn tilde(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    match crate::platform::home_dir().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => s,
    }
}

/// What the title bar shows for a folder: "project" or "project › task".
pub fn place_label(path: &Path) -> String {
    if !path.is_dir() || path == Path::new("/") {
        return String::new();
    }
    let project = project_of(path);
    if project == path {
        folder_name(path)
    } else {
        format!("{} › {}", folder_name(&project), folder_name(path))
    }
}

fn same_machine(a: Option<&crate::remote::Host>, b: Option<&crate::remote::Host>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.target() == b.target(),
        _ => false,
    }
}

pub fn workspace_label(path: &Path, machine: Option<&crate::remote::Host>) -> String {
    match machine {
        Some(host) => format!("{} · {}", host.target(), folder_name(path)),
        None => place_label(path),
    }
}

fn base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut s = Vec::new();
    loop {
        s.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

fn hash(s: &str) -> u64 {
    // FNV-1a: stable across runs, unlike std's hasher.
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        git(dir, args).unwrap();
    }

    #[test]
    fn task_worktree_lifecycle() {
        let base = std::env::temp_dir().join(format!("gx-shell-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        sh(&project, &["init", "-q", "-b", "main"]);
        sh(&project, &["config", "user.email", "t@t"]);
        sh(&project, &["config", "user.name", "t"]);
        std::fs::write(project.join("a.txt"), "one\n").unwrap();
        std::fs::create_dir_all(project.join(".gx")).unwrap();
        std::fs::write(project.join(".gx/run.json"), "{}").unwrap();
        std::fs::write(project.join(".gitignore"), ".gx/\n").unwrap();
        sh(&project, &["add", "-A"]);
        sh(&project, &["commit", "-qm", "init"]);

        let wt_path = create_worktree_at(&project, &base.join("worktrees"));
        let wt_path = wt_path.unwrap();
        assert!(wt_path.join(".gx/run.json").is_file(), "untracked run config is copied");
        assert_eq!(project_of(&wt_path), project);
        assert!(place_label(&wt_path).starts_with("proj › task-"));

        let tasks = list_worktrees(&project);
        assert_eq!(tasks.len(), 1);
        let wt = tasks[0].clone();
        assert!(wt.branch.starts_with("gx/task-"));

        // The agent changes a file without committing; Merge commits and merges it.
        std::fs::write(wt.path.join("a.txt"), "two\n").unwrap();
        let msg = merge_worktree(&project, &wt, "Change a").unwrap();
        assert!(msg.starts_with("Merged"), "{msg}");
        let merged = std::fs::read_to_string(project.join("a.txt")).unwrap();
        assert_eq!(merged.replace("\r\n", "\n"), "two\n");

        remove_worktree(&project, &wt).unwrap();
        assert!(list_worktrees(&project).is_empty());
        assert!(git(&project, &["rev-parse", "--verify", &wt.branch]).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn split_tree() {
        let mut t = Node::Leaf(0);
        t.split(0, Axis::Row, 1);
        t.split(1, Axis::Column, 2);
        let mut l = Vec::new();
        t.leaves(&mut l);
        assert_eq!(l, vec![0, 1, 2]);

        let (mut panes, mut divs) = (Vec::new(), Vec::new());
        t.layout(Rect { x: 0., y: 0., w: 1001., h: 801. }, &mut Vec::new(), &mut panes, &mut divs);
        assert_eq!(panes[0].1, Rect { x: 0., y: 0., w: 501., h: 801. });
        assert_eq!(panes[1].1, Rect { x: 502., y: 0., w: 499., h: 401. });
        assert_eq!(panes[2].1, Rect { x: 502., y: 402., w: 499., h: 399. });
        assert_eq!(divs.len(), 2);
        assert_eq!(divs[1].path, vec![true]);

        t.set_ratio(&[true], 0.99);
        if let Node::Split { b, .. } = &t {
            assert!(matches!(**b, Node::Split { ratio, .. } if ratio == 0.85));
        }

        // Closing a pane gives its room to its sibling.
        let t = t.remove(1).unwrap();
        assert_eq!(t, Node::Split { axis: Axis::Row, ratio: 0.5, a: Box::new(Node::Leaf(0)), b: Box::new(Node::Leaf(2)) });
        let t = t.remove(0).unwrap();
        assert_eq!(t, Node::Leaf(2));
        assert_eq!(t.remove(2), None);
    }

    #[test]
    fn base36_works() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
    }
}
