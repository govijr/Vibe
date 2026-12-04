//! Automation uses the same editor buffers and repository readers as the workbench.

use super::*;
use crate::automation::{Outcome, Result, string};
use serde_json::{Value, json};

fn relative_path(params: &Value) -> Result<&str> {
    let path = string(params, "path")?;
    if path.contains(['\\', '\0']) || Path::new(path).has_root() {
        return Err("Expected a workspace-relative path.".into());
    }
    Directory::safe_file(path)?;
    Ok(path)
}

impl Gx {
    pub(crate) fn automation_workbench(
        &mut self,
        method: &str,
        params: &Value,
        cancelled: &Arc<std::sync::atomic::AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Result<Outcome> {
        let offset = params["offset"].as_u64().unwrap_or(0) as usize;
        let limit = params["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
        let value = match method {
            "files_list" => {
                let dir = Directory::from_view(self);
                return Ok(background(cx, move || {
                    let paths = dir.files()?;
                    let total = paths.len();
                    let paths = paths
                        .into_iter()
                        .skip(offset)
                        .take(limit)
                        .collect::<Vec<_>>();
                    Ok(json!({"paths": paths, "offset": offset, "total": total}))
                }));
            }
            "files_search" => {
                let query = string(params, "query")?.to_owned();
                if query.trim().is_empty() {
                    return Err("Provide a search query.".into());
                }
                let regex = params["regex"] == true;
                let case = params["case_sensitive"] == true;
                let root = self.workspace.clone();
                let cancelled = cancelled.clone();
                return Ok(background(cx, move || {
                    let result =
                        crate::code_search::search(&root, None, &query, regex, case, &cancelled)?;
                    let hits = result
                        .hits
                        .iter()
                        .map(|hit| {
                            json!({
                                "path": hit.path, "line": hit.line, "preview": hit.preview
                            })
                        })
                        .collect::<Vec<_>>();
                    Ok(json!({"hits": hits, "limited": result.limited}))
                }));
            }
            "git_status" => {
                let dir = Directory::from_view(self);
                return Ok(background(cx, move || {
                    let status = read_status(&dir)?;
                    let total = status.changes.len();
                    let changes = status.changes.iter().skip(offset).take(limit).map(|change| json!({
                        "path": change.path, "status": change.status, "staged": change.staged,
                        "added": change.added, "removed": change.removed
                    })).collect::<Vec<_>>();
                    Ok(json!({
                        "repository": status.repo, "branch": status.branch, "upstream": status.upstream,
                        "ahead": status.ahead, "behind": status.behind, "changes": changes,
                        "offset": offset, "total": total
                    }))
                }));
            }
            "git_diff" => {
                let path = relative_path(params)?.to_owned();
                let staged = params["staged"] == true;
                let dir = Directory::from_view(self);
                return Ok(background(cx, move || {
                    let status = read_status(&dir)?;
                    let change = status
                        .changes
                        .iter()
                        .find(|change| change.path == path && change.staged == staged)
                        .ok_or(
                            "No matching changed file. Use git_status for paths and staged state.",
                        )?;
                    let lines = read_diff(&dir, change);
                    let total = lines.len();
                    let lines = lines.iter().skip(offset).take(limit).map(|line| json!({
                        "kind": match line.kind {
                            LineKind::Hunk => "hunk", LineKind::Add => "add",
                            LineKind::Del => "delete", LineKind::Ctx => "context"
                        },
                        "old": line.old, "new": line.new, "text": line.text.chars().take(1024).collect::<String>()
                    })).collect::<Vec<_>>();
                    Ok(
                        json!({"path": path, "staged": staged, "offset": offset, "total": total, "lines": lines}),
                    )
                }));
            }
            "git_stage" | "git_unstage" | "git_commit" => {
                let (reply, receiver) = mpsc::channel();
                if method == "git_commit" {
                    let message = string(params, "message")?.trim().to_owned();
                    if message.is_empty() {
                        return Err("Provide a commit message.".into());
                    }
                    self.git_action_with_reply(
                        cx,
                        move |dir| {
                            if !read_status(dir)?.changes.iter().any(|change| change.staged) {
                                return Err("Stage changes before committing.".into());
                            }
                            commit(dir, &message, false)
                        },
                        Some(reply),
                    );
                } else {
                    let paths = vec![format!(":(literal){}", relative_path(params)?)];
                    let action = if method == "git_stage" {
                        stage
                    } else {
                        unstage
                    };
                    self.git_action_with_reply(cx, move |dir| action(dir, &paths), Some(reply));
                }
                return Ok(Outcome::Pending(receiver));
            }
            "editor_list" => json!({
                "active": matches!(self.bench.doc, Some(Doc::File)).then_some(self.bench.file.id),
                "tabs": self.bench.files().map(|file| json!({
                    "id": file.id, "path": file.path(), "dirty": file.dirty(),
                    "note": file.viewing.as_ref().and_then(|view| view.note.as_ref())
                })).collect::<Vec<_>>()
            }),
            "editor_open" => {
                let path = relative_path(params)?;
                let full = self
                    .workspace
                    .join(path)
                    .canonicalize()
                    .map_err(|e| e.to_string())?;
                let root = self.workspace.canonicalize().map_err(|e| e.to_string())?;
                if !full.starts_with(root) || !full.is_file() {
                    return Err("Select a file inside the workspace.".into());
                }
                if !self.view_file(path, cx) {
                    return Err("The editor is busy.".into());
                }
                json!({"path": path, "tab": self.bench.file_by_path(path)})
            }
            "editor_focus" | "editor_close" => {
                let id = params["tab"].as_u64().ok_or("Provide an editor tab ID")?;
                if self.bench.file_busy || !self.bench.files().any(|file| file.id == id) {
                    return Err("The editor is busy or the tab has closed.".into());
                }
                if method == "editor_close" {
                    self.close_file_tab(id);
                    if self.bench.files().any(|file| file.id == id) {
                        return Err(
                            "The tab stayed open because its edits could not be saved.".into()
                        );
                    }
                } else {
                    self.activate_file_tab(id);
                }
                json!({"tab": id})
            }
            "editor_read" | "editor_replace" | "editor_save" => {
                let selected = params["tab"].as_u64();
                if self.bench.file_busy
                    || !matches!(self.bench.doc, Some(Doc::File))
                    || selected.is_some_and(|id| id != self.bench.file.id)
                {
                    return Err(
                        "Select the requested editor tab before reading, editing or saving it."
                            .into(),
                    );
                }
                let file = &mut self.bench.file;
                let view = file.viewing.as_ref().ok_or("No file is open")?;
                if let Some(note) = &view.note {
                    return Err(note.clone());
                }
                let tab = file.id;
                match method {
                    "editor_read" => {
                        let limit = params["max_chars"]
                            .as_u64()
                            .unwrap_or(20000)
                            .clamp(1, 100000) as usize;
                        let text = file
                            .code
                            .text
                            .chars()
                            .skip(offset)
                            .take(limit)
                            .collect::<String>();
                        json!({"tab": tab, "path": view.path, "text": text, "dirty": file.dirty(),
                               "offset": offset, "total": file.code.text.chars().count()})
                    }
                    "editor_replace" => {
                        if file.code.text != string(params, "expected_text")? {
                            return Err(
                                "The editor buffer changed. Read it again before replacing it."
                                    .into(),
                            );
                        }
                        let text = string(params, "text")?;
                        if text.len() > EDIT_MAX_BYTES {
                            return Err("Replacement exceeds the editor size limit.".into());
                        }
                        if file.code.text != text {
                            file.code.apply(text.into(), 0..0);
                            self.schedule_editor_save();
                            self.touch_caret();
                        }
                        json!({"tab": tab, "dirty": self.bench.file.dirty()})
                    }
                    _ => {
                        self.save_file();
                        if self.bench.file.dirty() {
                            return Err("The file has unsaved edits. Check the workbench for the save error.".into());
                        }
                        json!({"tab": tab, "saved": true})
                    }
                }
            }
            _ => return Err(format!("Unknown workbench operation {method}")),
        };
        Ok(value.into())
    }
}

fn background(cx: &Context<Gx>, work: impl FnOnce() -> Result<Value> + Send + 'static) -> Outcome {
    let (sender, receiver) = mpsc::channel();
    cx.background_executor()
        .spawn(async move {
            let _ = sender.send(work());
        })
        .detach();
    Outcome::Pending(receiver)
}
