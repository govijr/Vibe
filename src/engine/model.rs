//! What a conversation is made of: turns, tool calls, plans, the agent's
//! settings, and the requests still waiting on the agent.

use std::{collections::HashSet, time::Instant};

use serde_json::Value;

use crate::{
    compose::{self, Attachment},
    media, session,
};

pub enum Pending {
    Init,
    NewSession,
    List { cursors: HashSet<String> },
    Load,
    Prompt,
    /// The model and effort from before, for when the agent says no.
    SetModel { model: Option<String>, effort: Option<String> },
    /// Putting a reopened conversation back on what it was using.
    RestoreChoice { session: String, step: session::Step },
    SetMode,
    Delete,
    Authenticate,
    /// A side task's session (see `side_task`), its prompt, and deleting it.
    SideNew,
    SidePrompt,
    SideDelete,
}

pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub raw: Value,
    pub title: String,
    pub status: String,
    pub details: Vec<String>,
    /// Images and files it returned.
    pub media: Vec<media::Media>,
}

impl ToolCall {
    /// Whether its media is what it was for, like a generated image, rather
    /// than something the agent looked at.
    pub fn makes_media(&self) -> bool {
        let name = format!("{} {}", self.name, self.title).to_lowercase().replace(['_', '-'], " ");
        ["image generation", "imagegen", "image gen", "generate image", "generate video"].iter().any(|n| name.contains(n))
    }
}

pub enum Item {
    Text { id: Option<String>, text: String, shown: usize },
    Media(media::Media),
    Thought { text: String },
    Tool(ToolCall),
    Diff { tool_id: String, path: String, old: String, new: String },
    /// `auto`: answered by the conversation's access level, not by you.
    Ask { request_id: Value, title: String, options: Vec<AskOption>, chosen: Option<String>, auto: bool },
    Notice(String),
    Plan(Vec<PlanEntry>),
}

pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

#[derive(Clone)]
pub struct AskOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

pub struct Turn {
    pub prompt: String,
    pub attachments: Vec<Attachment>,
    pub items: Vec<Item>,
    pub running: bool,
    pub expanded: Vec<usize>,
    /// What its replies' images and videos have loaded.
    pub media: media::Cache,
    /// Why the agent stopped early (cancelled, ran out of tokens…), if it did.
    pub stopped: Option<String>,
    /// When it was sent here, and when the agent finished it (replayed turns
    /// have neither end).
    pub started: Instant,
    pub ended: Option<Instant>,
    /// The files before and after it, so its changes can be shown and undone.
    pub checkpoint: TurnCheckpoint,
}

/// A turn's checkpoints (see `crate::checkpoints`).
#[derive(Clone, Default)]
pub struct TurnCheckpoint {
    pub before: Option<String>,
    pub after: Option<String>,
    /// What changed between the two, once worked out.
    pub files: Option<Vec<crate::checkpoints::FileChange>>,
    /// While its changes are undone: the files from just before the undo.
    pub undone: Option<String>,
}

impl Turn {
    pub fn new(prompt: String, running: bool) -> Self {
        Self { prompt, attachments: Vec::new(), items: Vec::new(), running, expanded: Vec::new(), media: Default::default(), stopped: None, started: Instant::now(), ended: None, checkpoint: Default::default() }
    }

    pub fn push_replayed_prompt(&mut self, content: &Value) {
        if content["type"] == "image" {
            compose::restore_prompt_images(&mut self.prompt, &mut self.attachments);
            let mime_type = content["mimeType"].as_str().unwrap_or_default();
            let data = content["data"].as_str().unwrap_or_default();
            match Attachment::from_image_data(mime_type, data, self.attachments.len() + 1) {
                Some(image) => self.attachments.push(image),
                None => self.prompt.push_str("[Image unavailable]"),
            }
        } else if let Some(text) = content["text"].as_str() {
            self.prompt.push_str(text);
        }
    }

    pub fn toggle(&mut self, key: usize) {
        if let Some(pos) = self.expanded.iter().position(|k| *k == key) {
            self.expanded.remove(pos);
        } else {
            self.expanded.push(key);
        }
    }
    pub fn is_expanded(&self, key: usize) -> bool {
        self.expanded.contains(&key)
    }
}

#[derive(Clone)]
pub struct ModelOption {
    pub value: String,
    pub name: String,
    pub group: Option<String>,
}

/// A select-style config option the agent offers, like reasoning effort.
pub struct ConfigSelect {
    pub id: String,
    pub current: Option<String>,
    /// (value, name)
    pub options: Vec<(String, String)>,
}

impl ConfigSelect {
    pub fn parse(opt: &Value) -> Option<ConfigSelect> {
        let id = opt["id"].as_str()?.to_string();
        let options: Vec<(String, String)> = opt["options"]
            .as_array()?
            .iter()
            .filter_map(|o| {
                let v = o["value"].as_str()?;
                Some((v.to_string(), o["name"].as_str().unwrap_or(v).to_string()))
            })
            .collect();
        (!options.is_empty()).then(|| ConfigSelect { id, current: opt["currentValue"].as_str().map(str::to_string), options })
    }

    pub fn current_name(&self) -> Option<&str> {
        let c = self.current.as_deref()?;
        Some(self.options.iter().find(|(v, _)| v == c).map(|(_, n)| n.as_str()).unwrap_or(c))
    }
}

#[derive(Clone)]
pub struct ModeOption {
    pub value: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SessionRow {
    /// The id of the agent that has this conversation.
    #[serde(default)]
    pub agent: String,
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub updated: Option<String>,
}

pub enum Status {
    NeedsFolder,
    Starting,
    Ready,
    /// The agent wants you to log in before it starts a session.
    NeedsAuth(String),
    Failed(String),
}
