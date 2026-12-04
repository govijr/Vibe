//! Folding what the agent streams (`session/update`) into the conversation.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::{format::*, model::*, Conversation, Event};
use crate::{
    compose::{self, Kind},
    media,
};

impl Conversation {
    pub fn read_config(&mut self, result: &Value) {
        // Older agents list modes separately from config options.
        if let Some(modes) = result["modes"]["availableModes"].as_array() {
            if self.modes.is_empty() || self.legacy_modes {
                self.legacy_modes = true;
                self.modes = modes
                    .iter()
                    .filter_map(|m| {
                        Some(ModeOption {
                            value: m["id"].as_str()?.to_string(),
                            name: m["name"].as_str().unwrap_or_default().to_string(),
                            description: m["description"].as_str().unwrap_or_default().to_string(),
                        })
                    })
                    .collect();
                self.mode = result["modes"]["currentModeId"].as_str().map(str::to_string);
            }
        }
        // Older agents list models separately too, set with `session/set_model`.
        if let Some(list) = result["models"]["availableModels"].as_array() {
            if self.models.is_empty() || self.legacy_models {
                let mut models = Vec::new();
                for m in list {
                    let Some(id) = m["modelId"].as_str() else { continue };
                    let name = m["name"].as_str().unwrap_or(id);
                    push_model(&mut models, &json!({"value": id, "name": name}), None);
                }
                if !models.is_empty() {
                    self.legacy_models = true;
                    self.models = models;
                    self.model = result["models"]["currentModelId"].as_str().map(str::to_string);
                }
            }
        }
        let Some(options) = result["configOptions"].as_array() else { return };
        for opt in options {
            if opt["id"].as_str() == Some("mode") || opt["category"].as_str() == Some("mode") {
                let modes: Vec<ModeOption> = opt["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| {
                        Some(ModeOption {
                            value: m["value"].as_str()?.to_string(),
                            name: m["name"].as_str().unwrap_or_default().to_string(),
                            description: m["description"].as_str().unwrap_or_default().to_string(),
                        })
                    })
                    .collect();
                if !modes.is_empty() {
                    self.modes = modes;
                    self.legacy_modes = false;
                }
                self.mode = opt["currentValue"].as_str().map(str::to_string);
                continue;
            }
            let id = opt["id"].as_str().unwrap_or_default();
            if opt["category"].as_str() == Some("thought_level") || matches!(id, "effort" | "reasoning_effort" | "thought_level") {
                self.effort = ConfigSelect::parse(opt);
                continue;
            }
            if id != "model" {
                continue;
            }
            self.model = opt["currentValue"].as_str().map(str::to_string);
            let mut models = Vec::new();
            for entry in opt["options"].as_array().into_iter().flatten() {
                if let Some(group) = entry["options"].as_array() {
                    let group_name = entry["name"].as_str().or(entry["group"].as_str()).map(str::to_string);
                    for m in group {
                        push_model(&mut models, m, group_name.clone());
                    }
                } else {
                    push_model(&mut models, entry, None);
                }
            }
            if !models.is_empty() {
                self.models = models;
                self.legacy_models = false;
            }
        }
    }

    pub fn current_turn(&mut self) -> &mut Turn {
        if self.turns.is_empty() {
            self.turns.push(Turn::new(String::new(), !self.replaying));
        }
        self.turns.last_mut().unwrap()
    }

    /// Fold a `session/update` into the conversation. `renamed` holds the
    /// titles you gave conversations, which win over the agent's.
    pub fn apply_update(&mut self, u: &Value, renamed: &HashMap<String, String>) {
        if u.get("configOptions").is_some() {
            self.read_config(u);
        }
        let kind = u["sessionUpdate"].as_str().unwrap_or_default();
        let text = u["content"]["text"].as_str().unwrap_or_default();
        let msg_id = u["messageId"].as_str().map(str::to_string);
        let replaying = self.replaying;
        match kind {
            "user_message_chunk" => {
                if !replaying {
                    return;
                }
                let same = msg_id.is_some() && msg_id == self.last_user_msg;
                let continues = same || (msg_id.is_none() && self.turns.last().is_some_and(|t| t.items.is_empty()));
                if !continues {
                    self.turns.push(Turn::new(String::new(), false));
                }
                self.current_turn().push_replayed_prompt(&u["content"]);
                self.last_user_msg = msg_id;
            }
            // Start-up chatter (config warnings) before anything was asked, and
            // the rest of that message: left out.
            "agent_message_chunk" if self.muted_msg.is_some() && self.muted_msg == msg_id => {}
            "agent_message_chunk" if self.agent.is_startup_noise(text) && self.turns.iter().all(|t| t.prompt.trim().is_empty() && t.attachments.is_empty()) => {
                self.muted_msg = msg_id.clone();
            }
            "agent_message_chunk" if self.agent.is_notice(text) => {
                if !replaying {
                    self.events.push(Event::Flash(clip(text, 220)));
                }
            }
            "agent_message_chunk" if u["content"]["type"].as_str().is_some_and(|t| t != "text") => {
                if let Some(media) = media::Media::from_content(&u["content"]) {
                    self.current_turn().items.push(Item::Media(media));
                }
            }
            // Some models (DeepSeek through some routers) interleave reasoning
            // and reply deltas, so the reply and the thinking each keep growing
            // in one place until a tool call or other item ends the run,
            // instead of a new block at every switch.
            "agent_message_chunk" => {
                let turn = self.current_turn();
                let target = turn.items.iter_mut().rev().take_while(|i| matches!(i, Item::Text { .. } | Item::Thought { .. })).find_map(|i| match i {
                    Item::Text { id, text, shown } => Some((id, text, shown)),
                    _ => None,
                });
                match target {
                    Some((id, t, shown)) if *id == msg_id || msg_id.is_none() => {
                        t.push_str(text);
                        if replaying {
                            *shown = t.len();
                        }
                    }
                    _ => turn.items.push(Item::Text {
                        id: msg_id,
                        text: text.to_string(),
                        shown: if replaying { text.len() } else { 0 },
                    }),
                }
            }
            "agent_thought_chunk" => {
                let turn = self.current_turn();
                let target = turn.items.iter_mut().rev().take_while(|i| matches!(i, Item::Text { .. } | Item::Thought { .. })).find_map(|i| match i {
                    Item::Thought { text } => Some(text),
                    _ => None,
                });
                match target {
                    Some(t) => t.push_str(text),
                    None => turn.items.push(Item::Thought { text: text.to_string() }),
                }
            }
            "tool_call" | "tool_call_update" => {
                let tool_id = u["toolCallId"].as_str().unwrap_or_default().to_string();
                let turn = self.current_turn();
                let existing = turn.items.iter_mut().find_map(|i| match i {
                    Item::Tool(t) if t.id == tool_id => Some(t),
                    _ => None,
                });
                let tool = match existing {
                    Some(t) => t,
                    None => {
                        turn.items.push(Item::Tool(ToolCall {
                            id: tool_id.clone(),
                            name: String::new(),
                            raw: Value::Null,
                            title: String::new(),
                            status: "pending".into(),
                            details: Vec::new(),
                            media: Vec::new(),
                        }));
                        match turn.items.last_mut() {
                            Some(Item::Tool(t)) => t,
                            _ => unreachable!(),
                        }
                    }
                };
                if let Some(name) = u["name"].as_str() {
                    tool.name = name.to_string();
                }
                if let Some(input) = u.get("rawInput").filter(|v| !v.is_null()) {
                    tool.raw = input.clone();
                    let d = summarize_input(input);
                    if !d.is_empty() {
                        tool.details = d;
                    }
                }
                if let Some(title) = u["title"].as_str() {
                    tool.title = describe_tool(title, &tool.raw);
                } else if tool.title.is_empty() {
                    tool.title = describe_tool(u["kind"].as_str().unwrap_or("Working"), &tool.raw);
                }
                if let Some(status) = u["status"].as_str() {
                    tool.status = status.to_string();
                }
                let mut diffs = Vec::new();
                // fx reports edits through the tool's arguments rather than diff content.
                // Agents that send real diff content (OpenCode) don't need this.
                let has_diff_content = u["content"].as_array().is_some_and(|c| c.iter().any(|x| x["type"] == "diff"));
                if tool.status == "completed" && !has_diff_content {
                    if let Some(edit) = edit_from_input(&tool.name, &tool.raw) {
                        diffs.push(edit);
                    }
                }
                let mut texts = Vec::new();
                let mut found = Vec::new();
                for c in u["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("diff") => diffs.push((
                            c["path"].as_str().unwrap_or_default().to_string(),
                            c["oldText"].as_str().unwrap_or_default().to_string(),
                            c["newText"].as_str().unwrap_or_default().to_string(),
                        )),
                        Some("content") => {
                            if let Some(t) = c["content"]["text"].as_str() {
                                texts.push(t.to_string());
                            }
                            found.extend(media::Media::from_content(&c["content"]));
                        }
                        _ => {}
                    }
                }
                // Each update has all of the tool's content so far.
                if !found.is_empty() {
                    tool.media = found;
                }
                if !texts.is_empty() {
                    let joined = texts.join("\n");
                    let mut lines: Vec<String> = joined.lines().take(14).map(|l| clip(l, 140)).collect();
                    if joined.lines().count() > 14 {
                        lines.push("…".into());
                    }
                    tool.details.extend(lines);
                }
                for (path, old, new) in diffs {
                    let slot = turn.items.iter_mut().find_map(|i| match i {
                        Item::Diff { tool_id: t, path: p, old, new } if *t == tool_id && *p == path => Some((old, new)),
                        _ => None,
                    });
                    match slot {
                        Some((o, n)) => {
                            *o = old;
                            *n = new;
                        }
                        None => turn.items.push(Item::Diff { tool_id: tool_id.clone(), path, old, new }),
                    }
                }
            }
            "available_commands_update" => {
                self.commands = u["availableCommands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        Some(compose::Command {
                            name: c["name"].as_str()?.to_string(),
                            description: c["description"].as_str().unwrap_or_default().to_string(),
                            hint: c["input"]["hint"].as_str().map(str::to_string),
                            kind: Kind::Command,
                            path: None,
                        })
                    })
                    .collect();
            }
            "config_option_update" => {
                self.read_config(u);
            }
            "current_mode_update" => {
                if let Some(m) = u["currentModeId"].as_str() {
                    self.mode = Some(m.to_string());
                }
            }
            "plan" => {
                let entries: Vec<PlanEntry> = u["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| PlanEntry {
                        content: e["content"].as_str().unwrap_or_default().to_string(),
                        status: e["status"].as_str().unwrap_or("pending").to_string(),
                    })
                    .collect();
                let turn = self.current_turn();
                // Each update is the whole plan: replace it where it first appeared.
                match turn.items.iter_mut().find(|i| matches!(i, Item::Plan(_))) {
                    Some(slot) => *slot = Item::Plan(entries),
                    None => turn.items.push(Item::Plan(entries)),
                }
            }
            "usage_update" => {
                if let (Some(used), Some(size)) = (u["used"].as_u64(), u["size"].as_u64()) {
                    self.context = Some((used, size));
                }
            }
            "session_info_update" => {
                let renamed = self.session_id.as_ref().and_then(|id| renamed.get(id));
                if let Some(title) = renamed.cloned().or(u["title"].as_str().map(str::to_string)) {
                    self.title = Some(title);
                }
            }
            _ => {}
        }
    }
}
