//! Building a conversation view and reopening a saved one.

use super::*;

impl Gx {
    /// A view of `workspace`; with `saved`, it reopens that agent and conversation.
    pub(crate) fn new_restored(
        workspace: PathBuf,
        remote_host: Option<remote::Host>,
        saved: Option<session::SavedChat>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = saved.unwrap_or_default();
        let focus = cx.focus_handle();
        window.focus(&focus);
        // Tick fast only while something is happening; otherwise sleep until
        // another thread pokes `wake` (agent, terminal or tool-call output).
        let wake = wake::signal();
        let ticker = cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_millis(16);
            loop {
                let _ = wake.recv().with_timeout(delay, cx.background_executor()).await;
                match this.update(cx, |this, cx| this.tick(cx)) {
                    Ok(next) => delay = next,
                    Err(_) => break,
                }
            }
        });
        let browser_mcp = remote_host.is_none().then(|| browser_mcp::Server::start().ok()).flatten();
        let mut gx = Self {
            place: shell::workspace_label(&workspace, remote_host.as_ref()),
            remote_host,
            shown: true,
            pane: Bounds::default(),
            pane_focused: true,
            pane_multi: false,
            pane_zoomed: false,
            window_size: (0., 0.),
            workspace,
            agent: std::env::var("GX_AGENT")
                .ok()
                .or_else(|| saved.agent.clone())
                .or_else(|| load_state("agent"))
                .and_then(|id| Agent::from_id(&id))
                .unwrap_or_else(Agent::default_agent),
            acp: None,
            status: Status::Starting,
            pending: HashMap::new(),
            session_id: None,
            restore_session: saved.session_id.clone(),
            wanted: None,
            restoring: false,
            muted_msg: None,
            title: saved.title.clone(),
            turns: Vec::new(),
            active: 0,
            replaying: false,
            last_user_msg: None,
            models: Vec::new(),
            model: None,
            model_menu: false,
            flash: None,
            modes: Vec::new(),
            mode: None,
            legacy_modes: false,
            legacy_models: false,
            effort: None,
            auth_methods: Vec::new(),
            auth_tab: None,
            can_list_sessions: false,
            can_load_sessions: false,
            mode_menu: false,
            access: Default::default(),
            access_menu: false,
            can_read_images: false,
            commands: Vec::new(),
            files: None,
            chats: Vec::new(),
            skills: Vec::new(),
            mentions: Vec::new(),
            completion: None,
            completion_scroll: ScrollHandle::new(),
            attachments: Vec::new(),
            appearance: Appearance::from_id(&load_state("theme").unwrap_or_default()),
            custom_theme: load_state("theme_custom").and_then(|s| theme::Palette::decode(&s)).unwrap_or(theme::DEFAULT_CUSTOM),
            picker: Default::default(),
            zoom: load_state("zoom").and_then(|z| z.parse().ok()).unwrap_or(1.0),
            notify: load_state("notify").as_deref() != Some("off"),
            window_active: true,
            unread: false,
            inbox_count: 0,
            inbox_shown: false,
            covered: false,
            inbox_key: None,
            context: None,
            palette: None,
            query: Editor::default(),
            settings: false,
            exts: Default::default(),
            ext_panels: Default::default(),
            cookie_import: Default::default(),
            agent_reg: Default::default(),
            editor_settings: *cx.global::<workbench::EditorSettings>(),
            code_search: panels::CodeSearch::default(),
            shortcuts: false,
            recording: None,
            shortcut_note: None,
            confirm_delete: None,
            titles: load_state("titles").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            hidden: load_state("hidden").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            can_delete_sessions: false,
            mcp_servers: Vec::new(),
            mcp_errors: Vec::new(),
            mcp_state: mcp::State::load(),
            mcp_http: false,
            mcp_sse: false,
            desktop_asks: HashMap::new(),
            next_desktop_ask: 0,
            _subscriptions: Vec::new(),
            pending_notice: None,
            browser: browser::Browser::default(),
            bench: workbench::Workbench::default(),
            docks: docks::Docks::load(),
            chat_only: false,
            under_bar: true,
            host: None,
            split_chats: Vec::new(),
            chat_tree: shell::Node::Leaf(0),
            chat_focus: 0,
            next_chat: 1,
            has_focus: true,
            chat_drag: None,
            term: terminal::Terminal::default(),
            remote: panels::RemotePicker::default(),
            run: run::Runner::default(),
            browser_mcp,
            sidebar: false,
            all_history_folders: false,
            sessions: Vec::new(),
            sessions_loading: false,
            quote: None,
            doc_media: Default::default(),
            selection: select::Selection::default(),
            minimap_hovered: false,
            minimap_hover: None,
            minimap_card_hovered: false,
            editor: Editor::default(),
            caret_on: true,
            caret_since: Instant::now(),
            history: load_state("history")
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default(),
            history_pos: None,
            history_stash: String::new(),
            copied: None,
            follow: true,
            scroll: ScrollHandle::new(),
            focus,
            _ticker: ticker,
            pulse: 1.,
            pulse_since: Instant::now(),
            checkpoints: Default::default(),
            side_task: None,
        };
        gx._subscriptions = vec![
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                // Catch up on what the background skipped (git status, say).
                wake::poke();
                cx.notify();
            }),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            cx.observe_global::<workbench::EditorSettings>(|this, cx| {
                let settings = *cx.global::<workbench::EditorSettings>();
                let save_mode_changed = this.editor_settings.auto_save != settings.auto_save;
                if this.editor_settings.word_wrap != settings.word_wrap {
                    this.reset_code_horizontal_scroll();
                }
                this.editor_settings = settings;
                if save_mode_changed {
                    this.schedule_editor_save();
                }
                cx.notify();
            }),
        ];
        // While recording a shortcut, the next keystroke is the shortcut,
        // before any binding gets to act on it.
        let me = cx.entity().downgrade();
        gx._subscriptions.push(cx.intercept_keystrokes(move |ev, _, cx| {
            if let Some(gx) = me.upgrade() {
                if gx.update(cx, |this, cx| this.record_keystroke(&ev.keystroke, cx)) {
                    cx.stop_propagation();
                }
            }
        }));
        gx.apply_desktop_setting();
        gx.connect();
        gx
    }
}
