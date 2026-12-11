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
        Self::new_restored_pane(workspace, remote_host, saved, PaneKind::Agent, false, window, cx)
    }

    pub(crate) fn new_restored_pane(
        workspace: PathBuf,
        remote_host: Option<remote::Host>,
        saved: Option<session::SavedChat>,
        pane_kind: PaneKind,
        defer_agent: bool,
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
        let browser_mcp = (remote_host.is_none() && pane_kind == PaneKind::Agent).then(|| browser_mcp::Server::start().ok()).flatten();
        let mut gx = Self {
            place: shell::workspace_label(&workspace, remote_host.as_ref()),
            remote_host,
            shown: true,
            pane: Bounds::default(),
            pane_focused: true,
            usage_reading: None,
            usage_hovered: false,
            navigation_back: false,
            navigation_forward: false,
            pane_multi: false,
            pane_zoomed: false,
            window_size: (0., 0.),
            workspace,
            conv: engine::Conversation::new(
                std::env::var("GX_AGENT")
                    .ok()
                    .or_else(|| saved.agent.clone())
                    .or_else(|| load_state("agent"))
                    .and_then(|id| Agent::from_id(&id))
                    .unwrap_or_else(Agent::default_agent),
                saved.title.clone(),
            ),
            restore_session: saved.session_id.clone(),
            agent_parked: false,
            agent_dormant: defer_agent && pane_kind == PaneKind::Agent,
            agent_connection: None,
            wanted: None,
            restoring: false,
            opening_chat: false,
            reconnect: None,
            reconnect_tries: 0,
            active: 0,
            model_menu: false,
            flash: None,
            auth_tab: None,
            mode_menu: false,
            access_menu: false,
            files: None,
            chats: Vec::new(),
            skills: Vec::new(),
            mentions: Vec::new(),
            completion: None,
            completion_scroll: ScrollHandle::new(),
            attachments: Vec::new(),
            appearance: Appearance::from_id(&load_state("theme").unwrap_or_default()),
            remote_theme_revision: load_state("theme_remote_revision"),
            remote_theme_checked: Instant::now(),
            theme_sent: (theme::Appearance::System, theme::DEFAULT_CUSTOM),
            agent_standing_in: false,
            custom_theme: load_state("theme_custom").and_then(|s| theme::Palette::decode(&s)).unwrap_or(theme::DEFAULT_CUSTOM),
            picker: Default::default(),
            fullscreen: false,
            zoom: theme::clamp_zoom(load_state("zoom").and_then(|z| z.parse().ok()).unwrap_or(1.0)),
            notify: load_state("notify").as_deref() != Some("off"),
            topbar_hovered: false,
            pane_controls_hovered: false,
            window_active: true,
            unread: false,
            inbox_count: 0,
            inbox_shown: false,
            dock_left: 0.,
            docked_w: 0.,
            covered: false,
            inbox_key: None,
            palette: None,
            query: Editor::default(),
            settings: false,
            settings_section: 0,
            exts: Default::default(),
            // Read now, for the extensions pinned to the top bar.
            ext_panels: ext_panel::Panels { installed: ext_panel::installed(), ..Default::default() },
            cookie_import: Default::default(),
            pair_phone: Default::default(),
            agent_reg: Default::default(),
            editor_settings: *cx.global::<workbench::EditorSettings>(),
            code_search: panels::CodeSearch::default(),
            shortcuts: false,
            onboarding: None,
            recording: None,
            shortcut_note: None,
            confirm_delete: None,
            titles: cx.global::<history::History>().titles.clone(),
            hidden: load_state("hidden").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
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
            pane_kind,
            under_bar: true,
            host: None,
            split_chats: Vec::new(),
            chat_tree: shell::Node::Leaf(0),
            expanded_chat: None,
            chat_layout_motion: Default::default(),
            floating_chats: Vec::new(),
            floating_drag: None,
            floating_resize: None,
            chat_focus: 0,
            next_chat: 1,
            has_focus: true,
            chat_drag: None,
            chat_pane_drag: None,
            chat_pane_rects: Vec::new(),
            link_menu: None,
            term: terminal::Terminal::default(),
            remote: panels::RemotePicker::default(),
            run: run::Runner::default(),
            browser_mcp,
            sidebar: false,
            history_menu: false,
            history_list: Default::default(),
            sessions: Vec::new(),
            sessions_loading: false,
            quote: None,
            doc_media: Default::default(),
            selection: select::Selection::default(),
            minimap_hovered: false,
            minimap_hover: None,
            minimap_card_hovered: false,
            editor: Editor::default(),
            prompt_expanded: false,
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
        gx.theme_sent = (gx.appearance, gx.custom_theme);
        gx._subscriptions = vec![
            cx.on_app_quit(|this, _| {
                this.end_previews();
                async {}
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                // Catch up on what the background skipped (git status, say).
                wake::poke();
                cx.notify();
            }),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            cx.observe_global::<history::History>(|this, cx| {
                this.titles = cx.global::<history::History>().titles.clone();
                let title = this.conv.session_id.as_ref().and_then(|id| this.titles.get(id));
                let changed = title.is_some_and(|title| Some(title) != this.conv.title.as_ref());
                if changed {
                    this.conv.title = title.cloned();
                }
                if this.sidebar || changed {
                    cx.notify();
                }
            }),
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
        gx._subscriptions.push(cx.intercept_keystrokes(move |ev, _window, cx| {
            if let Some(gx) = me.upgrade() {
                if gx.update(cx, |this, cx| this.record_keystroke(&ev.keystroke, cx)) {
                    cx.stop_propagation();
                }
            }
        }));
        gx.apply_desktop_setting();
        if gx.pane_kind == PaneKind::Agent && !defer_agent { gx.connect(); }
        gx
    }
}
