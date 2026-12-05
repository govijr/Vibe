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
    /// Unix time of the last change, in seconds.
    #[serde(default)]
    pub updated: u64,
    /// Goes up on every change; clients compare it with what they have.
    #[serde(skip)]
    pub rev: u64,
    /// The agent's own slash commands, from `available_commands_update`.
    #[serde(default)]
    commands: Vec<Value>,
    /// The models, reasoning efforts and modes the agent offers, and which are on.
    #[serde(default)]
    pub(super) config: Value,
    /// Choices to apply, in order, once a new session opens.
    #[serde(skip)]
    wanted: Vec<(String, String)>,
    #[serde(skip)]
    config_pending: Option<u64>,
    /// Goes up whenever `config` changes.
    #[serde(skip)]
    pub(super) config_rev: u64,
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
    pub fn start(id: String, project: String, cwd: &Path, agent: Agent, wanted: Vec<(String, String)>) -> Result<Self, String> {
        let (acp, initialize) = launch(&agent, cwd)?;
        let mut chat = Self {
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
            updated: now(),
            rev: 1,
            commands: Vec::new(),
            config: Value::Null,
            wanted: Vec::new(),
            config_pending: None,
            config_rev: 0,
        };
        chat.wanted = wanted;
        Ok(chat)
    }

    /// Mark a change for the change feed.
    pub(super) fn touch(&mut self) {
        self.rev += 1;
        self.updated = now();
    }

    /// Still running or able to run a turn without reopening.
    pub(super) fn live(&self) -> bool {
        !matches!(self.status.as_str(), "archived" | "failed")
    }

    pub(super) fn title(&self) -> Option<String> {
        self.turns
            .first()
            .map(|turn| turn.prompt.chars().take(70).collect())
    }

    /// What a conversation list shows; a change here changes the list.
    pub(super) fn summary_key(&self) -> (String, usize, usize) {
        (self.status.clone(), self.turns.len(), self.approvals.len())
    }

    /// The transcript as Markdown, for `history.read`.
    pub(super) fn markdown(&self) -> String {
        let mut out = format!("# {}\n\n", self.title().unwrap_or_else(|| "Conversation".into()));
        for turn in &self.turns {
            out.push_str(&format!("## You\n\n{}\n\n", turn.prompt.trim()));
            if !turn.text.trim().is_empty() {
                out.push_str(&format!("## Agent\n\n{}\n\n", turn.text.trim()));
            }
        }
        out
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn restored(&mut self) {
        self.status = "archived".into();
        self.error = None;
        self.rev = 1;
    }

    /// An archived conversation for a session the desktop saved, ready
    /// for `reopen`.
    pub(super) fn resumable(id: String, project: String, agent: String, session: String) -> Self {
        Self {
            id,
            project,
            agent,
            status: "archived".into(),
            owner: None,
            endpoint: None,
            session: Some(session),
            turns: Vec::new(),
            acp: None,
            pending: None,
            approvals: Vec::new(),
            dirty: true,
            error: None,
            updated: now(),
            rev: 1,
            commands: Vec::new(),
            config: Value::Null,
            wanted: Vec::new(),
            config_pending: None,
            config_rev: 0,
        }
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
        self.touch();
        Ok(json!({"id": self.id}))
    }

    /// Started ahead of its first prompt, so its choices are known; no turns yet.
    pub(super) fn warm(&self) -> bool {
        self.turns.is_empty() && self.owner.is_none() && self.acp.is_some()
            && matches!(self.status.as_str(), "starting" | "opening" | "loading" | "ready")
    }

    /// Stop a warm conversation's agent nobody used.
    pub(super) fn cool(&mut self) {
        self.acp = None;
        self.pending = None;
        self.status = "archived".into();
        self.touch();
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
            "session": self.session, "error": self.error, "title": self.title(),
            "pending_approvals": approvals, "total": self.turns.len(),
            "rev": self.rev, "updated": self.updated, "live": self.live()
        });
        view["config"] = self.config.clone();
        if detail {
            view["commands"] = json!(self.commands);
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

    /// Turns from `from` on, for clients that already have the ones before.
    pub fn view_from(&self, from: u64) -> Value {
        let from = from.min(self.turns.len() as u64);
        let mut view = self.view(Some(from), false);
        view["offset"] = json!(from);
        view["commands"] = json!(self.commands);
        view["turns"] = json!(self.turns.iter().skip(from as usize).take(50).collect::<Vec<_>>());
        view
    }

    /// Send a prompt. `extra` is attached context (skills, earlier chats)
    /// that goes to the agent but isn't shown as the prompt.
    pub fn send(&mut self, text: &str, extra: &str) -> Result<Value, String> {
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
                .try_send(super::journal::Command::Prompt(text.to_owned(), extra.to_owned()))
                .map_err(|_| "The agent is busy or disconnected.")?;
            self.error = None;
            self.status = "working".into();
            self.touch();
            return Ok(json!({"accepted": true}));
        }
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        self.pending = Some(acp.request(
            "session/prompt",
            json!({
                "sessionId": self.session, "prompt": if extra.is_empty() {
                    json!([{"type": "text", "text": text}])
                } else {
                    json!([{"type": "text", "text": text}, {"type": "text", "text": extra.trim_start()}])
                }
            }),
        ));
        self.turns.push(Turn::new(text.to_owned()));
        self.status = "working".into();
        self.dirty = true;
        self.touch();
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
            self.touch();
            return Ok(json!({"resolved": true}));
        }
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        let ask = self.approvals.remove(index);
        self.rev += 1;
        acp.respond(
            ask.request,
            json!({"outcome": {"outcome": "selected", "optionId": option}}),
        );
        Ok(json!({"resolved": true}))
    }

    pub fn tick(&mut self, cwd: &Path) {
        let Some(events) = self.acp.as_ref().map(Acp::drain) else { return };
        for event in events {
            self.rev += 1;
            self.updated = now();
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
            if value["method"] == "session/update"
                && params["sessionId"] == json!(self.session)
                && self.config_update(&params["update"])
            {
                continue;
            }
            let Some(acp) = self.acp.as_mut() else { return };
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
                    if capture_commands(&mut self.commands, &params["update"]) {
                        continue;
                    }
                    // Status lines some agents print as reply text: the desktop flashes them.
                    if params["update"]["sessionUpdate"] == "agent_message_chunk"
                        && params["update"]["content"]["text"].as_str().is_some_and(|text| {
                            Agent::from_id(&self.agent).is_some_and(|agent| agent.is_notice(text) || agent.is_startup_noise(text))
                        })
                    {
                        continue;
                    }
                    let Some(turn) = self.turns.last_mut() else {
                        continue;
                    };
                    turn.update(&params["update"]);
                }
                Some("session/update") if params["sessionId"] == json!(self.session) => {
                    capture_commands(&mut self.commands, &params["update"]);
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
                None if self.config_pending.is_some() && value["id"].as_u64() == self.config_pending => {
                    self.config_pending = None;
                    if value["error"].is_null() {
                        self.read_config(&value["result"]);
                    } else {
                        self.error = value["error"]["message"].as_str().map(str::to_owned);
                    }
                }
                // A choice asked for at the start didn't take: carry on without it.
                None if self.pending.is_some()
                    && value["id"].as_u64() == self.pending
                    && !value["error"].is_null()
                    && self.status == "opening"
                    && self.session.is_some() =>
                {
                    self.pending = self.next_wanted();
                    if self.pending.is_none() {
                        self.status = "ready".into();
                        self.dirty = true;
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
                        if self.session.is_none() {
                            self.session = value["result"]["sessionId"].as_str().map(str::to_owned);
                        }
                        self.read_config(&value["result"]);
                        if self.session.is_some() {
                            self.pending = self.next_wanted();
                            if self.pending.is_some() {
                                continue;
                            }
                            self.status = "ready".into();
                        } else {
                            self.error = Some("The agent did not return a session ID.".into());
                            self.status = "failed".into();
                            self.acp = None;
                            self.dirty = true;
                            return;
                        }
                    } else {
                        if self.status == "loading" {
                            self.read_config(&value["result"]);
                        }
                        self.status = "ready".into();
                    }
                    let stale: Vec<Approval> = self.approvals.drain(..).collect();
                    if let Some(acp) = self.acp.as_mut() {
                        for ask in stale {
                            acp.respond(ask.request, json!({"outcome":{"outcome":"cancelled"}}));
                        }
                    }
                    self.dirty = true;
                }
                None => {}
            }
        }
    }
}

/// One choice the agent offers, as clients show it.
fn choice(id: &str, name: Option<&str>) -> Value {
    json!({"id": id, "name": name.filter(|n| !n.is_empty()).unwrap_or(id)})
}

impl Chat {
    /// Read the agent's models, efforts and modes from a session result or a
    /// `config_option_update`, the way the desktop does (`engine::updates`).
    fn read_config(&mut self, result: &Value) {
        let before = self.config.clone();
        if !self.config.is_object() {
            self.config = json!({});
        }
        let config = &mut self.config;
        if let Some(modes) = result["modes"]["availableModes"].as_array()
            && (config["modes"].as_array().is_none_or(Vec::is_empty) || config["legacy_modes"] == true)
        {
            config["modes"] = json!(modes.iter().filter_map(|m| {
                let mut out = choice(m["id"].as_str()?, m["name"].as_str());
                out["description"] = m["description"].clone();
                Some(out)
            }).take(50).collect::<Vec<_>>());
            config["mode"] = result["modes"]["currentModeId"].clone();
            config["legacy_modes"] = json!(true);
        }
        if let Some(models) = result["models"]["availableModels"].as_array()
            && (config["models"].as_array().is_none_or(Vec::is_empty) || config["legacy_models"] == true)
        {
            let list: Vec<Value> = models.iter().filter_map(|m| Some(choice(m["modelId"].as_str()?, m["name"].as_str()))).take(100).collect();
            if !list.is_empty() {
                config["models"] = json!(list);
                config["model"] = result["models"]["currentModelId"].clone();
                config["legacy_models"] = json!(true);
            }
        }
        for option in result["configOptions"].as_array().into_iter().flatten() {
            let id = option["id"].as_str().unwrap_or_default();
            let category = option["category"].as_str().unwrap_or_default();
            let flat = |entries: &Value| -> Vec<Value> {
                let mut out = Vec::new();
                for entry in entries.as_array().into_iter().flatten() {
                    if let Some(group) = entry["options"].as_array() {
                        let name = entry["name"].as_str().or(entry["group"].as_str());
                        for item in group {
                            if let Some(value) = item["value"].as_str() {
                                let mut c = choice(value, item["name"].as_str());
                                c["group"] = json!(name);
                                out.push(c);
                            }
                        }
                    } else if let Some(value) = entry["value"].as_str() {
                        let mut c = choice(value, entry["name"].as_str());
                        c["description"] = entry["description"].clone();
                        out.push(c);
                    }
                }
                out.truncate(100);
                out
            };
            if id == "mode" || category == "mode" {
                let modes = flat(&option["options"]);
                if !modes.is_empty() {
                    config["modes"] = json!(modes);
                    config["legacy_modes"] = json!(false);
                    config["mode_id"] = json!(id);
                }
                config["mode"] = option["currentValue"].clone();
            } else if category == "thought_level" || matches!(id, "effort" | "reasoning_effort" | "thought_level") {
                config["efforts"] = json!(flat(&option["options"]));
                config["effort"] = option["currentValue"].clone();
                config["effort_id"] = json!(id);
            } else if id == "model" {
                let models = flat(&option["options"]);
                if !models.is_empty() {
                    config["models"] = json!(models);
                    config["legacy_models"] = json!(false);
                }
                config["model"] = option["currentValue"].clone();
            }
        }
        if *config == json!({}) {
            self.config = before.clone();
        }
        if self.config != before {
            self.config_rev += 1;
            self.dirty = true;
        }
    }

    /// Config changes the agent streams. Returns whether `update` was one.
    fn config_update(&mut self, update: &Value) -> bool {
        if update.get("configOptions").is_some() {
            self.read_config(update);
        }
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => true,
            Some("current_mode_update") => {
                if self.config.is_object() {
                    self.config["mode"] = update["currentModeId"].clone();
                    self.config_rev += 1;
                }
                true
            }
            _ => false,
        }
    }

    /// The ACP request that sets `kind` (model, effort or mode) to `value`.
    fn config_request(&mut self, kind: &str, value: &str) -> Result<u64, String> {
        let config = &self.config;
        let list = match kind {
            "model" => "models",
            "effort" => "efforts",
            "mode" => "modes",
            _ => return Err("Choose a model, effort or mode.".into()),
        };
        if !config[list].as_array().into_iter().flatten().any(|c| c["id"] == value) {
            return Err(format!("This agent doesn't offer that {kind}."));
        }
        let (method, params) = match kind {
            "model" if config["legacy_models"] == true => ("session/set_model", json!({"sessionId": self.session, "modelId": value})),
            "mode" if config["legacy_modes"] == true => ("session/set_mode", json!({"sessionId": self.session, "modeId": value})),
            "mode" => ("session/set_config_option", json!({"sessionId": self.session, "configId": config["mode_id"].as_str().unwrap_or("mode"), "value": value})),
            "effort" => ("session/set_config_option", json!({"sessionId": self.session, "configId": config["effort_id"], "value": value})),
            _ => ("session/set_config_option", json!({"sessionId": self.session, "configId": "model", "value": value})),
        };
        let acp = self.acp.as_mut().ok_or("Agent disconnected.")?;
        let id = acp.request(method, params);
        self.config[kind] = json!(value);
        self.config_rev += 1;
        Ok(id)
    }

    /// The next choice asked for at the start that the agent offers.
    fn next_wanted(&mut self) -> Option<u64> {
        while !self.wanted.is_empty() {
            let (kind, value) = self.wanted.remove(0);
            if self.config[kind.as_str()].as_str() == Some(value.as_str()) {
                continue;
            }
            if let Ok(id) = self.config_request(&kind, &value) {
                return Some(id);
            }
        }
        None
    }

    /// `chat.config`: change the model, effort or mode between turns.
    pub fn configure(&mut self, kind: &str, value: &str) -> Result<Value, String> {
        if self.endpoint.is_some() || self.owner.is_some() {
            return Err("Change this conversation's model on your computer.".into());
        }
        if self.status != "ready" {
            return Err("Wait until the agent is ready.".into());
        }
        let id = self.config_request(kind, value)?;
        self.config_pending = Some(id);
        self.touch();
        Ok(json!({"accepted": true, "config": self.config}))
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
        self.touch();
    }

    pub(super) fn resolve_approval(&mut self, id: &Value) {
        self.approvals.retain(|ask| &ask.request != id);
        self.touch();
    }

    pub(super) fn set_error(&mut self, message: &str) {
        self.error = Some(message.into());
        self.dirty = true;
        self.touch();
    }

    pub(super) fn clear_approvals(&mut self) {
        self.approvals.clear();
        self.touch();
    }

    /// Updates the desktop's agent sends outside a turn, like its commands.
    pub(super) fn desktop_notice(&mut self, update: &Value) {
        if capture_commands(&mut self.commands, update) {
            self.touch();
        }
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
            updated: now(),
            rev: 1,
            commands: Vec::new(),
            config: Value::Null,
            wanted: Vec::new(),
            config_pending: None,
            config_rev: 0,
        }
    }

    pub(super) fn desktop_prompt(&mut self, text: String) {
        if self.turns.len() < 500 {
            self.turns.push(Turn::new(text));
        }
        self.status = "working".into();
        self.dirty = true;
        self.touch();
    }

    pub(super) fn desktop_update(&mut self, update: &Value) {
        if !capture_commands(&mut self.commands, update)
            && let Some(turn) = self.turns.last_mut()
        {
            turn.update(update);
        }
        self.touch();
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

/// Keep the agent's slash commands from an `available_commands_update`.
/// Returns whether the update was one.
fn capture_commands(commands: &mut Vec<Value>, update: &Value) -> bool {
    if update["sessionUpdate"] != "available_commands_update" {
        return false;
    }
    *commands = update["availableCommands"]
        .as_array()
        .into_iter()
        .flatten()
        .take(200)
        .filter_map(|command| {
            let name = command["name"].as_str()?;
            Some(json!({
                "name": name,
                "description": command["description"].as_str().unwrap_or_default(),
                "hint": command["input"]["hint"],
            }))
        })
        .collect();
    true
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod config_tests {
    use super::*;

    fn chat() -> Chat {
        let mut chat = Chat::resumable("c".into(), "p".into(), "claude".into(), "s".into());
        chat.status = "ready".into();
        chat
    }

    #[test]
    fn reads_config_options_and_legacy_modes() {
        let mut chat = chat();
        chat.read_config(&json!({
            "modes": {"availableModes": [{"id": "default", "name": "Default"}, {"id": "auto", "name": "Auto"}], "currentModeId": "auto"},
            "configOptions": [
                {"id": "model", "currentValue": "opus", "options": [{"value": "opus", "name": "Opus"}, {"value": "sonnet", "name": "Sonnet"}]},
                {"id": "effort", "category": "thought_level", "currentValue": "high", "options": [{"value": "high", "name": "High"}]},
            ],
        }));
        assert_eq!(chat.config["mode"], "auto");
        assert_eq!(chat.config["modes"][1]["name"], "Auto");
        assert_eq!(chat.config["model"], "opus");
        assert_eq!(chat.config["models"][1]["id"], "sonnet");
        assert_eq!(chat.config["effort_id"], "effort");
        assert!(chat.config_rev > 0);
        let rev = chat.config_rev;
        assert!(chat.config_update(&json!({"sessionUpdate": "current_mode_update", "currentModeId": "default"})));
        assert_eq!(chat.config["mode"], "default");
        assert!(chat.config_rev > rev);
    }

    #[test]
    fn refuses_choices_the_agent_does_not_offer() {
        let mut chat = chat();
        chat.read_config(&json!({"configOptions": [{"id": "model", "currentValue": "a", "options": [{"value": "a"}]}]}));
        assert!(chat.configure("model", "b").unwrap_err().contains("doesn't offer"));
        assert!(chat.configure("model", "a").unwrap_err().contains("disconnected"));
    }
}
