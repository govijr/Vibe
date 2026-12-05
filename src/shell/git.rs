//! Git worktrees for tasks: create, inspect, merge and remove.

use super::*;

pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_env(dir, args, &[])
}

/// The project a folder belongs to: for a git worktree, the main checkout.
pub fn project_of(path: &Path) -> PathBuf {
    if !path.is_dir() {
        return path.to_path_buf();
    }
    // Opening a workspace and rendering its label need this local lookup even
    // when Vibe Host is busy or unavailable.
    let common = git_env_local(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"], &[]).ok();
    common
        .map(|c| PathBuf::from(c.trim()))
        .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
        .and_then(|c| c.parent().map(Path::to_path_buf))
        .map(|p| p.canonicalize().unwrap_or(p))
        .unwrap_or_else(|| path.to_path_buf())
}

/// `git` with extra environment variables (used for a throwaway index).
pub(super) fn git_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, String> {
    // Inside Vibe Host itself, run git here: going through the host would
    // start another host when this one isn't listening yet.
    #[cfg(all(unix, not(test)))]
    if !crate::host::in_host() {
        return crate::host::workspace::git(dir, args, env);
    }
    git_env_local(dir, args, env)
}

fn git_env_local(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, String> {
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
pub(super) fn current_branch(dir: &Path) -> Option<String> {
    git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty())
}

/// Number of files changed but not committed in a checkout.
pub(super) fn uncommitted_count(dir: &Path) -> usize {
    git(dir, &["status", "--porcelain"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0)
}

/// Fill in what a worktree holds: the branch it came from, its uncommitted
/// files, and its commits that branch doesn't have yet.
pub(super) fn inspect_worktree(project: &Path, wt: &mut Worktree) {
    wt.uncommitted = uncommitted_count(&wt.path);
    if wt.branch == "detached" {
        return;
    }
    wt.base = git(project, &["config", "--get", &format!("branch.{}.gxBase", wt.branch)]).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
    let base = wt.base.clone().unwrap_or_else(|| "HEAD".into());
    wt.unapplied = git(project, &["rev-list", "--count", &format!("{base}..{}", wt.branch)]).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
}

/// A project's worktrees other than its main checkout.
pub(super) fn list_worktrees(project: &Path) -> Vec<Worktree> {
    let mut copies: Vec<_> = registered_worktrees(project).into_iter().filter(|w| !is_branch_worktree(&w.path)).collect();
    for wt in &mut copies {
        inspect_worktree(project, wt);
    }
    copies
}

/// Read Git's registry without pruning or modifying another app's worktrees.
pub(super) fn registered_worktrees(project: &Path) -> Vec<Worktree> {
    let Ok(out) = git(project, &["worktree", "list", "--porcelain", "-z"]) else { return Vec::new() };
    let mut all = Vec::new();
    for block in out.split("\0\0") {
        let mut path = None;
        let mut branch = None;
        for line in block.split('\0') {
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
    all.into_iter().skip(1).filter(|w| w.path.is_dir()).collect()
}

/// A branch name from a chat title: "Fix the login redirect!" → "fix-the-login-redirect".
pub(super) fn branch_slug(title: &str) -> String {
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
pub(super) fn rename_task_branch(project: &Path, branch: &str, title: &str) -> Option<String> {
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

pub(super) fn worktrees_root() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("worktrees"))
}

pub(crate) fn create_worktree(project: &Path, from: &Path) -> Result<PathBuf, String> {
    let root = worktrees_root().ok_or("No home folder")?;
    create_worktree_at(project, from, &root)
}

/// Every checkout of the repository `dir` is in, the main one first, with the
/// branch each is on (None when detached).
pub(crate) fn checkouts(dir: &Path) -> Vec<(PathBuf, Option<String>)> {
    let _ = git(dir, &["worktree", "prune"]);
    let Ok(out) = git(dir, &["worktree", "list", "--porcelain"]) else { return Vec::new() };
    out.split("\n\n")
        .filter_map(|block| {
            let path = block.lines().find_map(|l| l.strip_prefix("worktree ")).map(PathBuf::from)?;
            let branch = block.lines().find_map(|l| l.strip_prefix("branch refs/heads/")).map(String::from);
            Some((path.canonicalize().unwrap_or(path), branch))
        })
        .filter(|(path, _)| path.is_dir())
        .collect()
}

/// A worktree of `project` checked out on `branch`, so one pane can work on
/// it while the others stay where they are. With `new`, the branch is made
/// first, starting where the checkout `from` is, and remembers `from`'s
/// branch as the one Apply merges it back into.
pub(crate) fn branch_worktree(project: &Path, from: &Path, branch: &str, new: bool) -> Result<PathBuf, String> {
    branch_worktree_at(project, from, branch, new, &worktrees_root().ok_or("No home folder")?)
}

pub(super) fn branch_worktree_at(project: &Path, from: &Path, branch: &str, new: bool, root: &Path) -> Result<PathBuf, String> {
    let parent = root.join(format!("{}-{}", folder_name(project), base36(hash(&project.to_string_lossy()) % 36u64.pow(4))));
    let slug = match branch_slug(branch) {
        s if s.is_empty() => "branch".to_string(),
        s => s,
    };
    let dir = (1..100)
        .map(|n| parent.join(if n == 1 { slug.clone() } else { format!("{slug}-{n}") }))
        .find(|d| !d.exists())
        .ok_or("Couldn't find a free folder for the worktree")?;
    std::fs::create_dir_all(&parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    let path = dir.to_string_lossy().into_owned();
    if new {
        git(from, &["check-ref-format", "--branch", branch]).map_err(|_| format!("“{branch}” isn't a valid branch name"))?;
        let start = git(from, &["rev-parse", "--verify", "HEAD"])
            .map_err(|_| "This project has no commits yet. Commit once, then branches can start from it.".to_string())?;
        git(project, &["worktree", "add", "-b", branch, &path, start.trim()])?;
        if let Some(base) = current_branch(from) {
            let _ = git(project, &["config", &format!("branch.{branch}.gxBase"), &base]);
        }
    } else {
        git(project, &["worktree", "add", &path, branch])?;
    }
    copy_local_files(project, &dir);
    // Mark it as gx's to clean up, in git's own folder for the worktree,
    // which goes when the worktree does.
    if let Some(admin) = admin_dir(&dir) {
        let _ = std::fs::write(admin.join(BRANCH_MARK), "");
    }
    Ok(dir.canonicalize().unwrap_or(dir))
}

/// Marks a worktree gx made only to open a branch in one pane.
const BRANCH_MARK: &str = "gx-branch";

/// Files a fresh checkout lacks but work in it needs to run.
const LOCAL_FILES: [&str; 4] = [".gx/run.json", ".env", ".env.local", ".env.development.local"];

/// git's own folder for a checkout (`.git/worktrees/<name>` for a worktree).
fn admin_dir(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--path-format=absolute", "--git-dir"]).ok().map(|d| PathBuf::from(d.trim()))
}

/// Whether gx made this worktree to open a branch in a pane (not a task's).
pub(crate) fn is_branch_worktree(dir: &Path) -> bool {
    admin_dir(dir).is_some_and(|admin| admin.join(BRANCH_MARK).is_file())
}

/// Whether a checkout holds nothing that would be lost with its folder: no
/// uncommitted or untracked files, apart from the local files gx copied in.
fn holds_no_work(dir: &Path) -> bool {
    let Ok(out) = git(dir, &["status", "--porcelain", "--untracked-files=all"]) else { return false };
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.starts_with("?? ") && LOCAL_FILES.contains(&l[3..].trim_matches('"')))
}

/// Remove the worktrees gx made to open branches that no pane is in any
/// more and that hold no work. Their branches and commits stay; picking the
/// branch again makes a fresh worktree. Returns the folders removed.
pub(crate) fn sweep_branch_worktrees(in_use: &[PathBuf]) -> Vec<PathBuf> {
    worktrees_root().map(|root| sweep_branch_worktrees_at(&root, in_use)).unwrap_or_default()
}

pub(super) fn sweep_branch_worktrees_at(root: &Path, in_use: &[PathBuf]) -> Vec<PathBuf> {
    let dirs = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    let mut removed = Vec::new();
    for dir in dirs(root).iter().flat_map(|p| dirs(p)) {
        let dir = dir.canonicalize().unwrap_or(dir);
        // A detached checkout could hold commits no branch has: keep it.
        if in_use.contains(&dir) || !is_branch_worktree(&dir) || current_branch(&dir).is_none() || !holds_no_work(&dir) {
            continue;
        }
        let project = project_of(&dir);
        if project != dir && git(&project, &["worktree", "remove", "--force", &dir.to_string_lossy()]).is_ok() {
            removed.push(dir);
        }
    }
    removed
}

/// Files a fresh checkout lacks but work in it needs to run: gx's Run
/// targets and local env files, when git doesn't track them.
fn copy_local_files(project: &Path, dir: &Path) {
    for rel in LOCAL_FILES {
        let (from, to) = (project.join(rel), dir.join(rel));
        if from.is_file() && !to.exists() {
            if let Some(parent) = to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(&from, &to);
        }
    }
}

/// A new worktree of `project` on a new `gx/…` branch that starts where the
/// checkout `from` is (the project itself, or one of its worktrees).
pub(super) fn create_worktree_at(project: &Path, from: &Path, root: &Path) -> Result<PathBuf, String> {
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
    copy_local_files(project, &dir);
    Ok(dir.canonicalize().unwrap_or(dir))
}

/// Apply a worktree: commit what its agent left uncommitted, then merge its
/// branch into the branch it was made from, in the project's own checkout.
///
/// It refuses rather than risk the project's work: the checkout must be on
/// that branch and have no uncommitted changes to tracked files (a failed
/// merge is undone with `merge --abort`, which can't always put such
/// changes back).
pub(super) fn merge_worktree(project: &Path, wt: &Worktree, title: &str) -> Result<String, String> {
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
pub(super) fn snapshot_commit(dir: &Path, message: &str) -> Result<String, String> {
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
pub(super) fn remove_worktree(project: &Path, wt: &Worktree) -> Result<String, String> {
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
