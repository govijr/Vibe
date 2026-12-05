//! The composer's `@` and `/` index and the desktop's saved conversations.
//! Everything here reads the disk, so it runs without the host state lock.
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::compose;

struct Index {
    root: PathBuf,
    value: Arc<Value>,
    hash: u64,
    used: Instant,
}

static INDEXES: LazyLock<Mutex<HashMap<String, Index>>> = LazyLock::new(Default::default);

/// How long a project's index stays watched after a client last asked for it.
const WATCH: Duration = Duration::from_secs(15 * 60);

fn scan(root: &Path) -> (Value, u64) {
    let files = compose::list_files(root);
    let truncated = files.len() >= compose::LIST_LIMIT;
    let skills: Vec<Value> = compose::list_skills(root)
        .into_iter()
        .map(|skill| json!({"name": skill.name, "description": skill.description}))
        .collect();
    let actions: Vec<Value> = compose::app_actions()
        .into_iter()
        .map(|action| json!({"name": action.name, "description": action.description}))
        .collect();
    let mut hasher = DefaultHasher::new();
    files.hash(&mut hasher);
    for skill in &skills {
        skill.to_string().hash(&mut hasher);
    }
    let hash = hasher.finish();
    (
        json!({"files": files, "truncated": truncated, "skills": skills, "actions": actions}),
        hash,
    )
}

/// `complete.index`: cached, and rescanned in the background while in use.
pub(super) fn index(project: &str, root: &Path) -> Value {
    if let Some(entry) = INDEXES.lock().unwrap().get_mut(project) {
        entry.used = Instant::now();
        return (*entry.value).clone();
    }
    let (value, hash) = scan(root);
    INDEXES.lock().unwrap().insert(
        project.to_owned(),
        Index {
            root: root.to_owned(),
            value: Arc::new(value.clone()),
            hash,
            used: Instant::now(),
        },
    );
    value
}

/// Rescan the indexes clients are using, and announce the ones that changed.
pub(super) fn watch() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(6));
            let work: Vec<(String, PathBuf, u64)> = {
                let mut indexes = INDEXES.lock().unwrap();
                indexes.retain(|_, entry| entry.used.elapsed() < WATCH);
                indexes
                    .iter()
                    .map(|(id, entry)| (id.clone(), entry.root.clone(), entry.hash))
                    .collect()
            };
            for (project, root, old) in work {
                let (value, hash) = scan(&root);
                if hash == old {
                    continue;
                }
                if let Some(entry) = INDEXES.lock().unwrap().get_mut(&project) {
                    entry.value = Arc::new(value);
                    entry.hash = hash;
                }
                super::changes::bump(format!("index:{project}"));
            }
        }
    });
}

/// The desktop's saved transcripts (~/.gx/chats) for this folder.
pub(super) fn transcripts(root: &Path) -> Vec<Value> {
    let here = root.to_string_lossy();
    compose::list_chats()
        .into_iter()
        .filter(|chat| chat.cwd == here && !chat.title.trim().is_empty())
        .map(|chat| {
            let updated = chat
                .path
                .as_deref()
                .and_then(|path| std::fs::metadata(path).ok())
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_secs());
            json!({"id": chat.id, "kind": "transcript", "title": chat.title,
                "updated": updated, "session": chat.id})
        })
        .collect()
}

/// A saved transcript as Markdown: gx's own copy, else Claude Code's log.
pub(super) fn transcript(id: &str) -> Option<(String, String)> {
    if id.is_empty() || id.len() > 128 {
        return None;
    }
    let file = compose::chats_dir()?.join(compose::chat_file_name(id));
    if let Ok(text) = std::fs::read_to_string(&file) {
        let title = text
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches('#')
            .trim()
            .to_owned();
        return Some((title, text));
    }
    let text = compose::claude_transcript(id)?;
    Some(("Conversation".into(), text))
}

/// What `chat.send` attaches for picked skills and past chats, as the
/// desktop does: the skill's instructions, the chat's transcript.
pub(super) fn attachments(root: &Path, params: &Value) -> Result<String, String> {
    let names = |key: &str| -> Vec<String> {
        params[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .take(8)
            .collect()
    };
    let mut out = String::new();
    let skills = names("skills");
    if !skills.is_empty() {
        let available = compose::list_skills(root);
        for name in skills {
            let skill = available
                .iter()
                .find(|skill| skill.name == name)
                .ok_or_else(|| format!("No skill named {name}."))?;
            let text = skill
                .path
                .as_deref()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default();
            out.push_str(&format!("\n\n<skill name=\"{name}\">\n{}\n</skill>", tail(&text, 60_000)));
        }
    }
    for id in names("chats") {
        let (title, text) = transcript(&id).ok_or("That past conversation is unavailable.")?;
        out.push_str(&format!(
            "\n\n<earlier-chat title=\"{title}\">\n{}\n</earlier-chat>",
            tail(&text, 60_000)
        ));
    }
    Ok(out)
}

fn tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut cut = text.len() - limit;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    format!("(earlier part left out)\n\n{}", &text[cut..])
}
