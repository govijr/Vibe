//! The browser side panel: the operating system's own web view (WKWebView on
//! macOS, WebView2 on Windows, WebKitGTK on Linux, through wry), placed as a
//! native view over the area the panel reserves for it.
//!
//! The OS draws and composites the page itself, so an idle page costs
//! nothing and an animated one costs what it would in Safari or Edge: gx
//! never copies, encodes or uploads page pictures.
//!
//! The agent drives the same view (see `browser_mcp`): page scripts find,
//! read and check elements, and clicks and typing arrive as real AppKit
//! events on macOS (see `native_input`), so pages see trusted input. An
//! initialization script reports the console, errors, URL changes and the
//! page's requests over wry's IPC channel for browser_console and
//! browser_network.

use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

use gpui::{canvas, div, prelude::*, relative, AnyElement, Bounds, Context, KeyDownEvent, Pixels, RenderImage, Window};
use serde_json::Value;
use wry::{dpi, NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder};

use crate::{
    browser_mcp::{self, Call},
    editor::{Editor, PromptElement},
    theme::{px, rgb, rgba},
    Gx, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED,
};

/// What a web view reports. Its callbacks run on the main thread but
/// outside gpui, so they queue here and `drain` applies them.
enum Event {
    Loading(String),
    Loaded(String),
    /// The URL changed without a page load (pushState, a #fragment).
    Url(String),
    Title(String),
    NewWindow(String),
    /// The page took keyboard focus (a click or tab into it).
    Focused,
    Log { level: &'static str, source: String, text: String },
    Net(Value),
}

type Events = Rc<RefCell<Vec<Event>>>;

#[derive(Default)]
pub struct Tab {
    web: Option<WebView>,
    events: Events,
    /// Where a tab that has no view yet (a popup) starts.
    start: Option<String>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// Errors the current page reported, newest last; cleared when a new page loads.
    pub page_errors: Vec<String>,
    /// Console messages and uncaught errors, newest last.
    console: VecDeque<LogLine>,
    /// Requests the page made, newest last.
    network: VecDeque<Request>,
    /// Numbers console lines and requests in arrival order, so a tool can
    /// ask for what's new since some moment.
    next_seq: u64,
    /// The newest line or request browser_console / browser_network returned.
    console_read: u64,
    network_read: u64,
    /// Counts documents, so a request's body is only looked up in the page
    /// that made it.
    document: u64,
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
    /// The page's own number for a fetch or XMLHttpRequest, whose body it
    /// keeps; 0 for other resources.
    id: u64,
    document: u64,
    method: String,
    url: String,
    kind: String,
    status: Option<i64>,
    mime: String,
    /// Why it failed, for requests that never got a response.
    error: Option<String>,
    ms: Option<f64>,
    bytes: Option<f64>,
}

impl Request {
    fn failed(&self) -> bool {
        self.error.is_some() || self.status.is_some_and(|s| s >= 400)
    }

    fn done(&self) -> bool {
        self.status.is_some() || self.error.is_some() || self.ms.is_some()
    }

    fn line(&self) -> String {
        let outcome = match (&self.error, self.status) {
            (Some(e), _) => format!("FAILED {e}"),
            (None, Some(s)) => s.to_string(),
            (None, None) if self.ms.is_some() => "done".into(),
            (None, None) => "pending".into(),
        };
        let mut line = format!("#{} {} {} → {}", self.seq, self.method, cut(&self.url, 160), outcome);
        if !self.kind.is_empty() {
            line.push_str(&format!(" [{}]", self.kind));
        }
        if let Some(ms) = self.ms {
            line.push_str(&format!(" {ms:.0} ms"));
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
    if level == "error" {
        if tab.page_errors.last() != Some(&text) {
            tab.page_errors.push(cut(&text, 2000));
        }
        let extra = tab.page_errors.len().saturating_sub(20);
        tab.page_errors.drain(..extra);
    }
    tab.next_seq += 1;
    tab.console.push_back(LogLine { seq: tab.next_seq, level, text, source: source.to_string() });
    while tab.console.len() > LOG_KEEP {
        tab.console.pop_front();
    }
}

/// A request the page script reported: one starting, one ending, or a
/// finished resource (a script, image, stylesheet, the document itself).
fn record_request(tab: &mut Tab, m: &Value) {
    let num = |k: &str| m[k].as_f64();
    let text = |k: &str| m[k].as_str().unwrap_or_default().to_string();
    match m["ph"].as_str().unwrap_or_default() {
        "end" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let document = tab.document;
            let Some(q) = tab.network.iter_mut().rev().find(|q| q.id == id && q.document == document) else { return };
            q.status = m["status"].as_i64().filter(|s| *s > 0);
            q.mime = text("mime");
            q.error = m["error"].as_str().map(str::to_string);
            q.ms = num("ms");
            q.bytes = num("bytes");
            return;
        }
        "start" | "res" => {}
        _ => return,
    }
    let url = text("url");
    if url.is_empty() || url.starts_with("data:") || url.starts_with("blob:") {
        return;
    }
    tab.next_seq += 1;
    let finished = m["ph"] == "res";
    tab.network.push_back(Request {
        seq: tab.next_seq,
        id: if finished { 0 } else { m["id"].as_u64().unwrap_or(0) },
        document: tab.document,
        method: m["method"].as_str().unwrap_or("GET").to_string(),
        url,
        kind: text("type"),
        status: m["status"].as_i64().filter(|s| *s > 0),
        mime: String::new(),
        error: None,
        ms: if finished { num("ms") } else { None },
        bytes: if finished { num("bytes") } else { None },
    });
    while tab.network.len() > LOG_KEEP {
        tab.network.pop_front();
    }
}

/// Runs in every page's top frame before its own scripts: tells gx when the
/// page takes focus, changes URL, logs, fails, or makes a request.
const PAGE_HOOKS: &str = r#"(() => {
  if (window.__gxHooked) return; window.__gxHooked = true;
  const ipc = window.ipc;
  const post = (m) => { try { ipc.postMessage(JSON.stringify(m)); } catch (_) {} };
  const text = (x) => {
    if (x && x.stack) return String(x.stack);
    if (x && typeof x === 'object') { try { return JSON.stringify(x); } catch (_) { return String(x); } }
    return String(x);
  };
  const say = (level, source, t) => post({ k: 'log', level, source, text: String(t).slice(0, 2000) });
  addEventListener('mousedown', () => post({ k: 'focus' }), true);
  addEventListener('focusin', () => post({ k: 'focus' }), true);
  for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
    const orig = console[level];
    console[level] = function (...a) { say(level === 'warn' ? 'warning' : level, 'console', a.map(text).join(' ')); return orig.apply(this, a); };
  }
  addEventListener('error', (e) => {
    const el = e.target;
    if (el && el !== window && (el.src || el.href)) { say('error', 'network', 'Failed to load ' + (el.src || el.href)); return; }
    say('error', 'exception', (e.error && e.error.stack) || e.message || 'Uncaught error');
  }, true);
  addEventListener('unhandledrejection', (e) => say('error', 'exception', 'Unhandled rejection: ' + text(e.reason)));
  addEventListener('securitypolicyviolation', (e) => say('error', 'security', 'Blocked ' + e.blockedURI + ' (' + e.violatedDirective + ')'));
  const moved = () => post({ k: 'url', url: location.href });
  for (const f of ['pushState', 'replaceState']) {
    const orig = history[f];
    history[f] = function (...a) { const r = orig.apply(this, a); moved(); return r; };
  }
  addEventListener('popstate', moved);
  addEventListener('hashchange', moved);

  let n = 0;
  const bodies = new Map();
  const keep = (id, body) => { bodies.set(id, body.slice(0, 200000)); if (bodies.size > 40) bodies.delete(bodies.keys().next().value); };
  Object.defineProperty(window, '__gxNet', { value: { body: (id) => (bodies.has(id) ? bodies.get(id) : null) } });
  const textual = (mime) => !mime || /json|text|javascript|xml|html|css|form/.test(mime);
  const abs = (u) => { try { return new URL(u, location.href).href; } catch (_) { return String(u); } };
  const fetch0 = window.fetch;
  if (fetch0) window.fetch = function (input, init) {
    const id = ++n, t0 = performance.now();
    const method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
    post({ k: 'net', ph: 'start', id, method, url: abs(typeof input === 'string' ? input : (input && input.url) || input), type: 'fetch' });
    return fetch0.apply(this, arguments).then((r) => {
      const mime = (r.headers.get('content-type') || '').split(';')[0];
      post({ k: 'net', ph: 'end', id, status: r.status, mime, ms: performance.now() - t0, bytes: +r.headers.get('content-length') || null });
      if (textual(mime)) r.clone().text().then((b) => keep(id, b), () => {});
      return r;
    }, (e) => { post({ k: 'net', ph: 'end', id, error: String((e && e.message) || e), ms: performance.now() - t0 }); throw e; });
  };
  const X = XMLHttpRequest.prototype, open0 = X.open, send0 = X.send;
  X.open = function (method, url) { this.__gx = { method: String(method || 'GET').toUpperCase(), url: abs(url) }; return open0.apply(this, arguments); };
  X.send = function () {
    const q = this.__gx;
    if (q) {
      const id = ++n, t0 = performance.now();
      post({ k: 'net', ph: 'start', id, method: q.method, url: q.url, type: 'xhr' });
      this.addEventListener('loadend', () => {
        const mime = (this.getResponseHeader('content-type') || '').split(';')[0];
        post({ k: 'net', ph: 'end', id, status: this.status, mime, ms: performance.now() - t0,
               error: this.status ? undefined : 'no response', bytes: +this.getResponseHeader('content-length') || null });
        if (textual(mime) && (this.responseType === '' || this.responseType === 'text')) keep(id, this.responseText || '');
      });
    }
    return send0.apply(this, arguments);
  };
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        if (e.initiatorType === 'fetch' || e.initiatorType === 'xmlhttprequest') continue;
        post({ k: 'net', ph: 'res', url: e.name, type: e.initiatorType, status: e.responseStatus || null, ms: e.duration, bytes: e.transferSize || null });
      }
    }).observe({ type: 'resource', buffered: true });
  } catch (_) {}
  addEventListener('load', () => {
    const d = performance.getEntriesByType('navigation')[0];
    if (d) post({ k: 'net', ph: 'res', url: d.name, type: 'document', status: d.responseStatus || null, ms: d.duration, bytes: d.transferSize || null });
  }, { once: true });
})();"#;

/// A click, typing or key press. Each takes turns between page script (to
/// find the element and check the result) and real input (so the page sees
/// trusted events), so it runs as a small state machine `service` steps.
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
    reply: Reply,
    text: String,
    before: Marks,
    /// Answer no sooner than this, in case a navigation is about to start.
    earliest: Instant,
    latest: Instant,
}

type Reply = mpsc::Sender<Result<String, String>>;

/// The one agent call being worked on. Calls run one at a time, so typing,
/// clicking and navigating never race each other.
struct ActiveCall {
    reply: Reply,
    result: mpsc::Receiver<Result<String, String>>,
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
}

#[cfg(target_os = "macos")]
type TextSwitches = crate::native_input::Substitutions;
#[cfg(not(target_os = "macos"))]
struct TextSwitches;

#[derive(Default)]
pub struct Browser {
    pub tab: Tab,
    /// Other tabs (pages a link or the agent opened in a new window), oldest first.
    tabs: Vec<Tab>,
    pub open: bool,
    pub agent_paused: bool,
    pub address: Editor,
    pub editing_address: bool,
    /// Where the view was last put, and whether it's showing.
    placed: Option<Bounds<Pixels>>,
    visible: bool,
    error: Option<String>,
    /// A one-line status note over the page.
    notice: Option<String>,
    /// Whether keys go to the page rather than gx.
    pub page_focused: bool,
    /// Agent tool calls waiting their turn, or for the view to exist.
    queued: Vec<Call>,
    active_call: Option<ActiveCall>,
    /// Navigations waiting for the page to finish loading.
    load_waiters: Vec<(Reply, Instant)>,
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
    answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
    /// browser_eval calls waiting for their promise: id, reply, when to
    /// look again, and when to give up.
    evals: Vec<(u64, Reply, Instant, Instant)>,
    /// What the page answered when gx looked: (id, the result as JSON, or null).
    eval_answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
    next_eval: u64,
    /// Until then, the page taking focus is the agent's doing, not the
    /// user's, so gx keeps the keyboard.
    agent_input_until: Option<Instant>,
    /// macOS text substitutions switched off while the agent types.
    text_switches: Option<TextSwitches>,
    /// Screenshot areas the page measured, waiting for the main thread to
    /// picture them: (area, element ref, full page asked for, reply).
    shots: Arc<std::sync::Mutex<Vec<(Value, u64, bool, Reply)>>>,
}

impl Browser {
    /// The page's last picture, for the workspace switcher's thumbnails.
    /// The OS draws the page now, so there's no picture to hand out.
    pub fn snapshot(&self) -> Option<Arc<RenderImage>> {
        None
    }

    /// Apply what the pages reported. Returns true when something changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        // Background tabs only keep their title, address and logs current.
        for tab in &mut self.tabs {
            let events: Vec<Event> = tab.events.borrow_mut().drain(..).collect();
            for e in events {
                changed = true;
                match e {
                    Event::Loading(url) => { tab.loading = true; tab.url = url; }
                    Event::Loaded(url) => { tab.loading = false; tab.url = url; }
                    Event::Url(url) => tab.url = url,
                    Event::Title(t) => tab.title = t,
                    Event::Log { level, source, text } => push_log(tab, level, &source, text),
                    Event::Net(m) => record_request(tab, &m),
                    Event::NewWindow(_) | Event::Focused => {}
                }
            }
        }
        let events: Vec<Event> = self.tab.events.borrow_mut().drain(..).collect();
        changed |= !events.is_empty();
        for e in events {
            match e {
                // The empty start page isn't a load anyone asked for.
                Event::Loading(url) | Event::Loaded(url) if url == "about:blank" && self.tab.url != "about:blank" => {}
                Event::Loading(url) => {
                    self.tab.page_errors.clear();
                    self.tab.document += 1;
                    self.tab.loading = true;
                    self.set_url(url);
                }
                Event::Loaded(url) => {
                    self.tab.loading = false;
                    self.set_url(url);
                    for (reply, _) in self.load_waiters.drain(..) {
                        let _ = reply.send(Ok(format!("Loaded {}", self.tab.url)));
                    }
                }
                Event::Url(url) => self.set_url(url),
                Event::Title(t) => self.tab.title = t,
                Event::NewWindow(url) => self.open_tab(url),
                // Focus the agent's input moved doesn't take the keyboard from the user.
                Event::Focused if self.agent_input_until.is_some_and(|t| Instant::now() < t) => {}
                Event::Focused => {
                    self.page_focused = true;
                    self.editing_address = false;
                }
                Event::Log { level, source, text } => push_log(&mut self.tab, level, &source, text),
                Event::Net(m) => record_request(&mut self.tab, &m),
            }
        }
        changed
    }

    /// A page opened a new window: show it in a new tab, keeping this one.
    fn open_tab(&mut self, url: String) {
        if let Some(active) = self.active_call.take() {
            let _ = active.reply.send(Ok(format!("Opened {url} in a new browser tab. Call browser_find again.")));
        }
        self.jobs.clear();
        self.settling.clear();
        self.load_waiters.clear();
        self.hide();
        let new_tab = Tab { start: Some(url.clone()), url, loading: true, ..Tab::default() };
        self.tabs.push(std::mem::replace(&mut self.tab, new_tab));
        self.reset_tab_ui();
    }

    /// Take tool calls from the agent. They run once the web view exists.
    pub fn enqueue(&mut self, calls: Vec<Call>) {
        self.queued.extend(calls);
    }

    /// Run queued tool calls and time out slow page loads. Returns true when
    /// gx needs to draw again (for one, to open the panel).
    /// Work under way that needs ticking at display rate.
    pub fn busy(&self) -> bool {
        self.active_call.is_some()
            || !self.jobs.is_empty()
            || !self.settling.is_empty()
            || !self.queued.is_empty()
            || !self.load_waiters.is_empty()
            || !self.evals.is_empty()
            || !self.shots.lock().unwrap().is_empty()
            || self.tab.loading
            || self.tabs.iter().any(|t| t.loading)
    }

    pub fn service(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        let url = self.tab.url.clone();
        self.load_waiters.retain(|(reply, deadline)| {
            if now < *deadline {
                return true;
            }
            let _ = reply.send(Ok(format!("Still loading {url}; call browser_read in a moment")));
            false
        });
        if self.agent_paused {
            self.cancel_calls("Browser control is with the user");
            return false;
        }
        if self.active_call.as_ref().is_some_and(|call| call.cancelled.load(Ordering::Acquire) || now >= call.deadline) {
            self.cancel_calls("Browser action was cancelled or timed out");
        }
        if let Some((kind, message)) = page_dialog() {
            self.cancel_calls(&format!("The page is waiting for the user to answer a {kind} dialog: {}", cut(&message, 300)));
            return false;
        }
        self.step_jobs(now);
        self.poll_evals(now);
        #[cfg(target_os = "macos")]
        self.take_shots();
        let loading = self.tab.loading;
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
        // The agent is using the browser: show it, which also creates the view.
        if !self.open {
            self.open = true;
            changed = true;
        }
        if self.tab.web.is_none() {
            if let Some(e) = &self.error {
                for call in self.queued.drain(..) {
                    let _ = call.reply.send(Err(e.clone()));
                }
                return true;
            }
            // Start the new view on the page the agent asked for; loading
            // anything first would race with it.
            if let Some(first) = self.queued.iter().find(|c| c.tool == "browser_open") {
                let target = normalize(first.args["url"].as_str().unwrap_or_default());
                if !target.is_empty() && self.tab.url.is_empty() {
                    self.tab.url = target.clone();
                    self.address.set_text(&target);
                    self.editing_address = false;
                }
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
                    let target = normalize(args["url"].as_str().unwrap_or_default());
                    if target.is_empty() {
                        let _ = reply.send(Err("No URL given".into()));
                        break;
                    }
                    // The view may have just started on this very page.
                    if !(self.tab.url == target && self.tab.loading) {
                        self.load(&target);
                    }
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
                "browser_navigate" => self.navigate_tool(&args, reply, now),
                "browser_console" => {
                    let _ = reply.send(Ok(self.console_tool(&args)));
                }
                "browser_network" => self.network_tool(&args, reply),
                "browser_screenshot" => self.screenshot_tool(&args, reply),
                "browser_eval" => self.eval_tool(&args, reply),
                _ => {
                    let mut args = args;
                    let finds = tool == "browser_find";
                    // Every page script learns the next free ref, so a page
                    // the agent never listed still knows older refs are stale.
                    if !args.is_object() {
                        args = Value::Object(Default::default());
                    }
                    args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
                    let (Some(js), Some(w)) = (browser_mcp::script(&tool, &args), &self.tab.web) else {
                        let _ = reply.send(Err(format!("Unknown tool {tool}")));
                        break;
                    };
                    let sent = reply.clone();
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
            break;
        }
        changed
    }

    fn navigate_tool(&mut self, args: &Value, reply: Reply, now: Instant) {
        let Some(w) = &self.tab.web else {
            let _ = reply.send(Err("The browser isn't ready".into()));
            return;
        };
        match args["action"].as_str() {
            Some("back") if !w.can_go_back().unwrap_or(true) => { let _ = reply.send(Ok("No history entry in that direction".into())); }
            Some("forward") if !w.can_go_forward().unwrap_or(true) => { let _ = reply.send(Ok("No history entry in that direction".into())); }
            Some(action @ ("back" | "forward" | "reload")) => {
                match action {
                    "back" => self.back(),
                    "forward" => self.forward(),
                    _ => self.reload(),
                }
                // A same-page step (pushState history) never loads; answer
                // once things settle instead of waiting out the timeout.
                let before = self.marks();
                self.settle(reply, format!("Went {action}"), before, now);
            }
            _ => { let _ = reply.send(Err("action must be back, forward or reload".into())); }
        }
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
            let pending = requests.iter().filter(|q| !q.done()).count();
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
        if let Some((kind, message)) = page_dialog() {
            out.push_str(&format!("\nA {kind} dialog is open, waiting for the user: {}", cut(&message, 300)));
        }
        out
    }

    /// browser_console: the page's console and uncaught errors.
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
            let textual = q.mime.is_empty() || ["json", "text", "javascript", "xml", "html", "css", "form"].iter().any(|t| q.mime.contains(t));
            let note = if !q.done() {
                Some("(still loading)")
            } else if q.id == 0 {
                Some("(body not kept: only fetch and XMLHttpRequest responses are)")
            } else if q.document != tab.document {
                Some("(body not kept: the page has changed since)")
            } else if !textual {
                Some("(body not shown: binary)")
            } else {
                None
            };
            let (None, Some(w)) = (note, &tab.web) else {
                let _ = reply.send(Ok(format!("{head}\n{}", note.unwrap_or("(no page)"))));
                return;
            };
            let max = args["max_chars"].as_u64().unwrap_or(20_000).clamp(200, 200_000) as usize;
            let id = q.id;
            let ran = w.evaluate_script_with_callback(&format!("window.__gxNet ? window.__gxNet.body({id}) : null"), move |raw| {
                let body = match serde_json::from_str::<Value>(&raw) {
                    Ok(Value::String(s)) => s,
                    _ => "(body unavailable)".into(),
                };
                let _ = reply.send(Ok(format!("{head}\n\n{}", cut(&body, max))));
            });
            if let Err(e) = ran {
                eprintln!("gx: browser_network body: {e}");
            }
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
            out.push_str("\n(browser_network with id shows a fetch or XMLHttpRequest response body)");
            out
        }));
    }

    /// browser_screenshot: the visible page, or one element, as an image.
    fn screenshot_tool(&self, args: &Value, reply: Reply) {
        let Some(w) = &self.tab.web else {
            let _ = reply.send(Err("No page is open".into()));
            return;
        };
        if !self.visible {
            let _ = reply.send(Err("The browser panel is covered or hidden; screenshots show what's on screen".into()));
            return;
        }
        let element = args["ref"].as_u64().unwrap_or(0);
        let full = args["full_page"].as_bool() == Some(true);
        // The area in CSS pixels from the viewport's top left, scrolling an
        // element into view first. WebKit only pictures what's on screen.
        let script = format!(
            "(() => {{ const n = {element}; let x = 0, y = 0, w = innerWidth, h = innerHeight; \
             if (n) {{ const e = window.__gxRefs?.byId.get(n)?.ref.deref(); \
               if (!e || !e.isConnected) return {{error: 'Ref ' + n + ' is gone; call browser_find again'}}; \
               e.scrollIntoView({{block: 'nearest', inline: 'nearest'}}); const r = e.getBoundingClientRect(); \
               x = Math.max(0, r.x); y = Math.max(0, r.y); w = Math.min(r.right, innerWidth) - x; h = Math.min(r.bottom, innerHeight) - y; }} \
             return {{x, y, w, h}}; }})()"
        );
        #[cfg(target_os = "macos")]
        {
            let shots = self.shots.clone();
            let ran = w.evaluate_script_with_callback(&script, move |raw| {
                let area: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                shots.lock().unwrap().push((area, element, full, reply.clone()));
            });
            if let Err(e) = ran {
                eprintln!("gx: browser_screenshot: {e}");
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (w, script, element, full);
            let _ = reply.send(Err("Screenshots of the browser panel are only available on macOS so far".into()));
        }
    }

    /// Picture the areas pages measured for browser_screenshot.
    #[cfg(target_os = "macos")]
    fn take_shots(&mut self) {
        let shots: Vec<_> = self.shots.lock().unwrap().drain(..).collect();
        for (area, element, full, reply) in shots {
            if let Some(e) = area["error"].as_str() {
                let _ = reply.send(Err(e.to_string()));
                continue;
            }
            let Some(w) = &self.tab.web else {
                let _ = reply.send(Err("No page is open".into()));
                continue;
            };
            let n = |k: &str| area[k].as_f64().unwrap_or(0.0);
            let (x, y, wide, high) = (n("x"), n("y"), n("w").max(1.0), n("h").max(1.0));
            // CSS pixels, at most 1600 wide: legible, and cheap for the
            // model to look at.
            let width = wide.min(1600.0);
            let caption = format!(
                "Screenshot, {wide:.0}×{high:.0} CSS pixels{}{}",
                if element > 0 { format!(" of ref {element}") } else { String::new() },
                if full { " (the visible part: WebKit only pictures what's on screen; scroll for more)" } else { "" },
            );
            crate::native_input::snapshot(&crate::native_input::view_of(w), (x, y, wide, high), width, move |png| {
                let _ = reply.send(png.and_then(|png| jpeg_reply(&png, width as u32, &caption)));
            });
        }
    }

    /// browser_eval: run an expression, waiting up to 20 s if it's a promise.
    /// A web view's script callback can't wait for a promise, so the page
    /// keeps the answer and `poll_evals` collects it.
    fn eval_tool(&mut self, args: &Value, reply: Reply) {
        let Some(w) = &self.tab.web else {
            let _ = reply.send(Err("No page is open".into()));
            return;
        };
        self.next_eval += 1;
        let id = self.next_eval;
        let expression = Value::from(args["expression"].as_str().unwrap_or_default());
        let script = format!(
            "(() => {{ const box = window.__gxEval || (window.__gxEval = {{}}); box[{id}] = null; \
             (async () => {{ const r = await Promise.race([(0, eval)({expression}), \
               new Promise((_, no) => setTimeout(() => no(new Error('the promise took over 20 s')), 20000))]); \
               if (r === undefined) return 'undefined'; \
               if (r instanceof Node) return r.outerHTML ? r.outerHTML.slice(0, 5000) : String(r); \
               return typeof r === 'string' ? r : JSON.stringify(r, null, 2); }})() \
             .then((ok) => {{ box[{id}] = {{ok: String(ok)}}; }}, (e) => {{ box[{id}] = {{err: String((e && e.message) || e)}}; }}); \
             return true; }})()"
        );
        let now = Instant::now();
        match w.evaluate_script(&script) {
            Ok(()) => self.evals.push((id, reply, now, now + Duration::from_secs(25))),
            Err(e) => { let _ = reply.send(Err(format!("Error: {e}"))); }
        }
    }

    /// Collect browser_eval answers the page has kept, and look again for
    /// the ones still running.
    fn poll_evals(&mut self, now: Instant) {
        let answers: Vec<(u64, String)> = self.eval_answers.lock().unwrap().drain(..).collect();
        for (id, raw) in answers {
            let answer = serde_json::from_str::<Value>(&raw).ok().and_then(|v| match v {
                Value::String(s) => serde_json::from_str::<Value>(&s).ok(),
                other => Some(other),
            });
            let Some(answer) = answer.filter(Value::is_object) else { continue };
            if let Some(i) = self.evals.iter().position(|e| e.0 == id) {
                let (_, reply, _, _) = self.evals.remove(i);
                let _ = reply.send(match answer["err"].as_str() {
                    Some(e) => Err(format!("Error: {e}")),
                    None => Ok(answer["ok"].as_str().unwrap_or_default().to_string()),
                });
            }
        }
        let Some(w) = &self.tab.web else { return };
        let mut i = 0;
        while i < self.evals.len() {
            let (id, _, next, deadline) = self.evals[i];
            if now >= deadline {
                let (_, reply, _, _) = self.evals.remove(i);
                let _ = reply.send(Err("Error: the page didn't answer (it may have navigated away)".into()));
                continue;
            }
            if now >= next {
                self.evals[i].2 = now + Duration::from_millis(50);
                let slot = self.eval_answers.clone();
                let _ = w.evaluate_script_with_callback(
                    &format!("(() => {{ const b = window.__gxEval, r = b && b[{id}]; if (r) delete b[{id}]; return r ? JSON.stringify(r) : null; }})()"),
                    move |raw| slot.lock().unwrap().push((id, raw)),
                );
            }
            i += 1;
        }
    }

    pub fn show_sign_in(&mut self) {
        self.notice = Some("Sign in here, then choose Resume agent. This sign-in is shared by this conversation's tabs.".into());
        if self.tab.url.is_empty() { self.editing_address = true; }
    }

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
        self.load_waiters.clear();
        self.evals.clear();
        self.answers.lock().unwrap().clear();
    }

    /// Run a page tool for a job; its answer comes back through `answers`.
    fn ask(&self, id: u64, page_tool: &str, args: &Value) -> Result<(), String> {
        let w = self.tab.web.as_ref().ok_or("The browser isn't ready")?;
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
            if let (Some(saved), Some(w)) = (self.text_switches.take(), &self.tab.web) {
                restore_switches(w, saved);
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
                // A hidden view can't take real clicks; `verify` then clicks by script.
                if !a["offscreen"].as_bool().unwrap_or(false) && self.visible {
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
                self.agent_input(now);
                if self.text_switches.is_none() {
                    self.text_switches = self.tab.web.as_ref().map(suspend_switches);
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
                    self.settle(reply, format!("{text} and pressed Enter"), job.before.clone(), now);
                } else {
                    let _ = reply.send(Ok(format!("{text}{}", self.changes_since(&job.before))));
                }
            }
            (JobKind::Press, _, _) => {
                let key = job.args["key"].as_str().unwrap_or_default().to_string();
                self.agent_input(now);
                match self.native(|v| native_press(v, &key)) {
                    Ok(()) => {
                        let at = a["desc"].as_str().map(|d| format!(" in {d}")).unwrap_or_default();
                        self.settle(reply, format!("Pressed {key}{at}"), job.before.clone(), now);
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
    fn settle(&mut self, reply: Reply, text: String, before: Marks, now: Instant) {
        self.settling.push(Settling {
            reply,
            text,
            before,
            earliest: now + Duration::from_millis(700),
            latest: now + Duration::from_secs(15),
        });
    }

    fn agent_input(&mut self, now: Instant) {
        self.agent_input_until = Some(now + Duration::from_millis(1500));
    }

    fn native(&self, f: impl FnOnce(&WebView) -> Result<(), String>) -> Result<(), String> {
        f(self.tab.web.as_ref().ok_or("The browser isn't ready")?)
    }

    fn set_url(&mut self, url: String) {
        // The empty page the view starts on isn't somewhere you went.
        if url == "about:blank" && self.tab.url.is_empty() {
            return;
        }
        if url != self.tab.url {
            self.tab.url = url.clone();
            if !self.editing_address {
                self.address.set_text(&url);
            }
        }
    }

    fn load(&mut self, url: &str) {
        self.tab.url = url.to_string();
        self.address.set_text(url);
        self.editing_address = false;
        self.tab.loading = true;
        self.error = None;
        if let Some(w) = &self.tab.web {
            let _ = w.load_url(url);
        }
    }

    /// Load an address, a URL without a scheme, or search words.
    pub fn go(&mut self, input: &str) {
        let url = normalize(input);
        if url.is_empty() {
            return;
        }
        self.cancel_calls("The user navigated the browser");
        self.notice = None;
        self.load(&url);
    }

    pub fn back(&mut self) {
        if let Some(w) = &self.tab.web {
            let _ = w.go_back();
        }
    }

    pub fn forward(&mut self) {
        if let Some(w) = &self.tab.web {
            let _ = w.go_forward();
        }
    }

    pub fn reload(&mut self) {
        if let Some(w) = &self.tab.web {
            let _ = w.reload();
        }
    }

    fn stop(&mut self) {
        self.cancel_calls("The user stopped the page");
        self.run("window.stop()");
        self.tab.loading = false;
    }

    fn run(&self, js: &str) {
        if let Some(w) = &self.tab.web {
            let _ = w.evaluate_script(js);
        }
    }

    fn reset_tab_ui(&mut self) {
        self.address.set_text(&self.tab.url);
        self.editing_address = false;
        self.release_focus();
        self.error = None;
        self.placed = None;
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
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

    /// Open or close the page's Web Inspector, in a window of its own.
    pub fn toggle_devtools(&self) {
        if let Some(w) = &self.tab.web {
            if w.is_devtools_open() {
                w.close_devtools();
            } else {
                w.open_devtools();
            }
        }
    }

    /// Run one of the page's editing commands (copy, cut, paste, selectAll,
    /// undo, redo) for gx's shortcuts while the page has the keyboard.
    fn edit(&self, command: &str) {
        let Some(w) = &self.tab.web else { return };
        #[cfg(target_os = "macos")]
        crate::native_input::edit(&crate::native_input::view_of(w), command);
        #[cfg(not(target_os = "macos"))]
        {
            // WebView2 and WebKitGTK take these keys themselves.
            let _ = (w, command);
        }
    }

    /// Give keyboard focus back to gx after the page had it.
    pub fn release_focus(&mut self) {
        self.page_focused = false;
        if let Some(w) = &self.tab.web {
            let _ = w.focus_parent();
        }
    }

    /// Create the current tab's web view the first time it shows. It needs
    /// the native window, which only a render pass has.
    pub fn ensure(&mut self, window: &Window) {
        if self.tab.web.is_some() || !self.open || self.error.is_some() {
            return;
        }
        let start = self.tab.start.take().or_else(|| (!self.tab.url.is_empty()).then(|| self.tab.url.clone()));
        match build_view(window, self.tab.events.clone(), start.as_deref().unwrap_or("about:blank")) {
            Ok(w) => {
                self.tab.web = Some(w);
                // A new web view starts out showing.
                self.visible = true;
                self.tab.loading = start.is_some();
            }
            Err(e) => self.error = Some(format!("Couldn't start the browser: {e}")),
        }
        self.placed = None;
    }

    /// Move the web view onto the area the panel reserved, and hide it while
    /// something gx draws (a menu, the palette) needs to sit on top.
    pub fn place(&mut self, bounds: Bounds<Pixels>, show: bool) {
        let Some(w) = &self.tab.web else { return };
        if self.placed != Some(bounds) {
            let _ = w.set_bounds(rect_of(bounds));
            self.placed = Some(bounds);
        }
        if self.visible != show {
            let _ = w.set_visible(show);
            self.visible = show;
            if !show && self.page_focused {
                self.release_focus();
            }
        }
    }

    /// Where the page is, while it's on screen.
    pub fn page_bounds(&self) -> Option<Bounds<Pixels>> {
        self.placed.filter(|_| self.visible && self.tab.web.is_some())
    }

    /// Take the page off screen. Hidden web views are throttled by the OS,
    /// so a hidden panel costs next to nothing.
    pub fn hide(&mut self) {
        if let Some(w) = &self.tab.web {
            if self.visible {
                let _ = w.set_visible(false);
            }
        }
        self.visible = false;
    }
}

/// gpui's bounds (window points, top left) as wry's.
pub(crate) fn rect_of(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        position: dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
        size: dpi::LogicalSize::new(f64::from(bounds.size.width).max(1.), f64::from(bounds.size.height).max(1.)).into(),
    }
}

/// A web view for the browser panel, reporting into `events`.
fn build_view(window: &Window, events: Events, start: &str) -> Result<WebView, String> {
    let (e1, e2, e3, e4) = (events.clone(), events.clone(), events.clone(), events);
    let built = WebViewBuilder::new()
        .with_url(start)
        .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
        .with_accept_first_mouse(true)
        .with_focused(false)
        .with_devtools(true)
        .with_back_forward_navigation_gestures(true)
        .with_initialization_script(PAGE_HOOKS)
        .with_on_page_load_handler(move |event, url| {
            e1.borrow_mut().push(match event {
                PageLoadEvent::Started => Event::Loading(url),
                PageLoadEvent::Finished => Event::Loaded(url),
            });
        })
        .with_document_title_changed_handler(move |title| e2.borrow_mut().push(Event::Title(title)))
        // Links that open a new window load in a new tab of the panel.
        .with_new_window_req_handler(move |url, _| {
            e3.borrow_mut().push(Event::NewWindow(url));
            NewWindowResponse::Deny
        })
        // Downloads go to the Downloads folder, as in any browser.
        .with_download_started_handler(|url, path| {
            let Some(dir) = dirs::download_dir() else { return false };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .or_else(|| url.rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string))
                .unwrap_or_else(|| "download".into());
            *path = dir.join(name);
            true
        })
        .with_ipc_handler(move |req| {
            let Ok(m) = serde_json::from_str::<Value>(req.body()) else { return };
            let text = |k: &str| m[k].as_str().unwrap_or_default().to_string();
            let event = match m["k"].as_str().unwrap_or_default() {
                "focus" => Event::Focused,
                "url" => Event::Url(text("url")),
                "log" => Event::Log {
                    level: match m["level"].as_str().unwrap_or_default() {
                        "error" => "error",
                        "warning" => "warning",
                        "info" => "info",
                        "debug" => "debug",
                        _ => "log",
                    },
                    source: text("source"),
                    text: text("text"),
                },
                "net" => Event::Net(m),
                _ => return,
            };
            e4.borrow_mut().push(event);
        })
        .build_as_child(window)
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    crate::native_input::enable_dialogs(&crate::native_input::view_of(&built));
    Ok(built)
}

/// The alert, confirm or prompt a page is showing, as (kind, message).
fn page_dialog() -> Option<(String, String)> {
    #[cfg(target_os = "macos")]
    return crate::native_input::DIALOG.lock().unwrap().clone();
    #[cfg(not(target_os = "macos"))]
    None
}

/// A PNG from WebKit as an image reply: JPEG, at most `width` pixels wide.
#[cfg(target_os = "macos")]
fn jpeg_reply(png: &[u8], width: u32, caption: &str) -> Result<String, String> {
    use base64::Engine;
    let mut img = image::load_from_memory(png).map_err(|e| format!("Couldn't read the screenshot: {e}"))?;
    if img.width() > width.max(1) {
        img = img.resize(width, u32::MAX, image::imageops::FilterType::Triangle);
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode_image(&img.to_rgb8())
        .map_err(|e| format!("Couldn't encode the screenshot: {e}"))?;
    Ok(browser_mcp::image_reply("image/jpeg", &base64::engine::general_purpose::STANDARD.encode(jpeg), caption))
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
        self.browser.hide();
        self.browser = Browser::default();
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

    /// Whether the page has the keyboard. The web view takes typing itself;
    /// gx only steps its editing keys aside and handles its shortcuts.
    pub fn browser_has_focus(&self) -> bool {
        self.palette.is_none() && !self.settings && self.browser.open && self.browser.page_focused && self.browser.tab.web.is_some()
    }

    /// Something gx draws that would sit over the page: the native view
    /// would hide it, so the page steps aside while it shows.
    pub(crate) fn page_covered(&self, cx: &gpui::App) -> bool {
        self.covered
            || self.palette.is_some()
            || self.settings
            || self.shortcuts
            || self.sidebar
            // Only the panes the inbox reaches over.
            || (self.inbox_shown && f32::from(self.pane.origin.x) < crate::inbox::WIDTH * self.zoom)
            || self.model_menu
            || self.mode_menu
            || self.confirm_delete.is_some()
            || cx.has_active_drag()
    }

    /// Shortcuts while the page has the keyboard. Typing and the page's own
    /// keys go straight to the web view; ⌘ keys reach gx first, so the
    /// editing ones are handed back to the page here.
    pub fn browser_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.browser_has_focus() {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        // ⌥⌘I (Ctrl+Shift+I elsewhere) opens the Web Inspector, as in Safari and Chrome.
        let devtools_keys = if cfg!(target_os = "macos") { m.platform && m.alt } else { m.control && m.shift };
        if devtools_keys && key == "i" {
            self.browser.toggle_devtools();
            cx.stop_propagation();
            return;
        }
        if !cfg!(target_os = "macos") || !m.platform || m.alt || m.control {
            return;
        }
        let command = match (key, m.shift) {
            ("c", false) => "copy",
            ("x", false) => "cut",
            ("v", false) => "paste",
            ("a", false) => "selectAll",
            ("z", false) => "undo",
            ("z", true) => "redo",
            _ => return,
        };
        self.browser.edit(command);
        cx.stop_propagation();
    }

    /// Typed text never comes through gx while the page has the keyboard:
    /// the web view takes it directly.
    pub fn browser_insert_text(&mut self, _text: &str) -> bool {
        false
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

        // The web view is a native view on top of this area. gx's own menus
        // and the palette would be hidden under it, so it steps aside then.
        // A blank page would be a white slab in dark mode; show the hint instead.
        let show = b.open && !b.tab.url.is_empty() && !self.page_covered(cx);
        let view = cx.entity();
        let surface = canvas(
            move |bounds, _, _| bounds,
            move |_, bounds, _, cx| {
                view.update(cx, |this, _| this.browser.place(bounds, show));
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
            .border_1()
            .border_color(rgba(0x0000000f))
            .child(surface);
        // These show only while the view is out of the way.
        if let Some(e) = &b.error {
            content = content.child(div().absolute().top(px(20.)).left(px(20.)).right(px(20.)).text_size(px(12.5)).text_color(rgb(MUTED)).child(e.clone()));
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
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn addresses() {
        assert_eq!(normalize("example.com"), "https://example.com");
        assert_eq!(normalize("localhost:3000/x"), "http://localhost:3000/x");
        assert_eq!(normalize("https://a.b/c"), "https://a.b/c");
        assert_eq!(normalize("rust gpui"), "https://duckduckgo.com/?q=rust+gpui");
        assert_eq!(normalize("hello"), "https://duckduckgo.com/?q=hello");
        assert_eq!(normalize("  "), "");
    }

    #[test]
    fn requests_from_the_page() {
        let mut tab = Tab::default();
        record_request(&mut tab, &json!({"ph": "start", "id": 1, "method": "POST", "url": "https://a.b/api", "type": "fetch"}));
        record_request(&mut tab, &json!({"ph": "res", "url": "https://a.b/app.js", "type": "script", "status": 200, "ms": 12.0, "bytes": 2048.0}));
        record_request(&mut tab, &json!({"ph": "res", "url": "data:image/png;base64,AA"}));
        assert_eq!(tab.network.len(), 2);
        assert!(!tab.network[0].done());
        record_request(&mut tab, &json!({"ph": "end", "id": 1, "status": 500, "mime": "application/json", "ms": 30.0}));
        let q = &tab.network[0];
        assert!(q.failed() && q.done());
        assert_eq!(q.line(), "#1 POST https://a.b/api → 500 [fetch] 30 ms");
        assert_eq!(tab.network[1].line(), "#2 GET https://a.b/app.js → 200 [script] 12 ms 2.0 KB");
    }

    #[test]
    fn errors_are_kept_for_the_run_panel() {
        let mut tab = Tab::default();
        push_log(&mut tab, "log", "console", "hi".into());
        push_log(&mut tab, "error", "exception", "boom".into());
        push_log(&mut tab, "error", "exception", "boom".into());
        assert_eq!(tab.page_errors, vec!["boom".to_string()]);
        assert_eq!(tab.console.len(), 3);
    }
}
