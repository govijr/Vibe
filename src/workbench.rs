//! The workbench side panel: source control (stage, commit, push) and a
//! file tree with an editor.
//!
//! Git runs as the `git` command in the background; the panel polls it
//! while it's open so the lists follow the agent's edits.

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
    StyledText,
};

use crate::{
    compose,
    editor::{CodeElement, Editor, PromptElement},
    file_icons, md,
    theme::{px, rgb, rgba},
    token_style, Gx, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED,
};

const ADD_FG: u32 = 0x2d6a3e;
const DEL_FG: u32 = 0x9b2c2c;
const MOD_FG: u32 = 0x895503;
/// Files bigger than this open as a note instead of in the editor.
const EDIT_MAX_BYTES: usize = 2_000_000;
/// Images can be larger than source files while still being reasonable to preview.
const MEDIA_PREVIEW_MAX_BYTES: usize = 20_000_000;
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);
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
        Self { auto_save: AutoSave::default(), line_numbers: true, auto_pairs: true, word_wrap: true, indentation: Indentation::default() }
    }
}

impl gpui::Global for EditorSettings {}

impl EditorSettings {
    pub fn load() -> Self {
        crate::load_state("editor.json").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn persist(self) {
        if let Ok(json) = serde_json::to_string_pretty(&self) {
            crate::save_state("editor.json", &json);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Changes,
    Files,
}

#[derive(Clone)]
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

enum MediaPreview {
    Image { image: std::sync::Arc<gpui::Image>, bytes: usize },
    External { kind: MediaKind },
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

struct Node {
    name: String,
    path: String,
    dir: bool,
    children: Vec<Node>,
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

enum FileChange {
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
    Diff { change: Change, lines: Vec<DiffLine> },
    File,
}

#[derive(Default)]
pub struct Workbench {
    /// The branch menu beside the folder name, with the branches it lists.
    pub branch_menu: Option<Vec<String>>,
    /// A diff or file open in the main pane, over the conversation.
    pub doc: Option<Doc>,
    agent_tab_closed: bool,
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
    pub open: bool,
    pub tab: Option<Tab>,
    repo: Option<bool>,
    status: Status,
    expanded: HashSet<String>,
    diffs: HashMap<String, Vec<DiffLine>>,
    collapsed: HashSet<String>,
    pub message: Editor,
    pub editing_message: bool,
    confirm: Option<String>,
    commit_menu: bool,
    busy: bool,
    polling: bool,
    last_poll: Option<Instant>,
    notice: Option<(String, Instant)>,
    tree: Option<Vec<Node>>,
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
        match write_local_file(&path, self.saved.as_bytes(), self.code.text.as_bytes()) {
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
        let mut seen = HashSet::new();
        self.status.changes.iter().filter(|c| seen.insert(c.path.as_str())).count()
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

/// Returns false if another writer has changed the file since it was opened or saved.
fn write_local_file(path: &Path, before: &[u8], after: &[u8]) -> std::io::Result<bool> {
    let mut current = Vec::with_capacity(before.len());
    std::fs::File::open(path)?.take(before.len() as u64 + 1).read_to_end(&mut current)?;
    if current != before {
        return Ok(false);
    }
    std::fs::write(path, after)?;
    Ok(true)
}

#[derive(Clone, PartialEq, Eq)]
struct Directory {
    path: PathBuf,
    host: Option<crate::remote::Host>,
}

impl Directory {
    fn from_view(view: &Gx) -> Self {
        Self { path: view.workspace.clone(), host: view.remote_host.clone() }
    }

    fn remote(&self, shell: &str, input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        self.host.as_ref().expect("remote directory").output(&crate::remote::in_folder(&self.path, shell), input)
    }

    fn safe_file(rel: &str) -> Result<String, String> {
        if rel.is_empty() || rel.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err("Expected a file inside the workspace.".into());
        }
        Ok(crate::platform::quote_posix(&format!("./{rel}")))
    }

    fn read_file(&self, rel: &str) -> Result<Vec<u8>, String> {
        if self.host.is_some() {
            self.remote(&format!("head -c {} {}", EDIT_MAX_BYTES + 1, Self::safe_file(rel)?), None)
        } else {
            std::fs::read(self.path.join(rel)).map_err(|error| error.to_string())
        }
    }

    fn read_file_preview(&self, rel: &str) -> Result<Vec<u8>, String> {
        let limit = if matches!(media_kind_for(rel), Some(MediaKind::Image(_))) {
            MEDIA_PREVIEW_MAX_BYTES
        } else {
            EDIT_MAX_BYTES
        };
        if self.host.is_some() {
            self.remote(&format!("head -c {} {}", limit + 1, Self::safe_file(rel)?), None)
        } else {
            let mut bytes = Vec::with_capacity(limit.min(1024 * 1024));
            std::fs::File::open(self.path.join(rel))
                .map_err(|error| error.to_string())?
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            Ok(bytes)
        }
    }

    fn write_remote_file(&self, rel: &str, before: String, after: &str) -> Result<(), String> {
        let script = remote_save_script(rel, before.len(), before.len() + after.len())?;
        let mut upload = before.into_bytes();
        upload.extend_from_slice(after.as_bytes());
        self.remote(&script, Some(upload)).map(|_| ())
    }

    /// Every file and folder (folders end in `/`), for quick open.
    fn files(&self) -> Result<Vec<String>, String> {
        if self.host.is_none() {
            return Ok(compose::list_project_entries(&self.path, true));
        }
        self.remote_listing("", QUICK_OPEN_LIMIT).map(|listing| listing.paths)
    }

    /// The files and folders in `sub` (a folder of the workspace, or "" for
    /// all of it) on the remote host, at most `limit` of them. In a git
    /// repository it's what git tracks or would (so `.gitignore` is
    /// respected); elsewhere `find`, skipping dependency and build folders.
    fn remote_listing(&self, sub: &str, limit: usize) -> Result<Listing, String> {
        if sub.split('/').any(|part| matches!(part, "" | "." | "..")) && !sub.is_empty() {
            return Err("Expected a folder inside the workspace.".into());
        }
        let folder = if sub.is_empty() { self.path.clone() } else { self.path.join(sub) };
        let host = self.host.as_ref().expect("remote directory");
        let output = host.output(&crate::remote::in_folder(&folder, &remote_listing_script()), None)?;
        let mut listing = parse_remote_listing(&output, limit);
        if !sub.is_empty() {
            let under = |path: String| if path.is_empty() { sub.to_string() } else { format!("{sub}/{path}") };
            listing.paths = listing.paths.into_iter().map(under).collect();
            listing.partial = listing.partial.into_iter().map(under).collect();
        }
        Ok(listing)
    }

    fn change_file(&self, change: &FileChange) -> Result<(), String> {
        if self.host.is_some() {
            return self.remote(&remote_file_change(change)?, None).map(|_| ());
        }
        let local = |relative| self.local_entry(relative);
        match change {
            FileChange::Create { path, directory: true } => std::fs::create_dir(local(path)?),
            FileChange::Create { path, directory: false } => {
                std::fs::OpenOptions::new().write(true).create_new(true).open(local(path)?).map(|_| ())
            }
            FileChange::Rename { from, to } => rename_without_replace(&local(from)?, &local(to)?),
            FileChange::Delete(path) => return trash(&local(path)?),
        }.map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => "An item with that name already exists.".into(),
            _ => e.to_string(),
        })
    }

    fn local_entry(&self, relative: &str) -> Result<PathBuf, String> {
        entry_path(relative)?;
        let root = self.path.canonicalize().map_err(|e| e.to_string())?;
        let parent = root.join(parent_path(relative)).canonicalize().map_err(|e| e.to_string())?;
        if !parent.starts_with(&root) {
            return Err("Expected a folder inside the workspace.".into());
        }
        Ok(parent.join(file_name(relative)))
    }
}

fn entry_path(relative: &str) -> Result<String, String> {
    if relative.split('/').any(|part| part.eq_ignore_ascii_case(".git") || part.contains('\0')
        || (cfg!(windows) && part.contains(['\\', ':'])))
        || !Path::new(relative).components().all(|p| matches!(p, std::path::Component::Normal(_)))
    {
        return Err("Expected a path inside the workspace.".into());
    }
    Directory::safe_file(relative)
}

fn remote_file_change(change: &FileChange) -> Result<String, String> {
    let path = match change {
        FileChange::Create { path, .. } | FileChange::Delete(path) => path,
        FileChange::Rename { from, .. } => from,
    };
    let file = entry_path(path)?;
    // A folder replaced by a symlink must never redirect a workspace mutation.
    let mut parent = parent_path(path);
    let mut guards = String::new();
    while !parent.is_empty() {
        let dir = entry_path(parent)?;
        guards.push_str(&format!("[ -d {dir} ] && [ ! -L {dir} ] || exit 1\n"));
        parent = parent_path(parent);
    }
    let operation = match change {
        FileChange::Create { directory: true, .. } => format!("mkdir {file}"),
        FileChange::Create { directory: false, .. } => format!(
            "if [ -e {file} ] || [ -L {file} ]; then echo 'An item with that name already exists.' >&2; exit 1; fi\nset -C; : > {file}"
        ),
        FileChange::Delete(_) => format!("rm -rf {file}"),
        FileChange::Rename { from, to } => {
            if parent_path(from) != parent_path(to) {
                return Err("Rename keeps the item in its current folder.".into());
            }
            let destination = entry_path(to)?;
            format!(r#"
                if [ -e {destination} ] || [ -L {destination} ]; then
                    echo 'An item with that name already exists.' >&2
                    exit 1
                fi
                if mv -nT --help >/dev/null 2>&1; then
                    mv -nT {file} {destination} || exit
                else
                    mv -n {file} {destination} || exit
                fi
                if [ -e {file} ] || [ -L {file} ]; then
                    echo 'An item with that name already exists.' >&2
                    exit 1
                fi
            "#)
        }
    };
    Ok(format!("{guards}{operation}"))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    // On a case-insensitive volume the two names can refer to the same file.
    let from_name = from.file_name().and_then(|name| name.to_str());
    let to_name = to.file_name().and_then(|name| name.to_str());
    if let (Some(a), Some(b)) = (from_name, to_name)
        && a != b && a.eq_ignore_ascii_case(b)
        && let (Ok(source), Ok(target)) = (from.symlink_metadata(), to.symlink_metadata())
    {
        use std::os::unix::fs::MetadataExt;
        if source.dev() == target.dev() && source.ino() == target.ino() {
            // A second spelling that exists as its own directory entry is a hard link.
            if !std::fs::read_dir(to.parent().unwrap())?.flatten().any(|entry| entry.file_name() == b) {
                return std::fs::rename(from, to);
            }
        }
    }
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |path: &Path| path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let (from, to) = (wide(from), wide(to));
    // MoveFileW fails if another item already occupies the destination.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

fn remote_save_script(rel: &str, before_len: usize, total: usize) -> Result<String, String> {
    let file = Directory::safe_file(rel)?;
    Ok(format!(r#"
            set -e
            file={file}
            [ -f "$file" ] && [ ! -L "$file" ] || {{ printf '%s\n' 'Expected a regular file.' >&2; exit 1; }}
            received= replacement=
            trap 'if [ -n "$received" ]; then rm -f "$received"; fi; if [ -n "$replacement" ]; then rm -f "$replacement"; fi' EXIT
            received=$(mktemp)
            cat > "$received"
            [ "$(wc -c < "$received" | tr -d ' ')" = {total} ] || exit 1
            if ! head -c {before_len} "$received" | cmp -s "$file" -; then
                printf '%s\n' 'The file changed on the host. Copy your edits before reopening it.' >&2
                exit 1
            fi
            replacement=$(mktemp "${{file%/*}}/.gx-save.XXXXXXXX")
            cp -p "$file" "$replacement"
            tail -c +{start} "$received" > "$replacement"
            mv -f "$replacement" "$file"
        "#, start = before_len + 1))
}

// ---------- git ----------

fn git(dir: &Directory, args: &[&str]) -> Result<String, String> {
    if dir.host.is_some() {
        let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
        let raw = dir.remote(&format!("GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 git {args}"), None)?;
        return Ok(String::from_utf8_lossy(&raw).into_owned());
    }
    let out = crate::platform::background_command("git")
        .args(args)
        .current_dir(&dir.path)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "git failed".into() } else { err })
    }
}

fn git_paths(dir: &Directory, args: &[&str], paths: &[String]) -> Result<String, String> {
    let mut all: Vec<&str> = args.to_vec();
    all.push("--");
    all.extend(paths.iter().map(String::as_str));
    git(dir, &all)
}

fn has_head(dir: &Directory) -> bool {
    git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
}

/// `git diff --numstat -z` output as path -> (added, removed).
fn numstat(raw: &str) -> HashMap<String, (usize, usize)> {
    let mut out = HashMap::new();
    let mut fields = raw.split('\0');
    while let Some(rec) = fields.next() {
        let mut f = rec.splitn(3, '\t');
        let (Some(a), Some(d), Some(p)) = (f.next(), f.next(), f.next()) else { continue };
        // Renames leave the path empty and put the old and new names after.
        let path = if p.is_empty() {
            fields.next();
            fields.next().unwrap_or("").to_string()
        } else {
            p.to_string()
        };
        out.insert(path, (a.parse().unwrap_or(0), d.parse().unwrap_or(0)));
    }
    out
}

const STATUS_COMMANDS: &[&[&str]] = &[
    &["rev-parse", "--is-inside-work-tree"],
    &["rev-parse", "--verify", "-q", "HEAD"],
    &["symbolic-ref", "--short", "-q", "HEAD"],
    &["rev-parse", "--short", "HEAD"],
    &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
    &["remote"],
    &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    &["diff", "--cached", "--numstat", "-z"],
    &["diff", "--numstat", "-z"],
];

fn status_script(marker: &str) -> String {
    let mut script = String::from("GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0; export GIT_OPTIONAL_LOCKS GIT_TERMINAL_PROMPT; ");
    for args in STATUS_COMMANDS {
        let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
        script.push_str(&format!(r#"git {args} 2>/dev/null; printf '\000{marker}:%s\000' "$?"; "#));
    }
    script
}

fn parse_status_frames(raw: &[u8], marker: &str) -> Result<Vec<Option<String>>, String> {
    let result = String::from_utf8_lossy(raw);
    let separator = format!("\0{marker}:");
    let mut segments = result.split(&separator);
    let mut text = segments.next().unwrap_or_default();
    let mut values = Vec::with_capacity(STATUS_COMMANDS.len());
    for _ in STATUS_COMMANDS {
        let (code, next) = segments.next().and_then(|segment| segment.split_once('\0'))
            .ok_or("The remote host returned an incomplete Git status.")?;
        values.push((code == "0").then(|| text.to_owned()));
        text = next;
    }
    Ok(values)
}

fn read_status(dir: &Directory) -> Result<Status, String> {
    // Batch the snapshot over one SSH channel. Git status and numstat use
    // NULs for file paths, so each snapshot uses a fresh frame delimiter.
    let snapshot = if dir.host.is_some() {
        let marker = format!("gx-{:016x}", rand::random::<u64>());
        let raw = dir.remote(&status_script(&marker), None)?;
        Some(parse_status_frames(&raw, &marker)?)
    } else {
        None
    };
    let value = |index: usize| match &snapshot {
        Some(values) => values[index].clone(),
        None => git(dir, STATUS_COMMANDS[index]).ok(),
    };
    if value(0).as_deref().map(str::trim) != Some("true") {
        return Ok(Status::default());
    }
    let has_commits = value(1).is_some();
    let branch = value(2).or_else(|| value(3)).unwrap_or_default().trim().to_string();
    let upstream = value(4).is_some();
    let (behind, ahead) = if upstream {
        let raw = value(5).unwrap_or_default();
        let mut n = raw.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (n.next().unwrap_or(0), n.next().unwrap_or(0))
    } else {
        (0, 0)
    };
    let has_remote = value(6).is_some_and(|r| !r.trim().is_empty());
    let raw = value(7).unwrap_or_default();
    let mut changes = Vec::new();
    let mut parts = raw.split('\0').filter(|s| !s.is_empty());
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let (x, y) = (entry.as_bytes()[0] as char, entry.as_bytes()[1] as char);
        let path = entry[3..].to_string();
        if x == 'R' || x == 'C' {
            parts.next(); // the old name
        }
        if x == '?' {
            changes.push(Change { path, status: '?', staged: false, added: 0, removed: 0 });
            continue;
        }
        if x != ' ' && x != '!' {
            let status = match x {
                'C' => 'A',
                'U' => 'M',
                c => c,
            };
            changes.push(Change { path: path.clone(), status, staged: true, added: 0, removed: 0 });
        }
        if y != ' ' && y != '!' {
            let status = if y == 'D' { 'D' } else { 'M' };
            changes.push(Change { path, status, staged: false, added: 0, removed: 0 });
        }
    }
    let staged = numstat(&value(8).unwrap_or_default());
    let unstaged = numstat(&value(9).unwrap_or_default());
    for c in &mut changes {
        let counts = if c.staged { staged.get(&c.path) } else { unstaged.get(&c.path) };
        if let Some((a, d)) = counts {
            (c.added, c.removed) = (*a, *d);
        } else if c.status == '?' && dir.host.is_none() {
            c.added = dir.read_file(&c.path)
                .ok()
                .filter(|b| !b.iter().take(8000).any(|&x| x == 0))
                .map(|b| b.iter().filter(|&&x| x == b'\n').count())
                .unwrap_or(0);
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Status { repo: true, branch, upstream, has_remote, has_commits, ahead, behind, changes })
}

fn read_diff(dir: &Directory, change: &Change) -> Vec<DiffLine> {
    let text = if change.status == '?' {
        // `--no-index` exits 1 when files differ, so read stdout either way.
        if dir.host.is_some() {
            let Ok(path) = Directory::safe_file(&change.path) else { return Vec::new() };
            dir.remote(&format!(r#"git diff --no-index --no-color -- /dev/null {path} || [ "$?" = 1 ]"#), None)
                .map(|out| String::from_utf8_lossy(&out).into_owned()).unwrap_or_default()
        } else {
            crate::platform::background_command("git")
                .args(["diff", "--no-index", "--no-color", "--", "/dev/null", &change.path])
                .current_dir(&dir.path)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default()
        }
    } else if change.staged {
        git(dir, &["diff", "--cached", "--no-color", "--", &change.path]).unwrap_or_default()
    } else {
        git(dir, &["diff", "--no-color", "--", &change.path]).unwrap_or_default()
    };
    parse_diff(&text)
}

fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let (mut old, mut new) = (0usize, 0usize);
    let mut in_hunk = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            // @@ -a,b +c,d @@ context
            let nums = rest.split("@@").next().unwrap_or("");
            for part in nums.split_whitespace() {
                let n = part[1..].split(',').next().and_then(|n| n.parse().ok()).unwrap_or(1);
                if part.starts_with('-') {
                    old = n;
                } else if part.starts_with('+') {
                    new = n;
                }
            }
            let ctx = rest.splitn(2, "@@").nth(1).unwrap_or("").trim().to_string();
            out.push(DiffLine { kind: LineKind::Hunk, old: None, new: None, text: ctx });
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(t) = line.strip_prefix('+') {
            out.push(DiffLine { kind: LineKind::Add, old: None, new: Some(new), text: t.into() });
            new += 1;
        } else if let Some(t) = line.strip_prefix('-') {
            out.push(DiffLine { kind: LineKind::Del, old: Some(old), new: None, text: t.into() });
            old += 1;
        } else if let Some(t) = line.strip_prefix(' ') {
            out.push(DiffLine { kind: LineKind::Ctx, old: Some(old), new: Some(new), text: t.into() });
            old += 1;
            new += 1;
        }
    }
    if out.is_empty() && text.contains("Binary files") {
        out.push(DiffLine { kind: LineKind::Hunk, old: None, new: None, text: "Binary file".into() });
    }
    out
}

/// Put a file in the Trash rather than deleting it outright.
fn trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|error| format!("Couldn't move to Trash: {error}"))
}

fn stage(dir: &Directory, paths: &[String]) -> Result<String, String> {
    git_paths(dir, &["add", "-A"], paths).map(|_| String::new())
}

fn unstage(dir: &Directory, paths: &[String]) -> Result<String, String> {
    if has_head(dir) {
        git_paths(dir, &["restore", "--staged"], paths)
    } else {
        git_paths(dir, &["rm", "--cached", "-r", "-q"], paths)
    }
    .map(|_| String::new())
}

/// Throw away unstaged changes: new files go to the Trash, the rest are
/// restored from what's staged (or the last commit).
fn discard(dir: &Directory, changes: &[Change]) -> Result<String, String> {
    let (new, tracked): (Vec<&Change>, Vec<&Change>) = changes.iter().partition(|c| c.status == '?');
    if dir.host.is_some() && !new.is_empty() {
        return Err("Move untracked files to a safe location using the remote terminal.".into());
    }
    for c in new {
        trash(&dir.path.join(&c.path))?;
    }
    if !tracked.is_empty() {
        let paths: Vec<String> = tracked.iter().map(|c| c.path.clone()).collect();
        git_paths(dir, &["restore", "--worktree"], &paths)?;
    }
    Ok(match changes.len() {
        1 => format!("Discarded changes to {}", file_name(&changes[0].path)),
        n => format!("Discarded changes to {n} files"),
    })
}

fn commit(dir: &Directory, message: &str, all: bool) -> Result<String, String> {
    if all {
        git(dir, &["add", "-A"])?;
    }
    git(dir, &["commit", "-q", "-m", message])?;
    Ok(git(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_default().trim().to_string())
}

fn push(dir: &Directory) -> Result<String, String> {
    if git(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok() {
        git(dir, &["push", "-q"])?;
        return Ok("Pushed".into());
    }
    let remote = git(dir, &["remote"])?.lines().next().map(str::to_string);
    let Some(remote) = remote else {
        return Err("No remote yet. Add one with: git remote add origin <url>".into());
    };
    let branch = git(dir, &["symbolic-ref", "--short", "HEAD"])?.trim().to_string();
    git(dir, &["push", "-q", "-u", &remote, &branch])?;
    Ok(format!("Published {branch} to {remote}"))
}

fn pull(dir: &Directory) -> Result<String, String> {
    git(dir, &["pull", "-q", "--ff-only"]).map(|_| "Pulled".into())
}

/// A GitHub-friendly repository name.
fn repo_slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' })
        .collect();
    s.trim_matches('-').to_string()
}

/// The GitHub CLI. Apps opened from the Dock don't get the shell's PATH,
/// so look where Homebrew and the installer put it too.
fn gh_bin() -> Option<PathBuf> {
    crate::platform::executable("gh")
}

/// Make the folder a repository if it isn't, commit what's there if
/// nothing is yet, then create the GitHub repository and push to it.
fn publish_to_github(dir: &Directory, name: &str, public: bool) -> Result<String, String> {
    let run_gh = |args: &[&str]| -> Result<String, String> {
        if dir.host.is_some() {
            let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
            return dir.remote(&format!("GH_PROMPT_DISABLED=1 gh {args}"), None)
                .map(|out| String::from_utf8_lossy(&out).into_owned());
        }
        let gh = gh_bin().ok_or("Publishing needs the GitHub CLI. Install it from cli.github.com, then run: gh auth login")?;
        let out = crate::platform::background_command(&gh)
            .args(args)
            .current_dir(&dir.path)
            .env("GH_PROMPT_DISABLED", "1")
            .output()
            .map_err(|e| format!("Couldn't run gh: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() { Ok(text) } else { Err(text.trim().to_string()) }
    };
    run_gh(&["auth", "status"]).map_err(|_| "Sign in to GitHub first: run gh auth login in a terminal".to_string())?;
    if git(dir, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        git(dir, &["init", "-q", "-b", "main"])?;
    }
    if !has_head(dir) {
        git(dir, &["add", "-A"])?;
        git(dir, &["commit", "-q", "-m", "Initial commit"]).map_err(|e| {
            if e.contains("nothing to commit") { "Add some files before publishing".to_string() } else { e }
        })?;
    }
    if git(dir, &["remote", "get-url", "origin"]).is_ok() {
        return Err("This repository already has a remote named origin; use Push instead".into());
    }
    let visibility = if public { "--public" } else { "--private" };
    let out = run_gh(&["repo", "create", name, visibility, "--source", ".", "--remote", "origin", "--push"])?;
    let url = out.split_whitespace().find(|w| w.starts_with("https://github.com/")).unwrap_or("").to_string();
    Ok(if url.is_empty() { format!("Published {name} to GitHub") } else { format!("Published to {url}") })
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn auto_message(changes: &[&Change]) -> String {
    let mut names: Vec<&str> = changes.iter().map(|c| file_name(&c.path)).collect();
    names.dedup();
    match names.len() {
        0 => "Update".into(),
        1..=3 => format!("Update {}", names.join(", ")),
        n => format!("Update {}, {} and {} more", names[0], names[1], n - 2),
    }
}

// ---------- trees ----------

type TreeDirectories = Vec<(PathBuf, Option<SystemTime>)>;

fn scan_local_tree(root: &Path, previous: Option<&TreeDirectories>) -> Option<(Vec<String>, TreeDirectories)> {
    if previous.is_some_and(|dirs| dirs.iter().all(|(path, stamp)| mtime(path) == *stamp)) {
        return None;
    }

    // Record each directory before reading it so a change during the scan
    // can still invalidate this snapshot on the next check.
    let mut dirs = Vec::new();
    let files = compose::scan_project_entries(root, true, |dir| {
        dirs.push((dir.to_path_buf(), mtime(dir)));
    });
    Some((files, dirs))
}

/// The shell script behind [`Directory::remote_listing`].
fn remote_listing_script() -> String {
    let prune = compose::SKIP_DIRS.iter().chain([&".git", &".DS_Store"])
        .map(|name| format!("-name {}", crate::platform::quote_posix(name)))
        .collect::<Vec<_>>().join(" -o ");
    format!(r#"
            {{
                if git rev-parse --is-inside-work-tree >/dev/null 2>&1 \
                    && [ -n "$(git ls-files --cached --others --exclude-standard 2>/dev/null | head -n 1)" ]; then
                    git ls-files -z --cached --others --exclude-standard
                    git ls-files -z --others --exclude-standard --directory | xargs -0 sh -c \
                        'for d; do [ -z "$(ls -A "$d" 2>/dev/null)" ] && printf "%s\0" "$d"; done' sh
                    printf '\0'
                    git ls-files -z --deleted
                else
                    find . -mindepth 1 \( {prune} \) -prune -o \
                        \( -type d -exec sh -c 'printf "%s/\000" "$@"' sh {{}} + -o -type f -print0 \)
                fi
            }} 2>/dev/null | head -c {REMOTE_LISTING_MAX_BYTES}
    "#)
}

/// Quick open searches this many remote entries; the Files tree holds fewer.
const QUICK_OPEN_LIMIT: usize = 200_000;
/// The most a remote listing sends back over SSH.
const REMOTE_LISTING_MAX_BYTES: usize = 32 * 1024 * 1024;

/// Part of a workspace's file list.
#[derive(Debug, Default)]
struct Listing {
    /// Sorted; folders end in `/`.
    paths: Vec<String>,
    /// Folders (tree paths, "" for the top) with entries left out to stay
    /// under the limit. Opening one in the Files tree lists it on its own.
    partial: HashSet<String>,
}

/// Puts a folder's own listing in place of what the workspace listing had
/// under it.
fn merge_listing(paths: &mut Vec<String>, partial: &mut HashSet<String>, folder: &str, listing: Listing) {
    let prefix = format!("{folder}/");
    paths.retain(|path| *path == prefix || !path.starts_with(&prefix));
    paths.extend(listing.paths.into_iter().filter(|path| path.starts_with(&prefix)));
    paths.sort_unstable();
    paths.dedup();
    // The folder itself is now as complete as it gets: a second listing
    // of it couldn't hold more.
    partial.retain(|dir| dir != folder && !dir.starts_with(&prefix));
    partial.extend(listing.partial.into_iter().filter(|dir| dir.starts_with(&prefix)));
}

/// The tree path of the folder holding `path` ("" at the top).
fn parent_folder(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rfind('/').map_or("", |i| &path[..i])
}

/// Turns the NUL-separated output of [`Directory::remote_listing`] into at
/// most `limit` paths. An empty entry starts git's list of deleted files,
/// which are dropped. When there are too many, shallower entries are kept
/// first, so every top-level folder still shows, and the folders left
/// incomplete are noted.
fn parse_remote_listing(output: &[u8], limit: usize) -> Listing {
    let mut parts: Vec<&[u8]> = output.split(|&byte| byte == 0).collect();
    // `head -c` may have cut the last entry short, and anything after it is missing.
    let cut = output.len() >= REMOTE_LISTING_MAX_BYTES;
    if cut {
        parts.pop();
    }
    let mut entries = std::collections::BTreeSet::new();
    let mut deleted = HashSet::new();
    let mut in_deleted = false;
    for part in parts {
        if part.is_empty() {
            in_deleted = true;
            continue;
        }
        let Ok(path) = std::str::from_utf8(part) else { continue };
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.is_empty() || path.split('/').any(|name| name == ".DS_Store" || name == ".git") {
            continue;
        }
        if in_deleted {
            deleted.insert(path.to_string());
            continue;
        }
        // Folders are implied by their files (git lists only files).
        for (i, _) in path.match_indices('/').filter(|(i, _)| *i + 1 < path.len()) {
            entries.insert(path[..=i].to_string());
        }
        entries.insert(path.to_string());
    }
    let mut files: Vec<String> = entries.into_iter().filter(|path| !deleted.contains(path)).collect();
    let mut partial = HashSet::new();
    if cut {
        partial.insert(String::new());
        partial.extend(files.iter().filter(|path| path.ends_with('/')).map(|path| path.trim_end_matches('/').to_string()));
    }
    if files.len() > limit {
        let depth = |path: &str| path.trim_end_matches('/').matches('/').count();
        files.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
        for dropped in files.split_off(limit) {
            partial.insert(parent_folder(&dropped).to_string());
        }
        files.sort();
    }
    // Only folders still listed can be opened to list the rest.
    let listed: HashSet<&str> = files.iter().filter_map(|path| path.strip_suffix('/')).collect();
    partial.retain(|folder| folder.is_empty() || listed.contains(folder.as_str()));
    Listing { paths: files, partial }
}

/// 20000 → "20,000".
fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn build_tree(paths: &[&str]) -> Vec<Node> {
    // Sorted, everything under a folder arrives together, so the node to
    // add to is the last one made at its level, or a new one.
    fn insert(nodes: &mut Vec<Node>, parts: &[&str], prefix: String, leaf_is_dir: bool) {
        let Some((first, rest)) = parts.split_first() else { return };
        let path = if prefix.is_empty() { first.to_string() } else { format!("{prefix}/{first}") };
        let dir = !rest.is_empty() || leaf_is_dir;
        let pos = match nodes.last().is_some_and(|n| n.name == *first && n.dir == dir) {
            true => nodes.len() - 1,
            false => {
                nodes.push(Node { name: first.to_string(), path: path.clone(), dir, children: Vec::new() });
                nodes.len() - 1
            }
        };
        insert(&mut nodes[pos].children, rest, path, leaf_is_dir);
    }
    fn sort(nodes: &mut [Node]) {
        nodes.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        for n in nodes {
            sort(&mut n.children);
        }
    }
    let mut paths = paths.to_vec();
    paths.sort_unstable();
    paths.dedup();
    let mut root = Vec::new();
    for p in paths {
        let parts: Vec<&str> = p.trim_end_matches('/').split('/').collect();
        if parts.iter().all(|part| !matches!(*part, "" | "." | "..")) {
            insert(&mut root, &parts, String::new(), p.ends_with('/'));
        }
    }
    sort(&mut root);
    root
}

/// Fold chains of folders that hold only one folder ("examples/ios-simulator").
fn compact(nodes: Vec<Node>) -> Vec<Node> {
    nodes
        .into_iter()
        .map(|mut n| {
            while n.dir && n.children.len() == 1 && n.children[0].dir {
                let child = n.children.pop().unwrap();
                n.name = format!("{}/{}", n.name, child.name);
                n.path = child.path;
                n.children = child.children;
            }
            n.children = compact(n.children);
            n
        })
        .collect()
}

fn flatten<'a>(nodes: &'a [Node], depth: usize, open: &dyn Fn(&Node) -> bool, out: &mut Vec<(&'a Node, usize)>) {
    for n in nodes {
        out.push((n, depth));
        if n.dir && open(n) {
            flatten(&n.children, depth + 1, open, out);
        }
    }
}

fn lang_for(path: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "sh" | "zsh" | "bash" => "bash",
        "md" | "markdown" => "markdown",
        e => e,
    }
    .to_string()
}

pub(crate) fn media_kind_for(path: &str) -> Option<MediaKind> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let image = match ext.as_str() {
        "png" => Some(gpui::ImageFormat::Png),
        "jpg" | "jpeg" => Some(gpui::ImageFormat::Jpeg),
        "webp" => Some(gpui::ImageFormat::Webp),
        "gif" => Some(gpui::ImageFormat::Gif),
        "svg" => Some(gpui::ImageFormat::Svg),
        "bmp" => Some(gpui::ImageFormat::Bmp),
        "tif" | "tiff" => Some(gpui::ImageFormat::Tiff),
        _ => None,
    };
    if let Some(format) = image {
        return Some(MediaKind::Image(format));
    }
    if matches!(ext.as_str(), "mp3" | "wav" | "aif" | "aiff" | "m4a" | "aac" | "flac" | "ogg" | "oga" | "opus") {
        return Some(MediaKind::Audio);
    }
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "mpeg" | "mpg" | "3gp") {
        return Some(MediaKind::Video);
    }
    None
}

fn is_markdown_file(path: &str) -> bool {
    matches!(path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(), "md" | "markdown")
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn status_style(c: &Change) -> (&'static str, u32) {
    match c.status {
        '?' => ("U", ADD_FG),
        'A' => ("A", ADD_FG),
        'D' => ("D", DEL_FG),
        'R' => ("R", 0x2b6cb0),
        _ => ("M", MOD_FG),
    }
}

// ---------- behaviour ----------

impl Gx {
    pub fn toggle_workbench(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.bench.open && self.bench.tab() == tab {
            self.close_workbench();
        } else {
            self.open_workbench(tab, cx);
        }
    }

    pub fn reset_code_horizontal_scroll(&mut self) {
        let offset = self.bench.file.code_scroll.offset();
        self.bench.file.code_scroll.set_offset(gpui::point(px(0.), offset.y));
        self.bench.file.code.reveal = self.bench.editing_code;
    }

    pub fn open_workbench(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.bench.file_menu = None;
        self.make_room(crate::docks::Tool::Workbench);
        self.bench.open = true;
        self.bench.tab = Some(tab);
        if tab == Tab::Files {
            if self.bench.tree.is_none() {
                self.load_tree(cx);
            } else if self.remote_host.is_none() {
                self.read_file_tree(self.bench.tree_dirs.clone(), cx);
            }
        }
        if tab != Tab::Files {
            self.bench.editing_code = false;
        }
        self.poll_git(cx);
    }

    pub fn close_workbench(&mut self) {
        self.bench.file_menu = None;
        self.save_file();
        self.bench.open = false;
        self.bench.editing_message = false;
        self.bench.editing_code = false;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
    }

    /// Forget everything about the old folder when the workspace changes.
    pub fn reset_workbench(&mut self) {
        self.dismiss_palette_file_search();
        let open = self.bench.open;
        let tab = self.bench.tab;
        self.bench = Workbench {
            open,
            tab,
            file_epoch: self.bench.file_epoch + 1,
            tree_revision: self.bench.tree_revision + 1,
            ..Default::default()
        };
    }

    fn load_tree(&mut self, cx: &mut Context<Self>) {
        self.read_file_tree(None, cx);
    }

    fn read_file_tree(&mut self, previous: Option<Arc<TreeDirectories>>, cx: &mut Context<Self>) {
        if self.bench.loading_tree {
            return;
        }
        self.bench.tree_requested = true;
        self.bench.loading_tree = true;
        let dir = Directory::from_view(self);
        let revision = self.bench.tree_revision;
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let result = cx.background_executor().spawn(async move {
                let (listing, dirs) = if dir.host.is_some() {
                    (dir.remote_listing("", compose::LIST_LIMIT)?, None)
                } else if let Some((paths, dirs)) = scan_local_tree(&dir.path, previous.as_deref()) {
                    // Local folders aren't listed in parts; just say the list is incomplete.
                    let partial = if paths.len() >= compose::LIST_LIMIT { HashSet::from([String::new()]) } else { HashSet::new() };
                    (Listing { paths, partial }, Some(Arc::new(dirs)))
                } else {
                    return Ok(None);
                };
                let refs: Vec<&str> = listing.paths.iter().map(String::as_str).collect();
                Ok::<_, String>(Some((build_tree(&refs), listing, dirs)))
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.tree_revision != revision || Directory::from_view(this) != source {
                    return;
                }
                this.bench.loading_tree = false;
                this.bench.last_tree_check = Some(Instant::now());
                if source.host.is_none() {
                    crate::wake::poke();
                }
                match result {
                    Ok(Some((tree, listing, dirs))) => {
                        this.bench.tree = Some(tree);
                        this.bench.tree_partial = listing.partial;
                        this.bench.tree_paths = if source.host.is_some() { listing.paths } else { Vec::new() };
                        this.bench.tree_dirs = dirs;
                        this.load_open_partial_dirs(cx);
                    }
                    Ok(None) => return,
                    Err(error) => this.set_notice(error),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Lists open folders the remote tree has only in part, each on its own.
    fn load_open_partial_dirs(&mut self, cx: &mut Context<Self>) {
        let b = &self.bench;
        let mut open: Vec<String> = b.tree_partial.iter()
            .filter(|dir| !dir.is_empty() && b.dirs_open.contains(*dir) && !b.tree_loading_dirs.contains(*dir))
            .cloned().collect();
        // A folder's own listing covers its subfolders; they get theirs after.
        open.sort();
        open.dedup_by(|later, earlier| later.starts_with(&format!("{earlier}/")));
        for dir in open {
            self.load_tree_dir(dir, cx);
        }
    }

    /// Lists one folder of the remote tree on its own, filling in what the
    /// workspace listing left out.
    fn load_tree_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.remote_host.is_none() || !self.bench.tree_loading_dirs.insert(path.clone()) {
            return;
        }
        let dir = Directory::from_view(self);
        let revision = self.bench.tree_revision;
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let sub = path.clone();
            let result = cx.background_executor().spawn(async move { dir.remote_listing(&sub, compose::LIST_LIMIT) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.tree_revision != revision || Directory::from_view(this) != source {
                    return;
                }
                this.bench.tree_loading_dirs.remove(&path);
                match result {
                    Ok(listing) => {
                        merge_listing(&mut this.bench.tree_paths, &mut this.bench.tree_partial, &path, listing);
                        let refs: Vec<&str> = this.bench.tree_paths.iter().map(String::as_str).collect();
                        this.bench.tree = Some(build_tree(&refs));
                        this.load_open_partial_dirs(cx);
                    }
                    Err(error) => {
                        // Don't try again on every open; Refresh lists everything anew.
                        this.bench.tree_partial.remove(&path);
                        this.set_notice(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn refresh_file_tree(&mut self, cx: &mut Context<Self>) {
        self.invalidate_file_tree();
        self.bench.last_poll = None;
        self.load_tree(cx);
    }

    fn invalidate_file_tree(&mut self) {
        self.bench.tree_revision += 1;
        self.bench.loading_tree = false;
        self.bench.tree_requested = false;
        self.bench.tree_dirs = None;
        self.bench.last_tree_check = None;
        self.bench.tree_loading_dirs.clear();
    }

    fn next_file_tree_check(&self) -> Option<Instant> {
        (self.remote_host.is_none() && self.shown && self.bench.open
            && self.bench.tab() == Tab::Files && self.bench.tree.is_some() && !self.bench.loading_tree)
            .then(|| self.bench.last_tree_check.map_or_else(Instant::now, |t| t + FILE_TREE_CHECK_INTERVAL))
    }

    pub fn dismiss_file_menu(&mut self) -> bool {
        self.bench.file_menu.take().is_some()
    }

    fn begin_file_name(&mut self, edit: FileNameEdit) {
        if self.bench.file_busy {
            return;
        }
        let name = match &edit {
            FileNameEdit::Rename(path) => file_name(path).to_string(),
            _ => String::new(),
        };
        self.bench.file_error = None;
        self.open_palette(crate::panels::PaletteMode::FileName(edit), &name);
    }

    pub fn submit_file_name(&mut self, edit: FileNameEdit, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        if edit == FileNameEdit::NewBranch {
            self.create_branch(self.query.text.trim().to_string(), cx);
            return;
        }
        let name = &self.query.text;
        let change = match &edit {
            FileNameEdit::NewBranch => return,
            FileNameEdit::NewFile(parent) => named_child(parent, name).map(|path| FileChange::Create { path, directory: false }),
            FileNameEdit::NewFolder(parent) => named_child(parent, name).map(|path| FileChange::Create { path, directory: true }),
            FileNameEdit::Rename(path) if file_name(path) == name => {
                self.palette = None;
                return;
            }
            FileNameEdit::Rename(path) => named_child(parent_path(path), name).map(|to| FileChange::Rename { from: path.clone(), to }),
        };
        match change {
            Ok(change) => self.apply_file_change(change, Some(edit), cx),
            Err(error) => self.bench.file_error = Some(error),
        }
    }

    fn delete_tree_item(&mut self, path: String, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        let dir = Directory::from_view(self);
        let remote = dir.host.is_some();
        let title = if remote { "Permanently delete" } else { "Move to Trash" };
        let action = if remote { "Delete" } else { "Move to Trash" };
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("{title} “{}”?", file_name(&path)),
            Some(&path), &["Cancel", action], cx);
        cx.spawn(async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update(cx, |this, cx| {
                    if Directory::from_view(this) == dir {
                        this.apply_file_change(FileChange::Delete(path), None, cx);
                    }
                });
            }
        }).detach();
    }

    fn apply_file_change(&mut self, change: FileChange, edit: Option<FileNameEdit>, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        let old_path = match &change {
            FileChange::Rename { from, .. } | FileChange::Delete(from) => Some(from.as_str()),
            _ => None,
        };
        let affects_editor = matches!(self.bench.doc, Some(Doc::File))
            && old_path.is_some_and(|from| self.bench.file.viewing.as_ref().is_some_and(|v| path_within(&v.path, from)));
        if old_path.is_some_and(|path| !self.save_tabs_before_change(Some(path))) {
            if edit.is_some() {
                self.bench.file_error = Some("Save the open file before renaming it.".into());
            }
            cx.notify();
            return;
        }
        let was_editing = self.bench.editing_code && affects_editor;
        if affects_editor {
            self.bench.blur();
        }
        self.bench.file_busy = true;
        if old_path.is_some() {
            self.bench.file_epoch += 1;
        }
        self.bench.file_error = None;
        self.bench.file_request += 1;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let (change, result) = cx.background_executor().spawn(async move {
                let result = dir.change_file(&change);
                (change, result)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if Directory::from_view(this) != source {
                    return;
                }
                this.bench.file_busy = false;
                if was_editing && matches!(this.bench.doc, Some(Doc::File)) {
                    this.bench.editing_code = true;
                }
                let prompt_open = matches!(this.palette.as_ref().map(|p| &p.mode),
                    Some(crate::panels::PaletteMode::FileName(current)) if Some(current) == edit.as_ref());
                match result {
                    Ok(()) => {
                        if prompt_open {
                            this.palette = None;
                        }
                        this.finish_file_change(change, cx);
                    }
                    Err(error) if prompt_open => this.bench.file_error = Some(error),
                    Err(error) => this.set_notice(error),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn finish_file_change(&mut self, change: FileChange, cx: &mut Context<Self>) {
        match change {
            FileChange::Create { path, directory } => {
                let mut parent = if directory { &path[..] } else { parent_path(&path) };
                while !parent.is_empty() {
                    self.bench.dirs_open.insert(parent.to_string());
                    parent = parent_path(parent);
                }
                if !directory {
                    self.view_file(&path, cx);
                }
            }
            FileChange::Rename { from, to } => {
                let remap = |path: &str| format!("{to}{}", &path[from.len()..]);
                self.bench.dirs_open = self.bench.dirs_open.drain().map(|path| {
                    if path_within(&path, &from) { remap(&path) } else { path }
                }).collect();
                for file in self.bench.files_mut() {
                    if let Some(v) = file.viewing.as_mut().filter(|v| path_within(&v.path, &from)) {
                        v.path = remap(&v.path);
                        v.lang = lang_for(&v.path);
                    }
                }
                if matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if path_within(&change.path, &from)) {
                    self.close_doc();
                }
            }
            FileChange::Delete(path) => {
                self.bench.dirs_open.retain(|open| !path_within(open, &path));
                self.bench.file_tabs.retain(|_, file| !file.path().is_some_and(|file| path_within(file, &path)));
                if self.bench.file.path().is_some_and(|file| path_within(file, &path)) {
                    self.remove_file_tab(self.bench.file.id);
                }
                if matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if path_within(&change.path, &path)) {
                    self.close_doc();
                }
            }
        }
        self.refresh_file_tree(cx);
    }

    fn set_notice(&mut self, text: impl Into<String>) {
        self.bench.notice = Some((text.into(), Instant::now()));
    }

    /// Called every frame: polls git, follows the open file on disk, and
    /// clears old notices.
    pub fn tick_workbench(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_host.is_some();
        self.tick_file_tabs(cx);
        let every = if self.bench.open && !remote { Duration::from_millis(2000) } else { Duration::from_millis(8000) };
        // Nobody sees git status in a background window; activating it pokes the tick.
        if self.window_active && (!remote || (self.shown && self.bench.open)) && self.bench.last_poll.is_none_or(|t| t.elapsed() >= every) {
            self.poll_git(cx);
        }
        if self.bench.notice.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
            self.bench.notice = None;
            cx.notify();
        }
        // Files showing with no list (the folder changed under it, or a
        // conversation reopened at launch): read it.
        if self.bench.open && self.bench.tab == Some(Tab::Files) && self.bench.tree.is_none() && !self.bench.tree_requested {
            self.load_tree(cx);
            cx.notify();
        }
        if self.next_file_tree_check().is_some_and(|due| due <= Instant::now()) {
            self.read_file_tree(self.bench.tree_dirs.clone(), cx);
        }
        if remote {
            return;
        }
        // Pick up edits made on disk (by the agent, say) while there are none here.
        let due = self.bench.last_disk_check.is_none_or(|t| t.elapsed() > Duration::from_millis(1500));
        if let (true, true, Some(v)) = (due, self.window_active, &self.bench.file.viewing) {
            self.bench.last_disk_check = Some(Instant::now());
            let path = self.workspace.join(&v.path);
            let now = mtime(&path);
            if now != self.bench.file.mtime && v.note.is_none() && !self.bench.file.dirty() {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let mut at = self.bench.file.code.cursor().min(text.len());
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    self.bench.file.code.set_text(&text);
                    self.bench.file.code.move_to(at);
                    self.bench.file.saved = text;
                    self.bench.file.save_conflict = false;
                    self.bench.file.mtime = now;
                    cx.notify();
                }
            }
        }
    }

    /// How soon `tick_workbench` has something to do (a git poll, an
    /// auto-save, a notice to clear), so the tick can sleep until then.
    pub fn workbench_next_poll(&self) -> Duration {
        let mut next = Duration::MAX;
        let mut at = |due: Option<Instant>| {
            if let Some(due) = due {
                next = next.min(due.saturating_duration_since(Instant::now()));
            }
        };
        for file in self.bench.files() {
            if file.remote_save.is_some() {
                at(Some(Instant::now() + Duration::from_millis(100)));
            }
            at(file.save_due);
        }
        at(self.bench.notice.as_ref().map(|(_, t)| *t + Duration::from_secs(5)));
        let remote = self.remote_host.is_some();
        if self.window_active && (!remote || (self.shown && self.bench.open)) && !self.bench.polling {
            let every = if self.bench.open && !remote { Duration::from_millis(2000) } else { Duration::from_millis(8000) };
            at(Some(self.bench.last_poll.map_or_else(Instant::now, |t| t + every)));
        }
        if !remote && self.window_active && self.bench.file.viewing.is_some() {
            at(Some(self.bench.last_disk_check.map_or_else(Instant::now, |t| t + Duration::from_millis(1500))));
        }
        at(self.next_file_tree_check());
        next
    }

    fn poll_git(&mut self, cx: &mut Context<Self>) {
        if self.bench.polling {
            return;
        }
        self.bench.polling = true;
        self.bench.last_poll = Some(Instant::now());
        let dir = Directory::from_view(self);
        let mut expanded: HashSet<String> = self.bench.expanded.clone();
        if let Some(Doc::Diff { change, .. }) = &self.bench.doc {
            expanded.insert(change.key());
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let status = read_status(&dir)?;
                    let diffs: HashMap<String, Vec<DiffLine>> = status
                        .changes
                        .iter()
                        .filter(|c| expanded.contains(&c.key()))
                        .map(|c| (c.key(), read_diff(&dir, c)))
                        .collect();
                    Ok::<_, String>((status, diffs))
                })
                .await;
            this.update(cx, |this, cx| {
                let b = &mut this.bench;
                b.polling = false;
                b.last_poll = Some(Instant::now());
                let (status, diffs) = match result {
                    Ok(data) => data,
                    Err(error) => {
                        this.set_notice(error);
                        cx.notify();
                        return;
                    }
                };
                let tree_changed = this.remote_host.is_some() && b.status.changes.iter().map(|c| &c.path)
                    .ne(status.changes.iter().map(|c| &c.path));
                b.repo = Some(status.repo);
                b.status = status;
                let live: HashSet<String> = b.status.changes.iter().map(Change::key).collect();
                b.expanded.retain(|k| live.contains(k));
                // Keep diffs opened while this poll ran; refresh the rest.
                b.diffs.retain(|k, _| live.contains(k));
                if let Some(Doc::Diff { change, lines }) = &mut b.doc {
                    if let Some(fresh) = diffs.get(&change.key()) {
                        *lines = fresh.clone();
                    }
                    if let Some(c) = b.status.changes.iter().find(|c| c.key() == change.key()) {
                        *change = c.clone();
                    }
                }
                b.diffs.extend(diffs);
                if tree_changed {
                    if b.open && b.tab() == Tab::Files {
                        this.load_tree(cx);
                    } else {
                        b.tree = None;
                        this.invalidate_file_tree();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run a git action off the main thread, then refresh.
    fn git_action(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&Directory) -> Result<String, String> + Send + 'static) {
        if self.bench.busy {
            return;
        }
        self.bench.busy = true;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work(&dir) }).await;
            this.update(cx, |this, cx| {
                this.bench.busy = false;
                match result {
                    Ok(msg) if !msg.is_empty() => this.set_notice(msg),
                    Ok(_) => {}
                    Err(e) => {
                        let last = e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or(&e).to_string();
                        this.set_notice(last)
                    }
                }
                this.bench.last_poll = None;
                this.bench.tree = None;
                this.invalidate_file_tree();
                if this.bench.tab() == Tab::Files {
                    this.load_tree(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Commit what's staged, or everything when nothing is; optionally push.
    /// With nothing to commit, the button pushes instead.
    pub fn commit_changes(&mut self, and_push: bool, cx: &mut Context<Self>) {
        let s = &self.bench.status;
        if s.changes.is_empty() && !s.has_remote && s.has_commits {
            self.open_publish();
            return;
        }
        if s.changes.is_empty() {
            if and_push || s.ahead > 0 || (!s.upstream && s.has_remote && s.has_commits) {
                self.git_action(cx, push);
            }
            return;
        }
        let staged: Vec<&Change> = s.changes.iter().filter(|c| c.staged).collect();
        let all = staged.is_empty();
        let included: Vec<&Change> = if all { s.changes.iter().collect() } else { staged };
        let typed = self.bench.message.text.trim().to_string();
        let message = if typed.is_empty() { auto_message(&included) } else { typed };
        self.bench.message.set_text("");
        self.bench.editing_message = false;
        self.git_action(cx, move |dir| {
            let sha = commit(dir, &message, all)?;
            if and_push {
                push(dir).map(|p| format!("Committed {sha} · {p}"))
            } else {
                Ok(format!("Committed {sha}"))
            }
        });
    }

    /// Show a change's diff in the main pane.
    fn open_diff(&mut self, c: &Change, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        self.save_on_tab_switch();
        self.bench.file_request += 1;
        let lines = if self.remote_host.is_some() {
            self.bench.diffs.get(&c.key()).cloned().unwrap_or_default()
        } else {
            read_diff(&Directory::from_view(self), c)
        };
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.diff_scroll = Default::default();
        self.bench.doc = Some(Doc::Diff { change: c.clone(), lines });
        if self.remote_host.is_some() {
            self.bench.last_poll = None;
            self.poll_git(cx);
        }
    }

    /// Close the diff or active file.
    pub fn close_doc(&mut self) {
        if self.bench.file_busy {
            return;
        }
        if matches!(self.bench.doc, Some(Doc::File)) {
            self.close_file_tab(self.bench.file.id);
            return;
        }
        self.bench.file_request += 1;
        self.bench.doc = None;
        self.bench.blur();
        self.bench.find_open = false;
        let id = self.bench.files().next().map(|file| file.id);
        if self.bench.file.viewing.is_some() {
            self.focus_file_tab(self.bench.file.id);
        } else if let Some(id) = id {
            self.focus_file_tab(id);
        }
    }

    // ---------- find and replace ----------

    pub fn open_find(&mut self, replace: bool) {
        if self.bench.file_busy || !matches!(self.bench.doc, Some(Doc::File)) || self.bench.file.viewing.as_ref().is_some_and(|v| v.note.is_some()) {
            return;
        }
        self.bench.file.markdown_preview = false;
        let b = &mut self.bench;
        if let Some(sel) = b.file.code.selected_text().filter(|t| !t.contains('\n')) {
            let sel = sel.to_string();
            b.find.set_text(&sel);
        }
        b.find.select_all();
        b.find_open = true;
        b.replace_open = b.replace_open || replace;
        b.blur();
        b.editing_find = true;
        self.touch_caret();
    }

    pub fn close_find(&mut self) {
        self.bench.find_open = false;
        self.bench.blur();
        self.bench.editing_code = self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
            && !self.bench.file.markdown_preview;
        self.touch_caret();
    }

    fn toggle_markdown_preview(&mut self, cx: &mut Context<Self>) {
        if self.bench.file.viewing.as_ref().is_none_or(|view| view.note.is_some() || !is_markdown_file(&view.path)) {
            return;
        }
        self.bench.file.markdown_preview = !self.bench.file.markdown_preview;
        self.bench.find_open = false;
        self.bench.blur();
        self.bench.editing_code = !self.bench.file.markdown_preview;
        self.bench.file.code.reveal = self.bench.editing_code;
        self.touch_caret();
        cx.notify();
    }

    /// Select the next (or previous) match after the selection.
    pub fn find_step(&mut self, forward: bool) {
        let m = self.bench.matches();
        if m.is_empty() {
            return;
        }
        let e = &self.bench.file.code;
        let (start, end) = e.selection_range();
        let pick = if forward {
            m.iter().find(|r| r.start >= end).or(m.first())
        } else {
            m.iter().rev().find(|r| r.end <= start).or(m.last())
        };
        if let Some(r) = pick.cloned() {
            self.bench.file.code.select_range(r);
            self.bench.file.code.reveal = true;
        }
    }

    /// While typing a query, jump to the first match from where the selection starts.
    pub fn find_incremental(&mut self) {
        let m = self.bench.matches();
        let start = self.bench.file.code.selection_range().0;
        if let Some(r) = m.iter().find(|r| r.start >= start).or(m.first()).cloned() {
            self.bench.file.code.select_range(r);
            self.bench.file.code.reveal = true;
        }
    }

    /// Replace the selected match, then move on to the next.
    pub fn replace_one(&mut self) {
        let m = self.bench.matches();
        let (start, end) = self.bench.file.code.selection_range();
        if m.iter().any(|r| r.start == start && r.end == end) {
            let with = self.bench.replace.text.clone();
            self.bench.file.code.insert(&with);
            self.schedule_editor_save();
        }
        self.find_step(true);
    }

    pub fn replace_all(&mut self) {
        let m = self.bench.matches();
        if m.is_empty() {
            return;
        }
        let with = self.bench.replace.text.clone();
        let mut text = self.bench.file.code.text.clone();
        for r in m.iter().rev() {
            text.replace_range(r.clone(), &with);
        }
        let at = self.bench.file.code.cursor().min(text.len());
        let mut at = at;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        // One edit, so one undo puts everything back.
        self.bench.file.code.select_all();
        self.bench.file.code.insert(&text);
        self.bench.file.code.move_to(at);
        self.schedule_editor_save();
        self.set_notice(format!("Replaced {} match{}", m.len(), if m.len() == 1 { "" } else { "es" }));
    }

    // ---------- GitHub ----------

    fn open_publish(&mut self) {
        let b = &mut self.bench;
        b.publish_open = true;
        b.commit_menu = false;
        let name = self.workspace.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
        b.repo_name.set_text(&repo_slug(&name));
        b.repo_name.select_all();
        b.blur();
        b.editing_repo = true;
        self.touch_caret();
    }

    pub fn cancel_publish(&mut self) {
        self.bench.publish_open = false;
        self.bench.blur();
    }

    pub fn publish_repo(&mut self, cx: &mut Context<Self>) {
        let name = repo_slug(self.bench.repo_name.text.trim());
        if name.is_empty() {
            self.set_notice("Give the repository a name");
            return;
        }
        let public = self.bench.public;
        self.bench.publish_open = false;
        self.bench.blur();
        self.git_action(cx, move |dir| publish_to_github(dir, &name, public));
    }

    pub fn schedule_editor_save(&mut self) {
        self.bench.schedule_save(self.editor_settings.auto_save, Instant::now());
    }

    pub fn save_before_workspace_change(&mut self) -> bool {
        self.save_tabs_before_change(None)
    }

    pub fn has_unsettled_file_edits(&self) -> bool {
        self.bench.file_busy || self.bench.files().any(|file| file.dirty() || file.remote_save.is_some())
    }

    fn save_tabs_before_change(&mut self, prefix: Option<&str>) -> bool {
        if self.bench.file_busy {
            return false;
        }
        let dir = Directory::from_view(self);
        let mut ready = true;
        let mut notice = None;
        for file in self.bench.files_mut().filter(|file| file.path()
            .is_some_and(|path| prefix.is_none_or(|prefix| path_within(path, prefix))))
        {
            if file.dirty() && let Some(message) = file.save(&dir, false) {
                notice = Some(message);
            }
            ready &= !file.dirty() && file.remote_save.is_none();
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
        ready
    }

    pub fn save_file(&mut self) {
        if matches!(self.bench.doc, Some(Doc::File)) && !self.bench.file_busy {
            self.try_save_current_file(false);
        }
    }

    fn try_save_current_file(&mut self, quiet: bool) {
        let dir = Directory::from_view(self);
        let file = &mut self.bench.file;
        if file.dirty() {
            self.bench.last_poll = None;
        }
        if let Some(notice) = file.save(&dir, quiet) {
            self.set_notice(notice);
        }
    }

    fn save_on_tab_switch(&mut self) {
        self.bench.file.code.ime_unmark();
        if self.bench.file.remote_save.is_some() && self.bench.file.dirty() {
            self.bench.file.save_due = Some(Instant::now());
        } else {
            self.try_save_current_file(true);
        }
    }

    fn tick_file_tabs(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut notice = None;
        let mut changed = false;
        let mut close = Vec::new();
        let busy = self.bench.file_busy;
        let mut directory = None;
        let source = (&self.workspace, &self.remote_host);
        for file in self.bench.files_mut() {
            if file.poll_save(&mut notice) {
                changed = true;
                if std::mem::take(&mut file.close_when_saved) && !file.dirty() {
                    close.push(file.id);
                }
            }
            if !busy && file.auto_save_ready(now) {
                let dir = directory.get_or_insert_with(|| Directory { path: source.0.clone(), host: source.1.clone() });
                if let Some(message) = file.save(dir, true) {
                    notice = Some(message);
                }
                changed = true;
            }
        }
        for id in close {
            self.remove_file_tab(id);
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
        if changed {
            self.bench.last_poll = None;
            cx.notify();
        }
    }

    fn focus_file_tab(&mut self, id: u64) {
        if !self.bench.select_file(id) {
            return;
        }
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.replace_open = false;
        self.bench.doc = Some(Doc::File);
        self.bench.last_disk_check = None;
        self.browser.release_focus();
        self.term.focused = false;
        self.bench.editing_code = self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
            && !self.bench.file.markdown_preview;
        self.touch_caret();
        // Switching tabs restores the viewport. Only explicit jumps reveal the caret.
        self.bench.file.code.reveal = false;
        if let Some(index) = self.bench.files().position(|file| file.id == id) {
            self.bench.file_tab_scroll.scroll_to_item(index);
        }
    }

    fn activate_file_tab(&mut self, id: u64) {
        if self.bench.file_busy {
            return;
        }
        self.bench.file_request += 1;
        if self.bench.file.id == id && matches!(self.bench.doc, Some(Doc::File)) && self.bench.editing_code {
            return;
        }
        self.save_on_tab_switch();
        self.focus_file_tab(id);
    }

    fn close_file_tab(&mut self, id: u64) {
        if self.bench.file_busy {
            return;
        }
        let dir = Directory::from_view(self);
        let Some(file) = self.bench.file_by_id_mut(id) else { return };
        file.code.ime_unmark();
        let notice = if file.dirty() { file.save(&dir, false) } else { None };
        let can_close = file.remote_save.is_none() && !file.dirty();
        file.close_when_saved = file.remote_save.is_some();
        if can_close {
            self.remove_file_tab(id);
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
    }

    pub fn show_conversation_with_tabs(&mut self) {
        if self.bench.doc.is_some() && !self.bench.file_busy {
            self.save_on_tab_switch();
            self.bench.file_request += 1;
            self.bench.doc = None;
            self.bench.blur();
            self.bench.find_open = false;
            self.bench.replace_open = false;
        }
        self.bench.agent_tab_closed = false;
    }

    fn close_agent_tab(&mut self) {
        if self.bench.file_busy {
            return;
        }
        if self.bench.doc.is_none() {
            let id = if self.bench.file.viewing.is_some() {
                self.bench.file.id
            } else if let Some(file) = self.bench.files().next() {
                file.id
            } else {
                return;
            };
            self.activate_file_tab(id);
        }
        self.bench.agent_tab_closed = true;
    }

    fn remove_file_tab(&mut self, id: u64) {
        if self.bench.file.id != id {
            self.bench.file_tabs.remove(&id);
            if self.bench.file_tabs.is_empty() && self.bench.file.viewing.is_none() {
                self.bench.agent_tab_closed = false;
            }
            return;
        }
        self.bench.file = FileBuffer::default();
        let neighbor = self.bench.file_tabs.range(id..).next().or_else(|| self.bench.file_tabs.last_key_value())
            .map(|(&id, _)| id);
        if neighbor.is_none() {
            self.bench.agent_tab_closed = false;
        }
        if matches!(self.bench.doc, Some(Doc::File)) {
            self.bench.file_request += 1;
            if let Some(neighbor) = neighbor {
                self.focus_file_tab(neighbor);
            } else {
                self.bench.file_epoch += 1;
                self.bench.doc = None;
                self.bench.blur();
                self.bench.find_open = false;
            }
        } else if let Some(neighbor) = neighbor {
            self.bench.select_file(neighbor);
        }
    }

    pub(crate) fn workspace_entries_reader(&self) -> impl FnOnce() -> Result<Vec<String>, String> + Send + 'static {
        let dir = Directory::from_view(self);
        move || dir.files()
    }

    pub(crate) fn has_text_file_open(&self) -> bool {
        matches!(self.bench.doc, Some(Doc::File)) && !self.bench.file_busy
            && self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
    }

    pub fn view_file(&mut self, rel: &str, cx: &mut Context<Self>) -> bool {
        self.view_file_at(rel, None, cx)
    }

    pub fn view_search_hit(&mut self, hit: crate::code_search::Hit, cx: &mut Context<Self>) -> bool {
        let path = hit.path.clone();
        self.view_file_at(&path, Some(hit), cx)
    }

    fn reveal_search_hit(&mut self, hit: &crate::code_search::Hit) {
        if self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none()) {
            self.bench.blur();
            self.bench.find_open = false;
            self.bench.file.markdown_preview = false;
            self.bench.editing_code = true;
            let code = &mut self.bench.file.code;
            code.select_range(hit.selection(&code.text));
            self.touch_caret();
        }
    }

    fn view_file_at(&mut self, path: &str, hit: Option<crate::code_search::Hit>, cx: &mut Context<Self>) -> bool {
        if self.bench.file_busy {
            return false;
        }
        if let Some(id) = self.bench.file_by_path(path) {
            self.activate_file_tab(id);
            if let Some(hit) = &hit {
                self.reveal_search_hit(hit);
            }
        } else {
            self.bench.next_file_id += 1;
            self.load_file_tab(path.to_string(), self.bench.next_file_id, false, hit, cx);
        }
        true
    }

    fn load_file_tab(&mut self, path: String, id: u64, reload: bool, hit: Option<crate::code_search::Hit>, cx: &mut Context<Self>) {
        let dir = Directory::from_view(self);
        self.bench.file_request += 1;
        let request = self.bench.file_request;
        if matches!(media_kind_for(&path), Some(MediaKind::Audio | MediaKind::Video)) {
            self.finish_file_tab(path, id, Ok(Vec::new()), reload, true, hit.as_ref());
            return;
        }
        if dir.host.is_none() {
            let result = dir.read_file_preview(&path);
            self.finish_file_tab(path, id, result, reload, true, hit.as_ref());
            return;
        }

        let epoch = self.bench.file_epoch;
        self.set_notice("Opening remote file…");
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let target = path.clone();
            let result = cx.background_executor().spawn(async move { dir.read_file_preview(&target) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.file_epoch != epoch || Directory::from_view(this) != source {
                    return;
                }
                let activate = this.bench.file_request == request;
                if activate {
                    this.bench.notice = None;
                }
                this.finish_file_tab(path, id, result, reload, activate, hit.as_ref());
                cx.notify();
            });
        }).detach();
    }

    fn finish_file_tab(&mut self, path: String, id: u64, result: Result<Vec<u8>, String>, reload: bool,
        activate: bool, hit: Option<&crate::code_search::Hit>) {
        let existing = self.bench.file_by_path(&path);
        let id = if reload {
            if existing != Some(id) || self.bench.file_by_id_mut(id).is_none_or(|file| file.dirty()) {
                return;
            }
            let file = self.new_file_buffer(path, id, result);
            if let Some(current) = self.bench.file_by_id_mut(id) {
                *current = file;
            }
            id
        } else if let Some(id) = existing {
            id
        } else {
            let file = self.new_file_buffer(path.clone(), id, result);
            self.bench.file_tabs.insert(id, file);
            let mut folder = parent_path(&path);
            while !folder.is_empty() {
                self.bench.dirs_open.insert(folder.to_string());
                folder = parent_path(folder);
            }
            id
        };
        if activate {
            if reload && self.bench.file.id == id {
                self.focus_file_tab(id);
            } else {
                self.activate_file_tab(id);
            }
            if let Some(hit) = hit {
                self.reveal_search_hit(hit);
            }
        }
    }

    fn new_file_buffer(&self, path: String, id: u64, result: Result<Vec<u8>, String>) -> FileBuffer {
        let mut file = FileBuffer { id, ..Default::default() };
        let note = match result {
            Err(e) => Some(format!("Couldn't open: {e}")),
            Ok(b) => match media_kind_for(&path) {
                Some(kind @ MediaKind::Image(_)) if b.len() > MEDIA_PREVIEW_MAX_BYTES => {
                    file.media_preview = Some(MediaPreview::External { kind });
                    Some("This image is too large to preview here.".into())
                }
                Some(MediaKind::Image(format)) => {
                    let bytes = b.len();
                    file.media_preview = Some(MediaPreview::Image {
                        image: std::sync::Arc::new(gpui::Image::from_bytes(format, b)),
                        bytes,
                    });
                    Some("Image preview".into())
                }
                Some(kind @ (MediaKind::Audio | MediaKind::Video)) => {
                    file.media_preview = Some(MediaPreview::External { kind });
                    Some(match kind {
                        MediaKind::Audio => "Audio preview".into(),
                        MediaKind::Video => "Video preview".into(),
                        MediaKind::Image(_) => unreachable!(),
                    })
                }
                None if b.len() > EDIT_MAX_BYTES => Some("This file is too large to edit here.".into()),
                None if b.iter().take(8000).any(|&x| x == 0) => Some("Binary file".into()),
                None => match String::from_utf8(b) {
                    Ok(text) => {
                        file.code.set_text(&text);
                        file.code.move_to(0);
                        file.saved = text;
                        None
                    }
                    Err(_) => Some("This file isn't UTF-8 text.".into()),
                },
            },
        };
        file.markdown_preview = note.is_none() && is_markdown_file(&path);
        file.mtime = self.remote_host.is_none().then(|| mtime(&self.workspace.join(&path))).flatten();
        file.viewing = Some(Viewed { lang: lang_for(&path), path, note });
        file
    }

    /// Enter in the code editor: a new line keeping the current indent.
    pub fn code_newline(&mut self) {
        let e = &mut self.bench.file.code;
        let at = e.cursor();
        let start = e.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = e.text[start..at].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        e.insert(&format!("\n{indent}"));
    }

    /// The file's own indent unit: a tab, or four spaces (two if it uses two).
    fn indent_unit(&self) -> &'static str {
        match self.editor_settings.indentation {
            Indentation::TwoSpaces => return "  ",
            Indentation::FourSpaces => return "    ",
            Indentation::Tabs => return "\t",
            Indentation::Detect => {}
        }
        let text = &self.bench.file.code.text;
        let tabs = text.lines().take(400).filter(|l| l.starts_with('\t')).count();
        let spaces: Vec<usize> = text
            .lines()
            .take(400)
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .filter(|n| *n > 0)
            .collect();
        if tabs > spaces.len() {
            "\t"
        } else if spaces.iter().min() == Some(&2) {
            "  "
        } else {
            "    "
        }
    }

    /// Tab: indent the lines when the selection spans several, else insert an indent.
    pub fn code_indent(&mut self) {
        let unit = self.indent_unit();
        let (a, b) = self.bench.file.code.selection_range();
        if self.bench.file.code.text[a..b].contains('\n') {
            self.code_cmd(CodeCmd::Indent);
        } else {
            self.bench.file.code.insert(unit);
        }
    }

    /// Run one of the editor's VS Code-style commands on the open file.
    pub fn code_cmd(&mut self, cmd: CodeCmd) {
        use crate::code_keys as k;
        let path = self.bench.file.viewing.as_ref().map(|v| v.path.clone()).unwrap_or_default();
        let unit = self.indent_unit();
        let e = &mut self.bench.file.code;
        let text = e.text.clone();
        let (a, b) = e.selection_range();
        let sel = a..b;
        let edit = match cmd {
            CodeCmd::Comment | CodeCmd::BlockComment => {
                Some(k::comment_file(&text, sel, &path, matches!(cmd, CodeCmd::BlockComment)))
            }
            CodeCmd::Indent => Some(k::indent(&text, sel, unit)),
            CodeCmd::Outdent => Some(k::outdent(&text, sel, unit)),
            CodeCmd::MoveUp => k::move_lines(&text, sel, true),
            CodeCmd::MoveDown => k::move_lines(&text, sel, false),
            CodeCmd::CopyUp => Some(k::copy_lines(&text, sel, true)),
            CodeCmd::CopyDown => Some(k::copy_lines(&text, sel, false)),
            CodeCmd::DeleteLines => Some(k::delete_lines(&text, sel)),
            CodeCmd::LineBelow => Some(k::insert_line(&text, sel, true)),
            CodeCmd::LineAbove => Some(k::insert_line(&text, sel, false)),
            CodeCmd::SelectLine => {
                e.select_range(k::select_line(&text, sel));
                None
            }
            CodeCmd::NextOccurrence => {
                if sel.is_empty() {
                    e.select_word_at(a);
                } else if let Some(r) = k::next_occurrence(&text, sel) {
                    e.select_range(r);
                }
                None
            }
        };
        if let Some((t, s)) = edit {
            if t != text || s != (a..b) {
                e.apply(t, s);
            }
        }
        e.reveal = true;
        self.touch_caret();
    }

    /// Typing one character in the code editor: close brackets and quotes,
    /// wrap a selection in them, or step over a closer that's already there.
    /// Returns false to let the character be typed normally.
    pub fn code_type(&mut self, c: char) -> bool {
        let e = &mut self.bench.file.code;
        if !self.editor_settings.auto_pairs || e.ime_marked().is_some() {
            return false;
        }
        let (a, b) = e.selection_range();
        let next = e.text[b..].chars().next();
        let prev = e.text[..a].chars().next_back();
        let is_closer = matches!(c, ')' | ']' | '}' | '"' | '\'' | '`');
        if a == b && is_closer && next == Some(c) {
            e.move_to(b + c.len_utf8());
            return true;
        }
        let Some(close) = crate::code_keys::closer(c) else { return false };
        let quote = close == c;
        if a != b {
            let inner = e.text[a..b].to_string();
            let mut t = e.text.clone();
            t.replace_range(a..b, &format!("{c}{inner}{close}"));
            let s = a + c.len_utf8()..a + c.len_utf8() + inner.len();
            e.apply(t, s);
            return true;
        }
        let free_after = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | ':'));
        let word_before = prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || (quote && p == c));
        if !free_after || (quote && word_before) {
            return false;
        }
        e.insert(&format!("{c}{close}"));
        e.move_to(a + c.len_utf8());
        true
    }

    /// Backspace between a just-typed pair like () removes both.
    pub fn code_backspace_pair(&mut self) -> bool {
        if !self.editor_settings.auto_pairs {
            return false;
        }
        let e = &mut self.bench.file.code;
        let (a, b) = e.selection_range();
        if a != b || a == 0 {
            return false;
        }
        let prev = e.text[..a].chars().next_back();
        let next = e.text[a..].chars().next();
        match (prev.and_then(crate::code_keys::closer), next) {
            (Some(close), Some(n)) if close == n => {
                let p = prev.unwrap().len_utf8();
                e.select_range(a - p..a + n.len_utf8());
                e.insert("");
                true
            }
            _ => false,
        }
    }

    /// ⌘C / ⌘X with nothing selected take the whole line, as in VS Code.
    pub fn code_line_clip(&mut self, cut: bool) -> Option<String> {
        let e = &mut self.bench.file.code;
        let (a, b) = e.selection_range();
        if a != b {
            return None;
        }
        let (line, range) = crate::code_keys::line_text(&e.text, a..b);
        if cut {
            let (t, s) = crate::code_keys::delete_lines(&e.text, range.start..range.start);
            e.apply(t, s);
        }
        Some(line)
    }

    fn on_code_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        self.bench.editing_code = true;
        let e = &mut self.bench.file.code;
        let ix = e.index_for_mouse(ev.position);
        match ev.click_count {
            2 => e.select_word_at(ix),
            n if n >= 3 => {
                let start = e.text[..ix].rfind('\n').map_or(0, |i| i + 1);
                let end = e.text[ix..].find('\n').map_or(e.text.len(), |i| ix + i + 1);
                e.select_range(start..end);
            }
            _ => e.move_to_point(ev.position, ev.modifiers.shift),
        }
        e.selecting = true;
        self.caret_on = true;
        self.caret_since = Instant::now();
        cx.stop_propagation();
        cx.notify();
    }
}

// ---------- rendering ----------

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
            .child(self.tool_grip(crate::docks::Tool::Workbench))
            .child(tab_btn("bench-changes", "Changes", Some(b.change_count()), Tab::Changes))
            .child(tab_btn("bench-files", "Files", None, Tab::Files))
            .child(div().flex_1())
            .when(tab == Tab::Files, |header| header.child(
                icon_button("bench-file-actions", "+").on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                    this.open_file_menu(String::new(), true, event.position(), window);
                    cx.notify();
                })),
            ))
            .child(icon_button("bench-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_workbench();
                cx.notify();
            })));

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
            .when(inset, |d| d.pt(px(38.)))
            .child(header)
            // Switching tab, or opening a file, swings the new view in.
            .child(crate::swing_x(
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

    fn open_file_menu(&mut self, path: String, directory: bool, position: gpui::Point<gpui::Pixels>, window: &mut gpui::Window) {
        self.browser.release_focus();
        self.term.focused = false;
        self.chat_focus = 0;
        window.focus(&self.focus);
        self.bench.file_menu = Some(FileMenu { path, directory, position });
    }

    fn file_menu_action(&mut self, action: FileMenuAction, window: &mut gpui::Window, cx: &mut Context<Self>) {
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

    fn render_file_menu(&self, menu: &FileMenu, cx: &mut Context<Self>) -> AnyElement {
        use FileMenuAction::*;
        let mut panel = crate::menu_panel()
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
            panel = panel.child(crate::menu_row(label.into(), false)
                .px(px(7.)).py(px(2.5)).line_height(px(15.)).rounded_sm()
                .when(matches!(action, Delete), |row| row.text_color(rgb(crate::DANGER)))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.file_menu_action(action, window, cx))));
        }
        gpui::deferred(gpui::anchored().position(menu.position).snap_to_window().child(panel))
            .with_priority(2).into_any_element()
    }

    fn render_changes(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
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
        let staged: Vec<&Change> = s.changes.iter().filter(|c| c.staged).collect();
        let unstaged: Vec<&Change> = s.changes.iter().filter(|c| !c.staged).collect();

        // ----- commit box -----
        let branch = if s.branch.is_empty() { "this branch".to_string() } else { s.branch.clone() };
        let input = PromptElement {
            view: cx.entity(),
            placeholder: SharedString::from(format!("↵ to commit on \"{branch}\"")),
            width: px(width - 48.),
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
            (if staged.is_empty() { "Commit all".to_string() } else { "Commit".to_string() }, true)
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
            let menu = crate::menu_panel()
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
        let mut list = div().id("changes-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().px_1p5().pb_4();
        if nothing {
            list = list.child(div().px_3().pt_4().text_size(px(12.)).text_color(rgb(FAINT)).child(if s.ahead > 0 {
                format!("No changes. {} commit{} to push.", s.ahead, if s.ahead == 1 { "" } else { "s" })
            } else {
                "No changes since the last commit.".into()
            }));
        }
        if !staged.is_empty() {
            list = list.child(self.render_section(true, &staged, width, cx));
        }
        if !unstaged.is_empty() {
            list = list.child(self.render_section(false, &unstaged, width, cx));
        }

        let mut col = div().flex().flex_col().size_full().child(commit_area).child(list);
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

    fn render_section(&self, staged: bool, changes: &[&Change], _width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let section_key = key(staged, "");
        let open = !b.collapsed.contains(&section_key);
        let group: SharedString = format!("section-{staged}").into();
        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
        let owned: Vec<Change> = changes.iter().map(|c| (*c).clone()).collect();
        let actions = self.row_actions(&group, staged, &section_key, paths, owned, None, cx);
        let toggle_key = section_key.clone();
        let header = div()
            .id(ElementId::Name(format!("section-head-{staged}").into()))
            .group(group)
            .flex()
            .items_center()
            .gap_1()
            .h(px(28.))
            .px_1p5()
            .mt_1()
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(chevron(open))
            .child(
                div()
                    .flex_1()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(BODY))
                    .child(if staged { "Staged Changes" } else { "Changes" }),
            )
            .child(actions)
            .child(div().w(px(26.)).flex().justify_center().text_size(px(10.5)).text_color(rgb(FAINT)).child(changes.len().to_string()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.bench.collapsed.remove(&toggle_key) {
                    this.bench.collapsed.insert(toggle_key.clone());
                }
                cx.notify();
            }));
        let mut col = div().flex().flex_col().child(header);
        if !open {
            return col.into_any_element();
        }
        let refs: Vec<&str> = changes.iter().map(|c| c.path.as_str()).collect();
        let tree = compact(build_tree(&refs));
        let by_path: HashMap<&str, &Change> = changes.iter().map(|c| (c.path.as_str(), *c)).collect();
        let mut rows = Vec::new();
        flatten(&tree, 0, &|n| !b.collapsed.contains(&key(staged, &n.path)), &mut rows);
        for (i, (node, depth)) in rows.into_iter().enumerate() {
            if node.dir {
                col = col.child(self.render_change_dir(staged, node, depth, i, changes, cx));
            } else if let Some(c) = by_path.get(node.path.as_str()) {
                col = col.child(self.render_change_file(c, depth, i, cx));
            }
        }
        col.into_any_element()
    }

    /// The hover actions on a section, folder or file row: open, discard
    /// (a second click confirms), and stage or unstage.
    #[allow(clippy::too_many_arguments)]
    fn row_actions(
        &self,
        group: &SharedString,
        staged: bool,
        confirm_key: &str,
        paths: Vec<String>,
        changes: Vec<Change>,
        open_path: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let confirming = self.bench.confirm.as_deref() == Some(confirm_key);
        let id = |name: &str| ElementId::Name(format!("{name}-{confirm_key}").into());
        let mut row = div()
            .flex()
            .flex_none()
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
                            let set = changes.clone();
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
            let p = paths.clone();
            if staged {
                this.git_action(cx, move |dir| unstage(dir, &p));
            } else {
                this.git_action(cx, move |dir| stage(dir, &p));
            }
            cx.notify();
        })));
        row.into_any_element()
    }

    fn render_change_dir(&self, staged: bool, node: &Node, depth: usize, i: usize, all: &[&Change], cx: &mut Context<Self>) -> AnyElement {
        let k = key(staged, &node.path);
        let open = !self.bench.collapsed.contains(&k);
        let group: SharedString = format!("cdir-{staged}-{i}").into();
        let prefix = format!("{}/", node.path);
        let inside: Vec<Change> = all.iter().filter(|c| c.path.starts_with(&prefix)).map(|c| (*c).clone()).collect();
        let actions = self.row_actions(&group, staged, &k, vec![node.path.clone()], inside, None, cx);
        let toggle = k.clone();
        div()
            .id(ElementId::Name(format!("cdir-{k}").into()))
            .group(group)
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
            .child(div().w(px(26.)).flex().justify_center().child(div().size(px(6.)).rounded_full().bg(rgb(0xc7c7cc))))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.bench.collapsed.remove(&toggle) {
                    this.bench.collapsed.insert(toggle.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_change_file(&self, c: &Change, depth: usize, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let open = matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if change.key() == c.key());
        let group: SharedString = format!("cfile-{}-{i}", c.staged).into();
        let (letter, color) = status_style(c);
        let deleted = c.status == 'D';
        let actions = self.row_actions(&group, c.staged, &c.key(), vec![c.path.clone()], vec![c.clone()], (!deleted).then(|| c.path.clone()), cx);
        let change = c.clone();
        div()
            .id(ElementId::Name(format!("cfile-{}", c.key()).into()))
            .group(group)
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
                            .flex_none()
                            .text_size(px(12.5))
                            .text_color(rgb(if deleted { MUTED } else { INK }))
                            .when(deleted, |d| d.line_through())
                            .child(file_name(&c.path).to_string()),
                    )
                    .when(c.added + c.removed > 0, |d| {
                        d.child(
                            div()
                                .flex()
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

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let showing = match (&b.doc, &b.file.viewing) {
            (Some(Doc::File), Some(v)) => Some(v.path.as_str()),
            _ => None,
        };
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
        let changed: HashMap<&str, &Change> = b.status.changes.iter().map(|c| (c.path.as_str(), c)).collect();
        let mut rows = Vec::new();
        flatten(tree, 0, &|n| b.dirs_open.contains(&n.path), &mut rows);
        let mut list = div().id("file-tree").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().px_1p5().pb_4();
        for (i, (node, depth)) in rows.into_iter().enumerate() {
            let path = node.path.clone();
            let menu_path = path.clone();
            let is_dir = node.dir;
            let open = is_dir && b.dirs_open.contains(&node.path);
            let mark: Option<(&str, u32)> = if is_dir {
                let pre = format!("{}/", node.path);
                b.status.changes.iter().any(|c| c.path.starts_with(&pre)).then_some(("●", 0xb0b0b5))
            } else {
                changed.get(node.path.as_str()).map(|c| status_style(c))
            };
            let name_color = match mark {
                Some((_, c)) if !is_dir => c,
                _ => INK,
            };
            list = list.child(
                div()
                    .id(ElementId::NamedInteger("tree".into(), i as u64))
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
                        cx.notify();
                    })),
            );
            if open && b.tree_loading_dirs.contains(&node.path) {
                list = list.child(
                    div().h(px(26.)).flex().items_center().pl(px(6. + (depth + 1) as f32 * 12. + 20.))
                        .text_size(px(12.)).text_color(rgb(FAINT)).child("Listing the rest…"),
                );
            }
        }
        if b.tree_partial.contains("") {
            list = list.child(
                div().px(px(6.)).pt_3().text_size(px(11.5)).text_color(rgb(FAINT)).child(format!(
                    "This folder has more than {} items, so some aren’t listed. Open a subfolder to see all of it.",
                    group_thousands(compose::LIST_LIMIT),
                )),
            );
        }
        list.into_any_element()
    }

    fn render_publish_form(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let input = PromptElement {
            view: cx.entity(),
            placeholder: "repository-name".into(),
            width: px(width - 80.),
            caret_on: self.caret_on && b.editing_repo,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xb0b0b5).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.bench.repo_name,
            pick_mut: |g: &mut Gx| &mut g.bench.repo_name,
            takes_input: b.editing_repo && self.palette.is_none(),
        };
        let field = div()
            .id("repo-name")
            .px_2p5()
            .py(px(6.))
            .rounded_md()
            .bg(rgb(if b.editing_repo { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_repo { 0xcfcfd4 } else { 0xf5f5f7 }))
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(12.5))
            .line_height(relative(1.4))
            .text_color(rgb(INK))
            .child(input)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.browser.editing_address = false;
                    this.bench.blur();
                    this.bench.editing_repo = true;
                    this.touch_caret();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let choice = |id: &'static str, label: &'static str, detail: &'static str, public: bool| {
            let on = b.public == public;
            div()
                .id(id)
                .flex_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if on { rgb(ACCENT) } else { rgba(0x00000014) })
                .when(on, |d| d.bg(rgba(0x4a6cf70f)))
                .cursor_pointer()
                .child(div().text_size(px(12.)).text_color(rgb(INK)).child(label))
                .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child(detail))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bench.public = public;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x0000000f))
            .bg(rgb(0xfafafb))
            .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Publish to GitHub"))
            .child(field)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(choice("vis-private", "Private", "Only you and people you add", false))
                    .child(choice("vis-public", "Public", "Anyone can see it", true)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(text_button("publish-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.bench.publish_open = false;
                        this.bench.blur();
                        cx.notify();
                    })))
                    .child(
                        div()
                            .id("publish-go")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(ACCENT))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::rgb(0xffffff))
                            .hover(|s| s.opacity(0.9))
                            .cursor_pointer()
                            .child(if b.public { "Publish public repository" } else { "Publish private repository" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.publish_repo(cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The diff or file open in the main pane, in place of the conversation.
    pub fn render_doc(&self, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = &self.bench;
        let (path, staged_note) = match b.doc.as_ref()? {
            Doc::Diff { change, .. } => (change.path.clone(), Some(change.staged)),
            Doc::File => (b.file.viewing.as_ref()?.path.clone(), None),
        };
        let close = icon_button("doc-close", "✕").on_click(cx.listener(|this, _, _, cx| {
            this.close_doc();
            cx.notify();
        }));
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgba(0x0000000d));
        if let Some(staged) = staged_note {
            header = header.h(px(40.)).px_4().child(file_icons::icon(file_name(&path))).child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().flex_none().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(file_name(&path).to_string()))
                    .child(div().min_w_0().text_ellipsis().text_size(px(11.5)).text_color(rgb(FAINT)).child(path.clone()))
                    .child(div().flex_none().text_size(px(11.)).text_color(rgb(MUTED)).child(if staged { "Staged" } else { "Working tree" })),
            );
        } else {
            header = header.h(px(36.)).pr_2().child(self.render_file_tabs(true, cx));
        }
        let body = match b.doc.as_ref()? {
            Doc::Diff { change, lines } => {
                let deleted = change.status == 'D';
                let open_path = path.clone();
                header = header
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_1()
                            .font_family(crate::platform::MONO_FONT)
                            .text_size(px(11.))
                            .when(change.added > 0, |d| d.child(div().text_color(rgb(ADD_FG)).child(format!("+{}", change.added))))
                            .when(change.removed > 0, |d| d.child(div().text_color(rgb(DEL_FG)).child(format!("−{}", change.removed)))),
                    )
                    .when(!deleted, |d| {
                        d.child(text_button("doc-open-file", "Edit file").on_click(cx.listener(move |this, _, _, cx| {
                            this.view_file(&open_path, cx);
                            cx.notify();
                        })))
                    })
                    .child({
                        let c = change.clone();
                        text_button("doc-stage", if change.staged { "Unstage" } else { "Stage" }).on_click(cx.listener(move |this, _, _, cx| {
                            let p = vec![c.path.clone()];
                            if c.staged {
                                this.git_action(cx, move |dir| unstage(dir, &p));
                            } else {
                                this.git_action(cx, move |dir| stage(dir, &p));
                            }
                            this.close_doc();
                            cx.notify();
                        }))
                    });
                self.render_diff_view(lines, &lang_for(&path), width, cx)
            }
            Doc::File => {
                let v = b.file.viewing.as_ref()?;
                if b.dirty() {
                    header = header.child(
                        text_button("save-file", format!("Save  {}", crate::keymap::hint("SaveFile"))).on_click(cx.listener(|this, _, _, cx| {
                            this.save_file();
                            cx.notify();
                        })),
                    );
                }
                if b.file.save_conflict && b.dirty() && b.file.remote_save.is_none() {
                    let rel = v.path.clone();
                    header = header.child(text_button("reload-edits", "Copy edits & reload").on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(this.bench.file.code.text.clone()));
                        this.bench.file.code.set_text(&this.bench.file.saved);
                        let id = this.bench.file.id;
                        this.load_file_tab(rel.clone(), id, true, None, cx);
                        cx.notify();
                    })));
                }
                if v.note.is_none() && is_markdown_file(&v.path) {
                    let label = if b.file.markdown_preview { "Edit" } else { "Preview" };
                    header = header.child(text_button("markdown-preview-toggle", label).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_markdown_preview(cx);
                    })));
                }
                if v.note.is_none() && !b.file.markdown_preview {
                    header = header.child(icon_button("doc-find", "⌕").on_click(cx.listener(|this, _, _, cx| {
                        if this.bench.find_open {
                            this.close_find();
                        } else {
                            this.open_find(false);
                        }
                        cx.notify();
                    })));
                }
                self.render_file_body(v, width, cx)
            }
        };
        if staged_note.is_some() {
            header = header.child(close);
        }
        let mut col = div().size_full().flex().flex_col().pt(px(38.)).bg(rgb(0xffffff))
            .when(staged_note.is_some() && b.files().next().is_some(), |d| d.child(
                div().h(px(36.)).flex().flex_none().border_b_1().border_color(rgba(0x0000000d))
                    .child(self.render_file_tabs(false, cx)),
            ))
            .child(header).child(body);
        if let Some((n, _)) = &b.notice {
            col = col.child(
                div()
                    .flex_none()
                    .px_4()
                    .py_1p5()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(n.clone()),
            );
        }
        Some(col.into_any_element())
    }

    fn render_file_tabs(&self, showing_file: bool, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let mut names = HashMap::new();
        for path in b.files().filter_map(FileBuffer::path) {
            *names.entry(file_name(path)).or_insert(0) += 1;
        }
        let tab_close = |id: ElementId| div().id(id)
            .flex_none().flex().items_center().justify_center().size(px(17.))
            .rounded_sm().text_size(px(10.)).text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(0xebebed)).text_color(rgb(INK)))
            .child("×");
        let agent_active = b.doc.is_none();
        let agent_tab = div().id("editor-agent-tab")
            .flex().flex_none().items_center().gap_1p5().h(px(27.)).pl_2().pr_1()
            .rounded_md().cursor_pointer()
            .when(agent_active, |d| d.bg(rgb(0xf0f0f2)))
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .child(div().text_size(px(11.5)).text_color(rgb(if agent_active { INK } else { MUTED }))
                .child(if b.agent_tab_closed { "Open Agent" } else { "Agent" }))
            .when(!b.agent_tab_closed, |d| d.child(
                tab_close("editor-agent-tab-close".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_agent_tab();
                        cx.notify();
                    })),
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus);
                this.browser.release_focus();
                this.term.focused = false;
                this.show_conversation_with_tabs();
                this.touch_caret();
                cx.notify();
            }));
        let mut strip = div().id("editor-tabs").flex().flex_1().min_w_0().h_full()
            .items_center().gap_1().px_1p5().overflow_x_scroll().track_scroll(&b.file_tab_scroll);
        for file in b.files() {
            let Some(path) = file.path() else { continue };
            let id = file.id;
            let active = showing_file && id == b.file.id;
            let name = file_name(path);
            let close = tab_close(ElementId::NamedInteger("editor-tab-close".into(), id))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_file_tab(id);
                    cx.notify();
                }));
            strip = strip.child(
                div().id(ElementId::NamedInteger("editor-tab".into(), id))
                    .flex().flex_none().items_center().gap_1p5().max_w(px(230.)).h(px(27.))
                    .pl_2().pr_1().rounded_md().cursor_pointer()
                    .when(active, |d| d.bg(rgb(0xf0f0f2)))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(div().flex_none().child(file_icons::icon(name)))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .text_size(px(11.5)).text_color(rgb(if active { INK } else { MUTED }))
                        .child(name.to_string()))
                    .when(names.get(name).copied().unwrap_or(0) > 1, |d| d.child(
                        div().min_w_0().max_w(px(82.)).overflow_hidden().whitespace_nowrap()
                            .text_ellipsis().text_size(px(10.)).text_color(rgb(FAINT))
                            .child(if parent_path(path).is_empty() { ".".into() } else { parent_path(path).to_string() }),
                    ))
                    .when(file.dirty(), |d| d.child(div().flex_none().size(px(4.)).rounded_full().bg(rgb(ACCENT))))
                    .child(close)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.activate_file_tab(id);
                        cx.notify();
                    })),
            );
        }
        div().flex().flex_1().min_w_0().h_full().items_center().pl_1p5()
            .child(agent_tab).child(strip)
            .child(crate::swipe::keep_for(b.file_tab_scroll.clone())).into_any_element()
    }

    pub fn render_conversation_file_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.bench.doc.is_none() && self.bench.files().next().is_some()).then(|| {
            div().absolute().top(px(38.)).left_0().right_0().h(px(36.))
                .flex().pr(px(66.)).border_b_1().border_color(rgba(0x0000000d)).bg(rgb(0xffffff))
                .child(self.render_file_tabs(false, cx)).into_any_element()
        })
    }

    fn render_diff_view(&self, lines: &[DiffLine], lang: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        if lines.is_empty() {
            return empty_state("No differences to show.", None);
        }
        let lang = lang.to_string();
        let rows = align_diff(lines);
        let count = rows.len();
        let list = gpui::uniform_list(
            "doc-diff",
            count,
            cx.processor(move |_: &mut Gx, range: std::ops::Range<usize>, _, _| {
                range.filter_map(|i| rows.get(i)).map(|row| diff_row(row, &lang, width)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.bench.diff_scroll.clone())
        .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
        .flex_1()
        .min_h_0()
        .py_2()
        .font_family(crate::platform::MONO_FONT)
        .text_size(px(11.5));
        let side_width = (width / 2.).max(1.);
        div().flex_1().min_h_0().flex().flex_col()
            .child(div().w(px(side_width * 2.)).h(px(26.)).flex().flex_none().items_center()
                .bg(rgb(0xf7f7f8)).border_b_1().border_color(rgba(0x0000000d))
                .font_family(crate::platform::MONO_FONT).text_size(px(10.)).text_color(rgb(FAINT))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().border_r_1().border_color(rgba(0x0000000d)).child("OLD"))
                .child(div().w(px(side_width)).h_full().flex().items_center().px_3().child("NEW")))
            .child(list)
            .child(crate::swipe::keep_for_list(self.bench.diff_scroll.clone()))
            .into_any_element()
    }

    fn render_file_body(&self, v: &Viewed, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        if let Some(media) = &b.file.media_preview {
            return self.render_media_preview(media, &v.path, width, cx);
        }
        if let Some(n) = &v.note {
            return div().px_5().pt_4().text_size(px(12.)).text_color(rgb(FAINT)).child(n.clone()).into_any_element();
        }
        if b.file.markdown_preview && is_markdown_file(&v.path) {
            return self.render_markdown_preview(&v.path, width, cx);
        }
        // Syntax colours for the whole file, as byte ranges.
        let mut colors: Vec<(std::ops::Range<usize>, Hsla)> = Vec::new();
        let mut at = 0;
        for line in b.file.code.text.split('\n') {
            for (r, t) in md::highlight(line, &v.lang) {
                if let Some(c) = token_style(t).color {
                    colors.push((at + r.start..at + r.end, c));
                }
            }
            at += line.len() + 1;
        }
        let matches = b.matches();
        let (sel_a, sel_b) = b.file.code.selection_range();
        let current = matches.iter().position(|r| r.start == sel_a && r.end == sel_b);
        let marks: Vec<(std::ops::Range<usize>, Hsla)> =
            matches.iter().map(|r| (r.clone(), rgba(0xf5c54266).into())).collect();
        let lines = b.file.code.text.matches('\n').count() + 1;
        let gutter = if self.editor_settings.line_numbers { 30. + lines.to_string().len() as f32 * 7.5 } else { 16. };
        let element = CodeElement {
            view: cx.entity(),
            pick: |g: &Gx| &g.bench.file.code,
            pick_mut: |g: &mut Gx| &mut g.bench.file.code,
            takes_input: b.editing_code && self.palette.is_none(),
            caret_on: self.caret_on,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            line_bg: rgba(0x00000008).into(),
            number: rgb(0xc7c7cc).into(),
            number_active: rgb(MUTED).into(),
            line_numbers: self.editor_settings.line_numbers,
            colors,
            marks,
            gutter: px(gutter),
            viewport_width: px(width),
            word_wrap: self.editor_settings.word_wrap,
            scroll: b.file.code_scroll.clone(),
        };
        let scroller = div()
            .id("code-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .flex()
            .items_start()
            .pt_2()
            .overflow_y_scroll()
            .overflow_x_hidden()
            .when(!self.editor_settings.word_wrap, |d| d.overflow_scroll())
            .track_scroll(&b.file.code_scroll)
            .cursor(gpui::CursorStyle::IBeam)
            .font_family(crate::platform::MONO_FONT)
            .text_size(px(12.))
            .line_height(px(20.))
            .text_color(rgb(BODY))
            .child(element)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_code_mouse_down));
        let mut col = div().relative().flex_1().min_h_0().min_w_0().flex().flex_col().child(scroller)
            .child(crate::swipe::keep_for(b.file.code_scroll.clone()));
        if b.find_open {
            col = col.child(self.render_find_bar(matches.len(), current, cx));
        }
        col.into_any_element()
    }

    fn render_media_preview(&self, media: &MediaPreview, path: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let play_in_browser = matches!(media, MediaPreview::External { kind: MediaKind::Audio | MediaKind::Video });
        let open_button = || {
            let path = path.to_string();
            let label = if play_in_browser { "Play in gx Browser" } else { "Open in system viewer" };
            text_button("media-open-external", label).on_click(cx.listener(move |this, _, _, cx| {
                if this.remote_host.is_some() {
                    this.set_notice("Open this media file on its remote host.");
                } else if let Ok(url) = url::Url::from_file_path(this.workspace.join(&path)) {
                    if play_in_browser {
                        this.open_browser(Some(url.as_str()));
                    } else {
                        cx.open_url(url.as_str());
                    }
                }
            }))
        };
        let content = match media {
            MediaPreview::Image { image, bytes } => {
                let format = path.rsplit('.').next().unwrap_or("image").to_ascii_uppercase();
                div().flex().flex_col().items_center().gap_3().py_5().px_5()
                    .child(gpui::img(image.clone())
                        .max_w(px((width - 48.).max(220.)))
                        .max_h(px(760.))
                        .object_fit(gpui::ObjectFit::Contain))
                    .child(div().text_size(px(11.5)).text_color(rgb(FAINT))
                        .child(format!("{format} · {}", byte_size(*bytes))))
                    .when(self.remote_host.is_none(), |d| d.child(open_button()))
            }
            MediaPreview::External { kind } => {
                let (label, glyph) = match kind {
                    MediaKind::Audio => ("Audio file", "♫"),
                    MediaKind::Video => ("Video file", "▶"),
                    MediaKind::Image(_) => ("Image file", "▧"),
                };
                div().flex().flex_col().items_center().justify_center().flex_1().gap_3().px_6()
                    .child(div().size(px(56.)).rounded_full().bg(rgb(0xf1f1f3)).flex().items_center().justify_center()
                        .text_size(px(22.)).text_color(rgb(MUTED)).child(glyph))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(file_name(path).to_string()))
                    .child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(label))
                    .when(self.remote_host.is_none(), |d| d.child(open_button()))
                    .when(self.remote_host.is_some(), |d| d.child(
                        div().text_size(px(11.5)).text_color(rgb(FAINT)).child("Open this file on its remote host to play it."),
                    ))
            }
        };
        div().id("media-preview-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(content).into_any_element()
    }

    /// Reads a file of this workspace, wherever it is, off the main thread.
    pub(crate) fn file_reader(&self, rel: String) -> impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static {
        let dir = Directory::from_view(self);
        move || dir.read_file_preview(&rel)
    }

    fn render_markdown_preview(&self, path: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let source = &self.bench.file.code.text;
        let mut content = div().mx_auto().w_full().max_w(px(width.min(900.))).flex().flex_col().gap_3().px_6().py_5();
        for (index, block) in md::parse(source).into_iter().enumerate().take(5000) {
            match block {
                md::MdBlock::Para { text, spans, kind, links } => {
                    let styled = StyledText::new(SharedString::from(text.clone())).with_highlights(markdown_span_styles(&spans));
                    let ranges: Vec<_> = links.iter().map(|(range, _)| range.clone()).collect();
                    let targets: Vec<_> = links.into_iter().map(|(_, target)| target).collect();
                    let view = cx.entity().downgrade();
                    let current_path = path.to_string();
                    let paragraph = InteractiveText::new(
                        ElementId::Name(format!("markdown-{index}").into()),
                        styled,
                    ).on_click(ranges, move |which, _, app| {
                        let Some(target) = targets.get(which).cloned() else { return };
                        let _ = view.update(app, |this, cx| {
                            if target.starts_with("https://") || target.starts_with("http://") {
                                this.open_browser(Some(&target));
                                return;
                            }
                            if target.starts_with('#') || target.is_empty() {
                                return;
                            }
                            let workspace = match this.workspace.canonicalize() {
                                Ok(path) => path,
                                Err(_) => return,
                            };
                            let linked = workspace.join(parent_path(&current_path)).join(&target);
                            let linked = match linked.canonicalize() {
                                Ok(path) if path.starts_with(&workspace) => path,
                                _ => return,
                            };
                            let Ok(relative) = linked.strip_prefix(&workspace) else { return };
                            this.view_file(&relative.to_string_lossy().replace('\\', "/"), cx);
                            cx.notify();
                        });
                    });
                    let mut row = div().text_color(rgb(BODY)).child(paragraph);
                    match kind {
                        md::ParaKind::Heading => {
                            row = row.text_size(px(19.)).line_height(relative(1.35)).font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK)).mt_2().mb_1();
                        }
                        md::ParaKind::Quote => {
                            row = row.pl_3().border_l_2().border_color(rgb(0xd7d7dc)).text_color(rgb(0x68686e))
                                .text_size(px(13.)).line_height(relative(1.55));
                        }
                        md::ParaKind::Body => {
                            row = row.text_size(px(13.)).line_height(relative(1.6));
                        }
                    }
                    content = content.child(row);
                }
                md::MdBlock::Code { text, lang } => {
                    let mut lines = div().flex().flex_col().gap_0p5().px_3().py_2();
                    for line in text.lines().take(4000) {
                        let shown = if line.is_empty() { " ".to_string() } else { line.to_string() };
                        let highlights: Vec<_> = md::highlight(&shown, &lang).into_iter()
                            .map(|(range, token)| (range, token_style(token))).collect();
                        lines = lines.child(div().whitespace_nowrap().font_family(crate::platform::MONO_FONT)
                            .text_size(px(11.5)).line_height(px(19.)).text_color(rgb(BODY))
                            .child(StyledText::new(SharedString::from(shown)).with_highlights(highlights)));
                    }
                    content = content.child(div().rounded_md().border_1().border_color(rgb(0xe8e8eb)).bg(rgb(0xf7f7f8))
                        .when(!lang.is_empty(), |d| d.child(div().px_3().pt_2().text_size(px(10.)).text_color(rgb(FAINT)).child(lang)))
                        .child(lines));
                }
                md::MdBlock::Table { rows, header } => {
                    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                    let mut table = div().flex().flex_col().text_size(px(12.5)).line_height(relative(1.5));
                    for (row_index, cells) in rows.into_iter().enumerate() {
                        let is_header = header && row_index == 0;
                        let mut row = div().flex().gap_3().py_1p5().border_b_1()
                            .border_color(rgb(if is_header { 0xdedee2 } else { 0xf0f0f2 }))
                            .when(is_header, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)));
                        let mut cells = cells.into_iter();
                        for _ in 0..columns {
                            let (text, spans) = cells.next().unwrap_or_default();
                            let styled = StyledText::new(SharedString::from(text)).with_highlights(markdown_span_styles(&spans));
                            row = row.child(div().flex_1().flex_basis(px(0.)).min_w_0().child(styled));
                        }
                        table = table.child(row);
                    }
                    content = content.child(table);
                }
                md::MdBlock::Media { alt, src } => {
                    let base = self.workspace.join(parent_path(path));
                    let mut seen = self.doc_media.borrow_mut();
                    if seen.0 != path {
                        *seen = (path.to_string(), Default::default());
                    }
                    let media = crate::media::Media::cached(&seen.1, 0, &alt, &src);
                    let media = self.render_media(format!("markdown-media-{index}"), &media, &base, width.min(900.) - 48., cx);
                    content = content.child(div().flex().child(media));
                }
                md::MdBlock::Rule => {
                    content = content.child(div().my_1().h(px(1.)).bg(rgb(0xe8e8eb)));
                }
            }
        }
        div().id("markdown-preview-scroll").flex_1().min_h_0().min_w_0().overflow_y_scroll().track_scroll(&self.bench.file.code_scroll)
            .child(content).into_any_element()
    }

    /// The floating find (and replace) box at the editor's top right.
    fn render_find_bar(&self, total: usize, current: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let field = |id: &'static str, placeholder: &'static str, which: u8, editing: bool| {
            let input = PromptElement {
                view: cx.entity(),
                placeholder: placeholder.into(),
                width: px(190.),
                caret_on: self.caret_on && editing,
                caret: rgb(ACCENT).into(),
                selection: rgba(0x4a6cf733).into(),
                placeholder_color: rgb(0xb0b0b5).into(),
                chips: Vec::new(),
                pick: if which == 0 { |g: &Gx| &g.bench.find } else { |g: &Gx| &g.bench.replace },
                pick_mut: if which == 0 { |g: &mut Gx| &mut g.bench.find } else { |g: &mut Gx| &mut g.bench.replace },
                takes_input: editing && self.palette.is_none(),
            };
            div()
                .id(id)
                .w(px(206.))
                .px_2()
                .py(px(4.))
                .rounded_md()
                .bg(rgb(0xf5f5f7))
                .border_1()
                .border_color(rgb(if editing { 0xcfcfd4 } else { 0xf5f5f7 }))
                .cursor(gpui::CursorStyle::IBeam)
                .text_size(px(12.))
                .line_height(relative(1.4))
                .text_color(rgb(INK))
                .overflow_hidden()
                .child(input)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.bench.blur();
                        if which == 0 {
                            this.bench.editing_find = true;
                        } else {
                            this.bench.editing_replace = true;
                        }
                        this.touch_caret();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
        };
        let count = if b.find.text.is_empty() {
            String::new()
        } else if total == 0 {
            "No results".into()
        } else {
            match current {
                Some(i) => format!("{} of {total}", i + 1),
                None => format!("{total} found"),
            }
        };
        let small = |id: &'static str, label: &'static str| icon_button(id, label).text_size(px(12.));
        let find_row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                small("find-toggle-replace", if b.replace_open { "⌄" } else { "›" }).on_click(cx.listener(|this, _, _, cx| {
                    this.bench.replace_open = !this.bench.replace_open;
                    cx.notify();
                })),
            )
            .child(field("find-field", "Find", 0, b.editing_find))
            .child(
                div()
                    .id("find-case")
                    .h(px(22.))
                    .px_1()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if b.find_case { ACCENT } else { MUTED }))
                    .when(b.find_case, |d| d.bg(rgba(0x4a6cf71a)))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child("Aa")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bench.find_case = !this.bench.find_case;
                        cx.notify();
                    })),
            )
            .child(div().w(px(64.)).text_size(px(11.)).text_color(rgb(if total == 0 && !b.find.text.is_empty() { DEL_FG } else { MUTED })).child(count))
            .child(small("find-prev", "↑").on_click(cx.listener(|this, _, _, cx| {
                this.find_step(false);
                cx.notify();
            })))
            .child(small("find-next", "↓").on_click(cx.listener(|this, _, _, cx| {
                this.find_step(true);
                cx.notify();
            })))
            .child(small("find-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_find();
                cx.notify();
            })));
        let mut bar = div()
            .absolute()
            .top(px(8.))
            .right(px(18.))
            .flex()
            .flex_col()
            .gap_1()
            .p_1p5()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .child(find_row);
        if b.replace_open {
            let btn = |id: &'static str, label: &'static str| text_button(id, label).py_0p5();
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(26.))
                    .child(field("replace-field", "Replace", 1, b.editing_replace))
                    .child(btn("replace-one", "Replace").on_click(cx.listener(|this, _, _, cx| {
                        this.replace_one();
                        cx.notify();
                    })))
                    .child(btn("replace-all", "All").on_click(cx.listener(|this, _, _, cx| {
                        this.replace_all();
                        cx.notify();
                    }))),
            );
        }
        bar.into_any_element()
    }
}

fn markdown_span_styles(spans: &md::Spans) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    spans.iter().map(|(range, span)| {
        let style = match span {
            md::Span::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
            md::Span::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
            md::Span::Strike => HighlightStyle {
                strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: Some(rgb(MUTED).into()) }),
                color: Some(rgb(MUTED).into()),
                ..Default::default()
            },
            md::Span::Code => HighlightStyle {
                background_color: Some(rgb(0xf0f0f2).into()),
                color: Some(rgb(0x303035).into()),
                ..Default::default()
            },
            md::Span::Link => HighlightStyle { color: Some(rgb(ACCENT).into()), ..Default::default() },
        };
        (range.clone(), style)
    }).collect()
}

fn byte_size(bytes: usize) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.)
    } else {
        format!("{bytes} B")
    }
}

/// Align each run of additions and removals into a left/right pair.
fn align_diff(lines: &[DiffLine]) -> Vec<DiffRow> {
    fn flush(out: &mut Vec<DiffRow>, old: &mut Vec<DiffCell>, new: &mut Vec<DiffCell>) {
        for index in 0..old.len().max(new.len()) {
            out.push(DiffRow::Sides { old: old.get(index).cloned(), new: new.get(index).cloned() });
        }
        old.clear();
        new.clear();
    }
    let mut rows = Vec::new();
    let mut old = Vec::new();
    let mut new = Vec::new();
    for line in lines {
        match line.kind {
            LineKind::Hunk => {
                flush(&mut rows, &mut old, &mut new);
                rows.push(DiffRow::Hunk(line.text.clone()));
            }
            LineKind::Ctx => {
                flush(&mut rows, &mut old, &mut new);
                let old_cell = DiffCell { kind: LineKind::Ctx, number: line.old.unwrap_or_default(), text: line.text.clone() };
                let new_cell = DiffCell { kind: LineKind::Ctx, number: line.new.unwrap_or_default(), text: line.text.clone() };
                rows.push(DiffRow::Sides { old: Some(old_cell), new: Some(new_cell) });
            }
            LineKind::Del => old.push(DiffCell {
                kind: LineKind::Del,
                number: line.old.unwrap_or_default(),
                text: line.text.clone(),
            }),
            LineKind::Add => new.push(DiffCell {
                kind: LineKind::Add,
                number: line.new.unwrap_or_default(),
                text: line.text.clone(),
            }),
        }
    }
    flush(&mut rows, &mut old, &mut new);
    rows
}

fn diff_row(row: &DiffRow, lang: &str, width: f32) -> AnyElement {
    match row {
        DiffRow::Hunk(text) => div()
            .w(px(width))
            .h(px(26.))
            .flex()
            .items_center()
            .px_4()
            .mt_1()
            .bg(rgba(0x4a6cf70a))
            .text_color(rgb(MUTED))
            .whitespace_nowrap()
            .overflow_hidden()
            .child(if text.is_empty() { "⋯".to_string() } else { format!("⋯   {text}") })
            .into_any_element(),
        DiffRow::Sides { old, new } => {
            let side_width = (width / 2.).max(1.);
            div().w(px(side_width * 2.)).flex().font_family(crate::platform::MONO_FONT)
                .text_size(px(11.5)).line_height(px(20.))
                .child(diff_side(old.as_ref(), lang, side_width))
                .child(diff_side(new.as_ref(), lang, side_width))
                .into_any_element()
        }
    }
}

fn diff_side(cell: Option<&DiffCell>, lang: &str, width: f32) -> AnyElement {
    let Some(cell) = cell else {
        return div().w(px(width)).min_w(px(width)).h(px(22.)).flex_none()
            .border_r_1().border_color(rgba(0x00000008)).into_any_element();
    };
    let (bg, foreground) = match cell.kind {
        LineKind::Add => {
            let (fill, text) = diff_colors(true);
            (Some(fill), text)
        }
        LineKind::Del => {
            let (fill, text) = diff_colors(false);
            (Some(fill), text)
        }
        _ => (None, rgb(0xb5b5bb)),
    };
    let shown = if cell.text.is_empty() { " ".to_string() } else { cell.text.replace('\t', "    ") };
    let highlights: Vec<_> = md::highlight(&shown, lang).into_iter().map(|(range, token)| (range, token_style(token))).collect();
    div().w(px(width)).min_w(px(width)).h(px(22.)).flex_none().flex().items_center().overflow_hidden()
        .whitespace_nowrap().border_r_1().border_color(rgba(0x00000008)).when_some(bg, |d, color| d.bg(color))
        .child(div().w(px(42.)).flex_none().pr_2().flex().justify_end().text_color(foreground).child(cell.number.to_string()))
        .child(div().min_w_0().flex_1().overflow_hidden().text_color(foreground)
            .child(StyledText::new(SharedString::from(shown)).with_highlights(highlights)))
        .into_any_element()
}

/// Opaque, theme-aware diff colors. The former 7–8% overlays disappeared on
/// custom dark backgrounds, so changed rows now carry their own contrast.
fn diff_colors(added: bool) -> (gpui::Rgba, gpui::Rgba) {
    let palette = crate::theme::palette();
    let dark = palette.map_or_else(crate::theme::is_dark, |p| p.is_dark());
    let base = palette.map_or(if dark { 0x161618 } else { 0xffffff }, |p| p.bg);
    let (tone, foreground, strength) = match (dark, added) {
        (true, true) => (0x16843e, 0xb5f4c3, 0.58),
        (true, false) => (0xb53232, 0xffb8b2, 0.52),
        (false, true) => (0x8bd99c, 0x236b35, 0.46),
        (false, false) => (0xf39a94, 0x9a302b, 0.42),
    };
    let fill = crate::theme::mix(base, tone, strength);
    (gpui::rgb(fill), gpui::rgb(foreground))
}

// ---------- small pieces ----------

fn chevron(open: bool) -> gpui::Div {
    let icon = svg().path("icons/chevron.svg").size(px(10.)).text_color(rgb(MUTED));
    let icon = if open { icon.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::FRAC_PI_2))) } else { icon };
    div().w(px(12.)).h(px(12.)).flex_none().flex().items_center().justify_center().child(icon)
}

/// A folder name; compacted chains show their slashes faintly.
fn dir_label(name: &str) -> gpui::Div {
    let mut row = div().flex().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.5)).text_color(rgb(INK));
    for (i, part) in name.split('/').enumerate() {
        if i > 0 {
            row = row.child(div().px_0p5().text_color(rgb(FAINT)).child("/"));
        }
        row = row.child(part.to_string());
    }
    row
}

fn icon_button(id: impl Into<ElementId>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_md()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
        .cursor_pointer()
        .child(label)
}

fn text_button(id: &'static str, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px_2p5()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgba(0x00000014))
        .text_size(px(11.5))
        .text_color(rgb(BODY))
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.into())
}

fn empty_state(text: &str, action: Option<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .pt(px(48.))
        .px_6()
        .text_size(px(12.5))
        .text_color(rgb(FAINT))
        .child(text.to_string())
        .children(action)
        .into_any_element()
}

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
            let new_branch = crate::menu_row("branch-new".into(), false)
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
                    crate::menu_row("branch-new-worktree".into(), false)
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
                    crate::menu_row(ElementId::NamedInteger("branch".into(), i as u64), false)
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
            let menu = crate::menu_panel()
                .id("branch-menu")
                .w(px(260.))
                .border_0()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.bench.branch_menu = None;
                    cx.notify();
                }))
                .child(list);
            holder = holder.child(gpui::deferred(div().absolute().top(px(22.)).left_0().child(crate::fade_in(menu, "branch-menu-in".into()))).with_priority(1));
        }
        Some(holder.into_any_element())
    }

    /// `git switch -c`: a new branch from the current one, off the main
    /// thread. The name prompt stays open with git's message if it fails.
    fn create_branch(&mut self, name: String, cx: &mut Context<Self>) {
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

    fn toggle_branch_menu(&mut self, cx: &mut Context<Self>) {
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
    fn switch_branch(&mut self, branch: String, cx: &mut Context<Self>) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_listing_adds_folders_and_drops_deleted_files() {
        let output = b"src/main.rs\0src/gone.rs\0README.md\0empty/\0\0src/gone.rs\0";
        let listing = parse_remote_listing(output, 100);
        assert_eq!(listing.paths, ["README.md", "empty/", "src/", "src/main.rs"]);
        assert!(listing.partial.is_empty());
        // find's output: ./-prefixed, folders already listed.
        let listing = parse_remote_listing(b"./a/\0./a/b.txt\0./.DS_Store\0", 100);
        assert_eq!(listing.paths, ["a/", "a/b.txt"]);
    }

    #[test]
    fn remote_listing_over_the_limit_keeps_every_top_level_folder() {
        let mut output = Vec::new();
        for d in 1..=50 {
            for f in 1..=1000 {
                output.extend_from_slice(format!("d{d:02}/f{f:04}\0").as_bytes());
            }
        }
        let listing = parse_remote_listing(&output, 20_000);
        assert_eq!(listing.paths.len(), 20_000);
        assert!(listing.paths.contains(&"d50/".to_string()));
        // Every top-level folder shows; the ones cut short are noted, the top isn't.
        assert!(listing.partial.contains("d50") && listing.partial.contains("d20"), "{:?}", listing.partial);
        assert!(!listing.partial.contains("") && !listing.partial.contains("d01"));
        assert_eq!(group_thousands(20_000), "20,000");
    }

    #[test]
    fn opening_a_partial_folder_fills_it_in() {
        let mut output = Vec::new();
        for d in ["a", "b"] {
            for f in 0..10 {
                output.extend_from_slice(format!("{d}/f{f}\0{d}/deep/g{f}\0").as_bytes());
            }
        }
        let top = parse_remote_listing(&output, 12);
        assert!(top.partial.contains("a") && top.partial.contains("b"), "{:?}", top.partial);
        let (mut paths, mut partial) = (top.paths, top.partial);
        // What `remote_listing("a", …)` returns: the folder's own entries, under "a/".
        let mut sub = parse_remote_listing(&output[..output.len() / 2], 100);
        assert!(sub.paths.iter().all(|p| p.starts_with("a/")));
        sub.partial.insert("a/deep".into());
        merge_listing(&mut paths, &mut partial, "a", sub);
        // "a/" itself, a/deep/, ten files in each.
        assert_eq!(paths.iter().filter(|p| p.starts_with("a/")).count(), 22);
        assert!(!partial.contains("a") && partial.contains("a/deep") && partial.contains("b"));
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let tree = build_tree(&refs);
        assert_eq!(tree.iter().find(|n| n.name == "a").unwrap().children.len(), 11);
    }

    #[test]
    fn remote_listing_script_uses_git_and_skips_dependencies() {
        let (files, partial) = (|| {
            let dir = std::env::temp_dir().join(format!("gx-listing-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for path in ["keep/a.txt", "data/big.bin", ".venv/lib/x.py", "sub/empty/.keep"] {
                // uv and `python -m venv` mark the venv ignored like this.
                std::fs::create_dir_all(dir.join(".venv")).unwrap();
                std::fs::write(dir.join(".venv/.gitignore"), "*\n").unwrap();
                std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
                std::fs::write(dir.join(path), "").unwrap();
            }
            std::fs::remove_file(dir.join("sub/empty/.keep")).unwrap();
            std::fs::create_dir_all(dir.join("fresh")).unwrap();
            std::fs::write(dir.join(".gitignore"), "data/\n").unwrap();
            let ok = std::process::Command::new("git").arg("init").arg("-q").arg(&dir).status().is_ok_and(|s| s.success());
            let script = remote_listing_script();
            let out = std::process::Command::new("sh").arg("-c").arg(&script).current_dir(&dir).output().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            if !ok {
                return (vec!["git missing".to_string()], HashSet::new());
            }
            let listing = parse_remote_listing(&out.stdout, 100);
            (listing.paths, listing.partial)
        })();
        if files == ["git missing"] {
            return;
        }
        assert!(partial.is_empty());
        assert!(files.contains(&"keep/a.txt".to_string()), "{files:?}");
        // A folder just made is listed; one holding only ignored files isn't.
        assert!(files.contains(&"fresh/".to_string()), "{files:?}");
        assert!(!files.iter().any(|f| f.starts_with("data") || f.starts_with(".venv")), "{files:?}");
    }

    #[test]
    fn editor_settings_preserve_defaults_and_round_trip() {
        let mut settings: EditorSettings = serde_json::from_str(r#"{"line_numbers": false}"#).unwrap();
        assert!(!settings.line_numbers);
        assert!(settings.auto_pairs);
        assert!(settings.word_wrap);
        assert!(settings.auto_save == AutoSave::OnNavigation);
        assert!(settings.indentation == Indentation::Detect);

        settings.auto_save = AutoSave::AfterDelay;
        settings.word_wrap = false;
        settings.indentation = Indentation::Tabs;
        let json = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<EditorSettings>(&json).unwrap() == settings);
    }

    #[test]
    fn delayed_save_waits_for_the_latest_edit_and_in_flight_upload() {
        let mut bench = Workbench { doc: Some(Doc::File), ..Default::default() };
        let now = Instant::now();
        let next_edit = now + Duration::from_millis(500);
        bench.schedule_save(AutoSave::AfterDelay, now);
        bench.schedule_save(AutoSave::AfterDelay, next_edit);
        assert!(!bench.file.auto_save_ready(now + AUTO_SAVE_DELAY));
        assert!(bench.file.auto_save_ready(next_edit + AUTO_SAVE_DELAY));

        let (_tx, result) = mpsc::channel();
        bench.file.remote_save = Some(RemoteSave { result, quiet: true });
        assert!(!bench.file.auto_save_ready(next_edit + AUTO_SAVE_DELAY));
        bench.file.remote_save = None;
        assert!(bench.file.auto_save_ready(next_edit + AUTO_SAVE_DELAY));

        bench.schedule_save(AutoSave::OnNavigation, next_edit);
        assert!(!bench.file.auto_save_ready(next_edit + AUTO_SAVE_DELAY));
    }

    #[test]
    fn switching_file_tabs_keeps_order_and_buffer_state() {
        let file = |id, path: &str| FileBuffer {
            id,
            viewing: Some(Viewed { path: path.into(), lang: "rust".into(), note: None }),
            ..Default::default()
        };
        let mut bench = Workbench { file: file(1, "one.rs"), ..Default::default() };
        bench.file_tabs.insert(2, file(2, "two.rs"));
        bench.file.code.insert("draft");
        bench.file.code.select_range(1..3);
        bench.file.code_scroll.set_offset(gpui::point(px(0.), px(-120.)));

        let (send, result) = mpsc::channel();
        bench.file.remote_save = Some(RemoteSave { result, quiet: true });
        assert!(bench.select_file(2));
        assert_eq!(bench.files().map(|file| file.id).collect::<Vec<_>>(), [1, 2]);
        send.send(("draft".into(), Ok(()))).unwrap();
        assert!(bench.file_tabs.get_mut(&1).unwrap().poll_save(&mut None));
        assert!(bench.file.saved.is_empty());

        assert!(bench.select_file(1));
        assert_eq!(bench.file.code.selected_text(), Some("ra"));
        assert_eq!(bench.file.code_scroll.offset().y, px(-120.));
        assert!(!bench.file.dirty());
        bench.file.code.undo();
        assert!(bench.file.code.text.is_empty());
    }

    #[test]
    fn local_save_keeps_an_external_edit() {
        let path = std::env::temp_dir().join(format!("gx-save-{:x}", rand::random::<u64>()));
        std::fs::write(&path, b"original").unwrap();
        assert!(write_local_file(&path, b"original", b"gx edit").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"gx edit");

        std::fs::write(&path, b"external edit").unwrap();
        assert!(!write_local_file(&path, b"gx edit", b"next gx edit").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"external edit");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn file_operations_keep_existing_destinations() {
        let root = std::env::temp_dir().join(format!("gx-files-{:x}", rand::random::<u64>()));
        std::fs::create_dir(&root).unwrap();
        let dir = Directory { path: root.clone(), host: None };
        dir.change_file(&FileChange::Create { path: "folder".into(), directory: true }).unwrap();
        let create = FileChange::Create { path: "folder/draft.txt".into(), directory: false };
        dir.change_file(&create).unwrap();
        std::fs::write(root.join("folder/draft.txt"), "draft").unwrap();
        std::fs::write(root.join("folder/taken.txt"), "existing").unwrap();
        assert!(dir.change_file(&create).is_err());
        assert!(dir.change_file(&FileChange::Rename { from: "folder/draft.txt".into(), to: "folder/taken.txt".into() }).is_err());
        assert_eq!(std::fs::read_to_string(root.join("folder/taken.txt")).unwrap(), "existing");
        dir.change_file(&FileChange::Rename { from: "folder/draft.txt".into(), to: "folder/renamed.txt".into() }).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("folder/renamed.txt")).unwrap(), "draft");
        assert!(named_child("folder", "../outside").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tree_directory_markers_do_not_make_blank_files() {
        let tree = build_tree(&["site/", "site/src/", "site/src/main.ts", "empty/"]);
        assert_eq!(tree.len(), 2);
        assert!(tree[0].dir && tree[0].children.is_empty());
        let src = &tree[1].children[0];
        assert_eq!(src.path, "site/src");
        assert_eq!(src.children.len(), 1);
        assert_eq!(src.children[0].name, "main.ts");
    }

    #[test]
    fn local_tree_detects_external_changes_in_nested_directories_without_git() {
        let root = std::env::temp_dir().join(format!("gx-tree-{:x}", rand::random::<u64>()));
        let nested = root.join("folder/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let (files, dirs) = scan_local_tree(&root, None).unwrap();
        assert!(files.contains(&"folder/nested/".to_string()));
        assert!(scan_local_tree(&root, Some(&dirs)).is_none());

        // Leave room for the filesystem's directory timestamp granularity.
        let advance_clock = || std::thread::sleep(Duration::from_millis(30));
        advance_clock();
        std::fs::write(nested.join("new.txt"), "external").unwrap();
        let (files, dirs) = scan_local_tree(&root, Some(&dirs)).unwrap();
        assert!(files.contains(&"folder/nested/new.txt".to_string()));

        advance_clock();
        std::fs::rename(nested.join("new.txt"), nested.join("renamed.txt")).unwrap();
        let (files, dirs) = scan_local_tree(&root, Some(&dirs)).unwrap();
        assert!(!files.contains(&"folder/nested/new.txt".to_string()));
        assert!(files.contains(&"folder/nested/renamed.txt".to_string()));

        advance_clock();
        std::fs::remove_file(nested.join("renamed.txt")).unwrap();
        let (files, _) = scan_local_tree(&root, Some(&dirs)).unwrap();
        assert!(!files.contains(&"folder/nested/renamed.txt".to_string()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remote_file_commands_quote_names_and_protect_existing_items() {
        let root = std::env::temp_dir().join(format!("gx-remote-files-{:x}", rand::random::<u64>()));
        std::fs::create_dir(&root).unwrap();
        let run = |change| {
            let script = crate::remote::in_folder(&root, &remote_file_change(&change).unwrap());
            std::process::Command::new("sh").args(["-c", &script]).output().unwrap().status.success()
        };
        let folder = "it's a folder";
        let from = format!("{folder}/file.txt");
        let to = format!("{folder}/renamed.txt");
        assert!(run(FileChange::Create { path: folder.into(), directory: true }));
        assert!(run(FileChange::Create { path: from.clone(), directory: false }));
        std::fs::write(root.join(&from), "original").unwrap();
        assert!(!run(FileChange::Create { path: from.clone(), directory: false }));
        assert!(run(FileChange::Rename { from, to: to.clone() }));
        assert_eq!(std::fs::read_to_string(root.join(&to)).unwrap(), "original");
        assert!(run(FileChange::Delete(folder.into())));
        assert!(!root.join(&to).exists());
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remote_git_status_batches_commands_and_preserves_nul_delimiters() {
        let path = std::env::temp_dir().join(format!("gx-status-{:x}", rand::random::<u64>()));
        std::fs::create_dir(&path).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q", "-b", "example"])
            .current_dir(&path).status().unwrap().success());
        std::fs::write(path.join("spaces.txt"), b"hello").unwrap();
        let marker = "gx-test-marker";
        let script = crate::remote::in_folder(&path, &status_script(marker));
        let output = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        std::fs::remove_dir_all(&path).unwrap();
        assert!(output.status.success());
        let git = parse_status_frames(&output.stdout, marker).unwrap();
        assert_eq!(git[0].as_deref(), Some("true\n"));
        assert!(git[1].is_none());
        assert_eq!(git[2].as_deref(), Some("example\n"));
        assert_eq!(git[7].as_deref(), Some("?? spaces.txt\0"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_save_preserves_newer_edits_and_rejects_partial_uploads() {
        use std::{io::Write, process::{Command, Stdio}};
        let path = std::env::temp_dir().join(format!("gx-save-{:x}", rand::random::<u64>()));
        std::fs::create_dir(&path).unwrap();
        let name = "it's here.txt";
        let file = path.join(name);
        std::fs::write(&file, "old").unwrap();
        let script = crate::remote::in_folder(&path, &remote_save_script(name, 3, 6).unwrap());
        let run = |input: &[u8]| {
            let mut child = Command::new("sh").args(["-c", &script])
                .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            child.wait_with_output().unwrap().status.success()
        };
        assert!(!run(b"oldx"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
        assert!(run(b"oldnew"));
        assert!(!run(b"oldbad"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        std::fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn parses_hunks() {
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@ fn main\n a\n-b\n+c\n d\n";
        let lines = parse_diff(d);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].kind == LineKind::Hunk && lines[0].text == "fn main");
        assert_eq!((lines[2].kind == LineKind::Del, lines[2].old), (true, Some(2)));
        assert_eq!((lines[3].kind == LineKind::Add, lines[3].new), (true, Some(2)));
        assert_eq!(lines[4].new, Some(3));
    }

    #[test]
    fn tree_sorts_dirs_first() {
        let t = build_tree(&["b.rs", "src/a.rs", "A.md"]);
        let names: Vec<_> = t.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["src", "A.md", "b.rs"]);
    }

    #[test]
    fn compacts_single_folder_chains() {
        let t = compact(build_tree(&["examples/ios/server.py", "src/a.rs", "src/b/c.rs"]));
        let names: Vec<_> = t.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["examples/ios", "src"]);
        assert_eq!(t[0].path, "examples/ios");
    }

    #[test]
    fn reads_renames_in_numstat() {
        let m = numstat("3\t1\ta.rs\0");
        assert_eq!(m.get("a.rs"), Some(&(3, 1)));
        let m = numstat("2\t0\t\0old.rs\0new.rs\0");
        assert_eq!(m.get("new.rs"), Some(&(2, 0)));
    }
}
