//! The Run button.
//!
//! gx doesn't guess how to start a project. The agent says so with the
//! `run_configure` tool (its instructions tell it to, whenever it makes
//! something runnable), and gx keeps that in `.gx/run.json`. A project can
//! have several targets (a web dev server, a Mac app, an API…): with one,
//! the button runs it; with more, it opens a menu of them.
//!
//! Projects nobody has configured still get a menu: gx detects common
//! stacks (Cargo, Vite, Next.js, Express, Django, FastAPI…) in the project
//! and its top-level folders; see `detect`. Saved targets win over detected
//! ones with the same name or command.
//!
//! Each target runs in its own terminal tab. A target with a page opens in
//! the browser panel once its server answers, and if it crashes or the page
//! throws, one click hands the error back to the agent.

use std::{
    collections::HashMap,
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use gpui::{div, prelude::*, AnyElement, Context, ElementId, FontWeight, MouseButton};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

mod detect;

use crate::{
    browser_mcp::Call,
    theme::{px, rgb, rgba},
    chat::{Gx, Status},
    ui::{DANGER, FAINT, HOVER_BG, INK, MUTED, menu_panel, menu_row},
};

/// One thing in the project that can be run.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Target {
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The stack it was detected as ("Vite", "Cargo"…), for the menu.
    #[serde(skip)]
    pub kind: Option<String>,
    /// Found by gx rather than saved by the agent.
    #[serde(skip)]
    pub detected: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct RunFile {
    #[serde(default)]
    targets: Vec<Target>,
}

/// The first version of run.json held one command.
#[derive(Deserialize)]
struct OldRunFile {
    command: String,
    url: Option<String>,
    label: Option<String>,
}

type Reply = mpsc::Sender<Result<String, String>>;

/// A target while it runs.
struct Live {
    tab: u64,
    started: Instant,
    /// Whether its page has been opened in the browser panel.
    opened: bool,
    last_probe: Option<Instant>,
    /// A loopback HTTP(S) page Run discovered for this process.
    local_url: Option<String>,
    /// A `run_app` call waiting for the first seconds of output.
    reply: Option<Reply>,
}

#[cfg(unix)]
use crate::host::preview::Client as PreviewHandle;
#[cfg(not(unix))]
use crate::share::TunnelHandle as PreviewHandle;

fn open_preview(executable: &std::path::Path, url: &str, workspace: &std::path::Path) -> Result<PreviewHandle, String> {
    #[cfg(unix)]
    return PreviewHandle::start(executable, url, workspace);
    #[cfg(not(unix))]
    { let _ = workspace; PreviewHandle::start(executable, url) }
}

struct Sharing {
    requested: Instant,
    state: ShareState,
    tunnel: Option<PreviewHandle>,
    url: Option<String>,
}

enum ShareState {
    WaitingForServer(PathBuf),
    Connecting,
    Ready,
    Failed(String),
}

#[derive(Default)]
pub struct Runner {
    /// The workspace `targets` were read for.
    loaded_for: Option<PathBuf>,
    /// What the agent saved in .gx/run.json.
    configured: Vec<Target>,
    /// `configured` plus what gx detected, as the menu shows them.
    targets: Vec<Target>,
    scanned: Option<Instant>,
    live: HashMap<String, Live>,
    /// Public links explicitly started from the Run menu.
    sharing: HashMap<String, Sharing>,
    /// Target name, exit code and last output, when a run crashed.
    failed: Option<(String, Option<i32>, String)>,
    /// How many page errors the user has already sent to the agent.
    errors_sent: usize,
    /// Which target's page is in the browser panel.
    page_of: Option<String>,
    pub menu: bool,
}

/// How long Run waits for a server before giving up on opening its page.
const URL_WAIT: Duration = Duration::from_secs(180);
/// How long `run_app` watches the output before answering.
const REPLY_AFTER: Duration = Duration::from_secs(8);

fn config_path(workspace: &Path) -> PathBuf {
    workspace.join(".gx").join("run.json")
}

fn parse(text: &str) -> Vec<Target> {
    let targets = match serde_json::from_str::<RunFile>(text) {
        Ok(f) if !f.targets.is_empty() => f.targets,
        _ => match serde_json::from_str::<OldRunFile>(text) {
            Ok(o) => vec![Target {
                name: o.label.unwrap_or_else(|| "App".into()),
                command: o.command,
                url: o.url,
                kind: None,
                detected: false,
            }],
            Err(_) => Vec::new(),
        },
    };
    targets.into_iter().filter(|t| !t.command.trim().is_empty() && !t.name.trim().is_empty()).collect()
}

fn load(workspace: &Path) -> Vec<Target> {
    std::fs::read_to_string(config_path(workspace)).map(|t| parse(&t)).unwrap_or_default()
}

fn save(workspace: &Path, targets: &[Target]) -> Result<(), String> {
    let path = config_path(workspace);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(&RunFile { targets: targets.to_vec() }).unwrap_or_default();
    std::fs::write(&path, text + "\n").map_err(|e| format!("Couldn't write {}: {e}", path.display()))
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn same_command(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

/// Saved targets, then detected ones that don't repeat a saved one.
fn merge(configured: &[Target], detected: Vec<Target>) -> Vec<Target> {
    let mut all = configured.to_vec();
    for d in detected {
        if !all.iter().any(|t| same_name(&t.name, &d.name) || same_command(&t.command, &d.command)) {
            all.push(d);
        }
    }
    all
}

/// How often the project is looked at again for new things to run.
const RESCAN: Duration = Duration::from_secs(4);

/// The first local web address a dev server printed, if any.
fn find_url(output: &str) -> Option<String> {
    const HOSTS: [&str; 4] = ["http://localhost:", "http://127.0.0.1:", "http://0.0.0.0:", "http://[::1]:"];
    let mut best: Option<(usize, &str)> = None;
    for h in HOSTS {
        if let Some(i) = output.find(h) {
            if best.is_none_or(|(b, _)| i < b) {
                best = Some((i, h));
            }
        }
    }
    let (i, prefix) = best?;
    let suffix: String = output[i + prefix.len()..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ')' | ']' | '>' | ','))
        .collect();
    let url = format!("{prefix}{}", suffix.trim_end_matches(['.', ';']));
    let url = url.replacen("http://0.0.0.0:", "http://127.0.0.1:", 1);
    // Needs at least a digit of port.
    suffix.starts_with(|c: char| c.is_ascii_digit()).then_some(url)
}

/// Whether something accepts connections at the URL's host and port.
fn answers(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else { return false };
    let Some(port) = url.port_or_known_default() else { return !is_loopback_url(url.as_str()) };
    let ipv4 = SocketAddr::from(([127, 0, 0, 1], port));
    let ipv6 = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port));
    let addrs: &[_] = match url.host_str() {
        Some("localhost") => &[ipv4, ipv6],
        Some("127.0.0.1" | "0.0.0.0") => &[ipv4],
        Some("[::1]") => &[ipv6],
        _ => return true,
    };
    addrs.iter().any(|a| TcpStream::connect_timeout(a, Duration::from_millis(40)).is_ok())
}

fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else { return false };
    matches!(parsed.scheme(), "http" | "https")
        && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]"))
}

fn may_share(target: &Target, live: Option<&Live>, sharing: Option<&Sharing>) -> bool {
    if sharing.is_some() || live.is_some_and(|live| live.local_url.is_some())
        || target.url.as_deref().is_some_and(is_loopback_url)
    {
        return true;
    }
    matches!(target.kind.as_deref(), Some(
        "Vite" | "Next.js" | "Nuxt" | "Remix" | "SvelteKit" | "Astro" | "Angular" | "Gatsby"
        | "Create React App" | "Express" | "Fastify" | "Hono" | "Koa" | "Django" | "FastAPI"
        | "Flask" | "Gradio" | "Streamlit" | "Phoenix" | "Rails" | "Static site" | "Rust server"
        | "Deno" | "Node" | "NestJS" | "Go" | "Python" | "Docker Compose"
    ))
}

impl Gx {
    fn is_live(&self, name: &str) -> bool {
        self.run.live.contains_key(name)
    }

    /// Start a target, or restart it if it's running.
    fn start_target(&mut self, name: &str) -> Result<u64, String> {
        self.reload_run_config();
        let Some(t) = self.run.targets.iter().find(|t| same_name(&t.name, name)).cloned() else {
            let known: Vec<&str> = self.run.targets.iter().map(|t| t.name.as_str()).collect();
            return Err(if known.is_empty() {
                "This project has nothing to run yet. Call run_configure first.".into()
            } else {
                format!("No run target named \"{name}\". This project has: {}.", known.join(", "))
            });
        };
        self.stop_target(&t.name);
        let tab = self.spawn_command_tab(&t.command)?;
        self.run.live.insert(t.name.clone(), Live { tab, started: Instant::now(), opened: false, last_probe: None, local_url: None, reply: None });
        if self.run.failed.as_ref().is_some_and(|(n, ..)| *n == t.name) {
            self.run.failed = None;
        }
        Ok(tab)
    }

    fn stop_target(&mut self, name: &str) {
        self.stop_sharing(name);
        if let Some(live) = self.run.live.remove(name) {
            self.interrupt_tab(live.tab);
            if let Some(reply) = live.reply {
                let _ = reply.send(Err("It was stopped before it reported.".into()));
            }
        }
    }

    fn start_all(&mut self) {
        let names: Vec<String> = self.run.targets.iter().map(|t| t.name.clone()).collect();
        for n in names {
            if let Err(e) = self.start_target(&n) {
                self.show_flash(e);
            }
        }
    }

    fn stop_all(&mut self) {
        let names: Vec<String> = self.run.live.keys().cloned().collect();
        for n in names {
            self.stop_target(&n);
        }
        self.run.sharing.clear();
    }

    fn reload_run_config(&mut self) {
        self.run.configured = load(&self.workspace);
        self.run.targets = merge(&self.run.configured, detect::detect(&self.workspace));
        self.run.loaded_for = Some(self.workspace.clone());
        self.run.scanned = Some(Instant::now());
    }

    /// Called every frame from `tick`.
    pub fn tick_run(&mut self, cx: &mut Context<Self>) {
        if self.remote_host.is_some() {
            return;
        }
        if self.run.loaded_for.as_deref() != Some(self.workspace.as_path()) {
            // A different project: forget the last one's runs.
            self.stop_all();
            self.run.failed = None;
            self.run.menu = false;
            self.reload_run_config();
        } else if self.window_active && self.run.scanned.is_none_or(|t| t.elapsed() >= RESCAN) {
            // Pick up a project added since (say a new Vite app in site/).
            self.reload_run_config();
        }
        let names: Vec<String> = self.run.live.keys().cloned().collect();
        for name in names {
            self.tick_target(&name);
        }
        self.tick_sharing(cx);
    }

    /// How soon `tick_run` has something to do: probing a starting server
    /// for its page, or looking for new projects while the window is in front.
    pub fn run_next_poll(&self) -> Duration {
        if self.remote_host.is_some() {
            return Duration::MAX;
        }
        if !self.run.live.is_empty() {
            return Duration::from_millis(400);
        }
        match (self.window_active, self.run.scanned) {
            (true, Some(t)) => RESCAN.saturating_sub(t.elapsed()),
            (true, None) => Duration::ZERO,
            _ => Duration::MAX,
        }
    }

    fn tick_target(&mut self, name: &str) {
        let Some(tab) = self.run.live.get(name).map(|l| l.tab) else { return };
        let Some((exited, code, output)) = self.command_tab_state(tab, 80) else {
            // The user closed the tab.
            self.stop_target(name);
            return;
        };
        if exited {
            let live = self.run.live.remove(name).unwrap();
            self.stop_sharing(name);
            // 130 is Ctrl-C: stopped on purpose, not a crash.
            if code != Some(0) && code != Some(130) {
                self.run.failed = Some((name.to_string(), code, output.clone()));
            }
            if let Some(reply) = live.reply {
                let code = code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
                let _ = reply.send(Ok(format!("{name} exited with code {code} (tab {tab}).\n\n{output}")));
            }
            return;
        }
        let url = self.run.targets.iter().find(|t| t.name == name).and_then(|t| t.url.clone());
        let live = self.run.live.get_mut(name).unwrap();
        let elapsed = live.started.elapsed();
        let mut open = None;
        if !live.opened && (elapsed < URL_WAIT || self.run.sharing.contains_key(name)) {
            let due = live.last_probe.is_none_or(|t| t.elapsed() >= Duration::from_millis(400));
            if let Some(url) = url.or_else(|| find_url(&output)).filter(|_| due) {
                live.last_probe = Some(Instant::now());
                if answers(&url) {
                    if is_loopback_url(&url) {
                        live.local_url = Some(url.clone());
                    }
                    live.opened = true;
                    open = Some(url);
                }
            }
        }
        let opened = live.opened;
        let reply = if live.reply.is_some() && (elapsed >= REPLY_AFTER || opened) { live.reply.take() } else { None };
        if let Some(url) = open {
            self.open_browser(Some(&url));
            self.run.page_of = Some(name.to_string());
            self.run.errors_sent = 0;
            self.browser.tab.page_errors.clear();
        }
        if let Some(reply) = reply {
            let page = if opened { format!(" Its page is open in the browser panel at {}.", self.browser.tab.url) } else { String::new() };
            let _ = reply.send(Ok(format!("{name} is running in terminal tab {tab}.{page} Output so far:\n\n{output}")));
        }
    }

    /// Errors the user can hand to the agent: a crash, or the page's errors.
    fn run_errors(&self) -> Option<(String, String)> {
        if let Some((name, code, output)) = &self.run.failed {
            let cmd = self.run.targets.iter().find(|t| t.name == *name).map(|t| t.command.as_str()).unwrap_or_default();
            let code = code.map(|c| format!(" with exit code {c}")).unwrap_or_default();
            return Some((
                format!("Fix the crash when running {name}"),
                format!(
                    "I ran \"{name}\" with `{cmd}` and it stopped{code}. The last output:\n\n```\n{}\n```\n\n\
                     Find the cause and fix it, then start it again with run_app (name \"{name}\") to check it works.",
                    output.trim()
                ),
            ));
        }
        let page_of = self.run.page_of.as_ref().filter(|n| self.is_live(n))?;
        let new = self.browser.tab.page_errors.len().saturating_sub(self.run.errors_sent);
        if new > 0 {
            let errors = self.browser.tab.page_errors[self.run.errors_sent..].join("\n\n");
            return Some((
                format!("Fix the errors on {page_of}'s page"),
                format!(
                    "The page of \"{page_of}\" ({}) reported these errors in the browser:\n\n```\n{}\n```\n\n\
                     Find the cause and fix them, then reload the page with the browser tools to check.",
                    self.browser.tab.url,
                    errors.trim()
                ),
            ));
        }
        None
    }

    fn can_prompt(&self) -> bool {
        matches!(self.conv.status, Status::Ready) && self.conv.session_id.is_some() && !self.busy()
    }

    fn fix_run_errors(&mut self, cx: &mut Context<Self>) {
        let Some((shown, prompt)) = self.run_errors() else { return };
        if !self.can_prompt() {
            self.show_flash(self.wait_message());
            return;
        }
        self.run.failed = None;
        self.run.errors_sent = self.browser.tab.page_errors.len();
        self.send(shown, prompt, Vec::new(), cx);
    }

    /// Ask the agent to work out what this project can run.
    fn set_up_run(&mut self, cx: &mut Context<Self>) {
        if !self.can_prompt() {
            self.show_flash(self.wait_message());
            return;
        }
        self.run.menu = false;
        self.send(
            "Set up the Run button for this project".into(),
            "Make this project runnable with one click from Vibe's Run button. Work out everything in it \
             that can be run (a web dev server, a desktop or mobile app, an API, a CLI…) by reading its \
             README, package.json, Cargo.toml, Makefile, Xcode project and so on, and add anything missing \
             that they need to start. Call run_configure once per target with a short name, the single \
             command that gets it running from a fresh checkout, and its local URL if it serves one; remove \
             any listed target that no longer works. Then call run_app for each and check it actually works."
                .into(),
            Vec::new(),
            cx,
        );
    }

    /// Start a public preview for a local HTTP target, starting the target if
    /// needed. The route is opt-in because anyone with its URL can reach it.
    fn start_sharing(&mut self, name: &str) {
        self.reload_run_config();
        if !self.run.targets.iter().any(|target| same_name(&target.name, name)) {
            self.show_flash(format!("No Run target named \"{name}\"."));
            return;
        }
        let Some(cloudflared) = crate::platform::executable("cloudflared") else {
            self.show_flash(if cfg!(target_os = "macos") {
                "Install cloudflared with brew install cloudflared, then retry Share."
            } else {
                "Install cloudflared and add it to PATH, then retry Share."
            });
            return;
        };
        if !self.is_live(name) {
            if let Err(error) = self.start_target(name) {
                self.show_flash(error);
                return;
            }
        }
        self.run.sharing.insert(name.to_string(), Sharing {
            requested: Instant::now(),
            state: ShareState::WaitingForServer(cloudflared),
            tunnel: None,
            url: None,
        });
    }

    fn stop_sharing(&mut self, name: &str) -> bool {
        self.run.sharing.remove(name).is_some()
    }

    fn copy_share_link(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(url) = self.run.sharing.get(name).and_then(|share| share.url.clone()) else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.show_flash("Preview link copied".to_string());
    }

    fn activate_share_action(&mut self, name: &str, cx: &mut Context<Self>) {
        match self.run.sharing.get(name).map(|share| &share.state) {
            Some(ShareState::Ready) => self.copy_share_link(name, cx),
            Some(ShareState::WaitingForServer(_) | ShareState::Connecting) => { self.stop_sharing(name); }
            Some(ShareState::Failed(_)) | None => self.start_sharing(name),
        }
    }

    /// Resolve requested shares once Run has found a responding loopback
    /// server, then keep their tunnel workers' events reflected in the menu.
    fn tick_sharing(&mut self, cx: &mut Context<Self>) {
        for (name, share) in &mut self.run.sharing {
            if let ShareState::WaitingForServer(cloudflared) = &share.state {
                if let Some(url) = self.run.live.get(name).and_then(|live| live.local_url.as_deref()) {
                    share.state = match open_preview(cloudflared, url, &self.workspace) {
                        Ok(tunnel) => {
                            share.tunnel = Some(tunnel);
                            ShareState::Connecting
                        }
                        Err(error) => ShareState::Failed(error),
                    };
                    cx.notify();
                } else if share.requested.elapsed() >= URL_WAIT {
                    share.state = ShareState::Failed("Couldn't find a responding local HTTP server. Set a local URL in the Run target and try again.".into());
                    cx.notify();
                }
            }
            if let Some(event) = share.tunnel.as_mut().and_then(PreviewHandle::poll) {
                match event {
                    crate::share::Event::Ready(url) => {
                        share.url = Some(url);
                        share.state = ShareState::Ready;
                    }
                    crate::share::Event::Failed(error) => {
                        share.tunnel = None;
                        share.url = None;
                        share.state = ShareState::Failed(error);
                    }
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn end_previews(&mut self) {
        self.run.sharing.clear();
    }

    /// `run_configure` and `run_app` from the agent.
    pub fn handle_run_call(&mut self, call: Call) {
        let args = &call.args;
        let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let reply = match call.tool.as_str() {
            "run_configure" => {
                self.reload_run_config();
                let name = s("name").or_else(|| s("label")).unwrap_or_else(|| "App".into());
                let remove = args.get("remove").and_then(Value::as_bool).unwrap_or(false);
                let at = self.run.configured.iter().position(|t| same_name(&t.name, &name));
                let result = if remove {
                    match at {
                        Some(i) => {
                            let t = self.run.configured.remove(i);
                            self.stop_target(&t.name);
                            Ok(format!("Removed \"{}\".", t.name))
                        }
                        None if self.run.targets.iter().any(|t| same_name(&t.name, &name)) => {
                            Err(format!("\"{name}\" was detected by Vibe, not saved, so there is nothing to remove. Save a target that runs the same command to replace it."))
                        }
                        None => Err(format!("No run target named \"{name}\".")),
                    }
                } else {
                    match s("command") {
                        None => Err("command is empty".to_string()),
                        Some(command) => {
                            let t = Target { name: name.clone(), command, url: s("url"), kind: None, detected: false };
                            let msg = format!(
                                "Saved \"{}\": `{}`{}.",
                                t.name,
                                t.command,
                                t.url.as_deref().map(|u| format!(", opens {u}")).unwrap_or_default()
                            );
                            match at {
                                Some(i) => self.run.configured[i] = t,
                                None => self.run.configured.push(t),
                            }
                            Ok(msg)
                        }
                    }
                };
                result.and_then(|msg| {
                    save(&self.workspace, &self.run.configured)?;
                    self.reload_run_config();
                    let all: Vec<&str> = self.run.targets.iter().map(|t| t.name.as_str()).collect();
                    Ok(format!(
                        "{msg} The Run button now offers: {}. Call run_app to start one.",
                        if all.is_empty() { "nothing".to_string() } else { all.join(", ") }
                    ))
                })
            }
            "run_app" => {
                self.reload_run_config();
                let names: Vec<String> = match s("name") {
                    Some(n) => vec![n],
                    None => self.run.targets.iter().map(|t| t.name.clone()).collect(),
                };
                if names.is_empty() {
                    Err("This project has nothing to run yet. Call run_configure first.".into())
                } else if names.len() == 1 {
                    match self.start_target(&names[0]) {
                        Ok(_) => {
                            let key = self.run.targets.iter().find(|t| same_name(&t.name, &names[0])).map(|t| t.name.clone());
                            if let Some(live) = key.and_then(|k| self.run.live.get_mut(&k)) {
                                live.reply = Some(call.reply);
                                return;
                            }
                            Ok("Started.".into())
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    let mut out = Vec::new();
                    for n in &names {
                        out.push(match self.start_target(n) {
                            Ok(tab) => format!("{n}: started in terminal tab {tab}"),
                            Err(e) => format!("{n}: {e}"),
                        });
                    }
                    Ok(format!(
                        "{}\n\nCall terminal_read with a tab id to see each one's output, or run_app with a name to start one and wait for it.",
                        out.join("\n")
                    ))
                }
            }
            other => Err(format!("Unknown tool: {other}")),
        };
        let _ = call.reply.send(reply);
    }

    // ---------- drawing ----------

    /// The Run button (a menu of targets when there are several) and,
    /// after a crash or page error, Fix with agent.
    /// The Run shortcut: what the Run button would do.
    pub fn run_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.remote_host.is_some() {
            cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Terminal));
            return;
        }
        match self.run.targets.len() {
            0 => self.set_up_run(cx),
            1 => {
                let name = self.run.targets[0].name.clone();
                if self.run.live.is_empty() {
                    if let Err(e) = self.start_target(&name) {
                        self.show_flash(e);
                    }
                } else {
                    self.stop_target(&name);
                }
            }
            _ => self.run.menu = !self.run.menu,
        }
    }

    pub fn render_run_controls(&self, compact: bool, pane_width: f32, cx: &mut Context<Self>) -> AnyElement {
        if self.remote_host.is_some() {
            return div().into_any_element();
        }
        let mut bar = div().flex().items_center().gap_1();
        if self.run_errors().is_some() {
            bar = bar.child(
                pill("run-fix", DANGER)
                    .bg(rgba(0xc0392b14))
                    .hover(|s| s.bg(rgba(0xc0392b24)))
                    .child(if compact { "!" } else { "Fix with agent" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fix_run_errors(cx);
                        cx.notify();
                    })),
            );
        }
        let targets = &self.run.targets;
        let running = self.run.live.len();
        let button = match targets.len() {
            0 => pill("run-setup", MUTED).when(!compact, |d| d.child(play_icon(MUTED)))
                .child(if compact { "Run" } else { "Set up Run" }).on_click(cx.listener(|this, _, _, cx| {
                this.set_up_run(cx);
                cx.notify();
            })),
            1 => {
                let name = targets[0].name.clone();
                if running > 0 {
                    pill("run-stop", INK).when(!compact, |d| d.child(stop_icon())).child("Stop").on_click(cx.listener(move |this, _, _, cx| {
                        this.stop_target(&name);
                        cx.notify();
                    }))
                } else {
                    pill("run-start", INK).when(!compact, |d| d.child(play_icon(INK))).child("Run").on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = this.start_target(&name) {
                            this.show_flash(e);
                        }
                        cx.notify();
                    }))
                }
            }
            _ => {
                let mut p = pill("run-menu", INK).when(self.run.menu, |d| d.bg(rgb(HOVER_BG)));
                p = if running > 0 {
                    p.child(live_dot()).child(if compact { "Run".to_string() } else { format!("{running} running") })
                } else {
                    p.when(!compact, |d| d.child(play_icon(INK))).child("Run")
                };
                p.when(!compact, |d| d.child(crate::ui::dropdown_chevron(MUTED))).on_click(cx.listener(|this, _, _, cx| {
                    this.run.menu = !this.run.menu;
                    cx.notify();
                }))
            }
        };
        let mut holder = div().relative().flex().items_center().child(button);
        if targets.len() == 1 {
            // A single target still gets the menu, for "Update targets".
            holder = holder.child(
                pill("run-more", MUTED)
                    .px_1()
                    .when(self.run.menu, |d| d.bg(rgb(HOVER_BG)))
                    .child(crate::ui::dropdown_chevron(MUTED))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run.menu = !this.run.menu;
                        cx.notify();
                    })),
            );
        }
        if self.run.menu && !targets.is_empty() {
            holder = holder.child(self.render_run_menu(pane_width, cx));
        }
        bar.child(holder).into_any_element()
    }

    fn render_run_menu(&self, pane_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = menu_panel().w(px(370_f32.min((pane_width - 28.).max(120.)))).on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.run.menu = false;
            cx.notify();
        }));
        for (i, t) in self.run.targets.iter().enumerate() {
            let live = self.is_live(&t.name);
            let live_state = self.run.live.get(&t.name);
            let sharing = self.run.sharing.get(&t.name);
            let can_share = may_share(t, live_state, sharing);
            let place = t.url.clone().unwrap_or_else(|| t.command.clone());
            let detail = match &t.kind {
                Some(k) => format!("{k} · {place}"),
                None => place,
            };
            let mut details = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child(t.name.clone()))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(detail),
                );
            if let Some(share) = sharing {
                let status = match &share.state {
                    ShareState::WaitingForServer(_) => "Waiting for the local server…".to_string(),
                    ShareState::Connecting => "Connecting to Cloudflare…".to_string(),
                    ShareState::Ready => share.url.clone().unwrap_or_else(|| "Shared".into()),
                    ShareState::Failed(error) => format!("Share failed · {error}"),
                };
                details = details.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(if matches!(&share.state, ShareState::Ready) { 0x25834a } else { MUTED }))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(status),
                );
            }
            let target_name = t.name.clone();
            let mut row = menu_row(ElementId::NamedInteger("run-target".into(), i as u64), false)
                .flex()
                .items_center()
                .gap_2p5()
                .child(div().w(px(10.)).flex().justify_center().child(if live { live_dot().into_any_element() } else { play_icon(FAINT).into_any_element() }))
                .child(details)
                .child(div().text_size(px(11.)).text_color(rgb(if live { INK } else { MUTED })).child(if live { "Stop" } else { "Run" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.is_live(&target_name) {
                        this.stop_target(&target_name);
                    } else if let Err(e) = this.start_target(&target_name) {
                        this.show_flash(e);
                    }
                    cx.notify();
                }));
            if can_share {
                let button_label = match sharing.map(|share| &share.state) {
                    None => "Share",
                    Some(ShareState::WaitingForServer(_) | ShareState::Connecting) => "Cancel",
                    Some(ShareState::Ready) => "Copy",
                    Some(ShareState::Failed(_)) => "Retry",
                };
                let action_name = t.name.clone();
                let action = cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.activate_share_action(&action_name, cx);
                    cx.notify();
                });
                let button = div()
                    .id(ElementId::NamedInteger("run-share".into(), i as u64))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_size(px(10.5))
                    .text_color(rgb(if matches!(sharing.map(|share| &share.state), Some(ShareState::Ready)) { 0x25834a } else { INK }))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(button_label)
                    .on_click(action);
                row = row.child(button);
                if matches!(sharing.map(|share| &share.state), Some(ShareState::Ready)) {
                    let stop_name = t.name.clone();
                    row = row.child(
                        div()
                            .id(ElementId::NamedInteger("run-share-stop".into(), i as u64))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .hover(|s| s.bg(rgb(HOVER_BG)))
                            .cursor_pointer()
                            .child("End")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_sharing(&stop_name);
                                cx.notify();
                            })),
                    );
                }
            }
            panel = panel.child(row);
        }
        if !self.run.sharing.is_empty() {
            panel = panel.child(
                div()
                    .px_3()
                    .pb_2()
                    .text_size(px(10.))
                    .text_color(rgb(MUTED))
                    .child("Anyone with the link can access this preview until you end it."),
            );
        }
        let all_live = self.run.live.len() == self.run.targets.len();
        panel = panel
            .child(div().mx_2().my_1().h(px(1.)).bg(rgb(0xebebed)))
            .child(
                menu_row("run-all".into(), false)
                    .child(if all_live { "Stop all" } else { "Run all" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all_live {
                            this.stop_all();
                        } else {
                            this.start_all();
                        }
                        this.run.menu = false;
                        cx.notify();
                    })),
            )
            .child(
                menu_row("run-rescan".into(), false)
                    .text_color(rgb(MUTED))
                    .child("Update targets with agent…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_up_run(cx);
                        cx.notify();
                    })),
            );
        // The Run button sits at the bottom left, so its menu opens upward.
        div()
            .absolute()
            .bottom(px(30.))
            .left_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element()
    }
}

fn play_icon(color: u32) -> impl IntoElement {
    div().text_size(px(9.)).text_color(rgb(color)).child("▶")
}

fn stop_icon() -> impl IntoElement {
    div().size(px(7.)).rounded(px(1.5)).bg(rgb(INK))
}

fn live_dot() -> gpui::Div {
    div().size(px(6.)).rounded_full().bg(rgb(0x34c759))
}

fn pill(id: &'static str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded_md()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color))
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_dev_server_urls() {
        assert_eq!(find_url("  ➜  Local:   http://localhost:5173/\n").as_deref(), Some("http://localhost:5173/"));
        assert_eq!(find_url("Listening on http://0.0.0.0:8000.").as_deref(), Some("http://127.0.0.1:8000"));
        assert_eq!(find_url("ready - started server on http://127.0.0.1:3000, url").as_deref(), Some("http://127.0.0.1:3000"));
        assert_eq!(find_url("see http://example.com for docs"), None);
        assert_eq!(find_url("http://localhost: nothing"), None);
    }

    #[test]
    fn reads_both_config_shapes() {
        let new = parse(r#"{"targets":[{"name":"Web","command":"npm run dev","url":"http://localhost:5173"},{"name":"Mac app","command":"swift run"}]}"#);
        assert_eq!(new.len(), 2);
        assert_eq!(new[1].url, None);
        let old = parse(r#"{"command":"cargo run","label":"CLI"}"#);
        assert_eq!(old, vec![Target { name: "CLI".into(), command: "cargo run".into(), url: None, kind: None, detected: false }]);
        assert!(parse("{}").is_empty());
    }

    #[test]
    fn remote_urls_need_no_wait() {
        assert!(answers("https://example.com"));
    }
}

impl Gx {
    pub(crate) fn automation_run(&mut self, method: &str, params: &Value) -> crate::automation::Result<Value> {
        match method {
            "run_list" => {
                self.reload_run_config();
                Ok(json!({"targets": self.run.targets.iter().map(|target| json!({
                    "name": target.name, "command": target.command, "url": target.url,
                    "detected": target.detected, "tab": self.run.live.get(&target.name).map(|live| live.tab),
                    "share_url": self.run.sharing.get(&target.name).and_then(|share| share.url.as_deref())
                })).collect::<Vec<_>>()}))
            }
            "run_stop" => {
                let name = crate::automation::string(params, "name")?;
                let key = self.run.live.keys().find(|key| same_name(key, name))
                    .cloned().ok_or("No running target by that name.")?;
                self.stop_target(&key);
                Ok(json!({"stopped": key}))
            }
            _ => Err(format!("Unknown Run operation {method}")),
        }
    }
}
