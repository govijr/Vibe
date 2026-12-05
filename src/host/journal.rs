//! Project conversations in the host receive the same ACP updates whether
//! the prompt was submitted by a desktop or a headless client.
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, mpsc::SyncSender},
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{State, agent::Chat, project::Project};

pub(super) enum Command {
    /// What was typed, and attached context sent along with it.
    Prompt(String, String),
    Stop,
    Approve(Value, String),
}

enum Pending {
    Open(Option<String>),
    Prompt,
}

pub(super) struct Journal {
    state: Arc<Mutex<State>>,
    owner: u64,
    endpoint: SyncSender<Command>,
    agent: String,
    project: String,
    session: Option<String>,
    chat: Option<String>,
    pending: HashMap<u64, Pending>,
    running: bool,
    recording: bool,
}

impl Journal {
    pub fn new(
        state: Arc<Mutex<State>>,
        agent: String,
        cwd: &Path,
        remote: Option<&str>,
        endpoint: SyncSender<Command>,
    ) -> Self {
        let project = if let Some(profile) = remote {
            format!(
                "{:x}",
                Sha256::digest(serde_json::json!([profile, cwd]).to_string())
            )
        } else {
            Project::open(cwd)
                .map(|project| {
                    let id = project.id.clone();
                    let mut host = state.lock().unwrap();
                    if host.local && !host.projects.iter().any(|entry| entry.id == id) {
                        host.projects.insert(0, project);
                    }
                    id
                })
                .unwrap_or_default()
        };
        Self {
            state,
            owner: rand::random(),
            endpoint,
            agent,
            project,
            session: None,
            chat: None,
            pending: HashMap::new(),
            running: false,
            recording: false,
        }
    }

    pub fn request(&mut self, message: &Value) {
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        match message["method"].as_str() {
            Some("session/new") => {
                self.pending.insert(id, Pending::Open(None));
            }
            Some("session/load") => {
                let session = message["params"]["sessionId"].as_str().map(str::to_owned);
                self.pending.insert(id, Pending::Open(session));
            }
            Some("session/prompt")
                if self.session.as_deref() == message["params"]["sessionId"].as_str() =>
            {
                self.pending.insert(id, Pending::Prompt);
                self.running = true;
                let text = message["params"]["prompt"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                // The turn runs even when the transcript is full, so the
                // status changes either way.
                self.recording = self
                    .update(|chat| {
                        let room = chat.turns.len() < 500;
                        chat.desktop_prompt(text.chars().take(32_768).collect());
                        room
                    })
                    .unwrap_or(false);
            }
            _ => {}
        }
    }

    pub fn receive(&mut self, message: &Value) {
        if let Some(method) = message["method"].as_str() {
            let params = &message["params"];
            if method == "session/update"
                && self.recording
                && self.session.as_deref() == params["sessionId"].as_str()
            {
                self.update(|chat| chat.desktop_update(&params["update"]));
            } else if method == "session/update"
                && self.session.as_deref() == params["sessionId"].as_str()
            {
                self.update(|chat| chat.desktop_notice(&params["update"]));
            } else if method == "session/request_permission"
                && self.session.as_deref() == params["sessionId"].as_str()
            {
                if let Some(id) = message.get("id") {
                    self.update(|chat| chat.observe_approval(id, params));
                }
            }
            return;
        }
        let Some(pending) = message["id"]
            .as_u64()
            .and_then(|id| self.pending.remove(&id))
        else {
            return;
        };
        match pending {
            Pending::Open(previous) if message["error"].is_null() => {
                let session = message["result"]["sessionId"]
                    .as_str()
                    .map(str::to_owned)
                    .or(previous);
                if let Some(session) = session {
                    self.attach(session);
                }
            }
            Pending::Prompt => {
                self.running = false;
                self.recording = false;
                self.update(|chat| {
                    chat.status = "ready".into();
                    chat.clear_approvals();
                    chat.dirty = true;
                });
            }
            _ => {}
        }
    }

    pub fn may_open(&self, message: &Value) -> bool {
        if message["method"] != "session/load" {
            return true;
        }
        let Some(session) = message["params"]["sessionId"].as_str() else {
            return true;
        };
        self.state
            .lock()
            .unwrap()
            .chats
            .iter()
            .find(|chat| {
                chat.project == self.project
                    && chat.agent == self.agent
                    && chat.session.as_deref() == Some(session)
            })
            .is_none_or(|chat| chat.owner == Some(self.owner) || chat.replaceable())
    }

    fn attach(&mut self, session: String) {
        self.release();
        let mut state = self.state.lock().unwrap();
        let mut old_driver = None;
        let id = if let Some(chat) = state.chats.iter_mut().find(|chat| {
            chat.project == self.project
                && chat.agent == self.agent
                && chat.session.as_deref() == Some(&session)
        }) {
            if !chat.replaceable() {
                return;
            }
            old_driver = chat.take_idle_driver();
            chat.owner = Some(self.owner);
            chat.status = "ready".into();
            chat.touch();
            chat.id.clone()
        } else {
            let id = super::identifier();
            state.chats.push(Chat::attach(
                id.clone(),
                self.project.clone(),
                self.agent.clone(),
                session.clone(),
                self.owner,
            ));
            id
        };
        if let Some(chat) = state.chats.iter_mut().find(|chat| chat.id == id) {
            chat.endpoint = Some(self.endpoint.clone());
        }
        self.session = Some(session);
        self.chat = Some(id);
        drop(state);
        drop(old_driver);
    }

    fn update<T>(&self, f: impl FnOnce(&mut Chat) -> T) -> Option<T> {
        let id = self.chat.as_deref()?;
        let mut state = self.state.lock().unwrap();
        state
            .chats
            .iter_mut()
            .find(|chat| chat.id == id && chat.owner == Some(self.owner))
            .map(f)
    }

    pub fn running(&self) -> bool {
        self.running
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// A phone prompt arrived while another turn was already running.
    pub fn rejected_prompt(&self) {
        self.update(|chat| {
            chat.set_error("Vibe was already running a turn, so your message was not sent.");
        });
    }

    pub fn resolved(&self, id: &Value) {
        self.update(|chat| chat.resolve_approval(id));
    }

    fn release(&mut self) {
        self.update(|chat| {
            chat.owner = None;
            chat.endpoint = None;
            chat.clear_approvals();
            chat.status = "archived".into();
            chat.dirty = true;
        });
        self.session = None;
        self.chat = None;
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.release();
    }
}
