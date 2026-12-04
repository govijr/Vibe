//! Main-thread automation for workspace and pane layout.

use std::sync::{Arc, atomic::AtomicBool};

use serde_json::{Value, json};

use super::*;
use crate::automation::{Outcome, Result, folder};

fn layout(node: &Node, leaf_key: &str) -> Value {
    match node {
        Node::Leaf(id) => json!({(leaf_key): id}),
        Node::Split { axis, ratio, a, b } => json!({
            "direction": if *axis == Axis::Row { "right" } else { "down" },
            "ratio": ratio, "first": layout(a, leaf_key), "second": layout(b, leaf_key)
        }),
    }
}

impl Shell {
    pub(crate) fn automation(
        &mut self,
        method: &str,
        params: &Value,
        cancelled: &Arc<AtomicBool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Outcome> {
        let id = params["workspace"].as_u64().unwrap_or(self.focused);
        let axis = if params["direction"] == "down" {
            Axis::Column
        } else {
            Axis::Row
        };
        let result = match method {
            "window_focus" => {
                window.activate_window();
                json!({"window": window.window_handle().window_id().as_u64()})
            }
            "workspace_list" => json!({
                "focused": self.focused, "zoomed": self.zoomed, "layout": layout(&self.layout, "workspace"),
                "workspaces": self.views.iter().map(|view| {
                    let gx = view.gx.read(cx);
                    json!({
                        "id": view.id, "path": gx.workspace, "label": gx.place,
                        "remote": view.machine.is_some(), "visible": self.layout.contains(view.id),
                        "busy": gx.busy()
                    })
                }).collect::<Vec<_>>()
            }),
            "workspace_open" | "workspace_create" => {
                let path = folder(params)?;
                if method == "workspace_create" {
                    self.new_workspace(path, window, cx);
                } else {
                    self.open_local_project(self.focused, path, window, cx);
                }
                json!({"workspace": self.focused})
            }
            _ => {
                let gx = self
                    .view(id)
                    .ok_or_else(|| format!("No workspace {id} in this window"))?
                    .gx
                    .clone();
                match method {
                    "workspace_focus" => {
                        self.show(id, window, cx);
                        json!({"workspace": id})
                    }
                    "workspace_close" => {
                        if self.views.len() < 2 {
                            return Err("The last workspace cannot be closed.".into());
                        }
                        self.close_workspace(id, window, cx);
                        if self.view(id).is_some() {
                            return Err("The workspace stayed open because it has outstanding file saves.".into());
                        }
                        json!({"closed": id})
                    }
                    "worktree_list" | "worktree_create" => {
                        let gx = gx.read(cx);
                        if gx.remote_host.is_some() || matches!(gx.conv.status, Status::NeedsFolder) {
                            return Err("Open a local Git workspace first.".into());
                        }
                        let path = gx.workspace.clone();
                        let (reply, rx) = std::sync::mpsc::channel();
                        if method == "worktree_create" {
                            let project = project_of(&path);
                            self.new_task_with_reply(project, Some(path), None, window, cx, Some(reply));
                        } else {
                            cx.background_executor().spawn(async move {
                                let project = project_of(&path);
                                let worktrees = list_worktrees(&project).iter().map(|tree| json!({
                                    "path": tree.path, "branch": tree.branch, "base": tree.base,
                                    "managed": tree.managed(), "uncommitted": tree.uncommitted,
                                    "unapplied": tree.unapplied
                                })).collect::<Vec<_>>();
                                let _ = reply.send(Ok(json!({"project": project, "worktrees": worktrees})));
                            }).detach();
                        }
                        return Ok(Outcome::Pending(rx));
                    }
                    "pane_split" => {
                        if !self.layout.contains(id) {
                            return Err("Select a visible workspace to split its pane.".into());
                        }
                        self.split(id, axis, window, cx);
                        json!({"workspace": self.focused})
                    }
                    "pane_close" => {
                        if !self.layout.contains(id) || self.shown_ids().len() < 2 {
                            return Err("Select a visible workspace in a split layout.".into());
                        }
                        self.close_pane(id, window, cx);
                        json!({"closed": id, "retained": self.view(id).is_some()})
                    }
                    "pane_zoom" => {
                        if !self.layout.contains(id) || self.shown_ids().len() < 2 {
                            return Err("Select a visible workspace in a split layout.".into());
                        }
                        self.set_focus(id, window, cx);
                        self.zoomed = params["enabled"] == true;
                        json!({"workspace": id, "zoomed": self.zoomed})
                    }
                    "chat_list" | "chat_split" => gx.update(cx, |gx, cx| {
                        if method == "chat_split" {
                            gx.split_chat(axis, window, cx);
                            json!({"chat": gx.chat_focus})
                        } else {
                            json!({
                                "focused": gx.chat_focus, "layout": layout(&gx.chat_tree, "chat"),
                                "chats": std::iter::once(0).chain(gx.split_chats.iter().map(|(id, _)| *id)).collect::<Vec<_>>()
                            })
                        }
                    }),
                    "chat_status" | "chat_approve" | "chat_send" | "chat_cancel" | "chat_new" | "chat_agents" | "chat_agent" | "chat_mode" | "chat_model" | "chat_effort" | "chat_transcript" | "chat_focus" | "chat_close" => {
                        let host = gx.read(cx);
                        let chat = params["chat"].as_u64().unwrap_or(host.chat_focus);
                        let target = if chat == 0 { gx.clone() } else {
                            host.split_chats.iter().find(|(id, _)| *id == chat)
                                .map(|(_, gx)| gx.clone()).ok_or_else(|| format!("No chat {chat} in workspace {id}"))?
                        };
                        if method == "chat_focus" {
                            self.show(id, window, cx);
                            gx.update(cx, |host, cx| host.show_chat(chat, window, cx));
                            return Ok(json!({"chat": chat}).into());
                        }
                        if method == "chat_close" {
                            if chat == 0 {
                                return Err("The workspace's original chat cannot be closed.".into());
                            }
                            gx.update(cx, |host, cx| host.close_chat(chat, window, cx));
                            return Ok(json!({"closed": chat}).into());
                        }
                        return target.update(cx, |gx, cx| {
                            let value = gx.automation_chat(method, params, cx);
                            cx.notify();
                            value.map(Into::into)
                        });
                    }
                    _ => return gx.update(cx, |gx, cx| {
                        let result = gx.automation_tools(method, params, cancelled, cx);
                        cx.notify();
                        result
                    }),
                }
            }
        };
        cx.notify();
        Ok(result.into())
    }
}
