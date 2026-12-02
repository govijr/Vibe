//! Sending prompts, cancelling, and changing model, effort, mode and permissions.

use super::*;

impl Gx {
    pub(crate) fn submit(&mut self) {
        let text = self.editor.text.trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        if !matches!(self.status, Status::Ready) || self.session_id.is_none() {
            return;
        }
        let (text, extra) = self.expand_mentions(&text);
        let prompt = match self.quote.take() {
            Some(q) => quoted_prompt(&q.text, q.turn + 1 == self.turns.len() && q.span.0.key.0 > 0, &text),
            None => text.clone(),
        };
        if !self.can_read_images && self.attachments.iter().any(|a| matches!(a, Attachment::Image { .. })) {
            self.show_flash(format!("{} can't read images", self.agent.label()));
            return;
        }
        self.editor.clear();
        self.completion = None;
        self.history_pos = None;
        let mut attachments = std::mem::take(&mut self.attachments);
        attachments.extend(extra);
        if !text.is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
            let keep = self.history.len().saturating_sub(200);
            self.history.drain(..keep);
            save_state("history", &serde_json::to_string(&self.history).unwrap_or_default());
        }
        self.send(text, prompt, attachments);
    }

    /// Send the prompt again as a new turn. ACP sessions can't be rewound,
    /// so the agent still sees the earlier attempt.
    pub(crate) fn retry(&mut self, t: usize) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(text) = self.turns.get(t).filter(|t| !t.prompt.is_empty() || !t.attachments.is_empty()).map(|t| t.prompt.clone()) else {
            return;
        };
        if matches!(self.status, Status::Ready) {
            let attachments = self.turns[t].attachments.clone();
            self.send(text.clone(), text, attachments);
        }
    }

    /// Put an earlier prompt back in the box to change and send again.
    pub(crate) fn edit_prompt(&mut self, t: usize) {
        let Some(text) = self.turns.get(t).map(|t| t.prompt.clone()) else { return };
        self.attachments = self.turns[t].attachments.clone();
        self.editor.set_text(&text);
        self.editor.select_all();
        self.quote = None;
        self.selection.clear();
        self.active = self.turns.len().saturating_sub(1);
        self.follow = true;
        self.scroll.scroll_to_bottom();
        self.touch_caret();
    }

    pub(crate) fn send(&mut self, text: String, prompt: String, attachments: Vec<Attachment>) {
        let Some(session) = self.session_id.clone() else { return };
        let mut blocks = Vec::new();
        if let Some(note) = self.take_checkpoint_note() {
            blocks.push(json!({"type": "text", "text": note}));
        }
        if !prompt.is_empty() {
            blocks.push(json!({"type": "text", "text": prompt}));
        }
        let mentioned = if self.remote_host.is_none() { compose::mentioned_files(&text, &self.workspace) } else { Vec::new() };
        for a in attachments.iter().cloned().chain(mentioned.into_iter().map(|path| Attachment::File { path })) {
            if self.remote_host.is_some() && matches!(a, Attachment::File { .. }) {
                continue;
            }
            blocks.push(a.content_block(&self.workspace));
        }
        let mut turn = Turn::new(text, true);
        turn.attachments = attachments;
        self.turns.push(turn);
        self.active = self.turns.len() - 1;
        self.selection.clear();
        self.follow = true;
        self.remember_choice();
        self.send_prompt(json!({"sessionId": session, "prompt": blocks}));
    }

    /// Pick up where a stopped reply left off.
    pub(crate) fn resume(&mut self) {
        if self.busy() || !matches!(self.status, Status::Ready) {
            return;
        }
        if let Some(t) = self.turns.last_mut() {
            t.stopped = None;
        }
        self.send("Continue".into(), "Continue where you left off.".into(), Vec::new());
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(server) = &self.browser_mcp { server.cancel_browser_calls(); }
        self.browser.cancel_calls("The agent turn was stopped");
        if self.drop_held_prompt() {
            return;
        }
        if let (Some(acp), Some(session)) = (self.acp.as_mut(), self.session_id.clone()) {
            if self.turns.last().is_some_and(|t| t.running) {
                acp.notify("session/cancel", json!({"sessionId": session}));
            }
        }
    }

    pub(crate) fn set_model(&mut self, value: String) {
        self.model_menu = false;
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(session) = self.session_id.clone() else { return };
        self.wanted = None;
        let before = self.choice_before();
        self.model = Some(value.clone());
        self.request_model(&session, &value, before);
    }

    pub(crate) fn set_effort(&mut self, value: String) {
        self.model_menu = false;
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let before = self.choice_before();
        let (Some(session), Some(effort)) = (self.session_id.clone(), self.effort.as_mut()) else { return };
        self.wanted = None;
        effort.current = Some(value.clone());
        let id = effort.id.clone();
        self.request("session/set_config_option", json!({"sessionId": session, "configId": id, "value": value}), before);
    }

    pub(crate) fn choice_before(&self) -> Pending {
        Pending::SetModel { model: self.model.clone(), effort: self.effort.as_ref().and_then(|e| e.current.clone()) }
    }

    pub(crate) fn request_model(&mut self, session: &str, value: &str, kind: Pending) {
        if self.legacy_models {
            self.request("session/set_model", json!({"sessionId": session, "modelId": value}), kind);
        } else {
            self.request("session/set_config_option", json!({"sessionId": session, "configId": "model", "value": value}), kind);
        }
    }

    /// Note which model and effort this conversation uses, for when it's reopened.
    pub(crate) fn remember_choice(&self) {
        let Some(session) = &self.session_id else { return };
        let effort = self.effort.as_ref().and_then(|e| e.current.clone());
        if self.model.is_some() || effort.is_some() {
            session::Choice { agent: self.agent.id().to_string(), model: self.model.clone(), effort }.save(session);
        }
    }

    /// A conversation just opened: put it back on the model and effort it was
    /// using, one change at a time, then it's ready. Until then nothing can
    /// be sent, so a prompt never goes to the wrong model.
    pub(crate) fn restore_choice(&mut self) {
        let step = self.wanted.as_mut().and_then(|wanted| {
            let models: Vec<&str> = self.models.iter().map(|m| m.value.as_str()).collect();
            let efforts: Vec<&str> = self.effort.iter().flat_map(|e| &e.options).map(|(v, _)| v.as_str()).collect();
            let effort = self.effort.as_ref().and_then(|e| e.current.as_deref());
            wanted.next_step(self.model.as_deref(), &models, effort, &efforts)
        });
        let (Some(session), Some(step)) = (self.session_id.clone(), step) else {
            self.wanted = None;
            self.status = Status::Ready;
            return;
        };
        self.status = Status::Starting;
        let kind = Pending::RestoreChoice { session: session.clone(), step: step.clone() };
        match step {
            session::Step::Model(value) => self.request_model(&session, &value, kind),
            session::Step::Effort(value) => {
                let id = self.effort.as_ref().map(|e| e.id.clone()).unwrap_or_default();
                self.request("session/set_config_option", json!({"sessionId": session, "configId": id, "value": value}), kind);
            }
        }
    }

    pub(crate) fn set_mode(&mut self, value: String) {
        self.mode_menu = false;
        self.access_menu = false;
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(session) = self.session_id.clone() else { return };
        self.mode = Some(value.clone());
        if self.legacy_modes {
            self.request("session/set_mode", json!({"sessionId": session, "modeId": value}), Pending::SetMode);
        } else {
            self.request(
                "session/set_config_option",
                json!({"sessionId": session, "configId": "mode", "value": value}),
                Pending::SetMode,
            );
        }
    }

    pub(crate) fn cycle_mode(&mut self) {
        if self.modes.len() < 2 {
            return;
        }
        let ix = self.modes.iter().position(|m| Some(&m.value) == self.mode.as_ref()).map_or(0, |i| (i + 1) % self.modes.len());
        let next = self.modes[ix].value.clone();
        self.set_mode(next);
    }

    pub(crate) fn mode_name(&self) -> Option<String> {
        let m = self.mode.as_ref()?;
        Some(self.modes.iter().find(|o| &o.value == m).map(|o| o.name.clone()).unwrap_or_else(|| m.clone()))
    }

    pub(crate) fn answer_permission(&mut self, turn: usize, item: usize, option: String) {
        let Some(Item::Ask { request_id, chosen, .. }) = self.turns.get_mut(turn).and_then(|t| t.items.get_mut(item)) else {
            return;
        };
        if chosen.is_some() {
            return;
        }
        *chosen = Some(option.clone());
        let id = request_id.clone();
        if let Some(n) = id["gx_desktop"].as_u64() {
            if let Some(tx) = self.desktop_asks.remove(&n) {
                let _ = tx.send(if option == "allow" { Ok("allowed".into()) } else { Err("The user didn't allow this.".into()) });
            }
            return;
        }
        if let Some(acp) = self.acp.as_mut() {
            acp.respond(id, json!({"outcome": {"outcome": "selected", "optionId": option}}));
        }
    }
}
