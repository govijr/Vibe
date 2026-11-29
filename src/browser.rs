//! The browser side panel: a page in headless Chromium (see `cdp`), drawn
//! from the frames it streams, with gx's clicks, keys and scrolling passed
//! through to it. The same on macOS, Linux and Windows.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{
    canvas, div, img, prelude::*, relative, AnyElement, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, ImageSource, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, RenderImage, ScrollWheelEvent, StyledImage,
    Window,
};
use serde_json::{json, Value};

use crate::{
    browser_mcp::{self, Call},
    cdp::{self, Page, StartError},
    editor::{Editor, PromptElement},
    theme::{px, rgb, rgba},
    Gx, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED,
};

/// What the page reported, in the terms the panel cares about.
enum Event {
    Loading(String),
    Started,
    Navigated(String, bool),
    Loaded,
    Title(String),
    DialogChanged,
    /// An uncaught error, rejected promise or console.error on the page.
    PageError(String),
    Closed,
}

#[derive(Default)]
pub struct Tab {
    page: Option<Page>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    frame: Option<Arc<RenderImage>>,
    metrics: Option<(i64, i64, f32)>,
    casting: bool,
    pub page_errors: Vec<String>,
    /// Console messages, uncaught errors and browser warnings, newest last.
    console: VecDeque<LogLine>,
    /// Requests the page made, newest last.
    network: VecDeque<Request>,
    /// Numbers console lines and requests in arrival order, so a tool can
    /// ask for what's new since some moment.
    next_seq: u64,
    /// The newest line or request browser_console / browser_network returned.
    console_read: u64,
    network_read: u64,
    main_frame: String,
    loader: String,
    navigation_epoch: u64,
    dialog: Option<Dialog>,
    closed: bool,
}

/// The most console lines and requests a tab keeps.
const LOG_KEEP: usize = 300;

struct LogLine {
    seq: u64,
    /// error, warning, info, log or debug.
    level: &'static str,
    text: String,
    /// Where it came from: console, exception, network, security…
    source: String,
}

struct Request {
    seq: u64,
    id: String,
    method: String,
    url: String,
    kind: String,
    status: Option<i64>,
    mime: String,
    /// Why it failed, for requests that never got a response.
    error: Option<String>,
    started: f64,
    ended: Option<f64>,
    bytes: Option<f64>,
}

impl Request {
    fn failed(&self) -> bool {
        self.error.is_some() || self.status.is_some_and(|s| s >= 400)
    }

    fn line(&self) -> String {
        let outcome = match (&self.error, self.status) {
            (Some(e), _) => format!("FAILED {e}"),
            (None, Some(s)) => s.to_string(),
            (None, None) => "pending".into(),
        };
        let mut line = format!("#{} {} {} → {}", self.seq, self.method, cut(&self.url, 160), outcome);
        if !self.kind.is_empty() {
            line.push_str(&format!(" [{}]", self.kind));
        }
        if let Some(end) = self.ended {
            line.push_str(&format!(" {:.0} ms", (end - self.started) * 1000.0));
        }
        if let Some(b) = self.bytes.filter(|b| *b > 0.0) {
            line.push_str(&format!(" {}", human_bytes(b)));
        }
        line
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

fn human_bytes(b: f64) -> String {
    if b < 1024.0 { format!("{b:.0} B") } else if b < 1024.0 * 1024.0 { format!("{:.1} KB", b / 1024.0) } else { format!("{:.1} MB", b / 1024.0 / 1024.0) }
}

fn push_log(tab: &mut Tab, level: &'static str, source: &str, text: String) {
    tab.next_seq += 1;
    tab.console.push_back(LogLine { seq: tab.next_seq, level, text, source: source.to_string() });
    while tab.console.len() > LOG_KEEP {
        tab.console.pop_front();
    }
}

/// Record console, log and network events for the agent's tools.
fn record(tab: &mut Tab, method: &str, p: &Value) {
    match method {
        "Runtime.consoleAPICalled" => {
            let level = match p["type"].as_str().unwrap_or_default() {
                "error" | "assert" => "error",
                "warning" => "warning",
                "debug" => "debug",
                "info" => "info",
                _ => "log",
            };
            let text: Vec<String> = p["args"].as_array().map(|a| a.iter().map(remote_text).collect()).unwrap_or_default();
            push_log(tab, level, "console", cut(&text.join(" "), 2000));
        }
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("Uncaught error");
            push_log(tab, "error", "exception", cut(text, 2000));
        }
        "Log.entryAdded" => {
            let e = &p["entry"];
            let level = match e["level"].as_str().unwrap_or_default() {
                "error" => "error",
                "warning" => "warning",
                "verbose" => "debug",
                _ => "info",
            };
            let mut text = e["text"].as_str().unwrap_or_default().to_string();
            if let Some(url) = e["url"].as_str().filter(|u| !u.is_empty() && !text.contains(*u)) {
                text = format!("{text} ({url})");
            }
            push_log(tab, level, e["source"].as_str().unwrap_or("browser"), cut(&text, 2000));
        }
        "Network.requestWillBeSent" => {
            let id = p["requestId"].as_str().unwrap_or_default().to_string();
            let r = &p["request"];
            let url = r["url"].as_str().unwrap_or_default();
            if url.starts_with("data:") {
                return;
            }
            tab.next_seq += 1;
            // A redirect reuses the request id; the old hop is kept as its own line.
            if let Some(prev) = tab.network.iter_mut().rev().find(|q| q.id == id && q.status.is_none()) {
                prev.status = p["redirectResponse"]["status"].as_i64();
                prev.ended = p["timestamp"].as_f64();
                prev.id.clear();
            }
            tab.network.push_back(Request {
                seq: tab.next_seq,
                id,
                method: r["method"].as_str().unwrap_or("GET").to_string(),
                url: url.to_string(),
                kind: p["type"].as_str().unwrap_or_default().to_string(),
                status: None,
                mime: String::new(),
                error: None,
                started: p["timestamp"].as_f64().unwrap_or_default(),
                ended: None,
                bytes: None,
            });
            while tab.network.len() > LOG_KEEP {
                tab.network.pop_front();
            }
        }
        "Network.responseReceived" | "Network.loadingFinished" | "Network.loadingFailed" => {
            let id = p["requestId"].as_str().unwrap_or_default();
            let Some(q) = tab.network.iter_mut().rev().find(|q| q.id == id) else { return };
            match method {
                "Network.responseReceived" => {
                    q.status = p["response"]["status"].as_i64();
                    q.mime = p["response"]["mimeType"].as_str().unwrap_or_default().to_string();
                }
                "Network.loadingFinished" => {
                    q.ended = p["timestamp"].as_f64();
                    q.bytes = p["encodedDataLength"].as_f64();
                }
                _ => {
                    q.ended = p["timestamp"].as_f64();
                    let why = p["errorText"].as_str().unwrap_or("failed");
                    q.error = Some(if p["canceled"].as_bool() == Some(true) { format!("{why} (canceled)") } else { why.to_string() });
                }
            }
        }
        _ => {}
    }
}

struct Dialog {
    kind: String,
    message: String,
    prompt: Editor,
}

#[derive(Default)]
pub struct Browser {
    pub tab: Tab,
    tabs: Vec<Tab>,
    popups: Vec<mpsc::Receiver<Result<Page, StartError>>>,
    active_call: Option<ActiveCall>,
    navigation: Option<Navigation>,
    navigation_answers: Arc<Mutex<Vec<(u64, Result<Value, String>)>>>,
    next_navigation: u64,
    pub open: bool,
    pub agent_paused: bool,
    /// The page being opened in Chromium (which may be starting too).
    starting: Option<mpsc::Receiver<Result<Page, StartError>>>,
    /// Chromium being downloaded, when the machine has none.
    downloading: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    /// A one-line status note over the page.
    notice: Option<String>,
    /// The display's scale, for starting Chromium.
    scale: f32,
    /// The last start failed; wait for the user (reload, download) before trying again.
    failed: bool,
    /// No Chromium-based browser was found.
    no_browser: bool,
    pub address: Editor,
    pub editing_address: bool,
    error: Option<String>,
    /// Replaced pictures whose GPU textures are freed on the next paint.
    retired: Vec<Arc<RenderImage>>,
    /// Where the page is drawn, in window pixels, and the size and scale
    /// the page was last told.
    surface: Bounds<Pixels>,
    /// The CSS cursor under the mouse, sampled from the page now and then.
    hover_cursor: Arc<Mutex<String>>,
    last_hover: Option<Instant>,
    /// A mouse button held on the page, for drags.
    held: Option<MouseButton>,
    /// Text the page copied, for gx to put on the clipboard.
    copied: Arc<Mutex<Option<String>>>,
    /// Whether keys should go to the page rather than gx.
    pub page_focused: bool,
    /// Agent tool calls waiting for the page to exist.
    queued: Vec<Call>,
    /// Clicks, submits and key presses that are done; they wait a moment for
    /// any page load they set off, so the agent's next read sees the new page.
    settling: Vec<Settling>,
    /// The next unused browser_find ref. Pages count on from here, so a ref
    /// from an earlier page never names an element on this one.
    next_ref: Arc<AtomicU64>,
    /// Clicks, typing and key presses under way; see `Job`.
    jobs: Vec<Job>,
    next_job: u64,
    /// Page script answers for jobs, by job id; filled from CDP's callbacks.
    answers: Arc<Mutex<Vec<(u64, String)>>>,
    /// The right-click menu, when one is showing.
    menu: Option<Menu>,
    /// What a right-click found under the mouse, once the page answers.
    pending_menu: Arc<Mutex<Option<Menu>>>,
    /// An image the menu copied, for gx to put on the clipboard.
    copied_image: Arc<Mutex<Option<gpui::Image>>>,
    devtools: Devtools,
    /// Keys go to DevTools rather than the page (it was clicked last).
    keys_to_devtools: bool,
}

/// Chromium's DevTools, docked under the page: another page in the same
/// Chromium, attached to this one, streamed and driven like it.
#[derive(Default)]
struct Devtools {
    open: bool,
    starting: Option<mpsc::Receiver<Result<Page, StartError>>>,
    page: Option<Page>,
    error: Option<String>,
    frame: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    surface: Bounds<Pixels>,
    metrics: Option<(i64, i64, f32)>,
    casting: bool,
    held: Option<MouseButton>,
    /// The element to select in Elements (a backend node id), once DevTools is up.
    reveal: Arc<Mutex<Option<i64>>>,
    revealing: Arc<AtomicBool>,
    reveal_tries: u8,
    next_reveal: Option<Instant>,
}

/// What was under the mouse at a right-click.
#[derive(Clone, Default)]
struct Menu {
    /// Where the click was, in window pixels.
    at: gpui::Point<Pixels>,
    link: String,
    image: String,
    /// The image's box in the viewport (CSS pixels), for copying what's on screen.
    image_rect: Option<[f64; 4]>,
    editable: bool,
    selection: String,
}

#[derive(Clone)]
enum MenuAct {
    Open(String),
    OpenOutside(String),
    CopyText(String),
    CopyImage(String, Option<[f64; 4]>),
    Cut,
    Paste,
    SelectAll,
    Search(String),
    Back,
    Forward,
    Reload,
    Inspect,
}

/// Remembers each contextmenu event, so gx can tell whether the page showed
/// its own menu (and cancelled the browser's).
const CONTEXT_HOOK: &str = "if (!window.__gxContextHook) { window.__gxContextHook = true;\
    addEventListener('contextmenu', e => { window.__gxContextEvent = e; }, true); }";

/// What's under a right-click at (x, y): null when the page handles the
/// click itself. Leaves the element in `__gxContextElement` for Inspect.
fn menu_script(x: f64, y: f64) -> String {
    format!(
        "(() => {{ const ev = window.__gxContextEvent; window.__gxContextEvent = null;\
           if (ev && ev.defaultPrevented) return null;\
           const el = ev && ev.target && ev.target.nodeType === 1 ? ev.target : document.elementFromPoint({x}, {y});\
           window.__gxContextElement = el;\
           if (!el) return {{}};\
           const a = el.closest('a[href]');\
           let img = el.closest('img'); if (!img) {{ const pic = el.closest('picture'); if (pic) img = pic.querySelector('img'); }}\
           const ed = el.isContentEditable || el.tagName === 'TEXTAREA' ||\
             (el.tagName === 'INPUT' && !/^(button|submit|reset|checkbox|radio|file|image|range|color|hidden)$/i.test(el.type));\
           const f = document.activeElement; let sel = '';\
           try {{ sel = f && (f.tagName === 'INPUT' || f.tagName === 'TEXTAREA') && f.selectionStart != null ? f.value.slice(f.selectionStart, f.selectionEnd) : String(getSelection()); }} catch (_) {{}}\
           const r = img && img.getBoundingClientRect();\
           return {{ link: a ? a.href : '', image: img ? (img.currentSrc || img.src) : '', rect: r ? [r.x, r.y, r.width, r.height] : null, editable: ed, selection: sel.slice(0, 5000) }}; }})()"
    )
}

/// Selects the right-clicked element in DevTools' Elements panel, from
/// inside the DevTools frontend. Fails until the frontend has connected.
fn reveal_script(node: i64) -> String {
    format!(
        "(async () => {{ const SDK = await import('devtools://devtools/bundled/core/sdk/sdk.js');\
           const Common = await import('devtools://devtools/bundled/core/common/common.js');\
           const t = SDK.TargetManager.TargetManager.instance().primaryPageTarget(); if (!t) throw new Error('not connected');\
           const m = await t.model(SDK.DOMModel.DOMModel).pushNodesByBackendIdsToFrontend(new Set([{node}]));\
           const n = m && m.get({node}); if (!n) throw new Error('no node'); await Common.Revealer.reveal(n); return 'ok'; }})()"
    )
}

/// An image's bytes as something the clipboard can carry, if it's a format other apps paste.
fn clipboard_image(bytes: Vec<u8>) -> Option<gpui::Image> {
    let format = if bytes.starts_with(b"\x89PNG") {
        gpui::ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        gpui::ImageFormat::Jpeg
    } else if bytes.starts_with(b"GIF8") {
        gpui::ImageFormat::Gif
    } else {
        return None;
    };
    Some(gpui::Image::from_bytes(format, bytes))
}

fn base64_bytes(b64: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()
}

/// Make a CDP mouse event for a page drawn at `origin`.
pub(crate) fn mouse_event(origin: gpui::Point<Pixels>, held: Option<MouseButton>, kind: &str, pos: gpui::Point<Pixels>, button: Option<MouseButton>, clicks: usize, m: &gpui::Modifiers) -> Value {
    let (x, y) = (f64::from(pos.x - origin.x), f64::from(pos.y - origin.y));
    let name = |b: Option<MouseButton>| match b {
        Some(MouseButton::Left) => "left",
        Some(MouseButton::Right) => "right",
        Some(MouseButton::Middle) => "middle",
        _ => "none",
    };
    let buttons = match held {
        Some(MouseButton::Left) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::Middle) => 4,
        _ => 0,
    };
    json!({"type": kind, "x": x, "y": y, "button": name(button), "buttons": buttons, "clickCount": clicks, "modifiers": cdp::modifier_bits(m)})
}

/// Send a mouse event to a page drawn at `origin`.
pub(crate) fn send_mouse(page: &Page, origin: gpui::Point<Pixels>, held: Option<MouseButton>, kind: &str, pos: gpui::Point<Pixels>, button: Option<MouseButton>, clicks: usize, m: &gpui::Modifiers) {
    page.send("Input.dispatchMouseEvent", mouse_event(origin, held, kind, pos, button, clicks, m));
}

pub(crate) fn send_wheel(page: &Page, origin: gpui::Point<Pixels>, ev: &ScrollWheelEvent) {
    let d = ev.delta.pixel_delta(px(40.));
    let (x, y) = (f64::from(ev.position.x - origin.x), f64::from(ev.position.y - origin.y));
    page.send(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": -f64::from(d.x), "deltaY": -f64::from(d.y), "modifiers": cdp::modifier_bits(&ev.modifiers)}),
    );
}

/// Keep a streamed page's viewport matched to where it's drawn, and its frames coming.
pub(crate) fn fit(page: &Page, bounds: Bounds<Pixels>, scale: f32, metrics: &mut Option<(i64, i64, f32)>, casting: &mut bool) {
    let (w, h) = (f32::from(bounds.size.width).round() as i64, f32::from(bounds.size.height).round() as i64);
    if w < 2 || h < 2 {
        return;
    }
    if *metrics != Some((w, h, scale)) {
        page.send("Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": scale, "mobile": false}));
        *metrics = Some((w, h, scale));
    }
    if !*casting {
        page.send("Page.startScreencast", json!({"format": "jpeg", "quality": 85, "maxWidth": 8192, "maxHeight": 8192, "everyNthFrame": 1}));
        *casting = true;
    }
}

/// A click, typing or key press. Each takes turns between page script (to
/// find the element and check the result) and real input sent over CDP (so
/// the page sees trusted events), so it runs as a small state machine
/// `service` steps.
struct Job {
    id: u64,
    kind: JobKind,
    args: Value,
    reply: Reply,
    /// 0: aiming or focusing; 1: input sent, checking it landed.
    stage: u8,
    /// Waiting for a page script's answer (None) or until this moment.
    wait: Option<Instant>,
    desc: String,
    deadline: Instant,
    /// The page as it was when the action began, to report what it changed.
    before: Marks,
}

/// Where a tab's logs stood, and its title, at some moment.
#[derive(Clone, Default)]
struct Marks {
    seq: u64,
    title: String,
}

#[derive(Clone, Copy, PartialEq)]
enum JobKind {
    Click,
    Type,
    Press,
}

struct Settling {
    reply: mpsc::Sender<Result<String, String>>,
    text: String,
    before: Marks,
    /// Answer no sooner than this, in case a navigation is about to start.
    earliest: Instant,
    latest: Instant,
}

type Reply = mpsc::Sender<Result<String, String>>;

struct ActiveCall {
    reply: Reply,
    result: mpsc::Receiver<Result<String, String>>,
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

struct Navigation {
    id: u64,
    reply: Option<Reply>,
    deadline: Instant,
    response: Option<Value>,
    previous_loader: String,
    destination: String,
}

/// Selected text in the page: a field's selection, or the document's.
/// With `cut`, an editable selection is deleted too.
fn selection_script(cut: bool) -> String {
    format!(
        "(() => {{ const a = document.activeElement; let t = '';\
           if (a && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA') && a.selectionStart != null) t = a.value.slice(a.selectionStart, a.selectionEnd);\
           else t = String(getSelection());\
           if ({cut} && t && (a && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA' || a.isContentEditable))) document.execCommand('delete');\
           return t; }})()"
    )
}

fn configure_page(page: &Page) {
    page.send("Runtime.enable", json!({}));
    page.send("Log.enable", json!({}));
    // Buffers keep recent response bodies for browser_network's details.
    page.send("Network.enable", json!({"maxTotalBufferSize": 20_000_000, "maxResourceBufferSize": 5_000_000}));
    page.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true}));
    page.send("Page.addScriptToEvaluateOnNewDocument", json!({"source": CONTEXT_HOOK}));
    page.send("Runtime.evaluate", json!({"expression": CONTEXT_HOOK}));
    if !page.user_agent().is_empty() {
        page.send("Emulation.setUserAgentOverride", json!({"userAgent": page.user_agent()}));
    }
}

fn tab_events(tab: &mut Tab, popups: &mut Vec<mpsc::Receiver<Result<Page, StartError>>>) -> Vec<Event> {
    let Some(arrived) = tab.page.as_ref().map(Page::events) else { return Vec::new() };
    for (method, p) in &arrived {
        record(tab, method, p);
    }
    let Some(page) = &tab.page else { return Vec::new() };
    let target = page.target.clone();
    let mut events = Vec::new();
    for (method, p) in arrived {
        let main = p["frameId"].as_str() == Some(&tab.main_frame);
        match method.as_str() {
            "Page.frameStartedNavigating" if main => tab.navigation_epoch += 1,
            "gx.frameState" | "gx.loaded" if p["epoch"].as_u64() != Some(tab.navigation_epoch) => {}
            "Page.frameRequestedNavigation" if main => events.push(Event::Loading(p["url"].as_str().unwrap_or_default().into())),
            "Page.frameStartedLoading" if main => events.push(Event::Started),
            "Page.frameNavigated" | "gx.frameState" if p["frame"]["parentId"].is_null() => {
                let f = &p["frame"];
                tab.main_frame = f["id"].as_str().unwrap_or_default().to_string();
                let loader = f["loaderId"].as_str().unwrap_or_default().to_string();
                let new_document = tab.loader != loader;
                tab.loader = loader;
                let url = f["unreachableUrl"].as_str().unwrap_or_else(|| f["url"].as_str().unwrap_or_default());
                events.push(Event::Navigated(format!("{}{}", url, f["urlFragment"].as_str().unwrap_or_default()), new_document));
            }
            "Page.navigatedWithinDocument" if main => events.push(Event::Navigated(p["url"].as_str().unwrap_or_default().into(), false)),
            "Page.frameStoppedLoading" if main => {
                events.push(Event::Loaded);
                // Reconcile the committed document even if its navigation event was missed.
                let handle = page.handle();
                let epoch = tab.navigation_epoch;
                page.call("Page.getFrameTree", json!({}), move |result| {
                    if let Ok(tree) = result {
                        handle.emit("gx.frameState", json!({"frame": tree["frameTree"]["frame"], "epoch": epoch}));
                    }
                });
            }
            "gx.loaded" => events.push(Event::Loaded),
            "Page.javascriptDialogOpening" => {
                let mut prompt = Editor::default();
                prompt.set_text(p["defaultPrompt"].as_str().unwrap_or_default());
                tab.dialog = Some(Dialog {
                    kind: p["type"].as_str().unwrap_or("alert").to_string(),
                    message: p["message"].as_str().unwrap_or_default().to_string(),
                    prompt,
                });
                events.push(Event::DialogChanged);
            }
            "Page.javascriptDialogClosed" => {
                tab.dialog = None;
                events.push(Event::DialogChanged);
            }
            "Runtime.exceptionThrown" => {
                let d = &p["exceptionDetails"];
                let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("Uncaught error");
                events.push(Event::PageError(text.to_string()));
            }
            "Runtime.consoleAPICalled" if p["type"] == "error" || p["type"] == "assert" => {
                let parts: Vec<String> = p["args"]
                    .as_array()
                    .map(|a| a.iter().map(remote_text).collect())
                    .unwrap_or_default();
                events.push(Event::PageError(parts.join(" ")));
            }
            "Target.targetInfoChanged" | "Target.targetCreated" => {
                let info = &p["targetInfo"];
                let id = info["targetId"].as_str().unwrap_or_default();
                if id == target {
                    events.push(Event::Title(info["title"].as_str().unwrap_or_default().into()));
                } else if info["type"] == "page" && info["openerId"].as_str() == Some(&target) && method == "Target.targetCreated" {
                    popups.push(page.popup(id.to_string()));
                }
            }
            "Target.targetDestroyed" if p["targetId"].as_str() == Some(&target) => events.push(Event::Closed),
            "Inspector.targetCrashed" => events.push(Event::PageError("The page crashed".into())),
            "gx.closed" | "Inspector.detached" => events.push(Event::Closed),
            _ => {}
        }
    }
    events
}

impl Browser {
    /// The page's last picture, for the workspace switcher's thumbnails.
    pub fn snapshot(&self) -> Option<Arc<RenderImage>> {
        self.tab.frame.clone()
    }

    /// Pick up the page's and DevTools' newest frames, and nothing else; the
    /// window calls this as soon as a frame is decoded. Returns true when
    /// there's a new picture to draw.
    pub fn take_frames(&mut self) -> bool {
        let mut changed = false;
        if let Some(f) = self.tab.page.as_ref().and_then(Page::take_frame) {
            if let Some(old) = self.tab.frame.replace(f.image) {
                self.retired.push(old);
            }
            changed = true;
        }
        let d = &mut self.devtools;
        if let Some(f) = d.page.as_ref().and_then(Page::take_frame) {
            if let Some(old) = d.frame.replace(f.image) {
                d.retired.push(old);
            }
            changed = true;
        }
        changed
    }

    /// Apply what the page reported. Returns true when something changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = self.poll_start();
        changed |= self.drain_devtools();
        if let Some(m) = self.pending_menu.lock().unwrap().take() {
            self.menu = Some(m);
            changed = true;
        }
        changed |= self.drain_tabs();
        let Some(page) = &self.tab.page else { return changed };
        if let Some(f) = page.take_frame() {
            if let Some(old) = self.tab.frame.replace(f.image) {
                self.retired.push(old);
            }
            changed = true;
        }
        let events = tab_events(&mut self.tab, &mut self.popups);
        changed |= !events.is_empty();
        for e in events {
            match e {
                Event::Loading(url) => {
                    self.tab.loading = true;
                    self.set_url(url);
                }
                Event::Started => self.tab.loading = true,
                Event::Navigated(url, new_document) => {
                    if new_document { self.tab.page_errors.clear(); }
                    self.set_url(url);
                }
                Event::Loaded => self.tab.loading = false,
                Event::Title(t) => self.tab.title = t,
                Event::DialogChanged => {}
                Event::PageError(text) => {
                    if self.tab.page_errors.last() != Some(&text) {
                        self.tab.page_errors.push(text);
                    }
                    let extra = self.tab.page_errors.len().saturating_sub(20);
                    self.tab.page_errors.drain(..extra);
                }
                Event::Closed => {
                    self.devtools = Devtools::default();
                    self.keys_to_devtools = false;
                    self.menu = None;
                    self.cancel_calls("The browser tab closed");
                    self.tab.closed = true;
                    self.tab.page = None;
                    self.tab.casting = false;
                    self.tab.metrics = None;
                    self.failed = true;
                    self.tab.loading = false;
                    self.error = Some("The browser stopped. Press ↻ to start it again.".into());
                    break;
                }
            }
        }
        changed
    }

    /// Pick up a page that finished starting, or a finished download.
    fn poll_start(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.downloading {
            match rx.try_recv() {
                Ok(result) => {
                    self.downloading = None;
                    changed = true;
                    match result {
                        Ok(_) => {
                            self.no_browser = false;
                            self.failed = false;
                            self.error = None;
                        }
                        Err(e) => self.error = Some(format!("Couldn't download Chromium: {e}")),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.downloading = None,
            }
        }
        let Some(rx) = &self.starting else { return changed };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return changed,
            Err(mpsc::TryRecvError::Disconnected) => Err(StartError::Failed("Chromium didn't start".into())),
        };
        self.starting = None;
        match result {
            Ok(page) => {
                configure_page(&page);
                self.tab.main_frame = page.frame_id.clone();
                self.tab.page = Some(page);
                self.error = None;
                self.failed = false;
                self.tab.metrics = None;
                self.tab.casting = false;
                if !self.tab.url.is_empty() {
                    let url = self.tab.url.clone();
                    self.navigate("open", &url, None);
                }
            }
            Err(StartError::NoBrowser) => {
                self.failed = true;
                self.no_browser = true;
                self.error = Some(if cdp::can_download() {
                    "The browser panel runs on Chromium, and none was found (Chrome, Edge, Brave or Chromium). gx can download a copy just for itself.".into()
                } else {
                    "The browser panel runs on Chromium, and none was found. Install Chromium or Chrome, or set GX_CHROME to one.".into()
                });
            }
            Err(StartError::Failed(e)) => {
                self.failed = true;
                self.error = Some(format!("Couldn't start the browser: {e}"));
            }
        }
        true
    }

    /// Take tool calls from the agent. They run once the page exists.
    pub fn enqueue(&mut self, calls: Vec<Call>) {
        self.queued.extend(calls);
    }

    /// Run queued tool calls and time out slow page loads. Returns true when
    /// gx needs to draw again (for one, to open the panel).
    pub fn service(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        self.poll_navigation(now);
        if self.agent_paused {
            self.cancel_calls("Browser control is with the user");
            return false;
        }
        if self.active_call.as_ref().is_some_and(|call| call.cancelled.load(Ordering::Acquire) || now >= call.deadline) {
            self.cancel_calls("Browser action was cancelled or timed out");
        }
        if self.tab.dialog.is_some() {
            self.cancel_calls("The page is waiting for the user to answer a dialog");
            return false;
        }
        self.step_jobs(now);
        let (loading, url) = (self.tab.loading, self.tab.url.clone());
        let mut settling = std::mem::take(&mut self.settling);
        settling.retain(|s| {
            let done = (now >= s.earliest && !loading) || now >= s.latest;
            if done {
                let suffix = if loading { format!("\nStill loading {url}") } else { format!("\nNow at {url}") };
                let _ = s.reply.send(Ok(format!("{}{suffix}{}", s.text, self.changes_since(&s.before))));
            }
            !done
        });
        self.settling.extend(settling);
        if let Some(active) = self.active_call.take() {
            match active.result.try_recv() {
                Ok(result) => { let _ = active.reply.send(result); }
                Err(mpsc::TryRecvError::Empty) => self.active_call = Some(active),
                Err(mpsc::TryRecvError::Disconnected) => { let _ = active.reply.send(Err("Browser action ended without a result".into())); }
            }
        }
        if self.active_call.is_some() || self.queued.is_empty() {
            return false;
        }
        // The agent is using the browser: show it, which also starts the page.
        if !self.open {
            self.open = true;
            changed = true;
        }
        if self.tab.page.is_none() {
            // A browser that can't start fails the calls rather than leaving them hanging.
            if self.failed && self.starting.is_none() && self.downloading.is_none() {
                let why = self.error.clone().unwrap_or_else(|| "The browser isn't available".into());
                for call in self.queued.drain(..) {
                    let _ = call.reply.send(Err(why.clone()));
                }
                return true;
            }
            return true;
        }
        while !self.queued.is_empty() {
            let Call { tool, args, reply, cancelled } = self.queued.remove(0);
            if cancelled.load(Ordering::Acquire) {
                let _ = reply.send(Err("Browser action was cancelled".into()));
                continue;
            }
            let (proxy, result) = mpsc::channel();
            self.active_call = Some(ActiveCall { reply, result, cancelled, deadline: now + Duration::from_secs(55) });
            let reply = proxy;
            match tool.as_str() {
                "browser_open" => {
                    let target = args["url"].as_str().unwrap_or_default().to_string();
                    if normalize(&target).is_empty() {
                        let _ = reply.send(Err("No URL given".into()));
                        return changed;
                    }
                    self.navigate("open", &normalize(&target), Some(reply));
                    changed = true;
                }
                "browser_click" | "browser_type" | "browser_press" => {
                    let kind = match tool.as_str() {
                        "browser_click" => JobKind::Click,
                        "browser_type" => JobKind::Type,
                        _ => JobKind::Press,
                    };
                    self.next_job += 1;
                    let job = Job {
                        id: self.next_job,
                        kind,
                        args: if args.is_object() { args } else { Value::Object(Default::default()) },
                        reply,
                        stage: 0,
                        wait: None,
                        desc: String::new(),
                        deadline: now + Duration::from_secs(30),
                        before: self.marks(),
                    };
                    self.start_job(job, now);
                }
                "browser_console" => {
                    let _ = reply.send(Ok(self.console_tool(&args)));
                }
                "browser_network" => self.network_tool(&args, reply),
                "browser_screenshot" => self.screenshot_tool(&args, reply),
                "browser_eval" => self.eval_tool(&args, reply),
                "browser_navigate" => {
                    match args["action"].as_str() {
                        Some(action @ ("back" | "forward" | "reload")) => self.navigate(action, "", Some(reply)),
                        _ => { let _ = reply.send(Err("action must be back, forward or reload".into())); }
                    }
                }
                _ => {
                    let mut args = args;
                    let finds = tool == "browser_find";
                    // Every page script learns the next free ref, so a page
                    // the agent never listed still knows older refs are stale.
                    if !args.is_object() {
                        args = Value::Object(Default::default());
                    }
                    args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
                    let (Some(js), Some(page)) = (browser_mcp::script(&tool, &args), &self.tab.page) else {
                        let _ = reply.send(Err(format!("Unknown tool {tool}")));
                        break;
                    };
                    let next_ref = self.next_ref.clone();
                    page.eval(&js, move |raw| {
                        let text = if finds {
                            let (text, next) = browser_mcp::find_result(&raw);
                            if let Some(n) = next {
                                next_ref.fetch_max(n, Ordering::Relaxed);
                            }
                            text
                        } else {
                            browser_mcp::decode(&raw)
                        };
                        let _ = reply.send(if text.starts_with("Error:") { Err(text) } else { Ok(text) });
                    });
                }
            }
            break;
        }
        changed
    }


    fn marks(&self) -> Marks {
        Marks { seq: self.tab.next_seq, title: self.tab.title.clone() }
    }

    /// What an action did besides its own result: errors it logged, requests
    /// that failed, a dialog it opened, a new title. Empty when nothing did.
    fn changes_since(&self, before: &Marks) -> String {
        let tab = &self.tab;
        let mut out = String::new();
        let logged: Vec<&LogLine> = tab.console.iter().filter(|l| l.seq > before.seq && matches!(l.level, "error" | "warning")).collect();
        if !logged.is_empty() {
            out.push_str("\nPage errors and warnings since:");
            for l in logged.iter().rev().take(5).rev() {
                out.push_str(&format!("\n  {} [{}] {}", l.level, l.source, cut(&l.text, 300)));
            }
            if logged.len() > 5 {
                out.push_str(&format!("\n  …and {} more (browser_console)", logged.len() - 5));
            }
        }
        let requests: Vec<&Request> = tab.network.iter().filter(|q| q.seq > before.seq).collect();
        let failed: Vec<&&Request> = requests.iter().filter(|q| q.failed()).collect();
        if !requests.is_empty() {
            let pending = requests.iter().filter(|q| q.status.is_none() && q.error.is_none()).count();
            out.push_str(&format!("\n{} request{} since", requests.len(), if requests.len() == 1 { "" } else { "s" }));
            if !failed.is_empty() {
                out.push_str(&format!(", {} failed", failed.len()));
            }
            if pending > 0 {
                out.push_str(&format!(", {pending} still pending"));
            }
            for q in failed.iter().take(5) {
                out.push_str(&format!("\n  {}", q.line()));
            }
        }
        if tab.title != before.title && !tab.title.is_empty() {
            out.push_str(&format!("\nTitle is now \"{}\"", tab.title));
        }
        if let Some(d) = &tab.dialog {
            out.push_str(&format!("\nA {} dialog is open, waiting for the user: {}", d.kind, cut(&d.message, 300)));
        }
        out
    }

    /// browser_console: the page's console, uncaught errors and browser warnings.
    fn console_tool(&mut self, args: &Value) -> String {
        let tab = &mut self.tab;
        let level = args["level"].as_str().unwrap_or("all");
        let since = if args["only_new"].as_bool() == Some(true) { tab.console_read } else { 0 };
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 300) as usize;
        let wanted = |l: &&LogLine| match level {
            "error" => l.level == "error",
            "warning" => matches!(l.level, "error" | "warning"),
            _ => true,
        };
        let lines: Vec<&LogLine> = tab.console.iter().filter(|l| l.seq > since).filter(wanted).collect();
        if let Some(last) = tab.console.back() {
            tab.console_read = last.seq;
        }
        if lines.is_empty() {
            return if since > 0 { "Nothing new in the console".into() } else { "The console is empty".into() };
        }
        let skipped = lines.len().saturating_sub(limit);
        let mut out = if skipped > 0 { format!("({skipped} older lines not shown)\n") } else { String::new() };
        for l in &lines[skipped..] {
            out.push_str(&format!("{} [{}] {}\n", l.level, l.source, l.text));
        }
        out.trim_end().to_string()
    }

    /// browser_network: the page's requests, or one request with its response body.
    fn network_tool(&mut self, args: &Value, reply: Reply) {
        let tab = &mut self.tab;
        if let Some(n) = args["id"].as_u64() {
            let Some(q) = tab.network.iter().find(|q| q.seq == n) else {
                let _ = reply.send(Err(format!("No request #{n}; it may be too old. List requests with browser_network first.")));
                return;
            };
            let head = format!("{}\nType: {} {}", q.line(), q.kind, q.mime);
            let (Some(page), false) = (&tab.page, q.id.is_empty()) else {
                let _ = reply.send(Ok(format!("{head}\n(no body: redirected)")));
                return;
            };
            let textual = q.mime.is_empty() || ["json", "text", "javascript", "xml", "html", "css", "form"].iter().any(|t| q.mime.contains(t));
            if !textual || q.ended.is_none() {
                let note = if q.ended.is_none() { "(still loading)" } else { "(body not shown: binary)" };
                let _ = reply.send(Ok(format!("{head}\n{note}")));
                return;
            }
            let max = args["max_chars"].as_u64().unwrap_or(20_000).clamp(200, 200_000) as usize;
            page.call("Network.getResponseBody", json!({"requestId": q.id}), move |r| {
                let body = match r {
                    Ok(v) if v["base64Encoded"].as_bool() == Some(true) => base64_bytes(v["body"].as_str().unwrap_or_default())
                        .and_then(|b| String::from_utf8(b).ok())
                        .unwrap_or_else(|| "(binary body)".into()),
                    Ok(v) => v["body"].as_str().unwrap_or_default().to_string(),
                    Err(e) => format!("(body unavailable: {e})"),
                };
                let _ = reply.send(Ok(format!("{head}\n\n{}", cut(&body, max))));
            });
            return;
        }
        let filter = args["filter"].as_str().unwrap_or_default().to_lowercase();
        let failed_only = args["failed_only"].as_bool() == Some(true);
        let since = if args["only_new"].as_bool() == Some(true) { tab.network_read } else { 0 };
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 300) as usize;
        let lines: Vec<String> = tab
            .network
            .iter()
            .filter(|q| q.seq > since && (!failed_only || q.failed()) && (filter.is_empty() || q.url.to_lowercase().contains(&filter)))
            .map(Request::line)
            .collect();
        if let Some(last) = tab.network.back() {
            tab.network_read = last.seq;
        }
        let _ = reply.send(Ok(if lines.is_empty() {
            "No matching requests".into()
        } else {
            let skipped = lines.len().saturating_sub(limit);
            let mut out = if skipped > 0 { format!("({skipped} older requests not shown)\n") } else { String::new() };
            out.push_str(&lines[skipped..].join("\n"));
            out.push_str("\n(browser_network with id shows one request's response body)");
            out
        }));
    }

    /// browser_screenshot: the visible page, the whole page, or one element, as an image.
    fn screenshot_tool(&self, args: &Value, reply: Reply) {
        let Some(page) = &self.tab.page else {
            let _ = reply.send(Err("No page is open".into()));
            return;
        };
        let element = args["ref"].as_u64().unwrap_or(0);
        let full = args["full_page"].as_bool() == Some(true);
        // Finds the area in CSS pixels, scrolling an element into view first.
        let script = format!(
            "(() => {{ const n = {element}; let x = scrollX, y = scrollY, w = innerWidth, h = innerHeight; \
             if (n) {{ const e = window.__gxRefs?.byId.get(n)?.ref.deref(); \
               if (!e || !e.isConnected) return {{error: 'Ref ' + n + ' is gone; call browser_find again'}}; \
               e.scrollIntoView({{block: 'nearest', inline: 'nearest'}}); const r = e.getBoundingClientRect(); \
               x = r.x + scrollX; y = r.y + scrollY; w = r.width; h = r.height; }} \
             else if ({full}) {{ const d = document.documentElement; x = 0; y = 0; w = Math.max(d.scrollWidth, innerWidth); h = Math.max(d.scrollHeight, innerHeight); }} \
             return {{x, y, w, h, dpr: devicePixelRatio}}; }})()"
        );
        let handle = page.handle();
        page.eval(&script, move |raw| {
            let area: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            if let Value::String(e) = &area {
                let _ = reply.send(Err(e.clone()));
                return;
            }
            if let Some(e) = area["error"].as_str() {
                let _ = reply.send(Err(e.to_string()));
                return;
            }
            let (x, y) = (area["x"].as_f64().unwrap_or(0.0), area["y"].as_f64().unwrap_or(0.0));
            let (w, h) = (area["w"].as_f64().unwrap_or(0.0).max(1.0), area["h"].as_f64().unwrap_or(0.0).clamp(1.0, 12_000.0));
            // CSS pixels, at most 1600 wide: legible, and cheap for the model to
            // look at. Chromium multiplies the clip's scale by the display's.
            let dpr = area["dpr"].as_f64().filter(|d| *d > 0.0).unwrap_or(1.0);
            let scale = (1600.0 / w).min(1.0) / dpr;
            let params = json!({
                "format": "jpeg",
                "quality": 80,
                "clip": {"x": x, "y": y, "width": w, "height": h, "scale": scale},
                "captureBeyondViewport": full,
                "fromSurface": true,
            });
            handle.call("Page.captureScreenshot", params, move |r| {
                let _ = reply.send(match r {
                    Ok(v) => Ok(browser_mcp::image_reply(
                        "image/jpeg",
                        v["data"].as_str().unwrap_or_default(),
                        &format!("Screenshot, {:.0}×{:.0} CSS pixels{}", w, h, if element > 0 { format!(" of ref {element}") } else { String::new() }),
                    )),
                    Err(e) => Err(format!("Couldn't take the screenshot: {e}")),
                });
            });
        });
    }

    /// browser_eval: run an expression, waiting up to 20 s if it's a promise.
    fn eval_tool(&self, args: &Value, reply: Reply) {
        let Some(page) = &self.tab.page else {
            let _ = reply.send(Err("No page is open".into()));
            return;
        };
        let expression = Value::from(args["expression"].as_str().unwrap_or_default());
        let script = format!(
            "(async () => {{ const r = await Promise.race([(0, eval)({expression}), \
             new Promise((_, no) => setTimeout(() => no(new Error('the promise took over 20 s')), 20000))]); \
             if (r === undefined) return 'undefined'; \
             if (r instanceof Node) return r.outerHTML ? r.outerHTML.slice(0, 5000) : String(r); \
             return typeof r === 'string' ? r : JSON.stringify(r, null, 2); }})()"
        );
        page.call(
            "Runtime.evaluate",
            json!({"expression": script, "awaitPromise": true, "returnByValue": true, "userGesture": true}),
            move |r| {
                let _ = reply.send(match r {
                    Ok(v) if v.get("exceptionDetails").is_some() => {
                        let d = &v["exceptionDetails"];
                        Err(format!("Error: {}", d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("the script failed")))
                    }
                    Ok(v) => Ok(match &v["result"]["value"] {
                        Value::String(s) => s.clone(),
                        Value::Null => "null".into(),
                        other => other.to_string(),
                    }),
                    Err(e) => Err(format!("Error: {e}")),
                });
            },
        );
    }

    pub fn show_sign_in(&mut self) {
        self.notice = Some("Sign in here, then choose Resume agent. This sign-in is shared by this conversation's tabs.".into());
        if self.tab.url.is_empty() { self.editing_address = true; }
    }

    pub fn has_dialog(&self) -> bool { self.open && self.tab.dialog.is_some() }

    pub fn has_prompt_dialog(&self) -> bool {
        self.open && self.tab.dialog.as_ref().is_some_and(|dialog| dialog.kind == "prompt")
    }

    pub fn dialog_prompt(&self) -> &Editor {
        &self.tab.dialog.as_ref().unwrap().prompt
    }

    pub fn dialog_prompt_mut(&mut self) -> &mut Editor {
        &mut self.tab.dialog.as_mut().unwrap().prompt
    }

    pub fn confirm_dialog(&mut self) { self.answer_dialog(true); }

    pub fn dismiss_dialog(&mut self) { self.answer_dialog(false); }

    pub fn cancel_calls(&mut self, reason: &str) {
        if let Some(active) = self.active_call.take() {
            active.cancelled.store(true, Ordering::Release);
            let _ = active.reply.send(Err(reason.into()));
        }
        for call in self.queued.drain(..) {
            call.cancelled.store(true, Ordering::Release);
            let _ = call.reply.send(Err(reason.into()));
        }
        self.jobs.clear();
        self.settling.clear();
        if self.navigation.as_ref().is_some_and(|navigation| navigation.reply.is_some()) {
            if let Some(page) = &self.tab.page { page.send("Page.stopLoading", json!({})); }
            self.navigation = None;
        }
        self.answers.lock().unwrap().clear();
    }

    fn navigate(&mut self, action: &str, url: &str, reply: Option<Reply>) {
        let Some(page) = &self.tab.page else {
            if let Some(reply) = reply { let _ = reply.send(Err("The browser isn't ready".into())); }
            return;
        };
        self.next_navigation += 1;
        let id = self.next_navigation;
        self.navigation = Some(Navigation {
            id, reply, deadline: Instant::now() + Duration::from_secs(20),
            response: None, previous_loader: self.tab.loader.clone(), destination: url.to_string(),
        });
        let answers = self.navigation_answers.clone();
        let done = move |result| answers.lock().unwrap().push((id, result));
        match action {
            "open" => {
                self.tab.loading = true;
                self.error = None;
                page.call("Page.navigate", json!({"url": url}), done);
            }
            "reload" => {
                self.tab.loading = true;
                page.call("Page.reload", json!({}), done);
            }
            "back" | "forward" => {
                let offset = if action == "back" { -1 } else { 1 };
                let handle = page.handle();
                let cancelled = self.active_call.as_ref().map(|call| call.cancelled.clone());
                page.call("Page.getNavigationHistory", json!({}), move |result| {
                    if cancelled.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire)) { return; }
                    let history = match result {
                        Ok(history) => history,
                        Err(error) => { done(Err(error)); return; }
                    };
                    let index = history["currentIndex"].as_i64().unwrap_or(0) + offset;
                    let entry = history["entries"].as_array().and_then(|entries| usize::try_from(index).ok().and_then(|i| entries.get(i)));
                    let Some(entry) = entry else {
                        done(Ok(json!({"noNavigation": true})));
                        return;
                    };
                    let url = entry["url"].clone();
                    handle.call("Page.navigateToHistoryEntry", json!({"entryId": entry["id"]}), move |result| {
                        done(result.map(|_| json!({"historyUrl": url})));
                    });
                });
            }
            _ => unreachable!(),
        }
    }

    fn poll_navigation(&mut self, now: Instant) {
        for (id, answer) in self.navigation_answers.lock().unwrap().drain(..) {
            let Some(navigation) = self.navigation.as_mut().filter(|n| n.id == id) else { continue };
            navigation.response = Some(match answer {
                Ok(value) => value,
                Err(error) => json!({"errorText": error}),
            });
        }
        let Some(navigation) = &self.navigation else { return };
        let outcome = match &navigation.response {
            Some(response) if response["errorText"].as_str().is_some_and(|error| !error.is_empty()) => {
                Some(Err(response["errorText"].as_str().unwrap().to_string()))
            }
            Some(response) if response["noNavigation"] == true => Some(Ok("No history entry in that direction".into())),
            Some(response) if response["isDownload"] == true => Some(Ok("The URL started a download".into())),
            Some(response) => {
                let committed = if let Some(loader) = response["loaderId"].as_str() {
                    self.tab.loader == loader && !self.tab.loading
                } else if let Some(url) = response["historyUrl"].as_str() {
                    (self.tab.url == url || self.tab.loader != navigation.previous_loader) && !self.tab.loading
                } else {
                    // Page.navigate omits loaderId for a same-document navigation.
                    self.tab.loader != navigation.previous_loader && !self.tab.loading
                        || (response.get("frameId").is_some() && self.tab.url == navigation.destination)
                };
                committed.then(|| Ok(format!("Loaded {}", self.tab.url)))
            }
            None => None,
        };
        let outcome = outcome.or_else(|| (now >= navigation.deadline).then(|| Err(format!("Timed out waiting for navigation at {}", if self.tab.url.is_empty() { &navigation.destination } else { &self.tab.url }))));
        if let Some(outcome) = outcome {
            let navigation = self.navigation.take().unwrap();
            if outcome.is_err() || navigation.response.as_ref().is_some_and(|response| response["noNavigation"] == true) {
                self.tab.loading = false;
            }
            if let Err(error) = &outcome { self.error = Some(error.clone()); }
            if let Some(reply) = navigation.reply { let _ = reply.send(outcome); }
        }
    }

    fn drain_tabs(&mut self) -> bool {
        let mut changed = false;
        for tab in &mut self.tabs {
            for event in tab_events(tab, &mut self.popups) {
                changed = true;
                match event {
                    Event::Loading(_) | Event::Started => tab.loading = true,
                    Event::Navigated(url, _) => tab.url = url,
                    Event::Loaded => tab.loading = false,
                    Event::Title(title) => tab.title = title,
                    Event::Closed => { tab.closed = true; tab.page = None; }
                    Event::PageError(_) | Event::DialogChanged => {}
                }
            }
        }
        self.tabs.retain(|tab| !tab.closed);
        let mut i = 0;
        while i < self.popups.len() {
            match self.popups[i].try_recv() {
                Ok(Ok(page)) => {
                    self.popups.remove(i);
                    configure_page(&page);
                    let target = page.frame_id.clone();
                    // Ask for state that may have changed before attachment.
                    let new_tab = Tab { page: Some(page), main_frame: target, loading: true, ..Tab::default() };
                    if let Some(active) = self.active_call.take() {
                        let _ = active.reply.send(Ok("Opened a new browser tab. Call browser_find again.".into()));
                    }
                    self.jobs.clear();
                    self.settling.clear();
                    self.navigation = None;
                    self.hide();
                    self.tabs.push(std::mem::replace(&mut self.tab, new_tab));
                    self.reset_tab_ui();
                    self.refresh_tab_state();
                    changed = true;
                }
                Ok(Err(error)) => {
                    self.popups.remove(i);
                    self.notice = Some(match error {
                        StartError::NoBrowser => "The popup needs Chromium".into(),
                        StartError::Failed(error) => format!("Couldn't open the popup: {error}"),
                    });
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => { self.popups.remove(i); }
                Err(mpsc::TryRecvError::Empty) => i += 1,
            }
        }
        if self.tab.closed && !self.tabs.is_empty() {
            self.switch_tab(self.tabs.len() - 1);
            self.tabs.retain(|tab| !tab.closed);
            changed = true;
        }
        changed
    }

    fn refresh_tab_state(&self) {
        let Some(page) = &self.tab.page else { return };
        let events = page.handle();
        let epoch = self.tab.navigation_epoch;
        // Frame-tree state is delivered through the same event queue as navigation.
        page.call("Page.getFrameTree", json!({}), move |result| {
            if let Ok(tree) = result {
                events.emit("gx.frameState", json!({"frame": tree["frameTree"]["frame"], "epoch": epoch}));
            }
        });
        let events = page.handle();
        page.call("Runtime.evaluate", json!({"expression": "document.readyState", "returnByValue": true}), move |result| {
            if result.is_ok_and(|value| value["result"]["value"] == "complete") {
                events.emit("gx.loaded", json!({"epoch": epoch}));
            }
        });
    }

    fn reset_tab_ui(&mut self) {
        self.address.set_text(&self.tab.url);
        self.editing_address = false;
        self.release_focus();
        self.error = None;
        self.failed = false;
        self.menu = None;
        self.devtools = Devtools::default();
        self.keys_to_devtools = false;
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() { return; }
        self.cancel_calls("The user switched browser tabs");
        self.hide();
        std::mem::swap(&mut self.tab, &mut self.tabs[index]);
        self.reset_tab_ui();
    }

    fn close_tab(&mut self) {
        self.cancel_calls("The user closed the browser tab");
        self.hide();
        self.tab = self.tabs.pop().unwrap_or_default();
        self.reset_tab_ui();
    }

    fn answer_dialog(&mut self, accept: bool) {
        let Some(dialog) = self.tab.dialog.take() else { return };
        if let Some(page) = &self.tab.page {
            page.send("Page.handleJavaScriptDialog", json!({"accept": accept, "promptText": dialog.prompt.text}));
        }
        self.release_focus();
    }

    /// Run a page tool for a job; its answer comes back through `answers`.
    fn ask(&self, id: u64, page_tool: &str, args: &Value) -> Result<(), String> {
        let page = self.tab.page.as_ref().ok_or("The browser isn't ready")?;
        let mut args = args.clone();
        args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
        let answers = self.answers.clone();
        page.eval(&browser_mcp::page_script(page_tool, &args), move |raw| {
            answers.lock().unwrap().push((id, raw));
        });
        Ok(())
    }

    fn start_job(&mut self, mut job: Job, now: Instant) {
        let first = match job.kind {
            JobKind::Click => Some("aim"),
            JobKind::Type => Some("focus"),
            JobKind::Press if job.args.get("ref").is_some_and(|r| !r.is_null()) => {
                job.args["keep"] = true.into();
                Some("focus")
            }
            JobKind::Press => None,
        };
        match first {
            Some(tool) => match self.ask(job.id, tool, &job.args) {
                Ok(()) => self.jobs.push(job),
                Err(e) => {
                    let _ = job.reply.send(Err(e));
                }
            },
            None => self.advance(job, None, now),
        }
    }

    /// Feed jobs their script answers and wake the ones whose wait is over.
    fn step_jobs(&mut self, now: Instant) {
        let answers: Vec<(u64, String)> = self.answers.lock().unwrap().drain(..).collect();
        for (id, raw) in answers {
            if let Some(i) = self.jobs.iter().position(|j| j.id == id && j.wait.is_none()) {
                let job = self.jobs.remove(i);
                self.advance(job, Some(raw), now);
            }
        }
        let mut i = 0;
        while i < self.jobs.len() {
            let j = &self.jobs[i];
            if now >= j.deadline {
                let job = self.jobs.remove(i);
                let _ = job.reply.send(Err("The page didn't answer in time".into()));
            } else if j.wait.is_some_and(|t| now >= t) {
                let job = self.jobs.remove(i);
                self.advance(job, None, now);
            } else {
                i += 1;
            }
        }
    }

    /// Move a job on, given a page script's answer or (None) the end of its wait.
    fn advance(&mut self, mut job: Job, answer: Option<String>, now: Instant) {
        let answer = answer.map(|raw| match serde_json::from_str::<Value>(&raw) {
            Ok(v) => v,
            Err(_) => Value::String(raw),
        });
        if let Some(Value::String(s)) = &answer {
            if s.starts_with("Error:") {
                let _ = job.reply.send(Err(s.clone()));
                return;
            }
        }
        let a = answer.clone().unwrap_or(Value::Null);
        let reply = job.reply.clone();
        match (job.kind, job.stage, answer.is_some()) {
            // The element is checked and in view: click it for real.
            (JobKind::Click, 0, _) => {
                let (Some(x), Some(y)) = (a["x"].as_f64(), a["y"].as_f64()) else {
                    let _ = reply.send(Err("The page changed before the click. Call browser_find again.".into()));
                    return;
                };
                job.desc = a["desc"].as_str().unwrap_or("element").to_string();
                if !a["offscreen"].as_bool().unwrap_or(false) {
                    self.click_at(x, y);
                }
                // Either way, `verify` tells whether it landed and clicks by script if not.
                job.stage = 1;
                job.wait = Some(now + Duration::from_millis(150));
                self.jobs.push(job);
            }
            (JobKind::Click, 1, false) => self.ask_next(job, "verify"),
            (JobKind::Click, 1, true) => {
                let mut text = format!("Clicked {}", job.desc);
                if a.as_str() == Some("fallback") {
                    text.push_str(" (the page didn't take a real click, so gx sent script events instead)");
                }
                self.settle(reply, text, job.before.clone(), now);
            }
            // The field has focus and is empty: type for real.
            (JobKind::Type, 0, _) => {
                if let Some(done) = a["done"].as_str() {
                    let _ = reply.send(Ok(done.to_string()));
                    return;
                }
                job.desc = a["desc"].as_str().unwrap_or("the field").to_string();
                let text = job.args["text"].as_str().unwrap_or_default().to_string();
                self.type_keys(&text);
                job.stage = 1;
                job.wait = Some(now + Duration::from_millis(200 + 2 * text.chars().count().min(500) as u64));
                self.jobs.push(job);
            }
            (JobKind::Type, 1, false) => self.ask_next(job, "typed"),
            (JobKind::Type, 1, true) => {
                let mut text = format!("Typed into {}", job.desc);
                match a.as_str() {
                    Some("ok") | None => {}
                    Some("fallback") => text.push_str(" (real key presses didn't reach it, so gx set the text by script)"),
                    Some(note) => text = format!("{text}. {note}"),
                }
                if job.args["submit"].as_bool() == Some(true) {
                    if let Some(page) = &self.tab.page {
                        cdp::press(page, 0, &cdp::key_def("Enter", false).unwrap());
                    }
                    self.settle(reply, format!("{text} and pressed Enter"), job.before.clone(), now);
                } else {
                    let _ = reply.send(Ok(format!("{text}{}", self.changes_since(&job.before))));
                }
            }
            (JobKind::Press, _, _) => {
                let key = job.args["key"].as_str().unwrap_or_default().to_string();
                match (cdp::parse_combo(&key), &self.tab.page) {
                    (Ok((bits, def)), Some(page)) => {
                        cdp::press(page, bits, &def);
                        let at = a["desc"].as_str().map(|d| format!(" in {d}")).unwrap_or_default();
                        self.settle(reply, format!("Pressed {key}{at}"), job.before.clone(), now);
                    }
                    (Err(e), _) => {
                        let _ = reply.send(Err(e));
                    }
                    (_, None) => {
                        let _ = reply.send(Err("The browser isn't ready".into()));
                    }
                }
            }
            _ => {
                let _ = reply.send(Err("Lost track of this action; try again".into()));
            }
        }
    }

    fn ask_next(&mut self, mut job: Job, page_tool: &str) {
        job.wait = None;
        match self.ask(job.id, page_tool, &job.args) {
            Ok(()) => self.jobs.push(job),
            Err(e) => {
                let _ = job.reply.send(Err(e));
            }
        }
    }

    /// Answer after a moment, once any page load the action set off is done.
    fn settle(&mut self, reply: Reply, text: String, before: Marks, now: Instant) {
        self.settling.push(Settling {
            reply,
            text,
            before,
            earliest: now + Duration::from_millis(700),
            latest: now + Duration::from_secs(15),
        });
    }

    /// A real left click at a point in the page's CSS pixels.
    fn click_at(&self, x: f64, y: f64) {
        let Some(page) = &self.tab.page else { return };
        page.send("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y}));
        for kind in ["mousePressed", "mouseReleased"] {
            page.send("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": "left", "buttons": if kind == "mousePressed" { 1 } else { 0 }, "clickCount": 1}));
        }
    }

    /// Type text as key presses into whatever has focus.
    fn type_keys(&self, text: &str) {
        let Some(page) = &self.tab.page else { return };
        if text.chars().count() > 256 {
            page.send("Input.insertText", json!({"text": text}));
            return;
        }
        for c in text.chars() {
            match c {
                '\n' | '\r' => cdp::press(page, 0, &cdp::key_def("Enter", false).unwrap()),
                '\t' => cdp::press(page, 0, &cdp::key_def("Tab", false).unwrap()),
                c => cdp::press(page, 0, &cdp::char_def(c, false)),
            }
        }
    }

    fn set_url(&mut self, url: String) {
        // The empty page the view starts on isn't somewhere you went.
        if url == "about:blank" && self.tab.url.is_empty() {
            return;
        }
        if url != self.tab.url {
            self.menu = None;
            self.tab.url = url.clone();
            if !self.editing_address {
                self.address.set_text(&url);
            }
        }
    }

    /// Load an address, a URL without a scheme, or search words.
    pub fn go(&mut self, input: &str) {
        let url = normalize(input);
        if url.is_empty() { return; }
        self.cancel_calls("The user navigated the browser");
        self.tab.url = url.clone();
        self.address.set_text(&url);
        self.editing_address = false;
        self.notice = None;
        if self.tab.page.is_some() {
            self.navigate("open", &url, None);
        } else if self.failed && !self.no_browser {
            self.failed = false;
            self.error = None;
        }
    }

    pub fn back(&mut self) {
        self.cancel_calls("The user navigated the browser");
        self.navigate("back", "", None);
    }

    pub fn forward(&mut self) {
        self.cancel_calls("The user navigated the browser");
        self.navigate("forward", "", None);
    }

    pub fn reload(&mut self) {
        self.cancel_calls("The user reloaded the browser");
        if self.tab.page.is_some() {
            self.navigate("reload", "", None);
        } else if !self.no_browser {
            self.failed = false;
            self.error = None;
        }
    }

    fn stop(&mut self) {
        self.cancel_calls("The user stopped the page");
        if let Some(p) = &self.tab.page {
            p.send("Page.stopLoading", json!({}));
        }
        self.tab.loading = false;
    }

    fn run(&self, js: &str) {
        if let Some(p) = &self.tab.page {
            p.send("Runtime.evaluate", json!({"expression": js, "userGesture": true}));
        }
    }

    /// Give keyboard focus back to gx after the page had it.
    pub fn release_focus(&mut self) {
        self.page_focused = false;
    }

    /// Start the page the first time the panel shows.
    pub fn ensure(&mut self, window: &Window) {
        self.ensure_at(window.scale_factor());
    }

    fn ensure_at(&mut self, scale: f32) {
        self.scale = scale;
        if !self.open || self.tab.page.is_some() || self.starting.is_some() || self.downloading.is_some() || self.failed {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.starting = Some(rx);
        std::thread::Builder::new()
            .name("gx-browser-start".into())
            .spawn(move || {
                let _ = tx.send(cdp::open_page("about:blank", scale));
            })
            .ok();
    }

    /// Download Chromium for gx's own use.
    fn download(&mut self) {
        if self.downloading.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.downloading = Some(rx);
        self.error = None;
        std::thread::Builder::new()
            .name("gx-chromium-download".into())
            .spawn(move || {
                let _ = tx.send(cdp::download());
            })
            .ok();
    }

    /// The area the page is drawn in, from a paint pass: keep the page's
    /// viewport matched to it, and free textures of replaced frames.
    fn place(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        self.surface = bounds;
        let Some(page) = &self.tab.page else { return };
        fit(page, bounds, window.scale_factor(), &mut self.tab.metrics, &mut self.tab.casting);
    }

    /// Like `place`, for DevTools' area.
    fn place_devtools(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        let d = &mut self.devtools;
        for old in d.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        d.surface = bounds;
        let Some(page) = &d.page else { return };
        fit(page, bounds, window.scale_factor(), &mut d.metrics, &mut d.casting);
    }

    /// Stop streaming frames while the panel isn't showing.
    pub fn hide(&mut self) {
        if self.tab.casting {
            if let Some(p) = &self.tab.page {
                p.send("Page.stopScreencast", json!({}));
            }
            self.tab.casting = false;
        }
        if self.devtools.casting {
            if let Some(p) = &self.devtools.page {
                p.send("Page.stopScreencast", json!({}));
            }
            self.devtools.casting = false;
        }
        self.menu = None;
    }

    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.lock().unwrap().take()
    }

    /// A point in the window → the page's CSS pixels.
    fn page_point(&self, p: gpui::Point<Pixels>) -> (f64, f64) {
        (f64::from(p.x - self.surface.origin.x), f64::from(p.y - self.surface.origin.y))
    }

    fn mouse(&mut self, kind: &str, pos: gpui::Point<Pixels>, button: Option<MouseButton>, clicks: usize, m: &gpui::Modifiers) {
        if let Some(page) = &self.tab.page {
            let event = mouse_event(self.surface.origin, self.held, kind, pos, button, clicks, m);
            if kind == "mouseReleased" && button == Some(MouseButton::Right) && !self.tab.url.is_empty() {
                self.menu = None;
                self.request_menu(page, event, pos);
            } else {
                page.send("Input.dispatchMouseEvent", event);
            }
        }
    }

    fn devtools_mouse(&mut self, kind: &str, pos: gpui::Point<Pixels>, button: Option<MouseButton>, clicks: usize, m: &gpui::Modifiers) {
        let d = &self.devtools;
        if let Some(page) = &d.page {
            let event = mouse_event(d.surface.origin, d.held, kind, pos, button, clicks, m);
            page.send("Input.dispatchMouseEvent", event);
        }
    }

    /// The page keys and clipboard shortcuts go to: DevTools if it was clicked last.
    fn key_target(&self) -> Option<&Page> {
        if self.keys_to_devtools {
            self.devtools.page.as_ref()
        } else {
            self.tab.page.as_ref()
        }
    }

    /// Wait for Chromium to dispatch the right click before looking for the
    /// page's contextmenu event and whether it was cancelled.
    fn request_menu(&self, page: &Page, event: Value, pos: gpui::Point<Pixels>) {
        let (x, y) = self.page_point(pos);
        let slot = self.pending_menu.clone();
        let handle = page.handle();
        page.call("Input.dispatchMouseEvent", event, move |released| {
            if released.is_err() {
                return;
            }
            handle.call(
                "Runtime.evaluate",
                json!({"expression": menu_script(x, y), "returnByValue": true, "userGesture": true}),
                move |result| {
                    let Ok(result) = result else { return };
                    let v = &result["result"]["value"];
                    if !v.is_object() {
                        return;
                    }
                    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
                    let rect = v["rect"].as_array().filter(|r| r.len() == 4).map(|r| {
                        let n = |i: usize| r[i].as_f64().unwrap_or_default();
                        [n(0), n(1), n(2), n(3)]
                    });
                    *slot.lock().unwrap() = Some(Menu {
                        at: pos,
                        link: text("link"),
                        image: text("image"),
                        image_rect: rect,
                        editable: v["editable"].as_bool().unwrap_or_default(),
                        selection: text("selection"),
                    });
                },
            );
        });
    }

    /// Copy an image: the file itself when the page has it and it's PNG,
    /// JPEG or GIF, otherwise what's on screen.
    fn copy_image(&self, src: String, rect: Option<[f64; 4]>) {
        let Some(page) = &self.tab.page else { return };
        let slot = self.copied_image.clone();
        if let Some(data) = src.strip_prefix("data:").and_then(|d| d.split_once(";base64,")).map(|(_, b)| b) {
            if let Some(img) = base64_bytes(data).and_then(clipboard_image) {
                *slot.lock().unwrap() = Some(img);
                return;
            }
        }
        let handle = page.handle();
        page.call("Page.getResourceContent", json!({"frameId": page.target, "url": src}), move |r| {
            let bytes = r.ok().and_then(|v| {
                let c = v["content"].as_str()?;
                if v["base64Encoded"].as_bool() == Some(true) { base64_bytes(c) } else { Some(c.as_bytes().to_vec()) }
            });
            if let Some(img) = bytes.and_then(clipboard_image) {
                *slot.lock().unwrap() = Some(img);
                return;
            }
            let Some([x, y, w, h]) = rect.filter(|r| r[2] >= 1. && r[3] >= 1.) else { return };
            handle.call(
                "Page.captureScreenshot",
                json!({"format": "png", "clip": {"x": x, "y": y, "width": w, "height": h, "scale": 1}}),
                move |r| {
                    if let Some(b) = r.ok().and_then(|v| v["data"].as_str().and_then(base64_bytes)) {
                        *slot.lock().unwrap() = Some(gpui::Image::from_bytes(gpui::ImageFormat::Png, b));
                    }
                },
            );
        });
    }

    /// Open DevTools under the page; with `reveal`, select the element last right-clicked.
    fn inspect(&mut self, reveal: bool) {
        let Some(page) = &self.tab.page else { return };
        if reveal {
            let slot = self.devtools.reveal.clone();
            let handle = page.handle();
            page.call("Runtime.evaluate", json!({"expression": "window.__gxContextElement"}), move |r| {
                let Some(id) = r.ok().and_then(|v| v["result"]["objectId"].as_str().map(str::to_string)) else { return };
                handle.call("DOM.describeNode", json!({"objectId": id}), move |r| {
                    if let Some(node) = r.ok().and_then(|v| v["node"]["backendNodeId"].as_i64()) {
                        *slot.lock().unwrap() = Some(node);
                    }
                });
            });
            self.devtools.reveal_tries = 0;
            self.devtools.next_reveal = None;
        }
        self.devtools.open = true;
        if self.devtools.page.is_some() || self.devtools.starting.is_some() {
            return;
        }
        self.devtools.error = None;
        let url = page.devtools_url();
        let scale = if self.scale > 0. { self.scale } else { 2. };
        let (tx, rx) = mpsc::channel();
        self.devtools.starting = Some(rx);
        std::thread::Builder::new()
            .name("gx-devtools-start".into())
            .spawn(move || {
                let _ = tx.send(cdp::open_page(&url, scale));
            })
            .ok();
    }

    pub fn close_devtools(&mut self) {
        // Dropping the page closes it; DevTools loads afresh next time.
        self.devtools = Devtools::default();
        self.keys_to_devtools = false;
    }

    /// DevTools' frames, its start, and selecting an element in it.
    fn drain_devtools(&mut self) -> bool {
        let mut changed = false;
        let d = &mut self.devtools;
        if let Some(rx) = &d.starting {
            match rx.try_recv() {
                Ok(Ok(page)) => {
                    page.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true}));
                    // Match gx's light panel.
                    page.send("Emulation.setEmulatedMedia", json!({"features": [{"name": "prefers-color-scheme", "value": "light"}]}));
                    d.starting = None;
                    d.page = Some(page);
                    d.metrics = None;
                    d.casting = false;
                    changed = true;
                }
                Ok(Err(e)) => {
                    d.starting = None;
                    d.error = Some(match e {
                        StartError::NoBrowser => "DevTools needs Chromium.".into(),
                        StartError::Failed(e) => format!("Couldn't open DevTools: {e}"),
                    });
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => d.starting = None,
            }
        }
        let Some(page) = &d.page else { return changed };
        for (method, _) in page.events() {
            if method == "gx.closed" {
                d.page = None;
                d.error = Some("DevTools closed.".into());
                return true;
            }
        }
        if let Some(f) = page.take_frame() {
            if let Some(old) = d.frame.replace(f.image) {
                d.retired.push(old);
            }
            changed = true;
        }
        let node = *d.reveal.lock().unwrap();
        let now = Instant::now();
        if let Some(node) = node {
            if !d.revealing.load(Ordering::Relaxed) && d.next_reveal.is_none_or(|t| now >= t) {
                if d.reveal_tries >= 40 {
                    *d.reveal.lock().unwrap() = None;
                } else {
                    d.reveal_tries += 1;
                    d.next_reveal = Some(now + Duration::from_millis(250));
                    d.revealing.store(true, Ordering::Relaxed);
                    let (slot, busy) = (d.reveal.clone(), d.revealing.clone());
                    page.call(
                        "Runtime.evaluate",
                        json!({"expression": reveal_script(node), "awaitPromise": true, "returnByValue": true}),
                        move |r| {
                            if r.is_ok_and(|v| v["result"]["value"] == "ok") {
                                let mut s = slot.lock().unwrap();
                                if *s == Some(node) {
                                    *s = None;
                                }
                            }
                            busy.store(false, Ordering::Relaxed);
                        },
                    );
                }
            }
        }
        changed
    }

    /// Ask the page what cursor belongs under the mouse, at most every 80ms.
    fn sample_cursor(&mut self, pos: gpui::Point<Pixels>) {
        let now = Instant::now();
        if self.last_hover.is_some_and(|t| now - t < Duration::from_millis(80)) {
            return;
        }
        self.last_hover = Some(now);
        let Some(page) = &self.tab.page else { return };
        let (x, y) = self.page_point(pos);
        let slot = self.hover_cursor.clone();
        page.eval(
            &format!(
                "(() => {{ const e = document.elementFromPoint({x}, {y}); if (!e) return ''; const c = getComputedStyle(e).cursor;\
                   if (c !== 'auto') return c; return (e.isContentEditable || e.tagName === 'INPUT' || e.tagName === 'TEXTAREA') ? 'text' : ''; }})()"
            ),
            move |raw| *slot.lock().unwrap() = browser_mcp::decode(&raw),
        );
    }

    fn cursor(&self) -> CursorStyle {
        match self.hover_cursor.lock().unwrap().as_str() {
            "pointer" => CursorStyle::PointingHand,
            "text" | "vertical-text" => CursorStyle::IBeam,
            "crosshair" => CursorStyle::Crosshair,
            "grab" => CursorStyle::OpenHand,
            "grabbing" => CursorStyle::ClosedHand,
            "not-allowed" | "no-drop" => CursorStyle::OperationNotAllowed,
            "ew-resize" | "col-resize" | "e-resize" | "w-resize" => CursorStyle::ResizeLeftRight,
            "ns-resize" | "row-resize" | "n-resize" | "s-resize" => CursorStyle::ResizeUpDown,
            _ => CursorStyle::Arrow,
        }
    }

    /// Copy (or cut) the page's selection to gx's clipboard.
    fn copy_selection(&self, cut: bool) {
        let Some(page) = self.key_target() else { return };
        let slot = self.copied.clone();
        page.eval(&selection_script(cut), move |raw| {
            let text = browser_mcp::decode(&raw);
            if !text.is_empty() && !text.starts_with("Error:") {
                *slot.lock().unwrap() = Some(text);
            }
        });
    }

    fn page_ready(&self) -> bool {
        self.open && self.page_focused && self.tab.page.is_some()
    }
}

/// A console argument as text.
fn remote_text(o: &Value) -> String {
    match &o["value"] {
        Value::String(s) => s.clone(),
        Value::Null => o["description"].as_str().unwrap_or(o["type"].as_str().unwrap_or_default()).to_string(),
        v => v.to_string(),
    }
}

/// "example.com" → https, "localhost:3000" → http, anything with spaces or
/// no dot → a web search.
pub fn normalize(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return String::new();
    }
    if s.contains("://") || s.starts_with("about:") || s.starts_with("data:") {
        return s.to_string();
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or(s);
    let local = host.starts_with("localhost") || host.starts_with("127.0.0.1") || host.starts_with("0.0.0.0") || host.ends_with(".local");
    if local {
        return format!("http://{s}");
    }
    if !s.contains(' ') && host.contains('.') && !host.ends_with('.') {
        return format!("https://{s}");
    }
    search_url(s)
}

/// A web search for `q`.
fn search_url(q: &str) -> String {
    let q: String = q
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://duckduckgo.com/?q={q}")
}

/// Share of the window the panel takes, in unscaled points.
pub fn panel_width(window_w: f32) -> f32 {
    (window_w * 0.48).clamp(380., 820.)
}

impl Gx {
    pub fn set_agent_browser_paused(&mut self, paused: bool) {
        self.browser.agent_paused = paused;
        if let Some(server) = &self.browser_mcp { server.pause_browser(paused); }
        if paused { self.browser.cancel_calls("Browser control is with the user"); }
    }

    pub fn reset_browser_session(&mut self) {
        self.browser.cancel_calls("The conversation has changed");
        let scale = self.browser.scale;
        self.browser.hide();
        self.browser = Browser { scale, ..Browser::default() };
        if let Some(server) = &self.browser_mcp { server.new_session(self.builtin_browser_on()); }
    }

    pub fn toggle_browser(&mut self) {
        if self.browser.open {
            self.close_browser();
        } else {
            self.open_browser(None);
        }
    }

    pub fn open_browser(&mut self, url: Option<&str>) {
        self.make_room(crate::docks::Tool::Browser);
        self.browser.open = true;
        match url {
            Some(u) => self.browser.go(u),
            None if self.browser.tab.url.is_empty() => {
                self.browser.editing_address = true;
                self.browser.address.set_text("");
            }
            None => {}
        }
    }

    pub fn close_browser(&mut self) {
        self.browser.open = false;
        self.browser.editing_address = false;
        self.browser.hide();
        self.browser.release_focus();
    }

    /// Keys while the page has focus. Named keys and shortcuts go to the page
    /// here; typed text arrives through the input handler
    /// (`browser_insert_text`), so dead keys and IMEs compose first.
    pub fn browser_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.settings || self.browser.tab.dialog.is_some() || !self.browser.page_ready() {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        if self.browser.menu.is_some() && key == "escape" {
            self.browser.menu = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // ⌥⌘I (Ctrl+Shift+I elsewhere) toggles DevTools, as in Chrome.
        let devtools_keys = if cfg!(target_os = "macos") { m.platform && m.alt } else { m.control && m.shift };
        if devtools_keys && key == "i" {
            if self.browser.devtools.open {
                self.browser.close_devtools();
            } else {
                self.browser.inspect(false);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let clip = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if clip && !m.alt {
            match key {
                "c" if !m.shift => {
                    self.browser.copy_selection(false);
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    self.browser.copy_selection(true);
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    self.browser_paste(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        let Some(page) = self.browser.key_target() else { return };
        let bits = cdp::modifier_bits(&m);
        if m.platform {
            // ⌘ editing keys; other ⌘ shortcuts stay gx's.
            if let Some(def) = cdp::key_def(key, m.shift).filter(|d| cdp::mac_command(bits, &d.key).is_some()) {
                cdp::press(page, bits, &shortcut(def));
                cx.stop_propagation();
            }
            return;
        }
        let named = key.chars().count() > 1 && key != "space";
        if named {
            if let Some(def) = cdp::key_def(key, m.shift) {
                let def = if m.control || m.alt { shortcut(def) } else { def };
                cdp::press(page, bits, &def);
                cx.stop_propagation();
            }
            return;
        }
        // Control (and Alt without a character of its own) make a shortcut, not typing.
        if m.control || (m.alt && ks.key_char.is_none()) {
            if let Some(c) = key.chars().next() {
                cdp::press(page, bits, &shortcut(cdp::char_def(c, m.shift)));
                cx.stop_propagation();
            }
        }
    }

    /// Text from the platform input handler (typing, IME commits). True if
    /// the page took it.
    pub fn browser_insert_text(&mut self, text: &str) -> bool {
        if self.palette.is_some() || self.settings || self.browser.tab.dialog.is_some() || !self.browser.page_ready() {
            return false;
        }
        let Some(page) = self.browser.key_target() else { return false };
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => cdp::press(page, 0, &cdp::char_def(c, false)),
            (Some(_), Some(_)) => page.send("Input.insertText", json!({"text": text})),
            _ => {}
        }
        true
    }

    fn browser_paste(&mut self, cx: &mut Context<Self>) {
        if let (Some(text), Some(page)) = (cx.read_from_clipboard().and_then(|c| c.text()), self.browser.key_target()) {
            page.send("Input.insertText", json!({"text": text}));
        }
    }

    fn browser_menu_act(&mut self, act: MenuAct, cx: &mut Context<Self>) {
        self.browser.menu = None;
        self.browser.keys_to_devtools = false;
        match act {
            MenuAct::Open(url) => self.browser.go(&url),
            MenuAct::OpenOutside(url) => cx.open_url(&url),
            MenuAct::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            MenuAct::CopyImage(src, rect) => self.browser.copy_image(src, rect),
            MenuAct::Cut => self.browser.copy_selection(true),
            MenuAct::Paste => self.browser_paste(cx),
            MenuAct::SelectAll => self.browser.run("document.execCommand('selectAll')"),
            MenuAct::Search(q) => self.browser.go(&search_url(&q)),
            MenuAct::Back => self.browser.back(),
            MenuAct::Forward => self.browser.forward(),
            MenuAct::Reload => self.browser.reload(),
            MenuAct::Inspect => self.browser.inspect(true),
        }
        cx.notify();
    }

    /// The right-click menu, placed at the click inside the page area.
    fn render_page_menu(&self, menu: &Menu, cx: &mut Context<Self>) -> AnyElement {
        let mut groups: Vec<Vec<(&'static str, MenuAct)>> = Vec::new();
        if !menu.link.is_empty() {
            groups.push(vec![
                ("Open Link", MenuAct::Open(menu.link.clone())),
                ("Open Link in Default Browser", MenuAct::OpenOutside(menu.link.clone())),
                ("Copy Link Address", MenuAct::CopyText(menu.link.clone())),
            ]);
        }
        if !menu.image.is_empty() {
            groups.push(vec![
                ("Open Image", MenuAct::Open(menu.image.clone())),
                ("Open Image in Default Browser", MenuAct::OpenOutside(menu.image.clone())),
                ("Copy Image", MenuAct::CopyImage(menu.image.clone(), menu.image_rect)),
                ("Copy Image Address", MenuAct::CopyText(menu.image.clone())),
            ]);
        }
        let selected = !menu.selection.trim().is_empty();
        if menu.editable {
            let mut g = Vec::new();
            if selected {
                g.push(("Cut", MenuAct::Cut));
                g.push(("Copy", MenuAct::CopyText(menu.selection.clone())));
            }
            g.push(("Paste", MenuAct::Paste));
            g.push(("Select All", MenuAct::SelectAll));
            groups.push(g);
        } else if selected {
            groups.push(vec![("Copy", MenuAct::CopyText(menu.selection.clone())), ("Search the Web", MenuAct::Search(menu.selection.trim().to_string()))]);
        }
        if groups.is_empty() {
            groups.push(vec![
                ("Back", MenuAct::Back),
                ("Forward", MenuAct::Forward),
                ("Reload", MenuAct::Reload),
                ("Copy Page Address", MenuAct::CopyText(self.browser.tab.url.clone())),
            ]);
        }
        groups.push(vec![("Inspect", MenuAct::Inspect)]);

        let rows: usize = groups.iter().map(Vec::len).sum();
        let (w, h) = (236., rows as f32 * 29. + (groups.len() - 1) as f32 * 9. + 14.);
        let area = self.browser.surface;
        let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
        let (mut x, mut y) = (f32::from(menu.at.x - area.origin.x), f32::from(menu.at.y - area.origin.y));
        if x + w > aw - 4. {
            x = (x - w).max(4.);
        }
        if y + h > ah - 4. {
            y = (y - h).max(4.);
        }
        let mut panel = crate::menu_panel()
            .id("browser-menu")
            .w(px(w))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.browser.menu = None;
                cx.notify();
            }));
        let mut n = 0u64;
        for (i, group) in groups.into_iter().enumerate() {
            if i > 0 {
                panel = panel.child(div().h(px(1.)).mx_1().my_1().bg(rgba(0x0000000f)));
            }
            for (label, act) in group {
                n += 1;
                panel = panel.child(
                    crate::menu_row(gpui::ElementId::NamedInteger("browser-menu".into(), n), false)
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| this.browser_menu_act(act.clone(), cx))),
                );
            }
        }
        div().absolute().left(px(x)).top(px(y)).child(panel).into_any_element()
    }

    /// DevTools docked under the page.
    fn render_devtools(&self, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.browser.devtools;
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, window, cx| {
                view.update(cx, |this, _| this.browser.place_devtools(bounds, window));
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let mut area = div().id("devtools-page").relative().flex_1().min_h_0().bg(rgb(0xffffff)).child(surface);
        if let Some(frame) = &d.frame {
            area = area.child(img(ImageSource::Render(frame.clone())).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Fill));
        }
        let note = d.error.clone().or_else(|| (d.frame.is_none()).then(|| "Opening DevTools…".to_string()));
        if let Some(note) = note {
            area = area.child(div().absolute().top(px(14.)).left(px(14.)).text_size(px(12.5)).text_color(rgb(FAINT)).child(note));
        }
        if d.page.is_some() {
            area = area
                .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.set_agent_browser_paused(true);
                    window.focus(&this.focus);
                    this.browser.page_focused = true;
                    this.browser.keys_to_devtools = true;
                    this.browser.editing_address = false;
                    this.browser.menu = None;
                    this.bench.blur();
                    this.browser.devtools.held = Some(ev.button);
                    this.browser.devtools_mouse("mousePressed", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, _| {
                    this.browser.devtools_mouse("mouseMoved", ev.position, ev.pressed_button, 0, &ev.modifiers);
                }))
                .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, _| {
                    let d = &this.browser.devtools;
                    if let Some(page) = &d.page {
                        send_wheel(page, d.surface.origin, ev);
                    }
                }));
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                let up = move |this: &mut Gx, ev: &MouseUpEvent, _: &mut Window, _: &mut Context<Gx>| {
                    if this.browser.devtools.held.take().is_some() {
                        this.browser.devtools_mouse("mouseReleased", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                    }
                };
                area = area.on_mouse_up(button, cx.listener(up)).on_mouse_up_out(button, cx.listener(up));
            }
        }
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.))
            .pl_3()
            .pr_1()
            .flex_none()
            .border_b_1()
            .border_color(rgba(0x0000000f))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .child("DevTools")
            .child(
                div()
                    .id("devtools-close")
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .cursor_pointer()
                    .child(gpui::svg().path("icons/close.svg").size(px(12.)).text_color(rgb(MUTED)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.browser.close_devtools();
                        cx.notify();
                    })),
            );
        div()
            .id("devtools")
            .flex_none()
            .h(relative(0.45))
            .mx_3()
            .mb_3()
            .flex()
            .flex_col()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(rgba(0x0000000f))
            .child(header)
            .child(area)
            .into_any_element()
    }

    pub fn browser_has_focus(&self) -> bool {
        self.palette.is_none() && !self.settings && self.browser.tab.dialog.is_none() && self.browser.page_ready()
    }

    fn render_browser_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.browser.tabs.is_empty() { return None; }
        let b = &self.browser;
        let title = |tab: &Tab| if !tab.title.is_empty() { tab.title.clone() } else if !tab.url.is_empty() { tab.url.clone() } else { "New tab".into() };
        let mut row = div().flex().gap_1().px_3().pb_2().text_size(px(11.)).overflow_hidden();
        for (index, tab) in b.tabs.iter().enumerate() {
            row = row.child(div().id(("browser-tab", index)).px_2().py_1().max_w(px(140.)).overflow_hidden()
                .whitespace_nowrap().text_ellipsis().rounded_md().cursor_pointer().text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(HOVER_BG))).child(title(tab))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_agent_browser_paused(true);
                    this.browser.switch_tab(index); cx.notify();
                })));
        }
        row = row.child(div().px_2().py_1().rounded_md().bg(rgb(HOVER_BG)).flex().gap_2().min_w_0()
            .child(div().max_w(px(140.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(title(&b.tab)))
            .child(div().id("close-browser-tab").cursor_pointer().child("×")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_agent_browser_paused(true);
                    this.browser.close_tab(); cx.notify();
                }))));
        Some(row.into_any_element())
    }

    /// `inset`: leave room for the top bar (in the left and right docks).
    pub fn render_browser(&self, width: f32, inset: bool, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.browser;
        let icon = |id: &'static str, path: &'static str| {
            div()
                .id(id)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor_pointer()
                .child(gpui::svg().path(path).size(px(15.)).text_color(rgb(MUTED)))
        };
        let address = PromptElement {
            view: cx.entity(),
            placeholder: "Search or enter an address".into(),
            width: px((width - 260.).max(60.)),
            caret_on: self.caret_on && b.editing_address,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.browser.address,
            pick_mut: |g: &mut Gx| &mut g.browser.address,
            takes_input: b.editing_address && self.palette.is_none(),
        };
        let field = div()
            .id("address")
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px_2p5()
            .flex()
            .items_center()
            .gap_2()
            .rounded_lg()
            .bg(rgb(if b.editing_address { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_address { 0xcfcfd4 } else { 0xebebef }))
            .overflow_hidden()
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(13.))
            .line_height(relative(1.4))
            .text_color(rgb(if b.editing_address { INK } else { BODY }))
            .child(gpui::svg().path("icons/globe.svg").size(px(14.)).flex_none().text_color(rgb(FAINT)))
            .child(address)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.set_agent_browser_paused(true);
                    this.browser.release_focus();
                    this.bench.blur();
                    if !this.browser.editing_address {
                        this.browser.editing_address = true;
                        this.browser.address.select_all();
                    }
                    this.touch_caret();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let toolbar = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(48.))
            .px_3()
            .flex_none()
            .child(self.tool_grip(crate::docks::Tool::Browser))
            .child(icon("browser-back", "icons/back.svg").on_click(cx.listener(|this, _, _, _| this.browser.back())))
            .child(
                icon("browser-reload", if b.tab.loading { "icons/close.svg" } else { "icons/reload.svg" }).on_click(cx.listener(|this, _, _, cx| {
                    if this.browser.tab.loading {
                        this.browser.stop();
                    } else {
                        this.browser.reload()
                    }
                    cx.notify();
                })),
            )
            .child(field)
            .child(
                div().id("browser-control").px_2().py_1().rounded_md().text_size(px(11.))
                    .text_color(rgb(BODY)).hover(|style| style.bg(rgb(HOVER_BG))).cursor_pointer()
                    .child(if b.agent_paused { "Resume agent" } else { "Take over" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_agent_browser_paused(!this.browser.agent_paused);
                        cx.notify();
                    })),
            )
            .child(icon("browser-close", "icons/close.svg").on_click(cx.listener(|this, _, _, cx| {
                this.close_browser();
                cx.notify();
            })));

        // The page is a picture Chromium streams; gx's own menus simply draw on top.
        // A blank page would be a white slab in dark mode; show the hint instead.
        let showing = b.tab.frame.is_some() && !b.tab.url.is_empty();
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, window, cx| {
                view.update(cx, |this, cx| {
                    this.browser.place(bounds, window);
                    if this.browser_has_focus() {
                        window.handle_input(&this.focus, ElementInputHandler::new(bounds, view.clone()), cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let mut content = div()
            .id("browser-page")
            .relative()
            .flex_1()
            .min_h_0()
            .mx_3()
            .mb_3()
            .rounded_lg()
            .overflow_hidden()
            .when(showing, |d| d.bg(gpui::rgb(0xffffff)))
            .border_1()
            .border_color(rgba(0x0000000f))
            .cursor(if b.tab.page.is_some() && !b.tab.url.is_empty() { b.cursor() } else { CursorStyle::Arrow })
            .child(surface);
        if let (Some(frame), true) = (&b.tab.frame, showing) {
            content = content.child(img(ImageSource::Render(frame.clone())).absolute().top_0().left_0().size_full().rounded_lg().object_fit(ObjectFit::Fill));
        }
        if b.tab.page.is_some() {
            content = content
                .on_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.set_agent_browser_paused(true);
                    window.focus(&this.focus);
                    this.browser.page_focused = true;
                    this.browser.keys_to_devtools = false;
                    this.browser.editing_address = false;
                    this.browser.menu = None;
                    this.bench.blur();
                    this.browser.held = Some(ev.button);
                    this.browser.mouse("mousePressed", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    this.browser.mouse("mouseMoved", ev.position, ev.pressed_button, 0, &ev.modifiers);
                    this.browser.sample_cursor(ev.position);
                    cx.notify();
                }))
                .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                    this.set_agent_browser_paused(true);
                    if this.browser.menu.take().is_some() {
                        cx.notify();
                    }
                    if let Some(page) = &this.browser.tab.page {
                        send_wheel(page, this.browser.surface.origin, ev);
                    }
                }));
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                let up = move |this: &mut Gx, ev: &MouseUpEvent, _: &mut Window, _: &mut Context<Gx>| {
                    if this.browser.held.is_some() {
                        this.browser.held = None;
                        this.browser.mouse("mouseReleased", ev.position, Some(ev.button), ev.click_count, &ev.modifiers);
                    }
                };
                content = content.on_mouse_up(button, cx.listener(up)).on_mouse_up_out(button, cx.listener(up));
            }
        }
        if let Some(dialog) = &b.tab.dialog {
            let mut card = div().id("browser-dialog").absolute().inset_0().flex().items_center().justify_center()
                .bg(rgba(0x00000044))
                .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.stop_propagation()));
            let mut body = div().w_full().mx_4().max_w(px(420.)).p_4().rounded_lg().bg(rgb(0xffffff))
                .flex().flex_col().gap_3().text_size(px(13.)).text_color(rgb(BODY))
                .child(dialog.message.clone());
            if dialog.kind == "prompt" {
                body = body.child(div().h(px(34.)).px_2().border_1().border_color(rgb(FAINT)).rounded_md().child(PromptElement {
                    view: cx.entity(), placeholder: "".into(), width: px((width - 100.).min(380.)),
                    caret_on: self.caret_on, caret: rgb(ACCENT).into(), selection: rgba(0x4a6cf733).into(),
                    placeholder_color: rgb(FAINT).into(), chips: Vec::new(),
                    pick: |g: &Gx| &g.browser.tab.dialog.as_ref().unwrap().prompt,
                    pick_mut: |g: &mut Gx| g.browser.dialog_prompt_mut(),
                    takes_input: self.palette.is_none() && !self.settings,
                }));
            }
            let button = |id: &'static str, label: &'static str| div().id(id).px_3().py_1().rounded_md()
                .bg(rgb(HOVER_BG)).cursor_pointer().child(label);
            let mut actions = div().flex().justify_end().gap_2();
            if dialog.kind != "alert" {
                actions = actions.child(button("dialog-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.browser.dismiss_dialog(); cx.notify();
                })));
            }
            actions = actions.child(button("dialog-accept", "OK").on_click(cx.listener(|this, _, _, cx| {
                this.browser.confirm_dialog(); cx.notify();
            })));
            body = body.child(actions);
            card = card.child(body);
            content = content.child(card);
        }
        if let Some(menu) = &b.menu {
            content = content.child(self.render_page_menu(menu, cx));
        }
        if let Some(e) = &b.error {
            let mut note = div().absolute().top(px(20.)).left(px(20.)).right(px(20.)).flex().flex_col().items_start().gap_2().text_size(px(12.5)).text_color(rgb(MUTED)).child(e.clone());
            if b.no_browser && cdp::can_download() {
                note = note.child(
                    div()
                        .id("browser-download")
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(ACCENT))
                        .text_color(rgb(0xffffff))
                        .cursor_pointer()
                        .child("Download Chromium (about 100 MB)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser.download();
                            cx.notify();
                        })),
                );
            }
            content = content.child(note);
        } else if b.downloading.is_some() {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).text_size(px(12.5)).text_color(rgb(MUTED)).child("Downloading Chromium…"));
        } else if b.tab.url.is_empty() {
            content = content.child(
                div()
                    .absolute()
                    .top(px(28.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("Type an address or search above, or click a link in a reply"),
            );
        } else if b.tab.page.is_none() || b.tab.frame.is_none() {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).text_size(px(12.5)).text_color(rgb(FAINT)).child("Starting the browser…"));
        }
        div()
            .id("browser")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .when(inset, |d| d.pt(px(38.)))
            .child(toolbar)
            .children(self.render_browser_tabs(cx))
            .children(b.notice.clone().map(|n| {
                div()
                    .id("browser-notice")
                    .mx_3()
                    .mb_2()
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .bg(rgb(0xf5f5f7))
                    .text_size(px(12.))
                    .text_color(rgb(BODY))
                    .cursor_pointer()
                    .child(n)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.browser.notice = None;
                        cx.notify();
                    }))
            }))
            .child(content)
            .when(b.devtools.open, |d| d.child(self.render_devtools(cx)))
            .into_any_element()
    }
}

/// A key press as a shortcut: the same key, typing nothing.
pub(crate) fn shortcut(mut def: cdp::KeyDef) -> cdp::KeyDef {
    def.text = None;
    def
}

/// Put text the page copied on the clipboard.
pub fn deliver_copied(gx: &mut Gx, cx: &mut Context<Gx>) {
    if let Some(text) = gx.browser.take_copied() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    if let Some(image) = gx.browser.copied_image.lock().unwrap().take() {
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The debugging tools against a real Chromium: console, network with a
    /// response body, what an action changed, awaited eval and screenshots.
    #[test]
    #[ignore]
    fn agent_debug_tools_on_a_real_page() {
        use base64::Engine;
        let _turn = cdp::live_test();
        let mut b = Browser::default();
        let call = |b: &mut Browser, tool: &str, args: Value| -> Result<String, String> {
            let (tx, rx) = mpsc::channel();
            b.enqueue(vec![Call { tool: tool.into(), args, reply: tx, cancelled: Arc::new(AtomicBool::new(false)) }]);
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                b.ensure_at(2.);
                b.drain();
                b.service();
                if let Ok(r) = rx.try_recv() {
                    return r;
                }
                assert!(Instant::now() < end, "{tool} didn't answer");
                std::thread::sleep(Duration::from_millis(16));
            }
        };
        let html = "<h1 id=h>Hi</h1><button style='width:120px;height:40px' onclick=\"console.warn('clicked warn'); \
                    fetch('/api/data?x=1').then(r => r.text()).then(t => h.dataset.got = t.length); \
                    fetch('http://127.0.0.1:9/nope').catch(() => {})\">Go</button><script>console.log('hello log')</script>";
        let site = TestSite::new(html);
        call(&mut b, "browser_open", json!({"url": site.url})).unwrap();

        let console = call(&mut b, "browser_console", json!({})).unwrap();
        assert!(console.contains("log [console] hello log"), "{console}");
        assert_eq!(call(&mut b, "browser_console", json!({"only_new": true})).unwrap(), "Nothing new in the console");

        let found = call(&mut b, "browser_find", json!({})).unwrap();
        let go: u64 = found.lines().find(|l| l.contains("Go")).map(|l| l[1..l.find(']').unwrap()].parse().unwrap()).unwrap();
        let clicked = call(&mut b, "browser_click", json!({"ref": go})).unwrap();
        println!("{clicked}");
        assert!(clicked.contains("Page errors and warnings since:") && clicked.contains("clicked warn"), "{clicked}");
        assert!(clicked.contains("127.0.0.1:9/nope") && clicked.contains("FAILED"), "{clicked}");

        let warned = call(&mut b, "browser_console", json!({"only_new": true, "level": "warning"})).unwrap();
        assert!(warned.contains("warning [console] clicked warn"), "{warned}");

        let api = call(&mut b, "browser_network", json!({"filter": "/api/data"})).unwrap();
        println!("{api}");
        let line = api.lines().find(|l| l.contains("/api/data?x=1")).unwrap_or_else(|| panic!("{api}"));
        assert!(line.contains("→ 200"), "{line}");
        let id: u64 = line[1..line.find(' ').unwrap()].parse().unwrap();
        let body = call(&mut b, "browser_network", json!({"id": id})).unwrap();
        assert!(body.contains("<h1 id=h>Hi</h1>"), "{body}");
        let failed = call(&mut b, "browser_network", json!({"failed_only": true})).unwrap();
        assert!(failed.contains("127.0.0.1:9/nope") && !failed.contains("/api/data"), "{failed}");

        let awaited = call(&mut b, "browser_eval", json!({"expression": "new Promise(r => setTimeout(() => r(6 * 7), 50))"})).unwrap();
        assert_eq!(awaited, "42");
        let element = call(&mut b, "browser_eval", json!({"expression": "document.querySelector('h1')"})).unwrap();
        assert!(element.starts_with("<h1"), "{element}");
        let thrown = call(&mut b, "browser_eval", json!({"expression": "Promise.reject(new Error('nope'))"}));
        assert!(thrown.as_ref().is_err_and(|e| e.contains("nope")), "{thrown:?}");

        let size = |shot: &str| {
            let (mime, caption, data) = browser_mcp::parse_image_reply(shot).unwrap_or_else(|| panic!("not an image: {shot:.200}"));
            assert_eq!(mime, "image/jpeg");
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
            let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).unwrap();
            println!("{caption}: {}x{}", img.width(), img.height());
            (img.width(), img.height())
        };
        let (w, h) = size(&call(&mut b, "browser_screenshot", json!({})).unwrap());
        assert!(w > 200 && w <= 1600 && h > 100, "{w}x{h}");
        let (bw, bh) = size(&call(&mut b, "browser_screenshot", json!({"ref": go})).unwrap());
        assert!((110..=130).contains(&bw) && (30..=50).contains(&bh), "button shot {bw}x{bh}");
        assert!(call(&mut b, "browser_screenshot", json!({"ref": 99999})).is_err());
        b.tab.page = None;
        cdp::shutdown();
    }

    struct TestSite {
        url: String,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestSite {
        fn new(html: &str) -> Self {
            let body = html.as_bytes().to_vec();
            Self::with_response(move |_| ("text/html", body.clone()))
        }

        fn with_response(response: impl Fn(&str) -> (&'static str, Vec<u8>) + Send + 'static) -> Self {
            use std::io::{BufRead, BufReader, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            listener.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let thread = std::thread::spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            // Winsock can inherit the listener's nonblocking mode.
                            stream.set_nonblocking(false).unwrap();
                            stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                            let mut reader = BufReader::new(&mut stream);
                            let mut request = String::new();
                            if !matches!(reader.read_line(&mut request), Ok(n) if n > 0) {
                                continue;
                            }
                            // Drain the request before closing the connection. Closing
                            // with unread bytes can reset the connection on Windows.
                            let mut header = String::new();
                            while matches!(reader.read_line(&mut header), Ok(n) if n > 0) && header != "\r\n" {
                                header.clear();
                            }
                            if header != "\r\n" {
                                continue;
                            }

                            let (content_type, body) = response(&request);
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            ).and_then(|()| stream.write_all(&body));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("{error}"),
                    }
                }
            });
            Self { url, stop, thread: Some(thread) }
        }
    }

    impl Drop for TestSite {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.thread.take().unwrap().join().unwrap();
        }
    }

    fn queue(b: &mut Browser, tool: &str, args: Value) -> mpsc::Receiver<Result<String, String>> {
        let (reply, result) = mpsc::channel();
        b.enqueue(vec![Call { tool: tool.into(), args, reply, cancelled: Arc::new(AtomicBool::new(false)) }]);
        result
    }

    fn spin(b: &mut Browser, done: impl Fn(&Browser) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            b.ensure_at(2.);
            b.drain();
            b.service();
            if done(b) { return; }
            assert!(Instant::now() < deadline, "Browser state did not settle, URL {}, loading {}", b.tab.url, b.tab.loading);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn receive(b: &mut Browser, result: mpsc::Receiver<Result<String, String>>) -> Result<String, String> {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            b.ensure_at(2.);
            b.drain();
            b.service();
            if let Ok(result) = result.try_recv() { return result; }
            assert!(Instant::now() < deadline, "Browser tool did not answer");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn invoke(b: &mut Browser, tool: &str, args: Value) -> Result<String, String> {
        let result = queue(b, tool, args);
        receive(b, result)
    }

    fn ref_of(found: &str, label: &str) -> u64 {
        let line = found.lines().find(|line| line.contains(label)).unwrap_or_else(|| panic!("{label} missing in {found}"));
        line[1..line.find(']').unwrap()].parse().unwrap()
    }

    #[test]
    #[ignore]
    fn browser_actions_are_serial_and_refs_fail_when_replaced() {
        let _turn = cdp::live_test();
        let site = TestSite::new("<input id=first placeholder=First><input id=second placeholder=Second><button id=save>Save</button>");
        let mut b = Browser::default();
        invoke(&mut b, "browser_open", json!({"url": site.url})).unwrap();
        let found = invoke(&mut b, "browser_find", json!({})).unwrap();
        let first = queue(&mut b, "browser_type", json!({"ref": ref_of(&found, "First"), "text": "Ada"}));
        let second = queue(&mut b, "browser_type", json!({"ref": ref_of(&found, "Second"), "text": "Lovelace"}));
        receive(&mut b, first).unwrap();
        receive(&mut b, second).unwrap();
        let values = invoke(&mut b, "browser_eval", json!({"expression": "[first.value, second.value]"})).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&values).unwrap(), json!(["Ada", "Lovelace"]));

        invoke(&mut b, "browser_eval", json!({"expression": "save.replaceWith(save.cloneNode(true)); 'replaced'"})).unwrap();
        let error = invoke(&mut b, "browser_click", json!({"ref": ref_of(&found, "Save")})).unwrap_err();
        assert!(error.contains("no longer on the page"), "{error}");

        let cancelled = queue(&mut b, "browser_type", json!({"ref": ref_of(&found, "First"), "text": "should not arrive"}));
        b.agent_paused = true;
        assert!(receive(&mut b, cancelled).is_err());
        b.agent_paused = false;
        assert_eq!(invoke(&mut b, "browser_eval", json!({"expression": "first.value"})).unwrap(), "Ada");
    }

    #[test]
    #[ignore]
    fn browser_navigation_reports_noops_failures_and_each_destination() {
        let _turn = cdp::live_test();
        let site = TestSite::new("<h1>Navigation</h1>");
        let mut b = Browser::default();
        invoke(&mut b, "browser_open", json!({"url": site.url})).unwrap();
        let before = Instant::now();
        let forward = invoke(&mut b, "browser_navigate", json!({"action": "forward"})).unwrap();
        assert!(forward.starts_with("No history"), "{forward}");
        assert!(before.elapsed() < Duration::from_secs(2));

        let one = format!("{}one", site.url);
        let two = format!("{}two", site.url);
        let first = queue(&mut b, "browser_open", json!({"url": one}));
        let second = queue(&mut b, "browser_open", json!({"url": two}));
        assert_eq!(receive(&mut b, first).unwrap(), format!("Loaded {one}"));
        assert_eq!(receive(&mut b, second).unwrap(), format!("Loaded {two}"));
        let fragment = format!("{two}#fragment");
        assert_eq!(invoke(&mut b, "browser_open", json!({"url": fragment})).unwrap(), format!("Loaded {fragment}"));
        let back = invoke(&mut b, "browser_navigate", json!({"action": "back"})).unwrap();
        assert_eq!(back, format!("Loaded {two}"));
        assert_eq!(invoke(&mut b, "browser_navigate", json!({"action": "reload"})).unwrap(), format!("Loaded {two}"));
        let error = invoke(&mut b, "browser_open", json!({"url": "http://127.0.0.1:1/"})).unwrap_err();
        assert!(error.contains("ERR_UNSAFE_PORT"), "{error}");
    }

    #[test]
    #[ignore]
    fn browser_dialogs_wait_for_the_user_and_contexts_are_isolated() {
        let _turn = cdp::live_test();
        let site = TestSite::new("<button onclick=\"window.answer=confirm('Continue?')\">Confirm</button>");
        let mut b = Browser::default();
        invoke(&mut b, "browser_open", json!({"url": site.url})).unwrap();
        let found = invoke(&mut b, "browser_find", json!({})).unwrap();
        let clicked = queue(&mut b, "browser_click", json!({"ref": ref_of(&found, "Confirm")}));
        spin(&mut b, |browser| browser.has_dialog());
        assert_eq!(b.tab.dialog.as_ref().unwrap().message, "Continue?");
        assert!(receive(&mut b, clicked).unwrap_err().contains("dialog"));
        b.dismiss_dialog();
        assert_eq!(invoke(&mut b, "browser_eval", json!({"expression": "window.answer"})).unwrap(), "false");

        // Open the prompt from the page so its appearance cannot cancel the
        // agent call we would otherwise use to schedule it.
        b.tab.page.as_ref().unwrap().send("Runtime.evaluate", json!({
            "expression": "window.answer = prompt('Name?', 'Default')"
        }));
        spin(&mut b, |browser| browser.has_prompt_dialog());
        b.dialog_prompt_mut().set_text("Ada");
        b.confirm_dialog();
        assert_eq!(invoke(&mut b, "browser_eval", json!({"expression": "window.answer"})).unwrap(), "Ada");

        invoke(&mut b, "browser_eval", json!({"expression": "localStorage.setItem('gx-test', 'private'); document.cookie = 'gx-test=private'; 'saved'"})).unwrap();
        let mut other = Browser::default();
        invoke(&mut other, "browser_open", json!({"url": site.url})).unwrap();
        assert_eq!(invoke(&mut other, "browser_eval", json!({"expression": "localStorage.getItem('gx-test') === null && !document.cookie.includes('gx-test')"})).unwrap(), "true");
    }

    #[test]
    #[ignore]
    fn browser_popup_preserves_opener_and_returns_when_closed() {
        let _turn = cdp::live_test();
        let site = TestSite::new("<button onclick=\"window.open('/popup', 'login')\">Sign in</button><script>window.addEventListener('message', e => { window.reply = e.data; });</script>");
        let mut b = Browser::default();
        invoke(&mut b, "browser_open", json!({"url": site.url})).unwrap();
        let found = invoke(&mut b, "browser_find", json!({})).unwrap();
        invoke(&mut b, "browser_click", json!({"ref": ref_of(&found, "Sign in")})).unwrap();
        spin(&mut b, |browser| browser.tabs.len() == 1 && browser.tab.url.ends_with("/popup"));
        assert_eq!(invoke(&mut b, "browser_eval", json!({"expression": "!!opener"})).unwrap(), "true");
        invoke(&mut b, "browser_eval", json!({"expression": "opener.postMessage('signed in', location.origin); 'sent'"})).unwrap();
        let _ = invoke(&mut b, "browser_eval", json!({"expression": "window.close(); 'closed'"}));
        spin(&mut b, |browser| browser.tabs.is_empty() && browser.tab.url == site.url);
        assert_eq!(invoke(&mut b, "browser_eval", json!({"expression": "window.reply"})).unwrap(), "signed in");
    }

    #[test]
    fn addresses() {
        assert_eq!(normalize("example.com"), "https://example.com");
        assert_eq!(normalize("localhost:3000/x"), "http://localhost:3000/x");
        assert_eq!(normalize("https://a.b/c"), "https://a.b/c");
        assert_eq!(normalize("rust gpui"), "https://duckduckgo.com/?q=rust+gpui");
        assert_eq!(normalize("hello"), "https://duckduckgo.com/?q=hello");
        assert_eq!(normalize("  "), "");
    }

    /// The right-click menu and Inspect against a real Chromium:
    /// `cargo test -- --ignored context_menu`.
    #[test]
    #[ignore]
    fn context_menu_on_a_real_page() {
        let _turn = cdp::live_test();
        // Serve the photo as a real cached resource.
        let mut jpeg = Vec::new();
        let pixels = image::RgbImage::from_pixel(40, 30, image::Rgb([0, 128, 255]));
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&pixels).unwrap();
        let served_jpeg = jpeg.clone();
        let site = TestSite::with_response(move |request| {
            if request.starts_with("GET /photo.jpg ") {
                return ("image/jpeg", served_jpeg.clone());
            }
            let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='50' height='20'%3E%3Crect width='50' height='20' fill='red'/%3E%3C/svg%3E";
            let html = format!(
                "<body style='margin:0'><a id=l href='/next'>a link</a><p id=t>plain words</p>\
                 <img id=i src='/photo.jpg' width=40 height=30><div id=own oncontextmenu='event.preventDefault()'>own menu</div>\
                 <input id=f value='field text'><div style='height:2000px'></div><img id=s src=\"{svg}\" width=50 height=20></body>"
            );
            ("text/html", html.into_bytes())
        });
        let base = site.url.trim_end_matches('/');
        let mut b = Browser::default();
        b.open = true;
        let spin = |b: &mut Browser, done: &dyn Fn(&Browser) -> bool, what: &str| {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                b.ensure_at(2.);
                b.drain();
                b.service();
                if done(b) {
                    return;
                }
                assert!(Instant::now() < end, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(16));
            }
        };
        b.go(&site.url);
        spin(&mut b, &|b| {
            let Some(page) = &b.tab.page else { return false };
            let (tx, rx) = mpsc::channel();
            page.eval("document.readyState === 'complete' && !!document.getElementById('l')", move |raw| {
                let _ = tx.send(raw);
            });
            rx.recv_timeout(Duration::from_millis(250)).is_ok_and(|raw| raw == "true")
        }, "the context-menu fixture to load");
        let center = |b: &mut Browser, id: &str| -> gpui::Point<Pixels> {
            let (tx, rx) = mpsc::channel();
            b.tab.page.as_ref().unwrap().eval(
                &format!("(() => {{ const e = document.getElementById('{id}'); e.scrollIntoView({{block: 'center'}}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }})()"),
                move |raw| { let _ = tx.send(raw); },
            );
            let v: Vec<f32> = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
            gpui::point(px(v[0]), px(v[1]))
        };
        let right_click = |b: &mut Browser, at: gpui::Point<Pixels>| -> Option<Menu> {
            let m = gpui::Modifiers::default();
            b.held = Some(MouseButton::Right);
            b.mouse("mousePressed", at, Some(MouseButton::Right), 1, &m);
            b.held = None;
            b.mouse("mouseReleased", at, Some(MouseButton::Right), 1, &m);
            let end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < end {
                b.drain();
                if b.menu.is_some() {
                    return b.menu.take();
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            None
        };
        let at = center(&mut b, "l");
        let m = right_click(&mut b, at).expect("menu on a link");
        assert_eq!(m.link, format!("{base}/next"));
        assert!(m.image.is_empty() && !m.editable);

        let at = center(&mut b, "i");
        let m = right_click(&mut b, at).expect("menu on an image");
        assert_eq!(m.image, format!("{base}/photo.jpg"));
        b.copy_image(m.image.clone(), m.image_rect);
        let end = Instant::now() + Duration::from_secs(5);
        let copied = loop {
            if let Some(i) = b.copied_image.lock().unwrap().take() {
                break i;
            }
            assert!(Instant::now() < end, "the photo wasn't copied");
            std::thread::sleep(Duration::from_millis(16));
        };
        assert_eq!(copied.format, gpui::ImageFormat::Jpeg, "copied the file itself");
        assert_eq!(copied.bytes, jpeg);

        let at = center(&mut b, "own");
        assert!(right_click(&mut b, at).is_none(), "the page's own menu wins");

        let at = center(&mut b, "f");
        let m = right_click(&mut b, at).expect("menu on a field");
        assert!(m.editable);

        // An SVG isn't something other apps paste: copy what's on screen,
        // from a scrolled page.
        let at = center(&mut b, "s");
        let m = right_click(&mut b, at).expect("menu on an svg");
        b.copy_image(m.image.clone(), m.image_rect);
        let end = Instant::now() + Duration::from_secs(5);
        let shot = loop {
            if let Some(i) = b.copied_image.lock().unwrap().take() {
                break i;
            }
            assert!(Instant::now() < end, "the svg wasn't copied");
            std::thread::sleep(Duration::from_millis(16));
        };
        assert_eq!(shot.format, gpui::ImageFormat::Png);
        if let Some(out) = std::env::var_os("GX_TEST_OUT") {
            std::fs::write(out, &shot.bytes).unwrap();
        }

        // Inspect selects the element in DevTools' Elements panel.
        let at = center(&mut b, "t");
        right_click(&mut b, at).expect("menu on text");
        b.inspect(true);
        spin(&mut b, &|b| b.devtools.page.is_some(), "DevTools to start");
        spin(&mut b, &|b| b.devtools.reveal_tries > 0 && b.devtools.reveal.lock().unwrap().is_none(), "Elements to select the paragraph");
        assert!(b.devtools.reveal_tries < 40, "gave up revealing");
        let (tx, rx) = mpsc::channel();
        b.devtools.page.as_ref().unwrap().call(
            "Runtime.evaluate",
            json!({"expression": "(async () => { const UI = await import('devtools://devtools/bundled/ui/legacy/legacy.js'); const SDK = await import('devtools://devtools/bundled/core/sdk/sdk.js'); const n = UI.Context.Context.instance().flavor(SDK.DOMModel.DOMNode); return n ? n.nodeName() + '#' + n.getAttribute('id') : 'none'; })()", "awaitPromise": true, "returnByValue": true}),
            move |r| { let _ = tx.send(r.map(|v| v["result"]["value"].clone())); },
        );
        let selected = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(selected, "P#t");
        b.close_devtools();
        b.tab.page = None;
        cdp::shutdown();
    }

    /// Drives the panel the way the agent does, against a real Chromium:
    /// `cargo test -- --ignored agent_tools`.
    #[test]
    #[ignore]
    fn agent_tools_drive_a_real_page() {
        let _turn = cdp::live_test();
        let mut b = Browser::default();
        let call = |b: &mut Browser, tool: &str, args: Value| -> Result<String, String> {
            let (tx, rx) = mpsc::channel();
            b.enqueue(vec![Call { tool: tool.into(), args, reply: tx, cancelled: Arc::new(AtomicBool::new(false)) }]);
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                b.ensure_at(2.);
                b.drain();
                b.service();
                if let Ok(r) = rx.try_recv() {
                    return r;
                }
                assert!(Instant::now() < end, "{tool} didn't answer");
                std::thread::sleep(Duration::from_millis(16));
            }
        };
        let html = "<h1 id=h>Start</h1><input id=q placeholder=Name><button onclick=\"h.textContent='Hello '+q.value\">Greet</button>\
                    <a href='#next' target=_blank rel=opener>pop</a><script>console.error('boom')</script>";
        let site = TestSite::new(html);
        let opened = call(&mut b, "browser_open", json!({"url": site.url})).unwrap();
        assert!(opened.starts_with("Loaded"), "{opened}");
        let found = call(&mut b, "browser_find", json!({})).unwrap();
        println!("{found}");
        let ref_of = |label: &str| -> u64 {
            let line = found.lines().find(|l| l.contains(label)).unwrap_or_else(|| panic!("no {label} in {found}"));
            line[1..line.find(']').unwrap()].parse().unwrap()
        };
        let typed = call(&mut b, "browser_type", json!({"ref": ref_of("Name"), "text": "Ada"})).unwrap();
        assert!(typed.starts_with("Typed into") && !typed.contains("fallback"), "{typed}");
        let clicked = call(&mut b, "browser_click", json!({"ref": ref_of("Greet")})).unwrap();
        assert!(clicked.starts_with("Clicked") && !clicked.contains("script events"), "{clicked}");
        let read = call(&mut b, "browser_eval", json!({"expression": "h.textContent"})).unwrap();
        assert_eq!(read, "Hello Ada");
        let pressed = call(&mut b, "browser_press", json!({"key": "Shift+Tab"})).unwrap();
        assert!(pressed.starts_with("Pressed Shift+Tab"), "{pressed}");
        assert!(b.tab.page_errors.iter().any(|e| e.contains("boom")), "{:?}", b.tab.page_errors);
        assert!(b.tab.frame.is_none(), "no frames without a screencast");
        // A real popup preserves its opener and the original tab.
        call(&mut b, "browser_click", json!({"ref": ref_of("pop")})).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while !b.tab.url.ends_with("#next") && Instant::now() < end {
            b.drain();
            b.service();
            std::thread::sleep(Duration::from_millis(16));
        }
        assert!(b.tab.url.ends_with("#next"), "{}", b.tab.url);
        assert_eq!(b.tabs.len(), 1);
        assert!(!b.tabs[0].url.ends_with("#next"));
        let opener = call(&mut b, "browser_eval", json!({"expression": "!!window.opener"})).unwrap();
        assert_eq!(opener, "true");
        b.tab.page = None;
        cdp::shutdown();
    }
}
