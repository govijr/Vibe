//! Tabs and the main loop: events from pages and serving agent calls.

use super::*;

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
                    Event::TabsFull => push_log(tab, "warning", "Vibe", TABS_FULL.into()),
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
                    push_log(&mut self.tab, "warning", "Vibe", TABS_FULL.into());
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
    pub(super) fn loads_done(&mut self, answer: Result<String, String>) {
        for w in self.load_waiters.drain(..) {
            let _ = w.reply.send(answer.clone());
        }
    }

    /// A page opened a new window: show it in a new tab, keeping this one.
    pub(super) fn open_tab(&mut self, tab: Tab) {
        self.hide();
        self.tabs.push(std::mem::replace(&mut self.tab, tab));
        self.reset_tab_ui();
        self.tab_changed("The page opened a new tab, which is showing now, so this call stopped there. Call browser_find again.");
    }

    /// A page changed which tab is showing. The agent's work was on the one
    /// before: the call under way answers once the new one has settled, and
    /// any behind it don't run, as they were meant for another page.
    pub(super) fn tab_changed(&mut self, text: &str) {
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
    pub(super) fn drop_work(&mut self) {
        self.jobs.clear();
        self.settling.clear();
        self.load_waiters.clear();
        self.waiting = None;
        self.evals.clear();
        self.answers.lock().unwrap().clear();
        self.quiet.forget();
    }

    /// Take the tab showing away, for the one that opened it, or else the newest.
    pub(super) fn leave_tab(&mut self) {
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
    pub(super) fn awaits_usable(&self, w: &LoadWaiter) -> bool {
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
    pub(super) fn poll_settling(&mut self, now: Instant) {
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
    pub(super) fn poll_usable(&mut self, now: Instant) {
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
    pub(super) fn watch_effects(&mut self, focus: bool) {
        self.quiet.forget();
        if SETTLES_EARLY {
            self.run(&format!("{QUIET_JS}({{\"start\":true,\"focus\":{focus}}})"));
        }
    }
}
