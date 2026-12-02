#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod acp;
mod blank_workspace;
mod browser;
mod browser_mcp;
mod desktop;
mod code_keys;
mod code_search;
mod compose;
mod cookies;
mod cookie_import;
mod editor;
mod extensions;
mod ext_panel;
mod registry;
mod file_icons;
mod inbox;
mod mcp;
#[cfg(target_os = "macos")]
mod native_input;
mod keymap;
mod kitty;
mod md;
mod media;
mod panels;
mod platform;
mod pty_host;
mod shortcuts;
mod run;
mod select;
mod session;
mod snapshot;
mod swipe;
mod shell;
mod theme;
mod terminal;
mod updates;
mod wake;
mod remote;
mod docks;
mod themes;
mod workbench;

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    actions, div, point, prelude::*, relative, size, svg, Animation, AnimationExt as _,
    AnyElement, App, Application, AssetSource, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    EntityInputHandler, ExternalPaths, FocusHandle, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString,
    StrikethroughStyle, StyledText, Task, TitlebarOptions, UTF16Selection, Window, WindowBounds,
    WindowOptions,
};
use serde_json::{json, Value};

use acp::{Acp, Agent, AuthMethod, Incoming, AUTH_REQUIRED};
use compose::{Attachment, Completion, Kind, Trigger};
use editor::{Editor, EditorHost, PromptElement, Unit};
use gpui::{linear_color_stop, linear_gradient};
use gpui::FutureExt as _;
use theme::{px, rgb, rgba, Appearance};

actions!(
    gx,
    [
        Submit, Newline, Escape, NewConversation, OpenFolder, NewBlankWorkspace,
        Backspace, BackspaceWord, BackspaceLine, Delete, DeleteWord, DeleteLine,
        Left, Right, SelectLeft, SelectRight, WordLeft, WordRight, SelectWordLeft, SelectWordRight,
        LineStart, LineEnd, SelectLineStart, SelectLineEnd, DocStart, DocEnd, SelectDocStart, SelectDocEnd,
        Up, Down, SelectUp, SelectDown, SelectAll, Copy, Cut, Paste, Undo, Redo, CharacterPalette,
        Complete, CycleMode,
        Quit, CloseWindow, ZoomIn, ZoomOut, ZoomReset, TogglePalette, OpenSettings, OpenExtensions, ExportConversation, CheckForUpdates,
        CycleAppearance, ToggleHistory, Minimize, ToggleBrowser, ToggleChanges, ToggleFiles, ToggleTerminal, SaveFile, Find, FindReplace, SearchWorkspace, Space,
        ToggleComment, ToggleBlockComment, IndentLines, OutdentLines, MoveLineUp, MoveLineDown, CopyLineUp, CopyLineDown,
        DeleteLines, InsertLineBelow, InsertLineAbove, SelectLine, SelectNextOccurrence, FindNext, FindPrevious,
        NewWindow, OpenShortcuts, ToggleSwitcher, SplitRight, SplitDown, TogglePaneZoom, ClosePane, RunApp,
        NextWorkspace, PreviousWorkspace, ToggleInbox,
    ]
);


// ---------- palette ----------
const INK: u32 = 0x1d1d1f;
const BODY: u32 = 0x3a3a3c;
const MUTED: u32 = 0x8a8a8e;
const FAINT: u32 = 0xc7c7cc;
const ACCENT: u32 = 0x4a6cf7;
const LIME: u32 = 0xe2f86b;
const HOVER_BG: u32 = 0xf2f2f4;
const DANGER: u32 = 0xc0392b;

/// How the built-in browser server is recorded when you turn it off.
const BUILTIN_BROWSER: &str = "builtin:gx-browser";

const FADE: usize = 28;

/// Code blocks and diffs longer than this many lines start folded, showing
/// the first `FOLD_PREVIEW`.
const FOLD_AT: usize = 14;
const FOLD_PREVIEW: usize = 8;
/// Expansion keys for folded diffs and code blocks, above the ranges steps use.
const DIFF_FOLD: usize = 2_000_000;
const CODE_FOLD: usize = 3_000_000;

// ---------- model ----------

enum Pending {
    Init,
    NewSession,
    List { cursors: HashSet<String> },
    Load,
    Prompt,
    /// The model and effort from before, for when the agent says no.
    SetModel { model: Option<String>, effort: Option<String> },
    /// Putting a reopened conversation back on what it was using.
    RestoreChoice { session: String, step: session::Step },
    SetMode,
    Delete,
    Authenticate,
}

struct ToolCall {
    id: String,
    name: String,
    raw: Value,
    title: String,
    status: String,
    details: Vec<String>,
    /// Images and files it returned.
    media: Vec<media::Media>,
}

impl ToolCall {
    /// Whether its media is what it was for, like a generated image, rather
    /// than something the agent looked at.
    fn makes_media(&self) -> bool {
        let name = format!("{} {}", self.name, self.title).to_lowercase().replace(['_', '-'], " ");
        ["image generation", "imagegen", "image gen", "generate image", "generate video"].iter().any(|n| name.contains(n))
    }
}

enum Item {
    Text { id: Option<String>, text: String, shown: usize },
    Media(media::Media),
    Thought { text: String },
    Tool(ToolCall),
    Diff { tool_id: String, path: String, old: String, new: String },
    Ask { request_id: Value, title: String, options: Vec<AskOption>, chosen: Option<String> },
    Notice(String),
    Plan(Vec<PlanEntry>),
}

struct PlanEntry {
    content: String,
    status: String,
}

struct AskOption {
    id: String,
    name: String,
    kind: String,
}

struct Turn {
    prompt: String,
    attachments: Vec<Attachment>,
    items: Vec<Item>,
    running: bool,
    expanded: Vec<usize>,
    /// What its replies' images and videos have loaded.
    media: media::Cache,
    /// Why the agent stopped early (cancelled, ran out of tokens…), if it did.
    stopped: Option<String>,
    /// When it was sent here, and when the agent finished it (replayed turns
    /// have neither end).
    started: Instant,
    ended: Option<Instant>,
}

impl Turn {
    fn new(prompt: String, running: bool) -> Self {
        Self { prompt, attachments: Vec::new(), items: Vec::new(), running, expanded: Vec::new(), media: Default::default(), stopped: None, started: Instant::now(), ended: None }
    }

    fn push_replayed_prompt(&mut self, content: &Value) {
        if content["type"] == "image" {
            compose::restore_prompt_images(&mut self.prompt, &mut self.attachments);
            let mime_type = content["mimeType"].as_str().unwrap_or_default();
            let data = content["data"].as_str().unwrap_or_default();
            match Attachment::from_image_data(mime_type, data, self.attachments.len() + 1) {
                Some(image) => self.attachments.push(image),
                None => self.prompt.push_str("[Image unavailable]"),
            }
        } else if let Some(text) = content["text"].as_str() {
            self.prompt.push_str(text);
        }
    }

    fn toggle(&mut self, key: usize) {
        if let Some(pos) = self.expanded.iter().position(|k| *k == key) {
            self.expanded.remove(pos);
        } else {
            self.expanded.push(key);
        }
    }
    fn is_expanded(&self, key: usize) -> bool {
        self.expanded.contains(&key)
    }
}

#[derive(Clone)]
struct ModelOption {
    value: String,
    name: String,
    group: Option<String>,
}

/// A select-style config option the agent offers, like reasoning effort.
struct ConfigSelect {
    id: String,
    current: Option<String>,
    /// (value, name)
    options: Vec<(String, String)>,
}

impl ConfigSelect {
    fn parse(opt: &Value) -> Option<ConfigSelect> {
        let id = opt["id"].as_str()?.to_string();
        let options: Vec<(String, String)> = opt["options"]
            .as_array()?
            .iter()
            .filter_map(|o| {
                let v = o["value"].as_str()?;
                Some((v.to_string(), o["name"].as_str().unwrap_or(v).to_string()))
            })
            .collect();
        (!options.is_empty()).then(|| ConfigSelect { id, current: opt["currentValue"].as_str().map(str::to_string), options })
    }

    fn current_name(&self) -> Option<&str> {
        let c = self.current.as_deref()?;
        Some(self.options.iter().find(|(v, _)| v == c).map(|(_, n)| n.as_str()).unwrap_or(c))
    }
}

#[derive(Clone)]
struct ModeOption {
    value: String,
    name: String,
    description: String,
}

/// A chip in the prompt: its text token, and what it stands for.
#[derive(Clone)]
struct Mention {
    token: String,
    kind: Kind,
    /// A file or folder's absolute path, or a chat's title.
    target: String,
    /// A chat's transcript.
    text: Option<String>,
}

struct SessionRow {
    id: String,
    title: String,
    cwd: String,
    updated: Option<String>,
}

/// Text picked out of the conversation for the next message to quote.
struct Quote {
    turn: usize,
    span: (select::Place, select::Place),
    text: String,
}

enum Status {
    NeedsFolder,
    Starting,
    Ready,
    /// The agent wants you to log in before it starts a session.
    NeedsAuth(String),
    Failed(String),
}

struct Gx {
    remote_host: Option<remote::Host>,
    workspace: PathBuf,
    /// What the title shows for this folder: "project" or "project › task".
    place: String,
    /// Whether this is the project or task in front; the others keep
    /// working out of sight.
    shown: bool,
    /// Where this view's pane is in the window, in window pixels. Set by
    /// the shell before each draw; empty means the whole window.
    pane: Bounds<Pixels>,
    /// Whether this pane has the keyboard, and whether there are others.
    pane_focused: bool,
    pane_multi: bool,
    pane_zoomed: bool,
    /// The window's size in window pixels, as of the last draw.
    window_size: (f32, f32),
    agent: Agent,
    acp: Option<Acp>,
    status: Status,
    pending: HashMap<u64, Pending>,
    session_id: Option<String>,
    /// A conversation from the last launch to reopen once the agent starts.
    restore_session: Option<String>,
    /// The model and effort the conversation being opened was using, until
    /// the agent is back on them.
    wanted: Option<session::Choice>,
    /// That conversation is loading; if it can't, a fresh one starts instead.
    restoring: bool,
    /// A message being left out (start-up chatter), so its later chunks are too.
    muted_msg: Option<String>,
    title: Option<String>,
    turns: Vec<Turn>,
    active: usize,
    replaying: bool,
    last_user_msg: Option<String>,

    models: Vec<ModelOption>,
    model: Option<String>,
    model_menu: bool,
    flash: Option<(String, Instant)>,
    modes: Vec<ModeOption>,
    mode: Option<String>,
    /// The agent lists modes the older way (session/set_mode), not as a config option.
    legacy_modes: bool,
    /// The agent lists models in the older `models` field, set with `session/set_model`.
    legacy_models: bool,
    /// Reasoning effort, when the agent lets you choose it.
    effort: Option<ConfigSelect>,
    /// Ways to log in the agent offered, and the terminal tab running one.
    auth_methods: Vec<AuthMethod>,
    auth_tab: Option<u64>,
    can_list_sessions: bool,
    can_load_sessions: bool,
    mode_menu: bool,
    can_read_images: bool,
    commands: Vec<compose::Command>,
    files: Option<Vec<String>>,
    /// Saved conversations for `@` mentions, read when the menu opens.
    chats: Vec<compose::ChatRef>,
    /// Skills on disk for the `/` menu, read when it opens.
    skills: Vec<compose::Command>,
    /// Files, folders and chats picked from the `@` menu, shown as chips in
    /// the prompt. Each is a token in the text, like `@theme.rs`.
    mentions: Vec<Mention>,
    completion: Option<Completion>,
    completion_scroll: ScrollHandle,
    attachments: Vec<Attachment>,

    appearance: Appearance,
    /// The colours of the Custom theme, and its editor in Settings.
    custom_theme: theme::Palette,
    picker: themes::Picker,
    zoom: f32,
    notify: bool,
    window_active: bool,
    /// A turn ended (or the agent failed) since this conversation was last
    /// on screen: the inbox lists it as finished until you look.
    unread: bool,
    /// How many conversations in the window want you, for the inbox button.
    /// Set by the shell before each draw.
    inbox_count: usize,
    /// The inbox sidebar is open. Set by the shell before each draw.
    inbox_shown: bool,
    /// The window's workspace cards or project switcher are over this pane.
    covered: bool,
    /// The inbox state last reported to the workspace (split chats only).
    inbox_key: Option<inbox::Key>,
    /// Context window use from the agent: (tokens used, window size).
    context: Option<(u64, u64)>,
    palette: Option<panels::Palette>,
    query: Editor,
    settings: bool,
    /// The Extensions panel, shown in the settings overlay's place.
    exts: extensions::Panel,
    ext_panels: ext_panel::Panels,
    cookie_import: cookie_import::Dialog,
    agent_reg: registry::Panel,
    editor_settings: workbench::EditorSettings,
    code_search: panels::CodeSearch,
    /// The keyboard shortcuts window, and the command waiting for new keys.
    shortcuts: bool,
    recording: Option<&'static str>,
    shortcut_note: Option<String>,
    confirm_delete: Option<String>,
    /// Conversation names you've changed, by session id; kept in ~/.gx/titles.
    titles: HashMap<String, String>,
    /// Conversations deleted here that the agent can't delete itself.
    hidden: Vec<String>,
    can_delete_sessions: bool,
    mcp_servers: Vec<mcp::Server>,
    mcp_errors: Vec<String>,
    mcp_state: mcp::State,
    /// Which remote MCP transports the agent accepts (stdio always works).
    mcp_http: bool,
    mcp_sse: bool,
    /// Open "Allow the agent to use <app>?" questions: id → where the answer goes.
    desktop_asks: HashMap<u64, std::sync::mpsc::Sender<Result<String, String>>>,
    next_desktop_ask: u64,
    _subscriptions: Vec<gpui::Subscription>,
    /// A notification to post once this batch of messages is handled.
    pending_notice: Option<(String, String)>,
    browser: browser::Browser,
    /// The changes / files side panel.
    bench: workbench::Workbench,
    /// Width of the side panel (browser or workbench) once dragged, in points.
    /// Where the tools sit, and the docks' sizes.
    docks: docks::Docks,
    /// A chat pane from Split: only a conversation, inside its workspace's
    /// window. Its workspace (`host`) has the tools.
    chat_only: bool,
    /// Whether a split-off chat's pane runs up under its host's top bar.
    under_bar: bool,
    host: Option<gpui::WeakEntity<Gx>>,
    /// The chat area, split between this conversation (0) and `split_chats`.
    split_chats: Vec<(u64, gpui::Entity<Gx>)>,
    chat_tree: shell::Node,
    chat_focus: u64,
    next_chat: u64,
    /// Whether this view holds the keyboard, read each frame.
    has_focus: bool,
    /// A chat divider being dragged: which split, its axis, and its area in window points.
    chat_drag: Option<(Vec<bool>, shell::Axis, shell::Rect)>,
    term: terminal::Terminal,
    remote: panels::RemotePicker,
    run: run::Runner,
    /// The built-in MCP server that lets the agent use the browser.
    browser_mcp: Option<browser_mcp::Server>,

    sidebar: bool,
    all_history_folders: bool,
    sessions: Vec<SessionRow>,
    sessions_loading: bool,

    quote: Option<Quote>,
    /// Media in the Markdown file being previewed, with that file's path.
    doc_media: std::cell::RefCell<(String, media::Cache)>,
    /// Text selected in the turn on screen.
    selection: select::Selection,
    minimap_hovered: bool,
    /// Which turn's dash the pointer is on in the left rail.
    minimap_hover: Option<usize>,
    minimap_card_hovered: bool,
    editor: Editor,
    caret_on: bool,
    caret_since: Instant,
    /// Sent prompts, oldest first, kept across launches in ~/.gx/history.
    history: Vec<String>,
    /// While browsing history with ↑/↓: how far back, and the draft to return to.
    history_pos: Option<usize>,
    history_stash: String,
    copied: Option<(String, Instant)>,
    follow: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _ticker: Task<()>,
    /// The working dot's opacity, stepped by `tick`.
    pulse: f32,
    pulse_since: Instant,
}

impl Gx {
    /// A view of `workspace`; with `saved`, it reopens that agent and conversation.
    fn new_restored(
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

    // ---------- fx connection ----------

    fn connect(&mut self) {
        self.reset_browser_session();
        self.acp = None;
        self.pending.clear();
        self.sessions_loading = false;
        self.context = None;
        self.flash = None;
        if self.remote_host.is_none() && (!self.workspace.is_dir() || self.workspace == PathBuf::from("/")) {
            self.status = Status::NeedsFolder;
            return;
        }
        self.status = Status::Starting;
        self.wanted = None;
        self.models.clear();
        self.model = None;
        self.modes.clear();
        self.mode = None;
        self.legacy_modes = false;
        self.legacy_models = false;
        self.effort = None;
        self.auth_methods.clear();
        self.auth_tab = None;
        self.can_list_sessions = false;
        self.can_load_sessions = false;
        self.commands.clear();
        self.files = None;
        self.completion = None;
        let agent = self.agent.clone();
        let connection = if let Some(host) = &self.remote_host {
            Acp::spawn_remote(host, &agent, &self.workspace)
        } else {
            let Some((bin, args)) = agent.find() else {
                self.status = Status::Failed(format!("{} isn't installed. {}", agent.label(), agent.install_hint()));
                return;
            };
            Acp::spawn(&bin, &args, &agent.env(), &self.workspace).map_err(|error| error.to_string())
        };
        match connection {
            Ok(acp) => {
                self.acp = Some(acp);
                self.request(
                    "initialize",
                    json!({
                        "protocolVersion": 1,
                        "clientCapabilities": {
                            "fs": {"readTextFile": false, "writeTextFile": false},
                            "terminal": false,
                            // gx can run a login command in its terminal panel.
                            "auth": {"terminal": true}
                        },
                        "clientInfo": {"name": "gx", "version": env!("CARGO_PKG_VERSION")}
                    }),
                    Pending::Init,
                );
            }
            Err(e) => self.status = Status::Failed(format!("Couldn't start {}: {e}", agent.label())),
        }
    }

    fn set_agent(&mut self, agent: Agent) {
        self.model_menu = false;
        if agent.id() == self.agent.id() {
            return;
        }
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        save_state("agent", agent.id());
        self.agent = agent;
        self.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.title = None;
        self.session_id = None;
        self.quote = None;
        self.sessions.clear();
        self.connect();
    }

    /// An error message, with the agent's last stderr lines when it wrote any.
    fn with_stderr(&self, msg: String) -> String {
        let tail = self.acp.as_ref().and_then(|a| a.stderr_tail(12)).unwrap_or_default();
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
    fn start_auth(&mut self, method: AuthMethod) {
        match &method.terminal_args {
            Some(args) => {
                let command = if self.remote_host.is_some() { Some(self.agent.remote_command(args)) } else { self.agent.shell_command(args) };
                let Some(command) = command else {
                    self.show_flash(format!("{} isn't installed", self.agent.label()));
                    return;
                };
                match self.spawn_command_tab(&command) {
                    Ok(tab) => {
                        self.auth_tab = Some(tab);
                        self.status = Status::NeedsAuth(format!("Finish logging in to {} in the terminal below.", self.agent.label()));
                    }
                    Err(e) => self.show_flash(format!("Couldn't open a terminal: {e}")),
                }
            }
            None => {
                self.status = Status::Starting;
                self.request("authenticate", json!({"methodId": method.id}), Pending::Authenticate);
            }
        }
    }

    /// After a terminal login finishes, try starting a session again.
    fn tick_auth(&mut self) -> bool {
        let Some(tab) = self.auth_tab else { return false };
        match self.command_tab_state(tab, 1) {
            Some((false, _, _)) => false,
            _ => {
                self.auth_tab = None;
                if matches!(self.status, Status::NeedsAuth(_)) {
                    self.status = Status::Starting;
                    self.new_session();
                }
                true
            }
        }
    }

    fn wait_message(&self) -> String {
        format!("Wait for {} to finish first", self.agent.label())
    }

    fn show_flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), Instant::now() + FLASH_FOR));
        wake::poke();
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) {
        if let Some(acp) = self.acp.as_mut() {
            let id = acp.request(method, params);
            self.pending.insert(id, kind);
        }
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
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
    fn pane_rect(&self, window: &Window) -> (f32, f32, f32, f32) {
        if f32::from(self.pane.size.width) > 0. {
            let (o, sz) = (self.pane.origin, self.pane.size);
            (f32::from(o.x), f32::from(o.y), f32::from(sz.width), f32::from(sz.height))
        } else {
            let vp = window.viewport_size();
            (0., 0., f32::from(vp.width), f32::from(vp.height))
        }
    }

    /// Switch this view to another folder, starting over there.
    fn open_workspace(&mut self, path: PathBuf) {
        self.workspace = path.canonicalize().unwrap_or(path);
        self.place = shell::workspace_label(&self.workspace, self.remote_host.as_ref());
        self.reset_workbench();
        save_workspace(&self.workspace);
        self.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.title = None;
        self.session_id = None;
        self.quote = None;
        self.sessions.clear();
        self.connect();
    }

    fn busy(&self) -> bool {
        self.turns.last().is_some_and(|t| t.running) || self.replaying
    }

    /// The MCP servers that are on, in the agent's format. Remote ones are
    /// left out when the agent can't speak their transport.
    fn session_mcp_servers(&mut self) -> Vec<Value> {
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
    fn desktop_on(&self) -> bool {
        load_state("desktop").as_deref() == Some("on")
    }

    fn desktop_headed(&self) -> bool {
        load_state("desktop_headed").as_deref() == Some("on")
    }

    fn apply_desktop_setting(&mut self) {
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
    fn ask_desktop(&mut self, call: browser_mcp::Call) {
        let ask = call.args["ask"].as_str().unwrap_or("use another app").to_string();
        self.next_desktop_ask += 1;
        let n = self.next_desktop_ask;
        self.desktop_asks.insert(n, call.reply);
        let options = vec![
            AskOption { id: "allow".into(), name: "Allow for this conversation".into(), kind: "allow_always".into() },
            AskOption { id: "deny".into(), name: "Don't allow".into(), kind: "reject_once".into() },
        ];
        self.pending_notice = Some(("Needs your OK".into(), format!("{} wants to {ask}", self.agent.label())));
        self.current_turn().items.push(Item::Ask { request_id: json!({"gx_desktop": n}), title: ask, options, chosen: None });
    }

    fn builtin_browser_on(&self) -> bool {
        !self.mcp_state.disabled.iter().any(|d| d == BUILTIN_BROWSER)
    }

    fn reload_mcp(&mut self) {
        if self.remote_host.is_some() {
            return;
        }
        let (servers, errors) = mcp::load(&self.workspace);
        self.mcp_servers = servers;
        self.mcp_errors = errors;
    }

    fn new_session(&mut self) {
        self.session_id = None;
        self.context = None;
        self.flash = None;
        self.replaying = false;
        self.pending.retain(|_, kind| !matches!(kind, Pending::NewSession | Pending::Load));
        self.reset_browser_session();
        for (_, tx) in self.desktop_asks.drain() {
            let _ = tx.send(Err("The conversation has changed".into()));
        }
        let servers = self.session_mcp_servers();
        self.request(
            "session/new",
            json!({"cwd": self.workspace.to_string_lossy(), "mcpServers": servers}),
            Pending::NewSession,
        );
    }

    fn start_new_conversation(&mut self) {
        self.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.title = None;
        self.quote = None;
        self.sidebar = false;
        self.wanted = None;
        self.new_session();
    }

    fn refresh_sessions(&mut self) {
        if self.sessions_loading || self.acp.is_none() {
            return;
        }
        if !self.can_list_sessions {
            self.sessions.clear();
            return;
        }
        self.sessions_loading = true;
        self.request("session/list", json!({}), Pending::List { cursors: HashSet::new() });
    }

    fn cancel_session_refresh(&mut self) {
        self.pending.retain(|_, kind| !matches!(kind, Pending::List { .. }));
        self.sessions_loading = false;
    }

    fn load_session(&mut self, id: String, cwd: String) {
        if self.turns.last().is_some_and(|t| t.running) {
            self.show_flash(self.wait_message());
            return;
        }
        if !self.can_load_sessions {
            self.show_flash(format!("{} can't reopen past conversations", self.agent.label()));
            return;
        }
        let workspace_changed = !cwd.is_empty() && self.remote_host.is_none() && self.workspace != std::path::Path::new(&cwd);
        if workspace_changed && !self.save_before_workspace_change() {
            return;
        }
        self.turns.clear();
        self.selection.clear();
        self.active = 0;
        self.quote = None;
        self.replaying = true;
        self.reset_browser_session();
        self.last_user_msg = None;
        self.context = None;
        self.flash = None;
        self.pending.retain(|_, kind| !matches!(kind, Pending::NewSession | Pending::Load));
        self.session_id = Some(id.clone());
        self.wanted = session::Choice::load(&id, self.agent.id());
        if workspace_changed {
            self.workspace = PathBuf::from(&cwd);
            self.reset_workbench();
            save_workspace(&self.workspace);
        } else {
            self.show_conversation_with_tabs();
        }
        let listed = self.sessions.iter().find(|s| s.id == id).map(|s| s.title.clone());
        // Reopening from the last launch keeps the title saved with it.
        self.title = if self.restoring { listed.or(self.title.take()) } else { listed };
        self.sidebar = false;
        let servers = self.session_mcp_servers();
        self.request("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": servers}), Pending::Load);
    }

    fn submit(&mut self) {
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
    fn retry(&mut self, t: usize) {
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
    fn edit_prompt(&mut self, t: usize) {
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

    fn send(&mut self, text: String, prompt: String, attachments: Vec<Attachment>) {
        let Some(session) = self.session_id.clone() else { return };
        let mut blocks = Vec::new();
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
        self.request("session/prompt", json!({"sessionId": session, "prompt": blocks}), Pending::Prompt);
    }

    /// Pick up where a stopped reply left off.
    fn resume(&mut self) {
        if self.busy() || !matches!(self.status, Status::Ready) {
            return;
        }
        if let Some(t) = self.turns.last_mut() {
            t.stopped = None;
        }
        self.send("Continue".into(), "Continue where you left off.".into(), Vec::new());
    }

    fn cancel(&mut self) {
        if let Some(server) = &self.browser_mcp { server.cancel_browser_calls(); }
        self.browser.cancel_calls("The agent turn was stopped");
        if let (Some(acp), Some(session)) = (self.acp.as_mut(), self.session_id.clone()) {
            if self.turns.last().is_some_and(|t| t.running) {
                acp.notify("session/cancel", json!({"sessionId": session}));
            }
        }
    }

    fn set_model(&mut self, value: String) {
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

    fn set_effort(&mut self, value: String) {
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

    fn choice_before(&self) -> Pending {
        Pending::SetModel { model: self.model.clone(), effort: self.effort.as_ref().and_then(|e| e.current.clone()) }
    }

    fn request_model(&mut self, session: &str, value: &str, kind: Pending) {
        if self.legacy_models {
            self.request("session/set_model", json!({"sessionId": session, "modelId": value}), kind);
        } else {
            self.request("session/set_config_option", json!({"sessionId": session, "configId": "model", "value": value}), kind);
        }
    }

    /// Note which model and effort this conversation uses, for when it's reopened.
    fn remember_choice(&self) {
        let Some(session) = &self.session_id else { return };
        let effort = self.effort.as_ref().and_then(|e| e.current.clone());
        if self.model.is_some() || effort.is_some() {
            session::Choice { agent: self.agent.id().to_string(), model: self.model.clone(), effort }.save(session);
        }
    }

    /// A conversation just opened: put it back on the model and effort it was
    /// using, one change at a time, then it's ready. Until then nothing can
    /// be sent, so a prompt never goes to the wrong model.
    fn restore_choice(&mut self) {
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

    fn set_mode(&mut self, value: String) {
        self.mode_menu = false;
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

    fn cycle_mode(&mut self) {
        if self.modes.len() < 2 {
            return;
        }
        let ix = self.modes.iter().position(|m| Some(&m.value) == self.mode.as_ref()).map_or(0, |i| (i + 1) % self.modes.len());
        let next = self.modes[ix].value.clone();
        self.set_mode(next);
    }

    fn mode_name(&self) -> Option<String> {
        let m = self.mode.as_ref()?;
        Some(self.modes.iter().find(|o| &o.value == m).map(|o| o.name.clone()).unwrap_or_else(|| m.clone()))
    }

    fn answer_permission(&mut self, turn: usize, item: usize, option: String) {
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

    // ---------- incoming messages ----------

    /// Polls everything that arrives from other threads and redraws if it
    /// changed. Returns how long the ticker may sleep before the next tick
    /// (`wake::poke` cuts it short).
    fn tick(&mut self, cx: &mut Context<Self>) -> Duration {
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
        let incoming = self.acp.as_ref().map(|a| a.drain()).unwrap_or_default();
        for msg in incoming {
            changed = true;
            match msg {
                Incoming::Message(v) => self.handle(v),
                Incoming::Closed(why) => {
                    self.acp = None;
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

    fn handle(&mut self, v: Value) {
        let method = v.get("method").and_then(Value::as_str).map(str::to_string);
        let id = v.get("id").cloned();
        match (method, id) {
            (Some(method), Some(id)) => self.handle_request(&method, id, &v["params"]),
            (Some(method), None) => {
                if method == "session/update" {
                    let update = &v["params"]["update"];
                    let session = v["params"]["sessionId"].as_str();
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

    fn handle_response(&mut self, id: u64, v: &Value) {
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
                self.save_transcript();
            }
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

    fn read_config(&mut self, result: &Value) {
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

    fn current_turn(&mut self) -> &mut Turn {
        if self.turns.is_empty() {
            self.turns.push(Turn::new(String::new(), !self.replaying));
        }
        self.turns.last_mut().unwrap()
    }

    fn handle_update(&mut self, u: &Value) {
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

    fn handle_request(&mut self, method: &str, id: Value, params: &Value) {
        if method == "session/request_permission" {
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
                .collect();
            self.pending_notice = Some(("Needs your OK".into(), format!("{} wants to {title}", self.agent.label())));
            self.current_turn().items.push(Item::Ask { request_id: id, title, options, chosen: None });
        } else if let Some(acp) = self.acp.as_mut() {
            acp.respond_error(id, -32601, "gx doesn't support this method");
        }
    }

    // ---------- input ----------

    fn touch_caret(&mut self) {
        self.bench.file.code.reveal = self.bench.editing_code;
        self.caret_on = true;
        self.caret_since = Instant::now();
        self.flash = None;
        self.update_completion();
    }

    /// The text changed: stop browsing history.
    fn edited(&mut self) {
        if let Some(p) = self.palette.as_mut() {
            p.selected = 0;
            p.scroll.set_offset(gpui::point(px(0.), px(0.)));
            if matches!(p.mode, panels::PaletteMode::CodeSearch) {
                self.queue_code_search();
            } else if matches!(p.mode, panels::PaletteMode::FileName(_)) {
                self.bench.file_error = None;
            }
            self.caret_since = Instant::now();
            self.caret_on = true;
            return;
        }
        self.history_pos = None;
        self.touch_caret();
        if self.bench.editing_code && self.bench.field_ref().is_none() {
            self.schedule_editor_save();
        }
        if self.bench.editing_find {
            self.find_incremental();
        }
    }

    /// The editor that typing goes to: the palette's field while it's open.
    fn ed(&mut self) -> &mut Editor {
        if self.palette.is_some() {
            &mut self.query
        } else if self.cookie_import_shown() {
            &mut self.cookie_import.filter
        } else if self.settings && self.picker.editing_hex {
            &mut self.picker.hex
        } else if self.browser.editing_address {
            &mut self.browser.address
        } else if self.bench.editing_message {
            &mut self.bench.message
        } else if self.bench.field_ref().is_some() {
            self.bench.field().unwrap()
        } else if self.bench.editing_code {
            &mut self.bench.file.code
        } else {
            &mut self.editor
        }
    }

    /// Whether typing goes to a one-line field in a side panel rather than the prompt.
    fn side_input(&self) -> bool {
        self.browser.editing_address || self.bench.editing_message || self.bench.editing_code || self.bench.field_ref().is_some() || (self.settings && self.picker.editing_hex) || self.cookie_import_shown()
    }

    /// Show `/command` or `@file` suggestions for the token under the cursor.
    fn update_completion(&mut self) {
        let cursor = self.editor.cursor();
        let Some((trigger, range)) = compose::token_at(&self.editor.text, cursor) else {
            self.completion = None;
            return;
        };
        let query = self.editor.text[range.start + 1..cursor].to_string();
        let query = query.as_str();
        let fresh = !self.completion.as_ref().is_some_and(|c| c.trigger == trigger && c.range.start == range.start);
        let choices = match trigger {
            Trigger::Slash => {
                if fresh && self.remote_host.is_none() {
                    self.skills = compose::list_skills(&self.workspace);
                }
                // The agent's own commands win over a skill of the same name.
                let mut all: Vec<compose::Command> = self.commands.iter().map(|c| compose::Command { kind: Kind::Command, path: None, ..c.clone() }).collect();
                all.extend(self.skills.iter().filter(|s| !self.commands.iter().any(|c| c.name == s.name)).cloned());
                all.extend(compose::app_actions());
                compose::slash_choices(&all, query)
            }
            Trigger::File if self.remote_host.is_some() => Vec::new(),
            Trigger::File => {
                if self.files.is_none() && matches!(self.status, Status::Ready | Status::Starting) {
                    self.files = Some(compose::list_files(&self.workspace));
                }
                if fresh {
                    self.load_chat_refs();
                }
                let mut c = compose::file_choices(self.files.as_deref().unwrap_or_default(), query);
                c.extend(compose::chat_choices(&self.chats, query, &self.workspace, self.session_id.as_deref()));
                c
            }
        };
        if choices.is_empty() {
            self.completion = None;
            return;
        }
        let selected = match &self.completion {
            Some(c) if !fresh => c.selected.min(choices.len() - 1),
            _ => 0,
        };
        self.completion = Some(Completion { trigger, range, choices, selected });
        self.reveal_completion();
    }

    /// Put the chosen suggestion in place of the token. Returns false when
    /// there was nothing to accept.
    fn accept_completion(&mut self, ix: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.completion.take() else { return false };
        let Some(choice) = c.choices.get(ix.unwrap_or(c.selected)).cloned() else { return false };
        let range = c.range.start..c.range.end.min(self.editor.text.len());
        match choice.kind {
            Kind::Command if range.start == 0 => {
                self.editor.select_range(range);
                self.editor.insert(&choice.insert);
            }
            // Agents only read a command at the very start, so one picked
            // mid-sentence moves there and the caret stays at the end.
            Kind::Command => {
                self.remove_token(range);
                let rest = self.editor.text.trim().to_string();
                self.editor.set_text(&format!("{}{rest}", choice.insert));
                let end = self.editor.text.len();
                self.editor.move_to(end);
            }
            // A skill becomes a chip; its instructions go along when sent.
            Kind::Skill => {
                let name = choice.label.clone();
                match std::fs::read_to_string(&choice.insert) {
                    Ok(body) => {
                        let text = format!("Instructions from {} (files it mentions are relative to that folder):\n\n{body}", choice.insert);
                        self.insert_mention(range, &name, &name, Kind::Skill, name.trim_start_matches('/').to_string(), Some(text));
                    }
                    Err(e) => self.show_flash(format!("Couldn't read that skill: {e}")),
                }
            }
            // gx's own commands run now and leave the text as it was.
            Kind::Action => {
                self.remove_token(range);
                self.run_app_command(&choice.insert, cx);
            }
            // Files, folders and chats become chips in the text.
            Kind::File | Kind::Folder => {
                let path = self.workspace.join(&choice.insert);
                let name = format!("@{}{}", choice.label, if choice.kind == Kind::Folder { "/" } else { "" });
                let rel = format!("@{}{}", choice.insert, if choice.kind == Kind::Folder { "/" } else { "" });
                let target = path.to_string_lossy().into_owned();
                self.insert_mention(range, &name, &rel, choice.kind, target, None);
            }
            Kind::Chat => {
                let Some(chat) = self.chats.iter().find(|c| c.id == choice.insert).cloned() else { return false };
                let text = chat
                    .path
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .or_else(|| compose::claude_transcript(&chat.id));
                if text.is_none() {
                    self.show_flash("gx hasn't seen this chat's messages yet. Open it from history once to make them available.");
                }
                let name = format!("@{}", chat.title.chars().take(40).collect::<String>().trim().replace(' ', "\u{a0}"));
                self.insert_mention(range, &name, &name, Kind::Chat, chat.title.clone(), text);
            }
        }
        self.history_pos = None;
        self.caret_since = Instant::now();
        self.caret_on = true;
        true
    }

    /// A `/` command gx handles itself.
    fn run_app_command(&mut self, name: &str, cx: &mut Context<Self>) {
        match name {
            "new" => {
                if self.busy() {
                    self.show_flash(self.wait_message());
                } else {
                    self.start_new_conversation();
                }
            }
            "history" => self.toggle_sidebar(),
            "changes" => self.open_workbench(workbench::Tab::Changes, cx),
            "files" => self.open_workbench(workbench::Tab::Files, cx),
            "terminal" => self.open_terminal(),
            "browser" => {
                if !self.browser.open {
                    self.toggle_browser();
                }
            }
            "export" => self.export(cx),
            "settings" => self.open_settings(),
            _ => {}
        }
    }

    /// Delete a typed `@…` or `/…` token, and one of the spaces around it.
    fn remove_token(&mut self, range: std::ops::Range<usize>) {
        let text = &self.editor.text;
        let mut r = range;
        if text[r.end..].starts_with(' ') && (r.start == 0 || text[..r.start].ends_with(' ')) {
            r.end += 1;
        }
        self.editor.select_range(r);
        self.editor.insert("");
    }

    /// Put a chip's token (`name`, like `@theme.rs`) where the typed `@…`
    /// was. A second mention with the same name uses `path` instead, so
    /// tokens stay distinct.
    fn insert_mention(&mut self, range: std::ops::Range<usize>, name: &str, path: &str, kind: Kind, target: String, text: Option<String>) {
        let existing = self.mentions.iter().find(|m| m.target == target).map(|m| m.token.clone());
        let token = existing.clone().unwrap_or_else(|| {
            let short = name.to_string();
            if self.mentions.iter().any(|m| m.token == short) {
                path.to_string()
            } else {
                short
            }
        });
        self.editor.select_range(range);
        self.editor.insert(&format!("{token} "));
        if existing.is_none() {
            self.mentions.push(Mention { token, kind, target, text });
        }
    }

    /// Where each chip's token sits in the prompt, and the command at its
    /// start, as spans for the editor to draw as pills.
    fn prompt_chips(&self) -> Vec<editor::Chip> {
        let text = &self.editor.text;
        let mut out: Vec<editor::Chip> = Vec::new();
        let bg: gpui::Hsla = rgba(0x4a6cf71c).into();
        let ink: gpui::Hsla = rgb(INK).into();
        for m in &self.mentions {
            for (start, _) in text.match_indices(m.token.as_str()) {
                let end = start + m.token.len();
                let before_ok = start == 0 || text[..start].ends_with([' ', '\n']);
                let after_ok = end == text.len() || text[end..].starts_with([' ', '\n']);
                if !before_ok || !after_ok || out.iter().any(|c| c.range.start < end && start < c.range.end) {
                    continue;
                }
                if m.kind == Kind::Skill {
                    out.push(editor::Chip { range: start..end, icon: None, bg, text: rgb(ACCENT).into() });
                    continue;
                }
                let name = m.token.trim_start_matches('@');
                let icon = match m.kind {
                    Kind::File => {
                        let (ch, color) = file_icons::glyph(name);
                        editor::ChipIcon::Glyph { ch, font: "seti".into(), color: color.into() }
                    }
                    Kind::Folder => editor::ChipIcon::Svg { path: "icons/files.svg".into(), color: rgb(ACCENT).into() },
                    _ => editor::ChipIcon::Svg { path: "icons/chat.svg".into(), color: rgb(ACCENT).into() },
                };
                out.push(editor::Chip { range: start..end, icon: Some(icon), bg, text: ink });
            }
        }
        // A known command at the very start reads as a chip too.
        if let Some(word) = text.strip_prefix('/').map(|t| t.split([' ', '\n']).next().unwrap_or_default()) {
            if !word.is_empty() && self.commands.iter().any(|c| c.name == word) {
                out.push(editor::Chip { range: 0..word.len() + 1, icon: None, bg, text: rgb(ACCENT).into() });
            }
        }
        out
    }

    /// The chip whose token ends right at the caret, to delete as one piece.
    fn chip_before_caret(&self) -> Option<std::ops::Range<usize>> {
        if self.editor.selected_text().is_some() {
            return None;
        }
        let cursor = self.editor.cursor();
        self.prompt_chips().into_iter().map(|c| c.range).find(|r| r.end == cursor || (r.end + 1 == cursor && self.editor.text[r.end..].starts_with(' ')))
    }

    /// The prompt as the agent should read it: chip tokens become paths or
    /// chat titles, and the chips' files and chats become attachments.
    fn expand_mentions(&mut self, text: &str) -> (String, Vec<Attachment>) {
        let mut out = text.to_string();
        let mut extra = Vec::new();
        for m in std::mem::take(&mut self.mentions) {
            if !out.contains(m.token.as_str()) {
                continue;
            }
            match m.kind {
                Kind::Skill => {
                    out = out.replace(m.token.as_str(), &format!("(use the \"{}\" skill)", m.target));
                    if let Some(t) = m.text {
                        extra.push(Attachment::Text { name: format!("Skill \"{}\"", m.target), text: t });
                    }
                }
                Kind::Chat => {
                    out = out.replace(m.token.as_str(), &format!("the earlier chat \"{}\"", m.target));
                    if let Some(t) = m.text {
                        let t = if t.len() > 60_000 {
                            let mut cut = t.len() - 60_000;
                            while !t.is_char_boundary(cut) {
                                cut += 1;
                            }
                            format!("(earlier part left out)\n\n{}", &t[cut..])
                        } else {
                            t
                        };
                        extra.push(Attachment::Chat { title: m.target.clone(), text: t });
                    }
                }
                _ => {
                    let path = PathBuf::from(&m.target);
                    let rel = compose::relative(&self.workspace, &path);
                    let rel = if m.kind == Kind::Folder { format!("{rel}/") } else { rel };
                    out = out.replace(m.token.as_str(), &format!("@{rel}"));
                    // Files are picked up from the @path; folders and images are attached here.
                    if m.kind == Kind::Folder {
                        extra.push(Attachment::File { path });
                    } else if let Some(a @ Attachment::Image { .. }) = Attachment::from_path(&path) {
                        extra.push(a);
                    }
                }
            }
        }
        (out, extra)
    }

    /// Chats for the `@` menu: gx's saved ones, then the agent's history.
    fn load_chat_refs(&mut self) {
        let mut chats = compose::list_chats();
        for s in &self.sessions {
            let file_id = compose::chat_file_name(&s.id).trim_end_matches(".md").to_string();
            if let Some(c) = chats.iter_mut().find(|c| c.id == file_id) {
                c.id = s.id.clone();
                continue;
            }
            let when = s.updated.as_deref().and_then(|u| u.get(..10)).unwrap_or_default().to_string();
            chats.push(compose::ChatRef { id: s.id.clone(), title: s.title.clone(), path: None, cwd: s.cwd.clone(), when });
        }
        self.chats = chats;
        if self.sessions.is_empty() && matches!(self.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
    }

    fn move_completion(&mut self, down: bool) -> bool {
        let Some(c) = self.completion.as_mut() else { return false };
        let n = c.choices.len();
        c.selected = if down { (c.selected + 1) % n } else { (c.selected + n - 1) % n };
        self.reveal_completion();
        true
    }

    /// Keep the highlighted suggestion in view; section headings are
    /// children of the list too, so they count.
    fn reveal_completion(&self) {
        let Some(c) = &self.completion else { return };
        let mut child = 0;
        let mut last = None;
        for (i, ch) in c.choices.iter().enumerate() {
            if last != Some(ch.kind) {
                child += 1;
                last = Some(ch.kind);
            }
            if i == c.selected {
                break;
            }
            child += 1;
        }
        self.completion_scroll.scroll_to_item(child);
    }

    /// Where this conversation's transcript is saved, for `@` mentions in later chats.
    fn transcript_path(&self) -> Option<PathBuf> {
        let id = self.session_id.as_ref()?;
        Some(compose::chats_dir()?.join(compose::chat_file_name(id)))
    }

    /// Save the conversation so later chats can `@` mention it.
    fn save_transcript(&self) {
        if self.turns.iter().all(|t| t.prompt.is_empty() && t.attachments.is_empty() && t.items.is_empty()) {
            return;
        }
        let Some(path) = self.transcript_path() else { return };
        let title = self.title.clone().unwrap_or_else(|| clip(self.turns.first().map(|t| t.prompt.as_str()).unwrap_or("Conversation"), 60));
        let body = self.to_markdown(&title);
        // Line two records the folder, so this folder's chats list first.
        let body = match body.split_once('\n') {
            Some((head, rest)) => format!("{head}\n<!-- cwd: {} -->{rest}", self.workspace.to_string_lossy()),
            None => body,
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, body);
    }

    fn add_attachments(&mut self, paths: &[PathBuf]) {
        for p in paths {
            match Attachment::from_path(p) {
                // Dropped or pasted files join the text as chips; images stay as thumbnails.
                Some(Attachment::File { .. }) if self.remote_host.is_some() => {
                    self.show_flash("Use a path on the remote host in your prompt.");
                }
                Some(Attachment::File { path }) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let rel = compose::relative(&self.workspace, &path);
                    let at = self.editor.cursor();
                    let needs_space = at > 0 && !self.editor.text[..at].ends_with([' ', '\n']);
                    if needs_space {
                        self.editor.insert(" ");
                    }
                    let at = self.editor.cursor();
                    self.insert_mention(at..at, &format!("@{name}"), &format!("@{rel}"), Kind::File, path.to_string_lossy().into_owned(), None);
                }
                Some(a) => self.attachments.push(a),
                None => {}
            }
        }
        self.focus_last_turn();
    }

    /// Attachments only show in the box under the latest turn.
    fn focus_last_turn(&mut self) {
        let last = self.turns.len().saturating_sub(1);
        if self.active != last {
            self.selection.clear();
        }
        self.active = last;
        self.follow = true;
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection.text() {
            self.copy_text("selection".into(), text, cx);
        }
    }

    /// Quote the selected text in the next message.
    fn quote_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(span), Some(text)) = (self.selection.span(), self.selection.text()) else { return };
        self.quote = Some(Quote { turn: self.active, span, text: text.trim().to_string() });
        self.selection.clear();
        window.focus(&self.focus);
        // The box is under the latest turn; there, stay where you were reading.
        if self.active + 1 != self.turns.len() {
            self.focus_last_turn();
            self.scroll.scroll_to_bottom();
        }
        self.touch_caret();
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        let images: Vec<_> = item.iter().flat_map(|item| item.entries()).filter_map(|entry| {
            match entry {
                gpui::ClipboardEntry::Image(image) => Some(image.clone()),
                _ => None,
            }
        }).collect();
        #[cfg(target_os = "macos")]
        let images = if images.is_empty() { compose::mac_pasteboard::images() } else { images };
        if !images.is_empty() {
            for image in images {
                let n = self.attachments.len() + 1;
                let ext = image.format.mime_type().rsplit(['/', '\\']).next().unwrap_or("png").replace("svg+xml", "svg");
                self.attachments.push(Attachment::Image {
                    name: format!("Pasted image {n}.{ext}"),
                    image: std::sync::Arc::new(image),
                });
            }
            self.focus_last_turn();
            return;
        }
        let Some(text) = item.and_then(|item| item.text()) else { return };
        match compose::paths_in_text(&text) {
            Some(paths) => self.add_attachments(&paths),
            None => self.editor.insert(&text.replace("\r\n", "\n")),
        }
    }

    fn escape(&mut self) {
        if self.model_menu || self.sidebar || self.mode_menu || self.run.menu {
            self.run.menu = false;
            self.model_menu = false;
            self.mode_menu = false;
            self.sidebar = false;
        } else if self.selection.span().is_some() {
            self.selection.clear();
        } else if self.quote.is_some() {
            self.quote = None;
        } else if self.turns.last().is_some_and(|t| t.running) {
            self.cancel();
        } else if self.editor.selected_text().is_some() {
            let c = self.editor.cursor();
            self.editor.move_to(c);
        }
    }

    fn history_up(&mut self) {
        let next = self.history_pos.map_or(0, |p| p + 1);
        let Some(entry) = self.history.iter().rev().nth(next).cloned() else { return };
        if self.history_pos.is_none() {
            self.history_stash = self.editor.text.clone();
        }
        self.history_pos = Some(next);
        self.editor.set_text(&entry);
    }

    fn history_down(&mut self) {
        match self.history_pos {
            Some(0) => {
                self.history_pos = None;
                let stash = std::mem::take(&mut self.history_stash);
                self.editor.set_text(&stash);
            }
            Some(p) => {
                if let Some(entry) = self.history.iter().rev().nth(p - 1).cloned() {
                    self.history_pos = Some(p - 1);
                    self.editor.set_text(&entry);
                }
            }
            None => {}
        }
    }

    fn copy_text(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some((key, Instant::now()));
        cx.notify();
    }

    fn was_copied(&self, key: &str) -> bool {
        self.copied.as_ref().is_some_and(|(k, _)| k == key)
    }

    fn on_mouse_down_input(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        self.selection.clear();
        let ix = self.editor.index_for_mouse(ev.position);
        match ev.click_count {
            2 => self.editor.select_word_at(ix),
            n if n >= 3 => self.editor.select_all(),
            _ if ev.modifiers.shift => self.editor.select_to(ix),
            _ => self.editor.move_to(ix),
        }
        self.editor.selecting = true;
        self.touch_caret();
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(side) = self.docks.resizing {
            let (x, y, pane_w, pane_h) = self.pane_rect(window);
            let (mx, my, z) = (f32::from(ev.position.x), f32::from(ev.position.y), self.zoom);
            let side_max = (pane_w / z - 380.).max(240.);
            match side {
                docks::Side::Left => self.docks.left_w = Some(((mx - x) / z).clamp(240., side_max)),
                docks::Side::Right => self.docks.right_w = Some(((x + pane_w - mx) / z).clamp(240., side_max)),
                docks::Side::Bottom => self.docks.bottom_h = Some(((y + pane_h - my) / z).clamp(120., (pane_h / z - 160.).max(120.))),
            }
            cx.notify();
            return;
        }
        if let Some((path, axis, area)) = self.chat_drag.clone() {
            if ev.dragging() {
                let r = match axis {
                    shell::Axis::Row => (f32::from(ev.position.x) - area.x) / area.w.max(1.),
                    shell::Axis::Column => (f32::from(ev.position.y) - area.y) / area.h.max(1.),
                };
                self.chat_tree.set_ratio(&path, r);
                cx.notify();
                return;
            }
            self.chat_drag = None;
        }
        if self.picker.drag.is_some() && ev.dragging() {
            self.picker_drag_to(ev.position);
            cx.notify();
            return;
        }
        if self.bench.file.code.selecting && ev.dragging() {
            self.bench.file.code.move_to_point(ev.position, true);
            self.bench.file.code.reveal = true;
            cx.notify();
            return;
        }
        if self.editor.selecting && ev.dragging() {
            let ix = self.editor.index_for_mouse(ev.position);
            self.editor.select_to(ix);
            cx.notify();
            return;
        }
        if self.selection.dragging && ev.dragging() {
            self.drag_selection(ev.position);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.editor.selecting = false;
        if std::mem::take(&mut self.selection.dragging) {
            // The selection's buttons appear once the drag ends.
            cx.notify();
        }
        self.bench.file.code.selecting = false;
        if self.picker.drag.take().is_some() {
            self.save_custom_theme();
        }
        if self.docks.resizing.take().is_some() {
            self.docks.save_sizes();
        }
        self.chat_drag = None;
    }

    /// Wire the prompt box's keyboard actions onto the root element.
    fn with_actions(&self, root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        macro_rules! edit {
            ($root:expr, $action:ty, |$this:ident| $body:expr) => {
                $root.on_action(cx.listener(|$this, _: &$action, _, cx| {
                    $body;
                    $this.edited();
                    cx.notify();
                }))
            };
        }
        macro_rules! nav {
            ($root:expr, $action:ty, |$this:ident| $body:expr) => {
                $root.on_action(cx.listener(|$this, _: &$action, _, cx| {
                    $body;
                    $this.touch_caret();
                    cx.notify();
                }))
            };
        }
        let root = edit!(root, Newline, |this| {
            if this.bench.editing_find {
                this.find_step(false)
            } else if this.bench.editing_repo {
            } else {
                this.ed().insert("\n")
            }
        });
        let root = edit!(root, Backspace, |this| {
            let chip = if this.palette.is_none() && !this.side_input() { this.chip_before_caret() } else { None };
            if let Some(r) = chip {
                this.editor.select_range(r);
                this.editor.insert("");
            } else if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() && this.code_backspace_pair() {
            } else if this.palette.is_none() && !this.side_input() && this.editor.cursor() == 0 && this.editor.selected_text().is_none() && !this.attachments.is_empty() {
                this.attachments.pop();
            } else {
                this.ed().backspace(Unit::Char)
            }
        });
        let root = edit!(root, BackspaceWord, |this| this.ed().backspace(Unit::Word));
        let root = edit!(root, BackspaceLine, |this| this.ed().backspace(Unit::Line));
        let root = edit!(root, Delete, |this| this.ed().delete(Unit::Char));
        let root = edit!(root, DeleteWord, |this| this.ed().delete(Unit::Word));
        let root = edit!(root, DeleteLine, |this| this.ed().delete(Unit::Line));
        let root = edit!(root, Undo, |this| this.ed().undo());
        let root = edit!(root, Space, |this| this.ed().insert(" "));
        let root = edit!(root, Redo, |this| this.ed().redo());
        let root = nav!(root, Left, |this| this.ed().left(false));
        let root = nav!(root, Right, |this| this.ed().right(false));
        let root = nav!(root, SelectLeft, |this| this.ed().left(true));
        let root = nav!(root, SelectRight, |this| this.ed().right(true));
        let root = nav!(root, WordLeft, |this| this.ed().word_left(false));
        let root = nav!(root, WordRight, |this| this.ed().word_right(false));
        let root = nav!(root, SelectWordLeft, |this| this.ed().word_left(true));
        let root = nav!(root, SelectWordRight, |this| this.ed().word_right(true));
        let root = nav!(root, LineStart, |this| this.ed().line_start(false));
        let root = nav!(root, LineEnd, |this| this.ed().line_end(false));
        let root = nav!(root, SelectLineStart, |this| this.ed().line_start(true));
        let root = nav!(root, SelectLineEnd, |this| this.ed().line_end(true));
        let root = nav!(root, DocStart, |this| this.ed().doc_start(false));
        let root = nav!(root, DocEnd, |this| this.ed().doc_end(false));
        let root = nav!(root, SelectDocStart, |this| this.ed().doc_start(true));
        let root = nav!(root, SelectDocEnd, |this| this.ed().doc_end(true));
        let root = nav!(root, SelectUp, |this| this.ed().vertical(false, true));
        let root = nav!(root, SelectDown, |this| this.ed().vertical(true, true));
        let root = nav!(root, SelectAll, |this| this.ed().select_all());
        let root = root.on_action(cx.listener(|this, _: &Up, _, cx| {
            if this.palette.is_some() {
                this.move_palette(false);
            } else if this.bench.editing_code {
                this.bench.file.code.vertical(false, false);
                this.touch_caret();
            } else if this.side_input() {
                this.ed().doc_start(false);
            } else if !this.move_completion(false) {
                if this.history_pos.is_some() || !this.editor.vertical(false, false) {
                    this.history_up();
                }
                this.touch_caret();
            }
            cx.notify();
        }));
        let root = root.on_action(cx.listener(|this, _: &Down, _, cx| {
            if this.palette.is_some() {
                this.move_palette(true);
            } else if this.bench.editing_code {
                this.bench.file.code.vertical(true, false);
                this.touch_caret();
            } else if this.side_input() {
                this.ed().doc_end(false);
            } else if !this.move_completion(true) {
                if this.history_pos.is_some() && this.editor.on_last_line() {
                    this.history_down();
                } else {
                    this.editor.vertical(true, false);
                }
                this.touch_caret();
            }
            cx.notify();
        }));
        root.on_action(cx.listener(|this, _: &Submit, window, cx| {
            if this.palette.is_some() {
                this.run_palette(None, window, cx);
                cx.notify();
                return;
            }
            // Its filter has nothing to submit, and the prompt behind it mustn't be sent.
            if this.cookie_import_shown() {
                return;
            }
            if this.settings && this.picker.editing_hex {
                this.apply_hex();
                cx.notify();
                return;
            }
            if this.bench.editing_message {
                this.commit_changes(false, cx);
                cx.notify();
                return;
            }
            if this.bench.editing_find {
                this.find_step(true);
                cx.notify();
                return;
            }
            if this.bench.editing_replace {
                this.replace_one();
                cx.notify();
                return;
            }
            if this.bench.editing_repo {
                this.publish_repo(cx);
                cx.notify();
                return;
            }
            if this.bench.editing_code {
                this.code_newline();
                this.edited();
                cx.notify();
                return;
            }
            if this.browser.editing_address {
                let text = this.browser.address.text.clone();
                this.browser.go(&text);
                cx.notify();
                return;
            }
            // Enter picks the highlighted suggestion, unless it's already typed out.
            let typed_out = this.completion.as_ref().is_some_and(|c| {
                c.choices.get(c.selected).is_some_and(|ch| this.editor.text.get(c.range.clone()) == Some(ch.insert.trim()))
            });
            if typed_out {
                this.completion = None;
            }
            if !this.accept_completion(None, cx) {
                this.submit();
                this.touch_caret();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Complete, _, cx| {
            if this.bench.editing_code && this.palette.is_none() {
                this.code_indent();
                this.edited();
            } else {
                this.accept_completion(None, cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleComment, _, cx| this.run_code(workbench::CodeCmd::Comment, cx)))
        .on_action(cx.listener(|this, _: &ToggleBlockComment, _, cx| this.run_code(workbench::CodeCmd::BlockComment, cx)))
        .on_action(cx.listener(|this, _: &IndentLines, _, cx| {
            if this.bench.editing_code {
                this.code_indent();
                this.edited();
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &OutdentLines, _, cx| this.run_code(workbench::CodeCmd::Outdent, cx)))
        .on_action(cx.listener(|this, _: &MoveLineUp, _, cx| this.run_code(workbench::CodeCmd::MoveUp, cx)))
        .on_action(cx.listener(|this, _: &MoveLineDown, _, cx| this.run_code(workbench::CodeCmd::MoveDown, cx)))
        .on_action(cx.listener(|this, _: &CopyLineUp, _, cx| this.run_code(workbench::CodeCmd::CopyUp, cx)))
        .on_action(cx.listener(|this, _: &CopyLineDown, _, cx| this.run_code(workbench::CodeCmd::CopyDown, cx)))
        .on_action(cx.listener(|this, _: &DeleteLines, _, cx| this.run_code(workbench::CodeCmd::DeleteLines, cx)))
        .on_action(cx.listener(|this, _: &InsertLineBelow, _, cx| this.run_code(workbench::CodeCmd::LineBelow, cx)))
        .on_action(cx.listener(|this, _: &InsertLineAbove, _, cx| this.run_code(workbench::CodeCmd::LineAbove, cx)))
        .on_action(cx.listener(|this, _: &SelectLine, _, cx| this.run_code(workbench::CodeCmd::SelectLine, cx)))
        .on_action(cx.listener(|this, _: &SelectNextOccurrence, _, cx| this.run_code(workbench::CodeCmd::NextOccurrence, cx)))
        .on_action(cx.listener(|this, _: &FindNext, _, cx| {
            if !this.bench.find_open {
                this.open_find(false);
                this.bench.blur();
                this.bench.editing_code = true;
            }
            this.find_step(true);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &FindPrevious, _, cx| {
            if !this.bench.find_open {
                this.open_find(false);
                this.bench.blur();
                this.bench.editing_code = true;
            }
            this.find_step(false);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &NewWindow, _, cx| {
            let ws = if this.remote_host.is_some() {
                load_state("workspace").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
            } else {
                this.workspace.clone()
            };
            cx.defer(move |cx| open_main_window(ws, false, cx));
        }))
        .on_action(cx.listener(|this, _: &OpenShortcuts, _, cx| {
            this.open_shortcuts();
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ToggleSwitcher, _, cx| cx.emit(shell::ShellEvent::ToggleSwitcher)))
        .on_action(cx.listener(|_, _: &ToggleInbox, _, cx| cx.emit(shell::ShellEvent::ToggleInbox)))
        .on_action(cx.listener(|_, _: &NextWorkspace, _, cx| cx.emit(shell::ShellEvent::CycleWorkspace { back: false })))
        .on_action(cx.listener(|_, _: &PreviousWorkspace, _, cx| cx.emit(shell::ShellEvent::CycleWorkspace { back: true })))
        .on_action(cx.listener(|_, _: &SplitRight, _, cx| cx.emit(shell::ShellEvent::Split(shell::Axis::Row))))
        .on_action(cx.listener(|_, _: &SplitDown, _, cx| cx.emit(shell::ShellEvent::Split(shell::Axis::Column))))
        .on_action(cx.listener(|this, _: &TogglePaneZoom, _, cx| {
            if this.pane_multi {
                cx.emit(shell::ShellEvent::ToggleZoom)
            }
        }))
        .on_action(cx.listener(|this, _: &ClosePane, _, cx| {
            if this.pane_multi {
                cx.emit(shell::ShellEvent::ClosePane)
            }
        }))
        .on_action(cx.listener(|this, _: &RunApp, _, cx| {
            this.run_shortcut();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Find, _, cx| {
            this.open_find(false);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &FindReplace, _, cx| {
            this.open_find(true);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &SearchWorkspace, window, cx| {
            this.open_code_search(window, cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &SaveFile, _, cx| {
            this.save_file();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &CycleMode, _, cx| {
            this.cycle_mode();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Escape, _, cx| {
            if this.settings && this.picker.editing_hex && !this.cookie_import_shown() {
                this.picker.editing_hex = false;
            } else if std::mem::take(&mut this.shortcuts) {
                this.recording = None;
            } else if this.palette.take().is_some() || std::mem::take(&mut this.settings) || this.dismiss_file_menu() {
            } else if this.bench.editing_message {
                this.bench.editing_message = false;
            } else if this.bench.editing_find || this.bench.editing_replace {
                this.close_find();
            } else if this.bench.editing_repo {
                this.cancel_publish();
            } else if this.bench.editing_code {
                if this.bench.file.code.selected_text().is_some() {
                    let c = this.bench.file.code.cursor();
                    this.bench.file.code.move_to(c);
                } else {
                    this.bench.editing_code = false;
                }
            } else if this.browser.editing_address {
                this.browser.editing_address = false;
                let url = this.browser.tab.url.clone();
                this.browser.address.set_text(&url);
            } else if this.completion.take().is_none() {
                this.escape();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &NewConversation, _, cx| {
            if this.busy() {
                this.show_flash(this.wait_message());
            } else {
                this.start_new_conversation();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenFolder, _, cx| {
            this.choose_folder(cx);
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &NewBlankWorkspace, _, cx| {
            cx.emit(shell::ShellEvent::NewBlankWorkspace);
        }))
        .on_action(cx.listener(|this, _: &Copy, _, cx| {
            if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() {
                if let Some(line) = this.code_line_clip(false) {
                    cx.write_to_clipboard(ClipboardItem::new_string(line));
                    return;
                }
            }
            if let Some(text) = this.ed().selected_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            } else if this.palette.is_none() && !this.side_input() {
                this.copy_selection(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &Cut, _, cx| {
            if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() {
                if let Some(line) = this.code_line_clip(true) {
                    cx.write_to_clipboard(ClipboardItem::new_string(line));
                    this.edited();
                    cx.notify();
                    return;
                }
            }
            if let Some(text) = this.ed().cut() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.edited();
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &Paste, _, cx| {
            if this.bench.editing_code && this.palette.is_none() {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    this.bench.file.code.insert(&t);
                }
            } else if this.palette.is_some() || this.side_input() {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    this.ed().insert(&t.replace('\n', " "));
                }
            } else {
                this.paste(cx);
            }
            this.edited();
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &CharacterPalette, window, _| window.show_character_palette()))
        .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
            if this.palette.take().is_none() && !std::mem::take(&mut this.settings) {
                window.remove_window();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
        .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(theme::step_zoom(true), cx)))
        .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(theme::step_zoom(false), cx)))
        .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.set_zoom(1.0, cx)))
        .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
            if this.palette.is_some() {
                this.palette = None;
            } else {
                window.focus(&this.focus);
                this.open_search_palette(cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenExtensions, _, cx| {
            if this.extensions_shown() {
                this.settings = false;
            } else {
                this.open_extensions(cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
            if this.settings && !this.exts.open {
                this.settings = false;
            } else {
                this.open_settings();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ExportConversation, _, cx| this.export(cx)))
        .on_action(cx.listener(|this, _: &CycleAppearance, _, cx| this.set_appearance(this.appearance.next(), cx)))
        .on_action(cx.listener(|this, _: &ToggleBrowser, _, cx| {
            if !this.on_host(cx, |h, _| h.toggle_browser()) {
                this.toggle_browser();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleChanges, _, cx| {
            if !this.on_host(cx, |h, cx| h.toggle_workbench(workbench::Tab::Changes, cx)) {
                this.toggle_workbench(workbench::Tab::Changes, cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| {
            if !this.on_host(cx, |h, _| h.toggle_terminal()) {
                this.toggle_terminal();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleFiles, _, cx| {
            if !this.on_host(cx, |h, cx| h.toggle_workbench(workbench::Tab::Files, cx)) {
                this.toggle_workbench(workbench::Tab::Files, cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleHistory, _, cx| {
            this.toggle_sidebar();
            cx.notify();
        }))
    }

    // ---------- rendering: turn ----------

    fn render_turn(&self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.turns[t];
        let mut col = div().flex().flex_col().gap_5();
        let group: SharedString = format!("prompt-{t}").into();
        let edit = div()
            .id(ElementId::NamedInteger("edit-prompt".into(), t as u64))
            .text_size(px(11.5))
            .text_color(rgb(0xa5a5aa))
            .opacity(0.)
            .group_hover(group.clone(), |s| s.opacity(1.))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child("Edit")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.edit_prompt(t);
                cx.notify();
            }))
            .into_any_element();
        col = col.child(
            div().group(group).child(row(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.4))
                    .text_color(rgb(INK))
                    .children((!turn.prompt.is_empty()).then(|| {
                        let text = turn.prompt.as_str();
                        self.selectable((0, 0, 0), "\n\n", text, self.marked(t, (0, 0, 0), text, text, Vec::new()))
                    })),
                (!turn.prompt.is_empty() || !turn.attachments.is_empty()).then_some(edit),
            )),
        );
        if !turn.attachments.is_empty() {
            col = col.child(row(render_chips(&turn.attachments, None, cx), None));
        }

        let mut i = 0;
        while i < turn.items.len() {
            match &turn.items[i] {
                Item::Tool(_) | Item::Thought { .. } => {
                    let start = i;
                    while i < turn.items.len() && matches!(turn.items[i], Item::Tool(_) | Item::Thought { .. }) {
                        i += 1;
                    }
                    let is_tail = i == turn.items.len();
                    col = col.child(self.render_steps(t, start..i, turn.running && is_tail, cx));
                    // What a tool made is part of the reply, unless the reply shows it itself.
                    for (n, item) in turn.items[start..i].iter().enumerate() {
                        let Item::Tool(tool) = item else { continue };
                        for (m, media) in tool.media.iter().enumerate().filter(|_| tool.makes_media()) {
                            let in_reply = turn.items.iter().any(|i| matches!(i, Item::Text { text, .. } if media.shown_in(text)));
                            if !in_reply {
                                let id = format!("made-{t}-{}-{m}", start + n);
                                let el = self.render_media(id, media, &self.workspace, theme::content_w(), cx);
                                col = col.child(row(div().flex().child(el), None));
                            }
                        }
                    }
                    continue;
                }
                Item::Text { text, shown, .. } => {
                    let streaming = *shown < text.len();
                    for el in self.render_text(t, i, &text[..*shown], streaming, cx) {
                        col = col.child(el);
                    }
                }
                Item::Media(media) => {
                    let el = self.render_media(format!("media-{t}-{i}"), media, &self.workspace, theme::content_w(), cx);
                    col = col.child(row(div().flex().child(el), None));
                }
                Item::Diff { path, old, new, .. } => {
                    let open = turn.is_expanded(DIFF_FOLD + i);
                    let (el, total) = self.render_diff(t, i + 1, path, old, new, open);
                    let mut block = div().flex().flex_col().child(el);
                    if total > FOLD_AT {
                        block = block.child(self.fold_toggle(t, DIFF_FOLD + i, total - FOLD_PREVIEW, open, cx));
                    }
                    col = col.child(row(block, None));
                }
                Item::Ask { title, options, chosen, .. } => {
                    col = col.child(self.render_ask(t, i, title, options, chosen.as_deref(), cx))
                }
                Item::Notice(_) => {}
                Item::Plan(entries) => col = col.child(render_plan(entries)),
            }
            i += 1;
        }

        if turn.running {
            let waiting = turn.items.iter().any(|it| matches!(it, Item::Ask { chosen: None, .. }));
            let stop = div()
                .id("stop")
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(rgb(0xe6e6e9))
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .hover(|s| s.text_color(rgb(INK)).border_color(rgb(0xcfcfd4)))
                .cursor_pointer()
                .child(div().size(px(7.)).rounded(px(1.5)).bg(rgb(BODY)))
                .child("Stop")
                .child(div().text_color(rgb(FAINT)).child("esc"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel();
                    cx.notify();
                }));
            let mut line = div().flex().items_center().gap_3();
            if !waiting {
                line = line.child(working_dot(self.pulse));
            }
            col = col.child(row(line.child(stop), None));
        }
        if !turn.running && (!turn.items.is_empty() || turn.stopped.is_some()) {
            col = col.child(self.render_turn_actions(t, cx));
        }
        if t + 1 == self.turns.len() && !turn.running {
            col = col.child(row(self.render_input(cx), None));
        }
        col.into_any_element()
    }

    fn render_text(&self, t: usize, item: usize, visible: &str, streaming: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let blocks = md::parse(visible);
        let count = blocks.len();
        let mut out = Vec::new();
        for (b, block) in blocks.into_iter().enumerate() {
            let tail = streaming && b + 1 == count;
            match block {
                md::MdBlock::Code { text, lang } => {
                    out.push(row(self.render_code(format!("code-{t}-{item}-{b}"), (item + 1, b), &text, &lang, (t, CODE_FOLD + item * 1000 + b), cx), None))
                }
                md::MdBlock::Para { text, spans, kind, links } => {
                    // Media that's only linked to is shown under the paragraph:
                    // video and audio, and an image linked on a line of its own.
                    let linked: Vec<_> = links
                        .iter()
                        .filter(|(range, target)| match media::kind(target) {
                            Some(media::Kind::Image) => {
                                let before = text[..range.start].rsplit('\n').next().unwrap_or_default();
                                let after = text[range.end..].split('\n').next().unwrap_or_default();
                                !streaming && before.trim_matches([' ', '•']).is_empty() && after.trim().is_empty()
                            }
                            Some(_) => !streaming,
                            None => false,
                        })
                        .map(|(range, target)| (text[range.clone()].to_string(), target.clone()))
                        .collect();
                    out.push(self.render_para(t, item, b, text, spans, links, kind, tail, cx));
                    for (n, (alt, target)) in linked.into_iter().enumerate() {
                        out.push(self.render_text_media(t, item, (b, n + 1), &alt, &target, cx));
                    }
                }
                md::MdBlock::Media { alt, src } => out.push(self.render_text_media(t, item, (b, 0), &alt, &src, cx)),
                md::MdBlock::Table { rows, header } => out.push(row(self.render_table(t, (item + 1, b), rows, header), None)),
                md::MdBlock::Rule => out.push(row(div().my_1().h(px(1.)).bg(rgb(0xebebed)), None)),
            }
        }
        out
    }

    fn render_text_media(&self, t: usize, item: usize, at: (usize, usize), alt: &str, target: &str, cx: &mut Context<Self>) -> AnyElement {
        let media = media::Media::cached(&self.turns[t].media, item, alt, target);
        let id = format!("media-{t}-{item}-{}-{}", at.0, at.1);
        row(div().flex().child(self.render_media(id, &media, &self.workspace, theme::content_w(), cx)), None)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_para(
        &self,
        t: usize,
        item: usize,
        b: usize,
        text: String,
        spans: Vec<(Range<usize>, md::Span)>,
        links: md::Links,
        kind: md::ParaKind,
        tail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut highlights = span_styles(&spans);
        if tail {
            let len = text.len();
            let mid = floor_boundary(&text, len.saturating_sub(FADE));
            let near = floor_boundary(&text, len.saturating_sub(FADE / 2));
            highlights.push((mid..near, color(0xa0a0a4)));
            highlights.push((near..len, color(0xd4d4d8)));
        }
        let key = (item + 1, b, 0);
        let styled = self.marked(t, key, &text, &text, highlights);
        let layout = styled.layout().clone();
        let (ranges, targets): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        let view = cx.entity().downgrade();
        let paragraph = InteractiveText::new(ElementId::Name(format!("p-{t}-{item}-{b}").into()), styled).on_click(ranges, move |ix, window, cx| {
            let external = window.modifiers().secondary();
            view.update(cx, |this, cx| {
                // The end of a drag over the link, not a click on it.
                if this.selection.span().is_none() {
                    this.open_link(&targets[ix], external, cx);
                }
            })
            .ok();
        });
        let paragraph = self.selection.block(key, "\n\n", text, layout, paragraph);

        let heading = kind == md::ParaKind::Heading;
        let size = if heading { 16. } else { 15. };
        let mut el = div().text_size(px(size)).line_height(relative(1.65)).text_color(rgb(BODY)).child(paragraph);
        match kind {
            md::ParaKind::Heading => el = el.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)),
            md::ParaKind::Quote => el = el.pl_3().border_l_2().border_color(rgb(0xe3e3e6)).text_color(rgb(0x6b6b70)),
            md::ParaKind::Body => {}
        }
        row(el, None)
    }

    /// Web pages open in gx's browser, or outside it with `external`.
    fn open_link(&mut self, url: &str, external: bool, cx: &mut Context<Self>) {
        if external || !url.starts_with("http") {
            cx.open_url(url);
        } else {
            self.show_in_browser(url, cx);
        }
        cx.notify();
    }

    /// Open `url` in the browser panel; a split-off chat uses its workspace's.
    fn show_in_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        if !self.on_host(cx, |host, _| host.open_browser(Some(url))) {
            self.open_browser(Some(url));
        }
    }

    /// `shown` with `highlights`, plus whatever is selected or quoted of its
    /// `text` (an empty line of code is shown as a space).
    fn marked(&self, t: usize, key: select::Key, text: &str, shown: &str, mut highlights: Vec<(Range<usize>, HighlightStyle)>) -> StyledText {
        let background = |c: gpui::Hsla| HighlightStyle { background_color: Some(c), ..Default::default() };
        if let Some(range) = self.quote.as_ref().filter(|q| q.turn == t).and_then(|q| select::covered(key, text, q.span)) {
            highlights.push((range, background(rgb(LIME).into())));
        }
        if let Some(range) = self.selection.span().and_then(|span| select::covered(key, text, span)) {
            highlights.push((range, background(rgba(0x4a6cf733).into())));
        }
        StyledText::new(SharedString::from(shown.to_string())).with_highlights(normalize(highlights))
    }

    /// Quote and Copy, beside the selected text.
    fn render_selection_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.selection.span().filter(|_| !self.selection.dragging)?;
        let item = |id: &'static str, label: &'static str| {
            div().id(id).px_2p5().py_1().rounded_md().hover(|s| s.bg(rgb(HOVER_BG))).cursor_pointer().child(label)
        };
        let copied = self.was_copied("selection");
        let bar = div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014))
            .shadow_md()
            .font_family(".SystemUIFont")
            .text_size(px(12.5))
            .text_color(rgb(INK))
            .whitespace_nowrap()
            .occlude()
            // Pressing a button keeps the selection.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(item("quote-selection", "Quote").on_click(cx.listener(|this, _, window, cx| this.quote_selection(window, cx))))
            .child(item("copy-selection", if copied { "Copied" } else { "Copy" }).on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))));
        self.selection.floating(bar, 124.)
    }

    /// A small text button that copies `text` and says so for a moment.
    fn copy_button(&self, key: String, text: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let copied = self.was_copied(&key);
        div()
            .id(ElementId::Name(format!("copy-{key}").into()))
            .text_size(px(11.5))
            .text_color(rgb(if copied { ACCENT } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child(if copied { "Copied" } else { "Copy" })
            .on_click(cx.listener(move |this, _, _, cx| this.copy_text(key.clone(), text.clone(), cx)))
    }

    fn render_code(&self, key: String, at: (usize, usize), text: &str, lang: &str, fold: (usize, usize), cx: &mut Context<Self>) -> AnyElement {
        let mut lines = div().flex().flex_col().py_2().px_3();
        let total = text.lines().count();
        let (t, fold_key) = fold;
        let open = self.turns[t].is_expanded(fold_key);
        let shown_lines = if total > FOLD_AT && !open { FOLD_PREVIEW } else { total };
        for (n, line) in text.lines().take(shown_lines).enumerate() {
            let shown = if line.is_empty() { " " } else { line };
            let hl: Vec<_> = md::highlight(shown, lang).into_iter().map(|(r, t)| (r, token_style(t))).collect();
            let place = (at.0, at.1, n);
            let sep = if n == 0 { "\n\n" } else { "\n" };
            lines = lines.child(
                div()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(11.5))
                    .line_height(relative(1.7))
                    .text_color(rgb(BODY))
                    .whitespace_nowrap()
                    .child(self.selectable(place, sep, line, self.marked(t, place, line, shown, hl))),
            );
        }
        let group: SharedString = format!("g-{key}").into();
        let bar = div()
            .absolute()
            .top(px(6.))
            .right(px(10.))
            .flex()
            .gap_3()
            .items_center()
            .opacity(if self.was_copied(&key) { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .when(!lang.is_empty(), |d| d.child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(lang.to_string())))
            .child(self.copy_button(key.clone(), text.to_string(), cx));
        div()
            .group(group)
            .relative()
            .rounded_md()
            .bg(rgb(0xf7f7f8))
            .border_1()
            .border_color(rgba(0x0000000a))
            .child(div().id(ElementId::Name(format!("{key}-scroll").into())).overflow_x_scroll().child(lines.child(swipe::keep_for_content())))
            .child(bar)
            .when(total > FOLD_AT, |d| d.child(self.fold_toggle(t, fold_key, total - FOLD_PREVIEW, open, cx)))
            .into_any_element()
    }

    fn render_table(&self, t: usize, at: (usize, usize), rows: Vec<Vec<(String, md::Spans)>>, header: bool) -> AnyElement {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mut table = div().flex().flex_col().text_size(px(13.5)).line_height(relative(1.5)).text_color(rgb(BODY));
        for (r, cells) in rows.into_iter().enumerate() {
            let is_head = header && r == 0;
            let mut line = div().flex().gap_4().py_1p5().border_b_1().border_color(rgb(if is_head { 0xdedee2 } else { 0xf0f0f2 }));
            if is_head {
                line = line.font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK));
            }
            let mut cells = cells.into_iter();
            for c in 0..cols {
                let (text, spans) = cells.next().unwrap_or_default();
                let key = (at.0, at.1, r * cols + c);
                let sep = if c > 0 { "\t" } else if r > 0 { "\n" } else { "\n\n" };
                let styled = self.selectable(key, sep, &text, self.marked(t, key, &text, &text, span_styles(&spans)));
                line = line.child(div().flex_1().flex_basis(px(0.)).min_w_0().child(styled));
            }
            table = table.child(line);
        }
        table.into_any_element()
    }

    /// The diff, and how many changed lines it has. Long ones show a preview
    /// until `open`.
    fn render_diff(&self, t: usize, item: usize, path: &str, old: &str, new: &str, open: bool) -> (AnyElement, usize) {
        let workspace = self.workspace.as_path();
        const MAX_OPEN: usize = 400;
        let old_lines: Vec<&str> = old.lines().collect();
        let new_lines: Vec<&str> = new.lines().collect();
        let prefix = old_lines.iter().zip(&new_lines).take_while(|(a, b)| a == b).count();
        let suffix = old_lines[prefix..]
            .iter()
            .rev()
            .zip(new_lines[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed = &old_lines[prefix..old_lines.len() - suffix];
        let added = &new_lines[prefix..new_lines.len() - suffix];

        let mut lines: Vec<(char, &str)> = Vec::new();
        lines.extend(removed.iter().map(|l| ('-', *l)));
        lines.extend(added.iter().map(|l| ('+', *l)));
        let total = lines.len();
        let max = if open { MAX_OPEN } else if total > FOLD_AT { FOLD_PREVIEW } else { total };
        let hidden = if open { total.saturating_sub(MAX_OPEN) } else { 0 };
        lines.truncate(max);

        let mut code = div().flex().flex_col().py_2().font_family(crate::platform::MONO_FONT).text_size(px(11.5)).line_height(relative(1.7));
        for (n, (sign, line)) in lines.iter().enumerate() {
            let (bg, fg) = if *sign == '+' { (rgba(0x34c75914), rgb(0x2d6a3e)) } else { (rgba(0xff3b3012), rgb(0x9b2c2c)) };
            let key = (item, 0, n);
            let text = format!("{sign} {line}");
            let sep = if n == 0 { "\n\n" } else { "\n" };
            let text = self.selectable(key, sep, &text, self.marked(t, key, &text, &text, Vec::new()));
            code = code.child(div().px_3().bg(bg).text_color(fg).whitespace_nowrap().child(text));
        }
        if hidden > 0 {
            code = code.child(div().px_3().text_color(rgb(MUTED)).child(format!("… {hidden} more lines")));
        }
        // Show paths relative to the project; agents send absolute or relative ones.
        let short = std::path::Path::new(path)
            .strip_prefix(workspace)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| {
                // macOS reports /private/tmp for /tmp and the like, so fall back to a short tail.
                let ws_name = workspace.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match path.split_once(&format!("/{ws_name}/")) {
                    Some((_, rest)) if !ws_name.is_empty() => rest.to_string(),
                    _ => path.to_string(),
                }
            });
        let stats = format!("+{}  −{}", added.len(), removed.len());
        let el = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .text_size(px(11.5))
                    .child(div().text_color(rgb(MUTED)).child(short))
                    .child(div().text_color(rgb(FAINT)).child(stats)),
            )
            .child(div().rounded_md().bg(rgb(0xf9f9fa)).border_1().border_color(rgba(0x0000000a)).overflow_hidden().child(code));
        (fade_in(el, format!("diff-{path}")).into_any_element(), total)
    }

    /// "Show N more lines" / "Show less" under a long block.
    fn fold_toggle(&self, t: usize, key: usize, hidden: usize, open: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(ElementId::NamedInteger(format!("fold-{t}").into(), key as u64))
            .px_3()
            .pb_2()
            .text_size(px(11.5))
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(ACCENT)))
            .cursor_pointer()
            .child(if open { "Show less".to_string() } else { format!("Show {hidden} more line{}", if hidden == 1 { "" } else { "s" }) })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.turns[t].toggle(key);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Copy and Retry under a finished reply.
    fn render_turn_actions(&self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.turns[t];
        let reply: Vec<&str> = turn
            .items
            .iter()
            .filter_map(|i| if let Item::Text { text, .. } = i { Some(text.as_str()) } else { None })
            .collect();
        let mut bar = div().flex().gap_4().items_center();
        if let Some(why) = &turn.stopped {
            bar = bar.child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(why.clone()));
            if t + 1 == self.turns.len() && matches!(self.status, Status::Ready) {
                bar = bar.child(
                    div()
                        .id("continue")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(0xe6e6e9))
                        .text_size(px(11.5))
                        .text_color(rgb(BODY))
                        .hover(|s| s.text_color(rgb(INK)).border_color(rgb(0xcfcfd4)))
                        .cursor_pointer()
                        .child(div().text_size(px(9.)).text_color(rgb(ACCENT)).child("▶"))
                        .child("Continue")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resume();
                            cx.notify();
                        })),
                );
            }
        }
        if !reply.is_empty() {
            bar = bar.child(self.copy_button(format!("turn-{t}"), reply.join("\n\n"), cx));
        }
        if (!turn.prompt.is_empty() || !turn.attachments.is_empty()) && matches!(self.status, Status::Ready) {
            bar = bar.child(
                div()
                    .id(ElementId::NamedInteger("retry-turn".into(), t as u64))
                    .text_size(px(11.5))
                    .text_color(rgb(0xa5a5aa))
                    .hover(|s| s.text_color(rgb(INK)))
                    .cursor_pointer()
                    .child("Retry")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry(t);
                        cx.notify();
                    })),
            );
        }
        row(bar, None)
    }

    fn render_completion(&self, c: &Completion, cx: &mut Context<Self>) -> AnyElement {
        let commands = c.trigger == Trigger::Slash;
        let mut list = div().id("completion-list").flex().flex_col().max_h(px(330.)).overflow_y_scroll().track_scroll(&self.completion_scroll);
        let mut last = None;
        for (i, ch) in c.choices.iter().enumerate() {
            if last != Some(ch.kind) {
                last = Some(ch.kind);
                list = list.child(
                    div()
                        .flex_none()
                        .px_2()
                        .pt(px(if i == 0 { 4. } else { 10. }))
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(FAINT))
                        .child(ch.kind.heading()),
                );
            }
            let selected = i == c.selected;
            let label = div()
                .flex_none()
                .max_w(px(if commands { 360. } else { 260. }))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(rgb(INK))
                .child(ch.label.clone());
            let detail = div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child(ch.detail.clone());
            let row = menu_row(ElementId::NamedInteger("complete".into(), i as u64), selected).flex_none().on_click(cx.listener(move |this, _, _, cx| {
                this.accept_completion(Some(i), cx);
                cx.notify();
            }));
            // Commands read as name over description; files as icon, name, folder.
            let row = if commands {
                row.flex().flex_col().gap_0p5().child(label).when(!ch.detail.is_empty(), |d| d.child(detail))
            } else {
                row.flex().items_center().gap_2().child(mention_icon(ch.kind, &ch.label)).child(label).child(detail)
            };
            list = list.child(row);
        }
        let panel = menu_panel().w(px(theme::content_w())).border_0().child(list);
        fade_in(panel, format!("complete-{}", c.range.start)).into_any_element()
    }

    fn render_mode_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.mode_name()?;
        let trigger = div()
            .id("mode-trigger")
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(11.5))
            .text_color(rgb(if self.mode_menu { BODY } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(BODY)).bg(rgb(0xf6f6f7)))
            .cursor_pointer()
            .child(name)
            .on_click(cx.listener(|this, _, _, cx| {
                this.mode_menu = !this.mode_menu;
                this.model_menu = false;
                this.sidebar = false;
                cx.notify();
            }));
        let mut col = div().relative().child(trigger);
        if self.mode_menu {
            let mut panel = menu_panel().id("mode-menu").w(px(300.)).on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.mode_menu = false;
                cx.notify();
            }));
            for (i, m) in self.modes.iter().enumerate() {
                let selected = self.mode.as_deref() == Some(m.value.as_str());
                let value = m.value.clone();
                panel = panel.child(
                    menu_row(ElementId::NamedInteger("mode".into(), i as u64), selected)
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(m.name.clone())
                                .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" })),
                        )
                        .when(!m.description.is_empty(), |d| {
                            d.child(div().text_size(px(11.)).line_height(relative(1.4)).text_color(rgb(MUTED)).child(m.description.clone()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_mode(value.clone());
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(div().px_2().pt_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("⇧tab switches modes"));
            col = col.child(div().absolute().bottom(px(30.)).right_0().child(fade_in(panel, "mode-menu-in".into())));
        }
        Some(col.into_any_element())
    }

    /// What the next message quotes, above the prompt box.
    fn render_quote_note(&self, quote: &Quote, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap_3()
            .pl_3()
            .border_l_2()
            .border_color(rgb(LIME))
            .text_size(px(13.))
            .line_height(relative(1.5))
            .text_color(rgb(0x6b6b70))
            .child(div().flex_1().min_w_0().line_clamp(3).child(clip(&quote.text.split_whitespace().collect::<Vec<_>>().join(" "), 240)))
            .child(
                div()
                    .id("quote-close")
                    .text_color(rgb(FAINT))
                    .hover(|s| s.text_color(rgb(MUTED)))
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.quote = None;
                        cx.notify();
                    })),
            )
            .with_animation("quote-in", Animation::new(Duration::from_millis(220)), |el, d| el.opacity(d))
            .into_any_element()
    }

    fn render_steps(&self, t: usize, range: Range<usize>, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let turn = &self.turns[t];
        let key = range.start;
        let open = turn.is_expanded(key);
        let items = &turn.items[range.clone()];
        let tools: Vec<&ToolCall> = items.iter().filter_map(|i| if let Item::Tool(tc) = i { Some(tc) } else { None }).collect();
        let failed = tools.iter().filter(|tc| tc.status == "failed").count();

        let label = if live {
            match items.last() {
                Some(Item::Tool(tc)) => format!("{}…", tc.title),
                _ => "Thinking…".to_string(),
            }
        } else if tools.is_empty() {
            "Thought".to_string()
        } else {
            let n = tools.len();
            let mut s = format!("{n} step{}", if n == 1 { "" } else { "s" });
            if let Some(last) = tools.last() {
                s.push_str(&format!("  ·  {}", last.title));
            }
            if failed > 0 {
                s.push_str(&format!("  ·  {failed} failed"));
            }
            s
        };

        let header = div()
            .id(ElementId::Name(format!("steps-{t}-{key}").into()))
            .flex()
            .gap_2()
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(BODY)))
            .cursor_pointer()
            .child(div().text_color(rgb(FAINT)).child(if open { "⌄" } else { "›" }))
            .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.turns[t].toggle(key);
                cx.notify();
            }));

        let mut col = div().flex().flex_col().gap_1p5().text_size(px(12.5)).child(header);
        if open {
            for (offset, item) in items.iter().enumerate() {
                let ix = range.start + offset;
                col = col.child(self.render_step(t, ix, item, cx));
            }
        }
        row(col, None)
    }

    fn render_step(&self, t: usize, ix: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        // Detail keys live above item indices so they never clash with group keys.
        let key = 1_000_000 + ix;
        let open = self.turns[t].is_expanded(key);
        let (mark, mark_color, title, details): (&str, u32, String, Vec<String>) = match item {
            Item::Tool(tc) => {
                let (m, c) = match tc.status.as_str() {
                    "completed" => ("✓", 0x9fb59f),
                    "failed" => ("×", DANGER),
                    _ => ("·", FAINT),
                };
                (m, c, tc.title.clone(), tc.details.clone())
            }
            Item::Thought { text } => ("~", FAINT, "Thinking".into(), text.lines().map(|l| clip(l, 140)).collect()),
            _ => return div().into_any_element(),
        };
        let media: &[media::Media] = match item {
            // Already under the steps.
            Item::Tool(tc) if !tc.makes_media() => &tc.media,
            _ => &[],
        };
        let mut col = div().flex().flex_col().pl_4().gap_1().child(
            div()
                .id(ElementId::Name(format!("step-{t}-{ix}").into()))
                .flex()
                .gap_2()
                .text_color(rgb(0x7a7a7f))
                .hover(|s| s.text_color(rgb(BODY)))
                .when(!details.is_empty() || !media.is_empty(), |d| d.cursor_pointer())
                .child(div().w(px(10.)).text_color(rgb(mark_color)).child(mark))
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.turns[t].toggle(key);
                    cx.notify();
                })),
        );
        if open && !details.is_empty() {
            let mut box_ = div().ml_4().flex().flex_col().py_1p5().px_2p5().rounded_md().bg(rgb(0xf7f7f8));
            for (n, d) in details.iter().enumerate() {
                let place = (ix + 1, 0, n);
                let sep = if n == 0 { "\n\n" } else { "\n" };
                let shown = if d.is_empty() { " " } else { d };
                let line = self.selectable(place, sep, d, self.marked(t, place, d, shown, Vec::new()));
                box_ = box_.child(div().font_family(crate::platform::MONO_FONT).text_size(px(11.)).text_color(rgb(0x6b6b70)).child(line));
            }
            col = col.child(box_);
        }
        if open {
            for (n, media) in media.iter().enumerate() {
                let el = self.render_media(format!("step-media-{t}-{ix}-{n}"), media, &self.workspace, theme::content_w() - 40., cx);
                col = col.child(div().ml_4().flex().child(el));
            }
        }
        col.into_any_element()
    }

    fn render_ask(
        &self,
        t: usize,
        i: usize,
        title: &str,
        options: &[AskOption],
        chosen: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = div().flex().flex_wrap().items_center().gap_2().text_size(px(13.5)).text_color(rgb(BODY));
        let el = match chosen {
            Some(choice) => {
                let name = options.iter().find(|o| o.id == choice).map(|o| o.name.clone()).unwrap_or_default();
                base.text_color(rgb(MUTED)).child(format!("{name}  ·  {title}"))
            }
            None => {
                let mut el = base
                    .child(format!("{} wants to", self.agent.label()))
                    .child(div().font_family(crate::platform::MONO_FONT).text_size(px(12.5)).px_1p5().rounded_sm().bg(rgb(HOVER_BG)).child(title.to_string()));
                for o in options {
                    let id = o.id.clone();
                    let c = if o.kind.starts_with("allow") { INK } else { MUTED };
                    el = el.child(button(
                        ElementId::Name(format!("ask-{t}-{i}-{}", o.id).into()),
                        o.name.clone(),
                        c,
                        cx.listener(move |this, _, _, cx| {
                            this.answer_permission(t, i, id.clone());
                            cx.notify();
                        }),
                    ));
                }
                el
            }
        };
        row(fade_in(el, format!("ask-in-{t}-{i}")), None)
    }

    /// "Starting Claude Code…", or why it's taking longer.
    pub(crate) fn starting_label(&self) -> String {
        if self.acp.as_ref().is_some_and(Acp::installing) {
            format!("Taking longer on the first start: installing {} on the remote host…", self.agent.label())
        } else {
            format!("Starting {}…", self.agent.label())
        }
    }

    fn render_input(&self, cx: &mut Context<Self>) -> AnyElement {
        let placeholder = match (&self.status, self.quote.is_some(), self.turns.is_empty()) {
            (Status::Starting, _, _) => self.starting_label(),
            (Status::Failed(_) | Status::NeedsAuth(_) | Status::NeedsFolder, _, _) => String::new(),
            (_, true, _) => "Ask about the quoted text".into(),
            (_, _, true) => format!("What should {} do?", self.agent.label()),
            _ => "Ask a follow-up".into(),
        };
        let prompt = PromptElement {
            view: cx.entity(),
            placeholder: placeholder.into(),
            width: px(theme::content_w()),
            // Only the chat pane with the keyboard shows a caret.
            caret_on: self.caret_on && self.has_focus && !self.side_input(),
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            pick: |g: &Gx| &g.editor,
            pick_mut: |g: &mut Gx| &mut g.editor,
            takes_input: self.palette.is_none() && !self.side_input(),
            chips: self.prompt_chips(),
        };
        let box_ = div()
            .id("prompt")
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .cursor(CursorStyle::IBeam)
            .text_size(px(15.))
            .line_height(relative(1.6))
            .text_color(rgb(INK))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down_input))
            .child(prompt);
        let mut col = div().flex().flex_col().gap_2();
        if let Some(quote) = &self.quote {
            col = col.child(self.render_quote_note(quote, cx));
        }
        if !self.attachments.is_empty() {
            col = col.child(render_chips(&self.attachments, Some(()), cx));
        }
        col = col.child(box_);
        if let Some(c) = &self.completion {
            col = col.child(self.render_completion(c, cx));
        }
        col.into_any_element()
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let needs_folder = matches!(self.status, Status::NeedsFolder);
        let blank = self.remote_host.is_none() && blank_workspace::is_managed(&self.workspace);
        let folder = if needs_folder {
            "Open folder…".to_string()
        } else if blank {
            "Blank workspace".to_string()
        } else {
            self.workspace.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
        };
        let picker = div()
            .id("folder")
            .flex()
            .gap_1p5()
            .text_size(px(12.5))
            .text_color(rgb(if needs_folder { INK } else { MUTED }))
            .hover(|s| s.text_color(rgb(INK)))
            .cursor_pointer()
            .child(folder)
            .child(div().text_color(rgb(FAINT)).child(keymap::hint("OpenFolder")))
            .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx)));
        let picker = div().flex().items_center().gap_3().child(picker)
            .when(needs_folder, |picker| picker.child(
                div().id("no-folder").text_size(px(12.5)).text_color(rgb(INK))
                    .cursor_pointer().hover(|s| s.text_color(rgb(ACCENT))).child("No folder")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::NewBlankWorkspace))),
            ))
            .children((!needs_folder).then(|| self.render_branch_picker(cx)).flatten());
        let mut col = div().flex().flex_col().gap_3().child(row(picker, None));
        if !needs_folder {
            col = col.child(row(self.render_input(cx), None));
        }
        if let Status::NeedsAuth(msg) = &self.status {
            col = col.child(row(self.render_auth(msg, cx), None));
        }
        if let Status::Failed(msg) = &self.status {
            col = col.child(row(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(13.))
                    .line_height(relative(1.55))
                    .child(div().text_color(rgb(DANGER)).child(msg.clone()))
                    .child(
                        div()
                            .id("retry")
                            .text_color(rgb(INK))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(ACCENT)))
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connect();
                                cx.notify();
                            })),
                    ),
                None,
            ));
        }
        col.into_any_element()
    }

    fn render_auth(&self, msg: &str, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(13.))
            .line_height(relative(1.55))
            .child(div().text_color(rgb(INK)).child(format!("Log in to {}", self.agent.label())))
            .child(div().text_color(rgb(MUTED)).child(msg.to_string()));
        if self.auth_tab.is_none() {
            for (i, m) in self.auth_methods.iter().enumerate() {
                let method = m.clone();
                let mut btn = div()
                    .id(ElementId::NamedInteger("auth".into(), i as u64))
                    .flex()
                    .flex_col()
                    .cursor_pointer()
                    .text_color(rgb(INK))
                    .hover(|s| s.text_color(rgb(ACCENT)))
                    .child(m.name.clone());
                if !m.description.is_empty() {
                    btn = btn.child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child(m.description.clone()));
                }
                col = col.child(btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.start_auth(method.clone());
                    cx.notify();
                })));
            }
        }
        let retry = div()
            .id("auth-retry")
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.text_color(rgb(ACCENT)))
            .child(if self.auth_tab.is_some() { "I've logged in" } else { "Try again" })
            .on_click(cx.listener(|this, _, _, cx| {
                this.auth_tab = None;
                this.status = Status::Starting;
                if this.acp.is_some() {
                    this.new_session();
                } else {
                    this.connect();
                }
                cx.notify();
            }));
        col.child(retry).into_any_element()
    }

    // ---------- rendering: chrome ----------

    fn goto_turn(&mut self, i: usize) {
        self.active = i;
        self.follow = i + 1 == self.turns.len();
        self.selection.clear();
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// Left rail: one short dash per turn. On hover the dashes swell like a
    /// dock around the pointer, and a card previews that turn's prompt and
    /// the start of its reply.
    fn render_minimap(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const ROW: f32 = 11.;
        let open = self.minimap_hovered || self.minimap_card_hovered;
        let hover = if open { self.minimap_hover } else { None };

        let mut bars = div().flex().flex_col().w(px(RAIL_W));
        for (i, _) in self.turns.iter().enumerate() {
            let active = i == self.active;
            let (w, color) = match hover {
                Some(h) => match h.abs_diff(i) {
                    0 => (26., INK),
                    1 => (20., FAINT),
                    2 => (15., FAINT),
                    _ => (11., FAINT),
                },
                None => (11., if active { MUTED } else { FAINT }),
            };
            bars = bars.child(
                div()
                    .id(ElementId::NamedInteger("turn-dash".into(), i as u64))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.minimap_hover = Some(i);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.goto_turn(i);
                        cx.notify();
                    }))
                    .child(div().w(px(w)).h(px(2.)).rounded_full().bg(rgb(color))),
            );
        }

        let mut wrap = div().relative().child(
            div()
                .id("minimap")
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.minimap_hovered = *hovered;
                    cx.notify();
                }))
                .child(bars),
        );

        if let Some(i) = hover.filter(|i| *i < self.turns.len()) {
            let turn = &self.turns[i];
            let reply = turn
                .items
                .iter()
                .find_map(|it| if let Item::Text { text, .. } = it { Some(preview_text(text)) } else { None })
                .unwrap_or_default();
            let mut card = div()
                .w(px(300.))
                .flex()
                .flex_col()
                .gap_1p5()
                .px_3()
                .py(px(10.))
                .rounded_xl()
                .bg(rgba(0xffffffee))
                .border_1()
                .border_color(rgba(0x0000000d))
                .shadow_lg()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(INK))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(if turn.prompt.is_empty() { "(attachment)".to_string() } else { turn.prompt.clone() }),
                );
            if !reply.is_empty() {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .line_height(relative(1.45))
                        .text_color(rgb(MUTED))
                        .line_clamp(3)
                        .text_ellipsis()
                        .child(reply),
                );
            } else if turn.running {
                card = card.child(div().text_size(px(12.)).text_color(rgb(FAINT)).child("Working…"));
            }
            // The transparent left padding bridges the rail and the card, so
            // the pointer can travel onto the card without it closing.
            let holder = div()
                .id("minimap-card")
                .absolute()
                .left(px(RAIL_W - 6.))
                .top(px(i as f32 * ROW - 12.))
                .pl(px(10.))
                .cursor_pointer()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.minimap_card_hovered = *hovered;
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.goto_turn(i);
                    cx.notify();
                }))
                .child(swing_x(card, "minimap-card-in".into(), -8.));
            wrap = wrap.child(holder);
        }
        wrap
    }

    fn model_label(&self) -> String {
        let agent = self.agent.label();
        let Some(m) = &self.model else { return agent.into() };
        let name = self.models.iter().find(|o| &o.value == m).map(|o| o.name.clone()).unwrap_or_else(|| m.clone());
        match self.effort.as_ref().and_then(ConfigSelect::current_name) {
            Some(e) => format!("{agent}  ·  {name}  ·  {e}"),
            None => format!("{agent}  ·  {name}"),
        }
    }

    fn render_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let trigger = div()
            .id("model-trigger")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(11.5))
            .text_color(rgb(if self.model_menu { BODY } else { 0xa5a5aa }))
            .hover(|s| s.text_color(rgb(BODY)).bg(rgb(0xf6f6f7)))
            .cursor_pointer()
            .child(self.model_label())
            .child(div().text_size(px(9.)).child("⌃"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.model_menu = !this.model_menu;
                this.sidebar = false;
                cx.notify();
            }));

        let mut col = div().flex().flex_col().items_end().gap_1p5();
        if let Some((f, _)) = &self.flash {
            col = col.child(div().max_w(px(320.)).text_size(px(11.5)).text_color(rgb(MUTED)).child(f.clone()));
        }
        if self.model_menu {
            let mut list = div().id("model-list").flex().flex_col().max_h(px(420.)).overflow_y_scroll();
            list = list.child(div().px_2().pt_1().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Agent"));
            for (i, agent) in Agent::all().into_iter().enumerate() {
                let installed = self.remote_host.is_some() || agent.installed();
                let selected = agent.id() == self.agent.id();
                list = list.child(
                    menu_row(ElementId::NamedInteger("agent".into(), i as u64), selected)
                        .flex()
                        .justify_between()
                        .gap_4()
                        .when(!installed, |d| d.text_color(rgb(FAINT)))
                        .child(agent.label().to_string())
                        .child(div().text_color(rgb(if selected { ACCENT } else { FAINT })).child(if selected {
                            "✓"
                        } else if installed {
                            ""
                        } else {
                            "not installed"
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_agent(agent.clone());
                            cx.notify();
                        })),
                );
            }
            list = list.child(
                menu_row("agent-browse".into(), false).text_color(rgb(MUTED)).child("Browse agents…").on_click(cx.listener(|this, _, _, cx| {
                    this.open_agent_registry(cx);
                    cx.notify();
                })),
            );
            list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000f)));
            if self.models.is_empty() {
                list = list.child(div().px_2().py_1p5().text_color(rgb(FAINT)).child("Models load once the agent starts"));
            }
            let mut last_group: Option<String> = None;
            for (i, m) in self.models.iter().enumerate() {
                if m.group != last_group {
                    if let Some(g) = &m.group {
                        list = list.child(div().px_2().pt_2().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child(g.clone()));
                    }
                    last_group = m.group.clone();
                }
                let selected = self.model.as_deref() == Some(m.value.as_str());
                let value = m.value.clone();
                list = list.child(
                    menu_row(ElementId::NamedInteger("model".into(), i as u64), selected)
                        .flex()
                        .justify_between()
                        .gap_4()
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(m.name.clone()))
                        .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_model(value.clone());
                            cx.notify();
                        })),
                );
            }
            if let Some(effort) = &self.effort {
                list = list.child(div().mx_2().my_1p5().h(px(1.)).bg(rgba(0x0000000f)));
                list = list.child(div().px_2().pt_1().pb_1().text_size(px(10.5)).text_color(rgb(FAINT)).child("Reasoning"));
                for (i, (value, name)) in effort.options.iter().enumerate() {
                    let selected = effort.current.as_deref() == Some(value.as_str());
                    let value = value.clone();
                    list = list.child(
                        menu_row(ElementId::NamedInteger("effort".into(), i as u64), selected)
                            .flex()
                            .justify_between()
                            .gap_4()
                            .child(name.clone())
                            .child(div().text_color(rgb(ACCENT)).child(if selected { "✓" } else { "" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_effort(value.clone());
                                cx.notify();
                            })),
                    );
                }
            }
            col = col.child(fade_in(
                menu_panel()
                    .id("model-menu")
                    .w(px(280.))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.model_menu = false;
                        cx.notify();
                    }))
                    .child(list),
                "model-menu-in".into(),
            ));
        }
        col.child(trigger).into_any_element()
    }

    fn render_session_row(&self, s: &SessionRow, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.session_id.as_deref() == Some(s.id.as_str());
        let folder = s.cwd.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
        let when = s.updated.as_deref().map(relative_time).unwrap_or_default();
        let meta = [folder, when].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  ");
        let (id, cwd) = (s.id.clone(), s.cwd.clone());
        let group: SharedString = format!("session-{}", s.id).into();
        let confirming = self.confirm_delete.as_deref() == Some(s.id.as_str());
        let small = |id: &'static str, label: &str, color: u32| {
            div()
                .id(id)
                .px_1p5()
                .rounded_sm()
                .text_size(px(11.))
                .text_color(rgb(color))
                .hover(|d| d.text_color(rgb(INK)).bg(rgba(0x0000000a)))
                .cursor_pointer()
                .child(label.to_string())
        };
        let (rename_id, delete_id) = (s.id.clone(), s.id.clone());
        let tools = div()
            .flex()
            .gap_0p5()
            .when(!confirming, |d| d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.)))
            .child(small("rename", "Rename", MUTED).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.start_rename(rename_id.clone());
                    cx.notify();
                },
            )))
            .child(
                small("delete", if confirming { "Delete?" } else { "Delete" }, if confirming {
                    DANGER
                } else {
                    MUTED
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.confirm_delete.as_deref() == Some(delete_id.as_str()) {
                        this.delete_session(delete_id.clone());
                    } else {
                        this.confirm_delete = Some(delete_id.clone());
                    }
                    cx.notify();
                })),
        );
        div()
            .id(group.clone())
            .group(group)
            .flex()
            .flex_col()
            .gap_0p5()
            .px_3()
            .py_2()
            .rounded_lg()
            .when(selected, |d| d.bg(rgb(HOVER_BG)))
            .hover(|d| d.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(INK))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(s.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(rgb(0xa5a5aa)).child(meta))
                    .child(tools),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_delete = None;
                // The history panel can belong to the workspace Gx while a
                // split chat has focus. Route the selection the same way as
                // the toolbar actions so reopening history follows that chat.
                this.sidebar = false;
                if !this.on_focused_chat(cx, |g, _| g.load_session(id.clone(), cwd.clone())) {
                    this.load_session(id.clone(), cwd.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let all_folders = self.remote_host.is_none() && self.all_history_folders;
        let rows: Vec<_> = self.sessions.iter().enumerate().filter_map(|(i, s)| {
            (all_folders || s.cwd.is_empty() || std::path::Path::new(&s.cwd) == self.workspace).then_some(i)
        }).collect();
        let scope = div().flex().gap_1().px_2().mb_2().children([
            (false, "This folder"),
            (true, "All folders"),
        ].into_iter().map(|(all, label)| {
            div().id(label).px_2().py_1().rounded_md().text_size(px(11.)).text_color(rgb(MUTED))
                .when(all == all_folders, |d| d.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
                .hover(|d| d.bg(rgb(HOVER_BG))).cursor_pointer().child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.all_history_folders = all;
                    this.confirm_delete = None;
                    cx.notify();
                }))
        }));
        let list = if rows.is_empty() {
            let message = if self.sessions_loading || matches!(self.status, Status::Starting) {
                "Loading…"
            } else if all_folders {
                "No conversations yet"
            } else {
                "No conversations in this folder yet"
            };
            div().px_4().py_2().text_size(px(12.5)).text_color(rgb(FAINT)).child(message).into_any_element()
        } else {
            let list_id = if all_folders { "all-folder-sessions" } else { "current-folder-sessions" };
            gpui::uniform_list(
                list_id,
                rows.len(),
                cx.processor(move |this: &mut Gx, range: Range<usize>, _, cx| {
                    range.filter_map(|row| {
                        let i = *rows.get(row)?;
                        Some(this.render_session_row(this.sessions.get(i)?, cx))
                    }).collect::<Vec<_>>()
                }),
            )
            .px_2().flex_1().min_h_0().into_any_element()
        };

        // The header repeats the top bar's left buttons in the same spot, so
        // they stay put while the list is open; the clock closes it.
        let header = div().relative().flex_none().h(gpui::px(LIGHTS_Y * 2.)).mb_2().child(self.render_chat_tools(true, true, cx));

        // The whole window's height on its left edge, over every pane and
        // dock, wherever this chat pane sits in the window.
        let (x, y) = (f32::from(self.pane.origin.x), f32::from(self.pane.origin.y));
        let panel = div()
            .id("sidebar")
            .absolute()
            .left(gpui::px(-x))
            .top(gpui::px(-y))
            .h(gpui::px(self.window_size.1))
            .w(px(320.))
            .flex()
            .flex_col()
            .pb_4()
            .bg(rgb(0xfcfcfd))
            .border_r_1()
            .border_color(rgba(0x0000000d))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.sidebar = false;
                cx.notify();
            }))
            .child(header)
            .when(self.remote_host.is_none(), |d| d.child(scope))
            .child(list)
            .with_animation("sidebar-in", Animation::new(Duration::from_millis(SWING_MS)), |el, t| {
                el.opacity((t * 2.2).min(1.)).ml(px(-28. * (1. - theme::swing(t))))
            });
        gpui::deferred(panel).with_priority(2).into_any_element()
    }

    /// `title_w`: with a side panel open, the width of the chat column, in
    /// window pixels. The bar then spans the whole pane: the title stays
    /// centred over the chat and the buttons sit at the far right, above the
    /// panel, rather than leaving the panel's top empty.
    /// `fade`: where the chat area is (left and width, in window pixels
    /// within the pane), so text scrolling under the bar fades there only.
    fn render_topbar(&self, fade: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let label = self
            .title
            .clone()
            .unwrap_or_else(|| self.workspace.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
        // Room for the window's traffic lights, in the pane that has them.
        let lights = f32::from(self.pane.origin.x) < 1. && f32::from(self.pane.origin.y) < 1.;
        let switcher =
                div()
                    .id("place-switcher")
                    .flex()
                    .flex_shrink()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .max_w(px(460.))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_size(px(12.))
                    // With several panes, the one with the keyboard reads darker.
                    .text_color(rgb(if self.pane_multi && self.pane_focused { BODY } else { 0xb0b0b5 }))
                    .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(BODY)))
                    .cursor_pointer()
                    .when(!self.place.is_empty(), |d| {
                        d.child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(rgb(if self.pane_multi && self.pane_focused { INK } else { MUTED })).child(self.place.clone()))
                    })
                    .when(self.title.is_some() || self.place.is_empty(), |d| {
                        d.when(!self.place.is_empty(), |d| d.child(div().flex_none().text_color(rgb(FAINT)).child("·")))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                    })
                    .child(div().flex_none().text_size(px(9.)).text_color(rgb(FAINT)).child("⌄"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleSwitcher)));
        // Three columns: the two sides share what's left equally, so the
        // title stays centred, but the controls never get less than they
        // need and the title gives way instead.
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(38.))
            .flex()
            .items_center()
            // Text scrolling up passes under the bar and fades out, rather
            // than running into its title and buttons.
            .bg(page_fade(0., 1.))
            // Clicking the bar leaves the keyboard in the chat pane it was in,
            // so its buttons act on that pane.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().absolute().top(px(38.)).left(gpui::px(fade.0)).w(gpui::px(fade.1)).h(px(22.)).bg(page_fade(180., 0.)))
            // History, the inbox, search and a new chat, beside the traffic lights; they
            // act on the chat pane with the keyboard.
            .child(div().flex_1().min_w(gpui::px(if lights { LIGHTS_W } else { 8. }) + px(5. * 24. + 4. * 2. + 12.)))
            .child(self.render_chat_tools(self.focused_chat_sidebar(cx), lights, cx))
            // The workspace picker.
            .child(switcher)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_0p5()
                    .pl_2()
                    .pr(px(12.))
                    .child(self.topbar_icon("top-files", "icons/files.svg", self.bench.open && self.bench.tab == Some(workbench::Tab::Files), false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toggle_workbench(workbench::Tab::Files, cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        self.topbar_icon(
                            "top-changes",
                            "icons/branch.svg",
                            self.bench.open && self.bench.tab != Some(workbench::Tab::Files),
                            self.bench.change_count() > 0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_workbench(workbench::Tab::Changes, cx);
                            cx.notify();
                        })),
                    )
                    .child(self.topbar_icon("top-terminal", "icons/terminal.svg", self.term.open, false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.term.open {
                                this.term.open = false;
                                this.term.focused = false;
                            } else {
                                this.open_terminal();
                            }
                            cx.notify();
                        },
                    )))
                    .child(self.topbar_icon("top-browser", "icons/globe.svg", self.browser.open, false).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_browser();
                        cx.notify();
                    })))
                    .child(self.topbar_icon("top-extensions", "icons/extensions.svg", self.extensions_shown(), false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.extensions_shown() {
                                this.settings = false;
                            } else {
                                this.open_extensions(cx);
                            }
                            cx.notify();
                        },
                    )))

                    .when(self.pane_multi, |d| {
                        d.child(
                            self.topbar_icon(
                                "pane-zoom",
                                if self.pane_zoomed { "icons/restore.svg" } else { "icons/maximize.svg" },
                                self.pane_zoomed,
                                false,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleZoom))),
                        )
                        .when(!self.pane_zoomed, |d| {
                            d.child(
                                self.topbar_icon("pane-close", "icons/close.svg", false, false)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ClosePane))),
                            )
                        })
                    }),
            )
            .into_any_element()
    }
}

impl Gx {
    fn run_code(&mut self, cmd: workbench::CodeCmd, cx: &mut Context<Self>) {
        if self.bench.editing_code && self.bench.field_ref().is_none() {
            self.code_cmd(cmd);
            self.edited();
            cx.notify();
        }
    }
}

impl Gx {
    /// Do something on the workspace this chat pane belongs to. False if
    /// this is the workspace itself.
    fn on_host(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Gx, &mut Context<Gx>)) -> bool {
        let Some(h) = self.host.as_ref().and_then(|w| w.upgrade()) else { return false };
        h.update(cx, |h, cx| {
            f(h, cx);
            cx.notify();
        });
        true
    }

    /// Do something on the chat pane with the keyboard, when it's a split-off one.
    fn on_focused_chat(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Gx, &mut Context<Gx>)) -> bool {
        let Some((_, g)) = self.split_chats.iter().find(|(id, _)| *id == self.chat_focus) else { return false };
        g.update(cx, |g, cx| {
            f(g, cx);
            cx.notify();
        });
        true
    }

    fn focused_chat_sidebar(&self, cx: &App) -> bool {
        match self.split_chats.iter().find(|(id, _)| *id == self.chat_focus) {
            Some((_, g)) => g.read(cx).sidebar,
            None => self.sidebar,
        }
    }

    /// Split the chat pane with the keyboard, opening a new conversation
    /// (its own agent) in this workspace's folder beside or below it.
    fn split_chat(&mut self, axis: shell::Axis, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.add_chat(None, window, cx);
        self.chat_tree.split(self.chat_focus, axis, id);
        self.chat_focus = id;
        cx.notify();
    }

    /// A chat pane in this workspace's folder, not yet in `chat_tree`.
    fn add_chat(&mut self, saved: Option<session::SavedChat>, window: &mut Window, cx: &mut Context<Self>) -> u64 {
        let id = self.next_chat;
        self.next_chat += 1;
        let host = cx.entity().downgrade();
        let (path, place, machine) = (self.workspace.clone(), self.place.clone(), self.remote_host.clone());
        let chat = cx.new(|cx| {
            let mut g = Gx::new_restored(path, machine, saved, window, cx);
            g.chat_only = true;
            g.host = Some(host);
            g.place = place;
            g
        });
        cx.subscribe(&chat, move |this, _, ev: &shell::ShellEvent, cx| {
            match ev {
                shell::ShellEvent::ClosePane => this.close_chat(id),
                shell::ShellEvent::ToggleSwitcher => cx.emit(shell::ShellEvent::ToggleSwitcher),
                shell::ShellEvent::ToggleInbox => cx.emit(shell::ShellEvent::ToggleInbox),
                shell::ShellEvent::CloseInbox => cx.emit(shell::ShellEvent::CloseInbox),
                shell::ShellEvent::CycleWorkspace { back } => cx.emit(shell::ShellEvent::CycleWorkspace { back: *back }),
                shell::ShellEvent::OpenCards => cx.emit(shell::ShellEvent::OpenCards),
                shell::ShellEvent::NewBlankWorkspace => cx.emit(shell::ShellEvent::NewBlankWorkspace),
                shell::ShellEvent::OpenRemoteFolder(host, path) => cx.emit(shell::ShellEvent::OpenRemoteFolder(host.clone(), path.clone())),
                shell::ShellEvent::NewWorktreeChat => cx.emit(shell::ShellEvent::NewWorktreeChat),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        self.split_chats.push((id, chat));
        id
    }

    /// Close a split-off chat; its agent stops.
    fn close_chat(&mut self, id: u64) {
        if let Some(t) = self.chat_tree.clone().remove(id) {
            self.chat_tree = t;
        }
        self.split_chats.retain(|(c, _)| *c != id);
        if self.chat_focus == id {
            self.chat_focus = 0;
        }
    }

    /// The clock, magnifier and plus beside the traffic lights, centred on
    /// them (they don't scale with text size, so neither does this spot).
    fn render_chat_tools(&self, history_on: bool, lights: bool, cx: &mut Context<Self>) -> AnyElement {
        let z = self.zoom;
        div()
            .absolute()
            .left(gpui::px(if lights { LIGHTS_W } else { 8. }))
            .top(gpui::px(LIGHTS_Y - 12. * z))
            .flex()
            .items_center()
            .gap_0p5()
            .child(self.topbar_icon("history", "icons/clock.svg", history_on, false).on_click(cx.listener(|this, _, _, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                if !this.on_focused_chat(cx, |g, _| g.toggle_sidebar()) {
                    this.toggle_sidebar();
                }
                cx.notify();
            })))
            .child(
                self.topbar_icon("inbox", "icons/inbox.svg", self.inbox_shown, self.inbox_count > 0)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(shell::ShellEvent::ToggleInbox))),
            )
            .child(self.topbar_icon("chat-search", "icons/search.svg", false, false).on_click(cx.listener(|this, _, window, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                let mut open = |g: &mut Gx, cx: &mut Context<Gx>| {
                    g.sidebar = false;
                    window.focus(&g.focus);
                    g.open_search_palette(cx);
                };
                if !this.on_focused_chat(cx, &mut open) {
                    open(this, cx);
                }
                cx.notify();
            })))
            .child(self.topbar_icon("chat-new", "icons/new-chat.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                cx.emit(shell::ShellEvent::CloseInbox);
                let new = |g: &mut Gx, _: &mut Context<Gx>| {
                    g.sidebar = false;
                    if g.busy() {
                        g.show_flash(g.wait_message());
                    } else {
                        g.start_new_conversation();
                    }
                };
                if !this.on_focused_chat(cx, new) {
                    new(this, cx);
                }
                cx.notify();
            })))
            // The workspace cards (also ⌃Tab, or a pinch on the trackpad).
            .child(self.topbar_icon("workspace-cards", "icons/workspaces.svg", false, false).on_click(cx.listener(|_, _, _, cx| {
                cx.emit(shell::ShellEvent::OpenCards);
            })))
            .into_any_element()
    }

    fn topbar_icon(&self, id: &'static str, icon: &'static str, on: bool, dot: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .relative()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(svg().path(icon).size(px(15.)).text_color(rgb(if on { INK } else { MUTED })))
            .when(dot && !on, |d| {
                d.child(div().absolute().top(px(4.)).right(px(4.)).size(px(5.)).rounded_full().bg(rgb(ACCENT)))
            })
    }
}

impl EditorHost for Gx {
    fn input_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Gx {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        self.ed().ime_text_for_range(r, actual)
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.ed().ime_selection())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.terminal_has_focus() || self.browser_has_focus() || self.ext_has_focus() {
            return None;
        }
        if self.palette.is_some() {
            self.query.ime_marked()
        } else if self.cookie_import_shown() {
            self.cookie_import.filter.ime_marked()
        } else if self.browser.editing_address {
            self.browser.address.ime_marked()
        } else if self.bench.editing_message {
            self.bench.message.ime_marked()
        } else if let Some(f) = self.bench.field_ref() {
            f.ime_marked()
        } else if self.bench.editing_code {
            self.bench.file.code.ime_marked()
        } else {
            self.editor.ime_marked()
        }
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.ed().ime_unmark();
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_insert_text(text) || self.browser_insert_text(text) || self.ext_insert_text(text) {
            cx.notify();
            return;
        }
        let mut chars = text.chars();
        if let (None, Some(c), None) = (&r, chars.next(), chars.next()) {
            if self.bench.editing_code && self.bench.field_ref().is_none() && self.palette.is_none() && self.code_type(c) {
                self.edited();
                cx.notify();
                return;
            }
        }
        self.ed().ime_replace(r, text);
        self.edited();
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_has_focus() || self.browser_has_focus() || self.ext_has_focus() {
            return;
        }
        self.ed().ime_replace_and_mark(r, text, sel);
        self.edited();
        cx.notify();
    }
    fn bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        self.ed().ime_bounds(r)
    }
    fn character_index_for_point(&mut self, p: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.ed().ime_index_for_point(p)
    }
}

impl Render for Gx {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
        theme::set_palette(None);
        match self.appearance {
            Appearance::Light => theme::set_dark(false),
            Appearance::Dark => theme::set_dark(true),
            Appearance::System => theme::set_dark(system_dark),
            Appearance::Preset(i) => theme::set_palette(Some(theme::PRESETS[i.min(theme::PRESETS.len() - 1)].palette)),
            Appearance::Custom => theme::set_palette(Some(self.live_custom_theme())),
        }
        theme::set_zoom(self.zoom);
        let vp = window.viewport_size();
        self.window_size = (f32::from(vp.width), f32::from(vp.height));
        // Drawn in a window in front: whatever finished here has been seen.
        if self.unread && window.is_window_active() && !self.busy() {
            self.unread = false;
            cx.defer_in(window, |this, _, cx| {
                cx.notify();
                this.on_host(cx, |_, _| {});
            });
        }
        // Split-off chats sit inside this view, so "contains" would count
        // their focus as ours: the workspace's own chat needs the exact handle.
        self.has_focus = if self.chat_only { self.focus.contains_focused(window, cx) } else { self.focus.is_focused(window) };
        // The chat pane with the keyboard is the one the top bar acts on.
        if !self.chat_only {
            if let Some(id) = self.split_chats.iter().find(|(_, g)| g.read(cx).focus.contains_focused(window, cx)).map(|(id, _)| *id) {
                self.chat_focus = id;
            } else if self.has_focus {
                self.chat_focus = 0;
            }
        }
        let (pane_x, pane_y, pane_w, pane_h) = self.pane_rect(window);
        let z = self.zoom;

        // The docks around the chat area (a split-off chat has none).
        let host = !self.chat_only;
        let at = |side| if host { self.tool_at(side) } else { None };
        let (left, right, bottom) = (at(docks::Side::Left), at(docks::Side::Right), at(docks::Side::Bottom));
        let side_max = (pane_w / z - 380.).max(240.);
        let default_w = browser::panel_width(pane_w) / z;
        let left_w = left.map(|_| self.docks.left_w.unwrap_or(default_w).clamp(240., side_max));
        let right_w = right.map(|_| self.docks.right_w.unwrap_or(default_w).clamp(240., side_max));
        let bottom_h = bottom.map(|_| self.docks.bottom_h.unwrap_or(260.).clamp(120., (pane_h / z - 160.).max(120.)));
        let chat_x = left_w.unwrap_or(0.) * z;
        let chat_w = pane_w - (left_w.unwrap_or(0.) + right_w.unwrap_or(0.)) * z;
        let chat_h = pane_h - bottom_h.unwrap_or(0.) * z;

        // The chat area's panes: this conversation is pane 0.
        let mut leaves = Vec::new();
        let mut dividers = Vec::new();
        if host && !self.split_chats.is_empty() {
            self.chat_tree.layout(shell::Rect { x: 0., y: 0., w: chat_w, h: chat_h }, &mut Vec::new(), &mut leaves, &mut dividers);
        } else {
            leaves.push((0, shell::Rect { x: 0., y: 0., w: chat_w, h: chat_h }));
        }
        let own_w = leaves.iter().find(|l| l.0 == 0).map(|l| l.1.w).unwrap_or(chat_w);
        // A narrow pane narrows the column, and drops the notes margin once
        // it can't hang beside the column.
        let pane = own_w / z;
        let (content, margin, rail_fits) = chat_columns(pane);
        theme::set_columns(content, margin);
        // Where this pane's split and close buttons end (see `pane_controls`).
        let under_bar = if host { leaves.iter().find(|l| l.0 == 0).is_none_or(|l| l.1.y < 1.) } else { self.under_bar };
        let controls_end = controls_top(under_bar) + 24.;

        self.selection.begin_frame();
        let page = if self.turns.is_empty() || self.replaying {
            if self.replaying {
                row(div().text_size(px(13.)).text_color(rgb(FAINT)).child("Opening conversation…"), None)
            } else {
                self.render_empty(cx)
            }
        } else {
            self.render_turn(self.active.min(self.turns.len() - 1), cx)
        };
        let top_pad = if self.turns.is_empty() { 180. } else { 96. };

        let main = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(match self.render_doc(own_w / z, cx) {
                Some(doc) => doc,
                None => div()
                    .id("page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll_wheel(cx.listener(|this, _, _, _| this.follow = false))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_page_mouse_down))
                    // Moving between turns swings the new one in.
                    .child(div().flex().justify_center().pt(px(top_pad)).pb(px(140.)).child(swing_in(
                        div().child(page),
                        format!("turn-in-{}", if self.turns.is_empty() { usize::MAX } else { self.active }),
                        12.,
                    )))
                    .into_any_element(),
            })
            // Text scrolling up fades out before it reaches the pane's buttons.
            .when(self.bench.doc.is_none(), |d| {
                d.child(div().absolute().top_0().left_0().right_0().h(px(controls_end + 4.)).bg(rgb(0xffffff)))
                    .child(div().absolute().top(px(controls_end + 4.)).left_0().right_0().h(px(16.)).bg(page_fade(180., 0.)))
            })
            .children(self.render_conversation_file_tabs(cx))
            .when(rail_fits && self.turns.len() > 1 && self.bench.doc.is_none(), |d| {
                d.child(div().absolute().left(px(RAIL_X)).top(relative(0.36)).child(self.render_minimap(cx)))
            })
            // Same at the bottom, under the model and mode pickers.
            .when(self.bench.doc.is_none(), |d| d.child(div().absolute().bottom_0().left_0().right_0().h(px(64.)).bg(linear_gradient(
                180.,
                linear_color_stop(page_alpha(0.), 0.),
                linear_color_stop(page_alpha(1.), 0.62),
            ))))
            .when(self.bench.doc.is_none(), |d| d.children(self.render_selection_bar(cx)))
            // Run lives bottom left, opposite the pickers.
            .when(host, |d| d.child(div().absolute().left(px(14.)).bottom(px(12.)).child(self.render_run_controls(cx))))
            .child(
                div()
                    .absolute()
                    .right(px(14.))
                    .bottom(px(12.))
                    .flex()
                    .items_end()
                    .gap_1()
                    .children(self.render_context_meter())
                    .children(self.render_mode_picker(cx))
                    .child(self.render_model_picker(cx)),
            );
        let main = div().size_full().flex().flex_col().child(main).into_any_element();

        // The chat area: one pane, or the split panes with dividers.
        let chat_area = if leaves.len() < 2 {
            div().relative().flex_1().min_h_0().w_full().flex().flex_col().child(main)
        } else {
            let mut area = div().relative().flex_1().min_h_0().w_full();
            let mut main = Some(main);
            for (id, r) in &leaves {
                let id = *id;
                let el = if id == 0 {
                    main.take().unwrap_or_else(|| div().into_any_element())
                } else if let Some((_, g)) = self.split_chats.iter().find(|(c, _)| *c == id) {
                    let bounds = Bounds::new(point(gpui::px(pane_x + chat_x + r.x), gpui::px(pane_y + r.y)), size(gpui::px(r.w), gpui::px(r.h)));
                    g.update(cx, |g, _| {
                        g.pane = bounds;
                        g.shown = true;
                        g.under_bar = r.y < 1.;
                        wake::poke();
                        g.zoom = z;
                        g.appearance = self.appearance;
                        g.inbox_count = self.inbox_count;
                        g.inbox_shown = self.inbox_shown;
                    });
                    g.clone().into_any_element()
                } else {
                    continue;
                };
                area = area.child(
                    div()
                        .absolute()
                        .left(gpui::px(r.x))
                        .top(gpui::px(r.y))
                        .w(gpui::px(r.w))
                        .h(gpui::px(r.h))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        // A click in a pane gives it the keyboard; only it shows a caret.
                        .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                            this.chat_focus = id;
                            match this.split_chats.iter().find(|(c, _)| *c == id) {
                                Some((_, g)) => {
                                    let f = g.read(cx).focus.clone();
                                    window.focus(&f);
                                }
                                None => window.focus(&this.focus),
                            }
                            cx.notify();
                        }))
                        .child(el),
                );
            }
            for (i, d) in dividers.iter().enumerate() {
                let (path, axis) = (d.path.clone(), d.axis);
                let win_area = shell::Rect { x: pane_x + chat_x + d.area.x, y: pane_y + d.area.y, ..d.area };
                let grab = match axis {
                    shell::Axis::Row => shell::Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                    shell::Axis::Column => shell::Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
                };
                area = area.child(div().absolute().left(gpui::px(d.line.x)).top(gpui::px(d.line.y)).w(gpui::px(d.line.w)).h(gpui::px(d.line.h)).bg(rgba(0x00000014))).child(
                    div()
                        .id(ElementId::NamedInteger("chat-divider".into(), i as u64))
                        .absolute()
                        .left(gpui::px(grab.x))
                        .top(gpui::px(grab.y))
                        .w(gpui::px(grab.w))
                        .h(gpui::px(grab.h))
                        .cursor(match axis {
                            shell::Axis::Row => CursorStyle::ResizeLeftRight,
                            shell::Axis::Column => CursorStyle::ResizeUpDown,
                        })
                        .hover(|s| s.bg(rgba(0x4a6cf722)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.chat_drag = Some((path.clone(), axis, win_area));
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            area
        };

        let dock = |this: &mut Self, side: docks::Side, t: docks::Tool, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>| -> AnyElement {
            let tool = this.render_tool(t, side, w, h, window, cx);
            let edge = this.render_dock_edge(side, cx);
            let el = div().relative().flex_none().bg(rgb(0xffffff)).border_color(rgba(0x00000012));
            match side {
                docks::Side::Left => el.w(px(w)).h_full().border_r_1().child(swing_x(div().size_full().child(tool), "dock-left-in".into(), -36.)),
                docks::Side::Right => el.w(px(w)).h_full().border_l_1().child(swing_x(div().size_full().child(tool), "dock-right-in".into(), 36.)),
                docks::Side::Bottom => el.w_full().h(px(h)).border_t_1().child(swing_in(div().size_full().child(tool), "dock-bottom-in".into(), 24.)),
            }
            .child(edge)
            .into_any_element()
        };
        let full_h = pane_h / z;
        let left_el = match (left, left_w) {
            (Some(t), Some(w)) => Some(dock(self, docks::Side::Left, t, w, full_h, window, cx)),
            _ => None,
        };
        let right_el = match (right, right_w) {
            (Some(t), Some(w)) => Some(dock(self, docks::Side::Right, t, w, full_h, window, cx)),
            _ => None,
        };
        let bottom_el = match (bottom, bottom_h) {
            (Some(t), Some(h)) => Some(dock(self, docks::Side::Bottom, t, chat_w / z, h, window, cx)),
            _ => None,
        };
        // The browser's page only streams while it's showing.
        if self.browser.open && !(left == Some(docks::Tool::Browser) || right == Some(docks::Tool::Browser) || bottom == Some(docks::Tool::Browser)) {
            self.browser.hide();
        }
        if !(left == Some(docks::Tool::Extension) || right == Some(docks::Tool::Extension) || bottom == Some(docks::Tool::Extension)) {
            self.ext_panels.hide();
        }
        let center = div().flex_1().min_w_0().h_full().flex().flex_col().child(chat_area).children(bottom_el);

        // Each chat pane's own controls, in its top-right corner: split it,
        // and close it if it was split off.
        let mut pane_controls = Vec::new();
        if host {
            for (id, r) in &leaves {
                let id = *id;
                // An open file or diff has its own buttons there.
                if id == 0 && self.bench.doc.is_some() {
                    continue;
                }
                let top = r.y.max(0.) + controls_top(r.y < 1.) * z;
                let right = pane_w - (chat_x + r.x + r.w) + 10. * z;
                let split = |this: &Self, key: &'static str, icon: &'static str, axis: shell::Axis| {
                    this.topbar_icon(key, icon, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.chat_focus = id;
                        this.split_chat(axis, window, cx);
                    }))
                };
                let mut el = div()
                    .id(ElementId::NamedInteger("pane-controls".into(), id))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .top(gpui::px(top))
                    .right(gpui::px(right))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(split(self, "pane-split-right", "icons/split-right.svg", shell::Axis::Row))
                    .child(split(self, "pane-split-down", "icons/split-down.svg", shell::Axis::Column));
                if id != 0 {
                    el = el.child(self.topbar_icon("pane-close", "icons/close.svg", false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.close_chat(id);
                        cx.notify();
                    })));
                }
                pane_controls.push(el.into_any_element());
            }
        }

        let root = self.with_actions(div(), cx);
        root
            .size_full()
            .relative()
            .flex()
            .bg(rgb(0xffffff))
            .font_family(".SystemUIFont")
            // While a web page has focus, gx's editing keys step aside so
            // typing, Backspace and ⌘C reach the page. App shortcuts stay.
            .key_context(if self.browser_has_focus() || self.ext_has_focus() {
                "GxPage"
            } else if self.term.open && self.term.focused {
                // Keys go to the shell; only app shortcuts stay.
                "GxTerm"
            } else if self.bench.editing_code && self.bench.field_ref().is_none() && self.palette.is_none() && !self.settings {
                // The file editor: VS Code's keys on top of the usual ones.
                "Gx Code"
            } else {
                "Gx"
            })
            .on_key_down(cx.listener(Self::terminal_key_down))
            .on_key_down(cx.listener(Self::browser_key_down))
            .on_key_down(cx.listener(Self::ext_key_down))
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_attachments(paths.paths());
                cx.notify();
            }))
            // A click anywhere in gx takes keyboard focus back from the page.
            .capture_any_mouse_down(cx.listener(|this, _, window, _| {
                // The terminal takes focus back in its own mouse-down.
                this.term.focused = false;
                if this.ext_panels.focused {
                    this.ext_panels.release_focus();
                }
                if this.browser.open {
                    this.browser.release_focus();
                    window.focus(&this.focus);
                }
            }))
            .children(left_el)
            .child(center)
            .children(right_el)
            .when(host, |d| d.child(self.render_topbar((chat_x, chat_w), cx)))
            .children(pane_controls)
            .when(host && cx.has_active_drag(), |d| d.child(self.render_drop_zones(38., cx)))
            .when(self.sidebar, |d| d.child(self.render_sidebar(cx)))
            .when(self.palette.is_some(), |d| d.child(self.render_palette(cx)))
            .when(self.settings, |d| d.child(self.render_settings(cx)))
            .when(self.shortcuts, |d| d.child(self.render_shortcuts(cx)))
    }
}

// ---------- helpers ----------

/// One paragraph of plain text from a markdown reply, for previews.
fn preview_text(md: &str) -> String {
    let mut out = String::new();
    for line in md.lines() {
        let l = line.trim().trim_start_matches(['#', '>', '-', '*', ' ']);
        if l.is_empty() || l.starts_with("```") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&l.replace("**", "").replace('`', ""));
        if out.len() > 400 {
            break;
        }
    }
    out
}

/// The turn rail: its left edge, and its width with room for a swollen dash.
const RAIL_X: f32 = 26.;
const RAIL_W: f32 = 34.;

/// Space kept clear on each side of the reading column, so text stays off
/// the turn rail and the pane's buttons; less in a pane too narrow for it.
const CHAT_GUTTER: f32 = RAIL_X + RAIL_W + 8.;
const CHAT_GUTTER_NARROW: f32 = 24.;

/// For a chat pane this wide: the content column, the notes margin beside it
/// (0 when it can't fit), and whether there's room for the turn rail.
fn chat_columns(pane: f32) -> (f32, f32, bool) {
    let rail_fits = pane >= 240. + 2. * CHAT_GUTTER;
    let gutter = if rail_fits { CHAT_GUTTER } else { CHAT_GUTTER_NARROW };
    let content = (pane - 2. * gutter).clamp(160., 580.);
    let margin = if pane >= content + 2. * (48. + 220.) { 220. } else { 0. };
    (content, margin, rail_fits)
}

/// How far down its pane a chat's split and close buttons sit: below the top
/// bar in a pane that runs up under it.
fn controls_top(under_bar: bool) -> f32 {
    if under_bar { 44. } else { 8. }
}

/// Content column plus a margin column, so notes sit beside their paragraph.
/// Only the content column takes layout width; the notes hang off its right
/// edge, so the reading column stays centred in the window.
fn row(content: impl IntoElement, margin: Option<AnyElement>) -> AnyElement {
    let w = theme::content_w();
    div()
        .relative()
        .w(px(w))
        .flex_none()
        .child(content)
        .when(theme::margin_w() > 0. && margin.is_some(), |d| {
            d.child(div().absolute().top(px(3.)).left(px(w + 48.)).w(px(theme::margin_w())).children(margin))
        })
        .into_any_element()
}

fn fade_in(el: impl IntoElement + Styled + 'static, id: String) -> impl IntoElement {
    swing_in(el, id, 10.)
}

/// Fade in while rising `dist` points, swinging a hair past and settling.
pub fn swing_in(el: impl IntoElement + Styled + 'static, id: String, dist: f32) -> impl IntoElement {
    el.with_animation(
        ElementId::Name(id.into()),
        // gpui wants eased progress within 0–1, so the overshoot is applied here.
        Animation::new(Duration::from_millis(SWING_MS)),
        move |el, t| {
            let d = theme::swing(t);
            el.relative().top(px(dist * (1. - d))).opacity((t * 2.2).min(1.))
        },
    )
}

/// Slide in from the side by `dist` points (negative: from the left), with the same swing.
pub fn swing_x(el: impl IntoElement + Styled + 'static, id: String, dist: f32) -> impl IntoElement {
    el.with_animation(
        ElementId::Name(id.into()),
        Animation::new(Duration::from_millis(SWING_MS)),
        move |el, t| {
            let d = theme::swing(t);
            el.relative().left(px(dist * (1. - d))).opacity((t * 2.2).min(1.))
        },
    )
}

/// The page colour at some opacity.
fn page_alpha(a: f32) -> gpui::Hsla {
    let mut c: gpui::Hsla = rgb(0xffffff).into();
    c.a = a;
    c
}

/// A band of page colour: `solid` 1 for a flat fill, 0 to fade out along `angle`.
fn page_fade(angle: f32, solid: f32) -> gpui::Background {
    linear_gradient(angle, linear_color_stop(page_alpha(1.), 0.), linear_color_stop(page_alpha(solid), 1.))
}

/// Where the top bar's left buttons start, past the traffic lights, and the
/// lights' centre line, in window points (they don't zoom).
const LIGHTS_W: f32 = 82.;
const LIGHTS_Y: f32 = 19.;

/// How long every open, switch and reveal takes.
const SWING_MS: u64 = 340;

/// How long after the last key the caret keeps blinking, in ms.
const CARET_BLINK_FOR: u128 = 10_000;
const FLASH_FOR: Duration = Duration::from_secs(5);

/// The working dot at `opacity`. `Gx::tick` blinks it twice a second: a
/// repeating gpui animation would redraw the whole window every display
/// frame for as long as the agent works.
fn working_dot(opacity: f32) -> impl IntoElement {
    div().size(px(6.)).rounded_full().bg(rgb(ACCENT)).opacity(opacity)
}

fn menu_panel() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_1p5()
        .rounded_xl()
        .bg(rgba(0xffffffee))
        .border_1()
        .border_color(rgba(0x0000000d))
        .shadow_lg()
        .text_size(px(12.5))
}

fn menu_row(id: ElementId, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1p5()
        .rounded_md()
        .text_color(rgb(if active { INK } else { BODY }))
        .when(active, |d| d.bg(rgb(HOVER_BG)))
        .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
        .cursor_pointer()
}

fn render_plan(entries: &[PlanEntry]) -> AnyElement {
    let done = entries.iter().filter(|e| e.status == "completed").count();
    let mut col = div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(13.))
        .line_height(relative(1.5))
        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(format!("Plan  ·  {done} of {}", entries.len())));
    for e in entries {
        let (mark, mark_color, text_color) = match e.status.as_str() {
            "completed" => ("✓", 0x9fb59f, FAINT),
            "in_progress" => ("●", ACCENT, INK),
            _ => ("○", FAINT, BODY),
        };
        let mut text = div().text_color(rgb(text_color)).child(e.content.clone());
        if e.status == "completed" {
            text = text.line_through();
        }
        col = col.child(div().flex().gap_2().child(div().w(px(12.)).flex_none().text_color(rgb(mark_color)).child(mark)).child(text));
    }
    row(col, None)
}

/// Attachment chips. With `removable`, each gets a × that drops it.
/// A small line icon for menus and chips.
fn line_icon(path: &'static str, color: u32) -> gpui::Svg {
    svg().path(path).size(px(14.)).flex_none().text_color(rgb(color))
}

/// The icon for a kind of mention: the file's own, a folder, a chat bubble or a command.
fn mention_icon(kind: Kind, name: &str) -> AnyElement {
    match kind {
        Kind::File => file_icons::icon(name).into_any_element(),
        Kind::Folder => div().w(px(16.)).flex().justify_center().child(line_icon("icons/files.svg", MUTED)).into_any_element(),
        Kind::Chat => div().w(px(16.)).flex().justify_center().child(line_icon("icons/chat.svg", MUTED)).into_any_element(),
        Kind::Command | Kind::Skill | Kind::Action => div().w(px(16.)).flex().justify_center().child(line_icon("icons/slash.svg", MUTED)).into_any_element(),
    }
}

/// Attachments as compact chips: the file's icon (or the image itself) and its name.
fn render_chips(items: &[Attachment], removable: Option<()>, cx: &mut Context<Gx>) -> AnyElement {
    let mut line = div().flex().flex_wrap().gap_1p5();
    for (i, a) in items.iter().enumerate() {
        let name = a.name();
        let mut chip = div()
            .id(ElementId::NamedInteger("chip".into(), i as u64))
            .group("chip")
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(28.))
            .pl(px(6.))
            .pr_2()
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x0000000f))
            .bg(rgb(0xf6f6f7))
            .text_size(px(12.5))
            .line_height(px(16.))
            .text_color(rgb(INK));
        chip = match a {
            Attachment::Image { image, .. } => {
                chip.child(gpui::img(image.clone()).size(px(18.)).rounded(px(4.)).object_fit(gpui::ObjectFit::Cover))
            }
            Attachment::File { path } if path.is_dir() => chip.child(mention_icon(Kind::Folder, &name)),
            Attachment::File { .. } => chip.child(mention_icon(Kind::File, &name)),
            Attachment::Chat { .. } => chip.child(mention_icon(Kind::Chat, &name)),
            Attachment::Text { .. } => chip.child(div().w(px(16.)).flex().justify_center().child(line_icon("icons/terminal.svg", MUTED))),
        };
        chip = chip.child(div().max_w(px(200.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(name));
        if removable.is_some() {
            chip = chip.child(
                div()
                    .id(ElementId::NamedInteger("unattach".into(), i as u64))
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .text_size(px(11.))
                    .text_color(rgb(FAINT))
                    .hover(|s| s.bg(rgba(0x00000012)).text_color(rgb(INK)))
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if i < this.attachments.len() {
                            this.attachments.remove(i);
                        }
                        cx.notify();
                    })),
            );
        }
        line = line.child(swing_in(chip, format!("chip-{i}-{}", a.name()), 4.));
    }
    line.into_any_element()
}

fn span_styles(spans: &md::Spans) -> Vec<(Range<usize>, HighlightStyle)> {
    spans
        .iter()
        .map(|(r, s)| {
            let style = match s {
                md::Span::Bold => HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() },
                md::Span::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
                md::Span::Strike => HighlightStyle {
                    strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: Some(rgb(MUTED).into()) }),
                    color: Some(rgb(MUTED).into()),
                    ..Default::default()
                },
                md::Span::Code => HighlightStyle {
                    background_color: Some(rgb(0xf5f5f7).into()),
                    color: Some(rgb(0x2c2c30).into()),
                    ..Default::default()
                },
                md::Span::Link => HighlightStyle { color: Some(rgb(ACCENT).into()), ..Default::default() },
            };
            (r.clone(), style)
        })
        .collect()
}

fn token_style(tok: md::Tok) -> HighlightStyle {
    color(match tok {
        md::Tok::Keyword => 0x8e3ab8,
        md::Tok::Str => 0x2f7d32,
        md::Tok::Comment => 0xa0a0a5,
        md::Tok::Number => 0xb5541c,
        md::Tok::Type => 0x2b6cb0,
    })
}

fn button(
    id: ElementId,
    label: String,
    c: u32,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .text_size(px(13.))
        .text_color(rgb(c))
        .px_2()
        .py_0p5()
        .rounded_md()
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label)
        .on_click(on_click)
}

/// The message an agent gets: the quoted text, then what was typed.
fn quoted_prompt(quote: &str, latest: bool, text: &str) -> String {
    let from = if latest { "your last reply" } else { "our conversation" };
    let quote = quote.lines().map(|l| format!("> {l}").trim_end().to_string()).collect::<Vec<_>>().join("\n");
    format!("About this part of {from}:\n\n{quote}\n\n{text}")
}

fn color(c: u32) -> HighlightStyle {
    HighlightStyle { color: Some(rgb(c).into()), ..Default::default() }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// GPUI wants highlight ranges sorted and non-overlapping; split overlaps so later
/// styles win where they cover the same text.
fn normalize(highlights: Vec<(Range<usize>, HighlightStyle)>) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut points: Vec<usize> = highlights.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    points.sort_unstable();
    points.dedup();
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for w in points.windows(2) {
        let seg = w[0]..w[1];
        let mut style: Option<HighlightStyle> = None;
        for (r, s) in &highlights {
            if r.start <= seg.start && seg.end <= r.end {
                style = Some(match style {
                    Some(prev) => prev.highlight(*s),
                    None => *s,
                });
            }
        }
        if let Some(s) = style {
            out.push((seg, s));
        }
    }
    out
}

fn push_model(models: &mut Vec<ModelOption>, m: &Value, group: Option<String>) {
    if let Some(value) = m["value"].as_str() {
        let mut name = m["name"].as_str().unwrap_or(value).to_string();
        let mut group = group;
        // fx names models by their id ("anthropic/claude-sonnet-5.5"): group by provider.
        if group.is_none() {
            if let Some((provider, rest)) = name.split_once('/') {
                group = Some(provider.to_string());
                name = rest.to_string();
            }
        }
        models.push(ModelOption { value: value.to_string(), name, group });
    }
    // Keep each provider's models together.
    models.sort_by(|a, b| a.group.cmp(&b.group));
}

/// macOS refuses to run a half-written binary ("Malformed Mach-o", error
/// -88), which is what npx leaves behind when a download is cut short.
fn damaged_download_hint(msg: &str) -> String {
    if msg.contains("error -88") || msg.contains("Malformed Mach-o") || msg.contains("EBADMACHO") {
        "\n\nA program the agent downloaded is damaged, likely from an interrupted first start. \
         Delete the folder ~/.npm/_npx (npx downloads it again), then click Try again."
            .into()
    } else {
        String::new()
    }
}

fn describe_tool(title: &str, raw: &Value) -> String {
    // Claude Code describes each command in plain words ("Find the key
    // bindings"), and puts the command itself in the title. Lead with the words.
    if let Some(d) = ["description", "command_description"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        return clip(d.lines().next().unwrap_or_default(), 90);
    }
    // A title can be a whole multi-line command: keep its first line.
    let first = clip(title.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim(), 90);
    // OpenCode names tools in lowercase ("read", "edit"); leave commands as typed.
    let title = if first.contains(' ') {
        first
    } else {
        let mut chars = first.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    };
    let title = title.as_str();
    let target = ["path", "file_path", "filePath", "command", "cmd", "pattern", "query", "url"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_str))
        .map(|s| clip(s.lines().next().unwrap_or_default(), 70));
    match target {
        Some(t) if !title.contains(&t) => format!("{title} {t}"),
        _ => title.to_string(),
    }
}

fn edit_from_input(name: &str, raw: &Value) -> Option<(String, String, String)> {
    let path = raw.get("path").or(raw.get("file_path")).or(raw.get("filePath"))?.as_str()?.to_string();
    let s = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_string);
    let old = s("old_string").or(s("old_text")).or(s("oldString"));
    let new = s("new_string").or(s("new_text")).or(s("newString"));
    if let (Some(old), Some(new)) = (old, new) {
        return Some((path, old, new));
    }
    if name.contains("write") {
        return Some((path, String::new(), s("content")?));
    }
    None
}

fn summarize_input(input: &Value) -> Vec<String> {
    let Some(obj) = input.as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for key in ["command", "cmd", "path", "file_path", "pattern", "query", "url", "description"] {
        if let Some(v) = obj.get(key).and_then(Value::as_str) {
            let is_cmd = key == "command" || key == "cmd";
            let max = if is_cmd { 40 } else { 4 };
            for (i, line) in v.lines().take(max).enumerate() {
                let prefix = if is_cmd && i == 0 { "$ " } else if is_cmd { "  " } else { "" };
                out.push(format!("{prefix}{}", clip(line, 140)));
            }
            if is_cmd && v.lines().count() > max {
                out.push(format!("  … {} more lines", v.lines().count() - max));
            }
        }
    }
    out
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// "2026-11-24T09:15:00Z" → "3h ago". Falls back to the date.
fn relative_time(iso: &str) -> String {
    let parse = || -> Option<i64> {
        let (date, time) = iso.split_once('T')?;
        let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
        let (y, m, day) = (d.next()??, d.next()??, d.next()??);
        let mut t = time.trim_end_matches('Z').split([':', '.', '+']).map(|x| x.parse::<i64>().ok());
        let (h, mi, s) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
        // Days from civil (Howard Hinnant).
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + s)
    };
    let Some(then) = parse() else { return iso.split('T').next().unwrap_or(iso).to_string() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(then);
    let secs = (now - then).max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        86400..=604799 => format!("{}d ago", secs / 86400),
        _ => iso.split('T').next().unwrap_or(iso).to_string(),
    }
}

// ---------- assets ----------

const SEARCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/></svg>"#;
const NEW_CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg>"#;
const CLOCK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"#;

const BRANCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="7" r="2.2"/><path d="M6 7.2v9.6"/><path d="M18 9.2c0 4.3-6 3.6-11 7.6"/></svg>"#;
const FILES_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></svg>"#;
const CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M5 5.5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8l-4.5 3v-3H5a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2z"/></svg>"#;
const SLASH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M14 8l-4 8"/></svg>"#;
const TERMINAL_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M7.5 10l2.5 2.2-2.5 2.2"/><path d="M12.5 15h4"/></svg>"#;
const SPLIT_RIGHT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M12 4.5v15"/></svg>"#;
const SPLIT_DOWN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M3 12h18"/></svg>"#;
const MAXIMIZE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M20 4l-7 7"/><path d="M10 20H4v-6"/><path d="M4 20l7-7"/></svg>"#;
const RESTORE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M19 11h-6V5"/><path d="M13 11l7-7"/><path d="M5 13h6v6"/><path d="M11 13l-7 7"/></svg>"#;
const WORKSPACES_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="8" height="6" rx="1.5"/><rect x="13" y="5" width="8" height="6" rx="1.5"/><rect x="3" y="13" width="8" height="6" rx="1.5"/><rect x="13" y="13" width="8" height="6" rx="1.5"/></svg>"#;
const CLOSE_SVG: &str =r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12"/><path d="M18 6L6 18"/></svg>"#;

const UPDATE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11"/><path d="M7.5 10.8L12 15.2l4.5-4.4"/><path d="M5 19.5h14"/></svg>"#;
const BACK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M15 5l-7 7 7 7"/></svg>"#;
const RELOAD_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3"/><path d="M19.5 4.5v4h-4"/></svg>"#;
const GLOBE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3c2.5 2.6 3.7 5.6 3.7 9s-1.2 6.4-3.7 9c-2.5-2.6-3.7-5.6-3.7-9S9.5 5.6 12 3z"/></svg>"#;

const EXTENSIONS_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4.5a2 2 0 0 1 4 0V6h3.5a1.5 1.5 0 0 1 1.5 1.5V11h-1.5a2 2 0 0 0 0 4H19v3.5a1.5 1.5 0 0 1-1.5 1.5H14v-1.5a2 2 0 0 0-4 0V20H6.5A1.5 1.5 0 0 1 5 18.5V15h1.5a2 2 0 0 0 0-4H5V7.5A1.5 1.5 0 0 1 6.5 6H10z"/></svg>"#;

const INBOX_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 13.5l2.2-7.2A2 2 0 0 1 8.1 5h7.8a2 2 0 0 1 1.9 1.3l2.2 7.2"/><path d="M4 13.5V17a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3.5h-4.5l-1 2h-5l-1-2z"/></svg>"#;

// Where an agent stands, in the inbox.
const STATE_ASK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.8v3.6"/><path d="M8 11.1v.01"/></svg>"#;
const STATE_WORKING_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.6a3.4 3.4 0 0 1 0 6.8z" fill="black" stroke="none"/></svg>"#;
const STATE_STARTING_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.6a3.4 3.4 0 0 1 3.4 3.4H8z" fill="black" stroke="none"/></svg>"#;
const STATE_DONE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="black" fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zM11.9 6.1L7.2 10.8 4.6 8.2l1-1 1.6 1.6 3.7-3.7z"/></svg>"#;
const STATE_FAILED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="black" fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zM5.7 4.7L8 7l2.3-2.3 1 1L9 8l2.3 2.3-1 1L8 9l-2.3 2.3-1-1L7 8 4.7 5.7z"/></svg>"#;
const STATE_STOPPED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M5.6 8h4.8"/></svg>"#;
const STATE_IDLE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2" stroke-linecap="butt" stroke-dasharray="1.4 1.85"/></svg>"#;

const CHEVRON_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 5l7 7-7 7"/></svg>"#;

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/clock.svg" => Some(Cow::Borrowed(CLOCK_SVG.as_bytes())),
            "icons/search.svg" => Some(Cow::Borrowed(SEARCH_SVG.as_bytes())),
            "icons/new-chat.svg" => Some(Cow::Borrowed(NEW_CHAT_SVG.as_bytes())),
            "icons/branch.svg" => Some(Cow::Borrowed(BRANCH_SVG.as_bytes())),
            "icons/files.svg" => Some(Cow::Borrowed(FILES_SVG.as_bytes())),
            "icons/chat.svg" => Some(Cow::Borrowed(CHAT_SVG.as_bytes())),
            "icons/slash.svg" => Some(Cow::Borrowed(SLASH_SVG.as_bytes())),
            "icons/inbox.svg" => Some(Cow::Borrowed(INBOX_SVG.as_bytes())),
            "icons/state-ask.svg" => Some(Cow::Borrowed(STATE_ASK_SVG.as_bytes())),
            "icons/state-working.svg" => Some(Cow::Borrowed(STATE_WORKING_SVG.as_bytes())),
            "icons/state-starting.svg" => Some(Cow::Borrowed(STATE_STARTING_SVG.as_bytes())),
            "icons/state-done.svg" => Some(Cow::Borrowed(STATE_DONE_SVG.as_bytes())),
            "icons/state-failed.svg" => Some(Cow::Borrowed(STATE_FAILED_SVG.as_bytes())),
            "icons/state-stopped.svg" => Some(Cow::Borrowed(STATE_STOPPED_SVG.as_bytes())),
            "icons/state-idle.svg" => Some(Cow::Borrowed(STATE_IDLE_SVG.as_bytes())),
            "icons/chevron.svg" => Some(Cow::Borrowed(CHEVRON_SVG.as_bytes())),
            "icons/terminal.svg" => Some(Cow::Borrowed(TERMINAL_SVG.as_bytes())),
            "icons/split-right.svg" => Some(Cow::Borrowed(SPLIT_RIGHT_SVG.as_bytes())),
            "icons/split-down.svg" => Some(Cow::Borrowed(SPLIT_DOWN_SVG.as_bytes())),
            "icons/maximize.svg" => Some(Cow::Borrowed(MAXIMIZE_SVG.as_bytes())),
            "icons/restore.svg" => Some(Cow::Borrowed(RESTORE_SVG.as_bytes())),
            "icons/update.svg" => Some(Cow::Borrowed(UPDATE_SVG.as_bytes())),
            "icons/close.svg" => Some(Cow::Borrowed(CLOSE_SVG.as_bytes())),
            "icons/workspaces.svg" => Some(Cow::Borrowed(WORKSPACES_SVG.as_bytes())),
            "icons/back.svg" => Some(Cow::Borrowed(BACK_SVG.as_bytes())),
            "icons/reload.svg" => Some(Cow::Borrowed(RELOAD_SVG.as_bytes())),
            "icons/globe.svg" => Some(Cow::Borrowed(GLOBE_SVG.as_bytes())),
            "icons/extensions.svg" => Some(Cow::Borrowed(EXTENSIONS_SVG.as_bytes())),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// Small settings files under ~/.gx: "workspace", "agent".
fn state_file(name: &str) -> Option<PathBuf> {
    platform::gx_dir().map(|d| d.join(name))
}

fn save_state(name: &str, value: &str) {
    if let Some(file) = state_file(name) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, value.as_bytes());
    }
}

fn load_state(name: &str) -> Option<String> {
    state_file(name).and_then(|f| std::fs::read_to_string(f).ok()).map(|s| s.trim().to_string())
}

fn save_workspace(path: &std::path::Path) {
    save_state("workspace", &path.to_string_lossy());
}

fn main() {
    let arg = std::env::args_os().nth(1);
    if arg.as_deref().is_some_and(|arg| arg == blank_workspace::SERVE_FLAG) {
        let result = std::env::args_os().nth(2)
            .ok_or_else(|| std::io::Error::other("Missing workspace directory"))
            .and_then(|root| blank_workspace::serve(std::path::Path::new(&root)));
        if let Err(e) = result {
            eprintln!("gx-workspace: {e}");
            std::process::exit(1);
        }
        return;
    }
    // The background process that keeps terminal shells running (see pty_host).
    if arg.as_deref().is_some_and(|arg| arg == "--pty-host") {
        pty_host::serve();
        return;
    }
    // The browser panel's WebKitGTK needs GTK set up first.
    #[cfg(target_os = "linux")]
    if let Err(e) = gtk::init() {
        eprintln!("gx: GTK didn't start, so the browser panel won't work: {e}");
    }
    // Velopack install/update hooks; may apply a downloaded update and relaunch.
    updates::init();
    // Desktop launchers commonly use the user's home or the filesystem root.
    // Reopen the last project there; explicit command-line folders still win.
    let launched_from_desktop = std::env::current_dir().map(|dir| {
        dir.parent().is_none() || platform::home_dir().as_ref() == Some(&dir)
    }).unwrap_or(true);
    let saved = load_state("workspace").map(PathBuf::from).filter(|p| p.is_dir());
    let workspace = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or(if launched_from_desktop { saved } else { std::env::current_dir().ok() })
        .unwrap_or_default(); // No saved or requested folder: offer Open folder and No folder.
    let workspace = workspace.canonicalize().unwrap_or(workspace);
    if launched_from_desktop {
        #[cfg(target_os = "macos")]
        mcp::adopt_login_path();
    }

    Application::new().with_assets(Assets).run(move |cx: &mut App| {
        updates::start(cx);
        cx.set_global(workbench::EditorSettings::load());
        cx.bind_keys(keymap::bindings(&keymap::load()));
        if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(file_icons::FONT)]) {
            eprintln!("gx: couldn't load the file icon font: {e}");
        }
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &CheckForUpdates, cx| updates::check(cx));
        // Extension panel processes go when gx does.
        cx.on_app_quit(|_| {
            // Terminal shells keep running for next time.
            pty_host::quitting();
            ext_panel::shutdown();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.set_menus(panels::menus());
        // The first window reopens the workspaces you left open.
        open_main_window(workspace.clone(), true, cx);
        cx.activate(true);
    });
}

/// A gx window on a folder.
pub fn open_main_window(workspace: PathBuf, restore: bool, cx: &mut App) {
        let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("dev.gx.app".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("gx".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: cfg!(target_os = "macos").then(|| point(px(12.), px(12.))),
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| shell::Shell::new(workspace.clone(), restore, window, cx)),
        )
        .unwrap();
}

#[cfg(test)]
mod replay_tests {
    use super::*;

    #[test]
    fn replay_restores_two_images_from_chunked_prompt_text() {
        let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([100, 50, 25, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let data = compose::base64(png.get_ref());
        let mut turn = Turn::new(String::new(), false);
        for text in [
            "Compare this screenshot[@ima".to_owned(),
            format!("ge](data:image/png;base64,{data}) with this one[@image](data:image/png;base64,"),
            format!("{data})."),
        ] {
            turn.push_replayed_prompt(&json!({"type": "text", "text": text}));
        }
        compose::restore_prompt_images(&mut turn.prompt, &mut turn.attachments);

        assert_eq!(turn.prompt, "Compare this screenshot with this one.");
        assert_eq!(turn.attachments.len(), 2);
        for (i, attachment) in turn.attachments.iter().enumerate() {
            assert_eq!(attachment.name(), format!("Image {}", i + 1));
            let Attachment::Image { image, .. } = attachment else { panic!("expected image attachment") };
            assert_eq!(image::load_from_memory(&image.bytes).unwrap().to_rgba8(), pixels);
        }
    }

    #[test]
    fn replay_restores_structured_image_and_hides_invalid_image_data() {
        let mut turn = Turn::new(String::new(), false);
        let image = json!({"type": "image", "mimeType": "image/png", "data": "aW1hZ2U="});
        turn.push_replayed_prompt(&image);
        assert!(turn.prompt.is_empty());
        assert_eq!(turn.attachments[0].content_block(std::path::Path::new(".")), image);

        turn.push_replayed_prompt(&json!({"type": "text", "text": "[@image](https://example.com/image.png) [@image](data:image/png;base64,invalid)"}));
        compose::restore_prompt_images(&mut turn.prompt, &mut turn.attachments);
        assert_eq!(turn.prompt, "[@image](https://example.com/image.png) [Image unavailable]");
        assert_eq!(turn.attachments.len(), 1);
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    /// In the file editor VS Code's keys win; elsewhere the usual ones do.
    #[test]
    fn editor_keys_take_precedence() {
        let keymap = gpui::Keymap::new(keymap::bindings(&Default::default()));
        let action = |keys: &str, ctx: &str| {
            let keys = if cfg!(target_os = "macos") { keys.to_string() } else { keys.replace("cmd-", "ctrl-") };
            let ks = [gpui::Keystroke::parse(&keys).unwrap()];
            let (found, _) = keymap.bindings_for_input(&ks, &[gpui::KeyContext::parse(ctx).unwrap()]);
            found.first().map(|b| b.action().name().to_string()).unwrap_or_default()
        };
        assert_eq!(action("cmd-/", "Gx Code"), "gx::ToggleComment");
        let block_comment = if cfg!(target_os = "linux") { "ctrl-shift-a" } else { "alt-shift-a" };
        assert_eq!(action(block_comment, "Gx Code"), "gx::ToggleBlockComment");
        assert_eq!(action(block_comment, "Gx"), "");
        assert_eq!(action("cmd-enter", "Gx Code"), "gx::InsertLineBelow");
        assert_eq!(action("cmd-enter", "Gx"), "gx::Submit");
        assert_eq!(action("tab", "Gx Code"), "gx::IndentLines");
        assert_eq!(action("shift-tab", "Gx"), "gx::CycleMode");
        assert_eq!(action("alt-up", "Gx Code"), "gx::MoveLineUp");
        assert_eq!(action("cmd-d", "Gx Code"), "gx::SelectNextOccurrence");
        assert_eq!(action(if cfg!(target_os = "macos") { "cmd-\\" } else { "ctrl-alt-\\" }, "GxTerm"), "gx::SplitRight");
        assert_eq!(action(if cfg!(target_os = "macos") { "cmd-r" } else { "f5" }, "Gx"), "gx::RunApp");
    }

    /// A changed shortcut replaces the default one.
    #[test]
    fn overrides_take_effect() {
        let mut o = keymap::Overrides::default();
        o.insert("ToggleComment".into(), vec!["cmd-shift-7".into()]);
        let keymap = gpui::Keymap::new(keymap::bindings(&o));
        let ctx = [gpui::KeyContext::parse("Gx Code").unwrap()];
        let find = |k: &str| {
            let (b, _) = keymap.bindings_for_input(&[gpui::Keystroke::parse(k).unwrap()], &ctx);
            b.first().map(|b| b.action().name().to_string()).unwrap_or_default()
        };
        assert_eq!(find("cmd-shift-7"), "gx::ToggleComment");
        assert_eq!(find("cmd-/"), "");
    }

    #[test]
    fn step_titles() {
        use serde_json::json;
        // Claude Code: the command is the title, the description says what it's for.
        let raw = json!({"command": "sed -n '1,5p' a.rs\nrg x", "description": "Find the key bindings"});
        assert_eq!(describe_tool("sed -n '1,5p' a.rs\nrg x", &raw), "Find the key bindings");
        // Without a description, only the first line of a long command.
        let raw = json!({"command": "python3 - <<'EOF'\nprint(1)\nEOF"});
        assert_eq!(describe_tool("python3 - <<'EOF'\nprint(1)\nEOF", &raw), "python3 - <<'EOF'");
        // OpenCode's lowercase tool names still get a capital.
        assert_eq!(describe_tool("read", &json!({"filePath": "src/a.rs"})), "Read src/a.rs");
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// The centred column stays clear of the rail at every width that shows it.
    #[test]
    fn column_clears_the_rail() {
        for pane in (200..1600).map(|w| w as f32) {
            let (content, _, rail_fits) = chat_columns(pane);
            let side = (pane - content) / 2.;
            assert!(side >= 20., "pane {pane}: {side}");
            assert!(!rail_fits || side > RAIL_X + RAIL_W, "pane {pane}: {side}");
        }
        // A chat beside a dock keeps at least 380, so it keeps its rail.
        assert!(chat_columns(380.).2);
        assert_eq!(chat_columns(1200.), (580., 220., true));
    }
}
