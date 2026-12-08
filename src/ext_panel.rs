//! Extension panels. An extension can declare a `panel` in
//! `~/.gx/extensions/<id>/gx-extension.json`: a command that serves a web
//! page on a port gx picks. gx starts that process when you open the panel,
//! shows its page in a dock (the right one by default) the way the browser
//! panel shows sites, and stops it when you close the panel or quit.
//!
//! The page runs in a web view of its own (the OS's, as in the browser
//! panel) with a private, in-memory data store, so it never sees the browser
//! panel's cookies or sign-ins. The built-in Reels panel is an exception:
//! on macOS it opens Instagram and TikTok in the browser's persistent store.

use std::{
    cell::Cell,
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{canvas, div, prelude::*, AnyElement, Bounds, Context, ElementId, KeyDownEvent, Pixels, SharedString, Window};
use serde::Deserialize;
use wry::{dpi, Rect, WebView, WebViewBuilder};

use crate::{
    browser::rect_of,
    docks::Tool,
    theme::{px, rgb},
    chat::Gx,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED},
};

// ---------- theme ----------

fn css_color(c: gpui::Rgba) -> String {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("rgb({} {} {} / {:.3})", b(c.r), b(c.g), b(c.b), c.a)
}

/// gx's look as CSS custom properties, for panels to style themselves with.
/// Read on the UI thread, where the theme lives.
pub fn theme_css() -> String {
    let c = |hex: u32| css_color(rgb(hex));
    let zoom = crate::theme::zoom();
    let dark = crate::theme::is_dark();
    let a = rgb(ACCENT);
    let light_accent = 0.2126 * a.r + 0.7152 * a.g + 0.0722 * a.b > 0.6;
    let vars = [
        ("bg", c(0xffffff)),
        ("surface", c(0xf5f5f7)),
        ("hover", c(HOVER_BG)),
        ("border", c(0xebebef)),
        ("text", c(INK)),
        ("body", c(BODY)),
        ("muted", c(MUTED)),
        ("faint", c(FAINT)),
        ("accent", c(ACCENT)),
        ("on-accent", if light_accent { "#000".into() } else { "#fff".into() }),
        ("danger", c(DANGER)),
        ("font", "-apple-system, BlinkMacSystemFont, system-ui, sans-serif".into()),
        ("mono", format!("\"{}\", ui-monospace, Menlo, monospace", crate::platform::MONO_FONT)),
        ("font-size", format!("{:.1}px", 13. * zoom)),
        ("small", format!("{:.1}px", 11.5 * zoom)),
        ("radius", format!("{:.0}px", 8. * zoom)),
        ("zoom", format!("{zoom}")),
    ];
    let mut css = String::from(":root{");
    for (k, v) in vars {
        css.push_str(&format!("--gx-{k}:{v};"));
    }
    css.push_str(&format!("color-scheme:{};}}", if dark { "dark" } else { "light" }));
    // Defaults a page's own styles can build on.
    css.push_str("html,body{background:var(--gx-bg);color:var(--gx-body);font-family:var(--gx-font);font-size:var(--gx-font-size);}");
    css.push_str("::selection{background:color-mix(in srgb,var(--gx-accent) 30%,transparent);}");
    css
}

/// The script that puts `css` in the page as `<style id="gx-theme">`, now and on every load.
fn theme_script(css: &str) -> String {
    let css = serde_json::to_string(css).unwrap_or_default();
    // The latest look is kept for the page's next load, which otherwise
    // would start from the look the view was made with.
    format!(
        "(()=>{{let css={css};try{{const k='__gxTheme';if(document.readyState==='loading'&&sessionStorage.getItem(k))css=sessionStorage.getItem(k);else sessionStorage.setItem(k,css);}}catch(_){{}}const put=()=>{{const root=document.documentElement;if(!root)return false;\
         let s=document.getElementById('gx-theme');if(!s){{s=document.createElement('style');s.id='gx-theme';(document.head||root).prepend(s);}}\
         if(s.textContent!==css){{s.textContent=css;window.dispatchEvent(new Event('gx-theme'));}}return true;}};\
         if(!put())document.addEventListener('readystatechange',put,{{once:true}});document.addEventListener('DOMContentLoaded',put);}})()"
    )
}

/// Pass only Vibe's colors to the first-party Reels presentation script.
fn reels_theme_script() -> String {
    let theme = serde_json::json!({
        "background": css_color(rgb(0xffffff)),
        "text": css_color(rgb(INK)),
        "dark": crate::theme::is_dark(),
    });
    format!("window.__vibeReelsTheme={theme};window.dispatchEvent(new Event('vibe-reels-theme')); ")
}

/// The file in an extension's folder that says it has a panel.
pub const MANIFEST: &str = "gx-extension.json";

/// How long a panel's process gets to start listening.
const START_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct PanelSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Manifest {
    #[serde(default)]
    pub name: String,
    pub panel: Option<PanelSpec>,
    /// An `.svg` or `.png` in the extension's folder, for its button in the
    /// top bar. Only an extension with one can be pinned there.
    #[serde(default, rename = "icon")]
    icon_name: Option<String>,
    /// `icon_name` in full, once checked that it's there.
    #[serde(skip)]
    pub icon: Option<PathBuf>,
}

/// Prefix of an asset path that names an installed extension's SVG icon.
pub const ICON_ASSET: &str = "ext-icon:";

/// An icon file named in a manifest: a plain `.svg` or `.png` in `dir`.
fn icon_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name);
    let plain = name.components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let kind = name.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let path = dir.join(name);
    (plain && matches!(kind.as_deref(), Some("svg" | "png")) && path.is_file()).then_some(path)
}

/// The SVG of an installed extension's icon, for the asset path
/// `ext-icon:<path>`. Nothing outside the extensions folder is served.
pub fn icon_asset(path: &str) -> Option<Vec<u8>> {
    let root = extensions_dir()?.canonicalize().ok()?;
    let file = Path::new(path.strip_prefix(ICON_ASSET)?).canonicalize().ok()?;
    let svg = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    (svg && file.starts_with(&root)).then(|| std::fs::read(&file).ok()).flatten()
}

// ---------- pinning ----------

/// Extensions pinned to the top bar, in the order pinned; kept in
/// `~/.gx/pinned_extensions`, one id a line.
static PINNED: Mutex<Option<Vec<String>>> = Mutex::new(None);

pub fn pinned() -> Vec<String> {
    let mut p = PINNED.lock().unwrap_or_else(|e| e.into_inner());
    p.get_or_insert_with(|| {
        crate::app_state::load_state("pinned_extensions")
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    })
    .clone()
}

pub fn set_pinned(id: &str, on: bool) {
    let mut list = pinned();
    list.retain(|x| x != id);
    if on {
        list.push(id.to_string());
    }
    crate::app_state::save_state("pinned_extensions", &list.join("\n"));
    *PINNED.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
}

pub fn extensions_dir() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|d| d.join("extensions"))
}

/// The manifest in `dir`, when it declares a panel.
pub fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let mut m: Manifest = serde_json::from_str(&text).ok()?;
    m.panel.as_ref()?;
    m.icon = m.icon_name.as_deref().and_then(|name| icon_in(dir, name));
    if m.name.trim().is_empty() {
        m.name = dir.file_name()?.to_string_lossy().into_owned();
    }
    Some(m)
}

/// Every installed extension with a panel, by folder name (which is also
/// its name in `~/.gx/mcp.json`).
pub fn installed() -> HashMap<String, Manifest> {
    let Some(root) = extensions_dir() else { return HashMap::new() };
    let Ok(entries) = std::fs::read_dir(root) else { return HashMap::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            read_manifest(&e.path()).map(|m| (id, m))
        })
        .collect()
}

// ---------- processes ----------

/// Panel processes, so they can all be stopped when gx quits.
static CHILDREN: Mutex<Vec<(u64, Child)>> = Mutex::new(Vec::new());
static NEXT_CHILD: AtomicU64 = AtomicU64::new(1);

fn stop_child(key: u64) {
    let child = {
        let mut list = CHILDREN.lock().unwrap();
        list.iter().position(|(k, _)| *k == key).map(|i| list.remove(i).1)
    };
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Whether a panel's process has exited.
fn child_exited(key: u64) -> bool {
    let mut list = CHILDREN.lock().unwrap();
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some((_, c)) => !matches!(c.try_wait(), Ok(None)),
        None => true,
    }
}

/// Stop every panel's process; for when gx quits.
pub fn shutdown() {
    let all: Vec<_> = CHILDREN.lock().unwrap().drain(..).collect();
    for (_, mut c) in all {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| e.to_string())
}

/// The end of a panel's log, for saying why it stopped.
fn log_tail(log: &Path) -> String {
    let Ok(mut f) = std::fs::File::open(log) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(600)));
    let mut s = String::new();
    let _ = f.read_to_string(&mut s);
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(4)..].join("\n")
}

/// The command line with `{port}` and `{dir}` filled in.
fn command_args(spec: &PanelSpec, port: u16, dir: &Path) -> Vec<String> {
    let dir = dir.to_string_lossy();
    spec.args.iter().map(|a| a.replace("{port}", &port.to_string()).replace("{dir}", &dir)).collect()
}

/// Start a panel's process and wait until it listens. Blocks.
fn spawn(spec: &PanelSpec, dir: &Path) -> Result<(u64, u16), String> {
    let port = free_port()?;
    let log_path = dir.join("panel.log");
    let log = std::fs::File::create(&log_path).map_err(|e| format!("Couldn't write {}: {e}", log_path.display()))?;
    let program = crate::platform::executable(&spec.command).unwrap_or_else(|| PathBuf::from(&spec.command));
    let child = Command::new(&program)
        .args(command_args(spec, port, dir))
        .current_dir(dir)
        .env("GX_PANEL_PORT", port.to_string())
        .envs(&spec.env)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Couldn't run {}: {e}", spec.command))?;
    let key = NEXT_CHILD.fetch_add(1, Ordering::Relaxed);
    CHILDREN.lock().unwrap().push((key, child));
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let started = Instant::now();
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return Ok((key, port));
        }
        let failed = if child_exited(key) {
            Some("The panel stopped while starting")
        } else if started.elapsed() > START_TIMEOUT {
            Some("The panel didn't start listening in time")
        } else {
            None
        };
        if let Some(why) = failed {
            stop_child(key);
            let tail = log_tail(&log_path);
            return Err(if tail.is_empty() { format!("{why}.") } else { format!("{why}:\n{tail}") });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ---------- one panel ----------

type Started = Result<(u64, u16), String>;

pub struct Running {
    pub id: String,
    pub name: String,
    reels_site: usize,
    dir: PathBuf,
    spec: PanelSpec,
    key: Option<u64>,
    /// The port the process serves its page on, once it's listening.
    port: Option<u16>,
    web: Option<WebView>,
    #[cfg(windows)]
    pending: Option<crate::windows_host::Pending>,
    starting: Option<mpsc::Receiver<Started>>,
    placed: Option<Bounds<Pixels>>,
    visible: bool,
    error: Option<String>,
    checked: Option<Instant>,
    /// Last development override applied to the live Reels webview.
    reels_script: Option<String>,
    reels_script_checked: Option<Instant>,
    /// The theme CSS the page has.
    theme: Option<String>,
    /// The page took keyboard focus; set from the page, read by gx.
    clicked: Rc<Cell<bool>>,
}

fn panel_builder<'a>(builder: WebViewBuilder<'a>, port: u16, css: &str, clicked: Rc<Cell<bool>>) -> WebViewBuilder<'a> {
    builder
        .with_url(format!("http://127.0.0.1:{port}/"))
        .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
        .with_incognito(true)
        .with_accept_first_mouse(true)
        .with_focused(false)
        .with_devtools(true)
        .with_initialization_script(theme_script(css))
        .with_initialization_script(
            "addEventListener('mousedown', () => window.ipc.postMessage('focus'), true);\
             addEventListener('focusin', () => window.ipc.postMessage('focus'), true);",
        )
        .with_ipc_handler(move |req| {
            if req.body() == "focus" { clicked.set(true); }
        })
}

impl Running {
    fn new(id: &str, m: Manifest, dir: PathBuf) -> Running {
        Running {
            id: id.to_string(),
            name: m.name,
            reels_site: 0,
            dir,
            spec: m.panel.expect("read_manifest only returns panels"),
            key: None,
            port: None,
            web: None,
            #[cfg(windows)]
            pending: None,
            starting: None,
            placed: None,
            visible: false,
            error: None,
            checked: None,
            reels_script: None,
            reels_script_checked: None,
            theme: None,
            clicked: Rc::default(),
        }
    }

    /// Start the process the first time the panel shows, and the page's
    /// view once it's listening (the view needs the window).
    fn ensure(&mut self, window: &Window, css: &str, cx: &mut gpui::App) {
        if self.error.is_some() || self.web.is_some() {
            return;
        }
        // This first-party panel opens only the real sites, without a local
        // extension page or an IPC bridge to their authenticated sessions.
        if self.id == "reels" {
            #[cfg(target_os = "macos")]
            {
                let url = if self.reels_site == 0 { "https://www.instagram.com/reels/" } else { "https://www.tiktok.com/" };
                let clicked = self.clicked.clone();
                match WebViewBuilder::new()
                    .with_url(url)
                    .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
                    .with_accept_first_mouse(true)
                    .with_focused(false)
                    .with_initialization_script(&reels_theme_script())
                    .with_initialization_script(include_str!("reels.js"))
                    .with_initialization_script("addEventListener('mousedown',()=>window.ipc.postMessage('focus'),true);addEventListener('focusin',()=>window.ipc.postMessage('focus'),true);")
                    .with_ipc_handler(move |req| { if req.body() == "focus" { clicked.set(true); } })
                    .build_as_child(window)
                {
                    Ok(w) => {
                        let view = crate::native_input::view_of(&w);
                        crate::native_input::enable_dialogs(&view);
                        self.web = Some(w);
                        self.visible = true;
                        self.placed = None;
                    }
                    Err(e) => self.error = Some(format!("Couldn't open Reels: {e}")),
                }
            }
            #[cfg(not(target_os = "macos"))]
            { self.error = Some("Reels currently supports macOS. Open Instagram or TikTok in the browser panel on this platform.".into()); }
            return;
        }
        if let Some(port) = self.port {
            #[cfg(windows)]
            let built = {
                if let Some(pending) = &self.pending {
                    let Some(built) = pending.take() else { return };
                    self.pending = None;
                    built
                } else {
                    let (clicked, css) = (self.clicked.clone(), css.to_string());
                    match crate::windows_host::Pending::start(window, cx, move |parent, context| {
                        panel_builder(WebViewBuilder::new_with_web_context(context), port, &css, clicked)
                            .with_visible(false).build_as_child(parent).map_err(|e| e.to_string())
                    }) {
                        Ok(pending) => self.pending = Some(pending),
                        Err(e) => self.error = Some(format!("Couldn't open the panel: {e}")),
                    }
                    return;
                }
            };
            #[cfg(not(windows))]
            let built = {
                let _ = cx;
                panel_builder(WebViewBuilder::new(), port, css, self.clicked.clone())
                    .build_as_child(window).map_err(|e| e.to_string())
            };
            match built {
                Ok(w) => {
                    #[cfg(target_os = "macos")]
                    {
                        let view = crate::native_input::view_of(&w);
                        crate::native_input::enable_dialogs(&view);
                        crate::native_input::set_dark(&view, css.contains("color-scheme:dark"));
                    }
                    self.web = Some(w);
                    self.theme = if cfg!(windows) { None } else { Some(css.to_string()) };
                    self.visible = !cfg!(windows);
                    self.placed = None;
                }
                Err(e) => self.error = Some(format!("Couldn't open the panel: {e}")),
            }
            return;
        }
        if self.starting.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.starting = Some(rx);
        let (spec, dir) = (self.spec.clone(), self.dir.clone());
        std::thread::Builder::new()
            .name("gx-ext-panel".into())
            .spawn(move || {
                // Closed before it started: don't leave the process running.
                if let Err(mpsc::SendError(Ok((key, _)))) = tx.send(spawn(&spec, &dir)) {
                    stop_child(key);
                }
            })
            .ok();
    }

    /// Give the page gx's current look, when it changed.
    fn apply_theme(&mut self, css: &str) {
        let Some(w) = &self.web else { return };
        if self.id == "reels" {
            if self.theme.as_deref() != Some(css) {
                self.theme = Some(css.to_string());
                #[cfg(target_os = "macos")]
                crate::native_input::set_dark(&crate::native_input::view_of(w), crate::theme::is_dark());
                let _ = w.evaluate_script(&reels_theme_script());
            }
            return;
        }
        if self.theme.as_deref() == Some(css) {
            return;
        }
        self.theme = Some(css.to_string());
        #[cfg(target_os = "macos")]
        crate::native_input::set_dark(&crate::native_input::view_of(w), css.contains("color-scheme:dark"));
        let _ = w.evaluate_script(&theme_script(css));
    }

    fn stop(&mut self) {
        #[cfg(windows)]
        { self.pending = None; }
        self.theme = None;
        self.reels_script = None;
        self.reels_script_checked = None;
        if let Some(w) = self.web.take() {
            let _ = w.set_visible(false);
        }
        self.port = None;
        self.starting = None;
        self.visible = false;
        if let Some(key) = self.key.take() {
            stop_child(key);
        }
    }

    fn restart(&mut self) {
        self.stop();
        self.error = None;
    }

    /// Pick up a finished start, drop page events, and notice a process that quit.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        // Opt-in for local development only. Never load a remote script.
        if self.id == "reels" && self.reels_script_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            self.reels_script_checked = Some(Instant::now());
            if let (Some(w), Some(path)) = (&self.web, std::env::var_os("GX_REELS_SCRIPT")) {
                if let Ok(script) = std::fs::read_to_string(path) {
                    // A fresh document loses the installed script even when
                    // the file has not changed, so reapply it after reload.
                    let changed = self.reels_script.as_deref() != Some(&script);
                    let guarded = format!("if ({changed} || !window.__vibeReelsCleanup) {{\n{script}\n}}");
                    if w.evaluate_script(&guarded).is_ok() { self.reels_script = Some(script); }
                }
            }
        }
        if let Some(rx) = &self.starting {
            match rx.try_recv() {
                Ok(Ok((key, port))) => {
                    self.key = Some(key);
                    self.port = Some(port);
                    self.starting = None;
                    changed = true;
                }
                Ok(Err(e)) => {
                    self.error = Some(e);
                    self.starting = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("The panel didn't start".into());
                    self.starting = None;
                    changed = true;
                }
            }
        }
        if let Some(key) = self.key {
            if self.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                self.checked = Some(Instant::now());
                if child_exited(key) {
                    let tail = log_tail(&self.dir.join("panel.log"));
                    self.stop();
                    self.error = Some(if tail.is_empty() { "The panel stopped.".into() } else { format!("The panel stopped:\n{tail}") });
                    changed = true;
                }
            }
        }
        changed
    }

    /// Put the view where the panel's page area is, and hide it while
    /// something gx draws needs to sit on top.
    fn place(&mut self, bounds: Bounds<Pixels>, show: bool) {
        let Some(w) = &self.web else { return };
        if self.placed != Some(bounds) {
            let _ = w.set_bounds(rect_of(bounds));
            self.placed = Some(bounds);
        }
        if self.visible != show {
            let _ = w.set_visible(show);
            self.visible = show;
        }
    }

    fn hide(&mut self) {
        if let (Some(w), true) = (&self.web, self.visible) {
            let _ = w.set_visible(false);
        }
        self.visible = false;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------- the dock ----------

#[derive(Default)]
pub struct Panels {
    pub open: bool,
    pub list: Vec<Running>,
    pub current: usize,
    /// Keys go to the panel's page.
    pub focused: bool,
    /// Installed extensions with a panel, refreshed when the Extensions card opens.
    pub installed: HashMap<String, Manifest>,
}

impl Panels {
    pub fn refresh_installed(&mut self) {
        self.installed = installed();
    }

    /// Where the panel's page is, while it's on screen.
    pub fn page_bounds(&self) -> Option<Bounds<Pixels>> {
        self.current().and_then(|r| r.placed.filter(|_| r.visible && r.web.is_some()))
    }

    fn current(&self) -> Option<&Running> {
        self.list.get(self.current)
    }

    fn current_mut(&mut self) -> Option<&mut Running> {
        self.list.get_mut(self.current)
    }

    pub fn showing(&self) -> bool {
        self.open && !self.list.is_empty()
    }

    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        for r in &mut self.list {
            changed |= r.drain();
        }
        // A click in the page gives it the keyboard.
        if let Some(r) = self.list.get(self.current) {
            if r.clicked.replace(false) && !self.focused {
                self.focused = true;
                changed = true;
            }
        }
        changed
    }

    /// Give the keyboard back to gx.
    pub fn release_focus(&mut self) {
        self.focused = false;
        if let Some(w) = self.list.get(self.current).and_then(|r| r.web.as_ref()) {
            let _ = w.focus_parent();
        }
    }

    pub fn hide(&mut self) {
        for r in &mut self.list {
            r.hide();
        }
    }
}

impl Gx {
    /// Show an installed extension's panel, starting it if it isn't running.
    pub fn open_ext_panel(&mut self, id: &str) -> Result<(), String> {
        let p = &mut self.ext_panels;
        if let Some(i) = p.list.iter().position(|r| r.id == id) {
            p.current = i;
        } else {
            let dir = extensions_dir().ok_or("No home folder")?.join(id);
            let m = read_manifest(&dir).ok_or_else(|| format!("{id} has no panel"))?;
            for r in &mut p.list {
                r.hide();
            }
            p.list.push(Running::new(id, m, dir));
            p.current = p.list.len() - 1;
        }
        p.open = true;
        self.make_room(Tool::Extension);
        Ok(())
    }

    /// A top bar button for each pinned extension that's installed with an
    /// icon; it shows the extension's panel, or hides it when it's showing.
    pub fn render_pinned_extensions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        pinned()
            .into_iter()
            .filter_map(|id| {
                let icon = self.ext_panels.installed.get(&id)?.icon.clone()?;
                let on = self.workspace_pane_shown(&crate::chat::PaneKind::Extension(id.clone()), cx);
                let color = rgb(if on { INK } else { MUTED });
                let glyph = if icon.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
                    // Drawn in the top bar's colour, like gx's own icons.
                    gpui::svg().path(SharedString::from(format!("{ICON_ASSET}{}", icon.display()))).size(px(15.)).text_color(color).into_any_element()
                } else {
                    gpui::img(icon).size(px(16.)).rounded_sm().into_any_element()
                };
                Some(
                    div()
                        .id(ElementId::Name(format!("pinned-ext-{id}").into()))
                        .relative()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .when(on, |d| d.bg(rgb(HOVER_BG)))
                        .hover(|s| s.bg(rgb(HOVER_BG)))
                        .cursor_pointer()
                        .child(glyph)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(crate::shell::ShellEvent::TogglePane(crate::chat::PaneKind::Extension(id.clone())));
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Pin an installed extension to the top bar, or take it off. Only one
    /// with a panel and an icon can be pinned: the button needs both.
    pub fn toggle_pin_extension(&mut self, id: &str) {
        if pinned().iter().any(|p| p == id) {
            set_pinned(id, false);
            return;
        }
        match self.ext_panels.installed.get(id) {
            Some(m) if m.icon.is_some() => set_pinned(id, true),
            Some(_) => self.show_flash(format!("{id} has no icon. Add \"icon\": \"icon.svg\" to its {MANIFEST} to pin it")),
            None => self.show_flash(format!("{id} has no panel to pin")),
        }
    }

    /// Stop the panel showing, and close the dock when it was the last one.
    fn stop_ext_panel(&mut self, i: usize) {
        let p = &mut self.ext_panels;
        if i < p.list.len() {
            p.list.remove(i);
        }
        p.current = p.current.min(p.list.len().saturating_sub(1));
        if p.list.is_empty() {
            p.open = false;
            p.focused = false;
            self.dismiss_tool_tab(Tool::Extension);
        }
    }

    pub fn close_ext_panels(&mut self) {
        self.dismiss_tool_tab(Tool::Extension);
        self.ext_panels.open = false;
        self.ext_panels.focused = false;
        self.ext_panels.hide();
    }

    pub fn ext_has_focus(&self) -> bool {
        self.palette.is_none()
            && !self.settings
            && self.tool_visible(Tool::Extension)
            && self.ext_panels.focused
            && self.ext_panels.current().is_some_and(|r| r.web.is_some())
    }

    /// ⌘ editing keys reach gx before the page's view; hand them back.
    /// Everything else goes to the view directly.
    pub fn ext_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ext_has_focus() {
            return;
        }
        let m = ev.keystroke.modifiers;
        if !cfg!(target_os = "macos") || !m.platform || m.alt || m.control {
            return;
        }
        let command = match (ev.keystroke.key.as_str(), m.shift) {
            ("c", false) => "copy",
            ("x", false) => "cut",
            ("v", false) => "paste",
            ("a", false) => "selectAll",
            ("z", false) => "undo",
            ("z", true) => "redo",
            _ => return,
        };
        #[cfg(target_os = "macos")]
        if let Some(w) = self.ext_panels.current().and_then(|r| r.web.as_ref()) {
            crate::native_input::edit(&crate::native_input::view_of(w), command);
        }
        let _ = command;
        cx.stop_propagation();
    }

    /// Typed text goes to the page's view directly, never through gx.
    pub fn ext_insert_text(&mut self, _text: &str) -> bool {
        false
    }

    pub(crate) fn render_ext_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.ext_panels;
        let in_toolbar = self.active_tool_tab() == Some(Tool::Extension)
            && !matches!(self.pane_kind, crate::chat::PaneKind::Extension(_) | crate::chat::PaneKind::Extensions);
        let selector = in_toolbar.then(|| self.render_view_switcher(cx));
        let icon = |id: &'static str, path: &'static str| {
            div()
                .id(id)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .hover(|s| s.bg(rgb(HOVER_BG)))
                .cursor_pointer()
                .child(gpui::svg().path(path).size(px(15.)).text_color(rgb(MUTED)))
        };
        let mut tabs = div().id("extension-toolbar-tabs").flex_shrink().min_w_0().flex().items_center().gap_1().overflow_x_scroll();
        for (i, r) in p.list.iter().enumerate() {
            let on = i == p.current;
            tabs = tabs.child(
                div()
                    .id(ElementId::NamedInteger("ext-tab".into(), i as u64))
                    .flex_none()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .text_size(px(12.5))
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .hover(|s| s.text_color(rgb(INK)))
                    .cursor_pointer()
                    .child(r.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let p = &mut this.ext_panels;
                        if p.current != i {
                            p.hide();
                            p.current = i;
                        }
                        cx.notify();
                    })),
            );
        }
        let current = p.current;
        let reels_site = p.current().filter(|r| r.id == "reels").map(|r| r.reels_site);
        let mut reels_controls = div().flex().items_center().gap_1();
        if let Some(site) = reels_site {
            for (i, label) in [(0, "Instagram"), (1, "TikTok")] {
                reels_controls = reels_controls.child(
                    div().id(ElementId::NamedInteger("reels-site".into(), i as u64))
                        .px_2().py_1().rounded_md().text_size(px(11.))
                        .text_color(rgb(if site == i { INK } else { MUTED }))
                        .when(site == i, |d| d.bg(rgb(HOVER_BG)))
                        .hover(|d| d.bg(rgb(HOVER_BG))).cursor_pointer().child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(r) = this.ext_panels.current_mut() {
                                if r.reels_site != i { r.reels_site = i; r.restart(); }
                            }
                            cx.notify();
                        }))
                );
            }
            reels_controls = reels_controls.child(
                div().id("reels-import-cookies").px_2().py_1().rounded_md().text_size(px(11.))
                    .text_color(rgb(MUTED)).hover(|d| d.bg(rgb(HOVER_BG))).cursor_pointer().child("Import sign-in")
                    .on_click(cx.listener(|this, _, _, cx| { this.open_cookie_import(); cx.notify(); }))
            );
        }
        let toolbar = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(if in_toolbar { 34. } else { 48. }))
            .min_w_0()
            .when(in_toolbar, |d| d.flex_shrink())
            .when(!in_toolbar, |d| d.flex_none())
            .px_3()
            .child(self.tool_grip(Tool::Extension))
            .children(selector)
            .child(tabs)
            .child(reels_controls)
            .child(icon("ext-reload", "icons/reload.svg").on_click(cx.listener(|this, _, _, cx| {
                if let Some(r) = this.ext_panels.current_mut() {
                    match &r.web {
                        Some(w) => { let _ = w.reload(); }
                        None => r.restart(),
                    }
                }
                cx.notify();
            })))
            .child(icon("ext-stop", "icons/close.svg").on_click(cx.listener(move |this, _, _, cx| {
                this.stop_ext_panel(current);
                cx.notify();
            })));

        toolbar.into_any_element()
    }

    pub fn render_ext_panel(&mut self, width: f32, inset: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let css = theme_css();
        if let Some(r) = self.ext_panels.current_mut() {
            r.ensure(window, &css, cx);
            // The native webview is covered by Settings while the picker is
            // dragged. Update it once the drag ends instead of injecting CSS
            // for every mouse movement.
            if self.picker.drag.is_none() {
                r.apply_theme(&css);
            }
        }
        // An extension pane has no top bar to carry the toolbar, so it shows it itself.
        let own_pane = matches!(self.pane_kind, crate::chat::PaneKind::Extension(_) | crate::chat::PaneKind::Extensions);
        let toolbar = (self.active_tool_tab() != Some(Tool::Extension) || own_pane).then(|| self.render_ext_toolbar(cx));
        let p = &self.ext_panels;
        let Some(r) = p.current() else {
            return div().into_any_element();
        };
        // The page is a native view over this area; it steps aside for
        // gx's own menus and cards, and while the error note shows.
        let show = r.error.is_none() && !self.page_covered(cx);
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, _, cx| {
                view.update(cx, |this, _| {
                    if let Some(r) = this.ext_panels.current_mut() {
                        r.place(bounds, show);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let mut content = div()
            .id("ext-page")
            .relative()
            .flex_1()
            .min_h_0()
            .mx_3()
            .mb_3()
            .overflow_hidden()
            .bg(rgb(0xffffff))
            .child(surface);
        if let Some(e) = &r.error {
            content = content.child(
                div()
                    .absolute()
                    .top(px(20.))
                    .left(px(20.))
                    .right(px(20.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(rgb(BODY))
                    .child(div().whitespace_normal().child(SharedString::from(e.clone())))
                    .child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(format!("Log: {}", r.dir.join("panel.log").display())))
                    .child(
                        div()
                            .id("ext-restart")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(ACCENT))
                            .text_color(rgb(0xffffff))
                            .cursor_pointer()
                            .child("Restart")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(r) = this.ext_panels.current_mut() {
                                    r.restart();
                                }
                                cx.notify();
                            })),
                    ),
            );
        } else if r.web.is_none() {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).text_size(px(12.5)).text_color(rgb(FAINT)).child(format!("Starting {}…", r.name)));
        }
        div()
            .id("ext-panel")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .when(inset, |d| d.pt(px(38.)))
            .children(toolbar)
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_needs_a_panel() {
        let dir = std::env::temp_dir().join(format!("gx-ext-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_manifest(&dir).is_none());
        std::fs::write(dir.join(MANIFEST), r#"{"name": "Thing"}"#).unwrap();
        assert!(read_manifest(&dir).is_none());
        std::fs::write(dir.join(MANIFEST), r#"{"panel": {"command": "python3", "args": ["{dir}/s.py", "{port}"]}}"#).unwrap();
        let m = read_manifest(&dir).unwrap();
        assert_eq!(m.name, dir.file_name().unwrap().to_string_lossy());
        let args = command_args(m.panel.as_ref().unwrap(), 4242, Path::new("/x/y"));
        assert_eq!(args, ["/x/y/s.py", "4242"]);
        assert!(m.icon.is_none());
        // An icon counts only when it's an SVG or PNG that's there, in the folder.
        let with_icon = |icon: &str| {
            std::fs::write(dir.join(MANIFEST), format!(r#"{{"panel": {{"command": "x"}}, "icon": "{icon}"}}"#)).unwrap();
            read_manifest(&dir).unwrap().icon
        };
        assert!(with_icon("icon.svg").is_none());
        std::fs::write(dir.join("icon.svg"), "<svg/>").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        assert_eq!(with_icon("icon.svg"), Some(dir.join("icon.svg")));
        assert!(with_icon("notes.txt").is_none());
        assert!(with_icon("../icon.svg").is_none());
        assert!(with_icon("/etc/icon.svg").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spawn_waits_for_the_port_and_reports_failures() {
        let dir = std::env::temp_dir().join(format!("gx-ext-spawn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A bare listener: http.server resolves the host name (getfqdn) between
        // bind and listen, which can stall past the start timeout on CI runners.
        let listen = "import socket, sys, time\ns = socket.socket()\ns.bind(('127.0.0.1', int(sys.argv[1])))\ns.listen()\ntime.sleep(120)";
        let ok = PanelSpec { command: "python3".into(), args: vec!["-c".into(), listen.into(), "{port}".into()], env: HashMap::new() };
        let (key, port) = spawn(&ok, &dir).expect("the listener starts");
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        stop_child(key);
        assert!(child_exited(key));
        let bad = PanelSpec { command: "python3".into(), args: vec!["-c".into(), "import sys; print('boom', file=sys.stderr); sys.exit(1)".into()], env: HashMap::new() };
        let err = spawn(&bad, &dir).unwrap_err();
        assert!(err.contains("stopped while starting") && err.contains("boom"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
