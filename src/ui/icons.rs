//! gx's built-in SVG icons, served to gpui as assets.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub(crate) const SEARCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/></svg>"#;
pub(crate) const NEW_CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg>"#;
pub(crate) const CLOCK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>"#;

pub(crate) const BRANCH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="7" r="2.2"/><path d="M6 7.2v9.6"/><path d="M18 9.2c0 4.3-6 3.6-11 7.6"/></svg>"#;
pub(crate) const DISK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="13" width="17" height="6.5" rx="2"/><path d="M5 13l2.2-6.6a2 2 0 0 1 1.9-1.4h5.8a2 2 0 0 1 1.9 1.4L19 13"/><path d="M16.5 16.25h.01"/></svg>"#;
pub(crate) const FILES_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></svg>"#;
pub(crate) const CHAT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M5 5.5h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8l-4.5 3v-3H5a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2z"/></svg>"#;
pub(crate) const SLASH_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path d="M14 8l-4 8"/></svg>"#;
pub(crate) const TERMINAL_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M7.5 10l2.5 2.2-2.5 2.2"/><path d="M12.5 15h4"/></svg>"#;
pub(crate) const SPLIT_RIGHT_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M12 4.5v15"/></svg>"#;
pub(crate) const SPLIT_DOWN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M3 12h18"/></svg>"#;
pub(crate) const MAXIMIZE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4h6v6"/><path d="M20 4l-7 7"/><path d="M10 20H4v-6"/><path d="M4 20l7-7"/></svg>"#;
pub(crate) const RESTORE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M19 11h-6V5"/><path d="M13 11l7-7"/><path d="M5 13h6v6"/><path d="M11 13l-7 7"/></svg>"#;
pub(crate) const FLOAT_PANE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="7" width="13" height="13" rx="2"/><path d="M8 7V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-2.5"/></svg>"#;
pub(crate) const MINIMIZE_PANE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round"><path d="M5 12h14"/></svg>"#;
pub(crate) const BRAIN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M12 6a3 3 0 0 0-5.8-1.1A3.5 3.5 0 0 0 3.5 10a3.5 3.5 0 0 0 .8 6.1A3.5 3.5 0 0 0 9 20a3 3 0 0 0 3-3V6Zm0 0a3 3 0 0 1 5.8-1.1A3.5 3.5 0 0 1 20.5 10a3.5 3.5 0 0 1-.8 6.1A3.5 3.5 0 0 1 15 20a3 3 0 0 1-3-3V6Z"/><path d="M6.2 8.5A3 3 0 0 0 9 11M5.5 14a3 3 0 0 1 2.7 2M17.8 8.5A3 3 0 0 1 15 11m3.5 3a3 3 0 0 0-2.7 2"/></svg>"#;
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
            "icons/disk.svg" => Some(Cow::Borrowed(DISK_SVG.as_bytes())),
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
            "terminal-program/claude.svg" => Some(Cow::Borrowed(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" d="M11 2h2l.4 6.2 4-4.8 1.5 1.4-4.5 4.4 6.2-.8.3 2-6.1 1.3 5.6 2.8-.9 1.8-5.8-2.3 2.8 5.6-1.8.9-2.8-5.6-1.3 6.1-2-.3.8-6.2-4.4 4.5-1.4-1.5 4.8-4L2 13v-2l6.2-.4-4.8-4 1.4-1.5 4.4 4.5-.8-6.2 2-.3z"/></svg>"#)),
            "terminal-program/bun.svg" => Some(Cow::Borrowed(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round"><path d="M4 11c0-4 3.5-7 8-7s8 3 8 7v4c0 3-3.5 5-8 5s-8-2-8-5z"/><path d="M8 4 7 2m9 2 1-2M9 11h.01M15 11h.01M10 14q2 2 4 0"/></svg>"#)),
            "terminal-program/grok.svg" => Some(Cow::Borrowed(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="12" r="8"/><path d="M5 19 19 5M14 6l5-1-1 5"/></svg>"#)),
            "terminal-program/codex.svg" => Some(Cow::Borrowed(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m8 6-5 6 5 6m8-12 5 6-5 6M14 4l-4 16"/></svg>"#)),
            "simple-icons/alacritty.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/alacritty.svg"))),
            "simple-icons/ansible.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/ansible.svg"))),
            "simple-icons/anthropic.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/anthropic.svg"))),
            "simple-icons/apachemaven.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/apachemaven.svg"))),
            "simple-icons/apple.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/apple.svg"))),
            "simple-icons/astro.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/astro.svg"))),
            "simple-icons/bun.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/bun.svg"))),
            "simple-icons/c.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/c.svg"))),
            "simple-icons/claude.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/claude.svg"))),
            "simple-icons/cloudflare.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/cloudflare.svg"))),
            "simple-icons/cmake.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/cmake.svg"))),
            "simple-icons/cplusplus.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/cplusplus.svg"))),
            "simple-icons/curl.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/curl.svg"))),
            "simple-icons/cursor.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/cursor.svg"))),
            "simple-icons/deno.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/deno.svg"))),
            "simple-icons/django.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/django.svg"))),
            "simple-icons/docker.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/docker.svg"))),
            "simple-icons/dotnet.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/dotnet.svg"))),
            "simple-icons/electron.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/electron.svg"))),
            "simple-icons/elixir.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/elixir.svg"))),
            "simple-icons/erlang.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/erlang.svg"))),
            "simple-icons/fastapi.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/fastapi.svg"))),
            "simple-icons/ffmpeg.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/ffmpeg.svg"))),
            "simple-icons/figma.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/figma.svg"))),
            "simple-icons/firebase.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/firebase.svg"))),
            "simple-icons/fishshell.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/fishshell.svg"))),
            "simple-icons/flask.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/flask.svg"))),
            "simple-icons/ghostty.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/ghostty.svg"))),
            "simple-icons/git.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/git.svg"))),
            "simple-icons/github.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/github.svg"))),
            "simple-icons/gitlab.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/gitlab.svg"))),
            "simple-icons/gnometerminal.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/gnometerminal.svg"))),
            "simple-icons/gnu.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/gnu.svg"))),
            "simple-icons/gnubash.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/gnubash.svg"))),
            "simple-icons/go.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/go.svg"))),
            "simple-icons/googlecloud.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/googlecloud.svg"))),
            "simple-icons/googlegemini.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/googlegemini.svg"))),
            "simple-icons/gradle.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/gradle.svg"))),
            "simple-icons/homebrew.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/homebrew.svg"))),
            "simple-icons/huggingface.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/huggingface.svg"))),
            "simple-icons/javascript.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/javascript.svg"))),
            "simple-icons/jest.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/jest.svg"))),
            "simple-icons/kotlin.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/kotlin.svg"))),
            "simple-icons/kubernetes.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/kubernetes.svg"))),
            "simple-icons/laravel.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/laravel.svg"))),
            "simple-icons/linux.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/linux.svg"))),
            "simple-icons/mongodb.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/mongodb.svg"))),
            "simple-icons/mysql.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/mysql.svg"))),
            "simple-icons/neovim.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/neovim.svg"))),
            "simple-icons/nextdotjs.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/nextdotjs.svg"))),
            "simple-icons/nginx.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/nginx.svg"))),
            "simple-icons/nodedotjs.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/nodedotjs.svg"))),
            "simple-icons/npm.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/npm.svg"))),
            "simple-icons/nvidia.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/nvidia.svg"))),
            "simple-icons/ollama.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/ollama.svg"))),
            "simple-icons/openjdk.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/openjdk.svg"))),
            "simple-icons/openrouter.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/openrouter.svg"))),
            "simple-icons/php.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/php.svg"))),
            "simple-icons/pnpm.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/pnpm.svg"))),
            "simple-icons/postgresql.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/postgresql.svg"))),
            "simple-icons/pytest.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/pytest.svg"))),
            "simple-icons/python.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/python.svg"))),
            "simple-icons/react.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/react.svg"))),
            "simple-icons/redis.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/redis.svg"))),
            "simple-icons/ruby.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/ruby.svg"))),
            "simple-icons/rubygems.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/rubygems.svg"))),
            "simple-icons/rust.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/rust.svg"))),
            "simple-icons/sqlite.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/sqlite.svg"))),
            "simple-icons/supabase.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/supabase.svg"))),
            "simple-icons/svelte.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/svelte.svg"))),
            "simple-icons/swift.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/swift.svg"))),
            "simple-icons/tauri.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/tauri.svg"))),
            "simple-icons/terraform.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/terraform.svg"))),
            "simple-icons/tmux.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/tmux.svg"))),
            "simple-icons/typescript.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/typescript.svg"))),
            "simple-icons/uv.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/uv.svg"))),
            "simple-icons/vercel.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/vercel.svg"))),
            "simple-icons/vim.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/vim.svg"))),
            "simple-icons/vite.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/vite.svg"))),
            "simple-icons/vitest.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/vitest.svg"))),
            "simple-icons/vuedotjs.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/vuedotjs.svg"))),
            "simple-icons/wezterm.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/wezterm.svg"))),
            "simple-icons/x.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/x.svg"))),
            "simple-icons/yarn.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/yarn.svg"))),
            "simple-icons/zedindustries.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/zedindustries.svg"))),
            "simple-icons/zsh.svg" => Some(Cow::Borrowed(include_bytes!("../../assets/simple-icons/zsh.svg"))),
            "icons/terminal.svg" => Some(Cow::Borrowed(TERMINAL_SVG.as_bytes())),
            "icons/split-right.svg" => Some(Cow::Borrowed(SPLIT_RIGHT_SVG.as_bytes())),
            "icons/split-down.svg" => Some(Cow::Borrowed(SPLIT_DOWN_SVG.as_bytes())),
            "icons/maximize.svg" => Some(Cow::Borrowed(MAXIMIZE_SVG.as_bytes())),
            "icons/restore.svg" => Some(Cow::Borrowed(RESTORE_SVG.as_bytes())),
            "icons/float-pane.svg" => Some(Cow::Borrowed(FLOAT_PANE_SVG.as_bytes())),
            "icons/minimize-pane.svg" => Some(Cow::Borrowed(MINIMIZE_PANE_SVG.as_bytes())),
            "icons/brain.svg" => Some(Cow::Borrowed(BRAIN_SVG.as_bytes())),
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
            p if p.starts_with("usage-ring/") => {
                let percent = p.strip_prefix("usage-ring/").and_then(|s| s.strip_suffix(".svg"))
                    .and_then(|s| s.parse::<u8>().ok()).filter(|p| *p <= 100);
                percent.map(|percent| {
                    let dash = percent as f32 * 0.50265;
                    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><circle cx="10" cy="10" r="8" fill="none" stroke="#333333" stroke-width="2" stroke-dasharray="{dash} 50.265" transform="rotate(-90 10 10)"/></svg>"##).into_bytes().into()
                })
            },
            p if p.starts_with(crate::ext_panel::ICON_ASSET) => crate::ext_panel::icon_asset(p).map(Cow::Owned),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
