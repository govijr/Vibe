//! The file tree: scanning folders locally or over SSH and laying the tree out.

use super::*;

pub(super) type TreeDirectories = Vec<(PathBuf, Option<SystemTime>)>;

pub(super) fn scan_local_tree(root: &Path, previous: Option<&TreeDirectories>) -> Option<(Vec<String>, TreeDirectories)> {
    if previous.is_some_and(|dirs| dirs.iter().all(|(path, stamp)| mtime(path) == *stamp)) {
        return None;
    }

    // Record each directory before reading it so a change during the scan
    // can still invalidate this snapshot on the next check.
    let mut dirs = Vec::new();
    let files = compose::scan_project_entries_with_limit(root, true, |dir| {
        dirs.push((dir.to_path_buf(), mtime(dir)));
    }, None);
    Some((files, dirs))
}

/// Lists a folder that isn't a git checkout with `find`, NUL-separated,
/// skipping dependency and build folders. Folders end in `/`.
fn remote_find_command() -> String {
    let prune = compose::SKIP_DIRS.iter().chain([&".git", &".DS_Store"])
        .map(|name| format!("-name {}", crate::platform::quote_posix(name)))
        .collect::<Vec<_>>().join(" -o ");
    format!(r#"find . -mindepth 1 \( {prune} \) -prune -o \
                        \( -type d -exec sh -c 'printf "%s/\000" "$@"' sh {{}} + -o -type f -print0 \)"#)
}

/// The shell script behind [`Directory::remote_listing`].
pub(super) fn remote_listing_script() -> String {
    let find = remote_find_command();
    format!(r#"
            {{
                if git rev-parse --is-inside-work-tree >/dev/null 2>&1 \
                    && [ -n "$(git ls-files --cached --others --exclude-standard 2>/dev/null | head -n 1)" ]; then
                    git ls-files -z --cached --others --exclude-standard
                    git ls-files -z --others --exclude-standard --directory | xargs -0 sh -c \
                        'for d; do [ -z "$(ls -A "$d" 2>/dev/null)" ] && printf "%s\0" "$d"; done' sh
                    printf '\0'
                    git ls-files -z --deleted
                else
                    {find}
                fi
            }} 2>/dev/null | head -c {REMOTE_LISTING_MAX_BYTES}
    "#)
}

/// A short fingerprint of a remote folder's file names, outside git, so a
/// poll can tell the Files tree changed without sending the whole list.
pub(super) fn remote_tree_fingerprint_script() -> String {
    format!("{} 2>/dev/null | cksum", remote_find_command())
}

/// Quick open searches this many remote entries; the Files tree holds fewer.
pub(super) const QUICK_OPEN_LIMIT: usize = 200_000;
/// The most a remote listing sends back over SSH.
pub(super) const REMOTE_LISTING_MAX_BYTES: usize = 32 * 1024 * 1024;

/// Part of a workspace's file list.
#[derive(Debug, Default)]
pub(super) struct Listing {
    /// Sorted; folders end in `/`.
    pub(super) paths: Vec<String>,
    /// Folders (tree paths, "" for the top) with entries left out to stay
    /// under the limit. Opening one in the Files tree lists it on its own.
    pub(super) partial: HashSet<String>,
}

/// Puts a folder's own listing in place of what the workspace listing had
/// under it.
pub(super) fn merge_listing(paths: &mut Vec<String>, partial: &mut HashSet<String>, folder: &str, listing: Listing) {
    let prefix = format!("{folder}/");
    paths.retain(|path| *path == prefix || !path.starts_with(&prefix));
    paths.extend(listing.paths.into_iter().filter(|path| path.starts_with(&prefix)));
    paths.sort_unstable();
    paths.dedup();
    // The folder itself is now as complete as it gets: a second listing
    // of it couldn't hold more.
    partial.retain(|dir| dir != folder && !dir.starts_with(&prefix));
    partial.extend(listing.partial.into_iter().filter(|dir| dir.starts_with(&prefix)));
}

/// The tree path of the folder holding `path` ("" at the top).
pub(super) fn parent_folder(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rfind('/').map_or("", |i| &path[..i])
}

/// Turns the NUL-separated output of [`Directory::remote_listing`] into at
/// most `limit` paths. An empty entry starts git's list of deleted files,
/// which are dropped. When there are too many, shallower entries are kept
/// first, so every top-level folder still shows, and the folders left
/// incomplete are noted.
pub(super) fn parse_remote_listing(output: &[u8], limit: usize) -> Listing {
    let mut parts: Vec<&[u8]> = output.split(|&byte| byte == 0).collect();
    // `head -c` may have cut the last entry short, and anything after it is missing.
    let cut = output.len() >= REMOTE_LISTING_MAX_BYTES;
    if cut {
        parts.pop();
    }
    let mut entries = std::collections::BTreeSet::new();
    let mut deleted = HashSet::new();
    let mut in_deleted = false;
    for part in parts {
        if part.is_empty() {
            in_deleted = true;
            continue;
        }
        let Ok(path) = std::str::from_utf8(part) else { continue };
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.is_empty() || path.split('/').any(|name| name == ".DS_Store" || name == ".git") {
            continue;
        }
        if in_deleted {
            deleted.insert(path.to_string());
            continue;
        }
        // Folders are implied by their files (git lists only files).
        for (i, _) in path.match_indices('/').filter(|(i, _)| *i + 1 < path.len()) {
            entries.insert(path[..=i].to_string());
        }
        entries.insert(path.to_string());
    }
    let mut files: Vec<String> = entries.into_iter().filter(|path| !deleted.contains(path)).collect();
    let mut partial = HashSet::new();
    if cut {
        partial.insert(String::new());
        partial.extend(files.iter().filter(|path| path.ends_with('/')).map(|path| path.trim_end_matches('/').to_string()));
    }
    if files.len() > limit {
        let depth = |path: &str| path.trim_end_matches('/').matches('/').count();
        files.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
        for dropped in files.split_off(limit) {
            partial.insert(parent_folder(&dropped).to_string());
        }
        files.sort();
    }
    // Only folders still listed can be opened to list the rest.
    let listed: HashSet<&str> = files.iter().filter_map(|path| path.strip_suffix('/')).collect();
    partial.retain(|folder| folder.is_empty() || listed.contains(folder.as_str()));
    Listing { paths: files, partial }
}

/// 20000 → "20,000".
pub(super) fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(super) fn build_tree(paths: &[&str]) -> Vec<Node> {
    // Sorted, everything under a folder arrives together, so the node to
    // add to is the last one made at its level, or a new one.
    fn insert(nodes: &mut Vec<Node>, parts: &[&str], prefix: String, leaf_is_dir: bool) {
        let Some((first, rest)) = parts.split_first() else { return };
        let path = if prefix.is_empty() { first.to_string() } else { format!("{prefix}/{first}") };
        let dir = !rest.is_empty() || leaf_is_dir;
        let pos = match nodes.last().is_some_and(|n| n.name == *first && n.dir == dir) {
            true => nodes.len() - 1,
            false => {
                nodes.push(Node { name: first.to_string(), path: path.clone(), dir, children: Vec::new() });
                nodes.len() - 1
            }
        };
        insert(&mut nodes[pos].children, rest, path, leaf_is_dir);
    }
    fn sort(nodes: &mut [Node]) {
        nodes.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        for n in nodes {
            sort(&mut n.children);
        }
    }
    let mut paths = paths.to_vec();
    paths.sort_unstable();
    paths.dedup();
    let mut root = Vec::new();
    for p in paths {
        let parts: Vec<&str> = p.trim_end_matches('/').split('/').collect();
        if parts.iter().all(|part| !matches!(*part, "" | "." | "..")) {
            insert(&mut root, &parts, String::new(), p.ends_with('/'));
        }
    }
    sort(&mut root);
    root
}

/// Fold chains of folders that hold only one folder ("examples/ios-simulator").
pub(super) fn compact(nodes: Vec<Node>) -> Vec<Node> {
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

pub(super) fn flatten<'a>(nodes: &'a [Node], depth: usize, open: &dyn Fn(&Node) -> bool, out: &mut Vec<(&'a Node, usize)>) {
    for n in nodes {
        out.push((n, depth));
        if n.dir && open(n) {
            flatten(&n.children, depth + 1, open, out);
        }
    }
}

pub(super) fn lang_for(path: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "sh" | "zsh" | "bash" => "bash",
        "md" | "markdown" => "markdown",
        e => e,
    }
    .to_string()
}

pub(crate) fn media_kind_for(path: &str) -> Option<MediaKind> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let image = match ext.as_str() {
        "png" => Some(gpui::ImageFormat::Png),
        "jpg" | "jpeg" => Some(gpui::ImageFormat::Jpeg),
        "webp" => Some(gpui::ImageFormat::Webp),
        "gif" => Some(gpui::ImageFormat::Gif),
        "svg" => Some(gpui::ImageFormat::Svg),
        "bmp" => Some(gpui::ImageFormat::Bmp),
        "tif" | "tiff" => Some(gpui::ImageFormat::Tiff),
        _ => None,
    };
    if let Some(format) = image {
        return Some(MediaKind::Image(format));
    }
    if matches!(ext.as_str(), "mp3" | "wav" | "aif" | "aiff" | "m4a" | "aac" | "flac" | "ogg" | "oga" | "opus") {
        return Some(MediaKind::Audio);
    }
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "mpeg" | "mpg" | "3gp") {
        return Some(MediaKind::Video);
    }
    None
}

pub(super) fn is_markdown_file(path: &str) -> bool {
    matches!(path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(), "md" | "markdown")
}

pub(super) fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub(super) fn status_style(c: &Change) -> (&'static str, u32) {
    match c.status {
        '?' => ("U", ADD_FG),
        'A' => ("A", ADD_FG),
        'D' => ("D", DEL_FG),
        'R' => ("R", 0x2b6cb0),
        _ => ("M", MOD_FG),
    }
}

pub(super) fn visible_file_rows(tree: &[Node], open: &HashSet<String>) -> Vec<(Node, usize)> {
    let mut rows = Vec::new();
    let mut refs = Vec::new();
    flatten(tree, 0, &|node| open.contains(&node.path), &mut refs);
    for (node, depth) in refs {
        rows.push((Node { name: node.name.clone(), path: node.path.clone(), dir: node.dir, children: Vec::new() }, depth));
    }
    rows
}
