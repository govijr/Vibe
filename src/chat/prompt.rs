//! Sending prompts, cancelling, and changing model, effort, mode and permissions.

use super::*;

impl Gx {
    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.text.trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        if !matches!(self.conv.status, Status::Ready) || self.conv.session_id.is_none() {
            return;
        }
        let (text, extra) = self.expand_mentions(&text);
        let prompt = match self.quote.take() {
            Some(q) => quoted_prompt(&q.text, q.turn + 1 == self.conv.turns.len() && q.span.0.key.0 > 0, &text),
            None => text.clone(),
        };
        if !self.conv.can_read_images && self.attachments.iter().any(|a| matches!(a, Attachment::Image { .. })) {
            self.show_flash(format!("{} can't read images", self.conv.agent.label()));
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
        self.send(text, prompt, attachments, cx);
    }

    /// Send the prompt again as a new turn. ACP sessions can't be rewound,
    /// so the agent still sees the earlier attempt.
    pub(crate) fn retry(&mut self, t: usize, cx: &mut Context<Self>) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(text) = self.conv.turns.get(t).filter(|t| !t.prompt.is_empty() || !t.attachments.is_empty()).map(|t| t.prompt.clone()) else {
            return;
        };
        if matches!(self.conv.status, Status::Ready) {
            let attachments = self.conv.turns[t].attachments.clone();
            self.send(text.clone(), text, attachments, cx);
        }
    }

    /// Put an earlier prompt back in the box to change and send again.
    pub(crate) fn edit_prompt(&mut self, t: usize) {
        let Some(text) = self.conv.turns.get(t).map(|t| t.prompt.clone()) else { return };
        self.attachments = self.conv.turns[t].attachments.clone();
        self.editor.set_text(&text);
        self.editor.select_all();
        self.quote = None;
        self.selection.clear();
        self.active = self.conv.turns.len().saturating_sub(1);
        self.follow = true;
        self.scroll.scroll_to_bottom();
        self.touch_caret();
    }

    pub(crate) fn send(&mut self, text: String, prompt: String, attachments: Vec<Attachment>, cx: &mut Context<Self>) {
        let Some(session) = self.conv.session_id.clone() else { return };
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
        self.conv.turns.push(turn);
        self.publish_history(cx);
        self.active = self.conv.turns.len() - 1;
        self.selection.clear();
        self.follow = true;
        self.remember_choice();
        self.send_prompt(json!({"sessionId": session, "prompt": blocks}));
    }

    /// Pick up where a stopped reply left off.
    pub(crate) fn resume(&mut self, cx: &mut Context<Self>) {
        if self.busy() || !matches!(self.conv.status, Status::Ready) {
            return;
        }
        if let Some(t) = self.conv.turns.last_mut() {
            t.stopped = None;
        }
        self.send("Continue".into(), "Continue where you left off.".into(), Vec::new(), cx);
    }

    pub(crate) fn cancel(&mut self) {
        if let Some(server) = &self.browser_mcp { server.cancel_browser_calls(); }
        self.browser.cancel_calls("The agent turn was stopped");
        if self.drop_held_prompt() {
            return;
        }
        let running = self.conv.running();
        if let (Some(acp), Some(session), true) = (self.conv.acp.as_mut(), self.conv.session_id.clone(), running) {
            acp.notify("session/cancel", json!({"sessionId": session}));
        }
    }

    pub(crate) fn set_model(&mut self, value: String) {
        self.model_menu = false;
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(session) = self.conv.session_id.clone() else { return };
        self.wanted = None;
        let before = self.choice_before();
        self.conv.model = Some(value.clone());
        self.request_model(&session, &value, before);
    }

    pub(crate) fn set_effort(&mut self, value: String) {
        self.model_menu = false;
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let before = self.choice_before();
        let (Some(session), Some(effort)) = (self.conv.session_id.clone(), self.conv.effort.as_mut()) else { return };
        self.wanted = None;
        effort.current = Some(value.clone());
        let id = effort.id.clone();
        self.conv.request("session/set_config_option", json!({"sessionId": session, "configId": id, "value": value}), before);
    }

    pub(crate) fn choice_before(&self) -> Pending {
        Pending::SetModel { model: self.conv.model.clone(), effort: self.conv.effort.as_ref().and_then(|e| e.current.clone()) }
    }

    pub(crate) fn request_model(&mut self, session: &str, value: &str, kind: Pending) {
        if self.conv.legacy_models {
            self.conv.request("session/set_model", json!({"sessionId": session, "modelId": value}), kind);
        } else {
            self.conv.request("session/set_config_option", json!({"sessionId": session, "configId": "model", "value": value}), kind);
        }
    }

    /// Note which model and effort this conversation uses, for when it's reopened.
    pub(crate) fn remember_choice(&self) {
        let Some(session) = &self.conv.session_id else { return };
        let effort = self.conv.effort.as_ref().and_then(|e| e.current.clone());
        if self.conv.model.is_some() || effort.is_some() {
            session::Choice { agent: self.conv.agent.id().to_string(), model: self.conv.model.clone(), effort }.save(session);
        }
    }

    /// A conversation just opened: put it back on the model and effort it was
    /// using, one change at a time, then it's ready. Until then nothing can
    /// be sent, so a prompt never goes to the wrong model.
    pub(crate) fn restore_choice(&mut self) {
        let step = self.wanted.as_mut().and_then(|wanted| {
            let models: Vec<&str> = self.conv.models.iter().map(|m| m.value.as_str()).collect();
            let efforts: Vec<&str> = self.conv.effort.iter().flat_map(|e| &e.options).map(|(v, _)| v.as_str()).collect();
            let effort = self.conv.effort.as_ref().and_then(|e| e.current.as_deref());
            wanted.next_step(self.conv.model.as_deref(), &models, effort, &efforts)
        });
        let (Some(session), Some(step)) = (self.conv.session_id.clone(), step) else {
            self.wanted = None;
            self.conv.status = Status::Ready;
            return;
        };
        self.conv.status = Status::Starting;
        let kind = Pending::RestoreChoice { session: session.clone(), step: step.clone() };
        match step {
            session::Step::Model(value) => self.request_model(&session, &value, kind),
            session::Step::Effort(value) => {
                let id = self.conv.effort.as_ref().map(|e| e.id.clone()).unwrap_or_default();
                self.conv.request("session/set_config_option", json!({"sessionId": session, "configId": id, "value": value}), kind);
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
        let Some(session) = self.conv.session_id.clone() else { return };
        self.conv.mode = Some(value.clone());
        if self.conv.legacy_modes {
            self.conv.request("session/set_mode", json!({"sessionId": session, "modeId": value}), Pending::SetMode);
        } else {
            self.conv.request(
                "session/set_config_option",
                json!({"sessionId": session, "configId": "mode", "value": value}),
                Pending::SetMode,
            );
        }
    }

    pub(crate) fn cycle_mode(&mut self) {
        if self.conv.modes.len() < 2 {
            return;
        }
        let ix = self.conv.modes.iter().position(|m| Some(&m.value) == self.conv.mode.as_ref()).map_or(0, |i| (i + 1) % self.conv.modes.len());
        let next = self.conv.modes[ix].value.clone();
        self.set_mode(next);
    }

    pub(crate) fn mode_name(&self) -> Option<String> {
        let m = self.conv.mode.as_ref()?;
        Some(self.conv.modes.iter().find(|o| &o.value == m).map(|o| o.name.clone()).unwrap_or_else(|| m.clone()))
    }

    pub(crate) fn answer_permission(&mut self, turn: usize, item: usize, option: String) {
        let Some(Item::Ask { request_id, chosen, .. }) = self.conv.turns.get_mut(turn).and_then(|t| t.items.get_mut(item)) else {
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
        if let Some(acp) = self.conv.acp.as_mut() {
            acp.respond(id, json!({"outcome": {"outcome": "selected", "optionId": option}}));
        }
    }
}
