//! Renaming, deleting and exporting conversations.

use super::*;

impl Gx {
    pub fn start_rename(&mut self, id: String, cx: &gpui::App) {
        let title = self.history_rows(cx).iter().find(|s| s.id == id).map(|s| s.title.clone()).or(self.conv.title.clone()).unwrap_or_default();
        self.dismiss_sidebar();
        self.open_palette(PaletteMode::Rename { id }, &title);
    }

    pub(super) fn rename(&mut self, id: &str, title: String, cx: &mut Context<Self>) {
        if title.is_empty() {
            self.titles.remove(id);
        } else {
            self.titles.insert(id.to_string(), title.clone());
            for s in self.sessions.iter_mut().filter(|s| s.id == id) {
                s.title = title.clone();
            }
            if self.conv.session_id.as_deref() == Some(id) {
                self.conv.title = Some(title);
            }
        }
        cx.global_mut::<crate::chat::history::History>().set_title(id, self.titles.get(id).cloned());
    }

    /// Delete with the agent when it supports that; otherwise just stop
    /// listing it here.
    pub fn delete_session(&mut self, agent: &str, id: String, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        if self.conv.can_delete_sessions && agent == self.conv.agent.id() {
            self.cancel_session_refresh();
            self.conv.request("session/delete", json!({"sessionId": id}), Pending::Delete);
        } else {
            self.hidden.push(id.clone());
            save_state("hidden", &serde_json::to_string(&self.hidden).unwrap_or_default());
        }
        self.sessions.retain(|s| s.id != id);
        self.titles.remove(&id);
        self.forget_history(&id, cx);
        crate::session::Choice::forget(&id);
        if self.conv.session_id.as_deref() == Some(id.as_str()) && !self.busy() {
            self.start_new_conversation();
            self.sidebar = true;
        }
    }

    pub fn export(&mut self, cx: &mut Context<Self>) {
        if self.conv.turns.is_empty() {
            self.show_flash("Nothing to export yet");
            cx.notify();
            return;
        }
        let title = self.conv.title.clone().unwrap_or_else(|| "Conversation".into());
        let markdown = self.to_markdown(&title);
        let name: String = title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '-' })
            .collect::<String>()
            .trim()
            .to_string();
        let dir = dirs::download_dir().filter(|d| d.is_dir()).unwrap_or(self.workspace.clone());
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{name}.md")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let msg = match std::fs::write(&path, markdown) {
                    Ok(()) => format!("Saved {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    Err(e) => format!("Couldn't save: {e}"),
                };
                this.update(cx, |this, cx| {
                    this.show_flash(msg);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(crate) fn to_markdown(&self, title: &str) -> String {
        let mut out = format!("# {title}\n\n");
        for t in &self.conv.turns {
            out.push_str("## You\n\n");
            out.push_str(&t.prompt);
            out.push_str("\n\n");
            for a in &t.attachments {
                out.push_str(&format!("*Attached: {}*\n\n", a.name()));
            }
            out.push_str(&format!("## {}\n\n", self.conv.agent.label()));
            for item in &t.items {
                match item {
                    Item::Text { text, .. } => {
                        out.push_str(text.trim_end());
                        out.push_str("\n\n");
                    }
                    Item::Media(media) => out.push_str(&format!("{}\n\n", media.to_markdown())),
                    Item::Tool(tc) => out.push_str(&format!("- *{}*\n", tc.title)),
                    Item::Diff { path, old, new, .. } => {
                        out.push_str(&format!("\n`{path}`\n\n```diff\n"));
                        for l in old.lines() {
                            out.push_str(&format!("-{l}\n"));
                        }
                        for l in new.lines() {
                            out.push_str(&format!("+{l}\n"));
                        }
                        out.push_str("```\n\n");
                    }
                    Item::Plan(entries) => {
                        for e in entries {
                            let mark = if e.status == "completed" { "x" } else { " " };
                            out.push_str(&format!("- [{mark}] {}\n", e.content));
                        }
                        out.push('\n');
                    }
                    Item::Notice(n) => out.push_str(&format!("> {n}\n\n")),
                    Item::Thought { .. } | Item::Ask { .. } => {}
                }
            }
        }
        out
    }
}
