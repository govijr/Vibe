//! What goes into a prompt besides its text: pasted or dropped attachments,
//! `/command` and `@file` completions, and the workspace file list behind them.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{Image, ImageFormat};
use serde_json::{json, Value};

// ---------- attachments ----------

#[derive(Clone)]
pub enum Attachment {
    Image { name: String, image: Arc<Image> },
    File { path: PathBuf },
    /// Text picked out of somewhere in gx, such as terminal output.
    Text { name: String, text: String },
}

impl Attachment {
    pub fn name(&self) -> String {
        match self {
            Attachment::Image { name, .. } => name.clone(),
            Attachment::File { path } => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Attachment::Text { name, .. } => name.clone(),
        }
    }

    /// An attachment for a file on disk: images are read in so the agent sees them.
    pub fn from_path(path: &Path) -> Option<Attachment> {
        if !path.is_file() {
            return None;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let format = match ext.as_str() {
            "png" => Some(ImageFormat::Png),
            "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
            "webp" => Some(ImageFormat::Webp),
            "gif" => Some(ImageFormat::Gif),
            _ => None,
        };
        match format {
            // Agents cap image sizes; past ~20 MB send the path instead.
            Some(f) if std::fs::metadata(path).is_ok_and(|m| m.len() < 20 << 20) => {
                let bytes = std::fs::read(path).ok()?;
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(Attachment::Image { name, image: Arc::new(Image::from_bytes(f, bytes)) })
            }
            _ => Some(Attachment::File { path: path.to_path_buf() }),
        }
    }

    /// The ACP content block for this attachment.
    pub fn content_block(&self, workspace: &Path) -> Value {
        match self {
            Attachment::Image { image, .. } => json!({
                "type": "image",
                "mimeType": image.format.mime_type(),
                "data": base64(&image.bytes),
            }),
            Attachment::File { path } => json!({
                "type": "resource_link",
                "uri": file_uri(path),
                "name": relative(workspace, path),
            }),
            Attachment::Text { name, text } => json!({
                "type": "text",
                "text": format!("{name}:\n```\n{}\n```", text.trim_end()),
            }),
        }
    }
}

/// Pasted text that is only file paths or file:// URLs (as Finder and
/// clipboard managers paste them) becomes attachments instead of text.
pub fn paths_in_text(text: &str) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() || lines.len() > 20 {
        return None;
    }
    lines
        .into_iter()
        .map(|l| {
            let p = match l.strip_prefix("file://") {
                Some(rest) => PathBuf::from(percent_decode(rest)),
                None if l.starts_with('/') || l.starts_with("~/") => expand_home(l),
                None => return None,
            };
            p.is_file().then_some(p)
        })
        .collect()
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn relative(workspace: &Path, path: &Path) -> String {
    path.strip_prefix(workspace).unwrap_or(path).to_string_lossy().into_owned()
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

// ---------- completions ----------

#[derive(Clone, Copy, PartialEq)]
pub enum Trigger {
    Slash,
    File,
}

#[derive(Clone)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    /// Text that replaces the trigger token.
    pub insert: String,
}

pub struct Completion {
    pub trigger: Trigger,
    /// Byte range of the token being completed, trigger character included.
    pub range: std::ops::Range<usize>,
    pub choices: Vec<Choice>,
    pub selected: usize,
}

pub struct Command {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
}

/// The `/word` or `@word` token the cursor is in, if any. Slash commands
/// only count at the very start of the prompt.
pub fn token_at(text: &str, cursor: usize) -> Option<(Trigger, std::ops::Range<usize>)> {
    let before = &text[..cursor];
    let start = before.rfind(char::is_whitespace).map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
    let token = &before[start..];
    let end = cursor + text[cursor..].find(char::is_whitespace).unwrap_or(text.len() - cursor);
    if token.starts_with('/') && start == 0 {
        Some((Trigger::Slash, start..end))
    } else if token.starts_with('@') {
        Some((Trigger::File, start..end))
    } else {
        None
    }
}

pub fn slash_choices(commands: &[Command], query: &str) -> Vec<Choice> {
    let q = query.to_lowercase();
    commands
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&q))
        .map(|c| Choice {
            label: format!("/{}", c.name),
            detail: match &c.hint {
                Some(h) if c.description.is_empty() => h.clone(),
                _ => c.description.clone(),
            },
            insert: format!("/{} ", c.name),
        })
        .collect()
}

/// Files whose path matches every character of `query` in order; shorter,
/// name-matching paths first.
pub fn file_choices(files: &[String], query: &str) -> Vec<Choice> {
    let q = query.to_lowercase();
    let mut scored: Vec<(i64, &String)> = files
        .iter()
        .filter_map(|f| {
            let lower = f.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let mut score = if q.is_empty() { 0 } else { fuzzy(&lower, &q)? };
            if name.starts_with(&q) {
                score -= 1000;
            } else if name.contains(&q) {
                score -= 500;
            }
            Some((score + f.len() as i64, f))
        })
        .collect();
    scored.sort_by_key(|(s, _)| *s);
    scored
        .into_iter()
        .take(8)
        .map(|(_, f)| {
            let (dir, name) = f.rsplit_once('/').map_or(("", f.as_str()), |(d, n)| (d, n));
            Choice { label: name.to_string(), detail: dir.to_string(), insert: format!("@{f} ") }
        })
        .collect()
}

/// Gap-penalty score for `q` as a subsequence of `s`, or None.
pub fn fuzzy(s: &str, q: &str) -> Option<i64> {
    let mut score = 0;
    let mut last = 0;
    let mut chars = s.char_indices();
    for qc in q.chars() {
        let (i, _) = chars.find(|(_, c)| *c == qc)?;
        score += (i - last) as i64;
        last = i;
    }
    Some(score)
}

/// Project files for `@` mentions, relative to the workspace. Skips hidden
/// folders and the usual build and dependency directories.
pub fn list_files(root: &Path) -> Vec<String> {
    const SKIP: &[&str] = &["node_modules", "target", "dist", "build", "out", "vendor", "__pycache__", "venv", "Pods", "DerivedData"];
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || SKIP.contains(&name.as_str()) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                out.push(relative(root, &e.path()));
                if out.len() >= 20_000 {
                    return out;
                }
            }
        }
    }
    out
}

/// `@path` mentions in a prompt that name real files.
pub fn mentioned_files(text: &str, workspace: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(rel) = word.strip_prefix('@') {
            let rel = rel.trim_end_matches([',', '.', ';', ':', ')', '?', '!']);
            let path = workspace.join(rel);
            if !rel.is_empty() && path.is_file() && !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn tokens() {
        assert!(matches!(token_at("/rev", 4), Some((Trigger::Slash, r)) if r == (0..4)));
        assert!(token_at("hi /rev", 7).is_none());
        assert!(matches!(token_at("look at @src/ma now", 15), Some((Trigger::File, r)) if r == (8..15)));
        assert!(token_at("plain words", 5).is_none());
    }

    #[test]
    fn file_ranking() {
        let files = vec!["src/main.rs".to_string(), "docs/maintenance.md".to_string(), "src/md.rs".to_string()];
        let c = file_choices(&files, "main");
        assert_eq!(c[0].insert, "@src/main.rs ");
        assert_eq!(file_choices(&files, "smd")[0].label, "md.rs");
    }

    #[test]
    fn pasted_paths() {
        let dir = std::env::temp_dir().join("gx test dir");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a b.png");
        std::fs::write(&f, b"x").unwrap();
        let uri = file_uri(&f);
        assert!(uri.contains("%20"));
        assert_eq!(paths_in_text(&uri), Some(vec![f.clone()]));
        assert_eq!(paths_in_text("not a path"), None);
        assert_eq!(paths_in_text("/definitely/not/here.png"), None);
    }
}
