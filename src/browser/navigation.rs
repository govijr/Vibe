//! Navigation, tab switching, devtools, focus and where the view sits.

use super::*;

impl Browser {
    pub(super) fn set_url(&mut self, url: String) {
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

    pub(super) fn load(&mut self, url: &str) {
        // A navigation while a native view is starting supersedes a popup's
        // original start address too.
        self.tab.start = None;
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

    pub(super) fn stop(&mut self) {
        self.cancel_calls("The user stopped the page");
        self.run("window.stop()");
        self.tab.loading = false;
    }

    pub(super) fn run(&self, js: &str) {
        if let Some(w) = &self.tab.web {
            let _ = w.evaluate_script(js);
        }
    }

    pub(super) fn reset_tab_ui(&mut self) {
        self.address.set_text(&self.tab.url);
        self.editing_address = false;
        self.release_focus();
        self.error = None;
        self.placed = None;
    }

    pub(super) fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.cancel_calls("The user switched browser tabs");
        self.hide();
        std::mem::swap(&mut self.tab, &mut self.tabs[index]);
        self.reset_tab_ui();
    }

    pub(super) fn close_tab(&mut self) {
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
    pub(super) fn edit(&self, command: &str) {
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
    pub fn ensure(&mut self, window: &Window, cx: &mut gpui::App) {
        if self.tab.web.is_some() || !self.open || self.error.is_some() {
            return;
        }
        #[cfg(windows)]
        {
            if let Some(pending) = &self.tab.pending {
                let Some(built) = pending.take() else { return };
                self.tab.pending = None;
                match built {
                    Ok(web) => {
                        // Navigation may have changed while WebView2 pumped messages.
                        let start = self.tab.start.take().unwrap_or_else(|| self.tab.url.clone());
                        if !start.is_empty() {
                            if let Err(e) = web.load_url(&start) {
                                self.error = Some(format!("Couldn't load the page: {e}"));
                            }
                        }
                        self.tab.set_view(View { web }, &self.tab_count);
                        self.visible = false;
                        self.tab.loading = !start.is_empty();
                    }
                    Err(e) => self.error = Some(format!("Couldn't start the browser: {e}. Check that Microsoft Edge WebView2 Runtime is installed.")),
                }
                self.placed = None;
            } else {
                let (events, count) = (self.tab.events.clone(), self.tab_count.clone());
                match crate::windows_host::Pending::start(window, cx, move |parent, context| {
                    attach(configure_view(WebViewBuilder::new_with_web_context(context), &events, &count).with_visible(false), parent, &events).map(|view| view.web)
                }) {
                    Ok(pending) => self.tab.pending = Some(pending),
                    Err(e) => self.error = Some(format!("Couldn't start the browser: {e}")),
                }
            }
            return;
        }
        #[cfg(not(windows))]
        {
            let _ = cx;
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

impl Browser {
    pub(crate) fn automation_tabs(&mut self, method: &str, params: &Value) -> crate::automation::Result<Value> {
        use serde_json::json;
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);

        for tab in std::iter::once(&mut self.tab).chain(self.tabs.iter_mut()) {
            if tab.automation_id == 0 {
                tab.automation_id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            }
        }
        let active = self.tab.automation_id;
        Ok(match method {
            "browser_tabs" => json!({
                "active": active,
                "tabs": std::iter::once(&self.tab).chain(&self.tabs).map(|tab| json!({
                    "id": tab.automation_id, "url": tab.url, "title": tab.title, "loading": tab.loading
                })).collect::<Vec<_>>()
            }),
            "browser_new_tab" => {
                if self.tabs.len() + 1 >= MAX_TABS {
                    return Err(TABS_FULL.into());
                }
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                self.cancel_calls("The browser opened a new tab");
                self.open_tab(Tab {
                    automation_id: id,
                    _counted: Some(self.tab_count.clone()),
                    ..Tab::default()
                });
                if let Some(url) = params["url"].as_str() {
                    self.go(url);
                }
                json!({"tab": id})
            }
            "browser_focus_tab" | "browser_close_tab" => {
                let id = params["tab"].as_u64().ok_or("Provide a browser tab ID")?;
                let closing = method == "browser_close_tab";
                if id == active {
                    if closing {
                        self.close_tab();
                    }
                } else {
                    let index = self.tabs.iter().position(|tab| tab.automation_id == id)
                        .ok_or_else(|| format!("No browser tab {id}"))?;
                    if closing {
                        self.tabs.remove(index);
                    } else {
                        self.switch_tab(index);
                    }
                }
                json!({"tab": id})
            }
            _ => return Err(format!("Unknown browser tab operation {method}")),
        })
    }
}
