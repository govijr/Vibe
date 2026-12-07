//! The storage manager: what takes room on this computer, what of it is
//! safe to delete, and deleting it. Worktrees (gx's, Claude's, Codex's and
//! any other Git worktree of a known repository), build output in those
//! checkouts, Git data, and package-manager and toolchain caches.
//!
//! A scan runs on threads of its own and sends what it finds as it goes,
//! biggest first once drawn. Nothing is deleted without a second click,
//! and a worktree's uncommitted or unique work is kept under
//! refs/gx/discarded before it goes (see `remove_worktree`).

use super::*;
use crate::storage::{self, Action, Category, Item, Safety};
use std::{
    collections::HashSet,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::Instant,
};

/// Folders developers keep their code in, searched for repositories.
/// Not Desktop, Documents or Downloads: macOS asks before an app reads
/// those, and folders there that gx knows about are scanned anyway.
const CODE_DIRS: &[&str] = &[
    "Developer", "dev", "Dev", "code", "Code", "src", "projects", "Projects", "repos", "Repos", "work", "Work", "git",
    "GitHub", "Sites", "workspace", "Workspace",
];

/// Below these, it isn't worth a row.
const MIN_BUILD: u64 = 1_000_000;
const MIN_CACHE: u64 = 10_000_000;
const MIN_GIT: u64 = 100_000_000;
/// Results stay fresh this long; reopening sooner shows them again.
const FRESH: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Storage {
    pub open: bool,
    pub items: Vec<Item>,
    pub disk: Option<(u64, u64)>,
    pub scanning: bool,
    pub done: usize,
    pub total: usize,
    complete: bool,
    scanned_at: Option<Instant>,
    pub filter: Option<Category>,
    /// The item (or "free-safe") waiting on a second click.
    pub confirm: Option<String>,
    /// Items being deleted.
    pub busy: HashSet<String>,
    pub message: Option<(String, bool)>,
    cancel: Arc<AtomicBool>,
    run: u64,
    pub scroll: gpui::ScrollHandle,
}

impl Storage {
    /// Shown, biggest first.
    pub fn shown(&self) -> Vec<&Item> {
        let mut items: Vec<&Item> = self.items.iter().filter(|i| self.filter.is_none_or(|f| i.category == f)).collect();
        items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.title.cmp(&b.title)));
        items
    }

    /// Counted once: build output inside a worktree is part of its size.
    pub fn total(&self, category: Option<Category>) -> u64 {
        self.counted().filter(|i| category.is_none_or(|c| i.category == c)).map(|i| i.bytes).sum()
    }

    /// The items whose bytes aren't already in a worktree's.
    pub fn counted(&self) -> impl Iterator<Item = &Item> {
        let trees: Vec<&PathBuf> =
            self.items.iter().filter(|i| i.category == Category::Worktrees).filter_map(|i| i.path.as_ref()).collect();
        self.items.iter().filter(move |i| {
            i.category == Category::Worktrees || !i.path.as_ref().is_some_and(|p| trees.iter().any(|t| p.starts_with(t)))
        })
    }

    /// What "Free safe space" deletes: build output and caches that come
    /// back on their own, and nothing in use. Worktrees are left to you.
    pub fn safe_batch(&self) -> Vec<&Item> {
        self.items
            .iter()
            .filter(|i| i.safety == Safety::Safe && matches!(i.action, Action::Delete { .. }))
            .filter(|i| matches!(i.category, Category::BuildOutput | Category::Caches))
            .filter(|i| !self.busy.contains(&i.key()))
            .collect()
    }
}

/// What a scan sends back.
enum Found {
    Disk(Option<(u64, u64)>),
    Total(usize),
    Item(Item),
    Step,
}

struct ScanInput {
    home: PathBuf,
    projects: Vec<PathBuf>,
    /// Folders open in a workspace.
    open: HashSet<PathBuf>,
}

enum Job {
    Worktree { project: PathBuf, path: PathBuf, branch: String, source: &'static str },
    Build { path: PathBuf, kind: &'static str, owner: String, open: bool },
    Known(&'static storage::Known, PathBuf),
    GitDir { repo: PathBuf },
}

impl Shell {
    pub(super) fn open_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = false;
        self.inbox = None;
        let s = &mut self.storage;
        s.open = true;
        s.confirm = None;
        s.message = None;
        let fresh = s.complete && s.scanned_at.is_some_and(|t| t.elapsed() < FRESH);
        if !fresh && !s.scanning {
            self.scan_storage(cx);
        }
        window.focus(&self.focus);
        cx.notify();
    }

    pub(super) fn close_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.storage;
        s.open = false;
        s.confirm = None;
        if s.scanning {
            // Stop walking the disk; the next opening starts again.
            s.cancel.store(true, Ordering::Relaxed);
            s.scanning = false;
            s.run += 1;
        }
        if let Some(v) = self.view(self.focused) {
            window.focus(&v.gx.read(cx).focus);
        }
        cx.notify();
    }

    pub(super) fn scan_storage(&mut self, cx: &mut Context<Self>) {
        let Some(home) = crate::platform::home_dir() else {
            self.storage.message = Some(("No home folder to look in.".into(), true));
            return;
        };
        let open = self.views.iter().filter(|v| v.machine.is_none()).map(|v| v.path.clone()).collect();
        let input = ScanInput { home, projects: self.projects.clone(), open };
        let s = &mut self.storage;
        s.cancel.store(true, Ordering::Relaxed);
        s.cancel = Arc::new(AtomicBool::new(false));
        s.run += 1;
        s.items.clear();
        s.scanning = true;
        s.complete = false;
        s.done = 0;
        s.total = 0;
        s.confirm = None;
        let (tx, rx) = async_channel::unbounded();
        let cancel = s.cancel.clone();
        let run = s.run;
        std::thread::spawn(move || scan(input, &tx, &cancel));
        cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let current = this
                    .update(cx, |this, cx| {
                        if this.storage.run != run {
                            return false;
                        }
                        for found in batch {
                            this.storage.took(found);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            // The scan hung up: it's finished.
            let _ = this.update(cx, |this, cx| {
                if this.storage.run == run {
                    let s = &mut this.storage;
                    s.scanning = false;
                    s.complete = true;
                    s.scanned_at = Some(Instant::now());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// First click asks, the second does it.
    pub(super) fn storage_action(&mut self, key: String, cx: &mut Context<Self>) {
        let s = &mut self.storage;
        if s.busy.contains(&key) {
            return;
        }
        if s.confirm.as_ref() != Some(&key) {
            s.confirm = Some(key);
            cx.notify();
            return;
        }
        s.confirm = None;
        let Some(item) = s.items.iter().find(|i| i.key() == key).cloned() else { return };
        s.busy.insert(key.clone());
        s.message = None;
        let home = crate::platform::home_dir().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let before = storage::disk_space(&home).map(|d| d.1);
            let action = item.action.clone();
            let (result, after, resized) = cx
                .background_executor()
                .spawn(async move {
                    let result = run_action(&action, &home);
                    // Commands and gc free some of it: measure what's left.
                    let resized = (result.is_ok() && !action.frees_all())
                        .then(|| item.path.as_ref().map(|p| storage::dir_size(p, &AtomicBool::new(false))))
                        .flatten();
                    (result, storage::disk_space(&home), resized)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let s = &mut this.storage;
                s.busy.remove(&key);
                s.disk = after.or(s.disk);
                let freed = match (before, after) {
                    (Some(b), Some((_, a))) => a.saturating_sub(b),
                    _ => 0,
                };
                match result {
                    Ok(done) => {
                        let gone = match s.items.iter_mut().find(|i| i.key() == key) {
                            Some(i) if !i.action.frees_all() && !matches!(i.action, Action::PruneWorktrees { .. }) => {
                                if let Some(bytes) = resized {
                                    i.bytes = bytes;
                                }
                                false
                            }
                            _ => true,
                        };
                        let freed = if gone { freed.max(item.bytes) } else { freed };
                        if gone {
                            s.items.retain(|i| i.key() != key);
                        }
                        let what = if freed > 0 { format!("Freed {}.", storage::format_bytes(freed)) } else { "Done.".into() };
                        s.message = Some((if done.is_empty() { what } else { format!("{what} {done}") }, false));
                        if matches!(item.action, Action::RemoveWorktree { .. } | Action::PruneWorktrees { .. }) {
                            this.refresh_tasks(cx);
                        }
                    }
                    Err(e) => s.message = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Delete every safe build output and cache (two clicks).
    pub(super) fn free_safe_space(&mut self, cx: &mut Context<Self>) {
        const KEY: &str = "free-safe";
        let s = &mut self.storage;
        if s.confirm.as_deref() != Some(KEY) {
            s.confirm = Some(KEY.into());
            cx.notify();
            return;
        }
        s.confirm = None;
        let batch: Vec<Item> = s.safe_batch().into_iter().cloned().collect();
        if batch.is_empty() {
            return;
        }
        for i in &batch {
            s.busy.insert(i.key());
        }
        s.message = Some((format!("Deleting {} items…", batch.len()), false));
        let home = crate::platform::home_dir().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let before = storage::disk_space(&home).map(|d| d.1);
            let (results, after) = cx
                .background_executor()
                .spawn(async move {
                    let results: Vec<(String, u64, Result<String, String>)> =
                        batch.iter().map(|i| (i.key(), i.bytes, run_action(&i.action, &home))).collect();
                    (results, storage::disk_space(&home))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let s = &mut this.storage;
                let mut freed = 0;
                let mut failed = Vec::new();
                for (key, bytes, result) in results {
                    s.busy.remove(&key);
                    match result {
                        Ok(_) => {
                            freed += bytes;
                            s.items.retain(|i| i.key() != key);
                        }
                        Err(e) => failed.push(e),
                    }
                }
                if let (Some(b), Some((_, a))) = (before, after) {
                    freed = freed.max(a.saturating_sub(b));
                }
                s.disk = after.or(s.disk);
                s.message = Some(match failed.first() {
                    None => (format!("Freed {}.", storage::format_bytes(freed)), false),
                    Some(e) => (format!("Freed {}, but {} couldn't be deleted: {e}", storage::format_bytes(freed), failed.len()), true),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Storage {
    fn took(&mut self, found: Found) {
        match found {
            Found::Disk(d) => self.disk = d,
            Found::Total(n) => self.total = n,
            Found::Item(item) => {
                self.done += 1;
                self.items.push(item);
            }
            Found::Step => self.done += 1,
        }
    }
}

/// Do what an item offers. Ok carries anything worth saying afterwards.
fn run_action(action: &Action, home: &Path) -> Result<String, String> {
    match action {
        Action::None => Ok(String::new()),
        Action::Delete { path, contents_only } => storage::delete(path, *contents_only, home).map(|_| String::new()),
        Action::RemoveWorktree { project, path, branch, uncommitted, unique } => {
            let wt = Worktree { path: path.clone(), branch: branch.clone(), base: None, uncommitted: *uncommitted, unapplied: *unique };
            remove_worktree(project, &wt).map(|m| if m == "Cleared." { String::new() } else { m })
        }
        Action::PruneWorktrees { project } => git(project, &["worktree", "prune"]).map(|_| String::new()),
        Action::GitGc { repo } => git(repo, &["gc", "--quiet"]).map(|_| String::new()),
        Action::Command { program, args } => {
            let out = crate::platform::background_command(program)
                .args(args)
                .output()
                .map_err(|e| format!("Couldn't run {program}: {e}"))?;
            if out.status.success() {
                Ok(String::new())
            } else {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(format!("{program} {} failed: {}", args.join(" "), err.trim().lines().last().unwrap_or("no reason given")))
            }
        }
    }
}

// ---------- the scan ----------

fn scan(input: ScanInput, tx: &async_channel::Sender<Found>, cancel: &AtomicBool) {
    let send = |f: Found| {
        let _ = tx.send_blocking(f);
    };
    let home = &input.home;
    send(Found::Disk(storage::disk_space(home)));

    // Repositories: saved folders, Claude Code's projects, folders code lives in.
    let mut seeds: Vec<PathBuf> = input.projects.clone();
    if let Some(index) = std::fs::read_to_string(home.join(".claude.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        if let Some(projects) = index["projects"].as_object() {
            seeds.extend(projects.keys().map(PathBuf::from));
        }
    }
    for dir in CODE_DIRS {
        find_repos(&home.join(dir), 3, &mut seeds, cancel);
    }
    let mut repos: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    for seed in seeds {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if !seed.join(".git").exists() {
            continue;
        }
        // A worktree's own .git is a file: its repository is elsewhere.
        let repo = if seed.join(".git").is_dir() { seed.canonicalize().unwrap_or(seed) } else { project_of(&seed) };
        if repo.join(".git").is_dir() && seen.insert(repo.clone()) {
            repos.push(repo);
        }
    }

    // Worktrees, and checkouts Git remembers whose folders are gone.
    let mut jobs = Vec::new();
    let mut checkouts: Vec<(PathBuf, String)> = repos.iter().map(|r| (r.clone(), folder_name(r))).collect();
    let mut seen_trees = HashSet::new();
    let external = external_worktrees::discover(&repos);
    for repo in &repos {
        let (trees, missing) = worktree_list(repo);
        if missing > 0 {
            send(Found::Item(prunable_item(repo, missing, home)));
        }
        for (path, branch) in trees {
            if !seen_trees.insert(path.clone()) {
                continue;
            }
            let source = if is_branch_worktree(&path) {
                "gx branch checkout"
            } else if worktrees_root().is_some_and(|r| path.starts_with(r.canonicalize().unwrap_or(r))) {
                "gx task"
            } else {
                match external.iter().find(|e| e.tree.path == path).map(|e| e.source) {
                    Some(WorktreeSource::Codex) => "Codex",
                    Some(WorktreeSource::Claude) => "Claude",
                    None => "Git worktree",
                }
            };
            checkouts.push((path.clone(), format!("{} › {}", folder_name(repo), folder_name(&path))));
            jobs.push(Job::Worktree { project: repo.clone(), path, branch, source });
        }
    }
    // Codex and Claude worktrees of repositories found only through them.
    for e in external {
        if seen_trees.insert(e.tree.path.clone()) {
            let label = match e.source { WorktreeSource::Codex => "Codex", WorktreeSource::Claude => "Claude" };
            checkouts.push((e.tree.path.clone(), format!("{} › {}", folder_name(&e.project), folder_name(&e.tree.path))));
            jobs.push(Job::Worktree { project: e.project, path: e.tree.path, branch: e.tree.branch, source: label });
        }
    }

    // Build output in every checkout, found side by side.
    let found = std::sync::Mutex::new(Vec::new());
    storage::par_each(&checkouts, 6, cancel, |(root, owner)| {
        let open = input.open.iter().any(|o| o.starts_with(root) || root.starts_with(o));
        let builds: Vec<Job> = storage::find_build_output(root, cancel)
            .into_iter()
            .map(|(path, kind)| Job::Build { path, kind, owner: owner.clone(), open })
            .collect();
        found.lock().unwrap().extend(builds);
    });
    jobs.extend(found.into_inner().unwrap_or_default());
    jobs.extend(repos.iter().map(|r| Job::GitDir { repo: r.clone() }));
    jobs.extend(storage::known_paths(home).into_iter().map(|(k, p)| Job::Known(k, p)));
    if cancel.load(Ordering::Relaxed) {
        return;
    }

    // Sizes, the slow part.
    send(Found::Total(jobs.len()));
    storage::par_each(&jobs, 6, cancel, |job| {
        send(match measure(job, &input, cancel) {
            Some(item) => Found::Item(item),
            None => Found::Step,
        })
    });
}

/// Repositories in `dir`, `depth` levels down, not inside one another.
fn find_repos(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, cancel: &AtomicBool) {
    if depth == 0 || cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || storage::is_build_dir_name(&name) || name == "Library" {
            continue;
        }
        let path = entry.path();
        if path.join(".git").exists() {
            out.push(path);
        } else {
            find_repos(&path, depth - 1, out, cancel);
        }
    }
}

/// A repository's linked worktrees (path, branch), and how many it lists
/// whose folders are gone.
fn worktree_list(repo: &Path) -> (Vec<(PathBuf, String)>, usize) {
    let Ok(out) = git(repo, &["worktree", "list", "--porcelain", "-z"]) else { return (Vec::new(), 0) };
    let mut trees = Vec::new();
    let mut missing = 0;
    for block in out.split("\0\0").skip(1) {
        let mut path = None;
        let mut branch = "detached".to_string();
        let mut prunable = false;
        for line in block.split('\0') {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
                branch = b.to_string();
            } else if line.starts_with("prunable") {
                prunable = true;
            }
        }
        let Some(path) = path else { continue };
        if prunable || !path.is_dir() {
            missing += 1;
        } else {
            trees.push((path.canonicalize().unwrap_or(path), branch));
        }
    }
    (trees, missing)
}

fn prunable_item(repo: &Path, missing: usize, home: &Path) -> Item {
    Item {
        category: Category::Worktrees,
        title: format!("{}: {missing} missing worktree{}", folder_name(repo), plural(missing)),
        detail: storage::tilde(repo, home),
        path: None,
        bytes: 0,
        safety: Safety::Safe,
        reason: "Git still lists checkouts whose folders were deleted. Pruning forgets them; nothing on disk changes.".into(),
        action: Action::PruneWorktrees { project: repo.to_path_buf() },
        modified: None,
        openable: false,
    }
}

fn measure(job: &Job, input: &ScanInput, cancel: &AtomicBool) -> Option<Item> {
    let home = &input.home;
    match job {
        Job::Known(k, path) => {
            let bytes = storage::dir_size(path, cancel);
            (bytes >= MIN_CACHE).then(|| storage::known_item(k, path.clone(), bytes, home))
        }
        Job::Build { path, kind, owner, open } => {
            let bytes = storage::dir_size(path, cancel);
            if bytes < MIN_BUILD {
                return None;
            }
            let (safety, reason) = if *open {
                (Safety::Review, format!("Open in a workspace: a running build or dev server would need restarting. {}", build_reason(kind)))
            } else {
                (Safety::Safe, build_reason(kind).to_string())
            };
            Some(Item {
                category: Category::BuildOutput,
                title: format!("{owner} · {kind}"),
                detail: storage::tilde(path, home),
                path: Some(path.clone()),
                bytes,
                safety,
                reason,
                action: Action::Delete { path: path.clone(), contents_only: false },
                modified: storage::modified(path),
                openable: false,
            })
        }
        Job::GitDir { repo } => {
            let dir = repo.join(".git");
            let bytes = storage::dir_size(&dir, cancel);
            (bytes >= MIN_GIT).then(|| Item {
                category: Category::Git,
                title: format!("{} history", folder_name(repo)),
                detail: storage::tilde(&dir, home),
                path: Some(dir.clone()),
                bytes,
                safety: Safety::Safe,
                reason: "Compacting packs loose objects and drops unreachable ones over two weeks old. Branches and history stay.".into(),
                action: Action::GitGc { repo: repo.clone() },
                modified: None,
                openable: false,
            })
        }
        Job::Worktree { project, path, branch, source } => Some(worktree_item(project, path, branch, source, input, cancel)),
    }
}

fn build_reason(kind: &str) -> &'static str {
    match kind {
        "Node packages" => "Installing again (npm, pnpm, yarn or bun install) brings them back.",
        "Python virtualenv" => "Make it again and reinstall its packages (uv sync, pip install -r …).",
        "CocoaPods" => "pod install brings them back.",
        k if k.contains("cache") => "Made again as you work.",
        _ => "Rebuilt the next time you build.",
    }
}

fn worktree_item(project: &Path, path: &Path, branch: &str, source: &str, input: &ScanInput, cancel: &AtomicBool) -> Item {
    let home = &input.home;
    let bytes = storage::dir_size(path, cancel);
    let uncommitted = uncommitted_count(path);
    let detached = branch == "detached";
    // Commits nothing else has. A branch outside gx/ outlives its worktree,
    // so its commits are never at risk.
    let unique = if detached || branch.starts_with("gx/") {
        let mut args = vec!["rev-list", "--count", "HEAD", "--not"];
        let exclude = format!("--exclude={branch}");
        if !detached {
            args.push(&exclude);
        }
        args.extend(["--branches", "--remotes"]);
        git(path, &args).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0)
    } else {
        0
    };
    let personal = personal_ignored(path);
    let open = input.open.contains(path);
    let modified = git_admin_index(path).and_then(|p| storage::modified(&p)).or_else(|| storage::modified(path));
    let age = modified.map(storage::days_since).unwrap_or(0);

    let (safety, reason) = if open {
        (Safety::Keep, "Open in a workspace. Close it there to remove it.".to_string())
    } else if uncommitted > 0 {
        (Safety::Review, format!("{uncommitted} uncommitted file{}. Removing saves them to a backup ref first.", plural(uncommitted)))
    } else if unique > 0 {
        (Safety::Review, format!("{unique} commit{} on no other branch. Removing keeps them in a backup ref.", plural(unique)))
    } else if !personal.is_empty() {
        let names = personal.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
        (Safety::Review, format!("Has files Git ignores that would be lost ({names}{}).", if personal.len() > 2 { ", …" } else { "" }))
    } else if age >= 14 {
        (Safety::Safe, format!("Clean and untouched for {age} days. Every commit is on a branch."))
    } else {
        (Safety::Safe, "Clean. Every commit is on a branch, so removing it loses nothing.".into())
    };
    let branch_label = if detached { "detached HEAD".to_string() } else { branch.to_string() };
    Item {
        category: Category::Worktrees,
        title: format!("{} › {}", folder_name(project), folder_name(path)),
        detail: format!("{source} · {branch_label} · {}", storage::tilde(path, home)),
        path: Some(path.to_path_buf()),
        bytes,
        safety,
        reason,
        action: if open {
            Action::None
        } else {
            Action::RemoveWorktree { project: project.to_path_buf(), path: path.to_path_buf(), branch: branch.to_string(), uncommitted, unique }
        },
        modified,
        openable: !open,
    }
}

/// The worktree's index in its repository's admin folder: Git touches it
/// whenever the checkout is used.
fn git_admin_index(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path.join(".git")).ok()?;
    let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let dir = if dir.is_absolute() { dir } else { path.join(dir) };
    Some(dir.join("index"))
}

/// Ignored files that aren't build output or clutter: `.env`, local
/// databases, notes. Removing the worktree would lose them.
fn personal_ignored(path: &Path) -> Vec<String> {
    const CLUTTER: &[&str] = &[
        ".DS_Store", "__pycache__", ".pytest_cache", ".ruff_cache", "dist", "out", ".cache", "coverage", ".eslintcache",
        ".idea", ".vscode", "build", ".swiftpm", "xcuserdata", "Thumbs.db", ".claude",
    ];
    let Ok(out) = git(path, &["status", "--porcelain", "--ignored", "-z"]) else { return Vec::new() };
    out.split('\0')
        .filter_map(|line| line.strip_prefix("!! "))
        .filter(|p| {
            let p = p.trim_end_matches('/');
            let name = p.rsplit('/').next().unwrap_or(p);
            !p.split('/').any(|c| storage::is_build_dir_name(c) || CLUTTER.contains(&c))
                && !name.ends_with(".log")
                && !name.ends_with(".pyc")
                && !name.ends_with(".tsbuildinfo")
        })
        .map(str::to_owned)
        .collect()
}
