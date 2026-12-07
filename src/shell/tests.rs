use super::*;

fn sh(dir: &Path, args: &[&str]) {
    git(dir, args).unwrap();
}

#[test]
fn task_worktree_lifecycle() {
    let base = std::env::temp_dir().join(format!("gx-shell-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    sh(&project, &["init", "-q", "-b", "main"]);
    sh(&project, &["config", "user.email", "t@t"]);
    sh(&project, &["config", "user.name", "t"]);
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    std::fs::create_dir_all(project.join(".gx")).unwrap();
    std::fs::write(project.join(".gx/run.json"), "{}").unwrap();
    std::fs::write(project.join(".gitignore"), ".gx/\n").unwrap();
    sh(&project, &["add", "-A"]);
    sh(&project, &["commit", "-qm", "init"]);

    let wt_path = create_worktree_at(&project, &project, &base.join("worktrees"));
    let wt_path = wt_path.unwrap();
    assert!(wt_path.join(".gx/run.json").is_file(), "untracked run config is copied");
    assert_eq!(project_of(&wt_path), project);
    assert!(place_label(&wt_path).starts_with("proj › task-"));

    let tasks = list_worktrees(&project);
    assert_eq!(tasks.len(), 1);
    let wt = tasks[0].clone();
    assert!(wt.branch.starts_with("gx/task-"));
    assert_eq!(wt.base.as_deref(), Some("main"), "the branch it came from is remembered");
    assert!(!wt.has_work());

    // The chat gets a title: the branch is named after it.
    let renamed = rename_task_branch(&project, &wt.branch, "Change the A file!").unwrap();
    assert_eq!(renamed, "gx/change-the-a-file");
    assert_eq!(current_branch(&wt.path).as_deref(), Some("gx/change-the-a-file"));

    // The agent changes a file without committing.
    std::fs::write(wt.path.join("a.txt"), "two\n").unwrap();
    let wt = list_worktrees(&project).remove(0);
    assert_eq!(wt.branch, "gx/change-the-a-file");
    assert_eq!(wt.base.as_deref(), Some("main"), "the base survives the rename");
    assert_eq!(wt.uncommitted, 1);

    // Apply refuses while the project has uncommitted changes, and leaves them be.
    std::fs::write(project.join(".gitignore"), ".gx/\nmine\n").unwrap();
    let err = merge_worktree(&project, &wt, "Change a").unwrap_err();
    assert!(err.contains("uncommitted changes"), "{err}");
    assert_eq!(std::fs::read_to_string(project.join(".gitignore")).unwrap(), ".gx/\nmine\n");
    sh(&project, &["commit", "-qam", "mine"]);

    // Apply refuses when the project moved to another branch.
    sh(&project, &["checkout", "-q", "-b", "other"]);
    let err = merge_worktree(&project, &wt, "Change a").unwrap_err();
    assert!(err.contains("Switch back to main"), "{err}");
    sh(&project, &["checkout", "-q", "main"]);

    // Apply commits what the worktree changed and merges it.
    let msg = merge_worktree(&project, &wt, "Change a").unwrap();
    assert!(msg.starts_with("Applied"), "{msg}");
    let merged = std::fs::read_to_string(project.join("a.txt")).unwrap();
    assert_eq!(merged.replace("\r\n", "\n"), "two\n");
    let wt = list_worktrees(&project).remove(0);
    assert!(!wt.has_work(), "nothing left to apply");

    // Clearing an applied copy needs no backup.
    let msg = remove_worktree(&project, &wt).unwrap();
    assert_eq!(msg, "Cleared.");
    assert!(list_worktrees(&project).is_empty());
    assert!(git(&project, &["rev-parse", "--verify", &wt.branch]).is_err());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn discard_keeps_a_backup() {
    let base = std::env::temp_dir().join(format!("gx-shell-discard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    sh(&project, &["init", "-q", "-b", "main"]);
    sh(&project, &["config", "user.email", "t@t"]);
    sh(&project, &["config", "user.name", "t"]);
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    sh(&project, &["add", "-A"]);
    sh(&project, &["commit", "-qm", "init"]);

    let path = create_worktree_at(&project, &project, &base.join("worktrees")).unwrap();
    std::fs::write(path.join("a.txt"), "edited\n").unwrap();
    std::fs::write(path.join("new.txt"), "untracked\n").unwrap();
    sh(&path, &["add", "a.txt"]);
    let wt = list_worktrees(&project).remove(0);
    assert_eq!(wt.uncommitted, 2);

    let msg = remove_worktree(&project, &wt).unwrap();
    let backup = msg.rsplit(' ').next().unwrap();
    assert!(backup.starts_with("refs/gx/discarded/"), "{msg}");
    assert!(!path.exists());
    // Both the edit and the untracked file are in the backup.
    assert_eq!(git(&project, &["show", &format!("{backup}:a.txt")]).unwrap(), "edited\n");
    assert_eq!(git(&project, &["show", &format!("{backup}:new.txt")]).unwrap(), "untracked\n");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn branch_slugs() {
    assert_eq!(branch_slug("Fix the login redirect!"), "fix-the-login-redirect");
    assert_eq!(branch_slug("  --Añadir modo oscuro  "), "a-adir-modo-oscuro");
    assert_eq!(branch_slug("✨"), "");
    let long = branch_slug("Refactor the entire authentication module to use the new session store");
    assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
}

#[test]
fn split_tree() {
    let mut t = Node::Leaf(0);
    t.split(0, Axis::Row, 1);
    t.split(1, Axis::Column, 2);
    let mut l = Vec::new();
    t.leaves(&mut l);
    assert_eq!(l, vec![0, 1, 2]);

    let (mut panes, mut divs) = (Vec::new(), Vec::new());
    t.layout(Rect { x: 0., y: 0., w: 1001., h: 801. }, &mut Vec::new(), &mut panes, &mut divs);
    assert_eq!(panes[0].1, Rect { x: 0., y: 0., w: 500., h: 801. });
    assert_eq!(panes[1].1, Rect { x: 501., y: 0., w: 500., h: 400. });
    assert_eq!(panes[2].1, Rect { x: 501., y: 401., w: 500., h: 400. });
    assert_eq!(divs.len(), 2);
    assert_eq!(divs[1].path, vec![true]);

    t.set_ratio(&[true], 0.99);
    if let Node::Split { b, .. } = &t {
        assert!(matches!(**b, Node::Split { ratio, .. } if ratio == 0.85));
    }

    // Closing a pane gives its room to its sibling.
    let t = t.remove(1).unwrap();
    assert_eq!(t, Node::Split { axis: Axis::Row, ratio: 0.5, a: Box::new(Node::Leaf(0)), b: Box::new(Node::Leaf(2)) });
    let t = t.remove(0).unwrap();
    assert_eq!(t, Node::Leaf(2));
    assert_eq!(t.remove(2), None);
}

#[test]
fn new_panes_share_the_split_direction_evenly() {
    for axis in [Axis::Row, Axis::Column] {
        let mut tree = Node::Leaf(0);
        for id in 1..6 { tree.split_evenly(id - 1, axis, id); }
        let mut panes = Vec::new();
        tree.layout(Rect { x: 0., y: 0., w: 1200., h: 1200. }, &mut Vec::new(), &mut panes, &mut Vec::new());
        let sizes: Vec<f32> = panes.iter().map(|(_, r)| if axis == Axis::Row { r.w } else { r.h }).collect();
        let smallest = sizes.iter().copied().fold(f32::INFINITY, f32::min);
        let largest = sizes.iter().copied().fold(0., f32::max);
        assert!(largest - smallest <= 2., "uneven sizes: {sizes:?}");
    }
}

#[test]
fn grid_rows_can_resize_their_widths_independently() {
    let mut tree = Node::Leaf(0);
    tree.split_evenly(0, Axis::Row, 1);
    tree.split_evenly(0, Axis::Column, 2);
    tree.split_evenly(1, Axis::Column, 3);
    let area = Rect { x: 0., y: 0., w: 1000., h: 800. };
    let mut before = Vec::new();
    tree.layout(area, &mut Vec::new(), &mut before, &mut Vec::new());
    tree.set_ratio(&[false], 0.7);
    let mut after = Vec::new();
    tree.layout(area, &mut Vec::new(), &mut after, &mut Vec::new());
    let width = |panes: &Vec<(u64, Rect)>, id| panes.iter().find(|(pane, _)| *pane == id).unwrap().1.w;
    assert!(width(&after, 0) > width(&before, 0));
    assert_eq!(width(&after, 2), width(&before, 2));
}

#[test]
fn monograms() {
    assert_eq!(monogram("gx", Path::new("/a/gx")), "Gx");
    assert_eq!(monogram("my-app › task-1x", Path::new("/w/task-1x")), "MA");
    assert_eq!(monogram("me@box · site", Path::new("/srv/site")), "Si");
    assert_eq!(monogram("", Path::new("/a/k&t")), "KT");
}

#[test]
fn base36_works() {
    assert_eq!(base36(0), "0");
    assert_eq!(base36(35), "z");
    assert_eq!(base36(36), "10");
}

#[test]
fn branch_worktrees_keep_panes_apart() {
    let base = std::env::temp_dir().join(format!("gx-branch-wt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    sh(&project, &["init", "-q", "-b", "main"]);
    sh(&project, &["config", "user.email", "t@t"]);
    sh(&project, &["config", "user.name", "t"]);
    std::fs::write(project.join("a.txt"), "one\n").unwrap();
    sh(&project, &["add", "-A"]);
    sh(&project, &["commit", "-qm", "init"]);
    sh(&project, &["branch", "feat/login"]);
    let root = base.join("worktrees");

    // An existing branch opens in its own folder; the project stays on main.
    let login = branch_worktree_at(&project, &project, "feat/login", false, &root).unwrap();
    assert_eq!(current_branch(&login).as_deref(), Some("feat/login"));
    assert_eq!(current_branch(&project).as_deref(), Some("main"));
    assert!(login.ends_with("feat-login"));

    // A new branch, made from the worktree, remembers where it came from.
    let fresh = branch_worktree_at(&project, &login, "feat/next", true, &root).unwrap();
    assert_eq!(current_branch(&fresh).as_deref(), Some("feat/next"));
    assert_eq!(git(&project, &["config", "--get", "branch.feat/next.gxBase"]).unwrap().trim(), "feat/login");

    // Every checkout is listed, main first, from any of them.
    let all = checkouts(&fresh);
    assert_eq!(all[0], (project.clone(), Some("main".into())));
    assert!(all.contains(&(login.clone(), Some("feat/login".into()))));
    assert!(all.contains(&(fresh.clone(), Some("feat/next".into()))));

    // A branch that's checked out already can't get a second worktree.
    assert!(branch_worktree_at(&project, &project, "main", false, &root).is_err());

    // Branch worktrees aren't tasks, so the switcher doesn't list them.
    assert!(is_branch_worktree(&login) && !is_branch_worktree(&project));
    assert!(list_worktrees(&project).is_empty());

    // Cleanup keeps what a pane is in and what holds work; the rest goes,
    // its branch and commits staying.
    std::fs::write(fresh.join("a.txt"), "edited\n").unwrap();
    sh(&login, &["commit", "-q", "--allow-empty", "-m", "login work"]);
    let task = create_worktree_at(&project, &project, &root).unwrap();
    let removed = sweep_branch_worktrees_at(&root, &[project.clone()]);
    assert_eq!(removed, vec![login.clone()]);
    assert!(!login.exists() && fresh.exists() && task.exists());
    assert!(git(&project, &["log", "-1", "--format=%s", "feat/login"]).unwrap().contains("login work"));
    assert!(sweep_branch_worktrees_at(&root, &[fresh.clone()]).is_empty());

    // The branch opens again in a fresh worktree.
    let again = branch_worktree_at(&project, &project, "feat/login", false, &root).unwrap();
    assert_eq!(current_branch(&again).as_deref(), Some("feat/login"));
    let _ = std::fs::remove_dir_all(&base);
}
