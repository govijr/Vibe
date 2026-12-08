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

mod agent_inbox;
mod automation;
mod cycler;
mod git;
mod helpers;
mod motion;
mod persist;
mod projects;
mod switcher_view;
mod view;
mod workspaces;
mod navigation;
mod external_worktrees;
mod storage;
mod storage_view;

#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    div, prelude::*, px as gpx, AnyElement, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseMoveEvent, SharedString, Subscription, Task, Window,
};

use crate::{
    session::{Saved, SavedNode, SavedView},
    theme::{px, rgb, rgba},
    inbox,
    app_state::{load_state, save_state, save_workspace, set_sidebar_pinned, set_sidebar_width, sidebar_pinned, sidebar_width, Sidebar},
    chat::{Gx, Status},
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, line_icon, menu_row},
};

use git::*;
pub(crate) use git::{branch_worktree, checkouts, create_worktree, project_of};
use git::sweep_branch_worktrees;
use helpers::*;
pub(crate) use motion::LayoutMotion;
use external_worktrees::{ExternalWorktree, WorktreeSource};
pub(crate) use helpers::workspace_label;

/// What a `Gx` asks of the window around it.
pub enum ShellEvent {
    Navigate { back: bool },
    ToggleSwitcher,
    ToggleSwitcherAt(gpui::Bounds<gpui::Pixels>),
    /// The agent inbox: every conversation's state, the ones that want you first.
    ToggleInbox,
    /// Something else is opening in the inbox's place.
    CloseInbox,
    /// A workspace's focused conversation changed; pinned history follows it.
    ChatFocusChanged,
    OpenPane(crate::chat::PaneKind),
    /// A toolbar button or its shortcut: show the pane, or put it away.
    TogglePane(crate::chat::PaneKind),
    OpenSearchHit(crate::code_search::Hit),
    OpenHistoryChat { agent: String, session: String, cwd: String, split: Option<u64> },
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
    /// The workspace's own chat moved to another checkout (a worktree on
    /// another branch); the chats split off beside it stay where they are.
    FolderChanged(PathBuf),
    /// A pane left a folder (moved to another checkout, or closed): the
    /// branch worktrees no pane is in any more can go.
    LeftFolder,
    /// A sidebar was pinned or unpinned: the panes make room or take it back.
    PinsChanged,
    /// The top bar icon preference changed: every pane must redraw.
    TopbarIconsChanged,
    TextSizeChanged(f32),
    /// The look or the custom colours changed, maybe mid-drag in the colour
    /// picker: every pane takes it at once.
    ThemeChanged(crate::theme::Appearance, crate::theme::Palette),
    /// The storage manager: worktrees, build output and caches.
    OpenStorage,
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
    fn managed(&self) -> bool {
        worktrees_root().is_some_and(|root| self.path.starts_with(root.canonicalize().unwrap_or(root)))
    }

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
#[derive(Clone)]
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

    /// Split a pane and share each run of same-direction splits evenly.
    /// Manual divider positions remain intact until another pane is added.
    pub(crate) fn split_evenly(&mut self, at: u64, axis: Axis, new: u64) {
        if !self.contains(at) { return; }
        self.split(at, axis, new);
        self.equalize();
        self.independent_grid_columns();
    }

    fn axis_units(&self, axis: Axis) -> usize {
        match self {
            Node::Split { axis: direction, a, b, .. } if *direction == axis => a.axis_units(axis) + b.axis_units(axis),
            _ => 1,
        }
    }

    fn equalize(&mut self) {
        if let Node::Split { axis, ratio, a, b } = self {
            a.equalize();
            b.equalize();
            let left = a.axis_units(*axis);
            let right = b.axis_units(*axis);
            *ratio = left as f32 / (left + right) as f32;
        }
    }

    /// A regular two-by-two grid can be expressed as columns of rows or
    /// rows of columns. The latter lets the two vertical dividers move
    /// independently, without changing the panes' positions.
    pub(crate) fn independent_grid_columns(&mut self) {
        if let Node::Split { a, b, .. } = self {
            a.independent_grid_columns();
            b.independent_grid_columns();
        }
        let Node::Split { axis: Axis::Row, ratio, a, b } = self else { return };
        let (Node::Split { axis: Axis::Column, ratio: top_a, a: a_top, b: a_bottom },
             Node::Split { axis: Axis::Column, ratio: top_b, a: b_top, b: b_bottom }) = (&**a, &**b) else { return };
        if (top_a - top_b).abs() > 0.001 || !matches!(**a_top, Node::Leaf(_)) || !matches!(**a_bottom, Node::Leaf(_))
            || !matches!(**b_top, Node::Leaf(_)) || !matches!(**b_bottom, Node::Leaf(_)) { return; }
        *self = Node::Split {
            axis: Axis::Column,
            ratio: *top_a,
            a: Box::new(Node::Split { axis: Axis::Row, ratio: *ratio, a: a_top.clone(), b: b_top.clone() }),
            b: Box::new(Node::Split { axis: Axis::Row, ratio: *ratio, a: a_bottom.clone(), b: b_bottom.clone() }),
        };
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
        if let Node::Split { axis, ratio, a, b } = self {
            match path.split_first() {
                None => {
                    let min = (0.5 / (a.axis_units(*axis) + b.axis_units(*axis)) as f32).min(0.15);
                    *ratio = r.clamp(min, 1. - min);
                }
                Some((false, rest)) => a.set_ratio(rest, r),
                Some((true, rest)) => b.set_ratio(rest, r),
            }
        }
    }

    /// Put the leaves `x` and `y` in each other's places.
    pub(crate) fn swap(&mut self, x: u64, y: u64) {
        if x == y {
            return;
        }
        match self {
            Node::Leaf(id) => {
                if *id == x {
                    *id = y;
                } else if *id == y {
                    *id = x;
                }
            }
            Node::Split { a, b, .. } => {
                a.swap(x, y);
                b.swap(x, y);
            }
        }
    }

    pub(crate) fn layout(&self, area: Rect, path: &mut Vec<bool>, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => panes.push((*id, area)),
            Node::Split { axis, ratio, a, b } => {
                let (ra, rb, line) = match axis {
                    Axis::Row => {
                        let (left, right) = (a.axis_units(*axis), b.axis_units(*axis));
                        let content = (area.w - GAP * (left + right - 1) as f32).max(0.);
                        let wa = (content * ratio + GAP * (left - 1) as f32).round();
                        (
                            Rect { w: wa, ..area },
                            Rect { x: area.x + wa + GAP, w: area.w - wa - GAP, ..area },
                            Rect { x: area.x + wa, w: GAP, ..area },
                        )
                    }
                    Axis::Column => {
                        let (top, bottom) = (a.axis_units(*axis), b.axis_units(*axis));
                        let content = (area.h - GAP * (top + bottom - 1) as f32).max(0.);
                        let ha = (content * ratio + GAP * (top - 1) as f32).round();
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

/// Drawing order for window-wide overlays (the switcher, the workspace
/// cards). Deferred draws paint after the normal tree, so the overlays are
/// deferred too; above the sidebars and drag handles, so they cover them.
const OVERLAY_PRIORITY: usize = 8;

pub struct Shell {
    navigation: navigation::History,
    views: Vec<View>,
    next_id: u64,
    layout: Node,
    /// The pane the keyboard and the switcher act on.
    focused: u64,
    /// The focused pane fills the window.
    zoomed: bool,
    /// A divider being dragged.
    dragging: Option<(Vec<bool>, Axis, Rect)>,
    /// A sidebar's right edge being dragged, and where that sidebar starts
    /// in the window.
    sidebar_drag: Option<(Sidebar, f32)>,
    switcher: bool,
    switcher_anchor: Option<gpui::Bounds<gpui::Pixels>>,
    /// The agent inbox's sidebar, while it's open.
    inbox: Option<inbox::Inbox>,
    /// How many conversations want you, as of the last change seen.
    attention: usize,
    agent_states: HashMap<inbox::Id, inbox::AgentState>,
    agent_alert: Option<(u64, inbox::Id, inbox::AgentState, String, String)>,
    alert_serial: u64,
    machine: Option<crate::remote::Host>,
    machine_menu: bool,
    folder_actions: Option<PathBuf>,
    saved_hosts: Vec<crate::remote::Host>,
    remote_projects: HashMap<String, Vec<PathBuf>>,
    /// Projects opened before, most recent first; kept in ~/.gx/projects.
    projects: Vec<PathBuf>,
    /// Each git project's task worktrees, read when the switcher opens.
    tasks: HashMap<PathBuf, Vec<Worktree>>,
    external_worktrees: Vec<ExternalWorktree>,
    worktree_scan: u64,
    worktree_loading: bool,
    external_loading: bool,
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
    /// The storage manager, while it's open, and what it last found.
    storage: storage::Storage,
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

/// One row of the workspace switcher, for Vibe Host's phone clients.
pub(crate) struct SwitcherEntry {
    pub path: PathBuf,
    /// "folder", "worktree", "codex" or "claude".
    pub kind: &'static str,
    /// The folder a worktree belongs to.
    pub project: Option<PathBuf>,
    pub branch: Option<String>,
}

/// What the switcher lists under Folders and Worktrees, read from disk the
/// same way: saved folders, gx's worktrees of each, then Codex and Claude
/// worktrees. Runs git, so call it off the UI thread.
pub(crate) fn switcher_entries() -> Vec<SwitcherEntry> {
    let folders = load_projects();
    let branch = |path: &Path| current_branch(path);
    let mut out: Vec<SwitcherEntry> = folders
        .iter()
        .map(|path| SwitcherEntry { path: path.clone(), kind: "folder", project: None, branch: branch(path) })
        .collect();
    let external = external_worktrees::discover(&folders);
    for folder in &folders {
        for tree in registered_worktrees(folder) {
            if is_branch_worktree(&tree.path) || external.iter().any(|e| e.tree.path == tree.path) {
                continue;
            }
            out.push(SwitcherEntry { path: tree.path, kind: "worktree", project: Some(folder.clone()),
                branch: (tree.branch != "detached").then_some(tree.branch) });
        }
    }
    for entry in external {
        out.push(SwitcherEntry {
            path: entry.tree.path,
            kind: match entry.source { WorktreeSource::Codex => "codex", WorktreeSource::Claude => "claude" },
            project: Some(entry.project),
            branch: (entry.tree.branch != "detached").then_some(entry.tree.branch),
        });
    }
    out
}
