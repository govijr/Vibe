//! Running agent jobs step by step, and asking you when a page needs it.

use super::*;

impl Browser {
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
    pub(super) fn ask(&self, id: u64, page_tool: &str, args: &Value) -> Result<(), String> {
        let w = self.tab.web.as_ref().ok_or("The browser isn't ready")?;
        let mut args = args.clone();
        args["base"] = self.next_ref.load(Ordering::Relaxed).max(1).into();
        let answers = self.answers.clone();
        w.evaluate_script_with_callback(&browser_mcp::page_script(page_tool, &args), move |raw| {
            answers.lock().unwrap().push((id, raw));
        })
        .map_err(|e| format!("Couldn't run in the page: {e}"))
    }

    pub(super) fn start_job(&mut self, mut job: Job, now: Instant) {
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
    pub(super) fn step_jobs(&mut self, now: Instant) {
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
    pub(super) fn advance(&mut self, mut job: Job, answer: Option<String>, now: Instant) {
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
                    text.push_str(" (the page didn't take a real click, so Vibe sent script events instead)");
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
                    Some("fallback") => text.push_str(" (real key presses didn't reach it, so Vibe set the text by script)"),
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

    pub(super) fn ask_next(&mut self, mut job: Job, page_tool: &str) {
        job.wait = None;
        match self.ask(job.id, page_tool, &job.args) {
            Ok(()) => self.jobs.push(job),
            Err(e) => {
                let _ = job.reply.send(Err(e));
            }
        }
    }

    /// Answer once the action has played out, any page it opens included.
    pub(super) fn settle(&mut self, reply: Reply, text: String, before: Marks, now: Instant) {
        self.settling.push(Settling {
            reply,
            text,
            before,
            began: now,
        });
    }

    pub(super) fn agent_input(&mut self, now: Instant) {
        self.agent_input_until = Some(now + Duration::from_millis(1500));
    }

    pub(super) fn native(&self, f: impl FnOnce(&WebView) -> Result<(), String>) -> Result<(), String> {
        f(self.tab.web.as_ref().ok_or("The browser isn't ready")?)
    }
}
