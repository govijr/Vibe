//! Agent jobs and the waits around them: loads, quiet pages and conditions.

use super::*;

/// Runs in every page's top frame before its own scripts: tells gx when the
/// page takes focus, changes URL, logs, fails, or makes a request.
pub(super) const PAGE_HOOKS: &str = include_str!("browser_hooks.js");

/// A click, typing or key press. Each takes turns between page script (to
/// find the element and check the result) and real input (so the page sees
/// trusted events), so it runs as a small state machine `service` steps.
pub(super) struct Job {
    pub(super) id: u64,
    pub(super) kind: JobKind,
    pub(super) args: Value,
    pub(super) reply: Reply,
    /// 0: aiming or focusing; 1: input sent, checking it landed.
    pub(super) stage: u8,
    /// Waiting for a page script's answer (None) or until this moment.
    pub(super) wait: Option<Instant>,
    /// When a click was sent, while it's on its way to the page.
    pub(super) sent: Option<Instant>,
    pub(super) desc: String,
    pub(super) deadline: Instant,
    /// The page as it was when the action began, to report what it changed.
    pub(super) before: Marks,
}

/// Where a tab's logs stood, and its title, at some moment.
#[derive(Clone, Default)]
pub(super) struct Marks {
    pub(super) seq: u64,
    pub(super) title: String,
    /// The tab's `document` and `starts`.
    pub(super) document: u64,
    pub(super) starts: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum JobKind {
    Click,
    Type,
    Press,
}

pub(super) struct Settling {
    pub(super) reply: Reply,
    pub(super) text: String,
    pub(super) before: Marks,
    pub(super) began: Instant,
}

/// The longest an action is given to show an effect, when it starts no load.
pub(super) const EFFECT: Duration = Duration::from_millis(700);

/// The longest an action waits for a load it started.
pub(super) const ACTION_LOAD: Duration = Duration::from_secs(15);

/// How long a click has to reach the page before script clicks instead.
pub(super) const LANDING: Duration = Duration::from_millis(150);

/// How long nothing may happen before an action counts as settled, and
/// before a page still loading images and the like counts as usable.
pub(super) const SETTLED_MS: f64 = 150.;
pub(super) const USABLE_MS: f64 = 300.;

/// A navigation waiting for its page.
pub(super) struct LoadWaiter {
    pub(super) reply: Reply,
    pub(super) deadline: Instant,
    /// The page it's waiting for comes after this many documents.
    pub(super) after: u64,
}

/// What browser_quiet.js answers. The page could make it up, so it can only
/// end a wait early; the limits above still end every one.
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(default)]
pub(super) struct Quiet {
    /// The document is parsed, and has something in it.
    pub(super) ready: bool,
    pub(super) body: bool,
    /// Something visibly changed since the action.
    pub(super) seen: bool,
    /// Requests, short timers, animations and scripts under way.
    pub(super) busy: u64,
    /// For how many milliseconds nothing has happened.
    pub(super) idle: f64,
}

impl Quiet {
    /// Whether the action showed an effect that has played out. One that
    /// shows nothing is given its whole time: it may only be slow to start.
    pub(super) fn settled(&self) -> bool {
        self.seen && self.busy == 0 && self.idle >= SETTLED_MS
    }

    /// Whether a new page can be used, though it may still be loading.
    pub(super) fn usable(&self, loading: bool) -> bool {
        self.ready && self.body && self.busy == 0 && self.idle >= if loading { USABLE_MS } else { SETTLED_MS }
    }
}

/// Asks the page whether it's quiet, one question at a time.
#[derive(Default)]
pub(super) struct QuietCheck {
    /// Numbers the questions; only the newest one's answer counts.
    pub(super) id: u64,
    pub(super) asked: Option<Instant>,
    pub(super) next: Option<Instant>,
    pub(super) answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

impl QuietCheck {
    /// Drop the question under way: it was about something else.
    pub(super) fn forget(&mut self) {
        self.id += 1;
        self.asked = None;
        self.next = None;
    }

    /// The page's answer if one has come, asking again when it's time.
    /// `fresh`: the page is one the action opened.
    pub(super) fn poll(&mut self, web: Option<&WebView>, fresh: bool, now: Instant) -> Option<Quiet> {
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

pub(super) const QUIET_JS: &str = include_str!("browser_quiet.js");

/// Whether gx can tell early that an action has played out. That takes
/// hearing of loads before their pages show, as macOS's web view tells.
pub(super) const SETTLES_EARLY: bool = cfg!(target_os = "macos");

/// A browser_wait, checking the page now and then.
pub(super) struct Waiting {
    pub(super) reply: Reply,
    pub(super) args: Value,
    /// What it's waiting for, to say so.
    pub(super) what: String,
    pub(super) began: Instant,
    pub(super) deadline: Instant,
    pub(super) next: Instant,
    /// The check under way, by number, and since when.
    pub(super) asked: Option<(u64, Instant)>,
    pub(super) answers: Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

pub(super) const WAIT_JS: &str = include_str!("browser_wait.js");

/// How often browser_wait looks, at most.
pub(super) const WAIT_CHECK: Duration = Duration::from_millis(100);

pub(super) type Reply = mpsc::Sender<Result<String, String>>;

/// The one agent call being worked on. Calls run one at a time, so typing,
/// clicking and navigating never race each other.
pub(super) struct ActiveCall {
    pub(super) reply: Reply,
    pub(super) result: mpsc::Receiver<Result<String, String>>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) deadline: Instant,
}

#[cfg(target_os = "macos")]
pub(super) type TextSwitches = crate::native_input::Substitutions;
#[cfg(not(target_os = "macos"))]
pub(super) struct TextSwitches;
