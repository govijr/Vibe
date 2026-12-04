//! gx's built-in SVG icons, served to gpui as assets.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub(crate) const SEARCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/></svg>"#;
pub(crate) const NEW_CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg>"#;
pub(crate) const CLOCK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"#;

pub(crate) const BRANCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="7" r="2.2"/><path d="M6 7.2v9.6"/><path d="M18 9.2c0 4.3-6 3.6-11 7.6"/></svg>"#;
pub(crate) const FILES_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></svg>"#;
pub(crate) const CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M5 5.5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8l-4.5 3v-3H5a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2z"/></svg>"#;
pub(crate) const SLASH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M14 8l-4 8"/></svg>"#;
pub(crate) const TERMINAL_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M7.5 10l2.5 2.2-2.5 2.2"/><path d="M12.5 15h4"/></svg>"#;
pub(crate) const SPLIT_RIGHT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M12 4.5v15"/></svg>"#;
pub(crate) const SPLIT_DOWN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M3 12h18"/></svg>"#;
pub(crate) const MAXIMIZE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M20 4l-7 7"/><path d="M10 20H4v-6"/><path d="M4 20l7-7"/></svg>"#;
pub(crate) const RESTORE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M19 11h-6V5"/><path d="M13 11l7-7"/><path d="M5 13h6v6"/><path d="M11 13l-7 7"/></svg>"#;
pub(crate) const WORKSPACES_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="8" height="6" rx="1.5"/><rect x="13" y="5" width="8" height="6" rx="1.5"/><rect x="3" y="13" width="8" height="6" rx="1.5"/><rect x="13" y="13" width="8" height="6" rx="1.5"/></svg>"#;
pub(crate) const CLOSE_SVG: &str =r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12"/><path d="M18 6L6 18"/></svg>"#;
pub(crate) const GRIP_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6h.01"/><path d="M15 6h.01"/><path d="M9 12h.01"/><path d="M15 12h.01"/><path d="M9 18h.01"/><path d="M15 18h.01"/></svg>"#;

pub(crate) const UPDATE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11"/><path d="M7.5 10.8L12 15.2l4.5-4.4"/><path d="M5 19.5h14"/></svg>"#;
pub(crate) const BACK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M15 5l-7 7 7 7"/></svg>"#;
pub(crate) const RELOAD_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3"/><path d="M19.5 4.5v4h-4"/></svg>"#;
pub(crate) const GLOBE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3c2.5 2.6 3.7 5.6 3.7 9s-1.2 6.4-3.7 9c-2.5-2.6-3.7-5.6-3.7-9S9.5 5.6 12 3z"/></svg>"#;

pub(crate) const EXTENSIONS_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4.5a2 2 0 0 1 4 0V6h3.5a1.5 1.5 0 0 1 1.5 1.5V11h-1.5a2 2 0 0 0 0 4H19v3.5a1.5 1.5 0 0 1-1.5 1.5H14v-1.5a2 2 0 0 0-4 0V20H6.5A1.5 1.5 0 0 1 5 18.5V15h1.5a2 2 0 0 0 0-4H5V7.5A1.5 1.5 0 0 1 6.5 6H10z"/></svg>"#;

pub(crate) const PIN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4h6"/><path d="M10 4v5.5L7 13.5h10L14 9.5V4"/><path d="M12 13.5V20"/></svg>"#;
pub(crate) const PINNED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4h6"/><path d="M10 4v5.5L7 13.5h10L14 9.5V4z" fill="black"/><path d="M12 13.5V20"/></svg>"#;
pub(crate) const SYNC_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 10a7.5 7.5 0 0 1 13.4-3.2L19.5 9"/><path d="M19.5 4.5V9H15"/><path d="M19.5 14a7.5 7.5 0 0 1-13.4 3.2L4.5 15"/><path d="M4.5 19.5V15H9"/></svg>"#;

pub(crate) const INBOX_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 13.5l2.2-7.2A2 2 0 0 1 8.1 5h7.8a2 2 0 0 1 1.9 1.3l2.2 7.2"/><path d="M4 13.5V17a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3.5h-4.5l-1 2h-5l-1-2z"/></svg>"#;

// Where an agent stands, in the inbox.
pub(crate) const STATE_ASK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.8v3.6"/><path d="M8 11.1v.01"/></svg>"#;
pub(crate) const STATE_WORKING_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.6a3.4 3.4 0 0 1 0 6.8z" fill="black" stroke="none"/></svg>"#;
pub(crate) const STATE_STARTING_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M8 4.6a3.4 3.4 0 0 1 3.4 3.4H8z" fill="black" stroke="none"/></svg>"#;
pub(crate) const STATE_DONE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="black" fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zM11.9 6.1L7.2 10.8 4.6 8.2l1-1 1.6 1.6 3.7-3.7z"/></svg>"#;
pub(crate) const STATE_FAILED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="black" fill-rule="evenodd" d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zM5.7 4.7L8 7l2.3-2.3 1 1L9 8l2.3 2.3-1 1L8 9l-2.3 2.3-1-1L7 8 4.7 5.7z"/></svg>"#;
pub(crate) const STATE_STOPPED_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2"/><path d="M5.6 8h4.8"/></svg>"#;
pub(crate) const STATE_IDLE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="6.2" stroke-linecap="butt" stroke-dasharray="1.4 1.85"/></svg>"#;

pub(crate) const CHEVRON_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9 5l7 7-7 7"/></svg>"#;

pub(crate) const FILTER_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16"/><path d="M7 12h10"/><path d="M10 17h4"/></svg>"#;

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/filter.svg" => Some(Cow::Borrowed(FILTER_SVG.as_bytes())),
            "icons/clock.svg" => Some(Cow::Borrowed(CLOCK_SVG.as_bytes())),
            "icons/search.svg" => Some(Cow::Borrowed(SEARCH_SVG.as_bytes())),
            "icons/new-chat.svg" => Some(Cow::Borrowed(NEW_CHAT_SVG.as_bytes())),
            "icons/branch.svg" => Some(Cow::Borrowed(BRANCH_SVG.as_bytes())),
            "icons/files.svg" => Some(Cow::Borrowed(FILES_SVG.as_bytes())),
            "icons/chat.svg" => Some(Cow::Borrowed(CHAT_SVG.as_bytes())),
            "icons/slash.svg" => Some(Cow::Borrowed(SLASH_SVG.as_bytes())),
            "icons/inbox.svg" => Some(Cow::Borrowed(INBOX_SVG.as_bytes())),
            "icons/state-ask.svg" => Some(Cow::Borrowed(STATE_ASK_SVG.as_bytes())),
            "icons/state-working.svg" => Some(Cow::Borrowed(STATE_WORKING_SVG.as_bytes())),
            "icons/state-starting.svg" => Some(Cow::Borrowed(STATE_STARTING_SVG.as_bytes())),
            "icons/state-done.svg" => Some(Cow::Borrowed(STATE_DONE_SVG.as_bytes())),
            "icons/state-failed.svg" => Some(Cow::Borrowed(STATE_FAILED_SVG.as_bytes())),
            "icons/state-stopped.svg" => Some(Cow::Borrowed(STATE_STOPPED_SVG.as_bytes())),
            "icons/state-idle.svg" => Some(Cow::Borrowed(STATE_IDLE_SVG.as_bytes())),
            "icons/chevron.svg" => Some(Cow::Borrowed(CHEVRON_SVG.as_bytes())),
            "icons/terminal.svg" => Some(Cow::Borrowed(TERMINAL_SVG.as_bytes())),
            "icons/split-right.svg" => Some(Cow::Borrowed(SPLIT_RIGHT_SVG.as_bytes())),
            "icons/split-down.svg" => Some(Cow::Borrowed(SPLIT_DOWN_SVG.as_bytes())),
            "icons/maximize.svg" => Some(Cow::Borrowed(MAXIMIZE_SVG.as_bytes())),
            "icons/restore.svg" => Some(Cow::Borrowed(RESTORE_SVG.as_bytes())),
            "icons/update.svg" => Some(Cow::Borrowed(UPDATE_SVG.as_bytes())),
            "icons/close.svg" => Some(Cow::Borrowed(CLOSE_SVG.as_bytes())),
            "icons/grip.svg" => Some(Cow::Borrowed(GRIP_SVG.as_bytes())),
            "icons/workspaces.svg" => Some(Cow::Borrowed(WORKSPACES_SVG.as_bytes())),
            "icons/back.svg" => Some(Cow::Borrowed(BACK_SVG.as_bytes())),
            "icons/reload.svg" => Some(Cow::Borrowed(RELOAD_SVG.as_bytes())),
            "icons/globe.svg" => Some(Cow::Borrowed(GLOBE_SVG.as_bytes())),
            "icons/extensions.svg" => Some(Cow::Borrowed(EXTENSIONS_SVG.as_bytes())),
            "icons/pin.svg" => Some(Cow::Borrowed(PIN_SVG.as_bytes())),
            "icons/pinned.svg" => Some(Cow::Borrowed(PINNED_SVG.as_bytes())),
            "icons/sync.svg" => Some(Cow::Borrowed(SYNC_SVG.as_bytes())),
            p if p.starts_with(crate::ext_panel::ICON_ASSET) => crate::ext_panel::icon_asset(p).map(Cow::Owned),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
