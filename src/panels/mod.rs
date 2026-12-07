//! The ⌘K palette, the ⌘, settings card, the app menu, conversation
//! rename / delete / export, notifications and the context meter.

mod conversations;
mod menus;
mod palette;
mod palette_view;
mod remote_picker;
mod settings;
mod settings_view;
mod widgets;

use gpui::{
    div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight, Menu, MenuItem, OsAction, ScrollHandle, Window,
};
use serde_json::json;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

use crate::{
    acp::Agent,
    compose,
    mcp,
    editor::PromptElement,
    remote,
    theme::{self, px, rgb, rgba, Appearance},
    chat::{Gx, Item, Pending, Status},
    app_state::save_state,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in, menu_row},
};

pub(crate) use menus::{menus, post_notification};
use widgets::*;

pub struct Palette {
    pub mode: PaletteMode,
    pub selected: usize,
    pub scroll: ScrollHandle,
    files: Option<Result<Vec<String>, String>>,
    _file_scan: Option<gpui::Task<()>>,
}

#[derive(Clone)]
pub enum PaletteMode {
    Search,
    FileSearch,
    CodeSearch,
    FileName(crate::workbench::FileNameEdit),
    Rename { id: String },
    RemoteHosts,
    RemoteEdit { index: Option<usize> },
    RemoteFolder { host: remote::Host },
}

#[derive(Default)]
pub struct CodeSearch {
    query: String,
    regex: bool,
    case: bool,
    pub due: Option<Instant>,
    job: Option<Arc<AtomicBool>>,
    generation: u64,
    results: crate::code_search::Results,
    error: Option<String>,
    scroll: ScrollHandle,
}

#[derive(Default)]
pub struct RemotePicker {
    hosts: Vec<remote::Host>,
    select_machine: bool,
    resolving_folder: bool,
    folder_request: u64,
    peers: Vec<remote::Peer>,
    discovering: bool,
    discovery_error: Option<String>,
    profile_error: Option<String>,
    message: Option<String>,
    /// A folder waiting on a sign-in in an SSH terminal: retried quietly
    /// until the terminal's connection lets background commands through.
    login: Option<PendingLogin>,
}

struct PendingLogin {
    host: remote::Host,
    path: std::path::PathBuf,
    until: Instant,
    next: Instant,
    checking: bool,
}

#[derive(Clone)]
enum Act {
    New,
    Open,
    BlankWorkspace,
    Export,
    History,
    Settings,
    Onboarding,
    Extensions,
    Agents,
    Appearance(Appearance),
    Zoom(f32),
    Notify(bool),
    Agent(Agent),
    Mode(String),
    Session { id: String, cwd: String },
    EditMcp,
    Browser,
    BrowserSignIn,
    ImportCookies,
    PairPhone,
    Storage,
    Shortcuts,
    SearchWorkspace,
    OpenFile,
    File(String),
    SaveFile,
    FindInFile { replace: bool },
    Changes,
    Files,
    RemoteHosts,
    ConnectHost(usize),
    RemoteShell(remote::Host),
    AddHost(String),
    RefreshTailnet,
    ForwardedPort(u16),
}

struct Entry {
    group: &'static str,
    label: String,
    detail: String,
    act: Act,
}
