//! What takes room on this computer that a developer can get back: build
//! output in projects and worktrees, package-manager and toolchain caches,
//! and the disk itself. The window's storage manager (`shell::storage`)
//! adds worktrees and Git data, which need Git, and draws it all.
//!
//! Everything here only reads, except `delete`, which refuses anything that
//! isn't a folder this scanner would have offered.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Category {
    Worktrees,
    BuildOutput,
    Caches,
    Git,
}

impl Category {
    pub const ALL: [Category; 4] = [Category::Worktrees, Category::BuildOutput, Category::Caches, Category::Git];

    pub fn label(self) -> &'static str {
        match self {
            Category::Worktrees => "Worktrees",
            Category::BuildOutput => "Build output",
            Category::Caches => "Caches",
            Category::Git => "Git data",
        }
    }
}

/// How sure we are that getting rid of it costs nothing but time.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Safety {
    /// Rebuilt or downloaded again on demand.
    Safe,
    /// Probably fine, but look first: work, downloads or an app in use.
    Review,
    /// In use: offered for information only.
    Keep,
}

impl Safety {
    pub fn label(self) -> &'static str {
        match self {
            Safety::Safe => "Safe to delete",
            Safety::Review => "Review first",
            Safety::Keep => "In use",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    /// Delete the folder, or only what's in it (for folders an app expects
    /// to find, like the Trash).
    Delete { path: PathBuf, contents_only: bool },
    /// `git worktree remove`, keeping unsaved work under refs/gx/discarded.
    RemoveWorktree { project: PathBuf, path: PathBuf, branch: String, uncommitted: usize, unique: usize },
    /// `git worktree prune`: forget checkouts whose folders are gone.
    PruneWorktrees { project: PathBuf },
    /// `git gc`.
    GitGc { repo: PathBuf },
    /// The tool's own cleanup command.
    Command { program: String, args: Vec<String> },
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Action::None => "",
            Action::Delete { contents_only: true, .. } => "Empty",
            Action::Delete { .. } => "Delete",
            Action::RemoveWorktree { .. } => "Remove worktree",
            Action::PruneWorktrees { .. } => "Prune",
            Action::GitGc { .. } => "Compact",
            Action::Command { .. } => "Clean up",
        }
    }

    /// Whether the space comes back in full (Compact and some commands
    /// free an unknown part of it).
    pub fn frees_all(&self) -> bool {
        matches!(self, Action::Delete { .. } | Action::RemoveWorktree { .. })
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub category: Category,
    pub title: String,
    /// The folder, the branch, the project it belongs to.
    pub detail: String,
    pub path: Option<PathBuf>,
    pub bytes: u64,
    pub safety: Safety,
    /// Why it's safe or not, in a sentence.
    pub reason: String,
    pub action: Action,
    /// When it was last changed.
    pub modified: Option<SystemTime>,
    /// A worktree that can be opened as a workspace.
    pub openable: bool,
}

impl Item {
    /// Unique within a scan.
    pub fn key(&self) -> String {
        match &self.path {
            Some(p) => format!("{:?}:{}", self.category, p.display()),
            None => format!("{:?}:{}", self.category, self.title),
        }
    }
}

// ---------- sizes ----------

/// The room a folder takes on disk: its files' allocated blocks (so sparse
/// files count what they use), each hard-linked file once, staying on the
/// folder's own volume and never following links.
pub fn dir_size(path: &Path, cancel: &AtomicBool) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.file_type().is_symlink() {
        return 0;
    }
    let mut seen = HashSet::new();
    let mut total = on_disk(&meta, &mut seen);
    if !meta.is_dir() {
        return total;
    }
    let device = device_of(&meta);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            // Doesn't follow links.
            let Ok(m) = entry.metadata() else { continue };
            if m.file_type().is_symlink() {
                continue;
            }
            total += on_disk(&m, &mut seen);
            if m.is_dir() && device_of(&m) == device {
                stack.push(entry.path());
            }
        }
    }
    total
}

#[cfg(unix)]
fn on_disk(m: &std::fs::Metadata, seen: &mut HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    if m.nlink() > 1 && !m.is_dir() && !seen.insert((m.dev(), m.ino())) {
        return 0;
    }
    m.blocks() * 512
}

#[cfg(not(unix))]
fn on_disk(m: &std::fs::Metadata, _: &mut HashSet<(u64, u64)>) -> u64 {
    m.len()
}

#[cfg(unix)]
fn device_of(m: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::dev(m)
}

#[cfg(not(unix))]
fn device_of(_: &std::fs::Metadata) -> u64 {
    0
}

/// The volume holding `path`: (total, available) bytes.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let s = rustix::fs::statvfs(path).ok()?;
    let unit = if s.f_frsize > 0 { s.f_frsize } else { s.f_bsize };
    Some((s.f_blocks * unit, s.f_bavail * unit))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn disk_space(_: &Path) -> Option<(u64, u64)> {
    None
}

/// Run `f` over `jobs` on a few threads, stopping early when cancelled.
pub fn par_each<T: Sync>(jobs: &[T], threads: usize, cancel: &AtomicBool, f: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.max(1).min(jobs.len().max(1)) {
            s.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { break };
                f(job);
            });
        }
    });
}

// ---------- build output ----------

/// Folder names that hold something a build or install makes again.
/// `Some(marker)`: only when the parent folder has that file.
const BUILD_DIRS: &[(&str, &[&str], &str)] = &[
    ("node_modules", &["package.json"], "Node packages"),
    ("target", &["Cargo.toml"], "Rust build output"),
    ("target", &["pom.xml"], "Maven build output"),
    (".next", &[], "Next.js build cache"),
    (".nuxt", &[], "Nuxt build cache"),
    (".svelte-kit", &[], "SvelteKit build cache"),
    (".turbo", &[], "Turborepo cache"),
    (".parcel-cache", &[], "Parcel cache"),
    (".angular", &[], "Angular cache"),
    (".expo", &["package.json"], "Expo cache"),
    (".gradle", &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"], "Gradle cache"),
    ("build", &["build.gradle", "build.gradle.kts"], "Gradle build output"),
    (".build", &["Package.swift"], "Swift build output"),
    ("DerivedData", &[], "Xcode build output"),
    ("Pods", &["Podfile"], "CocoaPods"),
    (".dart_tool", &["pubspec.yaml"], "Dart tool cache"),
    (".zig-cache", &[], "Zig cache"),
    ("zig-cache", &[], "Zig cache"),
    ("_build", &["mix.exs"], "Elixir build output"),
    (".tox", &[], "tox environments"),
    (".mypy_cache", &[], "mypy cache"),
    (".venv", &[], "Python virtualenv"),
    ("venv", &[], "Python virtualenv"),
];

pub fn is_build_dir_name(name: &str) -> bool {
    BUILD_DIRS.iter().any(|(n, _, _)| *n == name)
}

/// What a folder is, if it's build output: its parent's marker file says so.
fn build_kind(dir: &Path, name: &str) -> Option<&'static str> {
    let parent = dir.parent()?;
    BUILD_DIRS.iter().find_map(|(n, markers, kind)| {
        if *n != name {
            return None;
        }
        // A virtualenv says it is one.
        if *kind == "Python virtualenv" && !dir.join("pyvenv.cfg").is_file() {
            return None;
        }
        (markers.is_empty() || markers.iter().any(|m| parent.join(m).is_file())).then_some(*kind)
    })
}

/// Build output under `root`, a few levels deep (monorepos keep packages
/// in folders of their own), without going into what it finds or `.git`.
pub fn find_build_output(root: &Path, cancel: &AtomicBool) -> Vec<(PathBuf, &'static str)> {
    const DEPTH: usize = 5;
    const MAX_DIRS: usize = 20_000;
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    let mut visited = 0;
    while let Some((dir, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_DIRS || cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            if let Some(kind) = build_kind(&path, name) {
                found.push((path, kind));
                continue;
            }
            // Other checkouts (worktrees inside a project) are scanned on their own.
            if name == ".git" || name.starts_with('.') || path.join(".git").exists() {
                continue;
            }
            if depth + 1 < DEPTH {
                stack.push((path, depth + 1));
            }
        }
    }
    found
}

// ---------- caches ----------

/// A cache or toolchain folder, relative to the home folder.
pub struct Known {
    pub rel: &'static str,
    pub title: &'static str,
    pub safety: Safety,
    pub reason: &'static str,
    pub how: How,
}

#[derive(Clone, Copy)]
pub enum How {
    Delete,
    Contents,
    /// The tool's own command, when it's installed.
    Command(&'static str, &'static [&'static str]),
    /// Shown only.
    Nothing,
}

const fn known(rel: &'static str, title: &'static str, safety: Safety, reason: &'static str, how: How) -> Known {
    Known { rel, title, safety, reason, how }
}

const RE_DOWNLOAD: &str = "Downloaded again the next time something needs it.";
const REBUILT: &str = "Rebuilt the next time you build.";

pub const KNOWN: &[Known] = &[
    // Xcode and simulators.
    known("Library/Developer/Xcode/DerivedData", "Xcode DerivedData", Safety::Safe, "Xcode's build products and indexes. Rebuilt on the next build (the first one is slower).", How::Contents),
    known("Library/Developer/Xcode/iOS DeviceSupport", "iOS device support", Safety::Safe, "Symbols copied from devices you've plugged in. Copied again when you next connect one.", How::Contents),
    known("Library/Developer/Xcode/watchOS DeviceSupport", "watchOS device support", Safety::Safe, "Symbols copied from watches. Copied again when you next connect one.", How::Contents),
    known("Library/Developer/Xcode/Archives", "Xcode archives", Safety::Review, "Builds you archived for release. You need them to read crash reports from those versions.", How::Nothing),
    known("Library/Developer/CoreSimulator/Devices", "iOS simulators", Safety::Review, "Simulator devices and their apps' data. Clean up removes only the ones no installed Xcode can run.", How::Command("xcrun", &["simctl", "delete", "unavailable"])),
    known("Library/Developer/CoreSimulator/Caches", "Simulator caches", Safety::Safe, "Simulator dyld caches, made again when a simulator boots.", How::Contents),
    known("Library/Caches/com.apple.dt.Xcode", "Xcode cache", Safety::Safe, RE_DOWNLOAD, How::Contents),
    // Rust.
    known(".cargo/registry", "Cargo registry", Safety::Safe, "Crates downloaded by Cargo. Downloaded again on the next build that needs them.", How::Delete),
    known(".cargo/git", "Cargo git checkouts", Safety::Safe, "Git dependencies fetched by Cargo. Fetched again on the next build that needs them.", How::Delete),
    known(".rustup/toolchains", "Rust toolchains", Safety::Review, "Installed Rust compilers. Remove old ones with rustup toolchain uninstall.", How::Nothing),
    // JavaScript.
    known(".npm/_cacache", "npm cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".bun/install/cache", "Bun cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/Yarn", "Yarn cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/yarn", "Yarn cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".yarn/berry/cache", "Yarn Berry cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/pnpm/store", "pnpm store", Safety::Review, "Projects link their packages from here. Clean up removes only packages no project uses.", How::Command("pnpm", &["store", "prune"])),
    known(".local/share/pnpm/store", "pnpm store", Safety::Review, "Projects link their packages from here. Clean up removes only packages no project uses.", How::Command("pnpm", &["store", "prune"])),
    known("Library/Caches/ms-playwright", "Playwright browsers", Safety::Safe, "Browsers Playwright downloaded. npx playwright install fetches them again.", How::Delete),
    known(".cache/ms-playwright", "Playwright browsers", Safety::Safe, "Browsers Playwright downloaded. npx playwright install fetches them again.", How::Delete),
    known(".cache/puppeteer", "Puppeteer browsers", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/electron", "Electron downloads", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/electron", "Electron downloads", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/node-gyp", "node-gyp headers", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/node-gyp", "node-gyp headers", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/typescript", "TypeScript cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    // Python.
    known("Library/Caches/pip", "pip cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/pip", "pip cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/uv", "uv cache", Safety::Safe, RE_DOWNLOAD, How::Command("uv", &["cache", "clean"])),
    known("Library/Caches/pypoetry", "Poetry cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/pypoetry", "Poetry cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".cache/huggingface", "Hugging Face models", Safety::Review, "Models and datasets you downloaded. Large to fetch again.", How::Nothing),
    // Go.
    known("go/pkg/mod", "Go modules", Safety::Safe, RE_DOWNLOAD, How::Command("go", &["clean", "-modcache"])),
    known("Library/Caches/go-build", "Go build cache", Safety::Safe, REBUILT, How::Command("go", &["clean", "-cache"])),
    known(".cache/go-build", "Go build cache", Safety::Safe, REBUILT, How::Command("go", &["clean", "-cache"])),
    // JVM and Android.
    known(".gradle/caches", "Gradle cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".gradle/wrapper/dists", "Gradle distributions", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".m2/repository", "Maven repository", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known(".android/avd", "Android emulators", Safety::Review, "Emulator images and their data. Delete ones you don't use from Android Studio.", How::Nothing),
    known("Library/Android/sdk", "Android SDK", Safety::Keep, "Android Studio needs it. Remove old platforms and images in its SDK Manager.", How::Nothing),
    // Apple platforms, Homebrew, containers.
    known("Library/Caches/CocoaPods", "CocoaPods cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/org.carthage.CarthageKit", "Carthage cache", Safety::Safe, RE_DOWNLOAD, How::Delete),
    known("Library/Caches/Homebrew", "Homebrew downloads", Safety::Safe, "Bottles and sources Homebrew downloaded. Installed packages don't need them.", How::Delete),
    known(".cache/Homebrew", "Homebrew downloads", Safety::Safe, "Bottles and sources Homebrew downloaded. Installed packages don't need them.", How::Delete),
    known(".orbstack/data", "OrbStack", Safety::Review, "Containers, images and machines. Clean up removes stopped containers, unused networks, dangling images and build cache.", How::Command("docker", &["system", "prune", "-f"])),
    // Everything else.
    known(".Trash", "Trash", Safety::Review, "What you've moved to the Trash. Emptying it can't be undone.", How::Contents),
    known(".local/share/Trash", "Trash", Safety::Review, "What you've moved to the Trash. Emptying it can't be undone.", How::Contents),
];

/// The known folders that exist here.
pub fn known_paths(home: &Path) -> Vec<(&'static Known, PathBuf)> {
    let mut seen = HashSet::new();
    KNOWN
        .iter()
        .map(|k| (k, home.join(k.rel)))
        .filter(|(_, p)| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
        .filter(|(_, p)| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())))
        .collect()
}

/// An item for a known folder of `bytes`.
pub fn known_item(k: &Known, path: PathBuf, bytes: u64, home: &Path) -> Item {
    let action = match k.how {
        How::Delete => Action::Delete { path: path.clone(), contents_only: false },
        How::Contents => Action::Delete { path: path.clone(), contents_only: true },
        How::Command(program, args) if which::which(program).is_ok() => {
            Action::Command { program: program.into(), args: args.iter().map(|a| a.to_string()).collect() }
        }
        How::Command(..) | How::Nothing => Action::None,
    };
    Item {
        category: Category::Caches,
        title: k.title.into(),
        detail: tilde(&path, home),
        modified: modified(&path),
        path: Some(path),
        bytes,
        safety: k.safety,
        reason: k.reason.into(),
        action,
        openable: false,
    }
}

// ---------- deleting ----------

/// Delete what an item offers. Only a real folder (not a link) in the home
/// folder, or one named like build output, and never the home folder itself.
pub fn delete(path: &Path, contents_only: bool, home: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(format!("{} isn't a folder.", path.display()));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let in_home = path.is_absolute() && path.starts_with(home) && path != home && path.components().count() > home.components().count();
    if !(in_home || (path.is_absolute() && is_build_dir_name(name))) {
        return Err(format!("{} is outside the folders gx cleans.", path.display()));
    }
    if contents_only {
        let mut first_error = None;
        for entry in std::fs::read_dir(path).map_err(|e| e.to_string())?.flatten() {
            let p = entry.path();
            let result = if entry.file_type().is_ok_and(|t| t.is_dir()) { remove_tree(&p) } else { std::fs::remove_file(&p) };
            if let Err(e) = result {
                first_error.get_or_insert(format!("{}: {e}", p.display()));
            }
        }
        return first_error.map_or(Ok(()), Err);
    }
    remove_tree(path).map_err(|e| format!("Couldn't delete {}: {e}", path.display()))
}

/// `remove_dir_all`, making read-only folders writable when that's what
/// stops it (Go's module cache is read-only on purpose).
fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            make_writable(path);
            std::fs::remove_dir_all(path)
        }
        other => other,
    }
}

fn make_writable(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&d) else { continue };
        if !meta.is_dir() {
            continue;
        }
        let mut perms = meta.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(perms.mode() | 0o700);
        }
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&d, perms);
        if let Ok(entries) = std::fs::read_dir(&d) {
            stack.extend(entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
        }
    }
}

// ---------- words ----------

/// 1.2 GB, as Finder counts (powers of 1000).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000. && unit < UNITS.len() - 1 {
        v /= 1000.;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} bytes"),
        _ if v >= 100. => format!("{v:.0} {}", UNITS[unit]),
        _ => format!("{v:.1} {}", UNITS[unit]),
    }
}

/// "today", "3 days ago", "5 months ago".
pub fn format_age(when: SystemTime) -> String {
    let days = SystemTime::now().duration_since(when).unwrap_or(Duration::ZERO).as_secs() / 86_400;
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        2..=44 => format!("{days} days ago"),
        45..=364 => format!("{} months ago", (days + 15) / 30),
        _ => format!("{} year{} ago", days / 365, if days / 365 == 1 { "" } else { "s" }),
    }
}

pub fn days_since(when: SystemTime) -> u64 {
    SystemTime::now().duration_since(when).unwrap_or(Duration::ZERO).as_secs() / 86_400
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// `~/x/y` for a path in the home folder.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gx-storage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn finds_build_output_only_where_its_project_file_is() {
        let root = temp("find");
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        // A folder called target that isn't Rust's.
        std::fs::create_dir_all(root.join("docs/target")).unwrap();
        std::fs::create_dir_all(root.join("web/node_modules/react")).unwrap();
        std::fs::write(root.join("web/package.json"), "{}").unwrap();
        // Not gone into: build output inside build output.
        std::fs::create_dir_all(root.join("web/node_modules/x/node_modules")).unwrap();
        std::fs::create_dir_all(root.join(".venv")).unwrap();
        std::fs::create_dir_all(root.join("venv")).unwrap();
        std::fs::write(root.join("venv/pyvenv.cfg"), "").unwrap();
        let cancel = AtomicBool::new(false);
        let mut found: Vec<_> = find_build_output(&root, &cancel).into_iter().map(|(p, k)| (p.strip_prefix(&root).unwrap().to_path_buf(), k)).collect();
        found.sort();
        assert_eq!(
            found,
            vec![
                (PathBuf::from("target"), "Rust build output"),
                (PathBuf::from("venv"), "Python virtualenv"),
                (PathBuf::from("web/node_modules"), "Node packages"),
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sizes_count_files_once_and_skip_links() {
        let root = temp("size");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/f"), vec![1u8; 100_000]).unwrap();
        let cancel = AtomicBool::new(false);
        let one = dir_size(&root, &cancel);
        assert!(one >= 100_000, "{one}");
        #[cfg(unix)]
        {
            std::fs::hard_link(root.join("a/b/f"), root.join("a/g")).unwrap();
            std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
            let two = dir_size(&root, &cancel);
            assert!(two < one + 50_000, "a hard link counted twice: {one} → {two}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn delete_refuses_what_it_did_not_offer() {
        let home = temp("delete");
        let cancel = AtomicBool::new(false);
        let cache = home.join("cache");
        std::fs::create_dir_all(cache.join("x")).unwrap();
        std::fs::write(cache.join("x/f"), "1").unwrap();
        assert!(delete(&home, false, &home).is_err(), "the home folder itself");
        assert!(delete(&home.join("missing"), false, &home).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&cache, home.join("link")).unwrap();
            assert!(delete(&home.join("link"), false, &home).is_err(), "a link");
        }
        let outside = temp("delete-outside");
        assert!(delete(&outside, false, &home).is_err(), "outside the home folder");
        delete(&cache, true, &home).unwrap();
        assert!(cache.is_dir() && dir_size(&cache, &cancel) < 10_000);
        delete(&cache, false, &home).unwrap();
        assert!(!cache.exists());
        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn deletes_read_only_folders() {
        let home = temp("readonly");
        let dir = home.join("mod/pkg@v1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.go"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        delete(&home.join("mod"), false, &home).unwrap();
        assert!(!home.join("mod").exists());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn words() {
        assert_eq!(format_bytes(0), "0 bytes");
        assert_eq!(format_bytes(1_500), "1.5 KB");
        assert_eq!(format_bytes(250_000_000), "250 MB");
        assert_eq!(format_bytes(12_340_000_000), "12.3 GB");
        assert_eq!(tilde(Path::new("/h/a/b"), Path::new("/h")), "~/a/b");
        assert_eq!(tilde(Path::new("/x"), Path::new("/h")), "/x");
    }
}
