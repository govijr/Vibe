//! Starting the agent, logging in, MCP servers and listing or loading sessions.

use super::*;

impl Gx {
    // ---------- fx connection ----------

    pub(crate) fn connect(&mut self) {
        self.reset_browser_session();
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
        let connection = if let Some(host) = &self.remote_host {
            Acp::spawn_remote(host, &agent, &self.workspace)
        } else {
            let Some((bin, args)) = agent.find() else {
                self.conv.status = Status::Failed(format!("{} isn't installed. {}", agent.label(), agent.install_hint()));
                return;
            };
            Acp::spawn(&bin, &args, &agent.env(), &self.workspace).map_err(|error| error.to_string())
        };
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
            Err(e) => self.conv.status = Status::Failed(format!("Couldn't start {}: {e}", agent.label())),
        }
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
        save_state("agent", agent.id());
        self.conv.agent = agent;
        self.conv.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.conv.title = None;
        self.conv.session_id = None;
        self.quote = None;
        self.sessions.clear();
        self.checkpoints = Default::default();
        self.connect();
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
        self.sidebar = false;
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
            self.reset_workbench();
            save_workspace(&self.workspace);
        } else {
            self.show_conversation_with_tabs();
        }
        let listed = self.sessions.iter().find(|s| s.id == id).map(|s| s.title.clone());
        // Reopening from the last launch keeps the title saved with it.
        self.conv.title = if self.restoring { listed.or(self.conv.title.take()) } else { listed };
        self.sidebar = false;
        let servers = self.session_mcp_servers();
        self.conv.request("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": servers}), Pending::Load);
    }
}
