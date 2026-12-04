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

mod jobs;
mod log;
mod navigation;
mod panel;
mod service;
mod tools;
mod waits;
mod webview;

#[cfg(test)]
mod tests;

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

use log::*;
use waits::*;
use webview::*;
pub(crate) use webview::{panel_width, rect_of};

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
    automation_id: u64,
    web: Option<WebView>,
    #[cfg(windows)]
    pending: Option<crate::windows_host::Pending>,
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
