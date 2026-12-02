//! What a conversation is made of: turns, tool calls, plans, and the
//! requests still waiting on the agent.

use super::*;

/// How the built-in browser server is recorded when you turn it off.
pub(crate) const BUILTIN_BROWSER: &str = "builtin:gx-browser";

pub(crate) const FADE: usize = 28;

/// Code blocks and diffs longer than this many lines start folded, showing
/// the first `FOLD_PREVIEW`.
pub(crate) const FOLD_AT: usize = 14;
pub(crate) const FOLD_PREVIEW: usize = 8;
/// Expansion keys for folded diffs and code blocks, above the ranges steps use.
pub(crate) const DIFF_FOLD: usize = 2_000_000;
pub(crate) const CODE_FOLD: usize = 3_000_000;

pub(crate) enum Pending {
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

pub(crate) struct ToolCall {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) raw: Value,
    pub(crate) title: String,
    pub(crate) status: String,
    pub(crate) details: Vec<String>,
    /// Images and files it returned.
    pub(crate) media: Vec<media::Media>,
}

impl ToolCall {
    /// Whether its media is what it was for, like a generated image, rather
    /// than something the agent looked at.
    pub(crate) fn makes_media(&self) -> bool {
        let name = format!("{} {}", self.name, self.title).to_lowercase().replace(['_', '-'], " ");
        ["image generation", "imagegen", "image gen", "generate image", "generate video"].iter().any(|n| name.contains(n))
    }
}

pub(crate) enum Item {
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

pub(crate) struct PlanEntry {
    pub(crate) content: String,
    pub(crate) status: String,
}

#[derive(Clone)]
pub(crate) struct AskOption {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: String,
}

pub(crate) struct Turn {
    pub(crate) prompt: String,
    pub(crate) attachments: Vec<Attachment>,
    pub(crate) items: Vec<Item>,
    pub(crate) running: bool,
    pub(crate) expanded: Vec<usize>,
    /// What its replies' images and videos have loaded.
    pub(crate) media: media::Cache,
    /// Why the agent stopped early (cancelled, ran out of tokens…), if it did.
    pub(crate) stopped: Option<String>,
    /// When it was sent here, and when the agent finished it (replayed turns
    /// have neither end).
    pub(crate) started: Instant,
    pub(crate) ended: Option<Instant>,
    /// The files before and after it, so its changes can be shown and undone.
    pub(crate) checkpoint: TurnCheckpoint,
}

/// A turn's checkpoints (see `crate::checkpoints`).
#[derive(Clone, Default)]
pub(crate) struct TurnCheckpoint {
    pub(crate) before: Option<String>,
    pub(crate) after: Option<String>,
    /// What changed between the two, once worked out.
    pub(crate) files: Option<Vec<crate::checkpoints::FileChange>>,
    /// While its changes are undone: the files from just before the undo.
    pub(crate) undone: Option<String>,
}

impl Turn {
    pub(crate) fn new(prompt: String, running: bool) -> Self {
        Self { prompt, attachments: Vec::new(), items: Vec::new(), running, expanded: Vec::new(), media: Default::default(), stopped: None, started: Instant::now(), ended: None, checkpoint: Default::default() }
    }

    pub(crate) fn push_replayed_prompt(&mut self, content: &Value) {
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

    pub(crate) fn toggle(&mut self, key: usize) {
        if let Some(pos) = self.expanded.iter().position(|k| *k == key) {
            self.expanded.remove(pos);
        } else {
            self.expanded.push(key);
        }
    }
    pub(crate) fn is_expanded(&self, key: usize) -> bool {
        self.expanded.contains(&key)
    }
}

#[derive(Clone)]
pub(crate) struct ModelOption {
    pub(crate) value: String,
    pub(crate) name: String,
    pub(crate) group: Option<String>,
}

/// A select-style config option the agent offers, like reasoning effort.
pub(crate) struct ConfigSelect {
    pub(crate) id: String,
    pub(crate) current: Option<String>,
    /// (value, name)
    pub(crate) options: Vec<(String, String)>,
}

impl ConfigSelect {
    pub(crate) fn parse(opt: &Value) -> Option<ConfigSelect> {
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

    pub(crate) fn current_name(&self) -> Option<&str> {
        let c = self.current.as_deref()?;
        Some(self.options.iter().find(|(v, _)| v == c).map(|(_, n)| n.as_str()).unwrap_or(c))
    }
}

#[derive(Clone)]
pub(crate) struct ModeOption {
    pub(crate) value: String,
    pub(crate) name: String,
    pub(crate) description: String,
}

/// A chip in the prompt: its text token, and what it stands for.
#[derive(Clone)]
pub(crate) struct Mention {
    pub(crate) token: String,
    pub(crate) kind: Kind,
    /// A file or folder's absolute path, or a chat's title.
    pub(crate) target: String,
    /// A chat's transcript.
    pub(crate) text: Option<String>,
}

pub(crate) struct SessionRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) updated: Option<String>,
}

/// Text picked out of the conversation for the next message to quote.
pub(crate) struct Quote {
    pub(crate) turn: usize,
    pub(crate) span: (select::Place, select::Place),
    pub(crate) text: String,
}

pub(crate) enum Status {
    NeedsFolder,
    Starting,
    Ready,
    /// The agent wants you to log in before it starts a session.
    NeedsAuth(String),
    Failed(String),
}
