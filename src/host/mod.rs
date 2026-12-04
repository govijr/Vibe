//! Headless project operations shared by the Vibe mobile and local clients.
pub(crate) mod acp_client;
mod agent;
mod agent_store;
mod client;
pub(crate) mod command;
mod http;
pub(crate) mod ipc;
mod journal;
pub(crate) mod preview;
mod project;
pub(crate) mod workspace;

use std::{
    collections::VecDeque,
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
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
            if device.is_empty() || device.len() > 48 || !device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || args.next().is_some() {
                return Err("Use a device label containing letters, digits, or hyphens.".into());
            }
            let file = dir.join(format!("device-{device}"));
            if command == "revoke" { return fs::remove_file(file).map_err(|e| e.to_string()); }
            let token = identifier();
            OpenOptions::new().create_new(true).write(true).mode(0o600).open(file)
                .and_then(|mut file| file.write_all(token.as_bytes())).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("Device {device} is already paired. Revoke it first or use another label.")
                    } else { error.to_string() }
                })?;
            println!("{device}.{token}");
            return Ok(());
        }
        "serve" => {
            build_id();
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
    if roots.is_empty() {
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
    }
    let mut projects = Vec::new();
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
    }));
    let worker = data.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(150));
            worker.lock().unwrap().tick();
        }
    });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    crate::pty_host::listen(&dir).map_err(|error| error.to_string())?;
    ipc::listen(&dir, data.clone()).map_err(|error| error.to_string())?;
    if !local {
        return http::serve(port, dir, data, tailnet);
    }
    // The desktop starts this host. It opens the phone listener once a
    // device is paired, so pairing works without restarting the desktop.
    // A listener failure leaves the desktop's agents and terminals running.
    let tailnet = tailnet.or_else(|| {
        let helper = std::env::current_exe().ok()?.with_file_name("vibe-tailnet");
        helper.is_file().then_some(helper)
    });
    std::thread::spawn(move || {
        while !paired(&dir) {
            std::thread::sleep(Duration::from_secs(2));
        }
        if let Err(error) = http::serve(port, dir, data, tailnet) {
            eprintln!("vibe host: the phone listener stopped: {error}");
        }
    });
    loop {
        std::thread::park();
    }
}

type Recent = VecDeque<(String, Value, Result<Value>)>;

struct State {
    projects: Vec<Project>,
    chats_dir: PathBuf,
    chats: Vec<Chat>,
    jobs: Vec<Job>,
    recent: Recent,
    terminal: bool,
    local: bool,
}

impl State {
    fn project(&self, id: &str) -> Result<Project> {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .cloned()
            .ok_or_else(|| "Project is not shared by this host.".into())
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

    fn call(&mut self, device: &str, params: &Value) -> Result<Value> {
        let method = field(params, "method")?;
        if matches!(
            method,
            "projects.list"
                | "agents.list"
                | "files.list"
                | "chats.list"
                | "chat.get"
                | "jobs.list"
                | "job.get"
                | "previews.list"
        ) {
            return self.dispatch(method, params);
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
        let result = self.dispatch(method, params);
        if self.recent.len() >= 512 {
            self.recent.pop_front();
        }
        self.recent.push_back((key, params.clone(), result.clone()));
        result
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value> {
        use crate::acp::Agent;
        match method {
            "projects.list" => {
                return Ok(
                    json!({"projects": self.projects.iter().map(Project::summary).collect::<Vec<_>>(),
                "terminal": self.terminal, "version": 1}),
                );
            }
            "agents.list" => {
                return Ok(json!(
                    Agent::all()
                        .iter()
                        .filter(|agent| agent.installed())
                        .map(|agent| json!({"id": agent.id(), "name": agent.label()}))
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
                let chat = Chat::start(id.clone(), project.id.clone(), &project.root, agent)?;
                self.chats.push(chat);
                Ok(json!({"id": id}))
            }
            "chat.get" | "chat.send" | "chat.stop" | "chat.approve" | "chat.reopen" => {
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
                    "chat.get" => Ok(chat.view(offset, true)),
                    "chat.send" => chat.send(field(params, "text")?),
                    "chat.stop" => chat.cancel(),
                    "chat.reopen" => chat.reopen(&project.root),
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
            _ => Err("That operation is unavailable on this host.".into()),
        }
    }
}

fn call(state: &Mutex<State>, device: &str, params: &Value) -> Result<Value> {
    let method = field(params, "method")?;
    if method == "desktop.status" {
        return Ok(json!({"enabled": false, "connected": false}));
    }
    if device == LOCAL {
        match method {
            "host.info" => {
                return Ok(json!({
                    "build": build_id(), "pid": std::process::id(),
                    "managed": state.lock().unwrap().local,
                    "listening": LISTENING.load(std::sync::atomic::Ordering::Acquire),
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
    state.lock().unwrap().call(device, params)
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("Missing {name}."))
}
