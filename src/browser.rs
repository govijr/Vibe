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
//! initialization script (`browser_hooks.js`) reports the console, errors
//! and the page's requests for browser_console and browser_network. Pages
//! can forge those reports, so the address shown never comes from them.

use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

use gpui::{canvas, div, prelude::*, relative, AnyElement, Bounds, Context, KeyDownEvent, Pixels, RenderImage, Window};
use serde_json::Value;
use wry::raw_window_handle::HasWindowHandle;
use wry::{dpi, NewWindowFeatures, NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, Rect, WebView, WebViewBuilder};

use crate::{
    browser_mcp::{self, Call},
    editor::{Editor, PromptElement},
    theme::{px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED},
};

/// What a web view reports. Its callbacks run on the main thread but
/// outside gpui, so they queue here and `drain` applies them.
enum Event {
    /// A load began (macOS). `Loading` comes once its page shows.
    Starting,
    Loading(String),
    Loaded(String),
    /// A load failed; see `Failure`. `cancelled`: stopped, or now a download.
    Failed { url: String, message: String, before_page: bool, cancelled: bool },
    /// The process drawing the page died.
    Crashed,
    /// The page says its URL changed without a load (pushState, a
    /// #fragment). Only a hint: `moved_to` asks the web view where it is.
    Moved,
    Title(String),
    /// The page opened a new window, to show as this tab.
    NewWindow(Box<Tab>),
    /// The page wanted a new window, but `MAX_TABS` are open.
    TabsFull,
    /// The page closed its window (macOS).
    Closed,
    /// The page took keyboard focus (a click or tab into it).
    Focused,
    Log { level: &'static str, source: String, text: String },
    Net(Value),
}

type Events = Rc<Queue>;

/// What a web view has reported since gx last looked. Things you can see
/// wake gx at once. Logs and requests don't: they wait for the next tick
/// (a tool call sets one off), keeping only as many as a tab would, so a
/// page that logs nonstop costs neither redraws nor memory.
#[derive(Default)]
struct Queue(RefCell<VecDeque<Event>>);

impl Queue {
    fn push(&self, event: Event) {
        let mut queue = self.0.borrow_mut();
        let same: Option<fn(&Event) -> bool> = match event {
            Event::Log { .. } => Some(|e| matches!(e, Event::Log { .. })),
            Event::Net(_) => Some(|e| matches!(e, Event::Net(_))),
            _ => None,
        };
        let Some(same) = same else {
            // One waiting hint says as much as a thousand, unless a new page
            // has started since: the first was about the page before it.
            let repeat = match event {
                Event::Moved => queue.iter().rev().take_while(|e| !matches!(e, Event::Loading(_))).any(|e| matches!(e, Event::Moved)),
                Event::Focused => queue.iter().any(|e| matches!(e, Event::Focused)),
                _ => false,
            };
            if !repeat {
                queue.push_back(event);
                drop(queue);
                crate::wake::poke();
            }
            return;
        };
        if queue.iter().filter(|e| same(e)).count() >= LOG_KEEP {
            if let Some(oldest) = queue.iter().position(same) {
                queue.remove(oldest);
            }
        }
        queue.push_back(event);
    }

    fn take(&self) -> VecDeque<Event> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// Why the page isn't showing. The panel says so in its place.
pub struct Failure {
    url: String,
    message: String,
}

#[derive(Default)]
pub struct Tab {
    web: Option<WebView>,
    events: Events,
    /// Where a tab that has no view yet (a popup, except on macOS) starts.
    start: Option<String>,
    /// The tab whose page opened this one, known by its queue. Like any
    /// browser, gx lets a page close only tabs that pages opened.
    opener: Option<Weak<Queue>>,
    /// Its page closed it; `drain` takes it away.
    closed: bool,
    /// Counts this tab towards `MAX_TABS`.
    _counted: Option<Rc<()>>,
    pub url: String,
    /// The address of the page actually showing. `url` may already be where
    /// you asked to go next.
    committed: String,
    pub title: String,
    pub loading: bool,
    /// A load has begun but its page doesn't show yet, so the page that
    /// does is the one before. Only macOS says; see `in_flight`.
    starting: bool,
    /// Loads begun so far, to tell whether an action set one off.
    starts: u64,
    /// Since when the web view has been idle while `loading` is still set.
    idle_since: Option<Instant>,
    pub failure: Option<Failure>,
    /// Keeps loads reported while the tab lives.
    #[cfg(target_os = "macos")]
    _loads: Option<crate::native_input::LoadReports>,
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

impl Tab {
    fn set_view(&mut self, view: View, count: &Rc<()>) {
        self.web = Some(view.web);
        #[cfg(target_os = "macos")]
        {
            self._loads = Some(view.loads);
        }
        self._counted.get_or_insert_with(|| count.clone());
    }

    /// A new page is showing: what's known about the last one is out of date.
    fn page_started(&mut self, url: &str) {
        self.committed = url.to_string();
        self.failure = None;
        self.page_errors.clear();
        self.document += 1;
        self.loading = true;
        self.starting = false;
        self.idle_since = None;
    }

    fn load_began(&mut self) {
        self.starting = true;
        self.starts += 1;
    }

    /// Whether a load is on its way but doesn't show yet. Checked against
    /// the web view, as some loads are dropped without a word.
    fn in_flight(&self) -> bool {
        self.starting && self.view_loading() != Some(false)
    }

    /// Whether the web view is loading, where the platform can say.
    fn view_loading(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        return self.web.as_ref().map(|w| crate::native_input::is_loading(&crate::native_input::view_of(w)));
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// Take a load's failure. Returns why it failed, unless it was only
    /// cancelled, or None when another load has already taken its place.
    fn load_failed(&mut self, url: String, message: String, before_page: bool, cancelled: bool) -> Option<Option<String>> {
        if self.view_loading() == Some(true) {
            return None;
        }
        self.loading = false;
        self.starting = false;
        self.idle_since = None;
        if cancelled {
            return Some(None);
        }
        let url = if url.is_empty() { self.url.clone() } else { url };
        push_log(self, "error", "network", format!("Couldn't load {url}: {message}"));
        if before_page {
            self.failure = Some(Failure { url, message: message.clone() });
        }
        Some(Some(message))
    }

    fn crashed(&mut self) {
        self.loading = false;
        self.idle_since = None;
        self.failure = Some(Failure { url: self.url.clone(), message: "The page stopped working".into() });
    }

    /// Not every load ends in an event (a jump to a #fragment has none), so
    /// `loading` also ends once the web view has been idle for a moment.
    fn settle_loading(&mut self, now: Instant) -> bool {
        if !self.loading || self.view_loading() != Some(false) {
            self.idle_since = None;
            return false;
        }
        if now.duration_since(*self.idle_since.get_or_insert(now)) < LOAD_IDLE {
            return false;
        }
        self.loading = false;
        self.idle_since = None;
        // Some addresses (a blocked port, say) WebKit drops without a word,
        // leaving a blank page or the one before.
        let at = self.web.as_ref().and_then(|w| w.url().ok()).unwrap_or_default();
        // (A popup stays at about:blank until its first page shows.)
        if self.failure.is_none() && self.url != "about:blank" && !arrived(&self.url, &at) {
            let message = "The browser didn't open this address. It may use a port or kind of link that's blocked.".to_string();
            push_log(self, "error", "network", format!("Couldn't load {}: {message}", self.url));
            self.failure = Some(Failure { url: self.url.clone(), message });
        }
        true
    }

    /// Where the page moved to without loading, as the web view tells it.
    fn moved_to(&self) -> Option<String> {
        let url = self.web.as_ref()?.url().ok()?;
        same_site(&self.committed, &url).then_some(url)
    }
}

/// The most tabs pages can open, as each one is a live page.
const MAX_TABS: usize = 20;

/// How long a web view is idle before a load with no ending counts as done.
const LOAD_IDLE: Duration = Duration::from_millis(500);

/// How often `loading` is checked against the web view.
const LOAD_CHECK: Duration = Duration::from_millis(250);

/// Whether a page at `from` can be at `to` without loading. Pages can only
/// move within their origin. The web view already gives a load's address
/// before its page shows, so without this a page could start a load that
/// never finishes and wear the other site's address meanwhile.
fn same_site(from: &str, to: &str) -> bool {
    let (Ok(mut from), Ok(mut to)) = (url::Url::parse(from), url::Url::parse(to)) else { return false };
    if from.origin().is_tuple() {
        return from.origin() == to.origin();
    }
    // about:, data: and file: pages have no origin to compare.
    from.set_fragment(None);
    to.set_fragment(None);
    from == to
}

/// Whether a web view that's `at` one address is on the page at `wanted`,
/// for loads that ended without saying so.
fn arrived(wanted: &str, at: &str) -> bool {
    let (Ok(mut wanted), Ok(mut at)) = (url::Url::parse(wanted), url::Url::parse(at)) else { return wanted == at };
    wanted.set_fragment(None);
    at.set_fragment(None);
    wanted == at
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
const PAGE_HOOKS: &str = include_str!("browser_hooks.js");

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
    /// When a click was sent, while it's on its way to the page.
    sent: Option<Instant>,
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
    /// The tab's `document` and `starts`.
    document: u64,
    starts: u64,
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
    began: Instant,
}

/// The longest an action is given to show an effect, when it starts no load.
const EFFECT: Duration = Duration::from_millis(700);

/// The longest an action waits for a load it started.
const ACTION_LOAD: Duration = Duration::from_secs(15);

/// How long a click has to reach the page before script clicks instead.
const LANDING: Duration = Duration::from_millis(150);

/// How long nothing may happen before an action counts as settled, and
/// before a page still loading images and the like counts as usable.
const SETTLED_MS: f64 = 150.;
const USABLE_MS: f64 = 300.;

/// A navigation waiting for its page.
struct LoadWaiter {
    reply: Reply,
    deadline: Instant,
    /// The page it's waiting for comes after this many documents.
    after: u64,
}

/// What browser_quiet.js answers. The page could make it up, so it can only
/// end a wait early; the limits above still end every one.
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(default)]
struct Quiet {
    /// The document is parsed, and has something in it.
    ready: bool,
    body: bool,
    /// Something visibly changed since the action.
    seen: bool,
    /// Requests, short timers, animations and scripts under way.
    busy: u64,
    /// For how many milliseconds nothing has happened.
    idle: f64,
}

impl Quiet {
    /// Whether the action showed an effect that has played out. One that
    /// shows nothing is given its whole time: it may only be slow to start.
    fn settled(&self) -> bool {
        self.seen && self.busy == 0 && self.idle >= SETTLED_MS
    }

    /// Whether a new page can be used, though it may still be loading.
    fn usable(&self, loading: bool) -> bool {
        self.ready && self.body && self.busy == 0 && self.idle >= if loading { USABLE_MS } else { SETTLED_MS }
    }
}

/// Asks the page whether it's quiet, one question at a time.
#[derive(Default)]
struct QuietCheck {
    /// Numbers the questions; only the newest one's answer counts.
    id: u64,
    asked: Option<Instant>,
    next: Option<Instant>,
    answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

impl QuietCheck {
    /// Drop the question under way: it was about something else.
    fn forget(&mut self) {
        self.id += 1;
        self.asked = None;
        self.next = None;
    }

    /// The page's answer if one has come, asking again when it's time.
    /// `fresh`: the page is one the action opened.
    fn poll(&mut self, web: Option<&WebView>, fresh: bool, now: Instant) -> Option<Quiet> {
        let answers: Vec<(u64, String)> = self.answers.lock().unwrap().drain(..).collect();
        let answer = answers.into_iter().find(|(id, _)| *id == self.id && self.asked.is_some());
        if answer.is_some() {
            self.asked = None;
            self.next = Some(now + Duration::from_millis(30));
        }
        // A page that went away may never answer; ask its successor.
        let free = self.asked.is_none_or(|t| now.duration_since(t) > Duration::from_secs(1));
        if let (Some(w), true, true) = (web, free, self.next.is_none_or(|t| now >= t)) {
            self.id += 1;
            let (id, slot) = (self.id, self.answers.clone());
            let script = format!("{QUIET_JS}({{\"fresh\":{fresh}}})");
            if w.evaluate_script_with_callback(&script, move |raw| slot.lock().unwrap().push((id, raw))).is_ok() {
                self.asked = Some(now);
            }
        }
        answer.and_then(|(_, raw)| serde_json::from_str(&raw).ok())
    }
}

const QUIET_JS: &str = include_str!("browser_quiet.js");

/// Whether gx can tell early that an action has played out. That takes
/// hearing of loads before their pages show, as macOS's web view tells.
const SETTLES_EARLY: bool = cfg!(target_os = "macos");

/// A browser_wait, checking the page now and then.
struct Waiting {
    reply: Reply,
    args: Value,
    /// What it's waiting for, to say so.
    what: String,
    began: Instant,
    deadline: Instant,
    next: Instant,
    /// The check under way, by number, and since when.
    asked: Option<(u64, Instant)>,
    answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

const WAIT_JS: &str = include_str!("browser_wait.js");

/// How often browser_wait looks, at most.
const WAIT_CHECK: Duration = Duration::from_millis(100);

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
    /// Shared with each tab, so its count is the number of tabs and one.
    tab_count: Rc<()>,
    /// The tab the agent last used or was told of, known by its queue. If
    /// another is showing, it hears so before anything it does lands there.
    agent_tab: Option<Weak<Queue>>,
    pub open: bool,
    pub agent_paused: bool,
    pub address: Editor,
    pub editing_address: bool,
    /// Where the view was last put, and whether it's showing.
    placed: Option<Bounds<Pixels>>,
    visible: bool,
    error: Option<String>,
    /// A one-line status note over the page.
    pub notice: Option<String>,
    /// Whether keys go to the page rather than gx.
    pub page_focused: bool,
    /// Agent tool calls waiting their turn, or for the view to exist.
    queued: Vec<Call>,
    active_call: Option<ActiveCall>,
    /// Navigations waiting for the page to finish loading.
    load_waiters: Vec<LoadWaiter>,
    /// Clicks, submits and key presses that are done; they wait a moment for
    /// any page load they set off, so the agent's next read sees the new page.
    settling: Vec<Settling>,
    /// What the page says about having settled; see `Quiet`.
    quiet: QuietCheck,
    /// The browser_wait under way.
    waiting: Option<Waiting>,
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

    /// Apply what the pages reported. Returns true when something gx shows
    /// changed; console lines and requests alone aren't drawn anywhere.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        // Tabs open and close once every event has reached its own tab.
        let (mut behind, mut in_front) = (Vec::new(), Vec::new());
        // Background tabs only keep their title, address and logs current.
        for tab in &mut self.tabs {
            for e in tab.events.take() {
                changed |= !matches!(e, Event::Log { .. } | Event::Net(_));
                match e {
                    Event::Starting => tab.load_began(),
                    Event::Loading(url) => {
                        tab.page_started(&url);
                        tab.url = url;
                    }
                    Event::Loaded(_) if tab.in_flight() => {}
                    Event::Loaded(url) => {
                        tab.loading = false;
                        if same_site(&tab.committed, &url) { tab.url = url; }
                    }
                    Event::Failed { url, message, before_page, cancelled } => {
                        tab.load_failed(url, message, before_page, cancelled);
                        if let Some(f) = &tab.failure { tab.url = f.url.clone(); }
                    }
                    Event::Crashed => tab.crashed(),
                    Event::Moved => {
                        if let Some(url) = tab.moved_to() { tab.url = url; }
                    }
                    Event::Title(t) => tab.title = t,
                    Event::Log { level, source, text } => push_log(tab, level, &source, text),
                    Event::Net(m) => record_request(tab, &m),
                    // Opened behind too, so nothing pushes aside the page you're on.
                    Event::NewWindow(t) => behind.extend(t.web.is_some().then_some(*t)),
                    Event::Closed => tab.closed = tab.opener.is_some(),
                    Event::TabsFull => push_log(tab, "warning", "gx", TABS_FULL.into()),
                    Event::Focused => {}
                }
            }
        }
        for e in self.tab.events.take() {
            // The Run button counts errors; the rest of the log isn't shown.
            changed |= match &e {
                Event::Log { level, .. } => *level == "error",
                Event::Net(_) => false,
                _ => true,
            };
            match e {
                Event::Starting => self.tab.load_began(),
                // The empty start page isn't a load anyone asked for.
                Event::Loading(url) | Event::Loaded(url) if url == "about:blank" && self.tab.url != "about:blank" => {}
                Event::Loading(url) => {
                    self.tab.page_started(&url);
                    self.set_url(url);
                    // What the page before last said is no guide to this one.
                    self.quiet.forget();
                }
                // The page before finished as the next one was on its way.
                Event::Loaded(_) if self.tab.in_flight() => {}
                Event::Loaded(url) => {
                    self.tab.loading = false;
                    if same_site(&self.tab.committed, &url) { self.set_url(url); }
                    let (document, answer) = (self.tab.document, format!("Loaded {}", self.tab.url));
                    self.load_waiters.retain(|w| {
                        let done = document > w.after;
                        if done { let _ = w.reply.send(Ok(answer.clone())); }
                        !done
                    });
                }
                Event::Failed { url, message, before_page, cancelled } => {
                    if let Some(why) = self.tab.load_failed(url, message, before_page, cancelled) {
                        if let Some(url) = self.tab.failure.as_ref().map(|f| f.url.clone()) {
                            self.set_url(url);
                        }
                        let url = &self.tab.url;
                        let answer = match why {
                            Some(message) => Err(format!("Couldn't load {url}: {message}")),
                            None => Ok(format!("{url} didn't open as a page: it was stopped or became a download")),
                        };
                        self.loads_done(answer);
                    }
                }
                Event::Crashed => {
                    self.tab.crashed();
                    self.cancel_calls("The page stopped working. Use browser_navigate with action reload.");
                }
                Event::Moved => {
                    if let Some(url) = self.tab.moved_to() { self.set_url(url); }
                }
                Event::Title(t) => self.tab.title = t,
                Event::NewWindow(t) => in_front.push(*t),
                Event::Closed => self.tab.closed = self.tab.opener.is_some(),
                Event::TabsFull => {
                    push_log(&mut self.tab, "warning", "gx", TABS_FULL.into());
                    self.notice = Some(TABS_FULL.into());
                }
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
        self.tabs.extend(behind);
        for tab in in_front {
            self.open_tab(tab);
        }
        self.tabs.retain(|t| !t.closed);
        if self.tab.closed {
            self.leave_tab();
            self.tab_changed("The page closed its tab, as sign-in windows do when they're done, so this call stopped there. The tab showing now is the one behind it. Call browser_find again.");
        }
        changed
    }

    /// Answer the navigations waiting for the page.
    fn loads_done(&mut self, answer: Result<String, String>) {
        for w in self.load_waiters.drain(..) {
            let _ = w.reply.send(answer.clone());
        }
    }

    /// A page opened a new window: show it in a new tab, keeping this one.
    fn open_tab(&mut self, tab: Tab) {
        self.hide();
        self.tabs.push(std::mem::replace(&mut self.tab, tab));
        self.reset_tab_ui();
        self.tab_changed("The page opened a new tab, which is showing now, so this call stopped there. Call browser_find again.");
    }

    /// A page changed which tab is showing. The agent's work was on the one
    /// before: the call under way answers once the new one has settled, and
    /// any behind it don't run, as they were meant for another page.
    fn tab_changed(&mut self, text: &str) {
        self.drop_work();
        for call in self.queued.drain(..) {
            let _ = call.reply.send(Err(format!("Not done. {text}")));
            self.agent_tab = Some(Rc::downgrade(&self.tab.events));
        }
        if let Some(mut active) = self.active_call.take() {
            let (reply, result) = mpsc::channel();
            active.result = result;
            self.active_call = Some(active);
            self.agent_tab = Some(Rc::downgrade(&self.tab.events));
            let mut before = self.marks();
            // A load already on its way (the page behind a sign-in window
            // often reloads) is part of what it waits for.
            if self.tab.in_flight() {
                before.starts = before.starts.saturating_sub(1);
            }
            self.settle(reply, text.into(), before, Instant::now());
        }
    }

    /// Drop all work under way on the page.
    fn drop_work(&mut self) {
        self.jobs.clear();
        self.settling.clear();
        self.load_waiters.clear();
        self.waiting = None;
        self.evals.clear();
        self.answers.lock().unwrap().clear();
        self.quiet.forget();
    }

    /// Take the tab showing away, for the one that opened it, or else the newest.
    fn leave_tab(&mut self) {
        self.hide();
        let opener = self.tab.opener.take();
        let next = self.tabs.iter().position(|t| opener.as_ref().is_some_and(|o| o.ptr_eq(&Rc::downgrade(&t.events))));
        self.tab = match next {
            Some(i) => self.tabs.remove(i),
            None => self.tabs.pop().unwrap_or_default(),
        };
        self.reset_tab_ui();
    }

    /// Take tool calls from the agent. They run once the web view exists.
    pub fn enqueue(&mut self, calls: Vec<Call>) {
        self.queued.extend(calls);
    }

    /// Work under way that needs ticking at display rate: page scripts
    /// answer through shared slots, which don't wake gx. A page that's only
    /// loading doesn't count; its events do wake gx.
    pub fn busy(&self) -> bool {
        (self.active_call.is_some() && self.load_waiters.is_empty() && self.waiting.is_none())
            || !self.jobs.is_empty()
            || !self.settling.is_empty()
            || !self.queued.is_empty() && self.active_call.is_none()
            || !self.evals.is_empty()
            || !self.shots.lock().unwrap().is_empty()
    }

    /// How long gx may sleep before the browser next needs a tick.
    pub fn next_poll(&self) -> Duration {
        if self.busy() {
            return Duration::from_millis(16);
        }
        // WebKitGTK only runs while gx turns GTK's loop.
        if cfg!(target_os = "linux") {
            if self.tab.loading || self.tabs.iter().any(|t| t.loading) {
                return Duration::from_millis(16);
            }
            if self.open {
                return Duration::from_millis(50);
            }
        }
        if self.waiting.is_some() || self.load_waiters.iter().any(|w| self.awaits_usable(w)) {
            return Duration::from_millis(30);
        }
        // Waiting on a load: `service` times it out, and can be cancelled.
        let checks = cfg!(target_os = "macos") && (self.tab.loading || self.tabs.iter().any(|t| t.loading && t.web.is_some()));
        if !self.load_waiters.is_empty() || checks { LOAD_CHECK } else { Duration::MAX }
    }

    /// Whether a navigation's page shows and may be usable before it's done.
    fn awaits_usable(&self, w: &LoadWaiter) -> bool {
        SETTLES_EARLY && self.tab.loading && self.tab.document > w.after && !self.tab.in_flight()
    }

    /// Run queued tool calls and time out slow page loads. Returns true when
    /// gx needs to draw again (for one, to open the panel).
    pub fn service(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        // Calls the agent gave up on don't keep gx ticking.
        self.queued.retain(|call| !call.cancelled.load(Ordering::Acquire));
        for tab in &mut self.tabs {
            changed |= tab.settle_loading(now);
        }
        if self.tab.settle_loading(now) {
            changed = true;
            self.loads_done(match &self.tab.failure {
                Some(f) => Err(format!("Couldn't load {}: {}", f.url, f.message)),
                None => Ok(format!("Loaded {}", self.tab.url)),
            });
        }
        let url = self.tab.url.clone();
        self.load_waiters.retain(|w| {
            if now < w.deadline {
                return true;
            }
            let _ = w.reply.send(Ok(format!("Still loading {url}; call browser_read in a moment")));
            false
        });
        if self.agent_paused {
            self.cancel_calls("Browser control is with the user");
            return changed;
        }
        if self.active_call.as_ref().is_some_and(|call| call.cancelled.load(Ordering::Acquire) || now >= call.deadline) {
            self.cancel_calls("Browser action was cancelled or timed out");
        }
        if let Some((kind, message)) = page_dialog() {
            self.cancel_calls(&format!("The page is waiting for the user to answer a {kind} dialog: {}", cut(&message, 300)));
            return changed;
        }
        self.step_jobs(now);
        self.poll_evals(now);
        #[cfg(target_os = "macos")]
        self.take_shots();
        self.poll_settling(now);
        self.poll_usable(now);
        self.poll_waiting(now);
        if let Some(active) = self.active_call.take() {
            match active.result.try_recv() {
                Ok(result) => { let _ = active.reply.send(result); }
                Err(mpsc::TryRecvError::Empty) => self.active_call = Some(active),
                Err(mpsc::TryRecvError::Disconnected) => { let _ = active.reply.send(Err("Browser action ended without a result".into())); }
            }
        }
        if self.active_call.is_some() || self.queued.is_empty() {
            return changed;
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
            // Tabs can change between calls: a sign-in window closes itself,
            // or you switch. Don't press keys on a page the agent hasn't seen.
            let here = Rc::downgrade(&self.tab.events);
            let elsewhere = self.agent_tab.replace(here.clone()).is_some_and(|t| !t.ptr_eq(&here));
            if elsewhere && tool != "browser_open" {
                let at = if self.tab.url.is_empty() { "an empty page" } else { &self.tab.url };
                let text = format!("Not done: the browser is on another tab now, at {at}. Call browser_find to see it.");
                let _ = reply.send(Err(text.clone()));
                for call in self.queued.drain(..) {
                    let _ = call.reply.send(Err(text.clone()));
                }
                break;
            }
            // Under a failed load may be an older page; never act on that one.
            if let Some(f) = self.tab.failure.as_ref().filter(|_| !matches!(tool.as_str(), "browser_open" | "browser_navigate" | "browser_console" | "browser_network")) {
                let _ = reply.send(Err(format!("{} isn't showing: {}. Open another address, or use browser_navigate with action reload.", f.url, f.message.trim_end_matches('.'))));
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
                    let already = self.tab.url == target && self.tab.loading;
                    if !already {
                        self.load(&target);
                    }
                    if let Some(f) = &self.tab.failure {
                        let _ = reply.send(Err(format!("Couldn't load {}: {}", f.url, f.message)));
                        return true;
                    }
                    self.quiet.forget();
                    // Its page may be the one showing already.
                    let showing = already && !self.tab.in_flight() && arrived(&target, &self.tab.committed);
                    let after = self.tab.document.saturating_sub(showing as u64);
                    self.load_waiters.push(LoadWaiter { reply, deadline: now + Duration::from_secs(20), after });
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
                        sent: None,
                        desc: String::new(),
                        deadline: now + Duration::from_secs(30),
                        before: self.marks(),
                    };
                    self.start_job(job, now);
                }
                "browser_navigate" => self.navigate_tool(&args, reply, now),
                "browser_wait" => self.wait_tool(args, reply, now),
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

    /// Answer actions that have played out.
    fn poll_settling(&mut self, now: Instant) {
        // Calls run one at a time, so there's at most one.
        let Some(s) = self.settling.first() else { return };
        let (tab, age) = (&self.tab, now.duration_since(s.began));
        let opened = tab.document != s.before.document;
        // Nothing the page showing now says is about the one on its way.
        let in_flight = tab.starts != s.before.starts && tab.in_flight();
        let mut done = age >= ACTION_LOAD;
        if !done && !in_flight {
            done = age >= EFFECT && !(tab.loading && (opened || !SETTLES_EARLY));
            if !done && SETTLES_EARLY {
                let loading = tab.loading;
                let quiet = self.quiet.poll(self.tab.web.as_ref(), opened, now);
                done = quiet.is_some_and(|q| if opened { q.usable(loading) } else { q.settled() });
            }
        }
        if !done {
            return;
        }
        let s = self.settling.remove(0);
        let url = &self.tab.url;
        let suffix = if in_flight {
            format!("\nStill on {}: the next page hasn't answered yet. Use browser_wait for it", self.tab.committed)
        } else if self.tab.loading {
            format!("\nNow at {url} (parts of it, such as images, are still loading)")
        } else {
            format!("\nNow at {url}")
        };
        let _ = s.reply.send(Ok(format!("{}{suffix}{}", s.text, self.changes_since(&s.before))));
    }

    /// Answer navigations whose page can be used, though images and the
    /// like are still on their way.
    fn poll_usable(&mut self, now: Instant) {
        if !self.load_waiters.iter().any(|w| self.awaits_usable(w)) {
            return;
        }
        if self.quiet.poll(self.tab.web.as_ref(), true, now).is_some_and(|q| q.usable(true)) {
            let (document, answer) = (self.tab.document, format!("Opened {}. It's ready to use; parts of it, such as images, are still loading", self.tab.url));
            self.load_waiters.retain(|w| {
                let done = document > w.after;
                if done { let _ = w.reply.send(Ok(answer.clone())); }
                !done
            });
        }
    }

    /// Have the page start noticing what the next input does. It reaches
    /// the page ahead of input sent after it. `focus`: focus moving counts
    /// as an effect wherever it goes, as for the Tab key.
    fn watch_effects(&mut self, focus: bool) {
        self.quiet.forget();
        if SETTLES_EARLY {
            self.run(&format!("{QUIET_JS}({{\"start\":true,\"focus\":{focus}}})"));
        }
    }

    /// browser_wait: until something is on the page, or off it.
    fn wait_tool(&mut self, args: Value, reply: Reply, now: Instant) {
        let given = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(|v| cut(v, 100));
        let mut parts = Vec::new();
        if let Some(t) = given("text") { parts.push(format!("text \"{t}\"")); }
        if let Some(t) = given("selector") { parts.push(format!("an element matching {t}")); }
        if let Some(t) = given("url") { parts.push(format!("an address containing {t}")); }
        if parts.is_empty() {
            let _ = reply.send(Err("Give text, selector or url to wait for".into()));
            return;
        }
        let gone = if args["gone"].as_bool() == Some(true) { " to go away" } else { "" };
        let timeout = args["timeout_secs"].as_u64().unwrap_or(10).clamp(1, 45);
        self.waiting = Some(Waiting {
            reply,
            what: format!("{}{gone}", parts.join(" and ")),
            args,
            began: now,
            deadline: now + Duration::from_secs(timeout),
            next: now,
            asked: None,
            answers: Arc::default(),
        });
        self.poll_waiting(now);
    }

    fn poll_waiting(&mut self, now: Instant) {
        let Some(mut w) = self.waiting.take() else { return };
        if let Some(f) = &self.tab.failure {
            let _ = w.reply.send(Err(format!("{} couldn't be shown: {}", f.url, f.message)));
            return;
        }
        let answers: Vec<(u64, String)> = w.answers.lock().unwrap().drain(..).collect();
        for (id, raw) in answers {
            if !w.asked.is_some_and(|(asked, _)| asked == id) {
                continue;
            }
            w.asked = None;
            let answer = serde_json::from_str::<Value>(&raw).unwrap_or(Value::Null);
            if let Some(e) = answer["error"].as_str() {
                let _ = w.reply.send(Err(format!("Error: {}", cut(e, 300))));
                return;
            }
            // The page asked may be the one a load is about to replace.
            if answer["met"].as_bool() == Some(true) && !self.tab.in_flight() {
                let secs = now.duration_since(w.began).as_secs_f64();
                let _ = w.reply.send(Ok(format!("Waited {secs:.1} s for {}\nNow at {}", w.what, self.tab.url)));
                return;
            }
            // At most about a fifth of the page's time goes on checks.
            let took = Duration::from_secs_f64(answer["took"].as_f64().unwrap_or(0.).clamp(0., 1000.) / 1000.);
            w.next = now + WAIT_CHECK.max(took * 4);
        }
        if now >= w.deadline {
            let secs = now.duration_since(w.began).as_secs();
            let _ = w.reply.send(Err(format!("Gave up after {secs} s waiting for {}\nNow at {}", w.what, self.tab.url)));
            return;
        }
        let free = w.asked.is_none_or(|(_, t)| now.duration_since(t) > Duration::from_secs(2));
        if let (Some(web), true, true, false) = (&self.tab.web, free, now >= w.next, self.tab.in_flight()) {
            self.next_job += 1;
            let (id, slot) = (self.next_job, w.answers.clone());
            if web.evaluate_script_with_callback(&format!("{WAIT_JS}({})", w.args), move |raw| slot.lock().unwrap().push((id, raw))).is_ok() {
                w.asked = Some((id, now));
            }
        }
        self.waiting = Some(w);
    }

    fn navigate_tool(&mut self, args: &Value, reply: Reply, now: Instant) {
        let Some(w) = &self.tab.web else {
            let _ = reply.send(Err("The browser isn't ready".into()));
            return;
        };
        match args["action"].as_str() {
            Some("back") if self.tab.failure.is_none() && !w.can_go_back().unwrap_or(true) => { let _ = reply.send(Ok("No history entry in that direction".into())); }
            Some("forward") if !w.can_go_forward().unwrap_or(true) => { let _ = reply.send(Ok("No history entry in that direction".into())); }
            Some(action @ ("back" | "forward" | "reload")) => {
                let before = self.marks();
                self.watch_effects(false);
                match action {
                    "back" => self.back(),
                    "forward" => self.forward(),
                    _ => self.reload(),
                }
                // A same-page step (pushState history) never loads; answer
                // once things settle instead of waiting out the timeout.
                self.settle(reply, format!("Went {action}"), before, now);
            }
            _ => { let _ = reply.send(Err("action must be back, forward or reload".into())); }
        }
    }

    fn marks(&self) -> Marks {
        Marks { seq: self.tab.next_seq, title: self.tab.title.clone(), document: self.tab.document, starts: self.tab.starts }
    }

    /// What an action did besides its own result: errors it logged, requests
    /// that failed, a dialog it opened, a new title. Empty when nothing did.
    fn changes_since(&self, before: &Marks) -> String {
        let tab = &self.tab;
        let mut out = String::new();
        if let Some(f) = &tab.failure {
            out.push_str(&format!("\n{} couldn't be shown: {}", f.url, f.message));
        }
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
            let textual = ["json", "text", "javascript", "xml", "html", "css", "form"].iter().any(|t| q.mime.contains(t));
            let stream = ["event-stream", "ndjson", "grpc"].iter().any(|t| q.mime.contains(t));
            let note = if !q.done() {
                Some("(still loading)")
            } else if q.id == 0 {
                Some("(body not kept: only fetch and XMLHttpRequest responses are)")
            } else if q.document != tab.document {
                Some("(body not kept: the page has changed since)")
            } else if q.error.is_some() {
                Some("(no response)")
            } else if q.mime.is_empty() {
                Some("(body not kept: the response has no content type)")
            } else if stream {
                Some("(body not kept: it's a stream)")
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
            crate::native_input::snapshot(&crate::native_input::view_of(w), (x, y, wide, high), width, move |picture| {
                // Scaling and encoding would hold up gx's drawing.
                std::thread::spawn(move || {
                    let _ = reply.send(picture.and_then(|p| jpeg_reply(&p, width as usize, &caption)));
                });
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
        self.drop_work();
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
                self.watch_effects(false);
                let mut sent = false;
                if !a["offscreen"].as_bool().unwrap_or(false) && self.visible {
                    self.agent_input(now);
                    sent = self.native(|v| native_click(v, x, y)).is_ok();
                }
                // Either way, `verify` tells whether it landed and clicks by script if not.
                if sent {
                    job.stage = 1;
                    job.sent = Some(now);
                    job.wait = Some(now + Duration::from_millis(15));
                    self.jobs.push(job);
                } else {
                    job.stage = 2;
                    self.ask_next(job, "verify");
                }
            }
            // On its way. Only look until its time is up: `verify` clicks
            // again if it hasn't landed, which would make two clicks of a
            // slow one.
            (JobKind::Click, 1, false) => {
                if job.sent.is_some_and(|t| now.duration_since(t) < LANDING) {
                    self.ask_next(job, "landed");
                } else {
                    job.stage = 2;
                    self.ask_next(job, "verify");
                }
            }
            (JobKind::Click, 1, true) if a != Value::Bool(true) => {
                job.wait = Some(now + Duration::from_millis(15));
                self.jobs.push(job);
            }
            (JobKind::Click, _, _) => {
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
                    self.watch_effects(false);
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
                self.watch_effects(true);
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

    /// Answer once the action has played out, any page it opens included.
    fn settle(&mut self, reply: Reply, text: String, before: Marks, now: Instant) {
        self.settling.push(Settling {
            reply,
            text,
            before,
            began: now,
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
        self.tab.idle_since = None;
        self.tab.failure = None;
        self.error = None;
        if let Some(w) = &self.tab.web {
            if let Err(e) = w.load_url(url) {
                // Not an address the web view takes: say so rather than wait.
                self.tab.loading = false;
                self.tab.failure = Some(Failure { url: url.to_string(), message: e.to_string() });
            }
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
        // Behind a load that failed is usually the page it would have
        // replaced, but not always: go by where the web view really is.
        if self.tab.failure.as_ref().is_some_and(|f| !arrived(&f.url, &self.tab.committed)) {
            let behind = self.tab.moved_to().filter(|at| !matches!(at.as_str(), "" | "about:blank"));
            if let Some(url) = behind {
                self.tab.failure = None;
                self.set_url(url);
                return;
            }
        }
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
        // The web view would reload the page before the one that failed.
        if let Some(f) = self.tab.failure.take() {
            self.load(&f.url);
            return;
        }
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
        self.leave_tab();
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
        match build_view(window, &self.tab.events, &self.tab_count, start.as_deref().unwrap_or("about:blank")) {
            Ok(view) => {
                self.tab.set_view(view, &self.tab_count);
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

const TABS_FULL: &str = "This page tried to open another tab, but too many are open. Close some, then try again.";

/// A tab's web view, and what keeps its loads reported.
struct View {
    web: WebView,
    #[cfg(target_os = "macos")]
    loads: crate::native_input::LoadReports,
}

/// A web view for the browser panel, reporting into `events`.
fn build_view(window: &Window, events: &Events, count: &Rc<()>, start: &str) -> Result<View, String> {
    let view = attach(view_builder(events, count), window, events)?;
    // The page loads once everything that listens to it is in place.
    view.web.load_url(start).map_err(|e| e.to_string())?;
    Ok(view)
}

/// How every tab's web view is set up, popups included.
fn view_builder(events: &Events, count: &Rc<()>) -> WebViewBuilder<'static> {
    let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
    // Views mustn't count themselves as tabs.
    let count = Rc::downgrade(count);
    WebViewBuilder::new()
        .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
        .with_accept_first_mouse(true)
        .with_focused(false)
        .with_devtools(true)
        .with_back_forward_navigation_gestures(true)
        .with_initialization_script(PAGE_HOOKS)
        .with_on_page_load_handler(move |event, url| {
            e1.push(match event {
                PageLoadEvent::Started => Event::Loading(url),
                PageLoadEvent::Finished => Event::Loaded(url),
            });
        })
        .with_document_title_changed_handler(move |title| e2.push(Event::Title(title)))
        // What opens a new window opens a new tab of the panel.
        .with_new_window_req_handler(move |url, features| {
            let Some(count) = count.upgrade() else { return NewWindowResponse::Deny };
            // The browser and this handler each hold one too.
            if Rc::strong_count(&count) - 2 >= MAX_TABS {
                e3.push(Event::TabsFull);
                return NewWindowResponse::Deny;
            }
            new_window(url, features, &e3, &count)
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
        // wry allows these unless told otherwise, and gx has no way to ask yet.
        .with_permission_handler(|kind| match kind {
            PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::DisplayCapture => PermissionResponse::Deny,
            _ => PermissionResponse::Default,
        })
}

/// Build the view inside `parent`, with all that listens to its page.
#[cfg(target_os = "macos")]
fn attach(builder: WebViewBuilder<'_>, parent: &impl HasWindowHandle, events: &Events) -> Result<View, String> {
    use crate::native_input::{self, Load};
    use wry::WebViewBuilderExtDarwin;
    let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
    let web = builder
        .with_on_web_content_process_terminate_handler(move || e1.push(Event::Crashed))
        .build_as_child(parent)
        .map_err(|e| e.to_string())?;
    let view = native_input::view_of(&web);
    native_input::enable_dialogs(&view);
    native_input::block_unasked_windows(&view);
    native_input::listen(&view, move |text| hear(&e2, &text));
    let loads = native_input::report_loads(&view, move |load| {
        e3.push(match load {
            Load::Started => Event::Starting,
            Load::Failed(f) => Event::Failed { url: f.url, message: f.message, before_page: f.before_page, cancelled: f.cancelled },
            Load::Closed => Event::Closed,
        });
    });
    Ok(View { web, loads })
}

#[cfg(not(target_os = "macos"))]
fn attach(builder: WebViewBuilder<'_>, parent: &impl HasWindowHandle, events: &Events) -> Result<View, String> {
    let events = events.clone();
    let web = builder.with_ipc_handler(move |req| hear(&events, req.body())).build_as_child(parent).map_err(|e| e.to_string())?;
    Ok(View { web })
}

/// A page in the tab `opener` opened a window at `url`. On macOS its view is
/// made right here and WebKit loads it, so the two pages stay linked:
/// sign-in windows report back through `window.opener`.
fn new_window(url: String, features: NewWindowFeatures, opener: &Events, count: &Rc<()>) -> NewWindowResponse {
    let mut tab = Tab { opener: Some(Rc::downgrade(opener)), _counted: Some(count.clone()), ..Tab::default() };
    #[cfg(target_os = "macos")]
    match linked_view(features, &tab.events, count) {
        Ok(view) => {
            let webview = crate::native_input::view_of(&view.web);
            tab.set_view(view, count);
            // Until its page shows, the opener can write what it likes here,
            // so it mustn't have that page's address yet.
            tab.loading = !matches!(url.as_str(), "" | "about:blank");
            tab.url = "about:blank".into();
            opener.push(Event::NewWindow(Box::new(tab)));
            return NewWindowResponse::Create { webview };
        }
        Err(e) => push_log(&mut tab, "warning", "gx", format!("Opened without a link to the page that opened it: {e}")),
    }
    #[cfg(not(target_os = "macos"))]
    let _ = features;
    (tab.start, tab.url, tab.loading) = (Some(url.clone()), url, true);
    opener.push(Event::NewWindow(Box::new(tab)));
    NewWindowResponse::Deny
}

/// The view for a window a page opened: hidden until its tab shows, but as
/// big as its opener, as pages lay themselves out from the start.
#[cfg(target_os = "macos")]
fn linked_view(features: NewWindowFeatures, events: &Events, count: &Rc<()>) -> Result<View, String> {
    use wry::WebViewBuilderExtMacos;
    let (opener, config) = (features.opener.webview, features.opener.target_configuration);
    let parent = crate::native_input::ParentView::of(&opener).ok_or("the page isn't in a window")?;
    crate::native_input::own_messages(&config);
    let builder = view_builder(events, count).with_webview_configuration(config).with_visible(false);
    let view = attach(builder, &parent, events)?;
    crate::native_input::view_of(&view.web).setFrame(opener.frame());
    Ok(view)
}

/// The most text one message from a page may carry.
const MAX_MESSAGE: usize = 1024 * 1024;

/// Take a message from the page's hooks: one report, or a list of them. The
/// page could have sent it itself, so nothing here is trusted: it can only
/// add to the page's own log, or hint that focus or the address changed.
fn hear(events: &Queue, body: &str) {
    if body.len() > MAX_MESSAGE {
        return;
    }
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(list)) => list.into_iter().take(LOG_KEEP).for_each(|m| hear_one(events, m)),
        Ok(m) => hear_one(events, m),
        Err(_) => {}
    }
}

fn hear_one(events: &Queue, mut m: Value) {
    let text = |k: &str| cut(m[k].as_str().unwrap_or_default(), 2000);
    events.push(match m["k"].as_str().unwrap_or_default() {
        "focus" => Event::Focused,
        "url" => Event::Moved,
        "log" => Event::Log {
            level: match m["level"].as_str().unwrap_or_default() {
                "error" => "error",
                "warning" => "warning",
                "info" => "info",
                "debug" => "debug",
                _ => "log",
            },
            source: cut(&text("source"), 40),
            text: text("text"),
        },
        "net" => {
            // Only what `record_request` reads, at lengths worth keeping.
            let Some(fields) = m.as_object_mut() else { return };
            fields.retain(|k, v| {
                if let Value::String(s) = v { *s = cut(s, 2000); }
                !v.is_array() && !v.is_object()
                    && matches!(k.as_str(), "ph" | "id" | "method" | "url" | "type" | "status" | "mime" | "ms" | "bytes" | "error")
            });
            Event::Net(m)
        }
        _ => return,
    });
}

/// The alert, confirm or prompt a page is showing, as (kind, message).
fn page_dialog() -> Option<(String, String)> {
    #[cfg(target_os = "macos")]
    return crate::native_input::DIALOG.lock().unwrap().clone();
    #[cfg(not(target_os = "macos"))]
    None
}

/// A picture from WebKit as an image reply: JPEG, at most `width` pixels wide.
#[cfg(target_os = "macos")]
fn jpeg_reply(picture: &crate::native_input::Picture, width: usize, caption: &str) -> Result<String, String> {
    use base64::Engine;
    let (w, h, rgb) = picture.rgb(width).ok_or("Couldn't read the screenshot")?;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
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
        if paused {
            self.browser.cancel_calls("Browser control is with the user");
        } else {
            // Any note there said to do this.
            self.browser.notice = None;
        }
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
        row = row.child(div().px_2().py_1().rounded_md().bg(rgb(HOVER_BG)).text_color(rgb(INK)).flex().gap_2().min_w_0()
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
        let show = b.open && !b.tab.url.is_empty() && b.tab.failure.is_none() && !self.page_covered(cx);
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
        } else if let Some(f) = &b.tab.failure {
            content = content.child(
                div()
                    .absolute()
                    .inset_0()
                    .p_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(div().text_size(px(14.)).text_color(rgb(INK)).child("This page isn't showing"))
                    .child(div().max_w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().child(f.url.clone()))
                    .child(div().max_w_full().text_center().child(f.message.clone()))
                    .child(
                        div()
                            .id("browser-retry")
                            .mt_2()
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(rgb(HOVER_BG))
                            .text_color(rgb(INK))
                            .cursor_pointer()
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.browser.reload();
                                cx.notify();
                            })),
                    ),
            );
        } else if b.tab.url.is_empty() {
            content = content.child(
                div()
                    .absolute()
                    .top(px(28.))
                    .left_0()
                    .right_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(rgb(FAINT))
                    .child("Type an address or search above, or click a link in a reply")
                    .when(cfg!(target_os = "macos"), |d| {
                        d.child(
                            div()
                                .id("browser-import-cookies")
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_color(rgb(MUTED))
                                .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                                .cursor_pointer()
                                .child("Import cookies from another browser…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_cookie_import();
                                    cx.notify();
                                })),
                        )
                    }),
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
    fn addresses_only_move_within_their_origin() {
        assert!(same_site("https://a.b/x", "https://a.b/y?z#w"));
        assert!(!same_site("https://evil.example/", "https://google.com/"));
        assert!(!same_site("https://a.b/", "http://a.b/"));
        assert!(!same_site("https://a.b/", "https://a.b:81/"));
        assert!(!same_site("", "https://a.b/"));
        assert!(!same_site("about:blank", "https://a.b/"));
        assert!(same_site("file:///x/a.html", "file:///x/a.html#top"));
        assert!(!same_site("file:///x/a.html", "file:///x/b.html"));
    }

    #[test]
    fn a_silent_end_only_counts_on_the_right_page() {
        assert!(arrived("http://a.b", "http://a.b/"));
        assert!(arrived("http://a.b/x#part", "http://a.b/x"));
        // WebKit blocks port 9 without an error and shows a blank page.
        assert!(!arrived("http://127.0.0.1:9", "about:blank"));
        assert!(!arrived("http://a.b/new", "http://a.b/old"));
        assert!(!arrived("http://a.b/", ""));
    }

    #[test]
    fn page_messages_cannot_name_an_address() {
        let q = Queue::default();
        hear(&q, r#"{"k":"url","url":"https://google.com"}"#);
        let events = q.take();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], Event::Moved));
        hear(&q, &format!(r#"{{"k":"log","text":"{}"}}"#, "x".repeat(MAX_MESSAGE)));
        hear(&q, "not json");
        assert!(q.take().is_empty());
        hear(&q, &json!({"k": "net", "ph": "start", "url": "u".repeat(9000), "junk": "j", "type": ["x"]}).to_string());
        let events = q.take();
        let Event::Net(m) = &events[0] else { panic!() };
        assert_eq!(m["url"].as_str().unwrap().chars().count(), 2000);
        assert!(m.get("junk").is_none() && m.get("type").is_none());
    }

    #[test]
    fn a_noisy_page_fills_only_its_own_share() {
        let q = Queue::default();
        q.push(Event::Title("kept".into()));
        q.push(Event::Net(json!({"ph": "start"})));
        for i in 0..5000 {
            q.push(Event::Log { level: "log", source: "console".into(), text: i.to_string() });
            q.push(Event::Moved);
            q.push(Event::Focused);
        }
        let events = q.take();
        let logs: Vec<&String> = events.iter().filter_map(|e| if let Event::Log { text, .. } = e { Some(text) } else { None }).collect();
        assert_eq!((logs.len(), logs[0].as_str(), logs[299].as_str()), (LOG_KEEP, "4700", "4999"));
        assert!(matches!(events[0], Event::Title(_)));
        assert!(events.iter().any(|e| matches!(e, Event::Net(_))));
        assert!(events.len() < 1000, "{}", events.len());
    }

    #[test]
    fn a_move_after_a_new_page_is_not_lost() {
        let q = Queue::default();
        for e in [Event::Moved, Event::Moved, Event::Loading("https://a.b/".into()), Event::Moved, Event::Moved] {
            q.push(e);
        }
        let events = q.take();
        assert_eq!(events.len(), 3);
        assert!(matches!(events[2], Event::Moved));
    }

    #[test]
    fn failed_loads_end() {
        let mut tab = Tab { url: "http://localhost:1".into(), loading: true, ..Tab::default() };
        assert_eq!(tab.load_failed(String::new(), "refused".into(), true, false), Some(Some("refused".into())));
        assert!(!tab.loading);
        assert_eq!(tab.failure.as_ref().unwrap().url, "http://localhost:1");
        tab.page_started("http://localhost:1/");
        assert!(tab.failure.is_none() && tab.loading);
        // A download, or a page that broke off halfway, leaves what's showing alone.
        assert_eq!(tab.load_failed(String::new(), "x".into(), true, true), Some(None));
        assert!(tab.failure.is_none());
        tab.load_failed(String::new(), "dropped".into(), false, false);
        assert!(tab.failure.is_none());
    }

    #[test]
    fn an_action_settles_early_only_once_its_effect_is_over() {
        let q = Quiet { ready: true, body: true, seen: true, busy: 0, idle: SETTLED_MS };
        assert!(q.settled());
        // Nothing to show for it yet: it may just be slow to start.
        assert!(!Quiet { seen: false, idle: 5000., ..q }.settled());
        assert!(!Quiet { busy: 1, idle: 5000., ..q }.settled());
        assert!(!Quiet { idle: SETTLED_MS - 1., ..q }.settled());
        // Nor is anything the page leaves out, or gets wrong, taken as a yes.
        assert!(!serde_json::from_str::<Quiet>("{}").unwrap().settled());
        assert!(serde_json::from_str::<Quiet>("null").is_err());

        let new = Quiet { seen: false, idle: USABLE_MS, ..q };
        assert!(new.usable(true) && new.usable(false));
        assert!(!Quiet { idle: SETTLED_MS, ..new }.usable(true));
        assert!(!Quiet { body: false, ..new }.usable(true));
        assert!(!Quiet { ready: false, ..new }.usable(true));
        assert!(!Quiet { busy: 1, ..new }.usable(false));
    }

    #[test]
    fn a_late_finish_of_the_last_page_does_not_answer_for_the_next() {
        let mut b = Browser::default();
        let (reply, answer) = mpsc::channel();
        b.tab.events.push(Event::Loading("https://a.b/".into()));
        b.drain();
        // Asked for the next page while this one's images still load.
        b.load_waiters.push(LoadWaiter { reply, deadline: Instant::now() + Duration::from_secs(20), after: b.tab.document });
        b.tab.events.push(Event::Loaded("https://a.b/".into()));
        b.drain();
        assert!(answer.try_recv().is_err());
        b.tab.events.push(Event::Loading("https://a.b/next".into()));
        b.tab.events.push(Event::Loaded("https://a.b/next".into()));
        b.drain();
        assert_eq!(answer.try_recv().unwrap().unwrap(), "Loaded https://a.b/next");
    }

    #[test]
    fn waits_need_something_to_wait_for_and_end() {
        let mut b = Browser::default();
        let now = Instant::now();
        let (reply, answer) = mpsc::channel();
        b.wait_tool(json!({"text": " ", "gone": true}), reply, now);
        assert!(answer.try_recv().unwrap().is_err() && b.waiting.is_none());

        let (reply, answer) = mpsc::channel();
        b.wait_tool(json!({"text": "Saved", "url": "/done", "timeout_secs": 900}), reply, now);
        assert!(b.next_poll() > Duration::from_millis(16));
        b.poll_waiting(now + Duration::from_secs(44));
        assert!(answer.try_recv().is_err());
        b.poll_waiting(now + Duration::from_secs(45));
        let said = answer.try_recv().unwrap().unwrap_err();
        assert!(said.contains("text \"Saved\" and an address containing /done"), "{said}");
        assert!(b.waiting.is_none());
    }

    /// A tab as the page in `from` would open it.
    fn opened_by(from: &Tab, url: &str) -> Event {
        Event::NewWindow(Box::new(Tab { opener: Some(Rc::downgrade(&from.events)), url: url.into(), ..Tab::default() }))
    }

    #[test]
    fn events_after_a_new_window_stay_with_their_own_tab() {
        let mut b = Browser::default();
        b.tab.url = "https://app.example/".into();
        b.tab.events.push(opened_by(&b.tab, "about:blank"));
        b.tab.events.push(Event::Title("App".into()));
        b.tab.events.push(Event::Loading("https://app.example/next".into()));
        b.drain();
        assert_eq!((b.tab.url.as_str(), b.tab.title.as_str(), b.tab.document), ("about:blank", "", 0));
        assert_eq!((b.tabs[0].url.as_str(), b.tabs[0].title.as_str()), ("https://app.example/next", "App"));
    }

    #[test]
    fn a_window_that_closes_goes_back_to_its_opener() {
        let mut b = Browser::default();
        b.tab.url = "https://app.example/".into();
        // Only tabs that pages opened can be closed by their page.
        b.tab.events.push(Event::Closed);
        b.drain();
        assert_eq!(b.tab.url, "https://app.example/");

        b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
        b.drain();
        // A newer tab from elsewhere isn't where it goes back to.
        b.tabs.push(Tab { url: "https://other.example/".into(), ..Tab::default() });
        b.tab.events.push(Event::Closed);
        b.drain();
        assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://app.example/", 1));

        // One that closes in the background doesn't change what's showing.
        b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
        b.drain();
        b.switch_tab(1);
        assert_eq!(b.tab.url, "https://app.example/");
        b.tabs[1].events.push(Event::Closed);
        b.drain();
        assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://app.example/", 1));

        // It opens a window and closes itself at once.
        b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
        b.drain();
        b.tab.events.push(opened_by(&b.tab, "https://step2.example/"));
        b.tab.events.push(Event::Closed);
        b.drain();
        assert_eq!((b.tab.url.as_str(), b.tabs.len()), ("https://step2.example/", 2));
    }

    #[test]
    fn the_agent_hears_that_the_tab_changed() {
        let mut b = Browser::default();
        let call = |tool: &str| {
            let (reply, answer) = mpsc::channel();
            (Call { tool: tool.into(), args: json!({}), reply, cancelled: Arc::default() }, answer)
        };
        let (reply, active) = mpsc::channel();
        let (_job, result) = mpsc::channel();
        b.active_call = Some(ActiveCall { reply, result, cancelled: Arc::default(), deadline: Instant::now() + Duration::from_secs(55) });
        let (press, pressed) = call("browser_press");
        b.enqueue(vec![press]);
        b.tab.events.push(opened_by(&b.tab, "https://login.example/"));
        b.drain();
        // The call behind it was meant for the other page.
        assert!(pressed.try_recv().unwrap().unwrap_err().starts_with("Not done"));
        // The one under way answers once the new tab has settled.
        assert!(active.try_recv().is_err() && b.settling.len() == 1);
        b.poll_settling(Instant::now() + EFFECT * 2);
        let said = b.active_call.as_ref().unwrap().result.try_recv().unwrap().unwrap();
        assert!(said.contains("opened a new tab") && said.contains("Now at https://login.example/"), "{said}");
        assert!(b.agent_tab.as_ref().unwrap().ptr_eq(&Rc::downgrade(&b.tab.events)));

        // With nothing under way, its next call finds out.
        b.active_call = None;
        b.tab.events.push(Event::Closed);
        b.drain();
        assert!(!b.agent_tab.as_ref().unwrap().ptr_eq(&Rc::downgrade(&b.tab.events)));
    }

    #[test]
    fn a_slow_load_does_not_tick_at_display_rate() {
        let mut b = Browser::default();
        assert_eq!(b.next_poll(), Duration::MAX);
        b.tab.loading = true;
        if cfg!(target_os = "macos") {
            assert_eq!(b.next_poll(), LOAD_CHECK);
        }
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
