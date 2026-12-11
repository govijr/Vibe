//! One conversation with a coding agent: its state (`Gx`), how it talks
//! to the agent over ACP, and how it draws.

mod agent;
mod automation;
mod chrome;
mod controls;
pub(crate) mod format;
mod floating_resize;
mod incoming;
pub(crate) mod history;
mod input;
mod keys;
pub(crate) mod layout;
pub(crate) mod model;
mod panes;
mod permissions;
mod prompt;
mod setup;
mod side_task;
mod sidebar;
pub(crate) mod transcript;
mod turn_checkpoints;
mod view;
pub(crate) mod widgets;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    div, linear_color_stop, linear_gradient, point, prelude::*, relative, size, svg, Animation,
    AnimationExt as _, AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    EntityInputHandler, ExternalPaths, FocusHandle, FontStyle, FontWeight, FutureExt as _, ListAlignment, ListOffset, ListState,
    HighlightStyle, InteractiveText, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollHandle, SharedString, StrikethroughStyle, StyledText, Task, UTF16Selection, Window,
};
use serde_json::{json, Value};

use crate::{
    engine,
    acp::{Acp, Agent, AuthMethod, Incoming, AUTH_REQUIRED},
    actions::*,
    app_state::*,
    blank_workspace, browser, browser_mcp,
    compose::{self, Attachment, Completion, Kind, Trigger},
    cookie_import, docks,
    editor::{self, Editor, EditorHost, PromptElement, Unit},
    ext_panel, extensions, file_icons, inbox, keymap, mcp, md, media, open_main_window, panels,
    registry, remote, run, select, session, shell, swipe, terminal,
    theme::{self, px, rgb, rgba, Appearance},
    themes,
    ui::*,
    wake, workbench,
};

pub(crate) use format::*;
pub(crate) use layout::*;
pub(crate) use model::*;
pub(crate) use side_task::{SideKind, SIDE_MARK};
pub(crate) use widgets::*;

/// The link menu opened by clicking a link in a reply.
#[derive(Clone)]
pub(crate) struct LinkMenu {
    pub(crate) url: String,
    pub(crate) position: gpui::Point<gpui::Pixels>,
}

/// A chat pane being dragged by its grip or title.
#[derive(Clone)]
pub(crate) struct ChatPaneDrag {
    pub(crate) id: u64,
    pub(crate) start: gpui::Point<gpui::Pixels>,
    pub(crate) position: gpui::Point<gpui::Pixels>,
    pub(crate) target: Option<(u64, PaneDrop)>,
    pub(crate) active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneDrop { Left, Right, Top, Bottom, Swap }

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PaneKind {
    Agent,
    Editor,
    File(String),
    Files,
    Changes,
    Diff(crate::workbench::Change),
    Terminal,
    Browser,
    Extensions,
    Extension(String),
}

impl PaneKind {
    pub(crate) fn is_editor(&self) -> bool {
        matches!(self, Self::Editor | Self::File(_) | Self::Files | Self::Changes | Self::Diff(_))
    }
}

#[derive(Clone)]
pub(crate) struct FloatingChat {
    pub(crate) id: u64,
    pub(crate) rect: shell::Rect,
    pub(crate) minimized: bool,
    pub(crate) restore_rect: Option<shell::Rect>,
}

pub(crate) use floating_resize::{FloatingPaneKind, FloatingResize};

pub(crate) const EMPTY_CHAT: u64 = u64::MAX;

pub(crate) struct Gx {
    /// The conversation itself: the agent, its settings and the transcript.
    pub(crate) conv: engine::Conversation,
    pub(crate) remote_host: Option<remote::Host>,
    pub(crate) workspace: PathBuf,
    /// What the title shows for this folder: "project" or "project › task".
    pub(crate) place: String,
    /// Whether this is the project or task in front; the others keep
    /// working out of sight.
    pub(crate) shown: bool,
    /// Where this view's pane is in the window, in window pixels. Set by
    /// the shell before each draw; empty means the whole window.
    pub(crate) pane: Bounds<Pixels>,
    /// Whether this pane has the keyboard, and whether there are others.
    pub(crate) pane_focused: bool,
    pub(crate) usage_reading: Option<(String, crate::agent_usage::Reading)>,
    pub(crate) usage_hovered: bool,
    pub(crate) navigation_back: bool,
    pub(crate) navigation_forward: bool,
    pub(crate) pane_multi: bool,
    pub(crate) pane_zoomed: bool,
    /// The window's size in window pixels, as of the last draw.
    pub(crate) window_size: (f32, f32),
    /// A conversation from the last launch to reopen once the agent starts.
    pub(crate) restore_session: Option<String>,
    /// A closed pane may release its idle agent and reopen it on demand.
    pub(crate) agent_parked: bool,
    pub(crate) agent_dormant: bool,
    agent_connection: Option<std::sync::mpsc::Receiver<Result<Acp, String>>>,
    /// The model and effort the conversation being opened was using, until
    /// the agent is back on them.
    pub(crate) wanted: Option<session::Choice>,
    /// That conversation is loading; if it can't, a fresh one starts instead.
    pub(crate) restoring: bool,
    /// The one loading was picked from history, with another agent's.
    pub(crate) opening_chat: bool,
    /// The SSH connection to a remote agent dropped: when to start it again
    /// and which conversation to reopen then.
    pub(crate) reconnect: Option<(Instant, String)>,
    /// Reconnects tried since the agent last started cleanly.
    pub(crate) reconnect_tries: u32,
    pub(crate) active: usize,

    pub(crate) model_menu: bool,
    pub(crate) flash: Option<(String, Instant)>,
    pub(crate) auth_tab: Option<u64>,
    pub(crate) mode_menu: bool,
    pub(crate) access_menu: bool,
    pub(crate) files: Option<Vec<String>>,
    /// Saved conversations for `@` mentions, read when the menu opens.
    pub(crate) chats: Vec<compose::ChatRef>,
    /// Skills on disk for the `/` menu, read when it opens.
    pub(crate) skills: Vec<compose::Command>,
    /// Files, folders and chats picked from the `@` menu, shown as chips in
    /// the prompt. Each is a token in the text, like `@theme.rs`.
    pub(crate) mentions: Vec<Mention>,
    pub(crate) completion: Option<Completion>,
    pub(crate) completion_scroll: ScrollHandle,
    pub(crate) attachments: Vec<Attachment>,

    pub(crate) appearance: Appearance,
    pub(crate) remote_theme_revision: Option<String>,
    pub(crate) remote_theme_checked: Instant,
    /// The look this view last shared with the other panes.
    pub(crate) theme_sent: (theme::Appearance, theme::Palette),
    /// The workspace's conversation is filling an empty editor's page.
    pub(crate) agent_standing_in: bool,
    /// The colours of the Custom theme, and its editor in Settings.
    pub(crate) custom_theme: theme::Palette,
    pub(crate) picker: themes::Picker,
    pub(crate) zoom: f32,
    /// The window is fullscreen, where macOS hides the traffic lights.
    pub(crate) fullscreen: bool,
    pub(crate) notify: bool,
    /// Whether the pointer is over the top bar, used to reveal its icons.
    pub(crate) topbar_hovered: bool,
    /// Whether the pointer is over the split pane controls in the same area.
    pub(crate) pane_controls_hovered: bool,
    pub(crate) window_active: bool,
    /// A turn ended (or the agent failed) since this conversation was last
    /// on screen: the inbox lists it as finished until you look.
    pub(crate) unread: bool,
    /// How many conversations in the window want you, for the inbox button.
    /// Set by the shell before each draw.
    pub(crate) inbox_count: usize,
    /// The inbox sidebar is open. Set by the shell before each draw.
    pub(crate) inbox_shown: bool,
    /// Where a pinned chat history starts, in window pixels: past a pinned
    /// inbox, when one is open. Set by the shell before each draw.
    pub(crate) dock_left: f32,
    /// How much room the pinned sidebars take on the window's left, in
    /// window pixels. Set by the shell before each draw.
    pub(crate) docked_w: f32,
    /// The window's workspace cards or project switcher are over this pane.
    pub(crate) covered: bool,
    /// The inbox state last reported to the workspace (split chats only).
    pub(crate) inbox_key: Option<inbox::Key>,
    pub(crate) palette: Option<panels::Palette>,
    pub(crate) query: Editor,
    pub(crate) settings: bool,
    pub(crate) settings_section: usize,
    /// The Extensions panel, shown in the settings overlay's place.
    pub(crate) exts: extensions::Panel,
    pub(crate) ext_panels: ext_panel::Panels,
    pub(crate) cookie_import: cookie_import::Dialog,
    pub(crate) pair_phone: crate::pair_phone::Dialog,
    pub(crate) agent_reg: registry::Panel,
    pub(crate) editor_settings: workbench::EditorSettings,
    pub(crate) code_search: panels::CodeSearch,
    /// The keyboard shortcuts window, and the command waiting for new keys.
    pub(crate) shortcuts: bool,
    /// The first-run welcome, while it's open.
    pub(crate) onboarding: Option<crate::onboarding::Onboarding>,
    pub(crate) recording: Option<&'static str>,
    pub(crate) shortcut_note: Option<String>,
    pub(crate) confirm_delete: Option<String>,
    /// Conversation names you've changed, by session id; kept in ~/.gx/titles.
    pub(crate) titles: HashMap<String, String>,
    /// Conversations deleted here that the agent can't delete itself.
    pub(crate) hidden: Vec<String>,
    pub(crate) mcp_servers: Vec<mcp::Server>,
    pub(crate) mcp_errors: Vec<String>,
    pub(crate) mcp_state: mcp::State,
    /// Which remote MCP transports the agent accepts (stdio always works).
    pub(crate) mcp_http: bool,
    pub(crate) mcp_sse: bool,
    /// Open "Allow the agent to use <app>?" questions: id → where the answer goes.
    pub(crate) desktop_asks: HashMap<u64, std::sync::mpsc::Sender<Result<String, String>>>,
    pub(crate) next_desktop_ask: u64,
    pub(crate) _subscriptions: Vec<gpui::Subscription>,
    /// A notification to post once this batch of messages is handled.
    pub(crate) pending_notice: Option<(String, String)>,
    pub(crate) browser: browser::Browser,
    /// The changes / files side panel.
    pub(crate) bench: workbench::Workbench,
    /// Width of the side panel (browser or workbench) once dragged, in points.
    /// Where the tools sit, and the docks' sizes.
    pub(crate) docks: docks::Docks,
    /// A chat pane from Split: only a conversation, inside its workspace's
    /// window. Its workspace (`host`) has the tools.
    pub(crate) chat_only: bool,
    pub(crate) pane_kind: PaneKind,
    /// Whether a split-off chat's pane runs up under its host's top bar.
    pub(crate) under_bar: bool,
    pub(crate) host: Option<gpui::WeakEntity<Gx>>,
    /// Split-off conversations stay alive even when their panes are closed.
    pub(crate) split_chats: Vec<(u64, gpui::Entity<Gx>)>,
    /// Visible panes in the Agent tab, including the workspace conversation (0).
    pub(crate) chat_tree: shell::Node,
    /// Temporarily expand one conversation without changing the split tree.
    pub(crate) expanded_chat: Option<u64>,
    pub(crate) chat_layout_motion: shell::LayoutMotion,
    pub(crate) floating_chats: Vec<FloatingChat>,
    pub(crate) floating_drag: Option<(u64, gpui::Point<Pixels>, shell::Rect)>,
    pub(crate) floating_resize: Option<FloatingResize>,
    pub(crate) chat_focus: u64,
    pub(crate) next_chat: u64,
    /// Whether this view holds the keyboard, read each frame.
    pub(crate) has_focus: bool,
    /// A chat divider being dragged: which split, its axis, and its area in window points.
    pub(crate) chat_drag: Option<(Vec<bool>, shell::Axis, shell::Rect)>,
    /// A chat pane being dragged to another pane's place.
    pub(crate) chat_pane_drag: Option<ChatPaneDrag>,
    /// Each chat pane's area in this pane, for finding a drop target.
    pub(crate) chat_pane_rects: Vec<(u64, shell::Rect)>,
    /// A link clicked in a reply, with where the menu should open.
    pub(crate) link_menu: Option<LinkMenu>,
    pub(crate) term: terminal::Terminal,
    pub(crate) remote: panels::RemotePicker,
    pub(crate) run: run::Runner,
    /// The built-in MCP server that lets the agent use the browser.
    pub(crate) browser_mcp: Option<browser_mcp::Server>,

    pub(crate) sidebar: bool,
    /// The history's filter menu is open.
    pub(crate) history_menu: bool,
    pub(crate) history_list: sidebar::HistoryList,
    pub(crate) sessions: Vec<SessionRow>,
    pub(crate) sessions_loading: bool,

    pub(crate) quote: Option<Quote>,
    /// Media in the Markdown file being previewed, with that file's path.
    pub(crate) doc_media: std::cell::RefCell<(String, media::Cache)>,
    /// Text selected in the turn on screen.
    pub(crate) selection: select::Selection,
    pub(crate) minimap_hovered: bool,
    /// Which turn's dash the pointer is on in the left rail.
    pub(crate) minimap_hover: Option<usize>,
    pub(crate) minimap_card_hovered: bool,
    pub(crate) editor: Editor,
    pub(crate) prompt_expanded: bool,
    pub(crate) caret_on: bool,
    pub(crate) caret_since: Instant,
    /// Sent prompts, oldest first, kept across launches in ~/.gx/history.
    pub(crate) history: Vec<String>,
    /// While browsing history with ↑/↓: how far back, and the draft to return to.
    pub(crate) history_pos: Option<usize>,
    pub(crate) history_stash: String,
    pub(crate) copied: Option<(String, Instant)>,
    pub(crate) follow: bool,
    pub(crate) scroll: ScrollHandle,
    pub(crate) focus: FocusHandle,
    pub(crate) _ticker: Task<()>,
    /// The working dot's opacity, stepped by `tick`.
    pub(crate) pulse: f32,
    pub(crate) pulse_since: Instant,
    /// Snapshots around each turn, for its diff and undo.
    pub(crate) checkpoints: turn_checkpoints::Checkpoints,
    /// A one-off prompt in a hidden session (a commit message, say).
    pub(crate) side_task: Option<side_task::SideTask>,
}
