//! Headless project operations shared by the Vibe mobile and local clients.
pub(crate) mod acp_client;
mod agent;
mod agent_store;
mod changes;
mod client;
mod git;
pub(crate) mod command;
mod http;
mod index;
pub(crate) mod ipc;
mod journal;
pub(crate) mod pairing;
pub(crate) mod preview;
mod project;
mod pty;
pub(crate) mod workspace;

use std::{
    collections::VecDeque,
    fs::{self, DirBuilder, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use rand::{RngCore, rngs::OsRng};
use serde_json::{Value, json};

use self::{
    agent::Chat,
    project::{Job, Project},
};

type Result<T> = std::result::Result<T, String>;

/// The device name for same-user socket calls. Paired labels cannot contain
/// a colon, so a phone can never claim it.
const LOCAL: &str = ":local";

/// Set once the bearer HTTP listener is accepting connections.
static LISTENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether the phone listener will join the tailnet, and its loopback port.
static TAILSCALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// Set when this process is Vibe Host. Code shared with the desktop must
/// then do its work in-process rather than asking a host, or it would start
/// another host.
static IN_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn in_host() -> bool {
    IN_HOST.load(std::sync::atomic::Ordering::Acquire)
}

/// The executable a desktop-started host runs: the AppImage itself on Linux.
pub(crate) fn launch_exe() -> std::io::Result<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|_| cfg!(target_os = "linux"))
        .map(PathBuf::from)
        .map_or_else(std::env::current_exe, Ok)
}

/// Which build this process is running, read once when the process starts.
/// An update or a rebuild replaces the executable, so its size and
/// modification time change even when the version number does not.
pub(crate) fn build_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let stamp = launch_exe().and_then(fs::metadata).ok().map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_nanos());
            format!("{}-{modified}", meta.len())
        });
        format!("{}-{}", env!("CARGO_PKG_VERSION"), stamp.unwrap_or_default())
    })
}

fn paired(dir: &std::path::Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("device-"))
    })
}

pub(super) fn identifier() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn host_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("VIBE_HOST_STATE_DIR") {
        Some(path) => PathBuf::from(path),
        None => crate::platform::gx_dir()
            .ok_or("No home directory.")?
            .join("host"),
    };
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let metadata = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != rustix::process::getuid().as_raw()
    {
        return Err("The Vibe host directory must be private and owned by this user.".into());
    }
    Ok(dir)
}

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let command = args.next().unwrap_or_default();
    if matches!(command.as_str(), "call" | "mcp") {
        return client::run(&command, args);
    }
    let dir = host_dir()?;
    match command.as_str() {
        "pair" | "revoke" => {
            let device = args.next().ok_or("Supply a device label.")?;
            if args.next().is_some() {
                return Err("Use a device label containing letters, digits, or hyphens.".into());
            }
            if command == "revoke" {
                return pairing::revoke(&device);
            }
            println!("{}", pairing::pair(&device)?);
            return Ok(());
        }
        "serve" => {
            IN_HOST.store(true, std::sync::atomic::Ordering::Release);
            build_id();
            raise_file_limit();
        }
        _ => return Err("Usage: gx host serve [--local | --port PORT] [--terminal] [--tailscale HELPER] [PROJECT ...] | pair DEVICE | revoke DEVICE | call METHOD [JSON] | mcp".into()),
    }
    let mut port = 47821;
    let mut roots = Vec::new();
    let mut terminal = false;
    let mut tailnet = None;
    let mut local = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                port = args
                    .next()
                    .and_then(|port| port.parse().ok())
                    .filter(|p| *p > 0)
                    .ok_or("Supply a valid port.")?
            }
            "--local" => local = true,
            "--desktop" => {} // Kept for older launch scripts.
            "--terminal" => terminal = true,
            "--tailscale" => {
                tailnet = Some(PathBuf::from(
                    args.next().ok_or("Supply the vibe-tailnet executable.")?,
                ))
            }
            _ if arg.starts_with('-') => return Err(format!("Unknown option {arg}")),
            _ => roots.push(PathBuf::from(arg)),
        }
    }
    // Without explicit projects, follow the desktop's open workspaces.
    let follow = roots.is_empty();
    let mut projects = Vec::new();
    if follow {
        projects = desktop_projects();
    }
    for root in roots {
        let project = Project::open(&root)?;
        if !projects
            .iter()
            .any(|existing: &Project| existing.id == project.id)
        {
            projects.push(project);
        }
    }
    if projects.is_empty() && !local {
        return Err("Open a local Vibe project or pass its path to host serve.".into());
    }

    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Vibe Host is already running.")?;
    let chats_dir = dir.join("chats");
    fs::create_dir_all(&chats_dir).map_err(|e| e.to_string())?;
    let chats = fs::read_dir(&chats_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|entry| Chat::read_entry(&entry.ok()?.path()))
        .collect();

    let data = Arc::new(Mutex::new(State {
        projects,
        chats_dir,
        chats,
        jobs: Vec::new(),
        recent: VecDeque::new(),
        terminal: terminal || local,
        local,
        published: std::collections::HashMap::new(),
        job_marks: std::collections::HashMap::new(),
        preview_mark: Vec::new(),
        desktop_mark: 0,
        config_mark: 0,
        theme_mark: None,
    }));
    let worker = data.clone();
    std::thread::spawn(move || {
        for round in 1u64.. {
            std::thread::sleep(Duration::from_millis(150));
            // Read the desktop's workspaces every few seconds, outside the lock.
            let found = (follow && round % 30 == 0).then(desktop_projects);
            let mut state = worker.lock().unwrap();
            if let Some(found) = found {
                state.follow(found);
            }
            state.tick();
            state.publish();
        }
    });
    index::watch();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    crate::pty_host::listen(&dir).map_err(|error| error.to_string())?;
    ipc::listen(&dir, data.clone()).map_err(|error| error.to_string())?;
    if !local {
        return http::serve(port, dir, data, tailnet, false);
    }
    PORT.store(port, std::sync::atomic::Ordering::Release);
    // The desktop starts this host. It opens the phone listener once a
    // device is paired, so pairing works without restarting the desktop.
    // A listener failure leaves the desktop's agents and terminals running.
    std::thread::spawn(move || {
        while !paired(&dir) {
            std::thread::sleep(Duration::from_secs(2));
        }
        // An explicit --tailscale helper starts with the listener; otherwise
        // the listener keeps whichever helper is built running.
        let watch = tailnet.is_none();
        if let Err(error) = http::serve(port, dir, data, tailnet, watch) {
            eprintln!("vibe host: the phone listener stopped: {error}");
        }
    });
    loop {
        std::thread::park();
    }
}

/// The host owns pipes and sockets for many simultaneous conversations.
/// Finder-launched processes commonly inherit a soft limit of only 256.
fn raise_file_limit() {
    unsafe {
        let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        if libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) != 0 { return; }
        let mut limit = limit.assume_init();
        let target = limit.rlim_max.min(4096);
        if limit.rlim_cur < target {
            limit.rlim_cur = target;
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                eprintln!("vibe host: could not raise the open file limit: {}", std::io::Error::last_os_error());
            }
        }
    }
}

type Recent = VecDeque<(String, Value, Result<Value>)>;

/// The local folders the desktop has open, focused workspace first.
fn saved_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(saved) = crate::session::Saved::load() {
        let mut views = saved.views;
        if saved.focused < views.len() {
            views.swap(0, saved.focused);
        }
        for view in views.into_iter().filter(|view| view.machine.is_none()) {
            roots.push(view.path);
            roots.extend(
                view.chats
                    .into_iter()
                    .chain([view.chat])
                    .filter_map(|chat| chat.folder),
            );
        }
    }
    roots.retain(|root| root.is_dir() && root.parent().is_some());
    roots
}

/// Everything the desktop's workspace switcher lists: open workspaces
/// first, then saved folders, their worktrees, and Codex and Claude worktrees.
fn desktop_projects() -> Vec<Project> {
    let open: Vec<PathBuf> = saved_roots()
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    let mut out: Vec<Project> = Vec::new();
    let mut add = |path: &std::path::Path, meta: Value| {
        let Ok(mut project) = Project::open(path) else { return };
        if out.iter().any(|existing| existing.id == project.id) {
            return;
        }
        let mut meta = meta;
        meta["open"] = json!(open.contains(&project.root));
        project.meta = meta;
        out.push(project);
    };
    let entries = crate::shell::switcher_entries();
    for root in &open {
        let entry = entries.iter().find(|entry| entry.path.canonicalize().ok().as_ref() == Some(root));
        add(root, entry.map_or_else(|| json!({"kind": "folder"}), entry_meta));
    }
    for entry in &entries {
        add(&entry.path, entry_meta(entry));
    }
    out
}

fn entry_meta(entry: &crate::shell::SwitcherEntry) -> Value {
    let name = |path: &std::path::Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
    // The switcher names Codex checkouts by their id folder too: they share a name.
    let label = match entry.kind {
        "codex" => entry.path.parent().and_then(name).zip(name(&entry.path)).map(|(id, dir)| format!("{id}/{dir}")),
        _ => None,
    };
    json!({
        "kind": entry.kind,
        "label": entry.branch.clone().or(label),
        "branch": entry.branch,
        "parent": entry.project.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy()),
    })
}

/// Resolve the saved desktop appearance into a portable phone palette.
fn phone_theme() -> Value {
    use crate::theme::{Appearance, Palette, DEFAULT_CUSTOM, PRESETS};
    let id = crate::app_state::load_state("theme").unwrap_or_else(|| "system".into());
    let appearance = Appearance::from_id(&id);
    let palette: Option<Palette> = match appearance {
        Appearance::Preset(i) => Some(PRESETS[i].palette),
        Appearance::Custom => Some(crate::app_state::load_state("theme_custom")
            .and_then(|s| Palette::decode(&s)).unwrap_or(DEFAULT_CUSTOM)),
        _ => None,
    };
    let dark = match appearance {
        Appearance::Dark => true,
        Appearance::System => crate::app_state::load_state("theme_system_dark").as_deref() == Some("dark"),
        _ => palette.is_some_and(|p| p.is_dark()),
    };
    let custom = crate::app_state::load_state("theme_custom").and_then(|s| Palette::decode(&s)).unwrap_or(DEFAULT_CUSTOM);
    json!({"appearance": appearance.id(), "dark": dark,
        "custom": {"bg": custom.bg, "fg": custom.fg, "accent": custom.accent},
        "palette": palette.map(|p| json!({"bg": p.bg, "fg": p.fg, "accent": p.accent}))})
}

struct State {
    projects: Vec<Project>,
    chats_dir: PathBuf,
    chats: Vec<Chat>,
    jobs: Vec<Job>,
    recent: Recent,
    terminal: bool,
    local: bool,
    /// Each conversation's revision and list summary as last announced.
    published: std::collections::HashMap<String, (u64, (String, usize, usize))>,
    job_marks: std::collections::HashMap<String, (bool, usize, Vec<u8>)>,
    preview_mark: Vec<(String, String)>,
    desktop_mark: usize,
    /// The sum of every conversation's `config_rev` as last announced.
    config_mark: u64,
    theme_mark: Option<Value>,
}

impl State {
    fn project(&self, id: &str) -> Result<Project> {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .cloned()
            .ok_or_else(|| "Project is not shared by this host.".into())
    }

    /// Match the projects to the desktop's open workspaces, keeping any
    /// project with a live conversation.
    fn follow(&mut self, found: Vec<Project>) {
        let mut next = found;
        for project in &self.projects {
            let busy = self
                .chats
                .iter()
                .any(|chat| chat.project == project.id && chat.live());
            if busy && !next.iter().any(|existing| existing.id == project.id) {
                next.push(project.clone());
            }
        }
        let ids = |list: &[Project]| list.iter().map(|p| p.summary()).collect::<Vec<_>>();
        if ids(&next) != ids(&self.projects) {
            self.projects = next;
            changes::bump("projects");
        }
    }

    /// Announce what changed since the last call to the change feed.
    fn publish(&mut self) {
        let mut topics = Vec::new();
        for chat in &self.chats {
            let summary = chat.summary_key();
            let previous = self.published.get(&chat.id);
            if previous.is_some_and(|(rev, _)| *rev == chat.rev) {
                continue;
            }
            topics.push(format!("chat:{}", chat.id));
            if previous.is_none_or(|(_, old)| *old != summary) {
                topics.push(format!("chats:{}", chat.project));
                topics.push("live".into());
            }
            self.published.insert(chat.id.clone(), (chat.rev, summary));
        }
        for job in &mut self.jobs {
            let signature = job.signature();
            if self.job_marks.get(&job.id) != Some(&signature) {
                topics.push(format!("job:{}", job.id));
                if self.job_marks.get(&job.id).is_none_or(|old| old.0 != signature.0) {
                    topics.push(format!("jobs:{}", job.project));
                }
                self.job_marks.insert(job.id.clone(), signature);
            }
        }
        let previews = preview::signature();
        if previews != self.preview_mark {
            for (project, _) in previews.iter().chain(&self.preview_mark) {
                topics.push(format!("previews:{project}"));
            }
            self.preview_mark = previews;
        }
        let configs: u64 = self.chats.iter().map(|chat| chat.config_rev).sum();
        if configs != self.config_mark {
            self.config_mark = configs;
            topics.push("agents".into());
        }
        let desktops = ipc::DESKTOPS.load(std::sync::atomic::Ordering::Acquire);
        if desktops != self.desktop_mark {
            self.desktop_mark = desktops;
            topics.push("desktop".into());
        }
        let theme = phone_theme();
        if self.theme_mark.as_ref() != Some(&theme) {
            self.theme_mark = Some(theme);
            topics.push("theme".into());
        }
        topics.sort();
        topics.dedup();
        changes::bump_all(topics);
    }

    fn tick(&mut self) {
        for chat in &mut self.chats {
            if let Some(project) = self
                .projects
                .iter()
                .find(|project| project.id == chat.project)
            {
                chat.tick(&project.root);
            }
            if chat.dirty {
                match chat.checkpoint(&self.chats_dir) {
                    Ok(()) => chat.dirty = false,
                    Err(error) => {
                        eprintln!("vibe host: could not save conversation: {error}");
                        chat.dirty = false;
                    }
                }
            }
        }
    }

    fn call(&mut self, device: &str, params: &Value, extra: &str) -> Result<Value> {
        let result = self.call_inner(device, params, extra);
        self.publish();
        result
    }

    fn call_inner(&mut self, device: &str, params: &Value, extra: &str) -> Result<Value> {
        let method = field(params, "method")?;
        if READS.contains(&method) {
            return self.dispatch(method, params, extra);
        }
        let request = field(params, "request_id")?;
        if request.len() > 128 {
            return Err("Request ID is too long.".into());
        }
        let key = format!("{device}:{request}");
        if let Some((_, old, result)) = self.recent.iter().find(|(id, _, _)| *id == key) {
            if old != params {
                return Err("That request ID was already used for another operation.".into());
            }
            return result.clone();
        }
        let result = self.dispatch(method, params, extra);
        if self.recent.len() >= 512 {
            self.recent.pop_front();
        }
        self.recent.push_back((key, params.clone(), result.clone()));
        result
    }

    fn dispatch(&mut self, method: &str, params: &Value, extra: &str) -> Result<Value> {
        use crate::acp::Agent;
        match method {
            "theme.get" => return Ok(phone_theme()),
            "theme.set" => {
                let id = field(params, "appearance")?;
                let appearance = crate::theme::Appearance::from_id(id);
                if appearance.id() != id { return Err("Unknown theme.".into()); }
                if let Some(colors) = params.get("custom") {
                    let color = |name: &str| colors[name].as_u64()
                        .filter(|value| *value <= 0xffffff)
                        .map(|value| value as u32)
                        .ok_or_else(|| format!("Invalid custom {name} color."));
                    let palette = crate::theme::Palette { bg: color("bg")?, fg: color("fg")?, accent: color("accent")? };
                    let path = crate::app_state::state_file("theme_custom").ok_or("No settings directory.")?;
                    std::fs::write(path, palette.encode()).map_err(|e| e.to_string())?;
                }
                let path = crate::app_state::state_file("theme").ok_or("No settings directory.")?;
                std::fs::write(path, id).map_err(|e| e.to_string())?;
                // A separate revision tells every desktop view to reload, even if
                // the same theme is selected again after editing its colors.
                let path = crate::app_state::state_file("theme_remote_revision").ok_or("No settings directory.")?;
                std::fs::write(path, identifier()).map_err(|e| e.to_string())?;
                return Ok(phone_theme());
            },
            "live.list" => {
                let names: std::collections::HashMap<&str, Value> = self
                    .projects
                    .iter()
                    .map(|project| (project.id.as_str(), project.summary()["name"].clone()))
                    .collect();
                let mut live: Vec<&Chat> = self.chats.iter().filter(|chat| chat.live() && !chat.warm()).collect();
                live.sort_by_key(|chat| std::cmp::Reverse(chat.updated));
                return Ok(json!(
                    live.into_iter()
                        .map(|chat| {
                            let mut view = chat.view(None, false);
                            view["project_name"] =
                                names.get(chat.project.as_str()).cloned().unwrap_or(Value::Null);
                            view
                        })
                        .collect::<Vec<_>>()
                ));
            }
            "projects.list" => {
                return Ok(
                    json!({"projects": self.projects.iter().map(Project::summary).collect::<Vec<_>>(),
                "terminal": self.terminal, "version": 1}),
                );
            }
            "agents.list" => {
                // Each agent's choices as its latest conversation saw them,
                // so a new conversation can offer them before it starts.
                let config = |id: &str| {
                    self.chats
                        .iter()
                        .filter(|chat| chat.agent == id && chat.config.is_object())
                        .max_by_key(|chat| chat.updated)
                        .map_or(Value::Null, |chat| chat.config.clone())
                };
                return Ok(json!(
                    Agent::all()
                        .iter()
                        .filter(|agent| agent.installed())
                        .map(|agent| json!({"id": agent.id(), "name": agent.label(), "config": config(agent.id())}))
                        .collect::<Vec<_>>()
                ));
            }
            _ => {}
        }
        let project = self.project(field(params, "project")?)?;
        let id = params["id"].as_str().unwrap_or_default();
        let offset = params["offset"].as_u64();
        match method {
            "files.list" => project.files(
                params["path"].as_str().unwrap_or_default(),
                offset.unwrap_or(0) as usize,
            ),
            "chats.list" => {
                let list: Vec<_> = self
                    .chats
                    .iter()
                    .rev()
                    .filter(|chat| chat.project == project.id)
                    .skip(offset.unwrap_or(0) as usize)
                    .take(50)
                    .map(|chat| chat.view(None, false))
                    .collect();
                Ok(json!(list))
            }
            "chat.warm" => {
                // A new conversation's agent, started before its first prompt
                // so the composer can offer its models and modes.
                let agent = field(params, "agent")?;
                for chat in self.chats.iter_mut().filter(|chat| chat.project == project.id && chat.agent != agent && chat.warm()) {
                    chat.cool();
                }
                if let Some(chat) = self.chats.iter().find(|chat| chat.project == project.id && chat.agent == agent && chat.warm()) {
                    return Ok(json!({"id": chat.id}));
                }
                self.dispatch("chat.start", params, extra)
            }
            "chat.start" => {
                if self
                    .chats
                    .iter()
                    .filter(|chat| !matches!(chat.status.as_str(), "archived" | "failed"))
                    .count()
                    >= 16
                {
                    return Err("The host has reached its live agent limit.".into());
                }
                let agent = Agent::from_id(field(params, "agent")?).ok_or("Unknown agent.")?;
                let id = identifier();
                // Model, effort and mode to switch to once the session opens.
                let wanted = ["model", "effort", "mode"]
                    .into_iter()
                    .filter_map(|kind| Some((kind.to_owned(), params[kind].as_str().filter(|v| !v.is_empty() && v.len() < 200)?.to_owned())))
                    .collect();
                let chat = Chat::start(id.clone(), project.id.clone(), &project.root, agent, wanted)?;
                self.chats.push(chat);
                Ok(json!({"id": id}))
            }
            "chat.resume" => {
                let session = field(params, "session")?;
                let agent = Agent::from_id(field(params, "agent")?).ok_or("Unknown agent.")?;
                if let Some(chat) = self.chats.iter_mut().find(|chat| {
                    chat.project == project.id && chat.session.as_deref() == Some(session)
                }) {
                    if !chat.live() {
                        chat.reopen(&project.root)?;
                    }
                    return Ok(json!({"id": chat.id}));
                }
                if self.chats.iter().filter(|chat| chat.live()).count() >= 16 {
                    return Err("The host has reached its live agent limit.".into());
                }
                let mut chat = Chat::resumable(
                    identifier(),
                    project.id.clone(),
                    agent.id().into(),
                    session.into(),
                );
                let reply = chat.reopen(&project.root)?;
                self.chats.push(chat);
                Ok(reply)
            }
            "chat.get" | "chat.send" | "chat.stop" | "chat.approve" | "chat.reopen" | "chat.config" => {
                if method == "chat.reopen"
                    && self
                        .chats
                        .iter()
                        .filter(|chat| !matches!(chat.status.as_str(), "archived" | "failed"))
                        .count()
                        >= 16
                {
                    return Err("The host has reached its live agent limit.".into());
                }
                let chat = self
                    .chats
                    .iter_mut()
                    .find(|chat| chat.id == id && chat.project == project.id)
                    .ok_or("Unknown conversation.")?;
                match method {
                    "chat.get" => Ok(match params["from"].as_u64() {
                        Some(from) => chat.view_from(from),
                        None => chat.view(offset, true),
                    }),
                    "chat.send" => chat.send(field(params, "text")?, extra),
                    "chat.stop" => chat.cancel(),
                    "chat.reopen" => chat.reopen(&project.root),
                    "chat.config" => chat.configure(field(params, "kind")?, field(params, "value")?),
                    _ => chat.approve(field(params, "approval")?, field(params, "option")?),
                }
            }
            "jobs.list" if self.terminal => Ok(json!(
                self.jobs
                    .iter_mut()
                    .rev()
                    .filter(|job| job.project == project.id)
                    .map(|job| job.view(false))
                    .collect::<Vec<_>>()
            )),
            "job.start" if self.terminal => {
                let command = field(params, "command")?;
                if command.len() > 8192 {
                    return Err("Command is too long.".into());
                }
                if self.jobs.len() >= 32 {
                    let index = self
                        .jobs
                        .iter_mut()
                        .position(|job| job.view(false)["running"] == false)
                        .ok_or("Too many running commands.")?;
                    self.jobs.remove(index);
                }
                let job = Job::start(&project, command.into())?;
                let id = job.id.clone();
                self.jobs.push(job);
                Ok(json!({"id": id}))
            }
            "job.get" | "job.stop" if self.terminal => {
                let job = self
                    .jobs
                    .iter_mut()
                    .find(|job| job.id == id && job.project == project.id)
                    .ok_or("Unknown command.")?;
                if method == "job.stop" {
                    job.stop();
                }
                Ok(job.view(true))
            }
            "previews.list" => Ok(preview::list(&project.id)),
            "git.switch" => {
                let reply = git::switch(&project.root, field(params, "branch")?, params["create"] == true)?;
                changes::bump_all([format!("git:{}", project.id), "projects".into()]);
                Ok(reply)
            }
            "git.worktree" => {
                let path = git::worktree(&project.root, field(params, "branch")?, params["create"] == true)?;
                let mut opened = Project::open(&path)?;
                let branch = field(params, "branch")?;
                opened.meta = json!({"kind": "worktree", "label": branch, "branch": branch,
                    "parent": project.root.file_name().map(|n| n.to_string_lossy())});
                let id = opened.id.clone();
                if !self.projects.iter().any(|existing| existing.id == id) {
                    self.projects.push(opened);
                }
                changes::bump_all([format!("git:{}", project.id), "projects".into()]);
                Ok(json!({"project": id}))
            }
            _ => Err("That operation is unavailable on this host.".into()),
        }
    }
}

/// Methods that change nothing, so they need no `request_id`.
const READS: &[&str] = &[
    "theme.get",
    "projects.list",
    "agents.list",
    "files.list",
    "chats.list",
    "live.list",
    "chat.get",
    "jobs.list",
    "job.get",
    "previews.list",
    "git.branches",
    "git.diff",
    "pty.list",
    "pty.screen",
];

/// Every method a client may call, for `host.hello`.
const METHODS: &[&str] = &[
    "host.hello",
    "desktop.status",
    "theme.get",
    "theme.set",
    "projects.list",
    "agents.list",
    "files.list",
    "chats.list",
    "live.list",
    "chat.get",
    "chat.start",
    "chat.send",
    "chat.stop",
    "chat.approve",
    "chat.reopen",
    "chat.resume",
    "history.list",
    "history.read",
    "complete.index",
    "jobs.list",
    "job.get",
    "job.start",
    "job.stop",
    "previews.list",
    "chat.config",
    "chat.warm",
    "git.branches",
    "git.diff",
    "git.switch",
    "git.worktree",
    "pty.list",
    "pty.open",
    "pty.screen",
    "pty.input",
    "pty.resize",
    "pty.close",
];

/// The protocol version in `host.hello`; see docs/protocol.md.
const PROTOCOL: u64 = 2;

fn project_of(state: &Mutex<State>, params: &Value) -> Result<Project> {
    state.lock().unwrap().project(field(params, "project")?)
}

fn call(state: &Mutex<State>, device: &str, params: &Value) -> Result<Value> {
    let method = field(params, "method")?;
    // Methods that read the disk run without the state lock.
    match method {
        "host.hello" => {
            let (epoch, seq) = changes::head();
            let terminal = state.lock().unwrap().terminal;
            return Ok(json!({
                "protocol": PROTOCOL, "epoch": epoch, "seq": seq, "build": build_id(),
                "terminal": terminal, "methods": METHODS,
            }));
        }
        "complete.index" => {
            let project = project_of(state, params)?;
            return Ok(index::index(&project.id, &project.root));
        }
        "files.list" => {
            let project = project_of(state, params)?;
            return project.files(
                params["path"].as_str().unwrap_or_default(),
                params["offset"].as_u64().unwrap_or(0) as usize,
            );
        }
        "git.branches" => {
            let project = project_of(state, params)?;
            return git::branches(&project.root);
        }
        "git.diff" => {
            let project = project_of(state, params)?;
            return git::diff(&project.root);
        }
        "pty.list" | "pty.open" | "pty.screen" | "pty.input" | "pty.resize" | "pty.close" => {
            let (project, terminal) = {
                let state = state.lock().unwrap();
                (state.project(field(params, "project")?)?, state.terminal)
            };
            if !terminal {
                return Err("Commands are off on this host.".into());
            }
            return match method {
                "pty.list" => Ok(pty::list(&project.id)),
                "pty.open" => pty::open(&project.id, &project.root, params),
                "pty.screen" => pty::screen(&project.id, params),
                "pty.input" => pty::input(&project.id, params),
                "pty.resize" => pty::resize(&project.id, params),
                _ => pty::close(&project.id, params),
            };
        }
        "history.list" => {
            let project = project_of(state, params)?;
            let saved = index::transcripts(&project.root);
            let host = state.lock().unwrap();
            let mut items: Vec<Value> = host
                .chats
                .iter()
                .filter(|chat| chat.project == project.id && !chat.turns.is_empty())
                .map(|chat| {
                    json!({"id": chat.id, "kind": "chat", "title": chat.title(),
                        "updated": chat.updated, "agent": chat.agent, "session": chat.session,
                        "status": chat.status, "live": chat.live()})
                })
                .collect();
            let sessions: std::collections::HashSet<String> = host
                .chats
                .iter()
                .filter_map(|chat| chat.session.clone())
                .collect();
            drop(host);
            items.extend(
                saved
                    .into_iter()
                    .filter(|item| !sessions.contains(item["id"].as_str().unwrap_or_default())),
            );
            items.sort_by_key(|item| std::cmp::Reverse(item["updated"].as_u64().unwrap_or(0)));
            items.truncate(200);
            return Ok(json!(items));
        }
        "history.read" => {
            let project = project_of(state, params)?;
            let id = field(params, "id")?;
            if let Some(markdown) = state
                .lock()
                .unwrap()
                .chats
                .iter()
                .find(|chat| chat.id == id && chat.project == project.id)
                .map(Chat::markdown)
            {
                return Ok(json!({"title": markdown.lines().next().unwrap_or_default().trim_start_matches("# "), "markdown": markdown}));
            }
            let (title, markdown) =
                index::transcript(id).ok_or("That conversation has no saved transcript.")?;
            return Ok(json!({"title": title, "markdown": markdown}));
        }
        _ => {}
    }
    let extra = if method == "chat.send"
        && (params["skills"].is_array() || params["chats"].is_array())
    {
        index::attachments(&project_of(state, params)?.root, params)?
    } else {
        String::new()
    };
    if method == "desktop.status" {
        let desktops = ipc::DESKTOPS.load(std::sync::atomic::Ordering::Acquire);
        return Ok(json!({"enabled": true, "connected": desktops > 0, "desktops": desktops}));
    }
    if device == LOCAL {
        match method {
            "host.info" => {
                return Ok(json!({
                    "build": build_id(), "pid": std::process::id(),
                    "managed": state.lock().unwrap().local,
                    "listening": LISTENING.load(std::sync::atomic::Ordering::Acquire),
                    "port": PORT.load(std::sync::atomic::Ordering::Acquire),
                    "tailscale": TAILSCALE.load(std::sync::atomic::Ordering::Acquire),
                    "url": pairing::tailnet_url(),
                    "login": pairing::tailnet_login(),
                    "tailnet_error": pairing::tailnet_error(),
                }));
            }
            "host.shutdown" => {
                // Reply first; the agents see their input close and exit.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(100));
                    std::process::exit(0);
                });
                return Ok(json!({"stopping": true}));
            }
            _ => {}
        }
    }
    state.lock().unwrap().call(device, params, &extra)
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("Missing {name}."))
}
