//! The agent's terminal tools: running commands and reading output.

use super::*;

/// How long `terminal_run` waits by default, and at most (the MCP request
/// itself gives up after 60 s).
pub(super) const RUN_WAIT: u64 = 30;
pub(super) const RUN_WAIT_MAX: u64 = 55;
/// Finished command tabs kept around before the oldest are closed.
pub(super) const KEEP_FINISHED: usize = 4;

impl Gx {
    /// One `terminal_*` tool call from the agent.
    pub fn handle_terminal_call(&mut self, call: Call) {
        let args = &call.args;
        let max_lines = args.get("lines").and_then(Value::as_u64).unwrap_or(200).clamp(1, 5000) as usize;
        let reply = match call.tool.as_str() {
            "terminal_list" => {
                let list = self.term
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.remote.is_none())
                    .map(|(i, s)| {
                        let front = if i == self.term.active && self.term.open { ", in front" } else { "" };
                        let who = if s.command.is_some() { "agent command" } else { "shell" };
                        format!("[{}] \"{}\" ({who}, {}{front})", s.id, s.title, s.status())
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(if list.is_empty() { "No local terminal tabs are open.".into() } else { list })
            }
            "terminal_read" => self.term.pick(args).map(|s| format!("Tab {} \"{}\" ({})\n\n{}", s.id, s.title, s.status(), s.text(max_lines))),
            "terminal_write" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                let enter = args.get("enter").and_then(Value::as_bool).unwrap_or(true);
                match self.term.pick(args) {
                    Ok(s) if s.exited => Err(format!("Tab {} has exited.", s.id)),
                    Ok(s) => {
                        let mut bytes = text.replace('\n', "\r").into_bytes();
                        if enter {
                            bytes.push(b'\r');
                        }
                        s.write(bytes);
                        Ok(format!("Sent to tab {}. Call terminal_read to see the result.", s.id))
                    }
                    Err(e) => Err(e),
                }
            }
            "terminal_run" => {
                let command = args.get("command").and_then(Value::as_str).unwrap_or_default().trim().to_string();
                if command.is_empty() {
                    Err("command is empty".into())
                } else {
                    let wait = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(RUN_WAIT).clamp(1, RUN_WAIT_MAX);
                    match self.spawn_command_tab(&command) {
                        Ok(tab) => {
                            self.term.runs.push(Run {
                                tab,
                                reply: call.reply,
                                deadline: Instant::now() + Duration::from_secs(wait),
                                max_lines,
                            });
                            return;
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            other => Err(format!("Unknown tool: {other}")),
        };
        let _ = call.reply.send(reply);
    }

    /// For the ▶ Run button: whether a command tab has exited (and how), and
    /// its last `lines` of output. None once the tab is closed.
    pub(crate) fn command_tab_state(&self, id: u64, lines: usize) -> Option<(bool, Option<i32>, String)> {
        self.term.by_id(id).map(|s| (s.exited, s.exit_code, s.text(lines)))
    }

    /// Ctrl-C to a tab's program.
    pub(crate) fn interrupt_tab(&self, id: u64) {
        if let Some(s) = self.term.by_id(id).filter(|s| !s.exited) {
            s.write(&b"\x03"[..]);
        }
    }

    /// A new tab running `command`, shown in front without taking the keyboard.
    pub(crate) fn spawn_command_tab(&mut self, command: &str) -> Result<u64, String> {
        let finished: Vec<u64> = self.term.tabs.iter().filter(|s| s.command.is_some() && s.exited).map(|s| s.id).collect();
        for id in finished.iter().take(finished.len().saturating_sub(KEEP_FINISHED - 1)) {
            if let Some(i) = self.term.index_of(*id) {
                self.term.remove_at(i);
            }
        }
        self.term.next_id += 1;
        let id = self.term.next_id;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let s = match &self.remote_host {
            Some(host) => Session::spawn_remote(id, (cols, rows), host.shell_only(), Some(&self.workspace), Some(command), None),
            None => Session::spawn(id, &self.workspace, cols, rows, Some(command), None),
        }?;
        self.term.add(s, None);
        self.term.open = true;
        Ok(id)
    }

    /// Answers `terminal_run` calls whose command finished or ran out of time.
    pub(super) fn service_runs(&mut self) -> bool {
        if self.term.runs.is_empty() {
            return false;
        }
        let now = Instant::now();
        let runs = std::mem::take(&mut self.term.runs);
        for run in runs {
            let Some(s) = self.term.by_id(run.tab) else {
                let _ = run.reply.send(Err("The tab was closed before the command finished.".into()));
                continue;
            };
            if s.exited {
                let code = s.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
                let _ = run.reply.send(Ok(format!("Exit code {code} (tab {})\n\n{}", s.id, s.text(run.max_lines))));
            } else if now >= run.deadline {
                let _ = run.reply.send(Ok(format!(
                    "Still running in tab {} (left running; the user can see it). Output so far:\n\n{}\n\n\
                     Call terminal_read with tab={} to check on it, or terminal_write with text \"\\u0003\" and enter=false to stop it.",
                    s.id,
                    s.text(run.max_lines),
                    s.id
                )));
            } else {
                self.term.runs.push(run);
            }
        }
        true
    }
}

impl Gx {
    pub(crate) fn automation_terminal(&mut self, method: &str, args: &Value) -> crate::automation::Result<Value> {
        use serde_json::json;

        Ok(match method {
            "terminal_list" => json!({
                "active": self.term.active_id(),
                "tabs": self.term.tabs.iter().map(|tab| json!({
                    "id": tab.id, "title": tab.title, "command": tab.command, "exited": tab.exited,
                    "exit_code": tab.exit_code, "remote": tab.remote.is_some()
                })).collect::<Vec<_>>()
            }),
            "terminal_read" => {
                let tab = self.term.pick(args)?;
                let lines = args["lines"].as_u64().unwrap_or(200).clamp(1, 5000) as usize;
                let output = tab.text(lines);
                let mut start = output.len().saturating_sub(1_000_000);
                while !output.is_char_boundary(start) {
                    start += 1;
                }
                json!({"tab": tab.id, "exited": tab.exited, "exit_code": tab.exit_code,
                       "text": &output[start..], "truncated": start > 0})
            }
            "terminal_open" | "terminal_split" => {
                self.make_room(crate::docks::Tool::Terminal);
                let axis = (method == "terminal_split").then(|| {
                    if args["direction"] == "down" { crate::shell::Axis::Column } else { crate::shell::Axis::Row }
                });
                self.open_terminal_tab(rand::random(), axis);
                if let Some(error) = &self.term.error {
                    return Err(error.clone());
                }
                json!({"tab": self.term.active_id()})
            }
            "terminal_start" => {
                let command = crate::automation::string(args, "command")?.trim();
                if command.is_empty() {
                    return Err("command is empty".into());
                }
                self.make_room(crate::docks::Tool::Terminal);
                json!({"tab": self.spawn_command_tab(command)?})
            }
            "terminal_close" | "terminal_focus" | "terminal_interrupt" => {
                let tab = self.term.pick(args)?.id;
                match method {
                    "terminal_close" => self.close_terminal_tab(self.term.index_of(tab).unwrap()),
                    "terminal_interrupt" => self.interrupt_tab(tab),
                    _ => {
                        self.make_room(crate::docks::Tool::Terminal);
                        self.term.open = true;
                        self.term.focused = true;
                        self.term.focus_session(tab);
                    }
                }
                json!({"tab": tab})
            }
            _ => return Err(format!("Unknown terminal operation {method}")),
        })
    }
}
