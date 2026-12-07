use super::*;

#[test]
fn dropped_items_copy_without_overwriting_and_tree_items_move() {
    let base = std::env::temp_dir().join(format!("gx-drop-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("project");
    let external = base.join("external");
    std::fs::create_dir_all(root.join("folder")).unwrap();
    std::fs::create_dir_all(external.join("nested")).unwrap();
    std::fs::write(external.join("nested/file.txt"), "original").unwrap();
    let dir = Directory { path: root.clone(), host: None };
    import_local(&dir, &external.join("nested"), "folder").unwrap();
    assert_eq!(std::fs::read_to_string(root.join("folder/nested/file.txt")).unwrap(), "original");
    assert!(import_local(&dir, &external.join("nested"), "folder").is_err());
    assert!(import_local(&dir, &root.join("folder"), "folder").is_err());
    dir.change_local(&FileChange::Rename { from: "folder/nested".into(), to: "nested".into() }).unwrap();
    assert!(root.join("nested/file.txt").exists());
    assert!(!root.join("folder/nested").exists());
    std::fs::remove_dir_all(base).unwrap();
}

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
    assert!(!settings.word_wrap);
    assert!(settings.auto_save == AutoSave::OnNavigation);
    assert!(settings.indentation == Indentation::Detect);

    settings.auto_save = AutoSave::AfterDelay;
    settings.word_wrap = true;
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
    assert!(run(FileChange::Rename { from: to.clone(), to: "moved.txt".into() }));
    assert_eq!(std::fs::read_to_string(root.join("moved.txt")).unwrap(), "original");
    assert!(run(FileChange::Delete(folder.into())));
    assert!(!root.join(&to).exists());
    std::fs::remove_file(root.join("moved.txt")).unwrap();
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
    assert_eq!(git[0].as_deref(), Ok("true\n"));
    assert!(git[1].is_err());
    assert_eq!(git[2].as_deref(), Ok("example\n"));
    assert_eq!(git[7].as_deref(), Ok("?? spaces.txt\0"));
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

#[cfg(unix)]
#[test]
fn remote_save_writes_through_a_symlink_and_keeps_it() {
    use std::{io::Write, process::{Command, Stdio}};
    let path = std::env::temp_dir().join(format!("gx-link-{:x}", rand::random::<u64>()));
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("AGENTS.md"), "old").unwrap();
    std::os::unix::fs::symlink("AGENTS.md", path.join("CLAUDE.md")).unwrap();
    let script = crate::remote::in_folder(&path, &remote_save_script("CLAUDE.md", 3, 6).unwrap());
    let mut child = Command::new("sh").args(["-c", &script])
        .stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"oldnew").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(path.join("CLAUDE.md").symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(path.join("AGENTS.md")).unwrap(), "new");
    std::fs::remove_dir_all(&path).unwrap();
}

#[cfg(unix)]
#[test]
fn posix_cksum_matches_the_cksum_command() {
    use std::{io::Write, process::{Command, Stdio}};
    let big: Vec<u8> = (0..70_000u32).map(|i| (i * 31 % 251) as u8).collect();
    for bytes in [&b""[..], b"a", b"hello\nworld\n", &big] {
        let mut child = Command::new("cksum").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(posix_cksum(bytes), String::from_utf8_lossy(&out.stdout).trim(), "{} bytes", bytes.len());
    }
}

#[cfg(unix)]
#[test]
fn remote_tree_fingerprint_changes_when_files_do() {
    use std::process::Command;
    let path = std::env::temp_dir().join(format!("gx-print-{:x}", rand::random::<u64>()));
    std::fs::create_dir_all(path.join("src")).unwrap();
    std::fs::write(path.join("src/a.rs"), "").unwrap();
    let script = crate::remote::in_folder(&path, &remote_tree_fingerprint_script());
    let print = || String::from_utf8(Command::new("sh").args(["-c", &script]).output().unwrap().stdout).unwrap();
    let before = print();
    assert_eq!(before, print());
    std::fs::write(path.join("src/a.rs"), "edits don't move the tree").unwrap();
    assert_eq!(before, print());
    std::fs::write(path.join("src/b.rs"), "").unwrap();
    let added = print();
    assert_ne!(before, added);
    std::fs::create_dir(path.join("node_modules")).unwrap();
    std::fs::write(path.join("node_modules/x.js"), "").unwrap();
    assert_eq!(added, print());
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

#[test]
fn sync_pulls_and_pushes_but_never_merges() {
    let base = std::env::temp_dir().join(format!("gx-sync-{:x}", rand::random::<u64>()));
    let (origin, a, b) = (base.join("origin.git"), base.join("a"), base.join("b"));
    std::fs::create_dir_all(&base).unwrap();
    let run = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    run(&base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    run(&base, &["clone", "-q", &origin.to_string_lossy(), "a"]);
    for dir in [&a] {
        run(dir, &["config", "user.email", "t@t"]);
        run(dir, &["config", "user.name", "t"]);
    }
    run(&a, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let da = Directory { path: a.clone(), host: None };
    // No upstream yet: sync publishes the branch.
    assert!(sync(&da).unwrap().starts_with("Published main"));
    assert_eq!(sync(&da).unwrap(), "Up to date");

    run(&base, &["clone", "-q", &origin.to_string_lossy(), "b"]);
    run(&b, &["config", "user.email", "t@t"]);
    run(&b, &["config", "user.name", "t"]);
    let db = Directory { path: b.clone(), host: None };

    // Ahead: pushes.
    run(&a, &["commit", "-q", "--allow-empty", "-m", "two"]);
    run(&a, &["commit", "-q", "--allow-empty", "-m", "three"]);
    assert_eq!(sync(&da).unwrap(), "Pushed 2 commits");
    // Behind: fetches and fast-forwards.
    assert_eq!(sync(&db).unwrap(), "Pulled 2 commits");

    // Both moved on: says so and leaves both alone.
    run(&a, &["commit", "-q", "--allow-empty", "-m", "from a"]);
    assert_eq!(sync(&da).unwrap(), "Pushed 1 commit");
    run(&b, &["commit", "-q", "--allow-empty", "-m", "from b"]);
    let err = sync(&db).unwrap_err();
    assert!(err.contains("both moved on"), "{err}");
    let head = git(&db, &["log", "-1", "--format=%s"]).unwrap();
    assert_eq!(head.trim(), "from b");
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn markdown_preview_styles_keep_unicode_on_character_boundaries() {
    let (text, spans) = md::inline("**`x`**—[a link](SPEC.md)");
    let styles = markdown_span_styles(&spans);
    let ranges: Vec<_> = styles.iter().map(|(range, _)| range.clone()).collect();
    assert_eq!(ranges, [0..1, 4..10]);
    assert_eq!(styles[0].1.font_weight, Some(FontWeight::SEMIBOLD));
    assert!(styles[0].1.background_color.is_some());
    assert!(ranges.iter().all(|range| text.get(range.clone()).is_some()));
}

#[test]
fn change_rows_handle_large_lists_and_collapsed_folders() {
    let changes = (0..100_000).map(|i| Change {
        path: format!("glyphs/U{i:06}.svg"), status: '?', staged: false, added: 0, removed: 0,
    }).collect();
    let status = Status { repo: true, changes, ..Default::default() };
    let rows = change_rows(&status, &HashSet::new());
    assert_eq!(rows.len(), 100_002);
    assert!(matches!(&rows[0], ChangeRow::Section(false, 100_000)));
    assert!(matches!(&rows[1], ChangeRow::Directory(false, node, 0) if node.path == "glyphs"));
    assert!(matches!(&rows[100_001], ChangeRow::File(_, 1)));
    let collapsed = HashSet::from([key(false, "glyphs")]);
    assert_eq!(visible_change_rows(&rows, &collapsed).len(), 2);
    let collapsed = HashSet::from([key(false, "")]);
    assert_eq!(visible_change_rows(&rows, &collapsed).len(), 1);
}

#[test]
fn local_file_tree_lists_more_than_twenty_thousand_entries() {
    let root = std::env::temp_dir().join(format!("gx-large-tree-{:x}", rand::random::<u64>()));
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..20_001 {
        std::fs::write(root.join(format!("file-{i:05}")), b"").unwrap();
    }
    let (paths, _) = scan_local_tree(&root, None).unwrap();
    assert_eq!(paths.len(), 20_001);
    assert!(paths.contains(&"file-20000".to_string()));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn file_tree_rows_cover_large_expanded_folder() {
    let paths: Vec<String> = (0..100_000).map(|i| format!("glyphs/file-{i:06}")).collect();
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let tree = build_tree(&refs);
    assert_eq!(visible_file_rows(&tree, &HashSet::new()).len(), 1);
    let rows = visible_file_rows(&tree, &HashSet::from(["glyphs".to_string()]));
    assert_eq!(rows.len(), 100_001);
    assert_eq!(rows.last().unwrap().0.path, "glyphs/file-099999");
}

#[test]
fn repository_probe_distinguishes_non_repository_from_transient_failure() {
    assert_eq!(repo_probe(Ok("true\n".into())), Ok(true));
    assert_eq!(repo_probe(Ok("false\n".into())), Ok(false));
    assert_eq!(repo_probe(Err("fatal: not a git repository (or any of the parent directories): .git".into())), Ok(false));
    assert!(repo_probe(Err("Vibe Host closed without a workspace reply.".into())).is_err());
    assert!(repo_probe(Err("fatal: unable to access repository: Permission denied".into())).is_err());
    assert!(repo_probe(Ok(String::new())).is_err());

    let root = std::env::temp_dir().join(format!("gx-repo-probe-{:x}", rand::random::<u64>()));
    std::fs::create_dir(&root).unwrap();
    let dir = Directory { path: root.clone(), host: None };
    assert!(!read_status(&dir).unwrap().repo);
    std::fs::remove_dir(&root).unwrap();
    assert!(read_status(&dir).is_err());
}

#[cfg(unix)]
#[test]
fn remote_status_probe_preserves_error_details() {
    let root = std::env::temp_dir().join(format!("gx-remote-probe-{:x}", rand::random::<u64>()));
    std::fs::create_dir(&root).unwrap();
    let marker = "gx-probe-test";
    let script = crate::remote::in_folder(&root, &status_script(marker));
    let output = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
    let frames = parse_status_frames(&output.stdout, marker).unwrap();
    assert_eq!(repo_probe(frames[0].clone()), Ok(false));
    assert!(frames[7].is_err());
    std::fs::remove_dir(&root).unwrap();
}
