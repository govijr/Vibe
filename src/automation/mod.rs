//! The public Vibe automation catalog and its main-thread dispatcher.

pub(crate) mod protocol;
#[cfg(unix)]
mod socket;


use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

use gpui::App;
use serde_json::{Value, json};

use crate::{browser_mcp, shell::Shell};

pub(crate) type Result<T> = std::result::Result<T, String>;
pub(crate) type Reply = mpsc::Sender<Result<Outcome>>;

pub(crate) enum Outcome {
    Value(Value),
    Tool(mpsc::Receiver<Result<String>>),
    Pending(mpsc::Receiver<Result<Value>>),
}

impl From<Value> for Outcome {
    fn from(value: Value) -> Self {
        Self::Value(value)
    }
}

struct Request {
    method: String,
    params: Value,
    cancelled: Arc<AtomicBool>,
    reply: Reply,
}

pub(crate) fn start(cx: &mut App) {
    #[cfg(unix)]
    {
        let (tx, rx) = async_channel::bounded::<Request>(16);
        match socket::listen(tx) {
            Ok(server) => {
                cx.on_app_quit(move |_| {
                    server.remove_socket();
                    async {}
                })
                .detach();
                cx.spawn(async move |cx| {
                    while let Ok(request) = rx.recv().await {
                        if request.cancelled.load(Ordering::Acquire) {
                            continue;
                        }
                        let result = cx
                            .update(|cx| dispatch(&request, cx))
                            .map_err(|e| e.to_string())
                            .and_then(|result| result);
                        let _ = request.reply.send(result);
                    }
                })
                .detach();
            }
            Err(e) => eprintln!("Vibe automation: {e}"),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cx;
        eprintln!("Vibe automation currently requires Unix domain sockets.");
    }
}

pub(crate) fn cli(args: impl Iterator<Item = String>) -> Result<()> {
    protocol::cli(args)
}

fn dispatch(request: &Request, cx: &mut App) -> Result<Outcome> {
    let Request {
        method,
        params,
        cancelled,
        ..
    } = request;
    let windows = cx
        .windows()
        .into_iter()
        .filter(|handle| handle.downcast::<Shell>().is_some())
        .collect::<Vec<_>>();
    let active = cx.active_window().filter(|handle| windows.contains(handle));
    match method.as_str() {
        "vibe_info" => {
            return Ok(json!({"api_version": 1, "version": env!("CARGO_PKG_VERSION")}).into());
        }
        "window_list" => {
            return Ok(json!({
                "active": active.map(|w| w.window_id().as_u64()),
                "windows": windows.iter().map(|w| w.window_id().as_u64()).collect::<Vec<_>>()
            })
            .into());
        }
        "window_open" => {
            let path = folder(params)?;
            let handle = crate::open_main_window(path, false, cx);
            return Ok(json!({"window": handle.window_id().as_u64()}).into());
        }
        _ => {}
    }
    let window = match params["window"].as_u64() {
        Some(id) => windows.into_iter().find(|w| w.window_id().as_u64() == id),
        None => active.or_else(|| (windows.len() == 1).then(|| windows[0])),
    }
    .ok_or("Select an open Vibe window using window_list and the window parameter.")?;
    window
        .downcast::<Shell>()
        .unwrap()
        .update(cx, |shell, window, cx| {
            shell.automation(method, params, cancelled, window, cx)
        })
        .map_err(|e| e.to_string())?
}

pub(crate) fn folder(params: &Value) -> Result<std::path::PathBuf> {
    let path = std::path::Path::new(string(params, "path")?);
    if !path.is_absolute() || !path.is_dir() {
        return Err("path must be an absolute path to an existing directory".into());
    }
    path.canonicalize().map_err(|e| e.to_string())
}

pub(crate) fn string<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params[key]
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))
}

fn schema(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": description, "inputSchema": {
        "type": "object", "properties": properties, "required": required, "additionalProperties": false
    }})
}

fn catalog() -> &'static [Value] {
    static TOOLS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(build_catalog)
}

fn build_catalog() -> Vec<Value> {
    let string = json!({"type": "string"});
    let id = json!({"type": "integer", "minimum": 0});
    let flag = json!({"type": "boolean"});
    let axis = json!({"type": "string", "enum": ["right", "down"]});
    let panel = json!({"type": "string", "enum": ["files", "changes", "terminal", "browser"]});
    let mut global = vec![
        schema(
            "vibe_info",
            "Read the Vibe build and automation API versions.",
            json!({}),
            &[],
        ),
        schema(
            "window_list",
            "List IDE windows and their stable IDs.",
            json!({}),
            &[],
        ),
        schema(
            "window_open",
            "Open a Vibe window on an absolute folder path.",
            json!({"path": string}),
            &["path"],
        ),
    ];
    let mut windows = vec![
        schema(
            "window_focus",
            "Activate the selected window.",
            json!({}),
            &[],
        ),
        schema(
            "workspace_list",
            "List workspaces and their pane layout in a window.",
            json!({}),
            &[],
        ),
        schema(
            "workspace_open",
            "Open or select a local project in a window.",
            json!({"path": string}),
            &["path"],
        ),
        schema(
            "workspace_create",
            "Open a new workspace and conversation in an existing local folder.",
            json!({"path": string}),
            &["path"],
        ),
    ];
    let mut workspaces = vec![
        schema(
            "workspace_focus",
            "Show a workspace in the current layout.",
            json!({}),
            &[],
        ),
        schema(
            "workspace_close",
            "Close a workspace and its conversations, saving outstanding file edits first.",
            json!({}),
            &[],
        ),
        schema(
            "pane_split",
            "Split a visible workspace pane and return the new workspace ID.",
            json!({"direction": axis}),
            &["direction"],
        ),
        schema(
            "pane_close",
            "Close a split pane with Vibe's usual workspace retention behavior.",
            json!({}),
            &[],
        ),
        schema(
            "pane_zoom",
            "Set whether a visible workspace fills its window.",
            json!({"enabled": flag}),
            &["enabled"],
        ),
        schema(
            "chat_list",
            "List chat pane IDs in a workspace. Chat 0 is the original conversation.",
            json!({}),
            &[],
        ),
        schema(
            "chat_split",
            "Split the current chat pane and return the new chat ID.",
            json!({"direction": axis}),
            &["direction"],
        ),
        schema(
            "panel_set",
            "Show or hide an IDE panel.",
            json!({"panel": panel, "visible": flag}),
            &["panel", "visible"],
        ),
        schema(
            "editor_list",
            "List open editor tabs, including unsaved state and the active tab.",
            json!({}),
            &[],
        ),
        schema(
            "editor_open",
            "Open a workspace-relative path in the editor. Poll editor_list or editor_read for loading state.",
            json!({"path": string}),
            &["path"],
        ),
        schema(
            "editor_read",
            "Read a page of the current editor buffer, including unsaved edits.",
            json!({"tab": id, "offset": id, "max_chars": id}),
            &[],
        ),
        schema(
            "editor_replace",
            "Replace the current file buffer if its full text still matches expected_text.",
            json!({"tab": id, "expected_text": string, "text": string}),
            &["expected_text", "text"],
        ),
        schema(
            "editor_focus",
            "Select an open editor tab by ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "editor_close",
            "Close an editor tab using the usual save behavior.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "editor_save",
            "Save the current editor buffer.",
            json!({"tab": id}),
            &[],
        ),
        schema(
            "editor_show_chat",
            "Switch the main pane to the agent conversation.",
            json!({}),
            &[],
        ),
        schema(
            "files_list",
            "List a page of workspace-relative file paths.",
            json!({"offset": id, "limit": id}),
            &[],
        ),
        schema(
            "files_search",
            "Search workspace files for a literal string or regex.",
            json!({"query": string, "regex": flag, "case_sensitive": flag}),
            &["query"],
        ),
        schema(
            "worktree_list",
            "List checkouts of the selected workspace's Git project.",
            json!({}),
            &[],
        ),
        schema(
            "worktree_create",
            "Create a task worktree from the selected workspace's branch and open it.",
            json!({}),
            &[],
        ),
        schema(
            "git_status",
            "Read the current repository, branch and changed files.",
            json!({"offset": id, "limit": id}),
            &[],
        ),
        schema(
            "git_diff",
            "Read a page of a changed file's diff.",
            json!({"path": string, "staged": flag, "offset": id, "limit": id}),
            &["path"],
        ),
        schema(
            "git_stage",
            "Stage a workspace-relative path.",
            json!({"path": string}),
            &["path"],
        ),
        schema(
            "git_unstage",
            "Unstage a workspace-relative path.",
            json!({"path": string}),
            &["path"],
        ),
        schema(
            "git_commit",
            "Commit the staged changes with an explicit message.",
            json!({"message": string}),
            &["message"],
        ),
        schema(
            "browser_state",
            "Read the current browser URL, title and loading state.",
            json!({}),
            &[],
        ),
        schema(
            "browser_tabs",
            "List browser tabs and stable IDs.",
            json!({}),
            &[],
        ),
        schema(
            "browser_new_tab",
            "Open a new browser tab and return its ID.",
            json!({"url": string}),
            &[],
        ),
        schema(
            "browser_focus_tab",
            "Select a browser tab by ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "browser_close_tab",
            "Close a browser tab by ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "terminal_open",
            "Open a fresh interactive shell tab and return its ID.",
            json!({}),
            &[],
        ),
        schema(
            "terminal_split",
            "Start an interactive shell in a terminal split.",
            json!({"direction": axis}),
            &["direction"],
        ),
        schema(
            "terminal_interrupt",
            "Send Ctrl-C to a running terminal by tab ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "terminal_focus",
            "Select a terminal by tab ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "terminal_close",
            "Close a terminal tab by ID.",
            json!({"tab": id}),
            &["tab"],
        ),
        schema(
            "terminal_start",
            "Start a command in a terminal tab and immediately return its ID.",
            json!({"command": string}),
            &["command"],
        ),
        schema(
            "run_list",
            "List configured and detected Run targets and their running terminal tabs.",
            json!({}),
            &[],
        ),
        schema(
            "run_stop",
            "Stop a running Run target by name.",
            json!({"name": string}),
            &["name"],
        ),
    ];
    workspaces.extend(browser_mcp::catalog().into_iter().filter_map(|mut tool| {
        match tool["name"].as_str()? {
            "browser_screenshot" => return None,
            "terminal_read" | "terminal_list" => {
                tool["description"] =
                    "Read structured terminal state, including exit status.".into()
            }
            _ => {}
        }
        tool["inputSchema"]["additionalProperties"] = false.into();
        Some(tool)
    }));
    let mut chats = vec![
        schema(
            "chat_approve",
            "Resolve a pending approval using the IDs and options in chat_status.",
            json!({"turn": id, "item": id, "option": string, "approval": string}),
            &["turn", "item", "option", "approval"],
        ),
        schema(
            "chat_status",
            "Read agent readiness, session status, model choices and pending user approval count.",
            json!({}),
            &[],
        ),
        schema(
            "chat_send",
            "Send a prompt to an idle, ready conversation and return its turn index.",
            json!({"text": string}),
            &["text"],
        ),
        schema(
            "chat_cancel",
            "Request cancellation of the active turn.",
            json!({}),
            &[],
        ),
        schema(
            "chat_new",
            "Start a fresh conversation in a chat pane.",
            json!({}),
            &[],
        ),
        schema("chat_focus", "Show and focus a conversation pane.", json!({}), &[]),
        schema(
            "chat_close",
            "Hide a split-off conversation pane and keep its agent running.",
            json!({}),
            &[],
        ),
        schema(
            "chat_agents",
            "List agents available in Vibe.",
            json!({}),
            &[],
        ),
        schema(
            "chat_agent",
            "Switch an idle chat pane to an available agent and start a new conversation.",
            json!({"agent": string}),
            &["agent"],
        ),
        schema(
            "chat_mode",
            "Select a mode from chat_status for the current agent.",
            json!({"mode": string}),
            &["mode"],
        ),
        schema(
            "chat_model",
            "Select one of the model IDs listed by chat_status.",
            json!({"model": string}),
            &["model"],
        ),
        schema(
            "chat_effort",
            "Set the agent's reasoning effort using an ID from chat_status.",
            json!({"effort": string}),
            &["effort"],
        ),
        schema(
            "chat_transcript",
            "Read recent turns and their linked text, tool and approval items.",
            json!({"offset": id, "limit": id}),
            &[],
        ),
    ];
    for tool in &mut chats {
        tool["inputSchema"]["properties"]["chat"] = id.clone();
        tool["inputSchema"]["properties"]["expected_session"] = string.clone();
        tool["inputSchema"]["properties"]["expected_agent"] = string.clone();
    }
    for tool in workspaces.iter_mut().chain(chats.iter_mut()) {
        tool["inputSchema"]["properties"]["workspace"] = id.clone();
    }
    for tool in windows
        .iter_mut()
        .chain(workspaces.iter_mut())
        .chain(chats.iter_mut())
    {
        tool["inputSchema"]["properties"]["window"] = id.clone();
    }
    global.extend(windows);
    global.extend(workspaces);
    global.extend(chats);
    global
}
