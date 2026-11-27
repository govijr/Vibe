//! The browser side panel: a native web view (WKWebView, through wry)
//! placed over a gpui area the panel reserves for it.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use gpui::{canvas, div, prelude::*, relative, AnyElement, Bounds, Context, Pixels, Window};
use wry::{dpi, NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder};

use crate::{
    browser_mcp::{self, Call},
    editor::{Editor, PromptElement},
    theme::{px, rgb, rgba},
    Gx, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED,
};

/// What the web view reports; its callbacks run outside gpui, so they
/// queue here and `tick` applies them.
enum Event {
    Loading(String),
    Loaded(String),
    Title(String),
    NewWindow(String),
    /// The page took keyboard focus (a click or tab into it).
    Focused,
    /// An uncaught error, rejected promise or console.error on the page.
    PageError(String),
}

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    webview: Option<WebView>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub address: Editor,
    pub editing_address: bool,
    events: Rc<RefCell<Vec<Event>>>,
    placed: Option<Bounds<Pixels>>,
    visible: bool,
    error: Option<String>,
    /// Whether keys should go to the page rather than gx.
    pub page_focused: bool,
    /// Errors the current page reported, newest last; cleared when a new page loads.
    pub page_errors: Vec<String>,
    /// Agent tool calls waiting for the web view to exist.
    queued: Vec<Call>,
    /// Tool calls waiting for the page to finish loading.
    load_waiters: Vec<(mpsc::Sender<Result<String, String>>, Instant)>,
    /// Clicks, submits and key presses that are done; they wait a moment for
    /// any page load they set off, so the agent's next read sees the new page.
    settling: Vec<Settling>,
    /// The next unused browser_find ref. Pages count on from here, so a ref
    /// from an earlier page never names an element on this one.
    next_ref: Arc<AtomicU64>,
    /// Clicks, typing and key presses under way; see `Job`.
    jobs: Vec<Job>,
    next_job: u64,
    /// Page script answers for jobs, by job id; filled from wry's callbacks.
    answers: Arc<Mutex<Vec<(u64, String)>>>,
    /// Until then, the page taking focus is the agent's doing, not the
    /// user's, so gx keeps the keyboard.
    agent_input_until: Option<Instant>,
    /// macOS text substitutions switched off while the agent types.
    text_switches: Option<TextSwitches>,
}

#[cfg(target_os = "macos")]
type TextSwitches = crate::native_input::Substitutions;
#[cfg(not(target_os = "macos"))]
struct TextSwitches;

/// A click, typing or key press. Each takes turns between page script (to
/// find the element and check the result) and real AppKit input (so the page
/// sees trusted events), so it runs as a small state machine `service` steps.
struct Job {
    id: u64,
    kind: JobKind,
    args: serde_json::Value,
    reply: Reply,
    /// 0: aiming or focusing; 1: input sent, checking it landed.
    stage: u8,
    /// Waiting for a page script's answer (None) or until this moment.
    wait: Option<Instant>,
    desc: String,
    deadline: Instant,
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
    /// Answer no sooner than this, in case a navigation is about to start.
    earliest: Instant,
    latest: Instant,
}

type Reply = mpsc::Sender<Result<String, String>>;

impl Browser {
    /// Apply what the page reported. Returns true when something changed.
    pub fn drain(&mut self) -> bool {
        let events: Vec<Event> = self.events.borrow_mut().drain(..).collect();
        let changed = !events.is_empty();
        for e in events {
            match e {
                // The empty start page isn't a load anyone asked for.
                Event::Loading(url) | Event::Loaded(url) if url == "about:blank" && self.url != "about:blank" => {}
                Event::Loading(url) => {
                    self.page_errors.clear();
                    self.loading = true;
                    self.set_url(url);
                }
                Event::Loaded(url) => {
                    self.loading = false;
                    self.set_url(url);
                    for (reply, _) in self.load_waiters.drain(..) {
                        let _ = reply.send(Ok(format!("Loaded {}", self.url)));
                    }
                }
                Event::Title(t) => self.title = t,
                Event::NewWindow(url) => self.go(&url),
                // Focus the agent's input moved doesn't take the keyboard from the user.
                Event::Focused if self.agent_input_until.is_some_and(|t| Instant::now() < t) => {}
                Event::Focused => {
                    self.page_focused = true;
                    self.editing_address = false;
                }
                Event::PageError(text) => {
                    if self.page_errors.last() != Some(&text) {
                        self.page_errors.push(text);
                    }
                    let extra = self.page_errors.len().saturating_sub(20);
                    self.page_errors.drain(..extra);
                }
            }
        }
        changed
    }

    /// Take tool calls from the agent. They run once the web view exists.
    pub fn enqueue(&mut self, calls: Vec<Call>) {
        self.queued.extend(calls);
    }

    /// Run queued tool calls and time out slow page loads. Returns true when
    /// gx needs to draw again (for one, to open the panel).
    pub fn service(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        let url = self.url.clone();
        self.load_waiters.retain(|(reply, deadline)| {
            if now < *deadline {
                return true;
            }
            let _ = reply.send(Ok(format!("Still loading {url}; call browser_read in a moment")));
            false
        });
        self.step_jobs(now);
        let (loading, url) = (self.loading, self.url.clone());
        self.settling.retain(|s| {
            let done = (now >= s.earliest && !loading) || now >= s.latest;
            if done {
                let suffix = if loading { format!("\nStill loading {url}") } else { format!("\nNow at {url}") };
                let _ = s.reply.send(Ok(format!("{}{suffix}", s.text)));
            }
            !done
        });
        if self.queued.is_empty() {
            return false;
        }
        // The agent is using the browser: show it, which also creates the view.
        if !self.open {
            self.open = true;
            changed = true;
        }
        if self.webview.is_none() {
            // Start the new view on the page the agent asked for; loading
            // anything first would race with it.
            if let Some(first) = self.queued.iter().find(|c| c.tool == "browser_open") {
                let target = normalize(first.args["url"].as_str().unwrap_or_default());
                if !target.is_empty() {
                    self.url = target.clone();
                    self.address.set_text(&target);
                    self.editing_address = false;
                }
            }
            return true;
        }
        for call in std::mem::take(&mut self.queued) {
            let Call { tool, args, reply } = call;
            match tool.as_str() {
                "browser_open" => {
                    let target = args["url"].as_str().unwrap_or_default().to_string();
                    if normalize(&target).is_empty() {
                        let _ = reply.send(Err("No URL given".into()));
                        continue;
                    }
                    self.go(&target);
                    self.load_waiters.push((reply, now + Duration::from_secs(20)));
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
                        args: if args.is_object() { args } else { serde_json::Value::Object(Default::default()) },
                        reply,
                        stage: 0,
                        wait: None,
                        desc: String::new(),
                        deadline: now + Duration::from_secs(30),
                    };
                    self.start_job(job, now);
                }
                "browser_navigate" => {
                    match args["action"].as_str() {
                        Some("back") => self.back(),
                        Some("forward") => self.forward(),
                        Some("reload") => self.reload(),
                        _ => {
                            let _ = reply.send(Err("action must be back, forward or reload".into()));
                            continue;
                        }
                    }
                    self.load_waiters.push((reply, now + Duration::from_secs(8)));
                }
                _ => {
                    let mut args = args;
                    let finds = tool == "browser_find";
                    // Every page script learns the next free ref, so a page
                    // the agent never listed still knows older refs are stale.
                    if !args.is_object() {
                        args = serde_json::Value::Object(Default::default());
                    }
                    args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
                    let (Some(js), Some(w)) = (browser_mcp::script(&tool, &args), &self.webview) else {
                        let _ = reply.send(Err(format!("Unknown tool {tool}")));
                        continue;
                    };
                    let sent: Reply = reply.clone();
                    let next_ref = self.next_ref.clone();
                    let ran = w.evaluate_script_with_callback(&js, move |raw| {
                        let text = if finds {
                            let (text, next) = browser_mcp::find_result(&raw);
                            if let Some(n) = next {
                                next_ref.fetch_max(n, Ordering::Relaxed);
                            }
                            text
                        } else {
                            browser_mcp::decode(&raw)
                        };
                        let _ = sent.send(if text.starts_with("Error:") { Err(text) } else { Ok(text) });
                    });
                    if let Err(e) = ran {
                        let _ = reply.send(Err(format!("Couldn't run in the page: {e}")));
                    }
                }
            }
        }
        changed
    }

    /// Run a page tool for a job; its answer comes back through `answers`.
    fn ask(&self, id: u64, page_tool: &str, args: &serde_json::Value) -> Result<(), String> {
        let w = self.webview.as_ref().ok_or("The browser isn't ready")?;
        let mut args = args.clone();
        args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
        let answers = self.answers.clone();
        w.evaluate_script_with_callback(&browser_mcp::page_script(page_tool, &args), move |raw| {
            answers.lock().unwrap().push((id, raw));
        })
        .map_err(|e| format!("Couldn't run in the page: {e}"))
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
        // Typing is checked: smart quotes and the rest can come back.
        if !self.jobs.iter().any(|j| j.kind == JobKind::Type && j.stage == 1) {
            if let (Some(saved), Some(w)) = (self.text_switches.take(), &self.webview) {
                restore_switches(w, saved);
            }
        }
    }

    /// Move a job on, given a page script's answer or (None) the end of its wait.
    fn advance(&mut self, mut job: Job, answer: Option<String>, now: Instant) {
        use serde_json::Value;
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
                    self.agent_input(now);
                    let _ = self.native(|v| native_click(v, x, y));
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
                self.settle(reply, text, now);
            }
            // The field has focus and is empty: type for real.
            (JobKind::Type, 0, _) => {
                if let Some(done) = a["done"].as_str() {
                    let _ = reply.send(Ok(done.to_string()));
                    return;
                }
                job.desc = a["desc"].as_str().unwrap_or("the field").to_string();
                let text = job.args["text"].as_str().unwrap_or_default().to_string();
                self.agent_input(now);
                if self.text_switches.is_none() {
                    self.text_switches = self.webview.as_ref().map(suspend_switches);
                }
                let _ = self.native(|v| native_type(v, &text));
                job.stage = 1;
                job.wait = Some(now + Duration::from_millis(250 + 4 * text.chars().count().min(500) as u64));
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
                    self.agent_input(now);
                    if self.native(|v| native_press(v, "Enter")).is_err() {
                        let _ = self.ask(0, "enter", &job.args);
                    }
                    self.settle(reply, format!("{text} and pressed Enter"), now);
                } else {
                    let _ = reply.send(Ok(text));
                }
            }
            (JobKind::Press, _, _) => {
                let key = job.args["key"].as_str().unwrap_or_default().to_string();
                self.agent_input(now);
                match self.native(|v| native_press(v, &key)) {
                    Ok(()) => {
                        let at = a["desc"].as_str().map(|d| format!(" in {d}")).unwrap_or_default();
                        self.settle(reply, format!("Pressed {key}{at}"), now);
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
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
    fn settle(&mut self, reply: Reply, text: String, now: Instant) {
        self.settling.push(Settling {
            reply,
            text,
            earliest: now + Duration::from_millis(700),
            latest: now + Duration::from_secs(15),
        });
    }

    fn agent_input(&mut self, now: Instant) {
        self.agent_input_until = Some(now + Duration::from_millis(1500));
    }

    fn native(&self, f: impl FnOnce(&WebView) -> Result<(), String>) -> Result<(), String> {
        f(self.webview.as_ref().ok_or("The browser isn't ready")?)
    }

    fn set_url(&mut self, url: String) {
        // The empty page the view starts on isn't somewhere you went.
        if url == "about:blank" && self.url.is_empty() {
            return;
        }
        if url != self.url {
            self.url = url.clone();
            if !self.editing_address {
                self.address.set_text(&url);
            }
        }
    }

    /// Load an address, a URL without a scheme, or search words.
    pub fn go(&mut self, input: &str) {
        let url = normalize(input);
        if url.is_empty() {
            return;
        }
        self.url = url.clone();
        self.address.set_text(&url);
        self.editing_address = false;
        self.loading = true;
        if let Some(w) = &self.webview {
            let _ = w.load_url(&url);
        }
    }

    pub fn back(&self) {
        self.run("history.back()");
    }

    pub fn forward(&self) {
        self.run("history.forward()");
    }

    pub fn reload(&self) {
        if let Some(w) = &self.webview {
            let _ = w.reload();
        }
    }

    fn run(&self, js: &str) {
        if let Some(w) = &self.webview {
            let _ = w.evaluate_script(js);
        }
    }

    /// Give keyboard focus back to gx after the page had it.
    pub fn release_focus(&mut self) {
        self.page_focused = false;
        if let Some(w) = &self.webview {
            let _ = w.focus_parent();
        }
    }

    /// Create the web view the first time the panel shows. It needs the
    /// native window, which only a render pass has.
    pub fn ensure(&mut self, window: &Window) {
        if self.webview.is_some() || !self.open {
            return;
        }
        let events = self.events.clone();
        let (e1, e2, e3, e4) = (events.clone(), events.clone(), events.clone(), events);
        let start = if self.url.is_empty() { "about:blank".to_string() } else { self.url.clone() };
        let built = WebViewBuilder::new()
            .with_url(start)
            .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
            .with_accept_first_mouse(true)
            .with_focused(false)
            .with_on_page_load_handler(move |event, url| {
                e1.borrow_mut().push(match event {
                    PageLoadEvent::Started => Event::Loading(url),
                    PageLoadEvent::Finished => Event::Loaded(url),
                });
            })
            .with_document_title_changed_handler(move |title| e2.borrow_mut().push(Event::Title(title)))
            // Links that open a new window load here instead.
            .with_new_window_req_handler(move |url, _| {
                e3.borrow_mut().push(Event::NewWindow(url));
                NewWindowResponse::Deny
            })
            // gx can't see clicks that land on the page, so the page says when
            // it takes focus; gx then lets typing keys through to it.
            .with_initialization_script(
                "addEventListener('mousedown', () => window.ipc.postMessage('focus'), true);\
                 addEventListener('focusin', () => window.ipc.postMessage('focus'), true);\
                 (() => {\
                   const send = (t) => { try { window.ipc.postMessage('error:' + String(t).slice(0, 2000)); } catch (_) {} };\
                   addEventListener('error', (e) => { if (e.error || e.message) send((e.error && e.error.stack) || e.message); });\
                   addEventListener('unhandledrejection', (e) => send('Unhandled rejection: ' + ((e.reason && e.reason.stack) || e.reason)));\
                   const ce = console.error;\
                   console.error = function (...a) {\
                     send(a.map((x) => (x && x.stack) || (typeof x === 'object' ? (() => { try { return JSON.stringify(x); } catch (_) { return String(x); } })() : String(x))).join(' '));\
                     return ce.apply(this, a);\
                   };\
                 })();",
            )
            .with_ipc_handler(move |req| {
                let body = req.body();
                if body == "focus" {
                    e4.borrow_mut().push(Event::Focused);
                } else if let Some(err) = body.strip_prefix("error:") {
                    e4.borrow_mut().push(Event::PageError(err.to_string()));
                }
            })
            .build_as_child(window);
        match built {
            Ok(w) => {
                self.webview = Some(w);
                // A new web view starts out showing.
                self.visible = true;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Couldn't start the browser: {e}")),
        }
        self.placed = None;
    }

    /// Move the web view onto the area the panel reserved, and hide it while
    /// something gx draws (a menu, the palette) needs to sit on top.
    pub fn place(&mut self, bounds: Bounds<Pixels>, show: bool) {
        let Some(w) = &self.webview else { return };
        if self.placed != Some(bounds) {
            let rect = Rect {
                position: dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
                size: dpi::LogicalSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)).into(),
            };
            let _ = w.set_bounds(rect);
            self.placed = Some(bounds);
        }
        if self.visible != show {
            let _ = w.set_visible(show);
            self.visible = show;
        }
    }

    pub fn hide(&mut self) {
        if let Some(w) = &self.webview {
            if self.visible {
                let _ = w.set_visible(false);
                self.visible = false;
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn native_click(w: &WebView, x: f64, y: f64) -> Result<(), String> {
    crate::native_input::click(&crate::native_input::view_of(w), x, y)
}

#[cfg(target_os = "macos")]
fn native_type(w: &WebView, text: &str) -> Result<(), String> {
    crate::native_input::type_text(&crate::native_input::view_of(w), text)
}

#[cfg(target_os = "macos")]
fn suspend_switches(w: &WebView) -> TextSwitches {
    crate::native_input::suspend_substitutions(&crate::native_input::view_of(w))
}

#[cfg(target_os = "macos")]
fn restore_switches(w: &WebView, saved: TextSwitches) {
    crate::native_input::restore_substitutions(&crate::native_input::view_of(w), saved)
}

#[cfg(target_os = "macos")]
fn native_press(w: &WebView, key: &str) -> Result<(), String> {
    crate::native_input::press(&crate::native_input::view_of(w), key)
}

// Elsewhere there's no real input yet: clicks and typing fall back to
// script events, and browser_press says it can't.
#[cfg(not(target_os = "macos"))]
fn native_click(_: &WebView, _: f64, _: f64) -> Result<(), String> {
    Err("Real input isn't available here".into())
}

#[cfg(not(target_os = "macos"))]
fn native_type(_: &WebView, _: &str) -> Result<(), String> {
    Err("Real input isn't available here".into())
}

#[cfg(not(target_os = "macos"))]
fn suspend_switches(_: &WebView) -> TextSwitches {
    TextSwitches
}

#[cfg(not(target_os = "macos"))]
fn restore_switches(_: &WebView, _: TextSwitches) {}

#[cfg(not(target_os = "macos"))]
fn native_press(_: &WebView, _: &str) -> Result<(), String> {
    Err("Pressing keys isn't available here".into())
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
    let q: String = s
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
    pub fn toggle_browser(&mut self) {
        if self.browser.open {
            self.close_browser();
        } else {
            self.open_browser(None);
        }
    }

    pub fn open_browser(&mut self, url: Option<&str>) {
        self.close_workbench();
        self.browser.open = true;
        match url {
            Some(u) => self.browser.go(u),
            None if self.browser.url.is_empty() => {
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

    pub fn render_browser(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.browser;
        let icon = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_size(px(14.))
                .text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor_pointer()
                .child(label)
        };
        let address = PromptElement {
            view: cx.entity(),
            placeholder: "Search or enter an address".into(),
            width: px(width - 170.),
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
            .h(px(28.))
            .px_2p5()
            .flex()
            .items_center()
            .rounded_md()
            .bg(rgb(if b.editing_address { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_address { 0xcfcfd4 } else { 0xf5f5f7 }))
            .overflow_hidden()
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(12.5))
            .line_height(relative(1.4))
            .text_color(rgb(if b.editing_address { INK } else { BODY }))
            .child(address)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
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
            .h(px(44.))
            .px_2()
            .flex_none()
            .border_b_1()
            .border_color(rgba(0x0000000d))
            .child(icon("browser-back", "‹").on_click(cx.listener(|this, _, _, _| this.browser.back())))
            .child(icon("browser-forward", "›").on_click(cx.listener(|this, _, _, _| this.browser.forward())))
            .child(
                icon("browser-reload", if b.loading { "×" } else { "↻" }).on_click(cx.listener(|this, _, _, _| {
                    if this.browser.loading {
                        this.browser.run("window.stop()");
                    } else {
                        this.browser.reload()
                    }
                })),
            )
            .child(field)
            .child(icon("browser-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_browser();
                cx.notify();
            })));

        // The web view is a native view on top of this area. gx's own menus
        // and the palette would be hidden under it, so it steps aside then.
        // A blank page would be a white slab in dark mode; show the hint instead.
        let show = !(self.palette.is_some() || self.settings || self.sidebar || self.model_menu || self.mode_menu || b.url.is_empty());
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, _, cx| {
                view.update(cx, |this, _| this.browser.place(bounds, show));
            },
        )
        .size_full();
        let mut content = div().relative().flex_1().min_h_0().child(surface);
        if let Some(e) = &b.error {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).text_size(px(12.5)).text_color(rgb(MUTED)).child(e.clone()));
        } else if b.url.is_empty() {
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
        }
        div()
            .id("browser")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(rgba(0x00000012))
            .bg(rgb(0xffffff))
            .pt(px(38.))
            .child(toolbar)
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(normalize("example.com"), "https://example.com");
        assert_eq!(normalize("localhost:3000/x"), "http://localhost:3000/x");
        assert_eq!(normalize("https://a.b/c"), "https://a.b/c");
        assert_eq!(normalize("rust gpui"), "https://duckduckgo.com/?q=rust+gpui");
        assert_eq!(normalize("hello"), "https://duckduckgo.com/?q=hello");
        assert_eq!(normalize("  "), "");
    }
}
