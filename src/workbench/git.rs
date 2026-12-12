//! Git, run as the `git` command: status, diffs, staging, commits, push and pull,
//! and publishing to GitHub with `gh`.

use super::*;

pub(super) fn git(dir: &Directory, args: &[&str]) -> Result<String, String> {
    if dir.host.is_some() {
        let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
        let raw = dir.remote(&format!("GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 git {args}"), None)?;
        return Ok(String::from_utf8_lossy(&raw).into_owned());
    }
    #[cfg(all(unix, not(test)))]
    return crate::host::workspace::git(&dir.path, args, &[]);
    #[cfg(any(not(unix), test))]
    git_local_with_env(&dir.path, args, &[])
}

pub(crate) fn git_local_with_env(path: &Path, args: &[&str], env: &[(String, PathBuf)]) -> Result<String, String> {
    let out = crate::platform::background_command("git")
        .args(args)
        .current_dir(path)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().map(|(key, value)| (key, value)))
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "git failed".into() } else { err })
    }
}

pub(super) fn git_paths(dir: &Directory, args: &[&str], paths: &[String]) -> Result<String, String> {
    let mut all: Vec<&str> = args.to_vec();
    all.push("--");
    all.extend(paths.iter().map(String::as_str));
    git(dir, &all)
}

pub(super) fn has_head(dir: &Directory) -> bool {
    git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
}

/// `git diff --numstat -z` output as path -> (added, removed).
pub(super) fn numstat(raw: &str) -> HashMap<String, (usize, usize)> {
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

pub(super) const STATUS_COMMANDS: &[&[&str]] = &[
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

pub(super) fn status_script(marker: &str) -> String {
    let mut script = String::from("GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 LC_ALL=C; export GIT_OPTIONAL_LOCKS GIT_TERMINAL_PROMPT LC_ALL; ");
    for (index, args) in STATUS_COMMANDS.iter().enumerate() {
        let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
        let stderr = if index == 0 || index == 7 { "2>&1" } else { "2>/dev/null" };
        script.push_str(&format!(r#"git {args} {stderr}; printf '\000{marker}:%s\000' "$?"; "#));
    }
    script
}

pub(super) fn parse_status_frames(raw: &[u8], marker: &str) -> Result<Vec<Result<String, String>>, String> {
    let result = String::from_utf8_lossy(raw);
    let separator = format!("\0{marker}:");
    let mut segments = result.split(&separator);
    let mut text = segments.next().unwrap_or_default();
    let mut values = Vec::with_capacity(STATUS_COMMANDS.len());
    for _ in STATUS_COMMANDS {
        let (code, next) = segments.next().and_then(|segment| segment.split_once('\0'))
            .ok_or("The remote host returned an incomplete Git status.")?;
        values.push(if code == "0" { Ok(text.to_owned()) } else { Err(if text.trim().is_empty() { format!("Git status command failed (exit {code})") } else { text.trim().to_string() }) });
        text = next;
    }
    Ok(values)
}

pub(super) fn repo_probe(result: Result<String, String>) -> Result<bool, String> {
    match result {
        Ok(value) if value.trim() == "true" => Ok(true),
        Ok(value) if value.trim() == "false" => Ok(false),
        Err(error) if error.contains("not a git repository") => Ok(false),
        Ok(_) => Err("Git returned an unexpected repository check result.".into()),
        Err(error) => Err(error),
    }
}

fn local_repo_probe(dir: &Directory) -> Result<String, String> {
    #[cfg(all(unix, not(test)))]
    { crate::host::workspace::git(&dir.path, STATUS_COMMANDS[0], &[("LC_ALL", Path::new("C"))]) }
    #[cfg(any(not(unix), test))]
    { git_local_with_env(&dir.path, STATUS_COMMANDS[0], &[("LC_ALL".to_string(), PathBuf::from("C"))]) }
}

pub(super) fn read_status(dir: &Directory) -> Result<Status, String> {
    // Batch the snapshot over one SSH channel. Git status and numstat use
    // NULs for file paths, so each snapshot uses a fresh frame delimiter.
    let snapshot = if dir.host.is_some() {
        let marker = format!("gx-{:016x}", rand::random::<u64>());
        // Polled every few seconds: give up well before the next few pile up.
        let raw = dir.remote_within(&status_script(&marker), None, Duration::from_secs(45))?;
        Some(parse_status_frames(&raw, &marker)?)
    } else {
        None
    };
    let value = |index: usize| match &snapshot {
        Some(values) => values[index].clone(),
        None if index == 0 => local_repo_probe(dir),
        None => git(dir, STATUS_COMMANDS[index]),
    };
    if !repo_probe(value(0))? {
        return Ok(Status::default());
    }
    let has_commits = value(1).is_ok();
    let branch = value(2).or_else(|_| value(3)).unwrap_or_default().trim().to_string();
    let upstream = value(4).is_ok();
    let (behind, ahead) = if upstream {
        let raw = value(5).unwrap_or_default();
        let mut n = raw.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (n.next().unwrap_or(0), n.next().unwrap_or(0))
    } else {
        (0, 0)
    };
    let has_remote = value(6).is_ok_and(|r| !r.trim().is_empty());
    let raw = value(7)?;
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
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Status { repo: true, branch, upstream, has_remote, has_commits, ahead, behind, changes })
}

pub(super) fn read_diff(dir: &Directory, change: &Change) -> Vec<DiffLine> {
    let text = if change.status == '?' {
        // `--no-index` exits 1 when files differ, so read stdout either way.
        if dir.host.is_some() {
            let Ok(path) = Directory::safe_file(&change.path) else { return Vec::new() };
            dir.remote(&format!(r#"git diff --no-index --no-color -- /dev/null {path} || [ "$?" = 1 ]"#), None)
                .map(|out| String::from_utf8_lossy(&out).into_owned()).unwrap_or_default()
        } else {
            crate::platform::desktop_command_output(crate::platform::background_command("git")
                .args(["diff", "--no-index", "--no-color", "--", "/dev/null", &change.path])
                .current_dir(&dir.path), None)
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

/// A file's bytes as git has them: `spec` is `HEAD:path`, or `:path` for the index.
fn git_blob(dir: &Directory, spec: &str) -> Option<Vec<u8>> {
    if dir.host.is_some() {
        return dir.remote(&format!("GIT_OPTIONAL_LOCKS=0 git show {}", crate::platform::quote_posix(spec)), None).ok();
    }
    let out = crate::platform::background_command("git")
        .args(["show", spec])
        .current_dir(&dir.path)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// An image change's two sides, like its diff: the last commit against the
/// index when staged, or the index against the working tree when not.
pub(super) fn read_diff_images(dir: &Directory, change: &Change) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let (head, index) = (format!("HEAD:{}", change.path), format!(":{}", change.path));
    let old = match change.status {
        '?' => None,
        'A' if change.staged => None,
        _ => git_blob(dir, if change.staged { &head } else { &index }),
    };
    let new = match change.status {
        'D' => None,
        _ if change.staged => git_blob(dir, &index),
        _ => dir.read_file_preview(&change.path).ok(),
    };
    (old, new)
}

pub(crate) fn parse_diff(text: &str) -> Vec<DiffLine> {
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
pub(super) fn trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|error| format!("Couldn't move to Trash: {error}"))
}

pub(super) fn stage(dir: &Directory, paths: &[String]) -> Result<String, String> {
    git_paths(dir, &["add", "-A"], paths).map(|_| String::new())
}

pub(super) fn unstage(dir: &Directory, paths: &[String]) -> Result<String, String> {
    if has_head(dir) {
        git_paths(dir, &["restore", "--staged"], paths)
    } else {
        git_paths(dir, &["rm", "--cached", "-r", "-q"], paths)
    }
    .map(|_| String::new())
}

/// Throw away unstaged changes: new files go to the Trash, the rest are
/// restored from what's staged (or the last commit).
pub(super) fn discard(dir: &Directory, changes: &[Change]) -> Result<String, String> {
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

pub(super) fn commit(dir: &Directory, message: &str, all: bool) -> Result<String, String> {
    if all {
        git(dir, &["add", "-A"])?;
    }
    git(dir, &["commit", "-q", "-m", message])?;
    Ok(git(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_default().trim().to_string())
}

pub(super) fn push(dir: &Directory) -> Result<String, String> {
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

pub(super) fn pull(dir: &Directory) -> Result<String, String> {
    git(dir, &["pull", "-q", "--ff-only"]).map(|_| "Pulled".into())
}

/// Bring the branch level with its upstream: fetch, fast-forward to what
/// came in, then push what's here. A branch with no upstream is published.
/// It never merges or rebases: when both sides moved on, it says so.
pub(super) fn sync(dir: &Directory) -> Result<String, String> {
    if git(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_err() {
        return push(dir);
    }
    git(dir, &["fetch", "-q"])?;
    let counts = git(dir, &["rev-list", "--left-right", "--count", "@{u}...HEAD"])?;
    let mut n = counts.split_whitespace().map(|n| n.parse::<usize>().unwrap_or(0));
    let (behind, ahead) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
    if behind > 0 && ahead > 0 {
        return Err(format!(
            "This branch and its upstream have both moved on ({} here, {} there). Merge or rebase, then sync again.",
            commits(ahead),
            commits(behind)
        ));
    }
    if behind > 0 {
        git(dir, &["merge", "-q", "--ff-only", "@{u}"])?;
        return Ok(format!("Pulled {}", commits(behind)));
    }
    if ahead > 0 {
        git(dir, &["push", "-q"])?;
        return Ok(format!("Pushed {}", commits(ahead)));
    }
    Ok("Up to date".into())
}

/// A GitHub-friendly repository name.
pub(super) fn repo_slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' })
        .collect();
    s.trim_matches('-').to_string()
}

/// The GitHub CLI. Apps opened from the Dock don't get the shell's PATH,
/// so look where Homebrew and the installer put it too.
pub(super) fn gh_bin() -> Option<PathBuf> {
    crate::platform::executable("gh")
}

/// Make the folder a repository if it isn't, commit what's there if
/// nothing is yet, then create the GitHub repository and push to it.
pub(super) fn publish_to_github(dir: &Directory, name: &str, public: bool) -> Result<String, String> {
    let run_gh = |args: &[&str]| -> Result<String, String> {
        if dir.host.is_some() {
            let args = args.iter().map(|arg| crate::platform::quote_posix(arg)).collect::<Vec<_>>().join(" ");
            return dir.remote(&format!("GH_PROMPT_DISABLED=1 gh {args}"), None)
                .map(|out| String::from_utf8_lossy(&out).into_owned());
        }
        let gh = gh_bin().ok_or("Publishing needs the GitHub CLI. Install it from cli.github.com, then run: gh auth login")?;
        let out = crate::platform::desktop_command_output(crate::platform::background_command(&gh)
            .args(args)
            .current_dir(&dir.path)
            .env("GH_PROMPT_DISABLED", "1"), None)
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

pub(super) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn auto_message(changes: &[&Change]) -> String {
    let mut names: Vec<&str> = changes.iter().map(|c| file_name(&c.path)).collect();
    names.dedup();
    match names.len() {
        0 => "Update".into(),
        1..=3 => format!("Update {}", names.join(", ")),
        n => format!("Update {}, {} and {} more", names[0], names[1], n - 2),
    }
}
