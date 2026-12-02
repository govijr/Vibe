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
//! ⌃Tab shows the open workspaces as cards, most recently used first, the
//! way a browser shows its tabs. They stay up once the keys are let go:
//! Tab, ⇧Tab or the arrows move along, Enter or a click switches, Escape
//! stays put.
//!
//! The window's workspaces are saved as you work (see `session`) and the
//! first window reopens them, panes and all, on the next launch.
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
    div, prelude::*, px as gpx, AnimationExt as _, AnyElement, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseMoveEvent, SharedString, Subscription, Task, Window,
};

use crate::{
    session::{Saved, SavedNode, SavedView},
    theme::{px, rgb, rgba},
    inbox,
    app_state::{load_state, save_state, save_workspace},
    chat::{Gx, Status},
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, line_icon, menu_row},
};

/// What a `Gx` asks of the window around it.
pub enum ShellEvent {
    ToggleSwitcher,
    /// The agent inbox: every conversation's state, the ones that want you first.
    ToggleInbox,
    /// Something else is opening in the inbox's place.
    CloseInbox,
    /// ⌃Tab / ⌃⇧Tab: step through the open workspaces.
    CycleWorkspace { back: bool },
    /// The workspace cards, with the current one picked (the button).
    OpenCards,
    OpenProject(PathBuf),
    NewBlankWorkspace,
    SelectMachine(crate::remote::Host),
    OpenRemoteFolder(crate::remote::Host, PathBuf),
    /// Split this pane, opening a new conversation in the same folder.
    Split(Axis),
    /// Fill the window with this pane, or put the layout back.
    ToggleZoom,
    ClosePane,
    /// A new chat in a new worktree that branches from this pane's branch.
    NewWorktreeChat,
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
    /// What it last looked like on screen, for its ⌃Tab card.
    snapshot: Option<std::sync::Arc<gpui::RenderImage>>,
}

/// A worktree of a project: a checkout of its own, on its own `gx/…` branch.
#[derive(Clone, Default)]
struct Worktree {
    path: PathBuf,
    branch: String,
    /// The branch it was made from, which Apply merges it into.
    base: Option<String>,
    /// Files changed in the worktree but not committed.
    uncommitted: usize,
    /// Commits on its branch that `base` doesn't have yet.
    unapplied: usize,
}

impl Worktree {
    fn has_work(&self) -> bool {
        self.uncommitted > 0 || self.unapplied > 0
    }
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
    /// The agent inbox's sidebar, while it's open.
    inbox: Option<inbox::Inbox>,
    /// How many conversations want you, as of the last change seen.
    attention: usize,
    machine: Option<crate::remote::Host>,
    machine_menu: bool,
    folder_actions: Option<PathBuf>,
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
    /// The result of the last git operation, when it went well.
    notice: Option<String>,
    /// Holds the keyboard while the switcher is open, so Escape closes it
    /// rather than reaching the conversation behind (where it would stop
    /// the agent).
    focus: FocusHandle,
    /// Views by when they last had the keyboard, most recent first.
    recent: Vec<u64>,
    /// The ⌃Tab cards: the views in the order shown, and the one picked.
    cycler: Option<(Vec<u64>, usize)>,
    /// This window saves its workspaces for the next launch.
    persist: bool,
    last_saved: String,
    _saver: Vec<Subscription>,
    _save_loop: Option<Task<()>>,
    /// Picks up pinches and refreshes the panes' snapshots.
    _watch_loop: Option<Task<()>>,
    /// Whether the last frame had the switcher or cards over the panes (so
    /// a snapshot now would show them).
    overlay_drawn: bool,
    last_snapshot: Option<std::time::Instant>,
    /// Where web pages were when last drawn, for the update notice to avoid.
    pages: Vec<Rect>,
    /// Replaced snapshots, freed on the next draw.
    retired: Vec<std::sync::Arc<gpui::RenderImage>>,
    /// Two-finger swipes between workspaces.
    swipe: crate::swipe::Tracker,
    /// The swipe's arrow, kept a moment after it to fade.
    arrow: Option<crate::swipe::Arrow>,
    /// Counts arrows put away, so a fade's end doesn't take a newer one.
    arrow_fades: u64,
}

const MAX_PROJECTS: usize = 12;
/// Inbox states: waiting on you, and finished.
const AMBER: u32 = 0xd99a1e;
const GREEN: u32 = 0x2f9e5a;
const LOCAL_MACHINE: &str = if cfg!(target_os = "macos") { "This Mac" } else { "This computer" };

impl Shell {
    /// The window's root. With `restore`, it reopens the workspaces saved
    /// last time and keeps saving them; `workspace` is shown too.
    pub fn new(workspace: PathBuf, restore: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut shell = Shell {
            views: Vec::new(),
            next_id: 0,
            layout: Node::Leaf(0),
            focused: 0,
            zoomed: false,
            dragging: None,
            switcher: false,
            inbox: None,
            attention: 0,
            machine: None,
            machine_menu: false,
            folder_actions: None,
            saved_hosts: Vec::new(),
            remote_projects: load_remote_projects(),
            projects: load_projects(),
            tasks: HashMap::new(),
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
        let real_folder = workspace.is_dir() && workspace != Path::new("/");
        if restored {
            // A folder named on the command line opens beside what came back.
            let named = std::env::args().nth(1).is_some();
            let open = shell.views.iter().any(|v| v.machine.is_none() && v.path == workspace);
            if named && real_folder && !open {
                shell.activate_path(workspace.clone(), window, cx);
            }
        } else if real_folder {
            shell.remember_project(&workspace);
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
        self.open_saved_view(path, machine, None, window, cx)
    }

    /// A new view, reopening what `saved` had when there is one.
    fn open_saved_view(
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
        let subs = vec![
            cx.subscribe_in(&gx, window, move |this, _, ev: &ShellEvent, window, cx| {
                match ev {
                    ShellEvent::ToggleSwitcher => {
                        this.set_focus(id, window, cx);
                        this.toggle_switcher(window, cx);
                    }
                    ShellEvent::ToggleInbox => this.toggle_inbox(window, cx),
                    ShellEvent::CloseInbox if this.inbox.is_some() => this.close_inbox(window, cx),
                    ShellEvent::CloseInbox => {}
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
                    ShellEvent::NewWorktreeChat => {
                        this.set_focus(id, window, cx);
                        if let Some(from) = this.view(id).filter(|v| v.machine.is_none()).map(|v| v.path.clone()) {
                            this.new_task(project_of(&from), Some(from), None, window, cx);
                        }
                    }
                }
                cx.notify();
            }),
            // Redraw the switcher's busy dots and the inbox while they're
            // open, and the inbox badge when what wants you changes.
            cx.observe(&gx, |this, _, cx| {
                let attention = this.attention_count(cx);
                if this.switcher || this.inbox.is_some() || attention != this.attention {
                    this.attention = attention;
                    cx.notify();
                }
            }),
        ];
        self.views.push(View { id, path, machine, gx, _subs: subs, snapshot: None });
        id
    }

    fn set_focus(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = id;
        self.recent.retain(|x| *x != id);
        self.recent.insert(0, id);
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
    fn hide(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(v) = self.view(id) {
            v.gx.update(cx, |gx, _| {
                gx.shown = false;
                gx.browser.hide();
                gx.browser.release_focus();
            });
        }
    }

    fn open_local_project(&mut self, from: u64, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Reuse the initial chooser, but don't replace any open conversation.
        let empty = self.view(from).is_some_and(|v| v.machine.is_none() && matches!(v.gx.read(cx).status, Status::NeedsFolder));
        if empty && path.is_dir() && path != Path::new("/") {
            let path = path.canonicalize().unwrap_or(path);
            if let Some(view) = self.views.iter_mut().find(|v| v.id == from) {
                view.gx.update(cx, |gx, cx| {
                    gx.open_workspace(path.clone());
                    cx.notify();
                });
                view.path = path.clone();
            }
            self.remember_project(&path);
            self.show(from, window, cx);
        } else {
            self.set_focus(from, window, cx);
            self.activate_path(path, window, cx);
        }
    }

    fn new_blank_workspace(&mut self, from: u64, window: &mut Window, cx: &mut Context<Self>) {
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
            Some(v) => {
                let view = v.gx.read(cx);
                (v.path.clone(), v.machine.clone(), view.busy() || view.has_unsettled_file_edits())
            }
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
        if let Some(view) = self.view(id).map(|view| view.gx.clone())
            && !view.update(cx, |view, cx| {
                let ready = view.save_before_workspace_change();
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
        self.projects = load_projects();
        self.projects.retain(|p| *p != path);
        self.projects.insert(0, path);
        self.projects.truncate(MAX_PROJECTS);
        save_state("projects", &serde_json::to_string(&self.projects).unwrap_or_default());
    }

    fn forget_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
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

    fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    // ---------- agent inbox ----------

    /// Every conversation in this window, most urgent first.
    fn inbox_entries(&self, cx: &gpui::App) -> Vec<inbox::Entry> {
        let mut out: Vec<inbox::Entry> = self.views.iter().flat_map(|v| v.gx.read(cx).inbox_entries(&v.gx, v.id, cx)).collect();
        inbox::sort(&mut out);
        out
    }

    fn attention_count(&self, cx: &gpui::App) -> usize {
        let one = |g: &Gx| g.agent_state().wants_you() as usize;
        self.views
            .iter()
            .map(|v| {
                let g = v.gx.read(cx);
                one(g) + g.split_chats.iter().map(|(_, c)| one(c.read(cx))).sum::<usize>()
            })
            .sum()
    }

    fn toggle_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inbox.is_some() {
            self.close_inbox(window, cx);
            return;
        }
        self.switcher = false;
        self.cycler = None;
        // The chat history opens in the same place.
        for v in &self.views {
            v.gx.update(cx, |g, cx| {
                g.sidebar = false;
                for (_, chat) in &g.split_chats {
                    chat.update(cx, |c, _| c.sidebar = false);
                }
                cx.notify();
            });
        }
        // Opens with the top row picked: what's waited on most.
        self.inbox = Some(Default::default());
        window.focus(&self.focus);
        cx.notify();
    }

    fn close_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inbox = None;
        self.focus_conversation(window, cx);
        cx.notify();
    }

    /// Put the keyboard back in the conversation that had it, split off or not.
    fn focus_conversation(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.view(self.focused) else { return };
        let g = v.gx.read(cx);
        let chat = g.split_chats.iter().find(|(id, _)| *id == g.chat_focus);
        let focus = chat.map_or(&g.focus, |(_, c)| &c.read(cx).focus).clone();
        window.focus(&focus);
    }

    /// Go to a conversation from the inbox.
    fn inbox_open(&mut self, (view, chat): inbox::Id, window: &mut Window, cx: &mut Context<Self>) {
        self.inbox = None;
        if self.view(view).is_none() {
            return;
        }
        self.show(view, window, cx);
        if let (Some(chat), Some(v)) = (chat, self.view(view)) {
            v.gx.clone().update(cx, |g, cx| {
                g.focus_split_chat(chat, window, cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn inbox_answer(&mut self, gx: &Entity<Gx>, turn: usize, item: usize, option: String, cx: &mut Context<Self>) {
        gx.update(cx, |g, cx| {
            g.answer_permission(turn, item, option);
            cx.notify();
        });
        cx.notify();
    }

    /// The conversations the open tab lists.
    fn inbox_listed(&self, cx: &gpui::App) -> Vec<inbox::Entry> {
        let only = self.inbox.as_ref().and_then(|i| i.only);
        let mut entries = self.inbox_entries(cx);
        entries.retain(|e| only.is_none_or(|g| e.state.group() == g));
        entries
    }

    fn inbox_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Only plain keys: ⌘D isn't "deny".
        let m = ev.keystroke.modifiers;
        if m.platform || m.control || m.alt || m.function {
            return;
        }
        let entries = self.inbox_listed(cx);
        let ids: Vec<_> = entries.iter().map(inbox::Entry::id).collect();
        let Some(inbox) = self.inbox.as_mut() else { return };
        // Keys act on the row that was highlighted, never on one that just took its place.
        let shown = inbox.picked;
        let at = inbox.settle(&ids);
        let picked = at.filter(|_| inbox.picked == shown).map(|i| &entries[i]);
        // Once a row is dealt with, the one below it is next.
        let next = at.and_then(|i| ids.get(i + 1).or(i.checked_sub(1).and_then(|i| ids.get(i)))).copied();
        match ev.keystroke.key.as_str() {
            "escape" => return self.close_inbox(window, cx),
            key @ ("up" | "k" | "down" | "j") => {
                let Some(i) = at else { return };
                let to = if matches!(key, "up" | "k") { i.saturating_sub(1) } else { (i + 1).min(ids.len() - 1) };
                inbox.picked = Some(ids[to]);
                // The list's children are its rows and the header above each section.
                let headers = entries[..=to].chunk_by(|a, b| a.state.group() == b.state.group()).count();
                inbox.scroll.scroll_to_item(if to == 0 { 0 } else { to + headers });
            }
            key @ ("tab" | "left" | "right") => {
                inbox.step_tab(key == "left" || m.shift);
                inbox.scroll.scroll_to_item(0);
            }
            "enter" => {
                if let Some(id) = picked.map(inbox::Entry::id) {
                    return self.inbox_open(id, window, cx);
                }
            }
            // Allow / deny the picked one's question with its first option of that kind.
            key @ ("a" | "d") => {
                if let Some((e, ask)) = picked.and_then(|e| e.ask.as_ref().map(|a| (e, a))) {
                    let allow = key == "a";
                    if let Some((option, _, _)) = ask.options.iter().find(|o| o.2 == allow) {
                        inbox.picked = next;
                        let (gx, turn, item, option) = (e.gx.clone(), ask.turn, ask.item, option.clone());
                        self.inbox_answer(&gx, turn, item, option, cx);
                    }
                }
            }
            // Mark read: a finished one moves down to Idle.
            "x" => {
                if let Some(e) = picked.filter(|e| e.state.group() == inbox::Group::Finished) {
                    inbox.picked = next;
                    let gx = e.gx.clone();
                    self.inbox_mark_read([gx], cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn inbox_mark_read(&mut self, read: impl IntoIterator<Item = Entity<Gx>>, cx: &mut Context<Self>) {
        for gx in read {
            gx.update(cx, |g, cx| {
                g.unread = false;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn render_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = self.inbox_entries(cx);
        let entries = self.inbox_listed(cx);
        let ids: Vec<_> = entries.iter().map(inbox::Entry::id).collect();
        let Some(inbox) = self.inbox.as_mut() else { return div().into_any_element() };
        let picked = inbox.settle(&ids);
        let (only, scroll) = (inbox.only, inbox.scroll.clone());

        // The top bar's left buttons again, in the same spot, so they stay
        // put while this is open; the inbox button closes it.
        let tools = self.view(self.focused).map(|v| v.gx.clone()).map(|gx| gx.update(cx, |g, cx| g.render_chat_tools(false, true, cx)));
        let header = div().relative().flex_none().h(gpx(crate::ui::LIGHTS_Y * 2.)).children(tools);

        let finished: Vec<_> = all.iter().filter(|e| e.state.group() == inbox::Group::Finished).map(|e| e.gx.clone()).collect();
        let title = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .h(px(36.))
            .px_4()
            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("Inbox"))
            .when(self.attention > 0, |d| {
                d.child(
                    div()
                        .min_w(px(18.))
                        .h(px(18.))
                        .px_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(rgb(HOVER_BG))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(BODY))
                        .child(self.attention.to_string()),
                )
            })
            .child(div().flex_1())
            .when(!finished.is_empty(), |d| {
                d.child(
                    small_button("inbox-read-all".into(), "Mark all read", MUTED)
                        .on_click(cx.listener(move |this, _, _, cx| this.inbox_mark_read(finished.clone(), cx))),
                )
            });

        let tabs = div().flex_none().flex().gap_1p5().px_4().pt_1().pb_3().border_b_1().border_color(rgba(0x0000000d)).children(
            inbox::TABS.into_iter().enumerate().map(|(n, tab)| {
                let on = tab == only;
                div()
                    .id(ElementId::NamedInteger("inbox-tab".into(), n as u64))
                    .px_2()
                    .py(px(3.))
                    .rounded_md()
                    .border_1()
                    .border_color(rgba(if on { 0x00000014 } else { 0x0000000d }))
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(tab.map_or("All", inbox::Group::label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(inbox) = this.inbox.as_mut() {
                            inbox.only = tab;
                            inbox.scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }))
            }),
        );

        let mut list = div().id("inbox-list").flex_1().min_h_0().flex().flex_col().pb_2().overflow_y_scroll().track_scroll(&scroll);
        let mut group = None;
        for (i, e) in entries.iter().enumerate() {
            let g = e.state.group();
            if group != Some(g) {
                group = Some(g);
                list = list.child(inbox_section(g, entries.iter().filter(|x| x.state.group() == g).count()));
            }
            list = list.child(self.render_inbox_row(picked == Some(i), e, cx));
        }
        if entries.is_empty() {
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .pb(px(60.))
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(line_icon("icons/inbox.svg", FAINT).size(px(26.)))
                    .child(only.map_or("No conversations open", inbox::Group::empty)),
            );
        }

        // Only the keys that do something for the picked row.
        let on = picked.map(|i| &entries[i]);
        let mut keys = vec![("↑↓", "Move")];
        if let Some(e) = on {
            keys.push(("↵", "Open"));
            if let Some(ask) = &e.ask {
                keys.extend(ask.options.iter().any(|o| o.2).then_some(("A", "Allow")));
                keys.extend(ask.options.iter().any(|o| !o.2).then_some(("D", "Deny")));
            }
            if e.state.group() == inbox::Group::Finished {
                keys.push(("X", "Mark read"));
            }
        }
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_4()
            .border_t_1()
            .border_color(rgba(0x0000000d))
            .text_size(px(11.))
            .text_color(rgb(MUTED))
            .whitespace_nowrap()
            .children(keys.into_iter().map(|(key, does)| {
                let cap = div()
                    .min_w(px(17.))
                    .h(px(17.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgba(0x00000014))
                    .text_size(px(10.))
                    .text_color(rgb(BODY))
                    .child(key);
                div().flex().items_center().gap_1p5().child(cap).child(does)
            }));

        // The whole window's height on its left edge, over every pane and
        // dock, like the chat history.
        let vp = window.viewport_size();
        let panel = div()
            .id("inbox")
            .absolute()
            .left_0()
            .top_0()
            .h(vp.height)
            .w(px(inbox::WIDTH).min(vp.width))
            .flex()
            .flex_col()
            .bg(rgb(0xfcfcfd))
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .shadow_lg()
            .font_family(".SystemUIFont")
            .text_size(px(13.))
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.inbox_key(ev, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::ToggleInbox, window, cx| this.close_inbox(window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::ToggleHistory, window, cx| {
                this.close_inbox(window, cx);
                window.dispatch_action(Box::new(crate::actions::ToggleHistory), cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.inbox = None;
                // Unless the click puts the keyboard somewhere itself.
                cx.defer_in(window, |this, window, cx| {
                    if this.inbox.is_none() && this.focus.is_focused(window) {
                        this.focus_conversation(window, cx);
                    }
                });
                cx.notify();
            }))
            .child(header)
            .child(title)
            .child(tabs)
            .child(list)
            .child(footer)
            .with_animation("inbox-in", gpui::Animation::new(std::time::Duration::from_millis(crate::ui::SWING_MS)), |el, t| {
                el.opacity((t * 2.2).min(1.)).ml(px(-28. * (1. - crate::theme::swing(t))))
            });
        // Over anything a pane draws above itself.
        gpui::deferred(panel).with_priority(2).into_any_element()
    }

    fn render_inbox_row(&self, picked: bool, e: &inbox::Entry, cx: &mut Context<Self>) -> AnyElement {
        let id = e.id();
        let name = format!("inbox-{}-{}", id.0, id.1.unwrap_or(0));
        let (icon, color) = inbox_icon(&e.state);
        let idle = e.state.group() == inbox::Group::Idle;
        let failed = matches!(e.state, inbox::AgentState::Failed(_));
        let when = e.since.map(inbox::ago).unwrap_or_default();
        let one_line = |d: gpui::Div| d.min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis();
        let top = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                one_line(div().flex_1())
                    .font_weight(if idle { FontWeight::NORMAL } else { FontWeight::MEDIUM })
                    .text_color(rgb(if idle { BODY } else { INK }))
                    .child(e.title.clone()),
            )
            .child(one_line(div().flex_none().max_w(px(96.))).text_size(px(11.)).text_color(rgb(MUTED)).child(e.agent.clone()))
            .when(!when.is_empty(), |d| {
                d.child(div().flex_none().min_w(px(22.)).text_right().text_size(px(11.)).text_color(rgb(MUTED)).child(when))
            });
        let bottom = div()
            .flex()
            .gap_2()
            .text_size(px(12.))
            .when(!e.place.is_empty(), |d| d.child(one_line(div().flex_none().max_w(px(120.))).text_color(rgb(MUTED)).child(e.place.clone())))
            .child(
                one_line(div().flex_1())
                    .text_color(rgb(if failed { DANGER } else if idle { MUTED } else { BODY }))
                    .child(e.summary.clone()),
            );
        let mut body = div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(top).child(bottom);
        if let Some(ask) = &e.ask {
            // The first way to say yes stands out; the rest are outlined.
            let main = ask.options.iter().position(|o| o.2);
            let mut buttons = div().flex().flex_wrap().gap_1p5().pt_1p5();
            for (n, (option, label, _)) in ask.options.iter().enumerate() {
                let (gx, turn, item, option) = (e.gx.clone(), ask.turn, ask.item, option.clone());
                let button = div()
                    .id(ElementId::Name(format!("{name}-ask-{n}").into()))
                    .max_w_full()
                    .px_2()
                    .py(px(3.))
                    .rounded_md()
                    .border_1()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .child(label.clone());
                let button = if main == Some(n) {
                    button.bg(rgb(INK)).border_color(rgb(INK)).text_color(rgb(0xffffff)).hover(|s| s.opacity(0.85))
                } else {
                    button.border_color(rgba(0x0000001a)).text_color(rgb(BODY)).hover(|s| s.bg(rgba(0x0000000a)).text_color(rgb(INK)))
                };
                buttons = buttons.child(button.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.inbox_answer(&gx, turn, item, option.clone(), cx);
                })));
            }
            body = body.child(buttons);
        }
        div()
            .id(ElementId::Name(name.into()))
            .flex_none()
            .flex()
            .items_start()
            .gap_2p5()
            .mx_2()
            .mt(px(2.))
            .px_2()
            .py_2()
            .rounded_lg()
            .line_height(px(17.))
            .when(picked, |d| d.bg(rgb(HOVER_BG)))
            .when(!picked, |d| d.hover(|s| s.bg(rgba(0x00000008))))
            .cursor_pointer()
            .child(div().flex_none().h(px(17.)).flex().items_center().child(line_icon(icon, color)))
            .child(body)
            .on_click(cx.listener(move |this, _, window, cx| this.inbox_open(id, window, cx)))
            .into_any_element()
    }

    fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = false;
        if let Some(v) = self.view(self.focused) {
            window.focus(&v.gx.read(cx).focus);
        }
        cx.notify();
    }

    /// Read each project's worktrees and branch from git. A worktree whose chat has
    /// a title gets a branch named after it, in place of gx/task-k3x9a.
    fn refresh_tasks(&mut self, cx: &gpui::App) {
        self.tasks.clear();
        self.branches.clear();
        let titles: HashMap<PathBuf, String> = self
            .views
            .iter()
            .filter(|v| v.machine.is_none())
            .filter_map(|v| v.gx.read(cx).title.clone().map(|t| (v.path.clone(), t)))
            .collect();
        for p in &self.projects {
            if let Ok(branch) = git(p, &["rev-parse", "--abbrev-ref", "HEAD"]) {
                self.branches.insert(p.clone(), branch.trim().to_string());
                let mut copies = list_worktrees(p);
                for wt in &mut copies {
                    if let Some(new) = titles.get(&wt.path).and_then(|t| rename_task_branch(p, &wt.branch, t)) {
                        wt.branch = new;
                    }
                }
                self.tasks.insert(p.clone(), copies);
            }
        }
    }

    /// Whether a chat is working (or saving edits) in this folder right now.
    fn folder_busy(&self, path: &Path, cx: &gpui::App) -> bool {
        self.views.iter().filter(|v| v.machine.is_none() && v.path == path).any(|v| {
            let g = v.gx.read(cx);
            g.busy() || g.has_unsettled_file_edits()
        })
    }

    /// "+ New chat": a conversation in the project's folder. If another chat
    /// is already working there, the new one gets a worktree (on its own
    /// worktree on its own branch) so the two can't overwrite each other's
    /// edits. "+ New chat in new worktree" asks for one regardless.
    fn new_chat(&mut self, project: PathBuf, want_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let is_git = self.branches.contains_key(&project);
        let busy = self.folder_busy(&project, cx);
        if is_git && (want_copy || busy) {
            let why = (busy && !want_copy).then(|| {
                format!("Another chat is working in {}, so this one is in its own worktree. Apply it when it's done.", folder_name(&project))
            });
            self.new_task(project, None, why, window, cx);
        } else {
            self.new_workspace(project, window, cx);
        }
    }

    /// A chat in a new worktree of `project`, branching from the branch
    /// `from` (a checkout of it) is on, or the project's own. `why` is shown
    /// in the new chat.
    fn new_task(&mut self, project: PathBuf, from: Option<PathBuf>, why: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.working = Some("Creating a worktree…".into());
        self.error = None;
        self.notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { create_worktree(&project, from.as_deref().unwrap_or(&project)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                match result {
                    Ok(path) => {
                        this.refresh_tasks(cx);
                        this.activate_path(path, window, cx);
                        if let (Some(why), Some(v)) = (why, this.view(this.focused)) {
                            v.gx.update(cx, |g, cx| {
                                g.show_flash(why);
                                cx.notify();
                            });
                        }
                    }
                    Err(e) => {
                        // Started from a pane, the switcher isn't open to show it.
                        if !this.switcher {
                            if let Some(v) = this.view(this.focused) {
                                let msg = format!("Couldn't create a worktree: {e}");
                                v.gx.update(cx, |g, cx| {
                                    g.show_flash(msg);
                                    cx.notify();
                                });
                            }
                        }
                        this.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Apply a worktree: commit what its chat changed and merge its branch into
    /// the branch it came from.
    fn merge_task(&mut self, project: PathBuf, wt: Worktree, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        let title = self
            .views
            .iter()
            .filter(|v| v.machine.is_none() && v.path == wt.path)
            .find_map(|v| v.gx.read(cx).title.clone())
            .unwrap_or_else(|| wt.branch.trim_start_matches("gx/").to_string());
        if self.folder_busy(&wt.path, cx) {
            self.error = Some("This worktree's chat is still working. Apply it once it's done.".into());
            self.notice = None;
            cx.notify();
            return;
        }
        self.working = Some(format!("Applying to {}…", wt.base.as_deref().unwrap_or("your project")));
        self.error = None;
        self.notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { merge_worktree(&project, &wt, &title) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.working = None;
                match result {
                    Ok(msg) => this.notice = Some(msg),
                    Err(e) => this.error = Some(e),
                }
                this.refresh_tasks(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Discard a worktree (two clicks). Its unapplied work is backed up first.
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
        self.working = Some(if wt.has_work() { "Discarding…".to_string() } else { "Clearing…".to_string() });
        self.error = None;
        self.notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { remove_worktree(&project, &wt) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.working = None;
                match result {
                    Ok(msg) => this.notice = Some(msg),
                    Err(e) => this.error = Some(e),
                }
                this.refresh_tasks(cx);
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
                    this.update_in(cx, |this, window, cx| this.open_local_project(this.focused, path, window, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn activate_remote(&mut self, host: crate::remote::Host, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.remote_projects = load_remote_projects();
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
            self.refresh_tasks(cx);
        }
        self.machine = host.clone();
        self.machine_menu = false;
        self.folder_actions = None;
        self.confirm_remove = None;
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
                .gap_3()
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("Workspace"))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                    .text_size(px(11.5)).text_color(rgb(MUTED)).child(format!("{choice}  ⌄")))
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

    // ---------- saving and reopening ----------

    /// Reopen the saved workspaces. False if none of them could come back.
    fn restore(&mut self, saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut ids: Vec<Option<u64>> = Vec::new();
        for v in &saved.views {
            let machine = match v.machine.as_deref().map(crate::remote::Host::parse) {
                None => None,
                Some(Ok(host)) => Some(host),
                Some(Err(_)) => {
                    ids.push(None);
                    continue;
                }
            };
            // A local folder that's gone (a removed task, say) stays closed.
            if machine.is_none() && (!v.path.is_dir() || v.path == Path::new("/")) {
                ids.push(None);
                continue;
            }
            let path = if machine.is_none() { v.path.canonicalize().unwrap_or(v.path.clone()) } else { v.path.clone() };
            ids.push(Some(self.open_saved_view(path, machine, Some(v), window, cx)));
        }
        let Some(first) = ids.iter().flatten().next().copied() else { return false };
        let id_of = |i: usize| ids.get(i).copied().flatten();
        let mut layout = saved.layout.as_ref().and_then(|l| l.to_node(&id_of)).unwrap_or(Node::Leaf(first));
        let focused = id_of(saved.focused).filter(|id| layout.contains(*id)).unwrap_or_else(|| {
            let mut leaves = Vec::new();
            layout.leaves(&mut leaves);
            leaves[0]
        });
        if !layout.contains(focused) {
            layout = Node::Leaf(focused);
        }
        self.layout = layout;
        self.zoomed = saved.zoomed && self.shown_ids().len() > 1;
        self.recent = saved.recent.iter().filter_map(|i| id_of(*i)).collect();
        for v in &self.views {
            if !self.recent.contains(&v.id) {
                self.recent.push(v.id);
            }
        }
        let shown = self.shown_ids();
        for v in self.views.iter().filter(|v| !shown.contains(&v.id)) {
            v.gx.update(cx, |gx, _| gx.shown = false);
        }
        self.set_focus(focused, window, cx);
        true
    }

    /// The window's workspaces as they are now.
    fn snapshot(&self, cx: &gpui::App) -> Saved {
        // Views still asking for a folder have nothing to reopen.
        let kept: Vec<&View> = self.views.iter().filter(|v| !matches!(v.gx.read(cx).status, Status::NeedsFolder)).collect();
        let index = |id: u64| kept.iter().position(|v| v.id == id);
        Saved {
            views: kept.iter().map(|v| v.gx.read(cx).saved_view(cx)).collect(),
            layout: SavedNode::from_node(&self.layout, &index),
            focused: index(self.focused).unwrap_or(0),
            zoomed: self.zoomed,
            recent: self.recent.iter().filter_map(|id| index(*id)).collect(),
        }
    }

    /// Write the workspaces when they've changed: checked every couple of
    /// seconds, and once more as gx quits.
    fn start_saving(&mut self, cx: &mut Context<Self>) {
        self.last_saved = Saved::load().map(|s| s.to_json()).unwrap_or_default();
        self._save_loop = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            if this.update(cx, |this, cx| this.save(cx)).is_err() {
                break;
            }
        }));
        self._saver.push(cx.on_app_quit(|this, cx| {
            this.save(cx);
            async {}
        }));
        // Closing the window (⌘W) also saves, and its shells stay for next launch.
        self._saver.push(cx.on_release(|this, cx| {
            crate::pty_host::quitting();
            this.save(cx);
        }));
    }

    fn save(&mut self, cx: &gpui::App) {
        if !self.persist {
            return;
        }
        let json = self.snapshot(cx).to_json();
        if json != self.last_saved {
            Saved::write(&json);
            self.last_saved = json;
        }
    }

    // ---------- ⌃Tab ----------

    /// Open the cards on the next (or previous) workspace, or move along
    /// when they're open.
    fn cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = false;
        self.inbox = None;
        match &mut self.cycler {
            Some((order, i)) => {
                let n = order.len().max(1);
                *i = if back { (*i + n - 1) % n } else { (*i + 1) % n };
            }
            None => {
                // What's on screen now (the cards aren't drawn yet).
                self.snap_panes(window, cx);
                let mut order: Vec<u64> = vec![self.focused];
                for id in self.recent.iter().chain(self.views.iter().map(|v| &v.id)) {
                    if !order.contains(id) && self.view(*id).is_some() {
                        order.push(*id);
                    }
                }
                let n = order.len();
                let i = if n < 2 { 0 } else if back { n - 1 } else { 1 };
                self.cycler = Some((order, i));
                window.focus(&self.focus);
            }
        }
        cx.notify();
    }

    /// The cards with the current workspace picked (a pinch, the button).
    pub(crate) fn open_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cycler.is_some() {
            return;
        }
        self.cycle(false, window, cx);
        if let Some((_, i)) = self.cycler.as_mut() {
            *i = 0;
        }
    }

    /// Every few frames: a pinch on this window, and fresh snapshots now and then.
    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pinch) = crate::snapshot::window_number(window).and_then(crate::snapshot::take_pinch) {
            match pinch {
                crate::snapshot::Pinch::In => self.open_cards(window, cx),
                crate::snapshot::Pinch::Out if self.cycler.is_some() => self.cancel_cycler(window, cx),
                crate::snapshot::Pinch::Out => {}
            }
        }
        if self.inbox.is_some() {
            cx.notify();
        }
        let due = self.last_snapshot.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
        if due && window.is_window_active() {
            self.snap_panes(window, cx);
        }
    }

    /// The panes on screen and where, as drawn.
    fn pane_rects(&self, window: &Window) -> Vec<(u64, Rect)> {
        let vp = window.viewport_size();
        let area = Rect { x: 0., y: 0., w: f32::from(vp.width), h: f32::from(vp.height) };
        let mut panes = Vec::new();
        if self.zoomed && self.layout.contains(self.focused) {
            panes.push((self.focused, area));
        } else {
            self.layout.layout(area, &mut Vec::new(), &mut panes, &mut Vec::new());
        }
        panes
    }

    /// The web pages on screen. They're native views over everything gx draws.
    fn page_rects(&self, window: &Window, cx: &gpui::App) -> Vec<Rect> {
        let mut pages = Vec::new();
        for (id, _) in self.pane_rects(window) {
            let Some(v) = self.view(id) else { continue };
            let gx = v.gx.read(cx);
            pages.extend([gx.browser.page_bounds(), gx.ext_panels.page_bounds()].into_iter().flatten().map(|b| Rect {
                x: f32::from(b.origin.x),
                y: f32::from(b.origin.y),
                w: f32::from(b.size.width),
                h: f32::from(b.size.height),
            }));
        }
        pages
    }

    /// Photograph each pane on screen for its card (skipped while the
    /// switcher or cards cover them). Shrinking happens off the UI thread.
    fn snap_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_drawn || self.switcher || self.cycler.is_some() || self.arrow.is_some() {
            return;
        }
        self.last_snapshot = Some(std::time::Instant::now());
        for (id, r) in self.pane_rects(window) {
            let Some((w, h, bgra)) = crate::snapshot::capture(window, (r.x, r.y, r.w, r.h)) else { continue };
            let max_w = (CARD_W * 2.) as u32;
            cx.spawn(async move |this, cx| {
                let thumb = cx.background_executor().spawn(async move { crate::snapshot::thumbnail(w, h, bgra, max_w) }).await;
                let Some(thumb) = thumb else { return };
                let _ = this.update(cx, |this, cx| {
                    let image = std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(thumb)]));
                    if let Some(v) = this.views.iter_mut().find(|v| v.id == id) {
                        if let Some(old) = v.snapshot.replace(image) {
                            this.retired.push(old);
                        }
                    }
                    if this.cycler.is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    // ---------- swipes ----------

    /// Where a swipe that starts at `at` can go: the workspaces before and
    /// after that pane's, in the order they were opened (last used would
    /// only ever swap two), past any showing in other panes. None while
    /// something is open over it.
    fn swipe_route(&self, at: gpui::Point<gpui::Pixels>, window: &Window, cx: &gpui::App) -> Option<crate::swipe::Route> {
        if self.overlay_drawn || self.dragging.is_some() || !crate::swipe::enabled() {
            return None;
        }
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (from, _) = self.pane_rects(window).into_iter().find(|(_, r)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)?;
        if self.view(from)?.gx.read(cx).page_covered(cx) {
            return None;
        }
        let shown = self.shown_ids();
        let order: Vec<u64> = self.views.iter().map(|v| v.id).filter(|id| *id == from || !shown.contains(id)).collect();
        let i = order.iter().position(|id| *id == from)?;
        Some(crate::swipe::Route { from, left: i.checked_sub(1).map(|i| order[i]), right: order.get(i + 1).copied() })
    }

    /// Every scroll event: before the panes see it, and again after. True
    /// if it's part of a swipe, so nothing else should get it.
    fn on_swipe(&mut self, ev: &gpui::ScrollWheelEvent, after: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::swipe::{self, Phase, Step};
        let Some(phase) = swipe::phase() else {
            swipe::clear_held();
            return false;
        };
        let moved = ev.delta.pixel_delta(gpx(20.));
        let (dx, dy) = (f32::from(moved.x), f32::from(moved.y));
        if after {
            if !self.swipe.undecided() {
                return false;
            }
            let mut tracker = std::mem::take(&mut self.swipe);
            let began = tracker.judge(dx, dy, swipe::held(), || self.swipe_route(ev.position, window, cx));
            if began {
                // This pane's last look, before the arrow is in the picture.
                self.arrow = None;
                self.snap_panes(window, cx);
            }
            self.swipe = tracker;
            self.place_arrow(window);
            return began;
        }
        swipe::clear_held();
        if phase == Phase::Began && self.swipe.swiping() {
            // The last swipe never heard its fingers lift.
            self.arrow = None;
        }
        match self.swipe.step(phase, dx) {
            Step::Pass => false,
            Step::Swallow => true,
            Step::Moved => {
                self.place_arrow(window);
                true
            }
            Step::Done(target) => {
                if let Some((route, side)) = target {
                    if let Some(to) = route.to(side).filter(|to| self.layout.contains(route.from) && self.view(*to).is_some()) {
                        self.focused = route.from;
                        self.show(to, window, cx);
                    }
                }
                self.fade_arrow(cx);
                true
            }
        }
    }

    /// Put the arrow where the swipe has got to.
    fn place_arrow(&mut self, window: &Window) {
        let Some((from, side, progress)) = self.swipe.arrow() else {
            if self.swipe.swiping() {
                self.arrow = None;
            }
            return;
        };
        if self.arrow.as_ref().is_none_or(|a| a.side() != side) {
            let Some((_, r)) = self.pane_rects(window).into_iter().find(|(id, _)| *id == from) else { return };
            self.arrow = crate::swipe::Arrow::new(window, side, (r.x, r.y, r.w, r.h));
            self.arrow_fades += 1;
        }
        if let Some(arrow) = &self.arrow {
            arrow.set(progress);
        }
    }

    fn fade_arrow(&mut self, cx: &mut Context<Self>) {
        let Some(arrow) = &self.arrow else { return };
        arrow.fade();
        self.arrow_fades += 1;
        let fade = self.arrow_fades;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::swipe::FADE).await;
            let _ = this.update(cx, |this, _| {
                if this.arrow_fades == fade {
                    this.arrow = None;
                }
            });
        })
        .detach();
    }

    /// Watches scroll events for swipes. Drawn first, so it hears each one
    /// first on the way down and last on the way back up.
    fn swipe_watcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.entity();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |ev: &gpui::ScrollWheelEvent, phase, window, cx| {
                    let after = phase == gpui::DispatchPhase::Bubble;
                    if shell.update(cx, |this, cx| this.on_swipe(ev, after, window, cx)) {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Switch to the picked card.
    fn commit_cycler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.cycler.take().and_then(|(order, i)| order.get(i).copied()) {
            Some(id) => self.show(id, window, cx),
            None => self.cancel_cycler(window, cx),
        }
    }

    fn cancel_cycler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycler = None;
        if let Some(v) = self.view(self.focused) {
            window.focus(&v.gx.read(cx).focus);
        }
        cx.notify();
    }

    fn render_cycler(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((order, picked)) = self.cycler.clone() else { return div().into_any_element() };
        let width = f32::from(window.viewport_size().width);
        let closable = self.views.len() > 1;
        let mut row = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(10.))
            .max_w(px((width - 48.).max(CARD_W + 16.)))
            .max_h_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, id) in order.iter().enumerate() {
            let Some(v) = self.view(*id) else { continue };
            row = row.child(self.render_card(v, i, i == picked, closable, cx));
        }
        row = row.child(self.render_new_card(cx));
        div()
            .id("cycler-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            // A frosted veil over the window, light or dark with the theme.
            .bg(rgba(0xffffffc4))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::actions::NextWorkspace, window, cx| this.cycle(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousWorkspace, window, cx| this.cycle(true, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.cancel_cycler(window, cx),
                    "enter" | "space" => this.commit_cycler(window, cx),
                    "right" | "down" => this.cycle(false, window, cx),
                    "left" | "up" => this.cycle(true, window, cx),
                    "tab" => this.cycle(ev.keystroke.modifiers.shift, window, cx),
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.cancel_cycler(window, cx)))
            .child(row)
            .into_any_element()
    }

    /// One workspace: a picture of it, its badge, and its name below.
    fn render_card(&self, v: &View, index: usize, picked: bool, closable: bool, cx: &mut Context<Self>) -> AnyElement {
        let g = v.gx.read(cx);
        let id = v.id;
        let title = g
            .title
            .clone()
            .or_else(|| g.turns.first().map(|t| t.prompt.clone()).filter(|p| !p.trim().is_empty()))
            .unwrap_or_else(|| "New conversation".into());
        let title: String = title.lines().next().unwrap_or_default().to_string();
        let place = g.place.clone();
        let group: SharedString = format!("card-{id}").into();
        let mut thumb = div()
            .relative()
            .w(px(CARD_W))
            .h(px(CARD_H))
            .rounded(px(10.))
            .overflow_hidden()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .child(match &v.snapshot {
                // How it last looked; else a sketch of its conversation.
                Some(shot) => gpui::img(gpui::ImageSource::Render(shot.clone()))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => card_preview(g),
            });
        if g.busy() {
            thumb = thumb.child(div().absolute().top(px(7.)).right(px(7.)).size(px(7.)).rounded_full().bg(rgb(ACCENT)));
        }
        thumb = thumb.child(
            div()
                .absolute()
                .left(px(7.))
                .bottom(px(7.))
                .size(px(26.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0xffffff))
                .border_1()
                .border_color(rgba(0x0000001a))
                .shadow_sm()
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(INK))
                .child(monogram(&g.place, &g.workspace)),
        );
        if closable {
            thumb = thumb.child(
                div()
                    .id(ElementId::NamedInteger("card-close".into(), id))
                    .absolute()
                    .top(px(5.))
                    .left(px(5.))
                    .size(px(18.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0xffffff))
                    .border_1()
                    .border_color(rgba(0x0000001a))
                    .text_size(px(9.))
                    .text_color(rgb(MUTED))
                    .opacity(0.)
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .hover(|s| s.text_color(rgb(INK)))
                    .child("✕")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_workspace(id, window, cx);
                        if let Some((order, i)) = this.cycler.as_mut() {
                            order.retain(|x| *x != id);
                            *i = (*i).min(order.len().saturating_sub(1));
                        }
                        window.focus(&this.focus);
                    })),
            );
        }
        div()
            .id(ElementId::NamedInteger("card".into(), id))
            .group(group)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(CARD_W + 10.))
            .cursor_pointer()
            .child(
                div()
                    .p(px(4.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(picked, |d| d.bg(rgba(0x00000017)).border_color(rgba(0x00000024)))
                    .child(thumb),
            )
            .child(
                div()
                    .w_full()
                    .px_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .text_color(rgb(if picked { INK } else { MUTED }))
                            .when(picked, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(rgb(FAINT))
                            .child(place),
                    ),
            )
            // Pointing at a card picks it; only a real move does, so the
            // pointer resting where the cards appear doesn't.
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                if let Some((_, i)) = this.cycler.as_mut() {
                    if *i != index {
                        *i = index;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some((_, i)) = this.cycler.as_mut() {
                    *i = index;
                }
                this.commit_cycler(window, cx);
            }))
            .into_any_element()
    }

    /// The last card: another workspace in the current folder.
    fn render_new_card(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("card-new")
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(CARD_W + 10.))
            .cursor_pointer()
            .child(
                div().p(px(4.)).child(
                    div()
                        .w(px(CARD_W))
                        .h(px(CARD_H))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgba(0x00000014))
                        .bg(rgba(0xffffff99))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(22.))
                        .text_color(rgb(FAINT))
                        .hover(|s| s.bg(rgb(0xffffff)).text_color(rgb(MUTED)))
                        .child("+"),
                ),
            )
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("New workspace"))
            .child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child(crate::keymap::hint("ToggleSwitcher")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.cycler = None;
                let here = this.view(this.focused).map(|v| (v.path.clone(), v.machine.clone()));
                match here {
                    Some((path, None)) if path.is_dir() && path != Path::new("/") => this.new_workspace(path, window, cx),
                    Some((path, Some(host))) => {
                        let id = this.open_view(path, Some(host), window, cx);
                        this.show(id, window, cx);
                    }
                    _ => this.toggle_switcher(window, cx),
                }
            }))
            .into_any_element()
    }

    // ---------- drawing ----------

    fn render_switcher(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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

        if self.machine.is_none() && folders.iter().any(|path| self.tasks.get(path).is_some_and(|tasks| !tasks.is_empty())) {
            list = list.child(switcher_label("Worktrees").mt_2());
            for (pi, project) in folders.iter().enumerate() {
                for (ti, wt) in self.tasks.get(project).into_iter().flatten().enumerate() {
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

        let mut footer = div().flex().items_center().justify_between().gap_2().px_2().pt_2().mt_1().border_t_1().border_color(rgba(0x0000000d));
        let status = self
            .working
            .clone()
            .map(|w| (w, MUTED))
            .or_else(|| self.error.clone().map(|e| (e, DANGER)))
            .or_else(|| self.notice.clone().map(|n| (n, BODY)));
        let open_machine = self.machine.clone();
        let open_label = if open_machine.is_some() { "Open remote folder…" } else { "Open folder…" };
        footer = footer
            .child(
                div()
                    .min_w_0()
                    .text_size(px(11.5))
                    .text_color(rgb(status.as_ref().map(|s| s.1).unwrap_or(FAINT)))
                    .child(status.map(|s| s.0).unwrap_or_default()),
            )
            .when(open_machine.is_none(), |footer| footer.child(
                small_button("new-blank-workspace".into(), "No folder", BODY).flex_none()
                    .on_click(cx.listener(|this, _, window, cx| this.new_blank_workspace(this.focused, window, cx))),
            ))
            .child(small_button("open-project".into(), open_label, BODY).flex_none().on_click(cx.listener(move |this, _, window, cx| {
                if let Some(machine) = open_machine.clone() {
                    this.choose_remote_folder(machine, window, cx);
                } else {
                    this.close_switcher(window, cx);
                    this.choose_project(window, cx);
                }
            })));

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

        div()
            .id("switcher-scrim")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(40.))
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
            .child(panel)
            .into_any_element()
    }

    fn render_folder_row(&self, index: usize, path: &Path, current: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.folder_actions.as_deref() == Some(path);
        let folder = path.to_path_buf();
        let actions_path = folder.clone();
        let machine = self.machine.clone();
        let icon = crate::ui::line_icon("icons/files.svg", if current { INK } else { MUTED });
        let row = menu_row(ElementId::NamedInteger("folder".into(), index as u64), current)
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

    fn render_worktree_row(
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
        let title = views.iter().find_map(|g| g.title.clone()).unwrap_or_else(|| {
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

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.overlay_drawn = self.switcher || self.cycler.is_some() || self.inbox.is_some();
        self.attention = self.attention_count(cx);
        let attention = self.attention;
        let inbox_shown = self.inbox.is_some();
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
        // Native web views would show through these, so they step aside.
        let covered = self.switcher || self.cycler.is_some();
        let mut root = div().size_full().relative().bg(rgba(0x00000012)).child(self.swipe_watcher(cx));
        for (id, r) in &panes {
            let Some(v) = self.view(*id) else { continue };
            let focused = *id == self.focused;
            let (zoomed, multi) = (self.zoomed, self.shown_ids().len() > 1);
            v.gx.update(cx, |gx, _| {
                gx.shown = true;
                crate::wake::poke();
                gx.pane = gpui::Bounds::new(gpui::point(gpx(r.x), gpx(r.y)), gpui::size(gpx(r.w), gpx(r.h)));
                gx.pane_focused = focused || count == 1;
                gx.pane_multi = multi;
                gx.pane_zoomed = zoomed;
                gx.inbox_count = attention;
                gx.inbox_shown = inbox_shown;
                gx.covered = covered;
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
        if !covered && crate::updates::showing(cx) {
            // The panes place their pages as they paint, so look again after
            // that, and move the notice if a page opened, moved or closed.
            let shell = cx.entity();
            root = root
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let pages = shell.read(cx).page_rects(window, cx);
                            if pages != shell.read(cx).pages {
                                let shell = shell.clone();
                                window.on_next_frame(move |_, cx| {
                                    shell.update(cx, |this, cx| {
                                        this.pages = pages;
                                        cx.notify();
                                    })
                                });
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
                .children(crate::updates::render_notice((area.w, area.h), &self.pages, cx));
        }
        if self.switcher {
            root = root.child(self.render_switcher(window, cx));
        }
        if self.cycler.is_some() {
            root = root.child(self.render_cycler(window, cx));
        }
        if self.inbox.is_some() {
            root = root.child(self.render_inbox(window, cx));
        }
        // ⌃Tab from the project switcher, which holds the keyboard itself.
        root.on_action(cx.listener(|this, _: &crate::actions::NextWorkspace, window, cx| this.cycle(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousWorkspace, window, cx| this.cycle(true, window, cx)))
    }
}

/// An agent state's icon and its colour.
fn inbox_icon(state: &inbox::AgentState) -> (&'static str, u32) {
    use inbox::AgentState as S;
    match state {
        S::NeedsInput | S::NeedsAuth => ("icons/state-ask.svg", AMBER),
        S::Failed(_) => ("icons/state-failed.svg", DANGER),
        S::Starting => ("icons/state-starting.svg", ACCENT),
        S::Working => ("icons/state-working.svg", ACCENT),
        S::Done => ("icons/state-done.svg", GREEN),
        S::Stopped(_) => ("icons/state-stopped.svg", AMBER),
        S::Idle => ("icons/state-idle.svg", MUTED),
    }
}

/// A section's header: a band across the list, tinted with its colour.
fn inbox_section(group: inbox::Group, count: usize) -> gpui::Div {
    let (icon, color) = inbox_icon(&match group {
        inbox::Group::NeedsYou => inbox::AgentState::NeedsInput,
        inbox::Group::Working => inbox::AgentState::Working,
        inbox::Group::Finished => inbox::AgentState::Done,
        inbox::Group::Idle => inbox::AgentState::Idle,
    });
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2p5()
        .h(px(32.))
        .px_4()
        .mt(px(2.))
        .bg(rgba(color << 8 | 0x12))
        .text_size(px(12.5))
        .child(line_icon(icon, color))
        .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(group.label()))
        .child(div().text_color(rgb(MUTED)).child(count.to_string()))
}

fn load_projects() -> Vec<PathBuf> {
    load_state("projects")
        .and_then(|text| serde_json::from_str::<Vec<PathBuf>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

fn load_remote_projects() -> HashMap<String, Vec<PathBuf>> {
    load_state("remote-projects")
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn switcher_label(label: &'static str) -> gpui::Div {
    div().px_2().pt_1().pb_0p5().text_size(px(11.)).font_weight(FontWeight::MEDIUM).text_color(rgb(MUTED)).child(label)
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

/// `git` with extra environment variables (used for a throwaway index).
fn git_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, String> {
    let mut cmd = crate::platform::background_command("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The branch a checkout is on, or None when its HEAD is detached.
fn current_branch(dir: &Path) -> Option<String> {
    git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty())
}

/// Number of files changed but not committed in a checkout.
fn uncommitted_count(dir: &Path) -> usize {
    git(dir, &["status", "--porcelain"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0)
}

/// Fill in what a worktree holds: the branch it came from, its uncommitted
/// files, and its commits that branch doesn't have yet.
fn inspect_worktree(project: &Path, wt: &mut Worktree) {
    wt.uncommitted = uncommitted_count(&wt.path);
    if wt.branch == "detached" {
        return;
    }
    wt.base = git(project, &["config", "--get", &format!("branch.{}.gxBase", wt.branch)]).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
    let base = wt.base.clone().unwrap_or_else(|| "HEAD".into());
    wt.unapplied = git(project, &["rev-list", "--count", &format!("{base}..{}", wt.branch)]).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
}

/// A project's worktrees other than its main checkout.
fn list_worktrees(project: &Path) -> Vec<Worktree> {
    // Forget copies whose folders were deleted outside gx.
    let _ = git(project, &["worktree", "prune"]);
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
            all.push(Worktree { branch: branch.unwrap_or_else(|| "detached".into()), path, ..Default::default() });
        }
    }
    let mut copies: Vec<Worktree> = all.into_iter().skip(1).filter(|w| w.path.is_dir()).collect();
    for wt in &mut copies {
        inspect_worktree(project, wt);
    }
    copies
}

/// A branch name from a chat title: "Fix the login redirect!" → "fix-the-login-redirect".
fn branch_slug(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_end_matches('-').to_string();
    if slug.len() > 40 {
        slug.truncate(40);
        if let Some(cut) = slug.rfind('-').filter(|&i| i > 10) {
            slug.truncate(cut);
        }
    }
    slug
}

/// Give a worktree's placeholder branch (gx/task-k3x9a) a name from its chat's
/// title. git keeps the branch's settings, base included, and updates the
/// worktree's checkout. Returns the new name.
fn rename_task_branch(project: &Path, branch: &str, title: &str) -> Option<String> {
    if !branch.starts_with("gx/task-") {
        return None;
    }
    let slug = branch_slug(title);
    if slug.is_empty() {
        return None;
    }
    let free = (1..50)
        .map(|n| if n == 1 { format!("gx/{slug}") } else { format!("gx/{slug}-{n}") })
        .find(|name| git(project, &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]).is_err())?;
    git(project, &["branch", "-m", branch, &free]).ok().map(|_| free)
}

fn worktrees_root() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("worktrees"))
}

fn create_worktree(project: &Path, from: &Path) -> Result<PathBuf, String> {
    let root = worktrees_root().ok_or("No home folder")?;
    create_worktree_at(project, from, &root)
}

/// A new worktree of `project` on a new `gx/…` branch that starts where the
/// checkout `from` is (the project itself, or one of its worktrees).
fn create_worktree_at(project: &Path, from: &Path, root: &Path) -> Result<PathBuf, String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let slug = format!("task-{}", base36(stamp % 36u64.pow(5)));
    let dir = root.join(format!("{}-{}", folder_name(project), base36(hash(&project.to_string_lossy()) % 36u64.pow(4)))).join(&slug);
    std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| format!("Couldn't create {}: {e}", root.display()))?;
    let start = git(from, &["rev-parse", "--verify", "HEAD"])
        .map_err(|_| "This project has no commits yet. Commit once, then worktrees can branch from it.".to_string())?;
    let branch = format!("gx/{slug}");
    git(project, &["worktree", "add", "-b", &branch, &dir.to_string_lossy(), start.trim()])?;
    // Remember which branch the worktree came from: that's where Apply puts it.
    if let Some(base) = current_branch(from) {
        let _ = git(project, &["config", &format!("branch.{branch}.gxBase"), &base]);
    }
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

/// Apply a worktree: commit what its agent left uncommitted, then merge its
/// branch into the branch it was made from, in the project's own checkout.
///
/// It refuses rather than risk the project's work: the checkout must be on
/// that branch and have no uncommitted changes to tracked files (a failed
/// merge is undone with `merge --abort`, which can't always put such
/// changes back).
fn merge_worktree(project: &Path, wt: &Worktree, title: &str) -> Result<String, String> {
    if wt.branch == "detached" {
        return Err("This worktree isn't on a branch, so there's nothing to apply.".into());
    }
    let current = current_branch(project);
    let Some(target) = wt.base.clone().or_else(|| current.clone()) else {
        return Err("Your project isn't on a branch right now. Switch it to one, then apply.".into());
    };
    if current.as_deref() != Some(target.as_str()) {
        return Err(format!(
            "This worktree was started from {target}, but {} is on {} now. Switch back to {target}, then apply.",
            folder_name(project),
            current.as_deref().unwrap_or("no branch"),
        ));
    }
    if !git(project, &["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty() {
        return Err(format!(
            "{} has uncommitted changes on {target}. Commit or stash them first, so applying can't mix with them.",
            folder_name(project)
        ));
    }
    // Commit what the agent left uncommitted in the worktree.
    if !git(&wt.path, &["status", "--porcelain"])?.trim().is_empty() {
        git(&wt.path, &["add", "-A"])?;
        git(&wt.path, &["commit", "-m", title])?;
    }
    let ahead = git(project, &["rev-list", "--count", &format!("HEAD..{}", wt.branch)])?;
    if ahead.trim() == "0" {
        return Ok(format!("Nothing new to apply: {target} already has everything from this worktree."));
    }
    match git(project, &["merge", "--no-ff", "-m", &format!("{title} (from {})", wt.branch), &wt.branch]) {
        Ok(_) => Ok(format!("Applied “{title}” to {target}.")),
        Err(e) => {
            let _ = git(project, &["merge", "--abort"]);
            let why = e.lines().find(|l| l.contains("CONFLICT") || l.contains("overwritten") || l.contains("error")).unwrap_or(&e).to_string();
            Err(format!(
                "Couldn't apply: {why}. {target} is unchanged. Ask this worktree's chat to merge {target} into its branch and fix the conflicts, then apply again."
            ))
        }
    }
}

/// A commit holding everything in a checkout, uncommitted and untracked
/// files included, on top of its HEAD. It's built in a throwaway index, so
/// the checkout's own staging area is left alone.
fn snapshot_commit(dir: &Path, message: &str) -> Result<String, String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let index = std::env::temp_dir().join(format!("gx-snapshot-{}-{stamp}", std::process::id()));
    let env = [("GIT_INDEX_FILE", index.as_path())];
    let result = (|| {
        git_env(dir, &["read-tree", "HEAD"], &env)?;
        git_env(dir, &["add", "-A"], &env)?;
        let tree = git_env(dir, &["write-tree"], &env)?;
        let commit = git_env(
            dir,
            &["-c", "user.name=gx", "-c", "user.email=gx@localhost", "commit-tree", tree.trim(), "-p", "HEAD", "-m", message],
            &env,
        )?;
        Ok(commit.trim().to_string())
    })();
    let _ = std::fs::remove_file(&index);
    result
}

/// Delete a worktree and its branch. Work that was never applied is first kept
/// under `refs/gx/discarded/…`, so a mistaken Discard can be undone; the
/// returned message says how.
fn remove_worktree(project: &Path, wt: &Worktree) -> Result<String, String> {
    let mut kept = None;
    if wt.uncommitted > 0 || wt.unapplied > 0 {
        let tip = if wt.uncommitted > 0 {
            snapshot_commit(&wt.path, &format!("Discarded work from {}", wt.branch))
        } else {
            git(&wt.path, &["rev-parse", "HEAD"]).map(|s| s.trim().to_string())
        }
        .map_err(|e| format!("Couldn't keep a backup of this worktree's work, so nothing was discarded: {e}"))?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let name = format!("refs/gx/discarded/{}-{}", wt.branch.trim_start_matches("gx/").replace('/', "-"), base36(stamp % 36u64.pow(5)));
        git(project, &["update-ref", &name, &tip]).map_err(|e| format!("Couldn't keep a backup of this worktree's work, so nothing was discarded: {e}"))?;
        kept = Some(name);
    }
    git(project, &["worktree", "remove", "--force", &wt.path.to_string_lossy()])?;
    if wt.branch.starts_with("gx/") {
        let _ = git(project, &["branch", "-D", &wt.branch]);
    }
    Ok(match kept {
        Some(name) => format!("Discarded. Its work is kept in case you need it: git branch restored {name}"),
        None => "Cleared.".into(),
    })
}

// ---------- helpers ----------

/// Size of a workspace card's picture.
const CARD_W: f32 = 232.;
const CARD_H: f32 = 146.;

/// A small picture of a workspace: its browser page when that's open,
/// else the latest exchange of its conversation.
fn card_preview(g: &Gx) -> AnyElement {
    if g.browser.open {
        if let Some(frame) = g.browser.snapshot() {
            return gpui::img(gpui::ImageSource::Render(frame))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element();
        }
    }
    let mut page = div().size_full().flex().flex_col().gap(px(5.)).px(px(9.)).pt(px(8.)).pb(px(36.)).overflow_hidden();
    let Some(turn) = g.turns.iter().rev().find(|t| !t.prompt.trim().is_empty() || !t.items.is_empty()) else {
        return page
            .items_center()
            .justify_center()
            .pb(px(8.))
            .text_size(px(9.5))
            .text_color(rgb(FAINT))
            .child(match g.status {
                Status::Starting if g.restore_session.is_some() || g.restoring => "Reopening…".to_string(),
                Status::Starting => g.starting_label(),
                _ => g.agent.label().to_string(),
            })
            .into_any_element();
    };
    let clip = |s: &str, n: usize| {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s }
    };
    if !turn.prompt.trim().is_empty() {
        page = page.child(
            div().flex().justify_end().child(
                div()
                    .max_w(px(CARD_W * 0.78))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(rgb(HOVER_BG))
                    .text_size(px(8.))
                    .line_height(px(10.5))
                    .text_color(rgb(INK))
                    .max_h(px(24.))
                    .overflow_hidden()
                    .child(clip(&turn.prompt, 90)),
            ),
        );
    }
    let reply = turn.items.iter().rev().find_map(|i| match i {
        crate::chat::Item::Text { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    });
    let steps = turn.items.iter().filter(|i| matches!(i, crate::chat::Item::Tool(_))).count();
    if let Some(reply) = reply {
        page = page.child(div().text_size(px(8.)).line_height(px(11.)).text_color(rgb(BODY)).overflow_hidden().child(clip(&reply, 260)));
    } else if steps > 0 {
        page = page.child(div().text_size(px(8.)).text_color(rgb(MUTED)).child(format!("{steps} step{}", if steps == 1 { "" } else { "s" })));
    }
    page.into_any_element()
}

/// One or two letters for a workspace's badge, from its project's name
/// (the title's "project › task" or "host · folder"): "gx" → "Gx", "my-app" → "MA".
fn monogram(place: &str, path: &Path) -> String {
    let name = place.split(" › ").next().map(|s| s.rsplit(" · ").next().unwrap_or(s)).filter(|s| !s.is_empty());
    let name = name.map(str::to_string).unwrap_or_else(|| folder_name(path));
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => "•".into(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    let mut out = letters.to_uppercase();
    if words.len() == 1 && out.chars().count() == 2 {
        // "gx" → "Gx": a single word reads better with one capital.
        let mut c = out.chars();
        out = c.next().into_iter().collect::<String>() + &c.as_str().to_lowercase();
    }
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn folder_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// What the title bar shows for a folder: "project" or "project › task".
pub fn place_label(path: &Path) -> String {
    if !path.is_dir() || path == Path::new("/") {
        return String::new();
    }
    if crate::blank_workspace::is_managed(path) {
        return "Blank workspace".into();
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

        let wt_path = create_worktree_at(&project, &project, &base.join("worktrees"));
        let wt_path = wt_path.unwrap();
        assert!(wt_path.join(".gx/run.json").is_file(), "untracked run config is copied");
        assert_eq!(project_of(&wt_path), project);
        assert!(place_label(&wt_path).starts_with("proj › task-"));

        let tasks = list_worktrees(&project);
        assert_eq!(tasks.len(), 1);
        let wt = tasks[0].clone();
        assert!(wt.branch.starts_with("gx/task-"));
        assert_eq!(wt.base.as_deref(), Some("main"), "the branch it came from is remembered");
        assert!(!wt.has_work());

        // The chat gets a title: the branch is named after it.
        let renamed = rename_task_branch(&project, &wt.branch, "Change the A file!").unwrap();
        assert_eq!(renamed, "gx/change-the-a-file");
        assert_eq!(current_branch(&wt.path).as_deref(), Some("gx/change-the-a-file"));

        // The agent changes a file without committing.
        std::fs::write(wt.path.join("a.txt"), "two\n").unwrap();
        let wt = list_worktrees(&project).remove(0);
        assert_eq!(wt.branch, "gx/change-the-a-file");
        assert_eq!(wt.base.as_deref(), Some("main"), "the base survives the rename");
        assert_eq!(wt.uncommitted, 1);

        // Apply refuses while the project has uncommitted changes, and leaves them be.
        std::fs::write(project.join(".gitignore"), ".gx/\nmine\n").unwrap();
        let err = merge_worktree(&project, &wt, "Change a").unwrap_err();
        assert!(err.contains("uncommitted changes"), "{err}");
        assert_eq!(std::fs::read_to_string(project.join(".gitignore")).unwrap(), ".gx/\nmine\n");
        sh(&project, &["commit", "-qam", "mine"]);

        // Apply refuses when the project moved to another branch.
        sh(&project, &["checkout", "-q", "-b", "other"]);
        let err = merge_worktree(&project, &wt, "Change a").unwrap_err();
        assert!(err.contains("Switch back to main"), "{err}");
        sh(&project, &["checkout", "-q", "main"]);

        // Apply commits what the worktree changed and merges it.
        let msg = merge_worktree(&project, &wt, "Change a").unwrap();
        assert!(msg.starts_with("Applied"), "{msg}");
        let merged = std::fs::read_to_string(project.join("a.txt")).unwrap();
        assert_eq!(merged.replace("\r\n", "\n"), "two\n");
        let wt = list_worktrees(&project).remove(0);
        assert!(!wt.has_work(), "nothing left to apply");

        // Clearing an applied copy needs no backup.
        let msg = remove_worktree(&project, &wt).unwrap();
        assert_eq!(msg, "Cleared.");
        assert!(list_worktrees(&project).is_empty());
        assert!(git(&project, &["rev-parse", "--verify", &wt.branch]).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn discard_keeps_a_backup() {
        let base = std::env::temp_dir().join(format!("gx-shell-discard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        sh(&project, &["init", "-q", "-b", "main"]);
        sh(&project, &["config", "user.email", "t@t"]);
        sh(&project, &["config", "user.name", "t"]);
        std::fs::write(project.join("a.txt"), "one\n").unwrap();
        sh(&project, &["add", "-A"]);
        sh(&project, &["commit", "-qm", "init"]);

        let path = create_worktree_at(&project, &project, &base.join("worktrees")).unwrap();
        std::fs::write(path.join("a.txt"), "edited\n").unwrap();
        std::fs::write(path.join("new.txt"), "untracked\n").unwrap();
        sh(&path, &["add", "a.txt"]);
        let wt = list_worktrees(&project).remove(0);
        assert_eq!(wt.uncommitted, 2);

        let msg = remove_worktree(&project, &wt).unwrap();
        let backup = msg.rsplit(' ').next().unwrap();
        assert!(backup.starts_with("refs/gx/discarded/"), "{msg}");
        assert!(!path.exists());
        // Both the edit and the untracked file are in the backup.
        assert_eq!(git(&project, &["show", &format!("{backup}:a.txt")]).unwrap(), "edited\n");
        assert_eq!(git(&project, &["show", &format!("{backup}:new.txt")]).unwrap(), "untracked\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn branch_slugs() {
        assert_eq!(branch_slug("Fix the login redirect!"), "fix-the-login-redirect");
        assert_eq!(branch_slug("  --Añadir modo oscuro  "), "a-adir-modo-oscuro");
        assert_eq!(branch_slug("✨"), "");
        let long = branch_slug("Refactor the entire authentication module to use the new session store");
        assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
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
    fn monograms() {
        assert_eq!(monogram("gx", Path::new("/a/gx")), "Gx");
        assert_eq!(monogram("my-app › task-1x", Path::new("/w/task-1x")), "MA");
        assert_eq!(monogram("me@box · site", Path::new("/srv/site")), "Si");
        assert_eq!(monogram("", Path::new("/a/k&t")), "KT");
    }

    #[test]
    fn base36_works() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
    }
}
