use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::acp::{Acp, Agent, Incoming};

#[derive(Serialize, Deserialize)]
pub(super) struct Chat {
    pub id: String,
    pub project: String,
    pub agent: String,
    pub status: String,
    #[serde(skip)]
    pub(super) owner: Option<u64>,
    #[serde(skip)]
    pub(super) endpoint: Option<std::sync::mpsc::SyncSender<super::journal::Command>>,
    pub session: Option<String>,
    #[serde(default)]
    pub turns: Vec<Turn>,
    #[serde(skip)]
    acp: Option<Acp>,
    #[serde(skip)]
    pending: Option<u64>,
    #[serde(skip)]
    approvals: Vec<Approval>,
    #[serde(skip)]
    pub dirty: bool,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Turn {
    prompt: String,
    text: String,
    tools: Vec<Value>,
    #[serde(default)]
    thought: String,
    #[serde(default)]
    plan: Option<Value>,
}

#[derive(Serialize)]
struct Approval {
    id: String,
    request: Value,
    title: String,
    options: Vec<Value>,
}

impl Chat {
    pub fn start(id: String, project: String, cwd: &Path, agent: Agent) -> Result<Self, String> {
        let (acp, initialize) = launch(&agent, cwd)?;
        Ok(Self {
            id,
            project,
            agent: agent.id().into(),
            status: "starting".into(),
            owner: None,
            endpoint: None,
            session: None,
            turns: Vec::new(),
            acp: Some(acp),
            pending: Some(initialize),
            approvals: Vec::new(),
            dirty: true,
            error: None,
        })
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn restored(&mut self) {
        self.status = "archived".into();
        self.error = None;
    }

    pub fn reopen(&mut self, cwd: &Path) -> Result<Value, String> {
        if self.session.is_none() {
            return Err("This conversation has no agent session to reopen.".into());
        }
        if self.acp.is_some() || self.owner.is_some() {
            return Ok(json!({"id": self.id}));
        }
        let agent =
            Agent::from_id(&self.agent).ok_or("This conversation's agent is unavailable.")?;
        let (acp, pending) = launch(&agent, cwd)?;
        self.acp = Some(acp);
        self.pending = Some(pending);
        self.status = "starting".into();
        self.error = None;
        Ok(json!({"id": self.id}))
    }

    pub(super) fn replaceable(&self) -> bool {
        self.owner.is_none() && matches!(self.status.as_str(), "archived" | "failed" | "ready")
    }

    pub(super) fn take_idle_driver(&mut self) -> Option<Acp> {
        if !self.replaceable() {
            return None;
        }
        self.acp.take()
    }

    pub fn view(&self, offset: Option<u64>, detail: bool) -> Value {
        let offset = offset.unwrap_or_else(|| self.turns.len().saturating_sub(5) as u64);
        let approvals: Vec<_> = self
            .approvals
            .iter()
            .map(|ask| {
                json!({
                    "id": ask.id, "title": ask.title, "options": ask.options
                })
            })
            .collect();
        let mut view = json!({
            "id": self.id, "project": self.project, "agent": self.agent, "status": self.status,
            "session": self.session, "error": self.error, "title": self.turns.first().map(|turn| turn.prompt.chars().take(70).collect::<String>()),
            "pending_approvals": approvals, "total": self.turns.len()
        });
        if detail {
            view["offset"] = json!(offset);
            view["turns"] = json!(
                self.turns
                    .iter()
                    .skip(offset as usize)
                    .take(8)
                    .collect::<Vec<_>>()
            );
        }
        view
    }

    pub fn send(&mut self, text: &str) -> Result<Value, String> {
        if self.status != "ready" || text.trim().is_empty() || text.len() > 32_768 {
            return Err("Send up to 32 KiB of text to a ready session.".into());
        }
        if self.turns.len() >= 500 {
            return Err(
                "Start a new conversation. This session has reached its transcript limit.".into(),
            );
        }
        if let Some(endpoint) = &self.endpoint {
            endpoint
                .try_send(super::journal::Command::Prompt(text.to_owned()))
                .map_err(|_| "The agent is busy or disconnected.")?;
            self.status = "working".into();
            return Ok(json!({"accepted": true}));
        }
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        self.pending = Some(acp.request(
            "session/prompt",
            json!({
                "sessionId": self.session, "prompt": [{"type": "text", "text": text}]
            }),
        ));
        self.turns.push(Turn::new(text.to_owned()));
        self.status = "working".into();
        self.dirty = true;
        Ok(json!({"accepted": true}))
    }

    pub fn cancel(&mut self) -> Result<Value, String> {
        if self.status != "working" {
            return Err("No agent turn is running.".into());
        }
        if let Some(endpoint) = &self.endpoint {
            endpoint
                .try_send(super::journal::Command::Stop)
                .map_err(|_| "The agent is busy or disconnected.")?;
            return Ok(json!({"accepted": true}));
        }
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        acp.notify("session/cancel", json!({"sessionId": self.session}));
        Ok(json!({"accepted": true}))
    }

    pub fn approve(&mut self, id: &str, option: &str) -> Result<Value, String> {
        let index = self
            .approvals
            .iter()
            .position(|ask| ask.id == id && ask.options.iter().any(|choice| choice["id"] == option))
            .ok_or("That approval or choice is no longer available.")?;
        if let Some(endpoint) = &self.endpoint {
            let request = self.approvals[index].request.clone();
            endpoint
                .try_send(super::journal::Command::Approve(request, option.into()))
                .map_err(|_| "The agent is busy or disconnected.")?;
            self.approvals.remove(index);
            return Ok(json!({"resolved": true}));
        }
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        let ask = self.approvals.remove(index);
        acp.respond(
            ask.request,
            json!({"outcome": {"outcome": "selected", "optionId": option}}),
        );
        Ok(json!({"resolved": true}))
    }

    pub fn tick(&mut self, cwd: &Path) {
        let Some(acp) = self.acp.as_mut() else { return };
        for event in acp.drain() {
            let value = match event {
                Incoming::Closed(reason) => {
                    if let Some(turn) = self.turns.last_mut() {
                        append(&mut turn.text, &format!("\n{reason}"));
                    }
                    self.error = Some(reason);
                    self.status = "failed".into();
                    self.approvals.clear();
                    self.acp = None;
                    self.dirty = true;
                    return;
                }
                Incoming::Message(value) => value,
            };
            let request = value.get("id");
            let params = &value["params"];
            match value["method"].as_str() {
                Some("session/request_permission") => {
                    let Some(request) = request else { continue };
                    if params["sessionId"] != json!(self.session) || self.approvals.len() >= 32 {
                        acp.respond(request.clone(), json!({"outcome":{"outcome":"cancelled"}}));
                        continue;
                    }
                    record_approval(&mut self.approvals, request, params);
                }
                Some("session/update")
                    if self.status == "working" && params["sessionId"] == json!(self.session) =>
                {
                    let Some(turn) = self.turns.last_mut() else {
                        continue;
                    };
                    turn.update(&params["update"]);
                }
                Some(_) => {
                    if let Some(request) = request {
                        acp.respond_error(
                            request.clone(),
                            -32601,
                            "This host does not support that client action.",
                        );
                    }
                }
                None if self.pending.is_some() && value["id"].as_u64() == self.pending => {
                    self.pending = None;
                    if !value["error"].is_null() {
                        self.error = value["error"]["message"].as_str().map(str::to_owned);
                        if self.status == "working" {
                            self.status = "ready".into();
                        } else {
                            self.status = "failed".into();
                            self.acp = None;
                            self.approvals.clear();
                            self.dirty = true;
                            return;
                        }
                        if let Some(turn) = self.turns.last_mut() {
                            append(
                                &mut turn.text,
                                value["error"]["message"]
                                    .as_str()
                                    .unwrap_or("Agent request failed."),
                            );
                        }
                    } else if self.status == "starting" {
                        if let Some(session) = &self.session {
                            if value["result"]["agentCapabilities"]["loadSession"] != true {
                                self.error =
                                    Some("This agent does not support reopening sessions.".into());
                                self.status = "archived".into();
                                self.acp = None;
                                return;
                            }
                            self.status = "loading".into();
                            self.pending = Some(acp.request(
                                "session/load",
                                json!({"cwd": cwd, "mcpServers": [], "sessionId": session}),
                            ));
                        } else {
                            self.status = "opening".into();
                            self.pending = Some(
                                acp.request("session/new", json!({"cwd": cwd, "mcpServers": []})),
                            );
                        }
                    } else if self.status == "opening" {
                        self.session = value["result"]["sessionId"].as_str().map(str::to_owned);
                        if self.session.is_some() {
                            self.status = "ready".into();
                        } else {
                            self.error = Some("The agent did not return a session ID.".into());
                            self.status = "failed".into();
                            self.acp = None;
                            self.dirty = true;
                            return;
                        }
                    } else {
                        self.status = "ready".into();
                    }
                    for ask in self.approvals.drain(..) {
                        acp.respond(ask.request, json!({"outcome":{"outcome":"cancelled"}}));
                    }
                    self.dirty = true;
                }
                None => {}
            }
        }
    }
}

fn record_approval(approvals: &mut Vec<Approval>, request: &Value, params: &Value) {
    if approvals.len() >= 32 {
        return;
    }
    let options = params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .filter_map(|option| {
            Some(json!({"id": option["optionId"].as_str()?,
                            "label": option["name"].as_str()?, "kind": option["kind"]}))
        })
        .collect();
    approvals.push(Approval {
        id: super::identifier(),
        request: request.clone(),
        title: params["toolCall"]["title"]
            .as_str()
            .unwrap_or("Agent approval")
            .into(),
        options,
    });
}

impl Chat {
    pub(super) fn observe_approval(&mut self, request: &Value, params: &Value) {
        record_approval(&mut self.approvals, request, params);
    }

    pub(super) fn resolve_approval(&mut self, id: &Value) {
        self.approvals.retain(|ask| &ask.request != id);
    }

    pub(super) fn clear_approvals(&mut self) {
        self.approvals.clear();
    }
}

impl Chat {
    pub(super) fn attach(
        id: String,
        project: String,
        agent: String,
        session: String,
        owner: u64,
    ) -> Self {
        Self {
            id,
            project,
            agent,
            status: "ready".into(),
            owner: Some(owner),
            endpoint: None,
            session: Some(session),
            turns: Vec::new(),
            acp: None,
            pending: None,
            approvals: Vec::new(),
            dirty: true,
            error: None,
        }
    }

    pub(super) fn desktop_prompt(&mut self, text: String) {
        if self.turns.len() < 500 {
            self.turns.push(Turn::new(text));
        }
        self.status = "working".into();
        self.dirty = true;
    }

    pub(super) fn desktop_update(&mut self, update: &Value) {
        if let Some(turn) = self.turns.last_mut() {
            turn.update(update);
        }
    }
}

impl Turn {
    fn new(prompt: String) -> Self {
        Self {
            prompt,
            text: String::new(),
            tools: Vec::new(),
            thought: String::new(),
            plan: None,
        }
    }

    fn update(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    append(&mut self.text, text);
                }
            }
            Some("agent_thought_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    append(&mut self.thought, text);
                }
            }
            Some("plan") if update["entries"].to_string().len() <= 32768 => {
                self.plan = Some(update["entries"].clone());
            }
            Some("tool_call" | "tool_call_update") => {
                let id = &update["toolCallId"];
                if let Some(tool) = self.tools.iter_mut().find(|tool| tool["id"] == *id) {
                    for key in ["title", "status", "content", "locations"] {
                        if let Some(value) = update
                            .get(key)
                            .filter(|value| value.to_string().len() <= 32768)
                        {
                            tool[key] = value.clone();
                        }
                    }
                } else if self.tools.len() < 64 {
                    let mut tool =
                        json!({"id": id, "title": update["title"], "status": update["status"]});
                    for key in ["content", "locations"] {
                        if let Some(value) = update
                            .get(key)
                            .filter(|value| value.to_string().len() <= 32768)
                        {
                            tool[key] = value.clone();
                        }
                    }
                    self.tools.push(tool);
                }
            }
            _ => {}
        }
    }
}

fn launch(agent: &Agent, cwd: &Path) -> Result<(Acp, u64), String> {
    let (bin, args) = agent
        .find()
        .ok_or_else(|| agent.install_hint().to_owned())?;
    let mut acp = Acp::spawn(&bin, &args, &agent.env(), cwd).map_err(|e| e.to_string())?;
    let initialize = acp.request(
        "initialize",
        json!({
            "protocolVersion": 1, "clientCapabilities": {},
            "clientInfo": {"name": "Vibe Host", "version": env!("CARGO_PKG_VERSION")}
        }),
    );
    Ok((acp, initialize))
}

fn append(buffer: &mut String, text: &str) {
    let limit: usize = 128 * 1024;
    let mut count = text.len().min(limit.saturating_sub(buffer.len()));
    while !text.is_char_boundary(count) {
        count -= 1;
    }
    buffer.push_str(&text[..count]);
}
