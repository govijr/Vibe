//! Extension panels. An extension can declare a `panel` in
//! `~/.gx/extensions/<id>/gx-extension.json`: a command that serves a web
//! page on a port gx picks. gx starts that process when you open the panel,
//! shows its page in a dock (the right one by default) the way the browser
//! panel shows sites, and stops it when you close the panel or quit.
//!
//! The page runs in headless Chromium in a browser context of its own, so it
//! never sees the browser panel's cookies or sign-ins.

use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{
    canvas, div, img, prelude::*, AnyElement, Bounds, Context, CursorStyle, ElementId, ElementInputHandler, ImageSource, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, RenderImage, ScrollWheelEvent, SharedString,
    StyledImage, Window,
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    browser::{fit, send_mouse, send_wheel, shortcut},
    cdp::{self, Page, StartError},
    docks::Tool,
    theme::{px, rgb, rgba},
    Gx, ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED,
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
    format!(
        "(()=>{{const css={css};const put=()=>{{const root=document.documentElement;if(!root)return false;\
         let s=document.getElementById('gx-theme');if(!s){{s=document.createElement('style');s.id='gx-theme';(document.head||root).prepend(s);}}\
         if(s.textContent!==css){{s.textContent=css;window.dispatchEvent(new Event('gx-theme'));}}return true;}};\
         if(!put())document.addEventListener('readystatechange',put,{{once:true}});document.addEventListener('DOMContentLoaded',put);}})()"
    )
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
}

pub fn extensions_dir() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|d| d.join("extensions"))
}

/// The manifest in `dir`, when it declares a panel.
pub fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let mut m: Manifest = serde_json::from_str(&text).ok()?;
    m.panel.as_ref()?;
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

type Started = Result<(u64, u16, Page), String>;

pub struct Running {
    pub id: String,
    pub name: String,
    dir: PathBuf,
    spec: PanelSpec,
    key: Option<u64>,
    page: Option<Page>,
    starting: Option<mpsc::Receiver<Started>>,
    frame: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    surface: Bounds<Pixels>,
    metrics: Option<(i64, i64, f32)>,
    casting: bool,
    held: Option<MouseButton>,
    error: Option<String>,
    checked: Option<Instant>,
    /// The theme CSS the page has, and the id of the script that adds it to new documents.
    theme: Option<String>,
    theme_script: Arc<Mutex<Option<String>>>,
}

impl Running {
    fn new(id: &str, m: Manifest, dir: PathBuf) -> Running {
        Running {
            id: id.to_string(),
            name: m.name,
            dir,
            spec: m.panel.expect("read_manifest only returns panels"),
            key: None,
            page: None,
            starting: None,
            frame: None,
            retired: Vec::new(),
            surface: Bounds::default(),
            metrics: None,
            casting: false,
            held: None,
            error: None,
            checked: None,
            theme: None,
            theme_script: Arc::default(),
        }
    }

    /// Start the process and its page, the first time the panel shows.
    fn ensure(&mut self, scale: f32) {
        if self.page.is_some() || self.starting.is_some() || self.error.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.starting = Some(rx);
        let (spec, dir) = (self.spec.clone(), self.dir.clone());
        std::thread::Builder::new()
            .name("gx-ext-panel".into())
            .spawn(move || {
                let result = spawn(&spec, &dir).and_then(|(key, port)| {
                    cdp::open_page(&format!("http://127.0.0.1:{port}/"), scale)
                        .map(|page| (key, port, page))
                        .map_err(|e| {
                            stop_child(key);
                            match e {
                                StartError::NoBrowser => "Panels run on Chromium, and none was found. Open the browser panel once to download it.".into(),
                                StartError::Failed(e) => format!("Couldn't open the panel: {e}"),
                            }
                        })
                });
                // Closed before it started: don't leave the process running.
                if let Err(mpsc::SendError(Ok((key, _, _)))) = tx.send(result) {
                    stop_child(key);
                }
            })
            .ok();
    }

    /// Give the page gx's current look, when it changed.
    fn apply_theme(&mut self, css: &str) {
        let Some(page) = &self.page else { return };
        if self.theme.as_deref() == Some(css) {
            return;
        }
        self.theme = Some(css.to_string());
        let dark = css.contains("color-scheme:dark");
        page.send("Emulation.setEmulatedMedia", json!({"features": [{"name": "prefers-color-scheme", "value": if dark { "dark" } else { "light" }}]}));
        let script = theme_script(css);
        if let Some(old) = self.theme_script.lock().unwrap().take() {
            page.send("Page.removeScriptToEvaluateOnNewDocument", json!({"identifier": old}));
        }
        let slot = self.theme_script.clone();
        page.call("Page.addScriptToEvaluateOnNewDocument", json!({"source": script}), move |r| {
            if let Some(id) = r.ok().and_then(|v| v["identifier"].as_str().map(str::to_string)) {
                *slot.lock().unwrap() = Some(id);
            }
        });
        page.send("Runtime.evaluate", json!({"expression": script}));
    }

    fn stop(&mut self) {
        self.theme = None;
        *self.theme_script.lock().unwrap() = None;
        self.page = None;
        self.starting = None;
        self.frame = None;
        self.metrics = None;
        self.casting = false;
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
        if let Some(rx) = &self.starting {
            match rx.try_recv() {
                Ok(Ok((key, _, page))) => {
                    self.key = Some(key);
                    self.page = Some(page);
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
        if let Some(page) = &self.page {
            for (method, _) in page.events() {
                if method == "Inspector.detached" || method == "Inspector.targetCrashed" {
                    self.error = Some("The panel's page closed. Press Restart to open it again.".into());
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

    fn take_frame(&mut self) -> bool {
        match self.page.as_ref().and_then(Page::take_frame) {
            Some(f) => {
                if let Some(old) = self.frame.replace(f.image) {
                    self.retired.push(old);
                }
                true
            }
            None => false,
        }
    }

    fn place(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.surface = bounds;
        if let Some(page) = &self.page {
            fit(page, bounds, window.scale_factor(), &mut self.metrics, &mut self.casting);
        }
    }

    fn hide(&mut self) {
        if self.casting {
            if let Some(p) = &self.page {
                p.send("Page.stopScreencast", json!({}));
            }
            self.casting = false;
        }
    }

    fn mouse(&self, kind: &str, pos: gpui::Point<Pixels>, button: Option<MouseButton>, clicks: usize, m: &gpui::Modifiers) {
        if let Some(page) = &self.page {
            send_mouse(page, self.surface.origin, self.held, kind, pos, button, clicks, m);
        }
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

    fn current(&self) -> Option<&Running> {
        self.list.get(self.current)
    }

    fn current_mut(&mut self) -> Option<&mut Running> {
        self.list.get_mut(self.current)
    }

    pub fn showing(&self) -> bool {
        self.open && !self.list.is_empty()
    }

    pub fn take_frames(&mut self) -> bool {
        self.current_mut().is_some_and(Running::take_frame)
    }

    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        for r in &mut self.list {
            changed |= r.drain();
        }
        changed | self.take_frames()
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
        }
    }

    pub fn close_ext_panels(&mut self) {
        self.ext_panels.open = false;
        self.ext_panels.focused = false;
        self.ext_panels.hide();
    }

    pub fn ext_has_focus(&self) -> bool {
        self.palette.is_none()
            && !self.settings
            && self.ext_panels.showing()
            && self.ext_panels.focused
            && self.ext_panels.current().is_some_and(|r| r.page.is_some())
    }

    fn ext_page(&self) -> Option<&Page> {
        self.ext_panels.current().and_then(|r| r.page.as_ref())
    }

    pub fn ext_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ext_has_focus() {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        let clip = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if clip && !m.alt && !m.shift && key == "v" {
            if let (Some(text), Some(page)) = (cx.read_from_clipboard().and_then(|c| c.text()), self.ext_page()) {
                page.send("Input.insertText", json!({"text": text}));
            }
            cx.stop_propagation();
            return;
        }
        let Some(page) = self.ext_page() else { return };
        let bits = cdp::modifier_bits(&m);
        if m.platform {
            if let Some(def) = cdp::key_def(key, m.shift).filter(|d| cdp::mac_command(bits, &d.key).is_some()) {
                cdp::press(page, bits, &shortcut(def));
                cx.stop_propagation();
            }
            return;
        }
        if key.chars().count() > 1 && key != "space" {
            if let Some(def) = cdp::key_def(key, m.shift) {
                let def = if m.control || m.alt { shortcut(def) } else { def };
                cdp::press(page, bits, &def);
                cx.stop_propagation();
            }
            return;
        }
        if m.control || (m.alt && ks.key_char.is_none()) {
            if let Some(c) = key.chars().next() {
                cdp::press(page, bits, &shortcut(cdp::char_def(c, m.shift)));
                cx.stop_propagation();
            }
        }
    }

    /// Typed text for the panel's page. True if it took it.
    pub fn ext_insert_text(&mut self, text: &str) -> bool {
        if !self.ext_has_focus() {
            return false;
        }
        let Some(page) = self.ext_page() else { return false };
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => cdp::press(page, 0, &cdp::char_def(c, false)),
            (Some(_), Some(_)) => page.send("Input.insertText", json!({"text": text})),
            _ => {}
        }
        true
    }

    pub fn render_ext_panel(&mut self, width: f32, inset: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = window.scale_factor();
        let css = theme_css();
        if let Some(r) = self.ext_panels.current_mut() {
            r.ensure(scale);
            r.apply_theme(&css);
        }
        let p = &self.ext_panels;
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
        let mut tabs = div().flex_1().min_w_0().flex().items_center().gap_1().overflow_hidden();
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
        let toolbar = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(48.))
            .px_3()
            .flex_none()
            .child(self.tool_grip(Tool::Extension))
            .child(tabs)
            .child(icon("ext-reload", "icons/reload.svg").on_click(cx.listener(|this, _, _, cx| {
                if let Some(r) = this.ext_panels.current_mut() {
                    match &r.page {
                        Some(page) => page.send("Page.reload", json!({})),
                        None => r.restart(),
                    }
                }
                cx.notify();
            })))
            .child(icon("ext-stop", "icons/close.svg").on_click(cx.listener(move |this, _, _, cx| {
                this.stop_ext_panel(current);
                cx.notify();
            })));

        let Some(r) = p.current() else {
            return div().into_any_element();
        };
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, window, cx| {
                view.update(cx, |this, cx| {
                    if let Some(r) = this.ext_panels.current_mut() {
                        r.place(bounds, window);
                    }
                    if this.ext_has_focus() {
                        window.handle_input(&this.focus, ElementInputHandler::new(bounds, view.clone()), cx);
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
            .rounded_lg()
            .overflow_hidden()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x0000000f))
            .cursor(CursorStyle::Arrow)
            .child(surface);
        if let (Some(frame), None) = (&r.frame, &r.error) {
            content = content.child(img(ImageSource::Render(frame.clone())).absolute().top_0().left_0().size_full().rounded_lg().object_fit(ObjectFit::Fill));
        }
        if r.page.is_some() && r.error.is_none() {
            content = content
                .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.browser.release_focus();
                    this.bench.blur();
                    this.ext_panels.focused = true;
                    if let Some(r) = this.ext_panels.current_mut() {
                        r.held = Some(ev.button);
                        r.mouse("mousePressed", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, _| {
                    if let Some(r) = this.ext_panels.current() {
                        r.mouse("mouseMoved", ev.position, ev.pressed_button, 0, &ev.modifiers);
                    }
                }))
                .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, _| {
                    if let Some(r) = this.ext_panels.current() {
                        if let Some(page) = &r.page {
                            send_wheel(page, r.surface.origin, ev);
                        }
                    }
                }));
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                let up = move |this: &mut Gx, ev: &MouseUpEvent, _: &mut Window, _: &mut Context<Gx>| {
                    if let Some(r) = this.ext_panels.current_mut() {
                        if r.held.is_some() {
                            r.held = None;
                            r.mouse("mouseReleased", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                        }
                    }
                };
                content = content.on_mouse_up(button, cx.listener(up)).on_mouse_up_out(button, cx.listener(up));
            }
        }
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
        } else if r.frame.is_none() {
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
            .child(toolbar)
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

    /// The iOS Simulator panel, started the way gx starts it and loaded in
    /// Chromium. Needs Chromium and Xcode: `cargo test ios_panel_loads -- --ignored`.
    #[test]
    #[ignore]
    fn ios_panel_loads() {
        let dir = std::env::temp_dir().join(format!("gx-ext-ios-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), include_str!("../examples/ios-simulator/server.py")).unwrap();
        let spec = PanelSpec { command: "python3".into(), args: vec!["{dir}/server.py".into(), "--panel".into(), "{port}".into()], env: HashMap::new() };
        let (key, port) = spawn(&spec, &dir).expect("panel starts");
        let page = cdp::open_page(&format!("http://127.0.0.1:{port}/"), 2.).ok().expect("page opens");
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = String::new();
        while Instant::now() < deadline {
            let tx = tx.clone();
            page.eval("[document.title, document.getElementById('device').options.length, document.getElementById('note').textContent]", move |v| { let _ = tx.send(v); });
            seen = rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
            if seen.contains("iOS Simulator") && !seen.contains(",0,") {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        // gx's dark theme reaches the page's styles.
        crate::theme::set_dark(true);
        page.send("Emulation.setDeviceMetricsOverride", json!({"width": 420, "height": 760, "deviceScaleFactor": 2, "mobile": false}));
        page.send("Runtime.evaluate", json!({"expression": theme_script(&theme_css())}));
        std::thread::sleep(Duration::from_millis(1500));
        let (tx2, rx2) = mpsc::channel();
        page.eval("getComputedStyle(document.body).backgroundColor", move |v| { let _ = tx2.send(v); });
        let bg = rx2.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
        if let Ok(out) = std::env::var("GX_PANEL_SHOT") {
            let (tx3, rx3) = mpsc::channel();
            page.call("Page.captureScreenshot", json!({"format": "png"}), move |r| { let _ = tx3.send(r); });
            if let Ok(Ok(v)) = rx3.recv_timeout(Duration::from_secs(10)) {
                use base64::Engine;
                let png = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or_default()).unwrap_or_default();
                std::fs::write(out, png).unwrap();
            }
        }
        drop(page);
        stop_child(key);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(seen.contains("iOS Simulator") && !seen.contains(",0,"), "{seen}");
        assert!(!bg.contains("255, 255, 255"), "body stayed white: {bg}");
        eprintln!("panel page: {seen}");
    }
}
