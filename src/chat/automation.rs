//! Structured chat operations and dispatch to the workspace's native tools.

use std::sync::{Arc, atomic::AtomicBool, mpsc};

use super::*;
use crate::automation::{Outcome, Result, string};
use crate::docks::Tool;

fn preview(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl Gx {
    pub(crate) fn automation_chat(&mut self, method: &str, params: &Value, cx: &mut Context<Self>) -> Result<Value> {
        let conv = &self.conv;
        if params["expected_session"].as_str().is_some_and(|id| conv.session_id.as_deref() != Some(id))
            || params["expected_agent"].as_str().is_some_and(|id| conv.agent.id() != id)
        {
            return Err("The desktop conversation changed. Reopen it from the list.".into());
        }
        let ready =
            matches!(conv.status, Status::Ready) && conv.session_id.is_some() && !self.busy();
        Ok(match method {
            "chat_status" => {
                let (status, message) = match &conv.status {
                    Status::NeedsFolder => ("needs_folder", None),
                    Status::Starting => ("starting", None),
                    Status::Ready => ("ready", None),
                    Status::NeedsAuth(message) => ("needs_auth", Some(message)),
                    Status::Failed(message) => ("failed", Some(message)),
                };
                let approvals = conv.turns.iter().enumerate().flat_map(|(turn, entry)| {
                    entry.items.iter().enumerate().filter_map(move |(item, entry)| {
                        let Item::Ask { request_id, title, options, chosen: None, .. } = entry else { return None };
                        Some(json!({"id": request_id.to_string(), "turn": turn, "item": item, "title": title,
                            "options": options.iter().map(|option| json!({"id": option.id, "label": option.name})).collect::<Vec<_>>()}))
                    })
                }).collect::<Vec<_>>();
                json!({
                    "status": status, "message": message, "ready": ready, "busy": self.busy(),
                    "agent": conv.agent.label(), "agent_id": conv.agent.id(), "model": conv.model, "mode": conv.mode,
                    "modes": conv.modes.iter().map(|mode| json!({"id": mode.value, "name": mode.name, "description": mode.description})).collect::<Vec<_>>(),
                    "effort": conv.effort.as_ref().map(|e| json!({"current": e.current, "options": e.options})),
                    "models": conv.models.iter().map(|model| json!({"id": model.value, "name": model.name})).collect::<Vec<_>>(),
                    "session": conv.session_id, "turns": conv.turns.len(), "approvals": approvals.len(), "pending_approvals": approvals
                })
            }
            "chat_approve" => {
                let turn = params["turn"].as_u64().ok_or("Missing turn")? as usize;
                let item = params["item"].as_u64().ok_or("Missing item")? as usize;
                let option = string(params, "option")?;
                let approval = string(params, "approval")?;
                let Some(Item::Ask { request_id, options, chosen: None, .. }) = conv.turns.get(turn).and_then(|turn| turn.items.get(item)) else {
                    return Err("That approval is no longer pending.".into());
                };
                if request_id.to_string() != approval || !options.iter().any(|choice| choice.id == option) {
                    return Err("That approval or choice is no longer available.".into());
                }
                self.answer_permission(turn, item, option.into());
                json!({"resolved": true})
            }
            "chat_send" => {
                let text = string(params, "text")?.trim();
                if text.is_empty() || !ready {
                    return Err("Provide a non-empty prompt to an idle, ready conversation.".into());
                }
                let index = conv.turns.len();
                self.send(text.into(), text.into(), Vec::new(), cx);
                json!({"turn": index})
            }
            "chat_cancel" => {
                let busy = self.busy();
                self.cancel();
                json!({"cancellation_requested": busy})
            }
            "chat_new" => {
                if !ready {
                    return Err(
                        "Wait for the current conversation to become idle and ready.".into(),
                    );
                }
                self.start_new_conversation();
                json!({"starting": true})
            }
            "chat_agents" => json!({"agents": Agent::all().iter().map(|agent| json!({
                "id": agent.id(), "name": agent.label()
            })).collect::<Vec<_>>()}),
            "chat_agent" => {
                let id = string(params, "agent")?;
                if self.busy() || matches!(conv.status, Status::NeedsFolder) {
                    return Err("Select an idle conversation in an open workspace.".into());
                }
                let agent = Agent::from_id(id).ok_or("Select an agent ID from chat_agents.")?;
                self.set_agent(agent);
                json!({"agent": self.conv.agent.id()})
            }
            "chat_mode" => {
                let mode = string(params, "mode")?;
                if !ready || !conv.modes.iter().any(|option| option.value == mode) {
                    return Err(
                        "Select a mode from chat_status in an idle, ready conversation.".into(),
                    );
                }
                self.set_mode(mode.into());
                json!({"requested": mode})
            }
            "chat_model" => {
                let model = string(params, "model")?;
                if !ready || !conv.models.iter().any(|option| option.value == model) {
                    return Err(
                        "Select a model from chat_status in an idle, ready conversation.".into(),
                    );
                }
                self.set_model(model.into());
                json!({"requested": model})
            }
            "chat_effort" => {
                let effort = string(params, "effort")?;
                if !ready
                    || !conv
                        .effort
                        .as_ref()
                        .is_some_and(|e| e.options.iter().any(|(id, _)| id == effort))
                {
                    return Err(
                        "Select an effort from chat_status in an idle, ready conversation.".into(),
                    );
                }
                self.set_effort(effort.into());
                json!({"requested": effort})
            }
            "chat_transcript" => {
                let total = conv.turns.len();
                let limit = params["limit"].as_u64().unwrap_or(5).clamp(1, 10) as usize;
                let offset = params["offset"]
                    .as_u64()
                    .map(|n| n as usize)
                    .unwrap_or(total.saturating_sub(limit));
                let turns = conv.turns.iter().enumerate().skip(offset).take(limit).map(|(index, turn)| {
                    let items = turn.items.iter().rev().filter_map(|item| match item {
                        Item::Text { text, .. } => Some(json!({"kind": "text", "text": preview(text, 4000)})),
                        Item::Tool(tool) => Some(json!({"kind": "tool", "id": tool.id, "title": tool.title, "status": tool.status})),
                        Item::Ask { title, chosen, .. } => Some(json!({"kind": "approval", "title": title, "answered": chosen.is_some()})),
                        Item::Notice(text) => Some(json!({"kind": "notice", "text": preview(text, 2000)})),
                        _ => None,
                    }).take(16).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>();
                    json!({"turn": index, "prompt": preview(&turn.prompt, 8000), "running": turn.running, "stopped": turn.stopped, "items": items})
                }).collect::<Vec<_>>();
                json!({"offset": offset, "total": total, "turns": turns})
            }
            _ => return Err(format!("Unknown chat operation {method}")),
        })
    }

    pub(crate) fn automation_tools(
        &mut self,
        method: &str,
        params: &Value,
        cancelled: &Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Result<Outcome> {
        if matches!(self.conv.status, Status::NeedsFolder) {
            return Err("Open a project in this workspace first.".into());
        }
        if self.remote_host.is_some() {
            return Err("IDE tool automation currently requires a local workspace.".into());
        }
        let value = match method {
            "panel_set" => {
                let panel = string(params, "panel")?;
                let (tool, tab) = match panel {
                    "files" => (Tool::Workbench, Some(workbench::Tab::Files)),
                    "changes" => (Tool::Workbench, Some(workbench::Tab::Changes)),
                    "terminal" => (Tool::Terminal, None),
                    "browser" => (Tool::Browser, None),
                    _ => return Err(format!("Unknown panel {panel}")),
                };
                let selected = tab.is_none_or(|tab| self.bench.tab == Some(tab));
                if params["visible"] == true {
                    match tab {
                        Some(tab) => self.open_workbench(tab, cx),
                        None if tool == Tool::Terminal => self.open_terminal(),
                        None => self.open_browser(None),
                    }
                } else if selected {
                    self.close_tool(tool);
                }
                json!({"panel": panel, "visible": self.tool_visible(tool) && tab.is_none_or(|tab| self.bench.tab == Some(tab))})
            }
            "browser_state" => json!({
                "url": self.browser.tab.url, "title": self.browser.tab.title,
                "loading": self.browser.tab.loading, "visible": self.tool_visible(Tool::Browser),
                "paused": self.browser.agent_paused
            }),
            "browser_tabs" | "browser_new_tab" | "browser_focus_tab" | "browser_close_tab" => {
                if self.browser.agent_paused || !self.builtin_browser_on() {
                    return Err(
                        "Browser automation is disabled or paused for this workspace.".into(),
                    );
                }
                let result = self.browser.automation_tabs(method, params)?;
                if matches!(method, "browser_new_tab" | "browser_focus_tab") {
                    self.open_browser(None);
                }
                result
            }
            "editor_show_chat" => {
                self.show_conversation_with_tabs();
                json!({"showing_chat": self.bench.doc.is_none()})
            }
            "terminal_open" | "terminal_focus" | "terminal_close" | "terminal_start"
            | "terminal_split" | "terminal_interrupt" | "terminal_list" | "terminal_read" => {
                self.automation_terminal(method, params)?
            }
            "run_list" | "run_stop" => self.automation_run(method, params)?,
            op if op.starts_with("editor_")
                || op.starts_with("git_")
                || op.starts_with("files_") =>
            {
                return self.automation_workbench(op, params, cancelled, cx);
            }
            _ => {
                let (reply, rx) = mpsc::channel();
                let call = browser_mcp::Call {
                    tool: method.into(),
                    args: params.clone(),
                    reply,
                    cancelled: cancelled.clone(),
                };
                if method.starts_with("browser_") {
                    if self.browser.agent_paused || !self.builtin_browser_on() {
                        return Err(
                            "Browser automation is disabled or paused for this workspace.".into(),
                        );
                    }
                    if !self.shown {
                        return Err("Show the workspace before operating its browser.".into());
                    }
                    if !self.tool_visible(Tool::Browser) {
                        self.open_browser(None);
                    }
                    self.browser.enqueue(vec![call]);
                } else if method.starts_with("run_") {
                    self.handle_run_call(call);
                } else if method.starts_with("terminal_") {
                    self.handle_terminal_call(call);
                } else {
                    return Err(format!("Unknown workspace operation {method}"));
                }
                crate::wake::poke();
                return Ok(Outcome::Tool(rx));
            }
        };
        crate::wake::poke();
        Ok(value.into())
    }
}
