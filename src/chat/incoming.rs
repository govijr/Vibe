//! Everything that arrives from the agent: responses, session updates and requests.

use super::*;

impl Gx {
    // ---------- incoming messages ----------

    /// Polls everything that arrives from other threads and redraws if it
    /// changed. Returns how long the ticker may sleep before the next tick
    /// (`wake::poke` cuts it short).
    pub(crate) fn tick(&mut self, cx: &mut Context<Self>) -> Duration {
        if self.agent_dormant && self.shown && !self.agent_parked {
            self.agent_dormant = false;
            self.connect();
        }
        // WebKitGTK runs on GTK's main loop, which gpui doesn't turn.
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        if self.picker.drag.is_none() && !self.picker.editing_hex && self.remote_theme_checked.elapsed() >= Duration::from_secs(1) {
            self.remote_theme_checked = Instant::now();
            let revision = load_state("theme_remote_revision");
            if revision != self.remote_theme_revision {
                let own = crate::app_state::is_own_theme_revision(revision.as_deref());
                self.remote_theme_revision = revision;
                // Another process (or a paired phone) changed it.
                if !own {
                    self.appearance = Appearance::from_id(&load_state("theme").unwrap_or_default());
                    self.custom_theme = load_state("theme_custom").and_then(|s| theme::Palette::decode(&s)).unwrap_or(theme::DEFAULT_CUSTOM);
                    cx.notify();
                }
            }
        }
        if self.shown {
            let usage = (self.conv.agent.id().to_string(), crate::agent_usage::reading(self.conv.agent.id(), self.remote_host.is_some()));
            if self.usage_reading.as_ref() != Some(&usage) {
                self.usage_reading = Some(usage);
                cx.notify();
            }
        }
        self.tick_code_search(cx);
        self.tick_workbench(cx);
        self.tick_terminal(cx);
        self.tick_run(cx);
        let mut changed = self.tick_auth() | self.tick_reconnect() | self.tick_agent_connection();
        let login_due = self.tick_remote_login(cx);
        let (checkpoints_changed, checkpoint_due) = self.tick_checkpoints(cx);
        changed |= checkpoints_changed;
        let incoming = self.conv.acp.as_ref().map(|a| a.drain()).unwrap_or_default();
        for msg in incoming {
            changed = true;
            match msg {
                Incoming::Message(v) => self.handle(v, cx),
                Incoming::Closed(why) => {
                    // OpenSSH exits with 255 when the connection itself dropped.
                    let dropped = self.remote_host.is_some()
                        && self.conv.acp.as_mut().and_then(Acp::exit_code) == Some(255);
                    let ssh_said = self.conv.acp.as_ref().and_then(|a| a.stderr_tail(6)).unwrap_or_default();
                    self.conv.acp = None;
                    self.side_task_failed("The agent stopped");
                    self.cancel_session_refresh();
                    let reopen = self.conv.session_id.clone()
                        .filter(|_| dropped && (self.conv.can_load_sessions || self.reconnect_tries > 0));
                    if let Some(id) = reopen.filter(|_| (self.reconnect_tries as usize) < RECONNECT_AFTER.len()) {
                        let wait = RECONNECT_AFTER[self.reconnect_tries as usize];
                        self.reconnect_tries += 1;
                        self.reconnect = Some((Instant::now() + wait, id));
                        let host = self.remote_host.as_ref().map(|h| h.target()).unwrap_or_default();
                        self.conv.status = Status::Failed(format!(
                            "Lost the connection to {host}. Reconnecting in {} seconds…", wait.as_secs()
                        ));
                    } else if let Some(host) = self.remote_host.as_ref().filter(|_| dropped) {
                        // SSH couldn't connect or lost the host: say what to do about it.
                        self.conv.status = Status::Failed(crate::remote::connection_error(&host.target(), &host.address, &ssh_said));
                    } else if !matches!(self.conv.status, Status::Failed(_)) {
                        let hint = damaged_download_hint(&why);
                        self.conv.status = Status::Failed(why + &hint);
                    }
                    if let Some(t) = self.conv.turns.last_mut() {
                        t.running = false;
                        t.ended = Some(Instant::now());
                    }
                    self.unread = true;
                }
            }
        }
        // Closed panes keep working until their current turn finishes. Once
        // idle, release the connection if the conversation can be resumed.
        if self.agent_parked && !self.agent_dormant && !self.busy()
            && matches!(self.conv.status, Status::Ready)
            && self.conv.pending.is_empty()
            && (self.conv.turns.is_empty() || (self.conv.can_load_sessions && self.conv.session_id.is_some()))
        {
            self.restore_session = self.conv.session_id.clone().filter(|_| self.conv.can_load_sessions);
            self.conv.acp = None;
            self.agent_dormant = true;
        }
        // Reveal streamed text smoothly instead of in network-sized bursts.
        let mut revealing = false;
        for turn in &mut self.conv.turns {
            for item in &mut turn.items {
                if let Item::Text { text, shown, .. } = item {
                    if *shown < text.len() {
                        let backlog = text.len() - *shown;
                        let mut next = *shown + (backlog / 8).clamp(2, 40);
                        next = next.min(text.len());
                        while !text.is_char_boundary(next) {
                            next += 1;
                        }
                        *shown = next;
                        changed = true;
                        revealing = true;
                    }
                }
            }
        }
        if let Some((title, body)) = self.pending_notice.take() {
            if self.notify && (!self.window_active || !self.shown || self.bench.doc.is_some()) {
                panels::post_notification(&title, &body);
            }
        }
        // A split chat isn't watched by the shell; tell its workspace when
        // its inbox state moves so the inbox and its badge keep up.
        if self.chat_only {
            let key = inbox::key(&self.agent_state());
            if self.inbox_key != Some(key) {
                self.inbox_key = Some(key);
                self.on_host(cx, |_, _| {});
            }
        }
        if let Some(calls) = self.browser_mcp.as_ref().map(browser_mcp::Server::take_calls).filter(|c| !c.is_empty()) {
            let calls = calls.into_iter().filter(|call| {
                if call.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    let _ = call.reply.send(Err("This tool call was cancelled".into()));
                    false
                } else { true }
            });
            let (asks, calls): (Vec<_>, Vec<_>) = calls.into_iter().partition(|c| c.tool == browser_mcp::DESKTOP_APPROVE);
            for call in asks {
                self.ask_desktop(call);
                changed = true;
            }
            let (run_calls, calls): (Vec<_>, Vec<_>) = calls.into_iter().partition(|c| c.tool.starts_with("run_"));
            for call in run_calls {
                self.handle_run_call(call);
                changed = true;
            }
            let (term_calls, browser_calls): (Vec<_>, Vec<_>) = calls.into_iter().partition(|c| c.tool.starts_with("terminal_"));
            for call in term_calls {
                self.handle_terminal_call(call);
                changed = true;
            }
            if !browser_calls.is_empty() {
                self.browser.enqueue(browser_calls);
            }
        }
        let mut redraw = changed | self.browser.drain() | self.browser.service() | self.ext_panels.drain();
        let now = Instant::now();
        let visible = self.window_active && self.shown;
        // Sleep until the next thing due here; anything from another thread
        // (agent, terminal, tool calls, window activation) pokes `wake` sooner.
        let mut next = self.workbench_next_poll().min(self.run_next_poll());
        for due in self.reconnect.as_ref().map(|(at, _)| *at).into_iter().chain(login_due) {
            next = next.min(due.saturating_duration_since(now));
        }
        // Safety net for the few things still polled (extension panels, a
        // dialog's answer): a second in front, rarely in the background.
        next = next.min(Duration::from_secs(1));
        // The caret blinks only where someone is typing: in front, and for a
        // while after the last key, then it rests on (as editors on battery do).
        let since = self.caret_since.elapsed().as_millis();
        let blink = visible && since < CARET_BLINK_FOR;
        let caret = !blink || (since / 530) % 2 == 0;
        if blink {
            next = next.min(Duration::from_millis((530 - since % 530) as u64 + 1));
        }
        if caret != self.caret_on {
            self.caret_on = caret;
            redraw = true;
        }
        // The working dot blinks with the same slow beat: two redraws a second.
        let pulse = if visible && self.busy() {
            let ms = self.pulse_since.elapsed().as_millis();
            next = next.min(Duration::from_millis((700 - ms % 700) as u64 + 1));
            if (ms / 700) % 2 == 0 { 1. } else { 0.3 }
        } else {
            1.
        };
        if pulse != self.pulse {
            self.pulse = pulse;
            redraw = true;
        }
        if let Some((_, at)) = &self.copied {
            let left = Duration::from_millis(1500).saturating_sub(at.elapsed());
            if left.is_zero() {
                self.copied = None;
                redraw = true;
            } else {
                next = next.min(left);
            }
        }
        if let Some((_, expires)) = &self.flash {
            let left = expires.saturating_duration_since(now);
            if left.is_zero() {
                self.flash = None;
                redraw = true;
            } else {
                next = next.min(left);
            }
        }
        if let Some(due) = checkpoint_due {
            next = next.min(due);
        }
        if let Some(due) = self.code_search.due {
            next = next.min(due.saturating_duration_since(now));
        }
        // The canvas below a finished reply is a pane tall: following it
        // down would scroll the reply out of sight.
        if changed && self.follow && self.active + 1 == self.conv.turns.len() && !self.canvas_open() {
            self.scroll.scroll_to_bottom();
        }
        if redraw {
            cx.notify();
        }
        // Frame rate only while something is actually moving.
        if revealing || self.terminal_hot() {
            next = Duration::from_millis(16);
        }
        next = next.min(self.browser.next_poll());
        next.max(Duration::from_millis(8))
    }

    pub(crate) fn handle(&mut self, v: Value, cx: &mut Context<Self>) {
        if v["method"] == "vibe/host_prompt" {
            let params = &v["params"];
            if params["sessionId"].as_str() == self.conv.session_id.as_deref() {
                if let (Some(id), Some(text)) = (params["requestId"].as_u64(), params["text"].as_str()) {
                    self.conv.pending.insert(id, Pending::Prompt);
                    self.conv.turns.push(Turn::new(text.into(), true));
                    self.active = self.conv.turns.len() - 1;
                    self.follow = true;
                }
            }
            return;
        }
        if v["method"] == "vibe/host_approval" {
            let params = &v["params"];
            if let Some(option) = params["option"].as_str() {
                for item in self.conv.turns.iter_mut().flat_map(|turn| &mut turn.items) {
                    if let Item::Ask { request_id, chosen, .. } = item {
                        if *request_id == params["requestId"] {
                            *chosen = Some(option.to_owned());
                        }
                    }
                }
            }
            return;
        }
        let method = v.get("method").and_then(Value::as_str).map(str::to_string);
        let id = v.get("id").cloned();
        match (method, id) {
            (Some(method), Some(id)) => self.handle_request(&method, id, &v["params"]),
            (Some(method), None) => {
                if method == "session/update" {
                    let update = &v["params"]["update"];
                    let session = v["params"]["sessionId"].as_str();
                    if self.is_side_session(session) {
                        self.side_update(update);
                        return;
                    }
                    if update["sessionUpdate"] == "usage_update"
                        && (session.is_none() || session != self.conv.session_id.as_deref())
                    {
                        return;
                    }
                    // A subagent's settings aren't this conversation's.
                    let other = session.zip(self.conv.session_id.as_deref()).is_some_and(|(a, b)| a != b);
                    if other && (update.get("configOptions").is_some() || update["sessionUpdate"] == "session_info_update") {
                        return;
                    }
                    self.handle_update(update);
                }
            }
            (None, Some(id)) => self.handle_response(id.as_u64().unwrap_or(0), &v, cx),
            _ => {}
        }
    }

    pub(crate) fn handle_response(&mut self, id: u64, v: &Value, cx: &mut Context<Self>) {
        let Some(kind) = self.conv.pending.remove(&id) else { return };
        let error = v.get("error").map(|e| e["message"].as_str().unwrap_or("The agent returned an error").to_string());
        let needs_auth = v["error"]["code"].as_i64() == Some(AUTH_REQUIRED);
        let result = &v["result"];
        match kind {
            Pending::Init => match error {
                Some(e) => self.conv.status = Status::Failed(self.with_stderr(e)),
                None => {
                    // The agent is back; a later drop starts the retries over.
                    self.reconnect_tries = 0;
                    self.conv.auth_methods = AuthMethod::parse_all(result);
                    let caps = &result["agentCapabilities"];
                    self.conv.can_load_sessions = caps["loadSession"].as_bool().unwrap_or(false);
                    self.conv.can_list_sessions = caps["sessionCapabilities"].get("list").is_some_and(|l| !l.is_null());
                    self.conv.can_read_images =
                        result["agentCapabilities"]["promptCapabilities"]["image"].as_bool().unwrap_or(false);
                    self.conv.can_delete_sessions = result["agentCapabilities"]["sessionCapabilities"].get("delete").is_some();
                    let mcp = &result["agentCapabilities"]["mcpCapabilities"];
                    self.mcp_http = mcp["http"].as_bool().unwrap_or(false);
                    self.mcp_sse = mcp["sse"].as_bool().unwrap_or(false);
                    let restore = self.restore_session.take();
                    // Kept even if it can't reopen: the fresh one uses the same model.
                    self.wanted = restore.as_deref().and_then(|id| session::Choice::load(id, self.conv.agent.id()));
                    if restore.is_some() && !self.conv.can_load_sessions && std::mem::take(&mut self.opening_chat) {
                        self.show_flash(format!("{} can't reopen past conversations", self.conv.agent.label()));
                    }
                    match restore.filter(|_| self.conv.can_load_sessions) {
                        Some(id) => {
                            self.restoring = true;
                            let cwd = self.workspace.to_string_lossy().into_owned();
                            self.load_session(id, cwd);
                        }
                        None => self.new_session(),
                    }
                }
            },
            Pending::NewSession => match error {
                Some(e) if needs_auth => self.conv.status = Status::NeedsAuth(e),
                Some(e) => self.conv.status = Status::Failed(self.with_stderr(e)),
                None => {
                    self.conv.session_id = result["sessionId"].as_str().map(str::to_string);
                    self.adopt_access();
                    self.conv.read_config(result);
                    self.restore_choice();
                    // Test hooks: GX_PROMPT sends a prompt at startup,
                    // GX_SHOW=models|sidebar|settings opens a panel.
                    // GX_ATTACH=path attaches a file first, as a paste would.
                    if let Ok(p) = std::env::var("GX_ATTACH") {
                        // SAFETY: as above.
                        unsafe { std::env::remove_var("GX_ATTACH") };
                        self.add_attachments(&[PathBuf::from(p)]);
                    }
                    if let Some(p) = std::env::var("GX_PROMPT").ok().filter(|_| self.conv.turns.is_empty()) {
                        // SAFETY: single-threaded at this point; clears the hook so it fires once.
                        unsafe { std::env::remove_var("GX_PROMPT") };
                        self.editor.set_text(&p);
                        self.submit(cx);
                    }
                    match std::env::var("GX_SHOW").as_deref() {
                        Ok("models") => self.model_menu = true,
                        Ok("sidebar") => self.sidebar = true,
                        // Only in the split's second pane, so it shows off-centre if it's wrong.
                        Ok("settings") if self.pane_multi && f32::from(self.pane.origin.x) > 0. => self.open_settings(),
                        _ => {}
                    }
                    if self.sidebar {
                        self.refresh_sessions();
                    }
                }
            },
            Pending::List { mut cursors } => {
                self.sessions_loading = false;
                if let Some(e) = error {
                    self.show_flash(format!("Couldn't load conversation history: {e}"));
                    return;
                }
                if cursors.is_empty() {
                    self.sessions.clear();
                }
                let mut seen: HashSet<_> = self.sessions.iter().map(|s| s.id.clone()).collect();
                let remote = self.remote_host.is_some();
                let mut rows = history::listed_rows(self.conv.agent.id(), result, &self.titles);
                rows.retain(|row| {
                    !(remote && std::path::Path::new(&row.cwd) != self.workspace)
                        && !self.hidden.contains(&row.id)
                        && seen.insert(row.id.clone())
                });
                self.sessions.extend(rows);
                self.sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
                if let Some(cursor) = result["nextCursor"].as_str().filter(|c| cursors.insert(c.to_string())) {
                    self.sessions_loading = true;
                    self.conv.request("session/list", json!({"cursor": cursor}), Pending::List { cursors });
                } else {
                    let machine = self.remote_host.as_ref().map(remote::Host::target);
                    let folder = remote.then_some(self.workspace.as_path());
                    cx.global_mut::<history::History>().set_listed(self.conv.agent.id(), machine.as_deref(), folder, &self.sessions);
                }
            }
            Pending::Load => {
                self.conv.replaying = false;
                for t in &mut self.conv.turns {
                    t.running = false;
                    // An earlier chat sent as a text block is a chip again,
                    // not the whole transcript spelled out in the prompt.
                    compose::restore_prompt_attachments(&mut t.prompt, &mut t.attachments);
                    // A data URL in replay text can span several chunks.
                    compose::restore_prompt_images(&mut t.prompt, &mut t.attachments);
                }
                self.save_transcript();
                self.active = self.conv.turns.len().saturating_sub(1);
                let restoring = std::mem::take(&mut self.restoring);
                // Picked from history, so say why it didn't open.
                if let (true, Some(e)) = (std::mem::take(&mut self.opening_chat) && restoring, &error) {
                    self.show_flash(format!("Couldn't reopen that conversation: {e}"));
                }
                match error {
                    // The saved conversation is gone: start afresh in its folder.
                    Some(_) if restoring => {
                        self.conv.session_id = None;
                        self.conv.title = None;
                        self.conv.turns.clear();
                        self.selection.clear();
                        let flash = self.flash.take();
                        self.new_session();
                        self.flash = flash;
                    }
                    Some(e) => {
                        self.wanted = None;
                        self.show_flash(e);
                    }
                    None => {
                        self.conv.read_config(result);
                        self.restore_choice();
                        self.load_checkpoints();
                    }
                }
            }
            Pending::Prompt => {
                self.unread = true;
                // Stay on the reply: the canvas only scrolls to its caret once
                // someone types in it.
                if self.prompt_expanded {
                    self.editor.reveal = false;
                }
                if let Some(t) = self.conv.turns.last_mut() {
                    t.running = false;
                    t.ended = Some(Instant::now());
                    if let Some(e) = error {
                        t.items.push(Item::Notice(e.clone()));
                        self.show_flash(e.clone());
                        if needs_auth {
                            self.conv.status = Status::NeedsAuth(e);
                        }
                    } else {
                        if result["stopReason"].as_str() == Some("end_turn") {
                            let reply = t.items.iter().rev().find_map(|i| if let Item::Text { text, .. } = i { Some(text.clone()) } else { None });
                            let body = reply.map(|r| clip(r.lines().find(|l| !l.trim().is_empty()).unwrap_or_default(), 120));
                            self.pending_notice = Some(("Done".into(), body.unwrap_or_else(|| "Finished".into())));
                        }
                        t.stopped = match result["stopReason"].as_str() {
                            Some("cancelled") => Some("Stopped".into()),
                            Some("max_tokens") => Some("Reply hit the length limit".into()),
                            Some("max_turn_requests") => Some("Paused after many steps".into()),
                            Some("refusal") => Some("The agent declined".into()),
                            _ => None,
                        };
                    }
                }
                self.checkpoint_turn_end();
                self.save_transcript();
            }
            Pending::SideNew => self.side_session_started(result, error),
            Pending::SidePrompt => self.side_prompt_done(result, error),
            Pending::SideDelete => {}
            Pending::Delete => {
                if let Some(e) = error {
                    self.show_flash(format!("Couldn't delete: {e}"));
                }
                self.cancel_session_refresh();
                self.refresh_sessions();
            }
            Pending::Authenticate => match error {
                Some(e) => self.conv.status = Status::NeedsAuth(e),
                None => {
                    self.conv.status = Status::Starting;
                    self.new_session();
                }
            },
            Pending::SetModel { model, effort } => match error {
                Some(e) => {
                    self.conv.model = model;
                    if let Some(select) = self.conv.effort.as_mut() {
                        select.current = effort;
                    }
                    self.show_flash(e);
                }
                None => {
                    self.conv.read_config(result);
                    self.remember_choice();
                }
            },
            Pending::RestoreChoice { session, step } => {
                if self.conv.session_id.as_ref() != Some(&session) {
                    return;
                }
                match error {
                    Some(e) => {
                        self.wanted = None;
                        self.show_flash(format!("Couldn't go back to this conversation's model: {e}"));
                    }
                    None => {
                        match step {
                            session::Step::Model(value) => self.conv.model = Some(value),
                            session::Step::Effort(value) => {
                                if let Some(select) = self.conv.effort.as_mut() {
                                    select.current = Some(value);
                                }
                            }
                        }
                        self.conv.read_config(result);
                    }
                }
                self.restore_choice();
            }
            Pending::SetMode => match error {
                Some(e) => self.show_flash(e),
                None => self.conv.read_config(result),
            },
        }
    }

    /// Show or act on what the engine raised while handling the agent.
    pub(crate) fn take_engine_events(&mut self) {
        for event in self.conv.take_events() {
            match event {
                engine::Event::Flash(text) => self.show_flash(text),
            }
        }
    }

    /// A `session/update` for this conversation.
    pub(crate) fn handle_update(&mut self, u: &Value) {
        self.conv.apply_update(u, &self.titles);
        self.take_engine_events();
    }

    pub(crate) fn handle_request(&mut self, method: &str, id: Value, params: &Value) {
        if method == "session/request_permission" && self.is_side_session(params["sessionId"].as_str()) {
            self.refuse_side_permission(id);
        } else if method == "session/request_permission" {
            let tool = &params["toolCall"];
            let title = tool["title"].as_str().unwrap_or("take an action").to_string();
            let options = params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    Some(AskOption {
                        id: o["optionId"].as_str()?.to_string(),
                        name: o["name"].as_str().unwrap_or("Allow").to_string(),
                        kind: o["kind"].as_str().unwrap_or_default().to_string(),
                    })
                })
                .collect::<Vec<_>>();
            let kind = tool["kind"].as_str().unwrap_or_default();
            let Some(id) = self.auto_permission(id, &title, kind, &options) else { return };
            self.pending_notice = Some(("Needs your OK".into(), format!("{} wants to {title}", self.conv.agent.label())));
            self.conv.current_turn().items.push(Item::Ask { request_id: id, title, options, chosen: None, auto: false });
        } else if let Some(acp) = self.conv.acp.as_mut() {
            acp.respond_error(id, -32601, "Vibe doesn't support this method");
        }
    }
}
