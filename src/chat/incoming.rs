//! Everything that arrives from the agent: responses, session updates and requests.

use super::*;

impl Gx {
    // ---------- incoming messages ----------

    /// Polls everything that arrives from other threads and redraws if it
    /// changed. Returns how long the ticker may sleep before the next tick
    /// (`wake::poke` cuts it short).
    pub(crate) fn tick(&mut self, cx: &mut Context<Self>) -> Duration {
        // WebKitGTK runs on GTK's main loop, which gpui doesn't turn.
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        self.tick_code_search(cx);
        self.tick_workbench(cx);
        self.tick_terminal(cx);
        self.tick_run();
        let mut changed = self.tick_auth();
        let (checkpoints_changed, checkpoint_due) = self.tick_checkpoints(cx);
        changed |= checkpoints_changed;
        let incoming = self.acp.as_ref().map(|a| a.drain()).unwrap_or_default();
        for msg in incoming {
            changed = true;
            match msg {
                Incoming::Message(v) => self.handle(v),
                Incoming::Closed(why) => {
                    self.acp = None;
                    self.side_task_failed("The agent stopped");
                    self.cancel_session_refresh();
                    if !matches!(self.status, Status::Failed(_)) {
                        let hint = damaged_download_hint(&why);
                        self.status = Status::Failed(why + &hint);
                    }
                    if let Some(t) = self.turns.last_mut() {
                        t.running = false;
                        t.ended = Some(Instant::now());
                    }
                    self.unread = true;
                }
            }
        }
        // Reveal streamed text smoothly instead of in network-sized bursts.
        let mut revealing = false;
        for turn in &mut self.turns {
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
            if self.notify && (!self.window_active || !self.shown) {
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
        // Safety net for the few things still polled (extension panels, a
        // dialog's answer): a second in front, rarely in the background.
        next = next.min(if visible { Duration::from_secs(1) } else { Duration::from_secs(30) });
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
        if changed && self.follow && self.active + 1 == self.turns.len() {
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

    pub(crate) fn handle(&mut self, v: Value) {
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
                        && (session.is_none() || session != self.session_id.as_deref())
                    {
                        return;
                    }
                    // A subagent's settings aren't this conversation's.
                    let other = session.zip(self.session_id.as_deref()).is_some_and(|(a, b)| a != b);
                    if other && update.get("configOptions").is_some() {
                        return;
                    }
                    self.handle_update(update);
                }
            }
            (None, Some(id)) => self.handle_response(id.as_u64().unwrap_or(0), &v),
            _ => {}
        }
    }

    pub(crate) fn handle_response(&mut self, id: u64, v: &Value) {
        let Some(kind) = self.pending.remove(&id) else { return };
        let error = v.get("error").map(|e| e["message"].as_str().unwrap_or("The agent returned an error").to_string());
        let needs_auth = v["error"]["code"].as_i64() == Some(AUTH_REQUIRED);
        let result = &v["result"];
        match kind {
            Pending::Init => match error {
                Some(e) => self.status = Status::Failed(self.with_stderr(e)),
                None => {
                    self.auth_methods = AuthMethod::parse_all(result);
                    let caps = &result["agentCapabilities"];
                    self.can_load_sessions = caps["loadSession"].as_bool().unwrap_or(false);
                    self.can_list_sessions = caps["sessionCapabilities"].get("list").is_some_and(|l| !l.is_null());
                    self.can_read_images =
                        result["agentCapabilities"]["promptCapabilities"]["image"].as_bool().unwrap_or(false);
                    self.can_delete_sessions = result["agentCapabilities"]["sessionCapabilities"].get("delete").is_some();
                    let mcp = &result["agentCapabilities"]["mcpCapabilities"];
                    self.mcp_http = mcp["http"].as_bool().unwrap_or(false);
                    self.mcp_sse = mcp["sse"].as_bool().unwrap_or(false);
                    let restore = self.restore_session.take();
                    // Kept even if it can't reopen: the fresh one uses the same model.
                    self.wanted = restore.as_deref().and_then(|id| session::Choice::load(id, self.agent.id()));
                    match restore.filter(|_| self.can_load_sessions) {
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
                Some(e) if needs_auth => self.status = Status::NeedsAuth(e),
                Some(e) => self.status = Status::Failed(self.with_stderr(e)),
                None => {
                    self.session_id = result["sessionId"].as_str().map(str::to_string);
                    self.adopt_access();
                    self.read_config(result);
                    self.restore_choice();
                    // Test hooks: GX_PROMPT sends a prompt at startup,
                    // GX_SHOW=models|sidebar|settings opens a panel.
                    // GX_ATTACH=path attaches a file first, as a paste would.
                    if let Ok(p) = std::env::var("GX_ATTACH") {
                        // SAFETY: as above.
                        unsafe { std::env::remove_var("GX_ATTACH") };
                        self.add_attachments(&[PathBuf::from(p)]);
                    }
                    if let Some(p) = std::env::var("GX_PROMPT").ok().filter(|_| self.turns.is_empty()) {
                        // SAFETY: single-threaded at this point; clears the hook so it fires once.
                        unsafe { std::env::remove_var("GX_PROMPT") };
                        self.editor.set_text(&p);
                        self.submit();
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
                let mut seen: HashSet<_> = self.sessions.iter().map(|s| s.id.as_str()).collect();
                let mut rows = Vec::new();
                for s in result["sessions"].as_array().into_iter().flatten() {
                    let Some(id) = s["sessionId"].as_str() else { continue };
                    let cwd = s["cwd"].as_str().unwrap_or_default();
                    if (self.remote_host.is_some() && std::path::Path::new(cwd) != self.workspace)
                        || self.hidden.iter().any(|hidden| hidden == id)
                        || s["title"].as_str().is_some_and(|t| t.trim_start().starts_with(SIDE_MARK))
                        || !seen.insert(id)
                    {
                        continue;
                    }
                    let title = s["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Untitled");
                    rows.push(SessionRow {
                        id: id.to_string(),
                        title: self.titles.get(id).cloned().unwrap_or_else(|| title.to_string()),
                        cwd: cwd.to_string(),
                        updated: s["updatedAt"].as_str().map(str::to_string),
                    });
                }
                self.sessions.extend(rows);
                self.sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
                if let Some(cursor) = result["nextCursor"].as_str().filter(|c| cursors.insert(c.to_string())) {
                    self.sessions_loading = true;
                    self.request("session/list", json!({"cursor": cursor}), Pending::List { cursors });
                }
            }
            Pending::Load => {
                self.replaying = false;
                for t in &mut self.turns {
                    t.running = false;
                    // A data URL in replay text can span several chunks.
                    compose::restore_prompt_images(&mut t.prompt, &mut t.attachments);
                }
                self.save_transcript();
                self.active = self.turns.len().saturating_sub(1);
                let restoring = std::mem::take(&mut self.restoring);
                match error {
                    // The saved conversation is gone: start afresh in its folder.
                    Some(_) if restoring => {
                        self.session_id = None;
                        self.title = None;
                        self.turns.clear();
                        self.selection.clear();
                        self.new_session();
                    }
                    Some(e) => {
                        self.wanted = None;
                        self.show_flash(e);
                    }
                    None => {
                        self.read_config(result);
                        self.restore_choice();
                        self.load_checkpoints();
                    }
                }
            }
            Pending::Prompt => {
                self.unread = true;
                if let Some(t) = self.turns.last_mut() {
                    t.running = false;
                    t.ended = Some(Instant::now());
                    if let Some(e) = error {
                        t.items.push(Item::Notice(e.clone()));
                        self.show_flash(e.clone());
                        if needs_auth {
                            self.status = Status::NeedsAuth(e);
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
                Some(e) => self.status = Status::NeedsAuth(e),
                None => {
                    self.status = Status::Starting;
                    self.new_session();
                }
            },
            Pending::SetModel { model, effort } => match error {
                Some(e) => {
                    self.model = model;
                    if let Some(select) = self.effort.as_mut() {
                        select.current = effort;
                    }
                    self.show_flash(e);
                }
                None => {
                    self.read_config(result);
                    self.remember_choice();
                }
            },
            Pending::RestoreChoice { session, step } => {
                if self.session_id.as_ref() != Some(&session) {
                    return;
                }
                match error {
                    Some(e) => {
                        self.wanted = None;
                        self.show_flash(format!("Couldn't go back to this conversation's model: {e}"));
                    }
                    None => {
                        match step {
                            session::Step::Model(value) => self.model = Some(value),
                            session::Step::Effort(value) => {
                                if let Some(select) = self.effort.as_mut() {
                                    select.current = Some(value);
                                }
                            }
                        }
                        self.read_config(result);
                    }
                }
                self.restore_choice();
            }
            Pending::SetMode => match error {
                Some(e) => self.show_flash(e),
                None => self.read_config(result),
            },
        }
    }

    pub(crate) fn read_config(&mut self, result: &Value) {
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

    pub(crate) fn current_turn(&mut self) -> &mut Turn {
        if self.turns.is_empty() {
            self.turns.push(Turn::new(String::new(), !self.replaying));
        }
        self.turns.last_mut().unwrap()
    }

    pub(crate) fn handle_update(&mut self, u: &Value) {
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
                    self.show_flash(clip(text, 220));
                }
            }
            "agent_message_chunk" if u["content"]["type"].as_str().is_some_and(|t| t != "text") => {
                if let Some(media) = media::Media::from_content(&u["content"]) {
                    self.current_turn().items.push(Item::Media(media));
                }
            }
            "agent_message_chunk" => {
                let turn = self.current_turn();
                match turn.items.last_mut() {
                    Some(Item::Text { id, text: t, shown }) if *id == msg_id || msg_id.is_none() => {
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
                match turn.items.last_mut() {
                    Some(Item::Thought { text: t }) => t.push_str(text),
                    _ => turn.items.push(Item::Thought { text: text.to_string() }),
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
                let renamed = self.session_id.as_ref().and_then(|id| self.titles.get(id));
                if let Some(title) = renamed.cloned().or(u["title"].as_str().map(str::to_string)) {
                    self.title = Some(title);
                }
            }
            _ => {}
        }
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
            self.pending_notice = Some(("Needs your OK".into(), format!("{} wants to {title}", self.agent.label())));
            self.current_turn().items.push(Item::Ask { request_id: id, title, options, chosen: None, auto: false });
        } else if let Some(acp) = self.acp.as_mut() {
            acp.respond_error(id, -32601, "gx doesn't support this method");
        }
    }
}
