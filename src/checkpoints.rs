//! Checkpoints: snapshots of a workspace's files taken around each agent
//! turn, so a turn's changes can be shown on their own and undone.
//!
//! Snapshots live in a "shadow" git repository under
//! `~/.gx/checkpoints/<id>/`, with the workspace as its work tree. The
//! project's own `.git` (if it has one) is never read or written: its
//! branches, index and stashes stay exactly as they were. Because git reads
//! the work tree's `.gitignore` files, ignored files (build output, secrets
//! in `.env` when ignored, `node_modules`) aren't copied, and the same works
//! in folders that aren't git repositories at all.
//!
//! Every call blocks while git runs, so callers use a background thread.
//! Calls on one shadow repository are serialized, since two conversations
//! can share a folder.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
};

use sha2::{Digest, Sha256};

/// Never copied, even where the project's `.gitignore` forgets them: they're
/// big, rebuilt from source, and undoing them only ever breaks a build.
const EXCLUDES: &str = "\
# Written by gx. Folders a checkpoint never copies, on top of .gitignore.
node_modules/
target/
.venv/
venv/
__pycache__/
.next/
.DS_Store
";

/// LFS and other filters run programs the project set up for its own git;
/// a checkpoint stores files exactly as they are on disk instead.
const ATTRIBUTES: &str = "* -filter -ident -text\n";

/// What one file did between two checkpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// A added, D deleted, M modified (T, a type change, shows as M).
    pub status: char,
    pub added: usize,
    pub removed: usize,
}

/// Which end of a turn a checkpoint was taken at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Before,
    After,
    /// What the files were just before an undo, so the undo can be undone.
    Undone,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Before => "before",
            Side::After => "after",
            Side::Undone => "undone",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "before" => Side::Before,
            "after" => Side::After,
            "undone" => Side::Undone,
            _ => return None,
        })
    }
}

/// The shadow repository for one workspace.
#[derive(Clone)]
pub struct Store {
    git_dir: PathBuf,
    work_tree: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl Store {
    /// The store for `workspace`, created on first use. None where
    /// checkpoints would be unsafe or useless: no folder, the home folder or
    /// the filesystem root (copying those would take ages), or when turned
    /// off with `GX_CHECKPOINTS=0`.
    pub fn for_workspace(workspace: &Path) -> Option<Self> {
        if std::env::var_os("GX_CHECKPOINTS").is_some_and(|v| v == "0") {
            return None;
        }
        let workspace = workspace.canonicalize().ok()?;
        let gx = crate::platform::gx_dir()?;
        // A folder holding ~/.gx (home, /Users, /) is too big to copy, and
        // would copy the checkpoints themselves.
        if !workspace.is_dir() || gx.starts_with(&workspace) {
            return None;
        }
        let root = gx.join("checkpoints");
        Self::open(&root.join(id_for(&workspace)), &workspace).ok()
    }

    /// The store kept in `git_dir` for `work_tree`, created if missing.
    pub fn open(git_dir: &Path, work_tree: &Path) -> Result<Self, String> {
        let lock = lock_for(git_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let store = Self { git_dir: git_dir.to_path_buf(), work_tree: work_tree.to_path_buf(), lock: lock.clone() };
        if !git_dir.join("HEAD").exists() {
            std::fs::create_dir_all(git_dir).map_err(|e| format!("Couldn't create {}: {e}", git_dir.display()))?;
            run(Command::new("git").args(["init", "--quiet", "--bare"]).arg(git_dir))?;
            for (key, value) in [
                ("core.autocrlf", "false"),
                ("core.safecrlf", "false"),
                ("core.quotePath", "false"),
                ("core.fsmonitor", "false"),
                ("gc.auto", "256"),
                ("user.name", "gx"),
                ("user.email", "gx@localhost"),
            ] {
                store.git(&["config", key, value])?;
            }
            // Which folder this is, for anyone looking around ~/.gx.
            let _ = std::fs::write(git_dir.join("gx-workspace"), work_tree.to_string_lossy().as_bytes());
        }
        let info = git_dir.join("info");
        std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
        std::fs::write(info.join("exclude"), EXCLUDES).map_err(|e| e.to_string())?;
        std::fs::write(info.join("attributes"), ATTRIBUTES).map_err(|e| e.to_string())?;
        Ok(store)
    }

    /// Snapshot the work tree as it is now. Returns the checkpoint's id.
    pub fn snapshot(&self, message: &str) -> Result<String, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.snapshot_locked(message)
    }

    fn snapshot_locked(&self, message: &str) -> Result<String, String> {
        self.git(&["add", "--all", "."])?;
        let tree = self.git(&["write-tree"])?;
        let commit = self.git(&["commit-tree", tree.trim(), "-m", message])?;
        Ok(commit.trim().to_string())
    }

    /// Keep `commit` as `side` of turn `turn` in `session`, so git never
    /// throws it away and a reopened conversation finds it again.
    pub fn keep(&self, session: &str, turn: usize, side: Side, commit: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.git(&["update-ref", &ref_name(session, turn, side), commit]).map(|_| ())
    }

    /// Stop keeping `side` of `turn` (after a redo, say).
    pub fn forget(&self, session: &str, turn: usize, side: Side) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.git(&["update-ref", "-d", &ref_name(session, turn, side)]).map(|_| ())
    }

    /// Every checkpoint kept for `session`, by turn and side.
    pub fn list(&self, session: &str) -> Result<HashMap<(usize, Side), String>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let prefix = format!("refs/gx/s/{}/", safe_session(session));
        let out = self.git(&["for-each-ref", "--format=%(objectname) %(refname)", &prefix])?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let (commit, name) = line.split_once(' ')?;
                let (turn, side) = name.strip_prefix(&prefix)?.split_once('/')?;
                Some(((turn.parse().ok()?, Side::parse(side)?), commit.to_string()))
            })
            .collect())
    }

    /// The files that differ between two checkpoints, sorted by path.
    pub fn changes(&self, from: &str, to: &str) -> Result<Vec<FileChange>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let status = self.git(&["diff", "--no-renames", "--name-status", "-z", from, to])?;
        let numstat = self.git(&["diff", "--no-renames", "--numstat", "-z", from, to])?;
        Ok(parse_changes(&status, &numstat))
    }

    /// `git diff` of one file between two checkpoints.
    pub fn file_diff(&self, from: &str, to: &str, path: &str) -> Result<String, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.git(&["diff", "--no-renames", "--no-color", from, to, "--", path])
    }

    /// Reverse only this turn's patch. Git checks the entire patch before writing.
    pub fn discard_turn(&self, before: &str, files: &[(String, String)]) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut patch = String::new();
        for (path, displayed) in files { patch.push_str(&self.git(&["diff", "--binary", "--no-renames", before, displayed, "--", path])?); }
        if patch.is_empty() { return Ok(()); }
        self.git_input(&["apply", "--reverse", "--check", "-"], &patch)?;
        self.git_input(&["apply", "--reverse", "-"], &patch)?;
        Ok(())
    }

    /// Revert one displayed row, only while the file still matches its displayed snapshot.
    pub fn discard_line(&self, before: &str, displayed: &str, path: &str, old: Option<usize>, new: Option<usize>, insertion: usize) -> Result<(String, String, Vec<FileChange>), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if old.is_none() && new.is_none() { return Err("No changed line selected".into()); }
        let file = self.work_tree.join(path);
        let expected_blob = self.git(&["show", &format!("{displayed}:{path}")]);
        let original_blob = self.git(&["show", &format!("{before}:{path}")]);
        let expected = expected_blob.as_deref().unwrap_or("");
        let original = original_blob.as_deref().unwrap_or("");
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if meta.file_type().is_file() && expected_blob.is_ok() => {
                let current = std::fs::read(&file).map_err(|e| e.to_string())?;
                if current != expected.as_bytes() { return Err("File changed since this diff was shown; reopen it before discarding".into()); }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected_blob.is_err() => {},
            _ => return Err("File changed since this diff was shown; reopen it before discarding".into()),
        }
        if (!expected.is_empty() && !expected.ends_with('\n')) || (!original.is_empty() && !original.ends_with('\n')) {
            return Err("Line discard is unavailable for files without a final newline".into());
        }
        let mut lines: Vec<&str> = expected.split_inclusive('\n').collect();
        let old_lines: Vec<&str> = original.split_inclusive('\n').collect();
        let replacement = match old { Some(n) => Some(*old_lines.get(n.saturating_sub(1)).ok_or("Old line no longer exists")?), None => None };
        match (new, replacement) {
            (Some(n), Some(text)) => *lines.get_mut(n.saturating_sub(1)).ok_or("New line no longer exists")? = text,
            (Some(n), None) if n > 0 && n <= lines.len() => { lines.remove(n - 1); },
            (None, Some(text)) if insertion <= lines.len() => { lines.insert(insertion, text); },
            _ => return Err("This line cannot be discarded individually".into()),
        }
        let result = lines.concat();
        if result.is_empty() && original_blob.is_err() {
            std::fs::remove_file(&file).map_err(|e| e.to_string())?;
            remove_empty_parents(&file, &self.work_tree);
        } else {
            if let Some(parent) = file.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
            std::fs::write(&file, result).map_err(|e| e.to_string())?;
        }
        let snapshot = self.snapshot_locked("After discarding a line")?;
        let diff = self.git(&["diff", "--no-renames", "--no-color", before, &snapshot, "--", path])?;
        let status = self.git(&["diff", "--no-renames", "--name-status", "-z", before, &snapshot, "--", path])?;
        let numstat = self.git(&["diff", "--no-renames", "--numstat", "-z", before, &snapshot, "--", path])?;
        Ok((snapshot, diff, parse_changes(&status, &numstat)))
    }

    /// Put the work tree's files back as they were at `target`. Files made
    /// since are removed and changed ones rewritten; ignored files are left
    /// alone. First snapshots the files as they are, and returns that, so
    /// the restore itself can be undone.
    pub fn restore(&self, target: &str) -> Result<String, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.snapshot_locked("Before restoring a checkpoint")?;
        let names = |filter: &str| -> Result<Vec<String>, String> {
            let out = self.git(&["diff", "--no-renames", "--name-only", "-z", &format!("--diff-filter={filter}"), target, &current])?;
            Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
        };
        // Added since the checkpoint: remove them (and folders left empty).
        for path in names("A")? {
            let file = self.work_tree.join(&path);
            match std::fs::remove_file(&file) {
                Ok(()) => remove_empty_parents(&file, &self.work_tree),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("Couldn't remove {path}: {e}")),
            }
        }
        // Changed or deleted since: write the checkpoint's copy back.
        let back = names("DMT")?;
        if !back.is_empty() {
            let mut list = back.join("\0");
            list.push('\0');
            self.git_input(&["checkout", target, "--pathspec-from-file=-", "--pathspec-file-nul"], &list)?;
        }
        // The next snapshot compares against the checkpoint, not what was here.
        self.git(&["read-tree", target])?;
        Ok(current)
    }

    fn command(&self) -> Command {
        let mut c = crate::platform::background_command("git");
        // The project's own git settings in the environment must not leak in.
        for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE"] {
            c.env_remove(var);
        }
        c.arg("--git-dir").arg(&self.git_dir).arg("--work-tree").arg(&self.work_tree).current_dir(&self.work_tree);
        c
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        run(self.command().args(args))
    }

    fn git_input(&self, args: &[&str], input: &str) -> Result<String, String> {
        let output = crate::platform::desktop_command_output(self.command().args(args), Some(input.as_bytes()))
            .map_err(|e| format!("Couldn't run git: {e}"))?;
        finish(output, args)
    }
}

fn run(command: &mut Command) -> Result<String, String> {
    let args: Vec<String> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let out = crate::platform::desktop_command_output(command, None).map_err(|e| format!("Couldn't run git: {e}"))?;
    finish(out, &args.iter().map(String::as_str).collect::<Vec<_>>())
}

fn finish(out: std::process::Output, args: &[&str]) -> Result<String, String> {
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("git {} failed", args.join(" ")) } else { err })
    }
}

/// One lock per shadow repository, shared by every `Store` on it.
fn lock_for(git_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(git_dir.to_path_buf()).or_default().clone()
}

/// A short, stable name for a workspace's folder under ~/.gx/checkpoints.
fn id_for(workspace: &Path) -> String {
    let hash = Sha256::digest(workspace.to_string_lossy().as_bytes());
    let name: String = workspace
        .file_name()
        .map(|n| n.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(32).collect())
        .unwrap_or_default();
    let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    if name.is_empty() { hex } else { format!("{name}-{hex}") }
}

fn safe_session(session: &str) -> String {
    let safe: String = session.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
    if safe.is_empty() { "_".into() } else { safe }
}

fn ref_name(session: &str, turn: usize, side: Side) -> String {
    format!("refs/gx/s/{}/{turn}/{}", safe_session(session), side.name())
}

fn remove_empty_parents(file: &Path, root: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// `--name-status -z` and `--numstat -z` output, joined by path.
fn parse_changes(status: &str, numstat: &str) -> Vec<FileChange> {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for entry in numstat.split('\0').filter(|e| !e.is_empty()) {
        let mut parts = entry.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        // Binary files show "-": count them as changed but with no lines.
        counts.insert(path, (a.parse().unwrap_or(0), r.parse().unwrap_or(0)));
    }
    let mut fields = status.split('\0').filter(|f| !f.is_empty());
    let mut out = Vec::new();
    while let (Some(code), Some(path)) = (fields.next(), fields.next()) {
        let status = match code.chars().next() {
            Some('A') => 'A',
            Some('D') => 'D',
            _ => 'M',
        };
        let (added, removed) = counts.get(path).copied().unwrap_or_default();
        out.push(FileChange { path: path.to_string(), status, added, removed });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gx-checkpoints-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, path: &str, text: &str) {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn read(root: &Path, path: &str) -> Option<String> {
        std::fs::read_to_string(root.join(path)).ok()
    }

    #[test]
    fn a_turn_can_be_shown_and_undone() {
        let base = temp("undo");
        let (work, shadow) = (base.join("work"), base.join("shadow"));
        write(&work, "keep.txt", "same\n");
        write(&work, "edit.txt", "one\ntwo\n");
        write(&work, "gone.txt", "bye\n");
        write(&work, ".gitignore", "secret.env\n");
        write(&work, "secret.env", "KEY=1\n");
        let store = Store::open(&shadow, &work).unwrap();

        let before = store.snapshot("before").unwrap();
        write(&work, "edit.txt", "one\nTWO\nthree\n");
        std::fs::remove_file(work.join("gone.txt")).unwrap();
        write(&work, "new/dir/made.txt", "hi\n");
        write(&work, "secret.env", "KEY=2\n");
        let after = store.snapshot("after").unwrap();

        let changes = store.changes(&before, &after).unwrap();
        assert_eq!(
            changes,
            vec![
                FileChange { path: "edit.txt".into(), status: 'M', added: 2, removed: 1 },
                FileChange { path: "gone.txt".into(), status: 'D', added: 0, removed: 1 },
                FileChange { path: "new/dir/made.txt".into(), status: 'A', added: 1, removed: 0 },
            ],
            "ignored files never show"
        );
        assert!(store.file_diff(&before, &after, "edit.txt").unwrap().contains("+TWO"));

        let undone = store.restore(&before).unwrap();
        assert_eq!(read(&work, "edit.txt").as_deref(), Some("one\ntwo\n"));
        assert_eq!(read(&work, "gone.txt").as_deref(), Some("bye\n"));
        assert_eq!(read(&work, "keep.txt").as_deref(), Some("same\n"));
        assert!(!work.join("new").exists(), "made files and their empty folders go");
        assert_eq!(read(&work, "secret.env").as_deref(), Some("KEY=2\n"), "ignored files are left alone");

        // And the undo can be undone.
        store.restore(&undone).unwrap();
        assert_eq!(read(&work, "edit.txt").as_deref(), Some("one\nTWO\nthree\n"));
        assert!(!work.join("gone.txt").exists());
        assert_eq!(read(&work, "new/dir/made.txt").as_deref(), Some("hi\n"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn discard_turn_and_lines_preserve_other_work() {
        let base = temp("selective");
        let work = base.join("work");
        write(&work, "a.txt", "one\ntwo\nthree\n");
        write(&work, "other.txt", "original\n");
        let store = Store::open(&base.join("shadow"), &work).unwrap();
        let before = store.snapshot("before").unwrap();
        write(&work, "a.txt", "one\nTWO\nthree\nextra\n");
        let after = store.snapshot("after").unwrap();
        write(&work, "other.txt", "later\n");
        let (displayed, _, _) = store.discard_line(&before, &after, "a.txt", Some(2), Some(2), 0).unwrap();
        assert_eq!(read(&work, "a.txt").as_deref(), Some("one\ntwo\nthree\nextra\n"));
        store.discard_turn(&before, &[("a.txt".into(), displayed)]).unwrap();
        assert_eq!(read(&work, "a.txt").as_deref(), Some("one\ntwo\nthree\n"));
        assert_eq!(read(&work, "other.txt").as_deref(), Some("later\n"));
        write(&work, "a.txt", "different\n");
        assert!(store.discard_line(&before, &after, "a.txt", Some(2), Some(2), 0).is_err());
        assert!(store.discard_turn(&before, &[("a.txt".into(), after)]).is_err());
        assert_eq!(read(&work, "a.txt").as_deref(), Some("different\n"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_project_repository_is_untouched() {
        let base = temp("own-git");
        let (work, shadow) = (base.join("work"), base.join("shadow"));
        write(&work, "a.txt", "a\n");
        let git = |args: &[&str]| run(Command::new("git").arg("-C").arg(&work).args(args)).unwrap();
        git(&["init", "--quiet"]);
        git(&["add", "a.txt"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "-m", "init"]);
        let head = git(&["rev-parse", "HEAD"]);
        let store = Store::open(&shadow, &work).unwrap();
        let before = store.snapshot("before").unwrap();
        write(&work, "a.txt", "b\n");
        store.snapshot("after").unwrap();
        store.restore(&before).unwrap();
        assert_eq!(read(&work, "a.txt").as_deref(), Some("a\n"));
        assert_eq!(git(&["rev-parse", "HEAD"]), head);
        assert_eq!(git(&["status", "--porcelain"]), "", "the project's index and tree match its HEAD");
        assert_eq!(git(&["for-each-ref", "refs/gx"]), "");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn checkpoints_are_kept_per_session_and_turn() {
        let base = temp("refs");
        let (work, shadow) = (base.join("work"), base.join("shadow"));
        write(&work, "a.txt", "a\n");
        let store = Store::open(&shadow, &work).unwrap();
        let c = store.snapshot("x").unwrap();
        store.keep("sess/1 ✓", 0, Side::Before, &c).unwrap();
        store.keep("sess/1 ✓", 3, Side::After, &c).unwrap();
        store.keep("other", 0, Side::Before, &c).unwrap();
        let listed = store.list("sess/1 ✓").unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed.get(&(3, Side::After)), Some(&c));
        store.forget("sess/1 ✓", 3, Side::After).unwrap();
        assert_eq!(store.list("sess/1 ✓").unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_empty_folder_snapshots() {
        let base = temp("empty");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let store = Store::open(&base.join("shadow"), &work).unwrap();
        let a = store.snapshot("a").unwrap();
        let b = store.snapshot("b").unwrap();
        assert!(store.changes(&a, &b).unwrap().is_empty());
        store.restore(&a).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}
