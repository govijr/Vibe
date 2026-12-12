//! Starting the agent, logging in, MCP servers and listing or loading sessions.

use super::*;

impl Gx {
    // ---------- fx connection ----------

    /// Starts the agent again after its SSH connection dropped, reopening
    /// the conversation it was in.
    pub(crate) fn tick_reconnect(&mut self) -> bool {
        if self.reconnect.as_ref().is_none_or(|(at, _)| Instant::now() < *at) {
            return false;
        }
        self.connect();
        true
    }

    pub(crate) fn connect(&mut self) {
        // Utility panes have their own browser and terminal state, but do not
        // own an agent session. Connecting one would reset its browser.
        if self.pane_kind != PaneKind::Agent { return; }
        // Try again during a pending reconnect still reopens the conversation;
        // switching agents (which clears the session) doesn't.
        if let Some((_, id)) = self.reconnect.take() {
            if self.conv.session_id.as_deref() == Some(id.as_str()) {
                self.restore_session = Some(id);
            }
        }
        self.reset_browser_session();
        self.agent_connection = None;
        self.conv.acp = None;
        self.conv.pending.clear();
        self.sessions_loading = false;
        self.conv.context = None;
        self.flash = None;
        if self.remote_host.is_none() && (!self.workspace.is_dir() || self.workspace == PathBuf::from("/")) {
            self.conv.status = Status::NeedsFolder;
            return;
        }
        self.conv.status = Status::Starting;
        self.wanted = None;
        self.conv.models.clear();
        self.conv.model = None;
        self.conv.modes.clear();
        self.conv.mode = None;
        self.conv.legacy_modes = false;
        self.conv.legacy_models = false;
        self.conv.effort = None;
        self.conv.auth_methods.clear();
        self.auth_tab = None;
        self.conv.can_list_sessions = false;
        self.conv.can_load_sessions = false;
        self.conv.commands.clear();
        self.files = None;
        self.completion = None;
        let agent = self.conv.agent.clone();
        let host = self.remote_host.clone();
        let workspace = self.workspace.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new().name("vibe-agent-connect".into()).spawn(move || {
            let result = if let Some(host) = host {
                Acp::connect_remote(&host, &agent, &workspace).map_err(|e| format!("Couldn't start {}: {e}", agent.label()))
            } else if let Some((bin, args)) = agent.find() {
                Acp::connect(agent.id(), &bin, &args, &agent.env(), &workspace)
                    .map_err(|e| format!("Couldn't start {}: {e}", agent.label()))
            } else {
                Err(format!("{} isn't installed. {}", agent.label(), agent.install_hint()))
            };
            let _ = send.send(result);
            crate::wake::poke();
        });
        match started {
            Ok(_) => self.agent_connection = Some(receive),
            Err(error) => self.conv.status = Status::Failed(format!("Couldn't start {}: {error}", self.conv.agent.label())),
        }
    }

    pub(super) fn tick_agent_connection(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(receive) = &self.agent_connection else { return false };
        let connection = match receive.try_recv() {
            Ok(connection) => connection,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The agent connection stopped during startup.".into()),
        };
        self.agent_connection = None;
        match connection {
            Ok(acp) => {
                self.conv.acp = Some(acp);
                self.conv.request(
                    "initialize",
                    json!({
                        "protocolVersion": 1,
                        "clientCapabilities": {
                            "fs": {"readTextFile": false, "writeTextFile": false},
                            "terminal": false,
                            // gx can run a login command in its terminal panel.
                            "auth": {"terminal": true}
                        },
                        "clientInfo": {"name": "Vibe", "version": env!("CARGO_PKG_VERSION")}
                    }),
                    Pending::Init,
                );
            }
            Err(error) => self.conv.status = Status::Failed(error),
        }
        true
    }

    pub(crate) fn set_agent(&mut self, agent: Agent) {
        self.model_menu = false;
        if agent.id() == self.conv.agent.id() {
            return;
        }
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        self.reset_for_agent(agent);
        self.connect();
    }

    /// Leave the current conversation behind and take up `agent`.
    fn reset_for_agent(&mut self, agent: Agent) {
        save_state("agent", agent.id());
        self.conv.agent = agent;
        self.conv.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.conv.title = None;
        self.conv.session_id = None;
        self.quote = None;
        self.sessions.clear();
        self.sessions_loading = false;
        self.checkpoints = Default::default();
    }

    /// Open a conversation from history, switching to its agent first.
    pub(crate) fn open_chat(&mut self, agent: &str, id: String, cwd: String, title: Option<String>) {
        if agent == self.conv.agent.id() {
            // An empty pane can still be starting its agent. Queue the history
            // selection until initialization reports whether loading is supported.
            if matches!(self.conv.status, Status::Starting) && !self.conv.can_load_sessions && !self.busy() {
                let workspace_changed = !cwd.is_empty() && self.remote_host.is_none() && self.workspace != std::path::Path::new(&cwd);
                if workspace_changed && !self.save_before_workspace_change() { return; }
                if workspace_changed {
                    self.workspace = PathBuf::from(&cwd);
                    self.place = shell::workspace_label(&self.workspace, self.remote_host.as_ref());
                    self.reset_workbench();
                }
                self.restore_session = Some(id);
                self.conv.title = title;
                self.opening_chat = true;
                self.dismiss_sidebar();
                if workspace_changed { self.connect(); }
                return;
            }
            self.load_session(id, cwd);
            return;
        }
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        let Some(agent) = Agent::from_id(agent) else {
            self.show_flash("The agent for that conversation isn't installed anymore");
            return;
        };
        let workspace_changed = !cwd.is_empty() && self.remote_host.is_none() && self.workspace != std::path::Path::new(&cwd);
        if workspace_changed && !self.save_before_workspace_change() {
            return;
        }
        self.save_transcript();
        self.reset_for_agent(agent);
        if workspace_changed {
            self.workspace = PathBuf::from(&cwd);
            self.place = shell::workspace_label(&self.workspace, self.remote_host.as_ref());
            self.reset_workbench();
            save_workspace(&self.workspace);
        } else {
            self.show_conversation_with_tabs();
        }
        self.conv.title = title;
        self.reconnect = None;
        self.restore_session = Some(id);
        self.opening_chat = true;
        self.dismiss_sidebar();
        self.connect();
    }

    /// Start a new agent session with an editable copy of this conversation.
    pub(crate) fn handoff_agent(&mut self, agent: Agent) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        if agent.id() == self.conv.agent.id() || self.conv.turns.is_empty() {
            return;
        }
        let title = self.conv.title.as_deref().unwrap_or("Conversation");
        let transcript = bounded_handoff(&self.conv.turns, self.conv.agent.label(), title);
        let draft = self.editor.text.clone();
        self.save_transcript();
        self.set_agent(agent);
        self.editor.set_text(&format!(
            "Continue this work in the current workspace. The following is the previous conversation; inspect the workspace for its current state. Attachments are listed by name and may need to be provided again.\n\n{transcript}\n\n{}",
            if draft.trim().is_empty() { "Continue where the previous agent left off." } else { &draft }
        ));
        self.show_flash("Handoff prepared. Review the prompt and send when ready.");
    }

    /// An error message, with the agent's last stderr lines when it wrote any.
    pub(crate) fn with_stderr(&self, msg: String) -> String {
        let tail = self.conv.acp.as_ref().and_then(|a| a.stderr_tail(12)).unwrap_or_default();
        // Adapters log progress as "[phase] …" lines; keep the ones that explain.
        let lines: Vec<&str> = tail.lines().filter(|l| !l.trim_start().starts_with('[') && !msg.contains(l.trim())).collect();
        let mut out = msg;
        for l in lines.iter().skip(lines.len().saturating_sub(4)) {
            out.push('\n');
            out.push_str(l);
        }
        out.push_str(&damaged_download_hint(&out));
        out
    }

    /// Log in with one of the agent's methods: a terminal method runs the
    /// agent's login command in the terminal panel, others ask the agent.
    pub(crate) fn start_auth(&mut self, method: AuthMethod) {
        match &method.terminal_args {
            Some(args) => {
                let command = if self.remote_host.is_some() { Some(self.conv.agent.remote_command(args)) } else { self.conv.agent.shell_command(args) };
                let Some(command) = command else {
                    self.show_flash(format!("{} isn't installed", self.conv.agent.label()));
                    return;
                };
                match self.spawn_command_tab(&command) {
                    Ok(tab) => {
                        self.auth_tab = Some(tab);
                        self.conv.status = Status::NeedsAuth(format!("Finish logging in to {} in the terminal below.", self.conv.agent.label()));
                    }
                    Err(e) => self.show_flash(format!("Couldn't open a terminal: {e}")),
                }
            }
            None => {
                self.conv.status = Status::Starting;
                self.conv.request("authenticate", json!({"methodId": method.id}), Pending::Authenticate);
            }
        }
    }

    /// After a terminal login finishes, try starting a session again.
    pub(crate) fn tick_auth(&mut self) -> bool {
        let Some(tab) = self.auth_tab else { return false };
        match self.command_tab_state(tab, 1) {
            Some((false, _, _)) => false,
            _ => {
                self.auth_tab = None;
                if matches!(self.conv.status, Status::NeedsAuth(_)) {
                    self.conv.status = Status::Starting;
                    self.new_session();
                }
                true
            }
        }
    }

    pub(crate) fn wait_message(&self) -> String {
        format!("Wait for {} to finish first", self.conv.agent.label())
    }

    pub(crate) fn show_flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), Instant::now() + FLASH_FOR));
        wake::poke();
    }

    pub(crate) fn choose_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.remote_host.clone() {
            self.open_remote_folder_input(host);
            cx.notify();
            return;
        }
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    this.update(cx, |_, cx| {
                        // Each project opens in its own view beside this one.
                        cx.emit(shell::ShellEvent::OpenProject(path));
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// This view's pane: left, top, width and height in window pixels.
    pub(crate) fn pane_rect(&self, window: &Window) -> (f32, f32, f32, f32) {
        if f32::from(self.pane.size.width) > 0. {
            let (o, sz) = (self.pane.origin, self.pane.size);
            (f32::from(o.x), f32::from(o.y), f32::from(sz.width), f32::from(sz.height))
        } else {
            let vp = window.viewport_size();
            (0., 0., f32::from(vp.width), f32::from(vp.height))
        }
    }

    /// Switch this view to another folder, starting over there.
    pub(crate) fn open_workspace(&mut self, path: PathBuf) {
        self.workspace = path.canonicalize().unwrap_or(path);
        self.place = shell::workspace_label(&self.workspace, self.remote_host.as_ref());
        self.reset_workbench();
        save_workspace(&self.workspace);
        self.conv.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.conv.title = None;
        self.conv.session_id = None;
        self.quote = None;
        self.sessions.clear();
        self.connect();
    }

    pub(crate) fn busy(&self) -> bool {
        self.conv.running() || self.conv.replaying
    }

    /// The expanded prompt fills the pane: in an empty chat, or below the
    /// latest reply once it's done.
    pub(crate) fn canvas_open(&self) -> bool {
        self.prompt_expanded
            && !self.conv.replaying
            && (self.conv.turns.is_empty() || (self.active + 1 == self.conv.turns.len() && !self.busy()))
    }

    /// The MCP servers that are on, in the agent's format. Remote ones are
    /// left out when the agent can't speak their transport.
    pub(crate) fn session_mcp_servers(&mut self) -> Vec<Value> {
        if self.remote_host.is_some() {
            return Vec::new();
        }
        self.reload_mcp();
        let builtin = self
            .browser_mcp
            .as_ref()
            .filter(|_| self.mcp_http && (self.builtin_browser_on() || self.desktop_on()))
            .map(browser_mcp::Server::to_acp);
        let workspace = blank_workspace::acp_server(&self.workspace);
        builtin
            .into_iter()
            .chain(workspace.clone())
            .chain(self.mcp_servers.iter()
            .filter(|s| workspace.as_ref().is_none_or(|builtin| builtin["name"].as_str() != Some(s.name.as_str())))
            .filter(|s| self.mcp_state.is_on(s, &self.workspace))
            .filter(|s| match &s.spec {
                mcp::Spec::Stdio { .. } => true,
                mcp::Spec::Http { sse: false, .. } => self.mcp_http,
                mcp::Spec::Http { sse: true, .. } => self.mcp_sse,
            })
            .map(mcp::Server::to_acp))
            .collect()
    }

    /// Computer use is off until turned on in settings.
    pub(crate) fn desktop_on(&self) -> bool {
        load_state("desktop").as_deref() == Some("on")
    }

    pub(crate) fn desktop_headed(&self) -> bool {
        load_state("desktop_headed").as_deref() == Some("on")
    }

    pub(crate) fn apply_desktop_setting(&mut self) {
        let (on, headed) = (self.desktop_on(), self.desktop_headed());
        if let Some(server) = &self.browser_mcp {
            server.desktop().configure(on, headed);
        }
        if !on {
            // Refuse anything still waiting for an answer.
            for (_, tx) in self.desktop_asks.drain() {
                let _ = tx.send(Err("Computer use was turned off".into()));
            }
        }
    }

    /// Ask "Allow <agent> to <ask>?" in the conversation, for a computer-use call.
    pub(crate) fn ask_desktop(&mut self, call: browser_mcp::Call) {
        let ask = call.args["ask"].as_str().unwrap_or("use another app").to_string();
        self.next_desktop_ask += 1;
        let n = self.next_desktop_ask;
        self.desktop_asks.insert(n, call.reply);
        let options = vec![
            AskOption { id: "allow".into(), name: "Allow for this conversation".into(), kind: "allow_always".into() },
            AskOption { id: "deny".into(), name: "Don't allow".into(), kind: "reject_once".into() },
        ];
        self.pending_notice = Some(("Needs your OK".into(), format!("{} wants to {ask}", self.conv.agent.label())));
        self.conv.current_turn().items.push(Item::Ask { request_id: json!({"gx_desktop": n}), title: ask, options, chosen: None, auto: false });
    }

    pub(crate) fn builtin_browser_on(&self) -> bool {
        !self.mcp_state.disabled.iter().any(|d| d == BUILTIN_BROWSER)
    }

    pub(crate) fn reload_mcp(&mut self) {
        if self.remote_host.is_some() {
            return;
        }
        let (servers, errors) = mcp::load(&self.workspace);
        self.mcp_servers = servers;
        self.mcp_errors = errors;
    }

    pub(crate) fn new_session(&mut self) {
        self.conv.session_id = None;
        self.conv.context = None;
        self.flash = None;
        self.conv.replaying = false;
        self.conv.pending.retain(|_, kind| !matches!(kind, Pending::NewSession | Pending::Load));
        self.reset_browser_session();
        for (_, tx) in self.desktop_asks.drain() {
            let _ = tx.send(Err("The conversation has changed".into()));
        }
        let servers = self.session_mcp_servers();
        self.conv.request(
            "session/new",
            json!({"cwd": self.workspace.to_string_lossy(), "mcpServers": servers}),
            Pending::NewSession,
        );
    }

    pub(crate) fn start_new_conversation(&mut self) {
        self.conv.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.conv.title = None;
        self.quote = None;
        self.dismiss_sidebar();
        self.wanted = None;
        self.new_session();
    }

    pub(crate) fn refresh_sessions(&mut self) {
        if self.sessions_loading || self.conv.acp.is_none() {
            return;
        }
        if !self.conv.can_list_sessions {
            self.sessions.clear();
            return;
        }
        self.sessions_loading = true;
        self.conv.request("session/list", json!({}), Pending::List { cursors: HashSet::new() });
    }

    pub(crate) fn cancel_session_refresh(&mut self) {
        self.conv.pending.retain(|_, kind| !matches!(kind, Pending::List { .. }));
        self.sessions_loading = false;
    }

    pub(crate) fn load_session(&mut self, id: String, cwd: String) {
        if self.conv.session_id.as_deref() == Some(&id) && !self.restoring {
            self.show_conversation_with_tabs();
            return;
        }
        if self.conv.running() {
            self.show_flash(self.wait_message());
            return;
        }
        if !self.conv.can_load_sessions {
            self.show_flash(format!("{} can't reopen past conversations", self.conv.agent.label()));
            return;
        }
        let workspace_changed = !cwd.is_empty() && self.remote_host.is_none() && self.workspace != std::path::Path::new(&cwd);
        if workspace_changed && !self.save_before_workspace_change() {
            return;
        }
        self.conv.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.quote = None;
        self.conv.replaying = true;
        self.reset_browser_session();
        self.conv.last_user_msg = None;
        self.conv.context = None;
        self.flash = None;
        self.conv.pending.retain(|_, kind| !matches!(kind, Pending::NewSession | Pending::Load));
        self.conv.session_id = Some(id.clone());
        self.adopt_access();
        self.wanted = session::Choice::load(&id, self.conv.agent.id());
        if workspace_changed {
            self.workspace = PathBuf::from(&cwd);
            self.place = shell::workspace_label(&self.workspace, self.remote_host.as_ref());
            self.reset_workbench();
            save_workspace(&self.workspace);
        } else {
            self.show_conversation_with_tabs();
        }
        let listed = self.sessions.iter().find(|s| s.id == id).map(|s| history::chat_title(&s.title));
        let title = self.titles.get(&id).cloned().or(listed);
        // Reopening from the last launch keeps the title saved with it.
        self.conv.title = if self.restoring { title.or(self.conv.title.take()) } else { title };
        self.dismiss_sidebar();
        let servers = self.session_mcp_servers();
        self.conv.request("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": servers}), Pending::Load);
    }
}

/// Limit the context sent to another provider. A byte budget is deliberately
/// conservative across languages and does not include the user's next prompt.
fn bounded_handoff(turns: &[Turn], agent: &str, title: &str) -> String {
    const BUDGET: usize = 48_000;
    let render = |t: &Turn| {
        let mut out = format!("## User\n\n{}\n\n", t.prompt);
        for a in &t.attachments { out.push_str(&format!("[Attachment: {} — content not transferred]\n", a.name())); }
        out.push_str(&format!("\n## {agent}\n\n"));
        for item in &t.items {
            match item {
                Item::Text { text, .. } => { out.push_str(text); out.push_str("\n\n"); }
                Item::Tool(tool) => out.push_str(&format!("[Tool: {} — {}]\n", tool.title, tool.status)),
                Item::Plan(entries) => for e in entries { out.push_str(&format!("- {}: {}\n", e.status, e.content)); },
                Item::Notice(note) => out.push_str(&format!("[Notice: {note}]\n")),
                _ => {}
            }
        }
        out
    };
    let rendered: Vec<String> = turns.iter().map(render).collect();
    let mut chosen = Vec::new();
    let mut remaining = BUDGET;
    // Prefer complete recent turns, while reserving room for the first request.
    if let Some(first) = rendered.first().filter(|s| s.len() <= BUDGET / 2) {
        remaining -= first.len();
        chosen.push(0);
    }
    for i in (0..rendered.len()).rev() {
        if chosen.contains(&i) { continue; }
        if rendered[i].len() <= remaining { remaining -= rendered[i].len(); chosen.push(i); }
    }
    chosen.sort_unstable();
    let omitted = rendered.len() - chosen.len();
    let mut out = format!("# {title}\n\n");
    if omitted > 0 { out.push_str(&format!("[{omitted} earlier or oversized turns omitted; consult the original conversation for details.]\n\n")); }
    for i in chosen { out.push_str(&rendered[i]); }
    out
}

#[cfg(test)]
mod handoff_tests {
    use super::*;

    #[test]
    fn handoff_keeps_first_and_recent_turns_within_budget() {
        let turns: Vec<_> = (0..8).map(|i| Turn::new(format!("request {i} {}", "x".repeat(10_000)), false)).collect();
        let text = bounded_handoff(&turns, "Agent", "Example");
        assert!(text.len() < 49_000);
        assert!(text.contains("request 0 "));
        assert!(text.contains("request 7 "));
        assert!(text.contains("omitted"));
    }

    #[test]
    fn oversized_turn_is_not_split_at_a_utf8_boundary() {
        let turns = vec![Turn::new("😀".repeat(20_000), false), Turn::new("latest".into(), false)];
        let text = bounded_handoff(&turns, "Agent", "Example");
        assert!(text.contains("latest"));
        assert!(text.contains("1 earlier or oversized turns omitted"));
    }
}
