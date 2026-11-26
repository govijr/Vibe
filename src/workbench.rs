//! The workbench side panel: source control (stage, commit, push) and a
//! file tree with an editor.
//!
//! Git runs as the `git` command in the background; the panel polls it
//! while it's open so the lists follow the agent's edits.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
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
/// Lines shown per file in a diff before it's cut short.
const DIFF_MAX: usize = 600;
/// Files bigger than this open as a note instead of in the editor.
const EDIT_MAX_BYTES: usize = 2_000_000;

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
enum LineKind {
    Hunk,
    Add,
    Del,
    Ctx,
}

#[derive(Clone)]
struct DiffLine {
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

#[derive(Default)]
pub struct Workbench {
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
}

impl Workbench {
    fn tab(&self) -> Tab {
        self.tab.unwrap_or(Tab::Changes)
    }

    pub fn change_count(&self) -> usize {
        let mut seen = HashSet::new();
        self.status.changes.iter().filter(|c| seen.insert(c.path.as_str())).count()
    }

    fn dirty(&self) -> bool {
        self.viewing.as_ref().is_some_and(|v| v.note.is_none()) && self.code.text != self.saved
    }
}

// ---------- git ----------

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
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

fn git_paths(dir: &Path, args: &[&str], paths: &[String]) -> Result<String, String> {
    let mut all: Vec<&str> = args.to_vec();
    all.push("--");
    all.extend(paths.iter().map(String::as_str));
    git(dir, &all)
}

fn has_head(dir: &Path) -> bool {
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

fn read_status(dir: &Path) -> Status {
    if git(dir, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Status::default();
    }
    let has_commits = has_head(dir);
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .or_else(|_| git(dir, &["rev-parse", "--short", "HEAD"]))
        .unwrap_or_default()
        .trim()
        .to_string();
    let upstream = git(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok();
    let (behind, ahead) = if upstream {
        let raw = git(dir, &["rev-list", "--left-right", "--count", "@{u}...HEAD"]).unwrap_or_default();
        let mut n = raw.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (n.next().unwrap_or(0), n.next().unwrap_or(0))
    } else {
        (0, 0)
    };
    let has_remote = git(dir, &["remote"]).is_ok_and(|r| !r.trim().is_empty());

    let raw = git(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]).unwrap_or_default();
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
    let staged = numstat(&git(dir, &["diff", "--cached", "--numstat", "-z"]).unwrap_or_default());
    let unstaged = numstat(&git(dir, &["diff", "--numstat", "-z"]).unwrap_or_default());
    for c in &mut changes {
        let counts = if c.staged { staged.get(&c.path) } else { unstaged.get(&c.path) };
        if let Some((a, d)) = counts {
            (c.added, c.removed) = (*a, *d);
        } else if c.status == '?' {
            c.added = std::fs::read(dir.join(&c.path))
                .ok()
                .filter(|b| !b.iter().take(8000).any(|&x| x == 0))
                .map(|b| b.iter().filter(|&&x| x == b'\n').count())
                .unwrap_or(0);
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Status { repo: true, branch, upstream, has_remote, has_commits, ahead, behind, changes }
}

fn read_diff(dir: &Path, change: &Change) -> Vec<DiffLine> {
    let text = if change.status == '?' {
        // `--no-index` exits 1 when files differ, so read stdout either way.
        Command::new("git")
            .args(["diff", "--no-index", "--no-color", "--", "/dev/null", &change.path])
            .current_dir(dir)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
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
    let home = std::env::var_os("HOME").ok_or("No home folder")?;
    let bin = PathBuf::from(home).join(".Trash");
    let name = path.file_name().ok_or("Bad path")?.to_string_lossy().into_owned();
    let mut dest = bin.join(&name);
    let mut n = 1;
    while dest.exists() {
        dest = bin.join(format!("{name} {n}"));
        n += 1;
    }
    std::fs::rename(path, &dest).map_err(|e| format!("Couldn't move to Trash: {e}"))
}

fn stage(dir: &Path, paths: &[String]) -> Result<String, String> {
    git_paths(dir, &["add", "-A"], paths).map(|_| String::new())
}

fn unstage(dir: &Path, paths: &[String]) -> Result<String, String> {
    if has_head(dir) {
        git_paths(dir, &["restore", "--staged"], paths)
    } else {
        git_paths(dir, &["rm", "--cached", "-r", "-q"], paths)
    }
    .map(|_| String::new())
}

/// Throw away unstaged changes: new files go to the Trash, the rest are
/// restored from what's staged (or the last commit).
fn discard(dir: &Path, changes: &[Change]) -> Result<String, String> {
    let (new, tracked): (Vec<&Change>, Vec<&Change>) = changes.iter().partition(|c| c.status == '?');
    for c in new {
        trash(&dir.join(&c.path))?;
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

fn commit(dir: &Path, message: &str, all: bool) -> Result<String, String> {
    if all {
        git(dir, &["add", "-A"])?;
    }
    git(dir, &["commit", "-q", "-m", message])?;
    Ok(git(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_default().trim().to_string())
}

fn push(dir: &Path) -> Result<String, String> {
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

fn pull(dir: &Path) -> Result<String, String> {
    git(dir, &["pull", "-q", "--ff-only"]).map(|_| "Pulled".into())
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
        if self.browser.open {
            self.close_browser();
        }
        self.bench.open = true;
        self.bench.tab = Some(tab);
        if tab == Tab::Files && self.bench.tree.is_none() {
            self.load_tree();
        }
        if tab != Tab::Files {
            self.bench.editing_code = false;
        }
        self.poll_git(cx);
    }

    pub fn close_workbench(&mut self) {
        self.autosave();
        self.bench.open = false;
        self.bench.editing_message = false;
        self.bench.editing_code = false;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
    }

    /// Forget everything about the old folder when the workspace changes.
    pub fn reset_workbench(&mut self) {
        self.autosave();
        let open = self.bench.open;
        let tab = self.bench.tab;
        self.bench = Workbench { open, tab, ..Default::default() };
    }

    fn load_tree(&mut self) {
        let files = compose::list_files(&self.workspace);
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        self.bench.tree = Some(build_tree(&refs));
    }

    fn set_notice(&mut self, text: impl Into<String>) {
        self.bench.notice = Some((text.into(), Instant::now()));
    }

    /// Called every frame: polls git, follows the open file on disk, and
    /// clears old notices.
    pub fn tick_workbench(&mut self, cx: &mut Context<Self>) {
        let every = if self.bench.open { Duration::from_millis(2000) } else { Duration::from_millis(8000) };
        if self.bench.last_poll.is_none_or(|t| t.elapsed() >= every) {
            self.poll_git(cx);
        }
        if self.bench.notice.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
            self.bench.notice = None;
            cx.notify();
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
                    cx.notify();
                }
            }
            self.bench.mtime = now;
        }
    }

    fn poll_git(&mut self, cx: &mut Context<Self>) {
        if self.bench.polling {
            return;
        }
        self.bench.polling = true;
        self.bench.last_poll = Some(Instant::now());
        let dir = self.workspace.clone();
        let expanded: HashSet<String> = self.bench.expanded.clone();
        cx.spawn(async move |this, cx| {
            let (status, diffs) = cx
                .background_executor()
                .spawn(async move {
                    let status = read_status(&dir);
                    let diffs: HashMap<String, Vec<DiffLine>> = status
                        .changes
                        .iter()
                        .filter(|c| expanded.contains(&c.key()))
                        .map(|c| (c.key(), read_diff(&dir, c)))
                        .collect();
                    (status, diffs)
                })
                .await;
            this.update(cx, |this, cx| {
                let b = &mut this.bench;
                b.polling = false;
                b.last_poll = Some(Instant::now());
                b.repo = Some(status.repo);
                b.status = status;
                let live: HashSet<String> = b.status.changes.iter().map(Change::key).collect();
                b.expanded.retain(|k| live.contains(k));
                // Keep diffs opened while this poll ran; refresh the rest.
                b.diffs.retain(|k, _| live.contains(k));
                b.diffs.extend(diffs);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run a git action off the main thread, then refresh.
    fn git_action(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&Path) -> Result<String, String> + Send + 'static) {
        if self.bench.busy {
            return;
        }
        self.bench.busy = true;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
        let dir = self.workspace.clone();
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
                    this.load_tree();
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

    fn toggle_diff(&mut self, c: &Change) {
        let k = c.key();
        if !self.bench.expanded.remove(&k) {
            self.bench.expanded.insert(k.clone());
            let lines = read_diff(&self.workspace, c);
            self.bench.diffs.insert(k, lines);
        }
    }

    /// Save the open file if it has unsaved edits.
    fn autosave(&mut self) {
        if self.bench.dirty() {
            self.save_file();
        }
    }

    pub fn save_file(&mut self) {
        let Some(v) = &self.bench.viewing else { return };
        if v.note.is_some() {
            return;
        }
        let path = self.workspace.join(&v.path);
        let name = file_name(&v.path).to_string();
        match std::fs::write(&path, self.bench.code.text.as_bytes()) {
            Ok(()) => {
                self.bench.saved = self.bench.code.text.clone();
                self.bench.mtime = mtime(&path);
                self.bench.last_poll = None;
                self.set_notice(format!("Saved {name}"));
            }
            Err(e) => self.set_notice(format!("Couldn't save {name}: {e}")),
        }
    }

    pub fn view_file(&mut self, rel: &str, cx: &mut Context<Self>) {
        self.autosave();
        self.open_workbench(Tab::Files, cx);
        // Open the folders leading to it so "back" lands in the right place.
        let parts: Vec<&str> = rel.split('/').collect();
        for i in 1..parts.len() {
            self.bench.dirs_open.insert(parts[..i].join("/"));
        }
        let path = self.workspace.join(rel);
        let lang = lang_for(rel);
        let note = match std::fs::read(&path) {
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
        self.bench.editing_code = note.is_none();
        self.bench.editing_message = false;
        self.browser.editing_address = false;
        self.bench.mtime = mtime(&path);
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

    /// Tab in the code editor: the file's own indent unit.
    pub fn code_indent(&mut self) {
        let text = &self.bench.code.text;
        let tabs = text.lines().take(400).filter(|l| l.starts_with('\t')).count();
        let spaces = text.lines().take(400).filter(|l| l.starts_with("  ")).count();
        self.bench.code.insert(if tabs > spaces { "\t" } else { "    " });
    }

    fn on_code_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.editing_message = false;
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
    pub fn render_workbench(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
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
            .border_l_1()
            .border_color(rgba(0x00000012))
            .bg(rgb(0xffffff))
            .pt(px(30.))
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
                let init = text_button("git-init", "Start tracking changes").on_click(cx.listener(|this, _, _, cx| {
                    this.git_action(cx, |dir| git(dir, &["init", "-q"]).map(|_| "Started a git repository".into()));
                    cx.notify();
                }));
                return empty_state("This folder isn't a git repository.", Some(init.into_any_element()));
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
                .child(
                    item("m-push", if s.ahead > 0 { format!("Push  ↑{}", s.ahead) } else { "Push".into() }, s.has_commits)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_action(cx, push);
                            cx.notify();
                        })),
                )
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
        if let Some((n, _)) = &b.notice {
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

    fn render_section(&self, staged: bool, changes: &[&Change], width: f32, cx: &mut Context<Self>) -> AnyElement {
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
                if b.expanded.contains(&c.key()) {
                    if let Some(lines) = b.diffs.get(&c.key()) {
                        let indent = 22. + depth as f32 * 12.;
                        col = col.child(div().pl(px(indent)).child(render_diff_lines(lines, &lang_for(&c.path), width - indent - 20.)));
                    }
                }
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
        let open = self.bench.expanded.contains(&c.key());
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
                                .font_family("Menlo")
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
                    .font_family("Menlo")
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color))
                    .child(letter),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bench.confirm = None;
                this.toggle_diff(&change);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        if b.viewing.is_some() {
            return self.render_editor(cx);
        }
        let Some(tree) = &b.tree else { return empty_state("Reading files…", None) };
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
                            .font_family("Menlo")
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

    fn render_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let Some(v) = &b.viewing else { return div().into_any_element() };
        let dirty = b.dirty();
        let crumb = div()
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .pb_2()
            .flex_none()
            .child(icon_button("viewer-back", "‹").on_click(cx.listener(|this, _, _, cx| {
                this.autosave();
                this.bench.viewing = None;
                this.bench.editing_code = false;
                cx.notify();
            })))
            .child(file_icons::icon(file_name(&v.path)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().flex_none().text_size(px(12.5)).text_color(rgb(INK)).child(file_name(&v.path).to_string()))
                    .child(div().min_w_0().text_ellipsis().text_size(px(11.5)).text_color(rgb(FAINT)).child(v.path.clone())),
            )
            .when(dirty, |d| {
                d.child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(ACCENT))).child(
                    text_button("save-file", "Save  ⌘S").on_click(cx.listener(|this, _, _, cx| {
                        this.save_file();
                        cx.notify();
                    })),
                )
            });
        let mut col = div().flex().flex_col().size_full().child(crumb);
        if let Some(n) = &v.note {
            return col.child(div().px_4().pt_2().text_size(px(12.)).text_color(rgb(FAINT)).child(n.clone())).into_any_element();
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
        let lines = b.code.text.matches('\n').count() + 1;
        let gutter = 26. + lines.to_string().len() as f32 * 7.5;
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
            colors,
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
                    .font_family("Menlo")
                    .text_size(px(11.5))
                    .line_height(px(19.))
                    .text_color(rgb(BODY))
                    .child(element)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_code_mouse_down)),
            );
        col = col.child(scroller);
        if let Some((n, _)) = &b.notice {
            col = col.child(div().flex_none().px_4().py_1p5().text_size(px(11.)).text_color(rgb(FAINT)).child(n.clone()));
        }
        col.into_any_element()
    }
}

// ---------- small pieces ----------

fn render_diff_lines(lines: &[DiffLine], lang: &str, width: f32) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .flex_none()
        .mr_1()
        .mt_0p5()
        .mb_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgba(0x0000000a))
        .bg(rgb(0xfafafb))
        .overflow_hidden()
        .font_family("Menlo")
        .text_size(px(11.))
        .line_height(relative(1.65))
        .max_w(px(width));
    for l in lines.iter().take(DIFF_MAX) {
        if l.kind == LineKind::Hunk {
            col = col.child(
                div()
                    .px_3()
                    .py_0p5()
                    .text_color(rgb(FAINT))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(if l.text.is_empty() { "⋯".to_string() } else { format!("⋯  {}", l.text) }),
            );
            continue;
        }
        let bg = match l.kind {
            LineKind::Add => Some(ADD_BG),
            LineKind::Del => Some(DEL_BG),
            _ => None,
        };
        let num = l.new.or(l.old).map(|n| n.to_string()).unwrap_or_default();
        let (sign, sign_color) = match l.kind {
            LineKind::Add => ("+", ADD_FG),
            LineKind::Del => ("−", DEL_FG),
            _ => (" ", FAINT),
        };
        let shown = if l.text.is_empty() { " ".to_string() } else { l.text.replace('\t', "    ") };
        let hl: Vec<_> = md::highlight(&shown, lang).into_iter().map(|(r, t)| (r, token_style(t))).collect();
        col = col.child(
            div()
                .flex()
                .whitespace_nowrap()
                .when_some(bg, |d, bg| d.bg(rgba(bg)))
                .child(div().w(px(38.)).flex_none().pr_2().flex().justify_end().text_color(rgb(0xc7c7cc)).child(num))
                .child(div().w(px(14.)).flex_none().text_color(rgb(sign_color)).child(sign))
                .child(div().text_color(rgb(BODY)).child(StyledText::new(SharedString::from(shown)).with_highlights(hl))),
        );
    }
    if lines.len() > DIFF_MAX {
        col = col.child(div().px_3().text_color(rgb(MUTED)).child(format!("… {} more lines", lines.len() - DIFF_MAX)));
    }
    col.into_any_element()
}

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

fn text_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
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
        .child(label)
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

#[cfg(test)]
mod tests {
    use super::*;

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
