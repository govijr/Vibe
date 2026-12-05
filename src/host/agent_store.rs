use std::path::Path;

use serde_json::{Value, json};

use super::agent::Chat;

impl Chat {
    pub(super) fn checkpoint(&self, root: &Path) -> std::io::Result<()> {
        let folder = root.join(&self.id);
        std::fs::create_dir_all(&folder)?;
        let state = folder.join("state.json");
        let saved_count = std::fs::read(&state)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value["turn_count"].as_u64())
            .unwrap_or(0) as usize;
        let start = self.turns.len().min(saved_count).saturating_sub(1);
        for (index, turn) in self.turns.iter().enumerate().skip(start) {
            super::project::save(&folder.join(format!("{index}.json")), turn)?;
        }
        super::project::save(
            &state,
            &json!({
                "id": self.id, "project": self.project, "agent": self.agent, "status": self.status,
                "session": self.session, "error": self.error(), "turn_count": self.turns.len(),
                "updated": self.updated, "commands": self.view_from(u64::MAX)["commands"]
            }),
        )
    }

    pub(super) fn read_entry(entry: &Path) -> Option<Self> {
        if entry.is_file() && entry.extension()?.to_str()? == "json" {
            if entry.with_extension("").join("state.json").is_file() {
                return None;
            }
            let mut chat: Self = serde_json::from_slice(&std::fs::read(entry).ok()?).ok()?;
            if entry.file_stem()?.to_str()? != chat.id {
                return None;
            }
            chat.restored();
            chat.updated = chat.updated.max(modified(entry));
            return Some(chat);
        }
        if !entry.is_dir() {
            return None;
        }
        let header: Value =
            serde_json::from_slice(&std::fs::read(entry.join("state.json")).ok()?).ok()?;
        let count = header["turn_count"].as_u64()?.min(500);
        let mut chat: Self = serde_json::from_value(header).ok()?;
        if entry.file_name()?.to_str()? != chat.id {
            return None;
        }
        for index in 0..count {
            let bytes = std::fs::read(entry.join(format!("{index}.json"))).ok()?;
            chat.turns.push(serde_json::from_slice(&bytes).ok()?);
        }
        chat.restored();
        chat.updated = chat.updated.max(modified(&entry.join("state.json")));
        Some(chat)
    }
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs())
}
