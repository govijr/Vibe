//! Small settings files under ~/.gx, such as "workspace" and "agent".

use std::path::PathBuf;

use crate::platform;

/// Small settings files under ~/.gx: "workspace", "agent".
pub(crate) fn state_file(name: &str) -> Option<PathBuf> {
    platform::gx_dir().map(|d| d.join(name))
}

pub(crate) fn save_state(name: &str, value: &str) {
    if let Some(file) = state_file(name) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, value.as_bytes());
    }
}

/// Tell every desktop view that the shared appearance has changed.
pub(crate) fn publish_theme_change() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    let revision = format!("{}-{time}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    save_state("theme_remote_revision", &revision);
    *OWN_THEME_REVISION.lock().unwrap_or_else(|e| e.into_inner()) = Some(revision);
}

/// The last theme revision this process wrote. Views in this process already
/// share theme changes directly, so they mustn't reload it from disk: a
/// reload can land between a drag's moves and put an older colour back.
static OWN_THEME_REVISION: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub(crate) fn is_own_theme_revision(revision: Option<&str>) -> bool {
    revision.is_some() && OWN_THEME_REVISION.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == revision
}

pub(crate) fn load_state(name: &str) -> Option<String> {
    state_file(name).and_then(|f| std::fs::read_to_string(f).ok()).map(|s| s.trim().to_string())
}

static TOPBAR_AUTO_HIDE: std::sync::OnceLock<std::sync::atomic::AtomicBool> = std::sync::OnceLock::new();

pub(crate) fn topbar_icons_auto_hide() -> bool {
    use std::sync::atomic::Ordering;
    TOPBAR_AUTO_HIDE
        .get_or_init(|| std::sync::atomic::AtomicBool::new(load_state("topbar_auto_hide").as_deref() == Some("on")))
        .load(Ordering::Relaxed)
}

pub(crate) fn set_topbar_icons_auto_hide(on: bool) {
    use std::sync::atomic::Ordering;
    TOPBAR_AUTO_HIDE
        .get_or_init(|| std::sync::atomic::AtomicBool::new(load_state("topbar_auto_hide").as_deref() == Some("on")))
        .store(on, Ordering::Relaxed);
    save_state("topbar_auto_hide", if on { "on" } else { "off" });
}

pub(crate) fn save_workspace(path: &std::path::Path) {
    save_state("workspace", &path.to_string_lossy());
}

/// Sidebars pinned open beside the panes rather than over them, kept in
/// ~/.gx/pinned_sidebars as "history", "inbox" or both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sidebar {
    History = 1,
    Inbox = 2,
}

/// The pinned sidebars as bits; `u8::MAX` until first read from disk.
static PINNED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

fn pinned_bits() -> u8 {
    use std::sync::atomic::Ordering;
    let bits = PINNED.load(Ordering::Relaxed);
    if bits != u8::MAX {
        return bits;
    }
    let saved = load_state("pinned_sidebars").unwrap_or_default();
    let bits = saved
        .split(',')
        .map(|s| match s.trim() {
            "history" => Sidebar::History as u8,
            "inbox" => Sidebar::Inbox as u8,
            _ => 0,
        })
        .fold(0, |a, b| a | b);
    PINNED.store(bits, Ordering::Relaxed);
    bits
}

pub(crate) fn sidebar_pinned(which: Sidebar) -> bool {
    pinned_bits() & which as u8 != 0
}

pub(crate) fn set_sidebar_pinned(which: Sidebar, on: bool) {
    let bits = if on { pinned_bits() | which as u8 } else { pinned_bits() & !(which as u8) };
    PINNED.store(bits, std::sync::atomic::Ordering::Relaxed);
    let names: Vec<&str> = [(Sidebar::History, "history"), (Sidebar::Inbox, "inbox")]
        .into_iter()
        .filter(|(s, _)| bits & *s as u8 != 0)
        .map(|(_, n)| n)
        .collect();
    save_state("pinned_sidebars", &names.join(","));
}

/// Each sidebar's width in points before zoom, dragged by its right edge;
/// kept in ~/.gx/sidebar_width_<name>. Zero until first read.
static WIDTHS: [std::sync::atomic::AtomicU32; 2] = [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];

impl Sidebar {
    fn key(self) -> (usize, &'static str, f32) {
        match self {
            Sidebar::History => (0, "sidebar_width_history", 320.),
            Sidebar::Inbox => (1, "sidebar_width_inbox", 360.),
        }
    }
}

/// How narrow and wide a sidebar can be dragged.
pub(crate) const SIDEBAR_MIN_W: f32 = 240.;
pub(crate) const SIDEBAR_MAX_W: f32 = 640.;

pub(crate) fn sidebar_width(which: Sidebar) -> f32 {
    use std::sync::atomic::Ordering;
    let (i, name, default) = which.key();
    let bits = WIDTHS[i].load(Ordering::Relaxed);
    if bits != 0 {
        return f32::from_bits(bits);
    }
    let w = load_state(name).and_then(|s| s.parse::<f32>().ok()).unwrap_or(default).clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W);
    WIDTHS[i].store(w.to_bits(), Ordering::Relaxed);
    w
}

/// Set while dragging; `save` writes it down (at the end of the drag).
pub(crate) fn set_sidebar_width(which: Sidebar, w: f32, save: bool) {
    let (i, name, _) = which.key();
    let w = w.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W).round();
    WIDTHS[i].store(w.to_bits(), std::sync::atomic::Ordering::Relaxed);
    if save {
        save_state(name, &w.to_string());
    }
}
