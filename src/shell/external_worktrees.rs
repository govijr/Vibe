//! Discover other coding apps' checkouts without changing their Git state.

use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WorktreeSource { Codex, Claude }

impl WorktreeSource {
    pub fn label(self) -> &'static str {
        match self { Self::Codex => "Codex worktrees", Self::Claude => "Claude worktrees" }
    }
}

pub(super) struct ExternalWorktree {
    pub source: WorktreeSource,
    pub project: PathBuf,
    pub tree: Worktree,
}

fn canonical(path: PathBuf) -> PathBuf { path.canonicalize().unwrap_or(path) }

pub(super) fn discover(projects: &[PathBuf]) -> Vec<ExternalWorktree> {
    let Some(home) = crate::platform::home_dir() else { return Vec::new() };
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
    let mut roots = vec![(canonical(codex.join("worktrees")), WorktreeSource::Codex),
        (canonical(claude.join("worktrees")), WorktreeSource::Claude),
        (canonical(home.join(".claude-worktrees")), WorktreeSource::Claude)];
    // Claude's configurable worktree location can hold project/name subfolders.
    if let Some(location) = std::fs::read_to_string(claude.join("settings.json")).ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["worktree"]["location"].as_str().map(str::to_owned))
    {
        let path = crate::platform::expand_home(&location);
        if path.is_absolute() { roots.push((canonical(path), WorktreeSource::Claude)); }
    }
    let mut seeds = projects.to_vec();
    // Only read project paths, never conversations or credentials. This also
    // finds Claude CLI worktrees for projects GX hasn't opened before.
    if let Some(index) = std::fs::read_to_string(home.join(".claude.json")).ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    {
        if let Some(projects) = index["projects"].as_object() {
            seeds.extend(projects.keys().map(PathBuf::from));
        }
    }
    discover_at(&seeds, &roots)
}

fn source_for(path: &Path, project: &Path, roots: &[(PathBuf, WorktreeSource)]) -> Option<WorktreeSource> {
    roots.iter().find(|(root, _)| path.starts_with(root)).map(|(_, source)| *source)
        .or_else(|| path.starts_with(project.join(".claude/worktrees")).then_some(WorktreeSource::Claude))
}

fn scan_root(root: &Path, depth: usize, seeds: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        // Don't follow links into unrelated folders or traverse checkout contents.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) { continue; }
        let path = entry.path();
        if path.join(".git").is_file() { seeds.push(path); }
        else if depth > 1 && !path.join(".git").exists() { scan_root(&path, depth - 1, seeds); }
    }
}

fn discover_at(projects: &[PathBuf], roots: &[(PathBuf, WorktreeSource)]) -> Vec<ExternalWorktree> {
    let mut seeds = projects.to_vec();
    for (root, _) in roots { scan_root(root, 2, &mut seeds); }
    let mut seen_projects = HashSet::new();
    let mut seen_paths = HashSet::new();
    let mut found = Vec::new();
    for seed in seeds {
        if !seed.is_dir() { continue; }
        let project = project_of(&seed);
        if !seen_projects.insert(project.clone()) { continue; }
        for tree in registered_worktrees(&project) {
            if let Some(source) = source_for(&tree.path, &project, roots) {
                // A deleted or broken checkout must not become an Open target.
                if tree.path.join(".git").is_file() && seen_paths.insert(tree.path.clone()) {
                    found.push(ExternalWorktree { source, project: project.clone(), tree });
                }
            }
        }
    }
    found.sort_by(|a, b| a.project.cmp(&b.project).then_with(|| a.tree.path.cmp(&b.tree.path)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_external_checkouts_and_preserves_detached_heads_and_paths() {
        check_discovery("project with ü spaces", "portable");
    }

    // Newlines are legal in Unix filenames, but Windows rejects them.
    #[cfg(unix)]
    #[test]
    fn discovers_worktrees_with_newlines_in_the_path() {
        check_discovery("project with ü\nnewline", "newline");
    }

    fn check_discovery(name: &str, case: &str) {
        let root = std::env::temp_dir().join(format!("gx-external-worktrees-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        git(&project, &["init", "-q", "-b", "main"]).unwrap();
        git(&project, &["-c", "user.name=Test", "-c", "user.email=t@t", "commit", "--allow-empty", "-qm", "init"]).unwrap();
        let codex_root = root.join("codex/worktrees");
        let codex = codex_root.join("abcd").join(name);
        let claude = project.join(".claude/worktrees/feature");
        for path in [&codex, &claude] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            git(&project, &["worktree", "add", "--detach", &path.to_string_lossy()]).unwrap();
        }
        let roots = [(canonical(codex_root), WorktreeSource::Codex)];
        // Codex's root alone is enough to discover the owning repo and its
        // Claude worktrees, without that repo being saved in GX.
        let found = discover_at(&[], &roots);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|w| w.source == WorktreeSource::Codex && w.tree.path == canonical(codex.clone())));
        assert!(found.iter().any(|w| w.source == WorktreeSource::Claude && w.tree.path == canonical(claude.clone())));
        assert!(found.iter().all(|w| w.tree.branch == "detached"));
        let cli = discover_at(&[project.clone()], &[]);
        assert_eq!(cli.len(), 1);
        assert_eq!(cli[0].source, WorktreeSource::Claude);
        assert_eq!(discover_at(&[project.clone(), codex.clone(), project.clone()], &roots).len(), 2);
        // Ordinary directories and stale Git registrations are ignored.
        std::fs::create_dir_all(roots[0].0.join("fake/not-a-worktree")).unwrap();
        std::fs::remove_dir_all(&claude).unwrap();
        assert_eq!(discover_at(&[project.clone()], &roots).len(), 1);
        let registry = git(&project, &["worktree", "list", "--porcelain", "-z"]).unwrap();
        assert_eq!(registry.split("\0\0").filter(|record| record.starts_with("worktree ")).count(), 3,
            "discovery must retain the main checkout and both worktree registrations, including the deleted folder");
        std::fs::remove_dir_all(root).unwrap();
    }
}
