//! What goes into a prompt besides its text: pasted or dropped attachments,
//! `/command` and `@file` completions, and the workspace file list behind them.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Image, ImageFormat};
use serde_json::{json, Value};

// ---------- attachments ----------

#[derive(Clone)]
pub enum Attachment {
    Image { name: String, image: Arc<Image> },
    File { path: PathBuf },
    /// Text picked out of somewhere in gx, such as terminal output.
    Text { name: String, text: String },
    /// An earlier conversation, as a Markdown transcript.
    Chat { title: String, text: String },
}

impl Attachment {
    pub fn from_image_data(mime_type: &str, data: &str, number: usize) -> Option<Self> {
        let format = ImageFormat::from_mime_type(mime_type)?;
        let bytes = STANDARD.decode(data).ok().filter(|bytes| !bytes.is_empty())?;
        Some(Self::Image {
            name: format!("Image {number}"),
            image: Arc::new(Image::from_bytes(format, bytes)),
        })
    }

    pub fn name(&self) -> String {
        match self {
            Attachment::Image { name, .. } => name.clone(),
            Attachment::File { path } => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Attachment::Text { name, .. } => name.clone(),
            Attachment::Chat { title, .. } => title.clone(),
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
            Attachment::Chat { title, text } => json!({
                "type": "text",
                "text": format!("For context, an earlier conversation, \"{title}\":\n\n<conversation>\n{}\n</conversation>", text.trim_end()),
            }),
        }
    }
}

/// Pull earlier chats that were sent as text blocks back out of a replayed
/// prompt, so they show as their chip again instead of a wall of transcript.
pub fn restore_prompt_attachments(prompt: &mut String, attachments: &mut Vec<Attachment>) {
    const CHAT: &str = "For context, an earlier conversation, \"";
    const OPEN: &str = "\":\n\n<conversation>\n";
    const CLOSE: &str = "\n</conversation>";
    let mut out = String::with_capacity(prompt.len());
    let mut rest = prompt.as_str();
    while let Some(start) = rest.find(CHAT) {
        let after = &rest[start + CHAT.len()..];
        let Some(quote) = after.find(OPEN) else { break };
        let body = &after[quote + OPEN.len()..];
        let Some(end) = body.find(CLOSE) else { break };
        out.push_str(&rest[..start]);
        attachments.push(Attachment::Chat { title: after[..quote].to_string(), text: body[..end].to_string() });
        rest = &body[end + CLOSE.len()..];
    }
    out.push_str(rest);
    if out != *prompt {
        *prompt = out;
    }
}

/// Codex history can replay an image as a data URL inside a text block.
pub fn restore_prompt_images(prompt: &mut String, attachments: &mut Vec<Attachment>) {
    const MARKER: &str = "[@image](data:";
    let Some((text, rest)) = prompt.split_once(MARKER) else { return };
    let mut display = text.to_owned();
    for part in rest.split(MARKER) {
        if let Some((url, following)) = part.split_once(')')
            && let Some((mime_type, data)) = url.split_once(";base64,")
            && mime_type.starts_with("image/")
        {
            match Attachment::from_image_data(mime_type, data, attachments.len() + 1) {
                Some(image) => attachments.push(image),
                None => display.push_str("[Image unavailable]"),
            }
            display.push_str(following);
        } else {
            display.push_str(MARKER);
            display.push_str(part);
        }
    }
    if display != *prompt {
        *prompt = display;
    }
}

#[cfg(target_os = "macos")]
// objc's msg_send! checks a cfg this crate doesn't declare.
#[allow(unexpected_cfgs)]
pub mod mac_pasteboard {
    use gpui::{Image, ImageFormat};
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use std::{ptr, slice};

    type Id = *mut Object;
    const PNG_FILE_TYPE: usize = 4; // NSBitmapImageFileTypePNG

    pub fn images() -> Vec<Image> {
        read_images(unsafe { msg_send![class!(NSPasteboard), generalPasteboard] })
    }

    fn read_images(pasteboard: Id) -> Vec<Image> {
        if pasteboard.is_null() {
            return Vec::new();
        }
        // GPUI returns text as soon as a text representation exists. Ask AppKit
        // for images independently so mixed clipboard items still attach.
        unsafe {
            let classes: Id = msg_send![class!(NSArray), arrayWithObject: class!(NSImage)];
            let images: Id = msg_send![pasteboard, readObjectsForClasses: classes options: ptr::null_mut::<Object>()];
            if images.is_null() {
                return Vec::new();
            }
            let count: usize = msg_send![images, count];
            (0..count)
                .filter_map(|index| png_image(msg_send![images, objectAtIndex: index]))
                .collect()
        }
    }

    fn png_image(image: Id) -> Option<Image> {
        unsafe {
            let tiff: Id = msg_send![image, TIFFRepresentation];
            if tiff.is_null() {
                return None;
            }
            let bitmap: Id = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
            if bitmap.is_null() {
                return None;
            }
            let properties: Id = msg_send![class!(NSDictionary), dictionary];
            let png: Id = msg_send![bitmap, representationUsingType: PNG_FILE_TYPE properties: properties];
            if png.is_null() {
                return None;
            }
            let bytes: *const u8 = msg_send![png, bytes];
            let len: usize = msg_send![png, length];
            if bytes.is_null() || len == 0 {
                return None;
            }
            Some(Image::from_bytes(ImageFormat::Png, slice::from_raw_parts(bytes, len).to_vec()))
        }
    }

    #[cfg(test)]
    #[test]
    fn reads_an_image_even_with_plain_text_on_the_pasteboard() {
        use image::{DynamicImage, ImageFormat as Encoding, Rgba, RgbaImage};
        use std::io::Cursor;

        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let pasteboard: Id = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
            assert!(!pasteboard.is_null(), "the test needs access to the macOS pasteboard service");
            let text: Id = msg_send![class!(NSString), stringWithUTF8String: c"public.utf8-plain-text".as_ptr()];
            let label: Id = msg_send![class!(NSString), stringWithUTF8String: c"Screenshot".as_ptr()];
            let png_type: Id = msg_send![class!(NSString), stringWithUTF8String: c"public.png".as_ptr()];
            let item: Id = msg_send![class!(NSPasteboardItem), new];
            let _: bool = msg_send![item, setString: label forType: text];
            let _: isize = msg_send![pasteboard, clearContents];
            let items: Id = msg_send![class!(NSArray), arrayWithObject: item];
            let _: bool = msg_send![pasteboard, writeObjects: items];
            let text_only = read_images(pasteboard);

            let original = RgbaImage::from_pixel(2, 2, Rgba([100, 50, 25, 255]));
            let mut encoded = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(original.clone()).write_to(&mut encoded, Encoding::Png).unwrap();
            let encoded = encoded.into_inner();
            let data: Id = msg_send![class!(NSData), dataWithBytes: encoded.as_ptr() length: encoded.len()];
            let mixed_item: Id = msg_send![class!(NSPasteboardItem), new];
            let _: bool = msg_send![mixed_item, setString: label forType: text];
            let _: bool = msg_send![mixed_item, setData: data forType: png_type];
            let _: isize = msg_send![pasteboard, clearContents];
            let items: Id = msg_send![class!(NSArray), arrayWithObject: mixed_item];
            let _: bool = msg_send![pasteboard, writeObjects: items];
            let mixed = read_images(pasteboard);
            let _: () = msg_send![item, release];
            let _: () = msg_send![mixed_item, release];
            let _: () = msg_send![pasteboard, releaseGlobally];
            let _: () = msg_send![pool, drain];

            assert!(text_only.is_empty());
            assert_eq!(mixed.len(), 1);
            assert_eq!(mixed[0].format, ImageFormat::Png);
            assert_eq!(image::load_from_memory(&mixed[0].bytes).unwrap().to_rgba8(), original);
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
            let p = if l.starts_with("file://") {
                url::Url::parse(l).ok()?.to_file_path().ok()?
            } else {
                let path = l.trim_matches('"');
                if !(Path::new(path).is_absolute() || path.starts_with("~/") || path.starts_with("~\\")) { return None; }
                expand_home(path)
            };
            p.is_file().then_some(p)
        })
        .collect()
}

fn expand_home(p: &str) -> PathBuf {
    crate::platform::expand_home(p)
}

pub fn file_uri(path: &Path) -> String {
    let path = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    url::Url::from_file_path(&path).map(String::from).unwrap_or_else(|_| path.to_string_lossy().into_owned())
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

/// What a suggestion stands for; the menu groups them under these.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A command the agent itself offers.
    Command,
    /// A skill on disk (a folder with SKILL.md); gx sends its instructions.
    Skill,
    /// Something gx does itself, like opening Changes.
    Action,
    File,
    Folder,
    Chat,
}

impl Kind {
    pub fn heading(self) -> &'static str {
        match self {
            Kind::Command => "Commands",
            Kind::Skill => "Skills",
            Kind::Action => "Vibe",
            Kind::File => "Files",
            Kind::Folder => "Folders",
            Kind::Chat => "Past chats",
        }
    }
}

#[derive(Clone)]
pub struct Choice {
    pub kind: Kind,
    pub label: String,
    pub detail: String,
    /// For a command, the text that replaces the token; for a file or
    /// folder its workspace-relative path; for a chat its transcript file.
    pub insert: String,
}

pub struct Completion {
    pub trigger: Trigger,
    /// Byte range of the token being completed, trigger character included.
    pub range: std::ops::Range<usize>,
    pub choices: Vec<Choice>,
    pub selected: usize,
}

#[derive(Clone)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    /// Command, Skill or Action.
    pub kind: Kind,
    /// A skill's SKILL.md.
    pub path: Option<PathBuf>,
}

/// What gx can do from the `/` menu without the agent.
pub fn app_actions() -> Vec<Command> {
    [
        ("new", "Start a new conversation"),
        ("history", "Show past conversations"),
        ("changes", "Open the Changes panel"),
        ("files", "Open the Files panel"),
        ("terminal", "Open the terminal"),
        ("browser", "Open the browser"),
        ("export", "Save this conversation as Markdown"),
        ("settings", "Open Settings"),
    ]
    .into_iter()
    .map(|(n, d)| Command { name: n.into(), description: d.into(), hint: None, kind: Kind::Action, path: None })
    .collect()
}

/// Skills in the usual folders: each a folder holding SKILL.md, whose
/// front matter gives `name:` and `description:`. Project skills first.
pub fn list_skills(workspace: &Path) -> Vec<Command> {
    let home = crate::platform::home_dir().unwrap_or_default();
    let roots = [
        workspace.join(".claude/skills"),
        workspace.join(".agents/skills"),
        workspace.join("skills"),
        home.join(".claude/skills"),
        home.join(".agents/skills"),
        home.join(".codex/skills"),
    ];
    let mut out: Vec<Command> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let file = dir.join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let has_front = text.starts_with("---");
            let field = |key: &str| {
                if !has_front {
                    return None;
                }
                text.lines()
                    .skip(1)
                    .take_while(|l| l.trim() != "---")
                    .find_map(|l| l.strip_prefix(key).map(|v| v.trim().trim_matches('"').to_string()))
            };
            let name = field("name:").unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            if name.is_empty() || out.iter().any(|c| c.name == name) {
                continue;
            }
            out.push(Command { name, description: field("description:").unwrap_or_default(), hint: None, kind: Kind::Skill, path: Some(file) });
        }
    }
    out
}

/// The `/word` or `@word` token the cursor is in, if any. A slash command
/// can be typed anywhere (it moves to the front when picked), but not a
/// path like `/usr/bin`.
pub fn token_at(text: &str, cursor: usize) -> Option<(Trigger, std::ops::Range<usize>)> {
    let before = &text[..cursor];
    let start = before.rfind(char::is_whitespace).map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
    let token = &before[start..];
    let end = cursor + text[cursor..].find(char::is_whitespace).unwrap_or(text.len() - cursor);
    if token.starts_with('/') && !token[1..].contains('/') {
        Some((Trigger::Slash, start..end))
    } else if token.starts_with('@') {
        Some((Trigger::File, start..end))
    } else {
        None
    }
}

/// Commands matching `query`, grouped as agent commands, skills, then gx's
/// own; within each, name starts first, then name contains, then
/// description mentions.
pub fn slash_choices(commands: &[Command], query: &str) -> Vec<Choice> {
    let q = query.to_lowercase();
    let group = |k: Kind| match k {
        Kind::Command => 0,
        Kind::Skill => 1,
        _ => 2,
    };
    let mut scored: Vec<(u8, u8, &Command)> = commands
        .iter()
        .filter_map(|c| {
            let name = c.name.to_lowercase();
            let rank = if name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if q.len() > 1 && c.description.to_lowercase().contains(&q) {
                2
            } else {
                return None;
            };
            Some((group(c.kind), rank, c))
        })
        .collect();
    scored.sort_by_key(|(g, r, _)| (*g, *r));
    scored
        .into_iter()
        .map(|(_, _, c)| Choice {
            kind: c.kind,
            label: format!("/{}", c.name),
            detail: match &c.hint {
                Some(h) if c.description.is_empty() => h.clone(),
                _ => c.description.clone(),
            },
            insert: match c.kind {
                Kind::Command => format!("/{} ", c.name),
                Kind::Skill => c.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                _ => c.name.clone(),
            },
        })
        .collect()
}

/// Files and folders whose path matches every character of `query` in
/// order; shorter, name-matching paths first. Folders end in `/`.
pub(crate) fn ranked_file_entries<'a>(files: &'a [String], q: &str) -> Vec<&'a str> {
    let mut scored: Vec<_> = files
        .iter()
        .filter_map(|f| {
            let lower = f.to_lowercase();
            let lower = lower.trim_end_matches('/');
            let name = lower.rsplit('/').next().unwrap_or(lower);
            let mut score = if q.is_empty() { 0 } else { fuzzy(lower, q)? };
            if name.starts_with(q) {
                score -= 1000;
            } else if name.contains(q) {
                score -= 500;
            }
            let exact_rank = if lower == q { 0 } else if name == q { 1 } else { 2 };
            Some((exact_rank, score + f.len() as i64, f.as_str()))
        })
        .collect();
    scored.sort_by_key(|(exact_rank, score, _)| (*exact_rank, *score));
    scored.into_iter().map(|(_, _, path)| path).collect()
}

pub fn file_choices(files: &[String], query: &str) -> Vec<Choice> {
    let q = query.to_lowercase();
    let (mut files_out, mut dirs_out) = (Vec::new(), Vec::new());
    for f in ranked_file_entries(files, q.trim_end_matches('/')) {
        let folder = f.ends_with('/');
        let bare = f.trim_end_matches('/');
        let (dir, name) = bare.rsplit_once('/').map_or(("", bare), |(d, n)| (d, n));
        let choice = Choice {
            kind: if folder { Kind::Folder } else { Kind::File },
            label: name.to_string(),
            detail: dir.to_string(),
            insert: bare.to_string(),
        };
        if folder && dirs_out.len() < 4 {
            dirs_out.push(choice);
        } else if !folder && files_out.len() < 7 {
            files_out.push(choice);
        }
        if files_out.len() >= 7 && dirs_out.len() >= 4 {
            break;
        }
    }
    files_out.extend(dirs_out);
    files_out
}

/// A past conversation for `@` mentions: one gx saved, or one the agent lists.
#[derive(Clone)]
pub struct ChatRef {
    pub id: String,
    pub title: String,
    /// gx's own transcript, when it has one.
    pub path: Option<PathBuf>,
    pub cwd: String,
    pub when: String,
}

/// Where gx keeps conversation transcripts: ~/.gx/chats/<session>.md.
pub fn chats_dir() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("chats"))
}

/// A session id as a file name.
pub fn chat_file_name(id: &str) -> String {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{safe}.md")
}

/// Saved conversations, newest first. Each file starts with `# title`
/// and a `<!-- cwd: … -->` line.
pub fn list_chats() -> Vec<ChatRef> {
    let Some(dir) = chats_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(std::time::SystemTime, ChatRef)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .filter_map(|e| {
            let path = e.path();
            let modified = e.metadata().ok()?.modified().ok()?;
            let text = std::fs::read_to_string(&path).ok()?;
            let mut lines = text.lines();
            let title = lines.next()?.trim_start_matches('#').trim().to_string();
            let cwd = lines.next().and_then(|l| l.strip_prefix("<!-- cwd: ")).map(|l| l.trim_end_matches("-->").trim().to_string()).unwrap_or_default();
            let id = path.file_stem()?.to_string_lossy().into_owned();
            Some((modified, ChatRef { id, title, path: Some(path), cwd, when: ago(modified) }))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, c)| c).collect()
}

/// Past chats matching `query`, this folder's first, in the given order
/// otherwise. `current` is the open conversation's id, which isn't offered.
pub fn chat_choices(chats: &[ChatRef], query: &str, workspace: &Path, current: Option<&str>) -> Vec<Choice> {
    let q = query.to_lowercase();
    let here = workspace.to_string_lossy();
    let mut picked: Vec<(i64, &ChatRef)> = chats
        .iter()
        .enumerate()
        .filter(|(_, c)| Some(c.id.as_str()) != current && !c.title.trim().is_empty())
        .filter_map(|(i, c)| {
            let score = if q.is_empty() { 0 } else { fuzzy(&c.title.to_lowercase(), &q)? };
            Some((score + i as i64 + if c.cwd.is_empty() || c.cwd == here { 0 } else { 10_000 }, c))
        })
        .collect();
    picked.sort_by_key(|(s, _)| *s);
    picked
        .into_iter()
        .take(if q.is_empty() { 3 } else { 5 })
        .map(|(_, c)| Choice { kind: Kind::Chat, label: c.title.clone(), detail: c.when.clone(), insert: c.id.clone() })
        .collect()
}

/// A Claude Code session's transcript from its own log
/// (~/.claude/projects/<folder>/<id>.jsonl), as Markdown.
pub fn claude_transcript(id: &str) -> Option<String> {
    let projects = crate::platform::home_dir()?.join(".claude").join("projects");
    let file = std::fs::read_dir(projects).ok()?.flatten().map(|d| d.path().join(format!("{id}.jsonl"))).find(|p| p.is_file())?;
    let mut out = String::new();
    for line in std::fs::read_to_string(file).ok()?.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let who = match v["type"].as_str() {
            Some("user") => "You",
            Some("assistant") => "Agent",
            _ => continue,
        };
        let content = &v["message"]["content"];
        let text = match content {
            Value::String(t) => t.clone(),
            Value::Array(parts) => parts.iter().filter_map(|p| (p["type"] == "text").then(|| p["text"].as_str().unwrap_or_default().to_string())).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        };
        if !text.trim().is_empty() {
            out.push_str(&format!("## {who}\n\n{}\n\n", text.trim()));
        }
    }
    (!out.is_empty()).then_some(out)
}

fn ago(t: std::time::SystemTime) -> String {
    let s = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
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

/// Project files and folders (ending in `/`) for `@` mentions, relative to the workspace. Skips hidden
/// folders and the usual build and dependency directories.
pub fn list_files(root: &Path) -> Vec<String> {
    list_project_entries(root, false)
}

pub(crate) fn list_project_entries(root: &Path, show_hidden: bool) -> Vec<String> {
    scan_project_entries(root, show_hidden, |_| {})
}

/// The most entries a workspace listing (the Files tree) holds.
pub(crate) const LIST_LIMIT: usize = 20_000;

/// Folders the file listings skip: dependencies and build output.
pub(crate) const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "out", "vendor", "__pycache__", "venv", ".venv", "Pods", "DerivedData"];

pub(crate) fn scan_project_entries(root: &Path, show_hidden: bool, mut visit_dir: impl FnMut(&Path)) -> Vec<String> {
    scan_project_entries_with_limit(root, show_hidden, &mut visit_dir, Some(LIST_LIMIT))
}

pub(crate) fn scan_project_entries_with_limit(root: &Path, show_hidden: bool, mut visit_dir: impl FnMut(&Path), limit: Option<usize>) -> Vec<String> {
    const SKIP: &[&str] = SKIP_DIRS;
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        visit_dir(&dir);
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if (!show_hidden && name.starts_with('.')) || matches!(name.as_str(), ".git" | ".DS_Store") || SKIP.contains(&name.as_str()) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let path = relative(root, &e.path());
            #[cfg(windows)]
            let path = path.replace('\\', "/");
            if ft.is_dir() {
                out.push(format!("{path}/"));
                stack.push(e.path());
            } else if ft.is_file() {
                out.push(path);
            }
            if limit.is_some_and(|limit| out.len() >= limit) {
                return out;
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
        assert!(matches!(token_at("hi /rev", 7), Some((Trigger::Slash, r)) if r == (3..7)));
        assert!(token_at("see /usr/bin", 12).is_none());
        let c = slash_choices(&app_actions(), "ch");
        assert_eq!(c[0].label, "/changes");
        assert!(matches!(token_at("look at @src/ma now", 15), Some((Trigger::File, r)) if r == (8..15)));
        assert!(token_at("plain words", 5).is_none());
    }

    #[test]
    fn file_ranking() {
        let files = vec!["src/".to_string(), "src/main.rs".to_string(), "docs/maintenance.md".to_string(), "src/md.rs".to_string()];
        let c = file_choices(&files, "main");
        assert_eq!(c[0].insert, "src/main.rs");
        let d = file_choices(&files, "src");
        assert!(d.iter().any(|c| c.kind == Kind::Folder && c.insert == "src"));
        assert_eq!(file_choices(&files, "smd")[0].label, "md.rs");
    }

    #[test]
    fn file_ranking_prefers_exact_paths_and_names() {
        let files = [
            "src/main.rs",
            "main.rs.bak",
            "examples/long-folder/main.rs",
            "build notes.md",
        ].map(str::to_string);

        assert_eq!(&ranked_file_entries(&files, "main.rs")[..2], ["src/main.rs", "examples/long-folder/main.rs"]);
        assert_eq!(ranked_file_entries(&files, "examples/long-folder/main.rs")[0], "examples/long-folder/main.rs");
        assert_eq!(ranked_file_entries(&files, "bnotes"), ["build notes.md"]);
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
