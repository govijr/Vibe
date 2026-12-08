//! Settings: zoom, appearance, notifications, the sidebar, and MCP servers on or off.

use super::*;
use crate::app_state::{sidebar_pinned, Sidebar};

impl Gx {
    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        theme::set_zoom(z);
        self.zoom = theme::zoom();
        save_state("zoom", &self.zoom.to_string());
        cx.emit(crate::shell::ShellEvent::TextSizeChanged(self.zoom));
        self.show_flash(format!("Text size {}%", (self.zoom * 100.).round()));
        cx.notify();
    }

    pub fn set_appearance(&mut self, a: Appearance, cx: &mut Context<Self>) {
        self.appearance = a;
        save_state("theme", &a.id());
        crate::app_state::publish_theme_change();
        self.broadcast_theme(cx);
        cx.notify();
    }

    pub fn set_notify(&mut self, on: bool) {
        self.notify = on;
        save_state("notify", if on { "on" } else { "off" });
    }

    pub fn set_topbar_icons_auto_hide(&mut self, on: bool, cx: &mut Context<Self>) {
        if crate::app_state::topbar_icons_auto_hide() == on {
            return;
        }
        crate::app_state::set_topbar_icons_auto_hide(on);
        cx.emit(crate::shell::ShellEvent::TopbarIconsChanged);
        cx.notify();
    }

    /// The chat history is open and pinned beside the panes.
    pub(crate) fn history_docked(&self) -> bool {
        self.sidebar && sidebar_pinned(Sidebar::History)
    }

    /// Close the chat history, unless it's pinned open.
    pub(crate) fn dismiss_sidebar(&mut self) {
        if !sidebar_pinned(Sidebar::History) {
            self.sidebar = false;
        }
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar = !self.sidebar;
        self.model_menu = false;
        self.mode_menu = false;
        self.access_menu = false;
        self.confirm_delete = None;
        self.history_menu = false;
        self.slide_history_in();
        if self.sidebar && matches!(self.conv.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
    }
}

impl Gx {
    pub fn open_settings(&mut self) {
        self.dismiss_file_menu();
        self.browser.release_focus();
        self.term.focused = false;
        self.reload_mcp();
        self.settings = true;
        self.exts.open = false;
        self.cookie_import.open = false;
        self.pair_phone.open = false;
        self.ext_panels.focused = false;
        self.ext_panels.refresh_installed();
        self.agent_reg.open = false;
        self.palette = None;
    }

    /// Open ~/.gx/mcp.json in the default text editor, starting it from a
    /// template the first time.
    pub fn edit_mcp(&mut self, cx: &mut Context<Self>) {
        let Some(path) = mcp::global_path() else { return };
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, mcp::TEMPLATE);
        }
        cx.open_with_system(&path);
        self.show_flash("Save the file, then reopen settings to see your servers");
    }
}

impl Gx {
    pub(super) fn set_builtin_browser(&mut self, on: bool) {
        self.mcp_state.disabled.retain(|d| d != crate::chat::BUILTIN_BROWSER);
        if !on {
            self.mcp_state.disabled.push(crate::chat::BUILTIN_BROWSER.to_string());
        }
        self.mcp_state.save();
        if let Some(server) = &self.browser_mcp { server.set_browser_enabled(on); }
        if !on { self.browser.cancel_calls("Browser access was disabled"); }
    }

    pub(super) fn toggle_mcp(&mut self, ix: usize, on: bool) {
        let Some(server) = self.mcp_servers.get(ix).cloned() else { return };
        self.mcp_state.set_on(&server, &self.workspace, on);
        self.mcp_state.save();
    }
}
