//! The workbench side panel: source control (stage, commit, push) and a
//! file tree with an editor.
//!
//! Git runs as the `git` command in the background; the panel polls it
//! while it's open so the lists follow the agent's edits.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{
    div, prelude::*, relative, svg, AnyElement, Context, ElementId, FontWeight, Hsla, MouseButton, MouseDownEvent,
    ScrollHandle, SharedString, StyledText,
};

use crate::{
    compose,
    editor::{CodeElement, Editor, PromptElement},
    file_icons, md,
    theme::{px, rgb, rgba},
    token_style, Gx, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED,
};

const ADD_BG: u32 = 0x34c75914;
const ADD_FG: u32 = 0x2d6a3e;
const DEL_BG: u32 = 0xff3b3012;
const DEL_FG: u32 = 0x9b2c2c;
const MOD_FG: u32 = 0x895503;
/// Files bigger than this open as a note instead of in the editor.
const EDIT_MAX_BYTES: usize = 2_000_000;
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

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
    pub indentation: Indentation,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { auto_save: AutoSave::default(), line_numbers: true, auto_pairs: true, indentation: Indentation::default() }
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
    dirs_open: HashSet<String>,
    viewing: Option<Viewed>,
    pub code: Editor,
    saved: String,
    pub editing_code: bool,
    code_scroll: ScrollHandle,
    mtime: Option<SystemTime>,
    last_disk_check: Option<Instant>,
    loading_tree: bool,
    remote_save: Option<RemoteSave>,
    save_conflict: bool,
    save_due: Option<Instant>,
    file_request: u64,
}

struct RemoteSave {
    result: mpsc::Receiver<(String, Result<(), String>)>,
    quiet: bool,
}

impl Workbench {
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
            (self.code.text.clone(), q.clone())
        } else {
            (self.code.text.to_ascii_lowercase(), q.to_ascii_lowercase())
        };
        hay.match_indices(&needle).take(5000).map(|(i, m)| i..i + m.len()).collect()
    }

    fn dirty(&self) -> bool {
        matches!(self.doc, Some(Doc::File))
            && self.viewing.as_ref().is_some_and(|v| v.note.is_none())
            && self.code.text != self.saved
    }

    fn schedule_save(&mut self, mode: AutoSave, now: Instant) {
        self.save_due = (mode == AutoSave::AfterDelay && matches!(self.doc, Some(Doc::File)))
            .then(|| now + AUTO_SAVE_DELAY);
    }

    fn auto_save_ready(&self, now: Instant) -> bool {
        self.save_due.is_some_and(|due| now >= due)
            && self.remote_save.is_none()
            && self.code.ime_marked().is_none()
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

#[derive(Clone)]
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

    fn write_remote_file(&self, rel: &str, before: String, after: &str) -> Result<(), String> {
        let script = remote_save_script(rel, before.len(), before.len() + after.len())?;
        let mut upload = before.into_bytes();
        upload.extend_from_slice(after.as_bytes());
        self.remote(&script, Some(upload)).map(|_| ())
    }

    fn files(&self) -> Result<Vec<String>, String> {
        if self.host.is_none() {
            return Ok(compose::list_files(&self.path));
        }
        let output = self.remote(r#"
            if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
                git ls-files -z --cached --others --exclude-standard
            else
                find . -mindepth 1 \( -name '.*' -o -name node_modules -o -name target -o -name dist -o -name build -o -name vendor \) -prune -o -type f -print0
            fi
        "#, None)?;
        let mut files: Vec<_> = output.split(|&byte| byte == 0)
            .filter_map(|file| std::str::from_utf8(file).ok())
            .map(|file| file.strip_prefix("./").unwrap_or(file))
            .filter(|file| !file.is_empty())
            .take(20_000)
            .map(str::to_string).collect();
        files.sort();
        files.dedup();
        Ok(files)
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

fn build_tree(paths: &[&str]) -> Vec<Node> {
    fn insert(nodes: &mut Vec<Node>, parts: &[&str], prefix: String) {
        let Some((first, rest)) = parts.split_first() else { return };
        let path = if prefix.is_empty() { first.to_string() } else { format!("{prefix}/{first}") };
        let dir = !rest.is_empty();
        let pos = match nodes.iter().position(|n| n.name == *first && n.dir == dir) {
            Some(p) => p,
            None => {
                nodes.push(Node { name: first.to_string(), path: path.clone(), dir, children: Vec::new() });
                nodes.len() - 1
            }
        };
        insert(&mut nodes[pos].children, rest, path);
    }
    fn sort(nodes: &mut [Node]) {
        nodes.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        for n in nodes {
            sort(&mut n.children);
        }
    }
    let mut root = Vec::new();
    for p in paths {
        let parts: Vec<&str> = p.split('/').collect();
        insert(&mut root, &parts, String::new());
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
        "md" => "markdown",
        e => e,
    }
    .to_string()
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

    pub fn open_workbench(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.make_room(crate::docks::Tool::Workbench);
        self.bench.open = true;
        self.bench.tab = Some(tab);
        if tab == Tab::Files && self.bench.tree.is_none() {
            self.load_tree(cx);
        }
        if tab != Tab::Files {
            self.bench.editing_code = false;
        }
        self.poll_git(cx);
    }

    pub fn close_workbench(&mut self) {
        self.save_before_leaving_file();
        self.bench.open = false;
        self.bench.editing_message = false;
        self.bench.editing_code = false;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
    }

    /// Forget everything about the old folder when the workspace changes.
    pub fn reset_workbench(&mut self) {
        let open = self.bench.open;
        let tab = self.bench.tab;
        self.bench = Workbench { open, tab, ..Default::default() };
    }

    fn load_tree(&mut self, cx: &mut Context<Self>) {
        let dir = Directory::from_view(self);
        if dir.host.is_none() {
            let files = compose::list_files(&dir.path);
            let refs: Vec<&str> = files.iter().map(String::as_str).collect();
            self.bench.tree = Some(build_tree(&refs));
            return;
        }
        if self.bench.loading_tree {
            return;
        }
        self.bench.loading_tree = true;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                let files = dir.files()?;
                let refs: Vec<&str> = files.iter().map(String::as_str).collect();
                Ok::<_, String>(build_tree(&refs))
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.bench.loading_tree = false;
                match result {
                    Ok(tree) => this.bench.tree = Some(tree),
                    Err(error) => this.set_notice(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn set_notice(&mut self, text: impl Into<String>) {
        self.bench.notice = Some((text.into(), Instant::now()));
    }

    /// Called every frame: polls git, follows the open file on disk, and
    /// clears old notices.
    pub fn tick_workbench(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_host.is_some();
        if remote {
            self.tick_remote_save(cx);
        }
        if self.bench.auto_save_ready(Instant::now()) {
            self.try_save_file(true);
            cx.notify();
        }
        let every = if self.bench.open && !remote { Duration::from_millis(2000) } else { Duration::from_millis(8000) };
        if (!remote || (self.shown && self.bench.open)) && self.bench.last_poll.is_none_or(|t| t.elapsed() >= every) {
            self.poll_git(cx);
        }
        if self.bench.notice.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
            self.bench.notice = None;
            cx.notify();
        }
        if remote {
            return;
        }
        // Pick up edits made on disk (by the agent, say) while there are none here.
        let due = self.bench.last_disk_check.is_none_or(|t| t.elapsed() > Duration::from_millis(1500));
        if let (true, Some(v)) = (due, &self.bench.viewing) {
            self.bench.last_disk_check = Some(Instant::now());
            let path = self.workspace.join(&v.path);
            let now = mtime(&path);
            if now != self.bench.mtime && v.note.is_none() && !self.bench.dirty() {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let mut at = self.bench.code.cursor().min(text.len());
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    self.bench.code.set_text(&text);
                    self.bench.code.move_to(at);
                    self.bench.saved = text;
                    self.bench.save_conflict = false;
                    self.bench.mtime = now;
                    cx.notify();
                }
            }
        }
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
        if !self.save_before_leaving_file() {
            return;
        }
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

    /// Back to the conversation.
    pub fn close_doc(&mut self) {
        if !self.save_before_leaving_file() {
            return;
        }
        self.bench.file_request += 1;
        self.bench.doc = None;
        self.bench.viewing = None;
        self.bench.blur();
        self.bench.find_open = false;
    }

    // ---------- find and replace ----------

    pub fn open_find(&mut self, replace: bool) {
        if !matches!(self.bench.doc, Some(Doc::File)) || self.bench.viewing.as_ref().is_some_and(|v| v.note.is_some()) {
            return;
        }
        let b = &mut self.bench;
        if let Some(sel) = b.code.selected_text().filter(|t| !t.contains('\n')) {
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
        self.bench.editing_code = true;
        self.touch_caret();
    }

    /// Select the next (or previous) match after the selection.
    pub fn find_step(&mut self, forward: bool) {
        let m = self.bench.matches();
        if m.is_empty() {
            return;
        }
        let e = &self.bench.code;
        let (start, end) = e.selection_range();
        let pick = if forward {
            m.iter().find(|r| r.start >= end).or(m.first())
        } else {
            m.iter().rev().find(|r| r.end <= start).or(m.last())
        };
        if let Some(r) = pick.cloned() {
            self.bench.code.select_range(r);
            self.bench.code.reveal = true;
        }
    }

    /// While typing a query, jump to the first match from where the selection starts.
    pub fn find_incremental(&mut self) {
        let m = self.bench.matches();
        let start = self.bench.code.selection_range().0;
        if let Some(r) = m.iter().find(|r| r.start >= start).or(m.first()).cloned() {
            self.bench.code.select_range(r);
            self.bench.code.reveal = true;
        }
    }

    /// Replace the selected match, then move on to the next.
    pub fn replace_one(&mut self) {
        let m = self.bench.matches();
        let (start, end) = self.bench.code.selection_range();
        if m.iter().any(|r| r.start == start && r.end == end) {
            let with = self.bench.replace.text.clone();
            self.bench.code.insert(&with);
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
        let mut text = self.bench.code.text.clone();
        for r in m.iter().rev() {
            text.replace_range(r.clone(), &with);
        }
        let at = self.bench.code.cursor().min(text.len());
        let mut at = at;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        // One edit, so one undo puts everything back.
        self.bench.code.select_all();
        self.bench.code.insert(&text);
        self.bench.code.move_to(at);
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

    /// Keep the current buffer until a local write or remote upload succeeds.
    pub fn save_before_leaving_file(&mut self) -> bool {
        if self.bench.dirty() {
            self.try_save_file(false);
        }
        !self.bench.dirty() && self.bench.remote_save.is_none()
    }

    pub fn save_file(&mut self) {
        self.try_save_file(false);
    }

    fn try_save_file(&mut self, quiet: bool) {
        if self.bench.remote_save.is_some() {
            return;
        }
        self.bench.save_due = None;
        if !self.bench.dirty() || (quiet && self.bench.save_conflict) {
            return;
        }
        let Some(v) = &self.bench.viewing else { return };
        if self.remote_host.is_some() {
            let dir = Directory::from_view(self);
            let rel = v.path.clone();
            let before = self.bench.saved.clone();
            let after = self.bench.code.text.clone();
            let (tx, rx) = mpsc::channel();
            self.bench.remote_save = Some(RemoteSave { result: rx, quiet });
            if !quiet {
                self.set_notice("Saving to remote host…");
            }
            std::thread::spawn(move || {
                let result = dir.write_remote_file(&rel, before, &after);
                let _ = tx.send((after, result));
            });
            return;
        }
        let path = self.workspace.join(&v.path);
        let name = file_name(&v.path).to_string();
        match write_local_file(&path, self.bench.saved.as_bytes(), self.bench.code.text.as_bytes()) {
            Ok(true) => {
                self.bench.save_conflict = false;
                self.bench.saved = self.bench.code.text.clone();
                self.bench.mtime = mtime(&path);
                self.bench.last_poll = None;
                if !quiet {
                    self.set_notice(format!("Saved {name}"));
                }
            }
            Ok(false) => {
                self.bench.save_conflict = true;
                self.set_notice(format!("{name} changed on disk. Copy your edits and reload to review the changes."));
            }
            Err(e) => self.set_notice(format!("Couldn't save {name}: {e}")),
        }
    }

    fn tick_remote_save(&mut self, cx: &mut Context<Self>) {
        let Some(save) = &self.bench.remote_save else { return };
        let quiet = save.quiet;
        match save.result.try_recv() {
            Ok((text, Ok(()))) => {
                self.bench.save_conflict = false;
                self.bench.saved = text;
                self.bench.last_poll = None;
                if !quiet {
                    self.set_notice("Saved to remote host");
                }
            }
            Ok((_, Err(error))) => {
                self.bench.save_conflict = error.contains("The file changed on the host.");
                self.set_notice(error);
            }
            Err(mpsc::TryRecvError::Disconnected) => self.set_notice("The remote save stopped unexpectedly"),
            Err(mpsc::TryRecvError::Empty) => return,
        }
        self.bench.remote_save = None;
        cx.notify();
    }

    pub fn view_file(&mut self, rel: &str, cx: &mut Context<Self>) {
        if !self.save_before_leaving_file() {
            cx.notify();
            return;
        }
        let dir = Directory::from_view(self);
        if dir.host.is_none() {
            let result = dir.read_file(rel);
            self.show_file(rel, result);
            return;
        }
        let rel = rel.to_string();
        self.bench.file_request += 1;
        let request = self.bench.file_request;
        self.set_notice("Opening remote file…");
        cx.spawn(async move |this, cx| {
            let target = rel.clone();
            let result = cx.background_executor().spawn(async move { dir.read_file(&target) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.file_request == request && !this.bench.dirty() && this.bench.remote_save.is_none() {
                    this.bench.notice = None;
                    this.show_file(&rel, result);
                    cx.notify();
                }
            });
        }).detach();
    }

    fn show_file(&mut self, rel: &str, result: Result<Vec<u8>, String>) {
        self.bench.save_conflict = false;
        self.bench.save_due = None;
        // Open the folders leading to it so "back" lands in the right place.
        let parts: Vec<&str> = rel.split('/').collect();
        for i in 1..parts.len() {
            self.bench.dirs_open.insert(parts[..i].join("/"));
        }
        let lang = lang_for(rel);
        let note = match result {
            Err(e) => Some(format!("Couldn't open: {e}")),
            Ok(b) if b.len() > EDIT_MAX_BYTES => Some("This file is too large to edit here.".into()),
            Ok(b) if b.iter().take(8000).any(|&x| x == 0) => Some("Binary file".into()),
            Ok(b) => match String::from_utf8(b) {
                Ok(text) => {
                    self.bench.code = Editor::default();
                    self.bench.code.set_text(&text);
                    self.bench.code.move_to(0);
                    self.bench.saved = text;
                    None
                }
                Err(_) => Some("This file isn't UTF-8 text.".into()),
            },
        };
        self.bench.blur();
        self.bench.editing_code = note.is_none();
        self.bench.find_open = false;
        self.bench.doc = Some(Doc::File);
        self.browser.editing_address = false;
        self.bench.mtime = self.remote_host.is_none().then(|| mtime(&self.workspace.join(rel))).flatten();
        self.bench.code_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.bench.viewing = Some(Viewed { path: rel.to_string(), lang, note });
        self.touch_caret();
    }

    /// Enter in the code editor: a new line keeping the current indent.
    pub fn code_newline(&mut self) {
        let e = &mut self.bench.code;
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
        let text = &self.bench.code.text;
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
        let (a, b) = self.bench.code.selection_range();
        if self.bench.code.text[a..b].contains('\n') {
            self.code_cmd(CodeCmd::Indent);
        } else {
            self.bench.code.insert(unit);
        }
    }

    /// Run one of the editor's VS Code-style commands on the open file.
    pub fn code_cmd(&mut self, cmd: CodeCmd) {
        use crate::code_keys as k;
        let path = self.bench.viewing.as_ref().map(|v| v.path.clone()).unwrap_or_default();
        let unit = self.indent_unit();
        let e = &mut self.bench.code;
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
        let e = &mut self.bench.code;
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
        let e = &mut self.bench.code;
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
        let e = &mut self.bench.code;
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
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        self.bench.editing_code = true;
        let e = &mut self.bench.code;
        let ix = e.index_for_mouse(ev.position);
        match ev.click_count {
            2 => e.select_word_at(ix),
            n if n >= 3 => {
                let start = e.text[..ix].rfind('\n').map_or(0, |i| i + 1);
                let end = e.text[ix..].find('\n').map_or(e.text.len(), |i| ix + i + 1);
                e.select_range(start..end);
            }
            _ if ev.modifiers.shift => e.select_to(ix),
            _ => e.move_to(ix),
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
                    b.viewing.as_ref().map(|v| v.path.as_str()).unwrap_or("")
                ),
                14.,
            ))
            .into_any_element()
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
            placeholder: SharedString::from(format!("Message (↵ to commit on \"{branch}\")")),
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
        let showing = match (&b.doc, &b.viewing) {
            (Some(Doc::File), Some(v)) => Some(v.path.as_str()),
            _ => None,
        };
        let Some(tree) = &b.tree else {
            if self.remote_host.is_some() && !b.loading_tree {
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
                    .when(showing == Some(node.path.as_str()), |d| d.bg(rgb(0xf0f0f2)))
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_dir {
                            if !this.bench.dirs_open.remove(&path) {
                                this.bench.dirs_open.insert(path.clone());
                            }
                        } else {
                            this.view_file(&path, cx);
                        }
                        cx.notify();
                    })),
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
            Doc::File => (b.viewing.as_ref()?.path.clone(), None),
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
            .h(px(40.))
            .px_4()
            .border_b_1()
            .border_color(rgba(0x0000000d))
            .child(file_icons::icon(file_name(&path)))
            .child(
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
                    .when_some(staged_note, |d, staged| {
                        d.child(div().flex_none().text_size(px(11.)).text_color(rgb(MUTED)).child(if staged { "Staged" } else { "Working tree" }))
                    }),
            );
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
                let v = b.viewing.as_ref()?;
                if b.dirty() {
                    header = header.child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(ACCENT))).child(
                        text_button("save-file", format!("Save  {}", crate::keymap::hint("SaveFile"))).on_click(cx.listener(|this, _, _, cx| {
                            this.save_file();
                            cx.notify();
                        })),
                    );
                }
                if b.save_conflict && b.dirty() && b.remote_save.is_none() {
                    let rel = v.path.clone();
                    header = header.child(text_button("reload-edits", "Copy edits & reload").on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(this.bench.code.text.clone()));
                        this.bench.code.set_text(&this.bench.saved);
                        this.view_file(&rel, cx);
                        cx.notify();
                    })));
                }
                if v.note.is_none() {
                    header = header.child(icon_button("doc-find", "⌕").on_click(cx.listener(|this, _, _, cx| {
                        if this.bench.find_open {
                            this.close_find();
                        } else {
                            this.open_find(false);
                        }
                        cx.notify();
                    })));
                }
                self.render_file_body(v, cx)
            }
        };
        header = header.child(close);
        let mut col = div().size_full().flex().flex_col().pt(px(38.)).bg(rgb(0xffffff)).child(header).child(body);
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

    fn render_diff_view(&self, lines: &[DiffLine], lang: &str, width: f32, cx: &mut Context<Self>) -> AnyElement {
        if lines.is_empty() {
            return empty_state("No differences to show.", None);
        }
        let lang = lang.to_string();
        let count = lines.len();
        gpui::uniform_list(
            "doc-diff",
            count,
            cx.processor(move |this: &mut Gx, range: std::ops::Range<usize>, _, _| {
                let Some(Doc::Diff { lines, .. }) = &this.bench.doc else { return Vec::new() };
                range.filter_map(|i| lines.get(i)).map(|l| diff_row(l, &lang, width)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.bench.diff_scroll.clone())
        .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
        .flex_1()
        .min_h_0()
        .py_2()
        .font_family(crate::platform::MONO_FONT)
        .text_size(px(11.5))
        .into_any_element()
    }

    fn render_file_body(&self, v: &Viewed, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        if let Some(n) = &v.note {
            return div().px_5().pt_4().text_size(px(12.)).text_color(rgb(FAINT)).child(n.clone()).into_any_element();
        }
        // Syntax colours for the whole file, as byte ranges.
        let mut colors: Vec<(std::ops::Range<usize>, Hsla)> = Vec::new();
        let mut at = 0;
        for line in b.code.text.split('\n') {
            for (r, t) in md::highlight(line, &v.lang) {
                if let Some(c) = token_style(t).color {
                    colors.push((at + r.start..at + r.end, c));
                }
            }
            at += line.len() + 1;
        }
        let matches = b.matches();
        let (sel_a, sel_b) = b.code.selection_range();
        let current = matches.iter().position(|r| r.start == sel_a && r.end == sel_b);
        let marks: Vec<(std::ops::Range<usize>, Hsla)> =
            matches.iter().map(|r| (r.clone(), rgba(0xf5c54266).into())).collect();
        let lines = b.code.text.matches('\n').count() + 1;
        let gutter = if self.editor_settings.line_numbers { 30. + lines.to_string().len() as f32 * 7.5 } else { 16. };
        let element = CodeElement {
            view: cx.entity(),
            pick: |g: &Gx| &g.bench.code,
            pick_mut: |g: &mut Gx| &mut g.bench.code,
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
            scroll: b.code_scroll.clone(),
        };
        let scroller = div()
            .id("code-scroll")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&b.code_scroll)
            .cursor(gpui::CursorStyle::IBeam)
            .child(
                div()
                    .pt_2()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(rgb(BODY))
                    .child(element)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_code_mouse_down)),
            );
        let mut col = div().relative().flex_1().min_h_0().flex().flex_col().child(scroller);
        if b.find_open {
            col = col.child(self.render_find_bar(matches.len(), current, cx));
        }
        col.into_any_element()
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

/// One line of a full diff: old and new line numbers, sign, code.
/// `width` is the pane's, so line colours run edge to edge however short the line.
fn diff_row(l: &DiffLine, lang: &str, width: f32) -> AnyElement {
    if l.kind == LineKind::Hunk {
        return div()
            .min_w(px(width))
            .h(px(26.))
            .flex()
            .items_center()
            .px_4()
            .mt_1()
            .bg(rgba(0x4a6cf70a))
            .text_color(rgb(MUTED))
            .whitespace_nowrap()
            .child(if l.text.is_empty() { "⋯".to_string() } else { format!("⋯   {}", l.text) })
            .into_any_element();
    }
    let (bg, sign, sign_color) = match l.kind {
        LineKind::Add => (Some(ADD_BG), "+", ADD_FG),
        LineKind::Del => (Some(DEL_BG), "−", DEL_FG),
        _ => (None, " ", FAINT),
    };
    let shown = if l.text.is_empty() { " ".to_string() } else { l.text.replace('\t', "    ") };
    let hl: Vec<_> = md::highlight(&shown, lang).into_iter().map(|(r, t)| (r, token_style(t))).collect();
    let num = |n: Option<usize>| {
        div().w(px(44.)).flex_none().pr_2().flex().justify_end().text_color(rgb(0xc7c7cc)).child(n.map(|n| n.to_string()).unwrap_or_default())
    };
    div()
        .min_w(px(width))
        .h(px(20.))
        .flex()
        .items_center()
        .whitespace_nowrap()
        .when_some(bg, |d, bg| d.bg(rgba(bg)))
        .child(num(l.old))
        .child(num(l.new))
        .child(div().w(px(20.)).flex_none().flex().justify_center().text_color(rgb(sign_color)).child(sign))
        .child(div().pr_6().text_color(rgb(BODY)).child(StyledText::new(SharedString::from(shown)).with_highlights(hl)))
        .into_any_element()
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
            let mut list = div().id("branch-list").flex().flex_col().max_h(px(280.)).overflow_y_scroll();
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
        self.flash = Some(format!("Switching to {branch}…"));
        cx.spawn(async move |this, cx| {
            let b = branch.clone();
            let result = cx.background_executor().spawn(async move { git(&dir, &["switch", &b]) }).await;
            this.update(cx, |this, cx| {
                this.flash = Some(match result {
                    Ok(_) => format!("On {branch}"),
                    Err(e) => e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("Couldn't switch branch").to_string(),
                });
                this.bench.last_poll = None;
                this.bench.tree = None;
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
    fn editor_settings_preserve_defaults_and_round_trip() {
        let mut settings: EditorSettings = serde_json::from_str(r#"{"line_numbers": false}"#).unwrap();
        assert!(!settings.line_numbers);
        assert!(settings.auto_pairs);
        assert!(settings.auto_save == AutoSave::OnNavigation);
        assert!(settings.indentation == Indentation::Detect);

        settings.auto_save = AutoSave::AfterDelay;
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
        assert!(!bench.auto_save_ready(now + AUTO_SAVE_DELAY));
        assert!(bench.auto_save_ready(next_edit + AUTO_SAVE_DELAY));

        let (_tx, result) = mpsc::channel();
        bench.remote_save = Some(RemoteSave { result, quiet: true });
        assert!(!bench.auto_save_ready(next_edit + AUTO_SAVE_DELAY));
        bench.remote_save = None;
        assert!(bench.auto_save_ready(next_edit + AUTO_SAVE_DELAY));

        bench.schedule_save(AutoSave::OnNavigation, next_edit);
        assert!(!bench.auto_save_ready(next_edit + AUTO_SAVE_DELAY));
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
