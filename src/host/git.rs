//! The composer's branch picker: list branches, switch, and start a branch
//! or a worktree, as the desktop's does. Topic `git:<project>`.
use std::path::Path;

use serde_json::{Value, json};

use super::Result;

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let output = crate::platform::background_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if message.is_empty() { "git failed.".into() } else { message.chars().take(400).collect() })
    }
}

pub(super) fn branches(root: &Path) -> Result<Value> {
    if git(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Ok(json!({"repo": false, "current": null, "branches": []}));
    }
    let current = git(root, &["branch", "--show-current"]).ok().map(|b| b.trim().to_owned()).filter(|b| !b.is_empty());
    let here = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let checkouts = crate::shell::checkouts(root);
    let names = git(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])?;
    let branches: Vec<Value> = names
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .take(200)
        .map(|name| {
            // Checked out in another folder: picking it opens that folder.
            let elsewhere = checkouts
                .iter()
                .find(|(path, branch)| branch.as_deref() == Some(name) && *path != here)
                .map(|(path, _)| path.to_string_lossy().into_owned());
            json!({"name": name, "current": current.as_deref() == Some(name), "worktree": elsewhere})
        })
        .collect();
    let dirty = git(root, &["status", "--porcelain"]).map(|out| out.lines().count()).unwrap_or(0);
    Ok(json!({"repo": true, "current": current, "branches": branches, "dirty": dirty}))
}

/// A read-only unified diff, including staged, unstaged and untracked files.
pub(super) fn diff(root: &Path) -> Result<Value> {
    if git(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Ok(json!({"repo": false, "diff": "", "truncated": false}));
    }
    const LIMIT: usize = 256_000;
    let mut text = String::new();
    for (title, args) in [
        ("Staged changes", &["diff", "--cached", "--no-ext-diff", "--no-color"][..]),
        ("Unstaged changes", &["diff", "--no-ext-diff", "--no-color"][..]),
    ] {
        let part = git(root, args)?;
        if !part.is_empty() { text.push_str(&format!("{title}\n\n{part}\n")); }
    }
    let files = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut truncated = false;
    for (index, file) in files.split('\0').filter(|file| !file.is_empty()).enumerate() {
        if index >= 100 || text.len() >= LIMIT { truncated = true; break; }
        let output = crate::platform::background_command("git")
            .arg("-C").arg(root)
            .args(["diff", "--no-index", "--no-ext-diff", "--no-color", "--", "/dev/null", file])
            .output().map_err(|e| format!("Couldn't run git: {e}"))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(format!("Couldn't read untracked file: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        text.push_str(&String::from_utf8_lossy(&output.stdout));
    }
    if text.len() > LIMIT {
        let mut end = LIMIT;
        while !text.is_char_boundary(end) { end -= 1; }
        text.truncate(end);
        truncated = true;
    }
    Ok(json!({"repo": true, "diff": text, "truncated": truncated}))
}

pub(super) fn switch(root: &Path, branch: &str, create: bool) -> Result<Value> {
    if branch.starts_with('-') || branch.len() > 200 {
        return Err("That isn't a branch name.".into());
    }
    if create {
        git(root, &["check-ref-format", "--branch", branch]).map_err(|_| format!("“{branch}” isn't a valid branch name."))?;
        git(root, &["switch", "-c", branch])?;
    } else {
        git(root, &["switch", branch])?;
    }
    Ok(json!({"branch": branch}))
}

/// A worktree on `branch` (made first with `create`), as the desktop's New worktree.
pub(super) fn worktree(root: &Path, branch: &str, create: bool) -> Result<std::path::PathBuf> {
    if branch.starts_with('-') || branch.len() > 200 {
        return Err("That isn't a branch name.".into());
    }
    let project = crate::shell::project_of(root);
    crate::shell::branch_worktree(&project, root, branch, create)
}
