//! The workbench side panel: source control (stage, commit, push) and a
//! file tree with an editor.
//!
//! Git runs as the `git` command in the background; the panel polls it
//! while it's open so the lists follow the agent's edits.

mod automation;
mod branches;
mod code_edit;
mod commit_message;
mod diff;
mod doc_view;
mod find;
pub(crate) mod fs;
pub(crate) mod git;
mod panel;
mod publish;
mod tabs;
pub(crate) use tabs::NavigationTab;
mod tree;
mod turn_diff;
mod view;
mod widgets;

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime},
};

use gpui::{
    div, prelude::*, relative, svg, AnyElement, Context, ElementId, FontStyle, FontWeight, HighlightStyle,
    Hsla, InteractiveText, MouseButton, MouseDownEvent, ScrollHandle, SharedString, StrikethroughStyle,
    StyledText, ExternalPaths,
};

use crate::{
    compose,
    editor::{CodeElement, Editor, PromptElement},
    file_icons,
    md,
    theme::{px, rgb, rgba},
    chat::{token_style, Gx},
    ui::{ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED},
};

use diff::*;
use fs::*;
use git::*;
pub(crate) use git::parse_diff;
pub(crate) use turn_diff::counts as diff_counts;
use tree::*;
pub(crate) use tree::media_kind_for;
use widgets::*;

#[derive(Clone)]
struct DraggedTreeItem { path: String }

impl gpui::Render for DraggedTreeItem {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_3().py_1().rounded_md().bg(rgb(0xffffff)).shadow_lg()
            .text_size(px(12.)).child(file_name(&self.path).to_string())
    }
}

pub(crate) const ADD_FG: u32 = 0x2d6a3e;
pub(crate) const DEL_FG: u32 = 0x9b2c2c;
const MOD_FG: u32 = 0x895503;
/// Files bigger than this open as a note instead of in the editor.
const EDIT_MAX_BYTES: usize = 2_000_000;
/// Images can be larger than source files while still being reasonable to preview.
const MEDIA_PREVIEW_MAX_BYTES: usize = 20_000_000;
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);
/// How often an open remote file is checked for changes on the host.
const REMOTE_FOLLOW_EVERY: Duration = Duration::from_secs(3);
const FILE_TREE_CHECK_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoSave {
    #[default]
    OnNavigation,
    AfterDelay,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Indentation {
    #[default]
    Detect,
    TwoSpaces,
    FourSpaces,
    Tabs,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct EditorSettings {
    pub auto_save: AutoSave,
    pub line_numbers: bool,
    pub auto_pairs: bool,
    pub word_wrap: bool,
    pub indentation: Indentation,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { auto_save: AutoSave::default(), line_numbers: true, auto_pairs: true, word_wrap: false, indentation: Indentation::default() }
    }
}

impl gpui::Global for EditorSettings {}

impl EditorSettings {
    pub fn load() -> Self {
        crate::app_state::load_state("editor.json").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn persist(self) {
        if let Ok(json) = serde_json::to_string_pretty(&self) {
            crate::app_state::save_state("editor.json", &json);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Changes,
    Files,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Change {
    pub path: String,
    /// M modified, A added, D deleted, R renamed, ? untracked.
    pub status: char,
    pub staged: bool,
    pub added: usize,
    pub removed: usize,
}

impl Change {
    fn key(&self) -> String {
        key(self.staged, &self.path)
    }
}

fn key(staged: bool, path: &str) -> String {
    format!("{}:{path}", if staged { 's' } else { 'u' })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Hunk,
    Add,
    Del,
    Ctx,
}

#[derive(Clone)]
pub struct DiffLine {
    kind: LineKind,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
}

#[derive(Clone)]
struct DiffCell {
    kind: LineKind,
    number: usize,
    text: String,
}

#[derive(Clone)]
enum DiffRow {
    Hunk(String),
    Sides { old: Option<DiffCell>, new: Option<DiffCell> },
}

#[derive(Clone, Copy)]
pub(crate) enum MediaKind {
    Image(gpui::ImageFormat),
    Audio,
    Video,
}

/// Both sides of an image's diff, drawn in place of git's "Binary file".
pub(crate) struct DiffImages {
    /// The change these belong to (`Change::key`).
    key: String,
    old: Option<DiffImage>,
    new: Option<DiffImage>,
}

/// One side of an image diff.
pub(crate) struct DiffImage {
    image: Arc<gpui::Image>,
    bytes: usize,
    /// Its width and height in pixels, when the format says so cheaply.
    size: Option<(f32, f32)>,
}

enum MediaPreview {
    Image { image: std::sync::Arc<gpui::Image>, bytes: usize },
    External { kind: MediaKind },
    Font { family: String },
}

#[derive(Default)]
struct Status {
    repo: bool,
    branch: String,
    upstream: bool,
    has_remote: bool,
    has_commits: bool,
    ahead: usize,
    behind: usize,
    changes: Vec<Change>,
}

#[derive(Clone)]
struct Node {
    name: String,
    path: String,
    dir: bool,
    children: Vec<Node>,
}

#[derive(Clone)]
enum ChangeRow {
    Section(bool, usize),
    Directory(bool, Node, usize),
    File(usize, usize),
}

fn change_rows(status: &Status, collapsed: &HashSet<String>) -> Vec<ChangeRow> {
    let mut rows = Vec::new();
    for staged in [true, false] {
        let indices: HashMap<&str, usize> = status.changes.iter().enumerate()
            .filter(|(_, c)| c.staged == staged).map(|(i, c)| (c.path.as_str(), i)).collect();
        if indices.is_empty() { continue; }
        rows.push(ChangeRow::Section(staged, indices.len()));
        if collapsed.contains(&key(staged, "")) { continue; }
        let paths: Vec<&str> = indices.keys().copied().collect();
        let tree = compact(build_tree(&paths));
        let mut flattened = Vec::new();
        flatten(&tree, 0, &|n| !collapsed.contains(&key(staged, &n.path)), &mut flattened);
        for (node, depth) in flattened {
            if node.dir {
                rows.push(ChangeRow::Directory(staged, Node { name: node.name.clone(), path: node.path.clone(), dir: true, children: Vec::new() }, depth));
            } else if let Some(&index) = indices.get(node.path.as_str()) {
                rows.push(ChangeRow::File(index, depth));
            }
        }
    }
    rows
}

fn visible_change_rows(rows: &[ChangeRow], collapsed: &HashSet<String>) -> Vec<ChangeRow> {
    let mut visible = Vec::new();
    let mut section_closed = false;
    let mut hidden_depth: Option<usize> = None;
    for row in rows {
        match row {
            ChangeRow::Section(staged, _) => {
                section_closed = collapsed.contains(&key(*staged, ""));
                hidden_depth = None;
                visible.push(row.clone());
            }
            ChangeRow::Directory(staged, node, depth) => {
                if section_closed { continue; }
                if hidden_depth.is_some_and(|d| *depth > d) { continue; }
                hidden_depth = collapsed.contains(&key(*staged, &node.path)).then_some(*depth);
                visible.push(row.clone());
            }
            ChangeRow::File(_, depth) => {
                if !section_closed && !hidden_depth.is_some_and(|d| *depth > d) {
                    hidden_depth = None;
                    visible.push(row.clone());
                }
            }
        }
    }
    visible
}

struct FileMenu {
    path: String,
    directory: bool,
    position: gpui::Point<gpui::Pixels>,
}

#[derive(Clone, Copy)]
enum FileMenuAction {
    NewFile,
    NewFolder,
    Rename,
    Delete,
    CopyPath,
    CopyRelativePath,
    Reveal,
    Refresh,
}

#[derive(Clone, PartialEq, Eq)]
pub enum FileNameEdit {
    NewFile(String),
    NewFolder(String),
    Rename(String),
    /// A branch made from the current one, then switched to.
    NewBranch,
}

impl FileNameEdit {
    pub fn title(&self) -> &'static str {
        match self {
            Self::NewFile(_) => "New file",
            Self::NewFolder(_) => "New folder",
            Self::Rename(_) => "Rename",
            Self::NewBranch => "New branch",
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum FileChange {
    Create { path: String, directory: bool },
    Rename { from: String, to: String },
    Delete(String),
}

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn named_child(parent: &str, name: &str) -> Result<String, String> {
    if name.trim().is_empty() || matches!(name, "." | "..") || name.eq_ignore_ascii_case(".git")
        || name.contains('/') || name.chars().any(char::is_control)
        || (cfg!(windows) && (name.ends_with([' ', '.']) || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])))
    {
        return Err("Enter a single valid file or folder name.".into());
    }
    Ok(if parent.is_empty() { name.into() } else { format!("{parent}/{name}") })
}

fn path_within(path: &str, ancestor: &str) -> bool {
    path == ancestor || path.strip_prefix(ancestor).is_some_and(|tail| tail.starts_with('/'))
}

struct Viewed {
    path: String,
    lang: String,
    /// Why the file can't be edited here, if it can't.
    note: Option<String>,
}

#[derive(Clone, Copy)]
pub enum CodeCmd {
    Comment,
    BlockComment,
    Indent,
    Outdent,
    MoveUp,
    MoveDown,
    CopyUp,
    CopyDown,
    DeleteLines,
    LineBelow,
    LineAbove,
    SelectLine,
    NextOccurrence,
}

/// What the main pane shows instead of the conversation.
pub enum Doc {
    Tool(crate::docks::Tool),
    Diff { change: Change, lines: Vec<DiffLine> },
    File,
    /// What one agent turn changed, from its checkpoints.
    TurnDiff(TurnDiff),
}

/// A branch in the branch menu.
pub struct BranchItem {
    pub name: String,
    /// The folder it's checked out in, when that isn't this pane's.
    pub elsewhere: Option<PathBuf>,
}

/// The files one turn changed, and which of them is showing.
pub struct TurnDiff {
    pub turn: usize,
    pub files: Vec<(Change, Vec<DiffLine>)>,
    pub selected: usize,
    pub displayed: Vec<String>,
}

#[derive(Default)]
pub struct Workbench {
    /// The branch menu beside the folder name, with the branches it lists.
    pub branch_menu: Option<Vec<BranchItem>>,
    /// The branch menu hangs from the Changes tab's branch button, not the
    /// one by the prompt.
    pub branch_menu_in_panel: bool,
    /// Whether this folder is a linked worktree rather than the project's
    /// own checkout; None until the first look.
    pub linked_worktree: Option<bool>,
    /// A diff or file open in the main pane, over the conversation.
    pub doc: Option<Doc>,
    agent_tab_closed: bool,
    pub(crate) view_switcher_open: bool,
    pub find: Editor,
    pub replace: Editor,
    pub find_open: bool,
    pub replace_open: bool,
    pub editing_find: bool,
    pub editing_replace: bool,
    find_case: bool,
    publish_open: bool,
    pub repo_name: Editor,
    pub editing_repo: bool,
    public: bool,
    diff_scroll: gpui::UniformListScrollHandle,
    /// The open diff's images, once read, when it's an image.
    diff_images: Option<DiffImages>,
    changes_scroll: gpui::UniformListScrollHandle,
    change_rows: Arc<Vec<ChangeRow>>,
    all_change_rows: Vec<ChangeRow>,
    change_count: usize,
    pub open: bool,
    pub tab: Option<Tab>,
    repo: Option<bool>,
    status: Status,
    expanded: HashSet<String>,
    diffs: HashMap<String, Vec<DiffLine>>,
    collapsed: HashSet<String>,
    pub message: Editor,
    pub editing_message: bool,
    /// The agent is writing the commit message.
    pub writing_message: bool,
    confirm: Option<String>,
    commit_menu: bool,
    busy: bool,
    polling: bool,
    last_poll: Option<Instant>,
    notice: Option<(String, Instant)>,
    tree: Option<Vec<Node>>,
    file_rows: Arc<Vec<(Node, usize)>>,
    files_scroll: gpui::UniformListScrollHandle,
    /// A remote Files tree's entries, kept to add folders listed later.
    tree_paths: Vec<String>,
    /// Folders the Files tree lists only in part ("" for the top level);
    /// on a remote host, opening one lists the rest of it.
    tree_partial: HashSet<String>,
    /// Folders being listed on their own now.
    tree_loading_dirs: HashSet<String>,
    tree_dirs: Option<Arc<TreeDirectories>>,
    last_tree_check: Option<Instant>,
    file_menu: Option<FileMenu>,
    pub(crate) file_error: Option<String>,
    pub(crate) file_busy: bool,
    tree_revision: u64,
    dirs_open: HashSet<String>,
    pub file: FileBuffer,
    file_tabs: BTreeMap<u64, FileBuffer>,
    next_file_id: u64,
    file_epoch: u64,
    file_tab_scroll: ScrollHandle,
    pub editing_code: bool,
    last_disk_check: Option<Instant>,
    /// Checking whether the open remote file changed on the host.
    following: bool,
    /// The remote host stopped answering; set until a poll gets through,
    /// so the outage is reported once rather than on every poll.
    offline: Option<String>,
    /// The last fingerprint of a remote folder outside git (see
    /// [`Directory::remote_tree_fingerprint`]).
    tree_fingerprint: Option<String>,
    loading_tree: bool,
    /// The file list was asked for since the folder last changed.
    tree_requested: bool,
    file_request: u64,
}

#[derive(Default)]
pub struct FileBuffer {
    id: u64,
    viewing: Option<Viewed>,
    media_preview: Option<MediaPreview>,
    markdown_preview: bool,
    pub code: Editor,
    saved: String,
    code_scroll: ScrollHandle,
    mtime: Option<SystemTime>,
    remote_save: Option<RemoteSave>,
    save_conflict: bool,
    save_due: Option<Instant>,
    close_when_saved: bool,
}

struct RemoteSave {
    result: mpsc::Receiver<(String, Result<(), String>)>,
    quiet: bool,
}

impl FileBuffer {
    fn path(&self) -> Option<&str> {
        self.viewing.as_ref().map(|file| file.path.as_str())
    }

    fn dirty(&self) -> bool {
        self.viewing.as_ref().is_some_and(|file| file.note.is_none()) && self.code.text != self.saved
    }

    fn auto_save_ready(&self, now: Instant) -> bool {
        self.save_due.is_some_and(|due| now >= due)
            && self.remote_save.is_none()
            && self.code.ime_marked().is_none()
    }

    fn save(&mut self, dir: &Directory, quiet: bool) -> Option<String> {
        if self.remote_save.is_some() {
            return None;
        }
        self.save_due = None;
        if !self.dirty() || (quiet && self.save_conflict) {
            return None;
        }
        let v = self.viewing.as_ref()?;
        if dir.host.is_some() {
            let (dir, rel) = (dir.clone(), v.path.clone());
            let (before, after) = (self.saved.clone(), self.code.text.clone());
            let (tx, rx) = mpsc::channel();
            self.remote_save = Some(RemoteSave { result: rx, quiet });
            std::thread::spawn(move || {
                let result = dir.write_remote_file(&rel, before, &after);
                let _ = tx.send((after, result));
            });
            return (!quiet).then(|| "Saving to remote host…".into());
        }
        let path = dir.path.join(&v.path);
        let name = file_name(&v.path);
        match save_local_file(&path, self.saved.as_bytes(), self.code.text.as_bytes()) {
            Ok(true) => {
                self.save_conflict = false;
                self.saved.clone_from(&self.code.text);
                self.mtime = mtime(&path);
                (!quiet).then(|| format!("Saved {name}"))
            }
            Ok(false) => {
                self.save_conflict = true;
                Some(format!("{name} changed on disk. Copy your edits and reload to review the changes."))
            }
            Err(e) => Some(format!("Couldn't save {name}: {e}")),
        }
    }

    fn poll_save(&mut self, notice: &mut Option<String>) -> bool {
        let Some(save) = &self.remote_save else { return false };
        let message = match save.result.try_recv() {
            Ok((text, Ok(()))) => {
                self.save_conflict = false;
                self.saved = text;
                (!save.quiet).then(|| "Saved to remote host".into())
            }
            Ok((_, Err(error))) => {
                self.save_conflict = error.contains("The file changed on the host.");
                Some(error)
            }
            Err(mpsc::TryRecvError::Disconnected) => Some("The remote save stopped unexpectedly".into()),
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        if message.is_some() {
            *notice = message;
        }
        self.remote_save = None;
        true
    }
}

impl Workbench {
    /// The file open in the editor, relative to the workspace.
    pub fn viewing_path(&self) -> Option<&str> {
        matches!(self.doc, Some(Doc::File)).then_some(())?;
        self.file.viewing.as_ref().map(|v| v.path.as_str())
    }

    fn tab(&self) -> Tab {
        self.tab.unwrap_or(Tab::Changes)
    }

    pub fn change_count(&self) -> usize {
        self.change_count
    }

    /// Stop typing into any of the workbench's fields.
    pub fn blur(&mut self) {
        self.editing_message = false;
        self.editing_code = false;
        self.editing_find = false;
        self.editing_replace = false;
        self.editing_repo = false;
    }

    /// The find, replace or repository-name field, when one has the keyboard.
    pub fn field(&mut self) -> Option<&mut Editor> {
        if self.editing_find {
            Some(&mut self.find)
        } else if self.editing_replace {
            Some(&mut self.replace)
        } else if self.editing_repo {
            Some(&mut self.repo_name)
        } else {
            None
        }
    }

    pub fn field_ref(&self) -> Option<&Editor> {
        if self.editing_find {
            Some(&self.find)
        } else if self.editing_replace {
            Some(&self.replace)
        } else if self.editing_repo {
            Some(&self.repo_name)
        } else {
            None
        }
    }

    /// Where the find query occurs in the open file.
    fn matches(&self) -> Vec<std::ops::Range<usize>> {
        let q = &self.find.text;
        if q.is_empty() || !self.find_open {
            return Vec::new();
        }
        let (hay, needle) = if self.find_case {
            (self.file.code.text.clone(), q.clone())
        } else {
            (self.file.code.text.to_ascii_lowercase(), q.to_ascii_lowercase())
        };
        hay.match_indices(&needle).take(5000).map(|(i, m)| i..i + m.len()).collect()
    }

    fn dirty(&self) -> bool {
        matches!(self.doc, Some(Doc::File)) && self.file.dirty()
    }

    fn schedule_save(&mut self, mode: AutoSave, now: Instant) {
        self.file.save_due = (mode == AutoSave::AfterDelay && matches!(self.doc, Some(Doc::File)))
            .then(|| now + AUTO_SAVE_DELAY);
    }

    fn files(&self) -> impl Iterator<Item = &FileBuffer> {
        self.file_tabs.range(..self.file.id).map(|(_, file)| file)
            .chain(std::iter::once(&self.file).filter(|file| file.viewing.is_some()))
            .chain(self.file_tabs.range(self.file.id..).map(|(_, file)| file))
    }

    fn files_mut(&mut self) -> impl Iterator<Item = &mut FileBuffer> {
        std::iter::once(&mut self.file).chain(self.file_tabs.values_mut())
    }

    fn file_by_path(&self, path: &str) -> Option<u64> {
        self.files().find(|file| file.path() == Some(path)).map(|file| file.id)
    }

    fn file_by_id_mut(&mut self, id: u64) -> Option<&mut FileBuffer> {
        if self.file.id == id && self.file.viewing.is_some() {
            Some(&mut self.file)
        } else {
            self.file_tabs.get_mut(&id)
        }
    }

    fn select_file(&mut self, id: u64) -> bool {
        if self.file.id == id && self.file.viewing.is_some() {
            return true;
        }
        let Some(file) = self.file_tabs.remove(&id) else { return false };
        let mut previous = std::mem::replace(&mut self.file, file);
        if previous.viewing.is_some() {
            previous.code.selecting = false;
            previous.code.ime_unmark();
            self.file_tabs.insert(previous.id, previous);
        }
        true
    }
}
