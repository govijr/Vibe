//! The agent's browser tools: wait, navigate, console, network, screenshot, eval.

use super::*;

impl Browser {
    /// browser_wait: until something is on the page, or off it.
    pub(super) fn wait_tool(&mut self, args: Value, reply: Reply, now: Instant) {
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

    pub(super) fn poll_waiting(&mut self, now: Instant) {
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

    pub(super) fn navigate_tool(&mut self, args: &Value, reply: Reply, now: Instant) {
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

    pub(super) fn marks(&self) -> Marks {
        Marks { seq: self.tab.next_seq, title: self.tab.title.clone(), document: self.tab.document, starts: self.tab.starts }
    }

    /// What an action did besides its own result: errors it logged, requests
    /// that failed, a dialog it opened, a new title. Empty when nothing did.
    pub(super) fn changes_since(&self, before: &Marks) -> String {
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
    pub(super) fn console_tool(&mut self, args: &Value) -> String {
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
    pub(super) fn network_tool(&mut self, args: &Value, reply: Reply) {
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
    pub(super) fn screenshot_tool(&self, args: &Value, reply: Reply) {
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
    pub(super) fn take_shots(&mut self) {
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
    pub(super) fn eval_tool(&mut self, args: &Value, reply: Reply) {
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
    pub(super) fn poll_evals(&mut self, now: Instant) {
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
}
