//! One-off prompts in a throwaway session on the conversation's agent,
//! such as writing a commit message. They reuse the agent you're logged
//! in to, so there's no API key to set up.
//!
//! The side session never shows in the conversation or in its history:
//! its updates are collected here, the agent may not use tools in it (every
//! permission request is turned down), and it's deleted (or hidden, for
//! agents that can't delete) once its answer is in.

use super::*;

/// Prompts that start with this are gx's own; their sessions stay out of
/// the history even if deleting them fails.
pub(crate) const SIDE_MARK: &str = "[gx]";

/// What a side task's answer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SideKind {
    CommitMessage,
}

pub(crate) struct SideTask {
    kind: SideKind,
    prompt: String,
    /// Known once the agent answers `session/new`.
    session: Option<String>,
    /// The reply so far.
    text: String,
}

impl Gx {
    /// Ask the agent `prompt` in a new, hidden session. The answer goes to
    /// the handler for `kind` (see `finish_side_task`).
    pub(crate) fn start_side_task(&mut self, kind: SideKind, prompt: String) -> Result<(), String> {
        if self.side_task.is_some() {
            return Err("Still working on the last one".into());
        }
        if !matches!(self.conv.status, Status::Ready) || self.conv.acp.is_none() {
            return Err(format!("{} isn't connected yet", self.conv.agent.label()));
        }
        self.side_task = Some(SideTask { kind, prompt: format!("{SIDE_MARK} {prompt}"), session: None, text: String::new() });
        // No MCP servers: the answer has to come from the prompt alone.
        self.conv.request("session/new", json!({"cwd": self.workspace.to_string_lossy(), "mcpServers": []}), Pending::SideNew);
        Ok(())
    }

    /// Whether a side task of `kind` is under way.
    pub(crate) fn side_task_running(&self, kind: SideKind) -> bool {
        self.side_task.as_ref().is_some_and(|t| t.kind == kind)
    }

    pub(crate) fn is_side_session(&self, id: Option<&str>) -> bool {
        id.is_some() && self.side_task.as_ref().and_then(|t| t.session.as_deref()) == id
    }

    /// The agent answered `session/new` for the side task: send its prompt.
    pub(crate) fn side_session_started(&mut self, result: &Value, error: Option<String>) {
        let session = result["sessionId"].as_str().map(str::to_string);
        let Some(task) = self.side_task.as_mut() else { return };
        match (error, session) {
            (None, Some(id)) => {
                task.session = Some(id.clone());
                let prompt = task.prompt.clone();
                self.conv.request("session/prompt", json!({"sessionId": id, "prompt": [{"type": "text", "text": prompt}]}), Pending::SidePrompt);
            }
            (error, _) => self.finish_side_task(Err(error.unwrap_or_else(|| "The agent didn't start a session".into()))),
        }
    }

    /// A `session/update` for the side session. Only its reply text counts.
    pub(crate) fn side_update(&mut self, update: &Value) {
        if update["sessionUpdate"] == "agent_message_chunk"
            && let (Some(task), Some(text)) = (self.side_task.as_mut(), update["content"]["text"].as_str())
        {
            task.text.push_str(text);
        }
    }

    /// The side prompt's turn ended.
    pub(crate) fn side_prompt_done(&mut self, result: &Value, error: Option<String>) {
        let Some(task) = self.side_task.as_ref() else { return };
        let outcome = match error {
            Some(e) => Err(e),
            None if task.text.trim().is_empty() => Err(match result["stopReason"].as_str() {
                Some("refusal") => "The agent declined".to_string(),
                _ => "The agent didn't answer".to_string(),
            }),
            None => Ok(task.text.clone()),
        };
        self.finish_side_task(outcome);
    }

    /// A permission request from the side session: always no.
    pub(crate) fn refuse_side_permission(&mut self, id: Value) {
        if let Some(acp) = self.conv.acp.as_mut() {
            acp.respond(id, json!({"outcome": {"outcome": "cancelled"}}));
        }
    }

    /// The agent went away: whatever was waiting on it fails.
    pub(crate) fn side_task_failed(&mut self, why: &str) {
        if self.side_task.is_some() {
            self.side_task.as_mut().and_then(|t| t.session.take());
            self.finish_side_task(Err(why.to_string()));
        }
    }

    fn finish_side_task(&mut self, outcome: Result<String, String>) {
        let Some(task) = self.side_task.take() else { return };
        if let Some(id) = task.session {
            self.discard_side_session(id);
        }
        match task.kind {
            SideKind::CommitMessage => self.commit_message_written(outcome),
        }
    }

    /// Delete the side session, or hide it where the agent can't delete.
    fn discard_side_session(&mut self, id: String) {
        if self.conv.can_delete_sessions {
            self.conv.request("session/delete", json!({"sessionId": id}), Pending::SideDelete);
        } else {
            self.hidden.push(id);
            save_state("hidden", &serde_json::to_string(&self.hidden).unwrap_or_default());
        }
    }
}
