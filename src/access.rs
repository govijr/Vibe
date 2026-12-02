//! How much an agent may do without asking: per conversation, with a
//! default per project.
//!
//! Agents ask before acting through ACP's `session/request_permission`;
//! gx answers those itself when the conversation's access allows the kind
//! of action. Agents that have permission modes of their own (Claude Code,
//! Codex, Gemini) are set with their mode picker instead, and gx leaves
//! their requests to you. gx's own questions (controlling other apps with
//! computer use) always ask.
//!
//! Saved in ~/.gx/access.json:
//! `{"projects": {"/path": "edits"}, "sessions": {"id": "full"}}`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Ask before anything the agent asks about.
    #[default]
    Ask,
    /// Reading, searching and changing files go ahead; running commands,
    /// fetching from the web and anything else still ask.
    Edits,
    /// Everything goes ahead.
    Full,
}

impl Access {
    pub const ALL: [Access; 3] = [Access::Ask, Access::Edits, Access::Full];

    pub fn label(self) -> &'static str {
        match self {
            Access::Ask => "Ask first",
            Access::Edits => "Auto-accept edits",
            Access::Full => "Full access",
        }
    }

    /// Short, for the picker's trigger.
    pub fn short(self) -> &'static str {
        match self {
            Access::Ask => "Ask",
            Access::Edits => "Auto-edit",
            Access::Full => "Full access",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Access::Ask => "The agent asks before every action it checks with you.",
            Access::Edits => "Reads, searches and file edits go ahead. Commands and web requests still ask.",
            Access::Full => "Everything goes ahead without asking, including commands. Use in folders you can restore.",
        }
    }

    /// Whether a permission request for a tool call of `kind` (ACP's
    /// `ToolKind`: read, edit, delete, move, search, execute, think, fetch,
    /// switch_mode, other) is answered yes without asking.
    pub fn allows(self, kind: &str) -> bool {
        match self {
            Access::Ask => false,
            Access::Edits => matches!(kind, "read" | "edit" | "delete" | "move" | "search" | "think"),
            Access::Full => true,
        }
    }
}

/// Mode ids agents use for their own permission settings: Claude Code
/// (default, acceptEdits, plan, dontAsk, bypassPermissions, auto), Codex
/// (read-only, auto, full-access) and Gemini (default, autoEdit, yolo).
const PERMISSION_MODES: [&str; 9] =
    ["default", "acceptEdits", "bypassPermissions", "dontAsk", "auto", "read-only", "full-access", "autoEdit", "yolo"];

/// Whether an agent's modes already say how much it may do without
/// asking. Then its mode picker is the one place to set that, and gx's
/// access level stays out of the way.
pub fn agent_has_permission_modes<'a>(mode_ids: impl IntoIterator<Item = &'a str>) -> bool {
    mode_ids.into_iter().any(|id| PERMISSION_MODES.contains(&id))
}

/// Which of a permission request's options gx picks when it says yes
/// itself: "allow once" where offered, so the agent doesn't remember a
/// standing yes that outlives the setting.
pub fn auto_option<'a>(options: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<&'a str> {
    let options: Vec<(&str, &str)> = options.into_iter().collect();
    options
        .iter()
        .find(|(_, kind)| *kind == "allow_once")
        .or_else(|| options.iter().find(|(_, kind)| *kind == "allow_always"))
        .map(|(id, _)| *id)
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    projects: BTreeMap<String, Access>,
    #[serde(default)]
    sessions: BTreeMap<String, Access>,
}

const FILE: &str = "access.json";
/// Conversations remembered; the oldest settings go first past this.
const MAX_SESSIONS: usize = 500;

fn load() -> Saved {
    crate::app_state::load_state(FILE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(saved: &Saved) {
    if let Ok(json) = serde_json::to_string_pretty(saved) {
        crate::app_state::save_state(FILE, &json);
    }
}

/// The default for new conversations in `project`.
pub fn for_project(project: &str) -> Access {
    load().projects.get(project).copied().unwrap_or_default()
}

pub fn set_project(project: &str, access: Access) {
    let mut saved = load();
    if access == Access::Ask {
        saved.projects.remove(project);
    } else {
        saved.projects.insert(project.to_string(), access);
    }
    save(&saved);
}

/// What a conversation was set to, if it was changed from its project's default.
pub fn for_session(session: &str) -> Option<Access> {
    load().sessions.get(session).copied()
}

pub fn set_session(session: &str, access: Access) {
    let mut saved = load();
    saved.sessions.insert(session.to_string(), access);
    while saved.sessions.len() > MAX_SESSIONS {
        let Some(first) = saved.sessions.keys().next().cloned() else { break };
        saved.sessions.remove(&first);
    }
    save(&saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_each_level_lets_through() {
        for kind in ["read", "edit", "delete", "move", "search", "think", "execute", "fetch", "switch_mode", "other", ""] {
            assert!(!Access::Ask.allows(kind));
            assert!(Access::Full.allows(kind));
        }
        for kind in ["read", "edit", "delete", "move", "search", "think"] {
            assert!(Access::Edits.allows(kind), "{kind}");
        }
        for kind in ["execute", "fetch", "switch_mode", "other", ""] {
            assert!(!Access::Edits.allows(kind), "{kind}");
        }
    }

    #[test]
    fn auto_answers_prefer_allow_once() {
        let opts = [("a", "allow_always"), ("o", "allow_once"), ("r", "reject_once")];
        assert_eq!(auto_option(opts.iter().map(|(a, b)| (*a, *b))), Some("o"));
        assert_eq!(auto_option([("a", "allow_always"), ("r", "reject_once")]), Some("a"));
        assert_eq!(auto_option([("r", "reject_once")]), None);
    }

    #[test]
    fn agents_with_their_own_permission_modes() {
        assert!(agent_has_permission_modes(["default", "acceptEdits", "plan", "auto", "bypassPermissions"]));
        assert!(agent_has_permission_modes(["read-only", "auto", "full-access"]));
        assert!(agent_has_permission_modes(["default", "autoEdit", "yolo"]));
        // OpenCode's modes are about planning, not permissions.
        assert!(!agent_has_permission_modes(["build", "plan"]));
        assert!(!agent_has_permission_modes([]));
    }

    #[test]
    fn saved_form() {
        let mut s = Saved::default();
        s.projects.insert("/p".into(), Access::Edits);
        s.sessions.insert("x".into(), Access::Full);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, r#"{"projects":{"/p":"edits"},"sessions":{"x":"full"}}"#);
        let back: Saved = serde_json::from_str(r#"{"projects":{"/p":"ask"}}"#).unwrap();
        assert_eq!(back.projects["/p"], Access::Ask);
        assert!(back.sessions.is_empty());
    }
}
