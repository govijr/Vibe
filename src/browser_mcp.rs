//! gx's built-in MCP server: tools the agent can call to drive the browser
//! panel and the terminal drawer.
//!
//! It speaks MCP's streamable HTTP transport on 127.0.0.1, on a random port,
//! and only answers requests that carry a token gx made at startup. The
//! token reaches the agent with the server's address, so other programs on
//! the Mac can't drive the browser.
//!
//! Requests arrive on a background thread; each tool call is queued for the
//! UI thread, which owns the web view, and the HTTP thread waits for its
//! answer.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc, Mutex, Weak},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

use crate::desktop::{self, Desktop};

pub const NAME: &str = "gx-browser";

/// One tool call waiting for the UI thread.
pub struct Call {
    pub tool: String,
    pub args: Value,
    pub reply: mpsc::Sender<Result<String, String>>,
    pub cancelled: Arc<AtomicBool>,
}

pub struct Server {
    pub port: u16,
    access: Arc<Mutex<Access>>,
    pub inbox: Arc<Mutex<VecDeque<Call>>>,
}

struct Access {
    token: String,
    /// Computer use, reached through the same search-and-use tools.
    desktop: Arc<Desktop>,
    browser_enabled: bool,
    browser_paused: bool,
    calls: Vec<(Value, String, Weak<AtomicBool>)>,
}

impl Access {
    fn cancel(&mut self, browser_only: bool) {
        self.calls.retain(|(_, tool, flag)| {
            if let Some(flag) = flag.upgrade() {
                if !browser_only || tool.starts_with("browser_") {
                    flag.store(true, Ordering::Release);
                }
                true
            } else {
                false
            }
        });
    }
}

impl Server {
    pub fn start() -> std::io::Result<Server> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let token = random_token();
        let inbox: Arc<Mutex<VecDeque<Call>>> = Arc::default();
        let access = Arc::new(Mutex::new(Access {
            token: token.clone(), desktop: Arc::default(), browser_enabled: true, browser_paused: false, calls: Vec::new(),
        }));
        let (t, q) = (access.clone(), inbox.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (t, q) = (t.clone(), q.clone());
                thread::spawn(move || {
                    let _ = serve(stream, &t, &q);
                });
            }
        });
        // For driving gx's browser by hand while working on these tools.
        if std::env::var_os("GX_PRINT_BROWSER_MCP").is_some() {
            eprintln!("gx-browser MCP: http://127.0.0.1:{port}/mcp token {token}");
        }
        Ok(Server { port, access, inbox })
    }

    /// The server as ACP's `mcpServers` entry.
    pub fn to_acp(&self) -> Value {
        json!({
            "type": "http",
            "name": NAME,
            "url": format!("http://127.0.0.1:{}/mcp", self.port),
            "headers": [{"name": "Authorization", "value": format!("Bearer {}", self.access.lock().unwrap().token)}],
        })
    }

    pub fn desktop(&self) -> Arc<Desktop> {
        self.access.lock().unwrap().desktop.clone()
    }

    /// Credentials belong to a single ACP conversation.
    pub fn new_session(&self, browser_enabled: bool) {
        let mut access = self.access.lock().unwrap();
        access.desktop.new_session();
        access.cancel(false);
        access.token = random_token();
        if std::env::var_os("GX_PRINT_BROWSER_MCP").is_some() {
            eprintln!("gx-browser MCP: new token {}", access.token);
        }
        access.browser_enabled = browser_enabled;
        access.browser_paused = false;
    }

    pub fn set_browser_enabled(&self, enabled: bool) {
        let mut access = self.access.lock().unwrap();
        access.browser_enabled = enabled;
        if !enabled { access.cancel(true); }
    }

    pub fn cancel_browser_calls(&self) {
        self.access.lock().unwrap().cancel(true);
    }

    pub fn pause_browser(&self, paused: bool) {
        let mut access = self.access.lock().unwrap();
        access.browser_paused = paused;
        if paused { access.cancel(true); }
    }

    pub fn take_calls(&self) -> Vec<Call> {
        self.inbox.lock().unwrap().drain(..).collect()
    }
}

fn random_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------- HTTP ----------

fn serve(stream: TcpStream, access: &Mutex<Access>, inbox: &Mutex<VecDeque<Call>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    // Keep the connection for as many requests as the client sends.
    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line)? == 0 {
            return Ok(());
        }
        let mut parts = request_line.split_whitespace();
        let (method, path) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
        let mut length = 0usize;
        let mut auth = String::new();
        let mut close = false;
        let mut origin = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-length" => length = v.trim().parse().unwrap_or(0),
                    "authorization" => auth = v.trim().to_string(),
                    "origin" => origin = Some(v.trim().to_string()),
                    "connection" => close = v.trim().eq_ignore_ascii_case("close"),
                    _ => {}
                }
            }
        }
        if length > 8 << 20 {
            out.write_all(b"HTTP/1.1 413 Content Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            return Ok(());
        }
        let mut body = vec![0u8; length.min(8 << 20)];
        reader.read_exact(&mut body)?;

        let (status, payload) = if path.split('?').next() != Some("/mcp") {
            (404, String::new())
        } else if origin.is_some() {
            // Native ACP clients send no Origin. Browser pages cannot use this endpoint.
            (403, String::new())
        } else if auth != format!("Bearer {}", access.lock().unwrap().token) {
            (401, String::new())
        } else if method == "POST" {
            match serde_json::from_slice::<Value>(&body) {
                Ok(msg) => match handle_authorized(&msg, inbox, Some((access, &auth))) {
                    Some(reply) => (200, reply.to_string()),
                    None => (202, String::new()),
                },
                Err(_) => (400, String::new()),
            }
        } else if method == "DELETE" {
            (200, String::new())
        } else {
            // No server-initiated stream: these tools only answer requests.
            (405, String::new())
        };
        let reason = match status {
            200 => "OK",
            202 => "Accepted",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            403 => "Forbidden",
            _ => "Method Not Allowed",
        };
        let mut head = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n", payload.len());
        if status == 200 && !payload.is_empty() {
            head.push_str("Content-Type: application/json\r\n");
        }
        if close {
            head.push_str("Connection: close\r\n");
        }
        head.push_str("\r\n");
        out.write_all(head.as_bytes())?;
        out.write_all(payload.as_bytes())?;
        out.flush()?;
        if close {
            return Ok(());
        }
    }
}

// ---------- MCP ----------

/// The JSON-RPC reply to one message, or None for a notification.
#[cfg(test)]
pub fn handle(msg: &Value, inbox: &Mutex<VecDeque<Call>>) -> Option<Value> {
    handle_authorized(msg, inbox, None)
}

fn handle_authorized(msg: &Value, inbox: &Mutex<VecDeque<Call>>, authorization: Option<(&Mutex<Access>, &str)>) -> Option<Value> {
    if msg["method"] == "notifications/cancelled" {
        if let Some((access, auth)) = authorization {
            let access = access.lock().unwrap();
            if auth == format!("Bearer {}", access.token) {
                for (id, _, flag) in &access.calls {
                    if *id == msg["params"]["requestId"] {
                        if let Some(flag) = flag.upgrade() { flag.store(true, Ordering::Release); }
                    }
                }
            }
        }
        return None;
    }
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "title": "gx browser and terminal", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "gx supplies tools for its visible browser, terminal drawer and Run button. \
                Call gx_search_tools with a short task description to discover relevant tool schemas, \
                then gx_use_tool with the returned name and arguments. Search again when you need another capability. \
                Browser refs belong to the observed element and must be refreshed after navigation or replacement. \
                Browser actions run in order. If the user takes over or a dialog needs an answer, wait for them. \
                To inspect the user's terminal, discover terminal_list and terminal_read. \
                Whenever you create something runnable or change how it starts, discover run_configure \
                and save one target per runnable part, including install/build steps and its local URL. \
                Discover run_app to start it and check it with the browser. \
                When computer use is on, search for desktop tools (e.g. \"desktop snapshot\", \"desktop click\") to see and operate other Mac apps: \
                snapshot an app first, then act on the refs it returns. gx asks the user before you first touch each app.",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let requested = msg["params"]["name"].as_str().unwrap_or_default();
            let supplied = &msg["params"]["arguments"];
            let desktop = authorization.map(|(access, _)| access.lock().unwrap().desktop.clone());
            if requested == "gx_search_tools" {
                let query = supplied["query"].as_str().unwrap_or_default();
                return Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "content": [{"type": "text", "text": discover_with(query, desktop.as_deref()).to_string()}]
                }}));
            }
            let (name, args) = if requested == "gx_use_tool" {
                (supplied["name"].as_str().unwrap_or_default().to_string(), supplied["arguments"].clone())
            } else {
                // Existing integrations can keep invoking the underlying names.
                (requested.to_string(), supplied.clone())
            };
            if desktop::is_desktop_tool(&name) {
                let Some((access, auth)) = authorization else {
                    return Some(tool_error(&id, "Computer use is off. The user can turn it on in gx Settings → Tools."));
                };
                if auth != format!("Bearer {}", access.lock().unwrap().token) {
                    return Some(tool_error(&id, "This conversation has ended."));
                }
                let args = if args.is_null() { json!({}) } else { args };
                return Some(match call_desktop(&name, &args, desktop.as_deref().unwrap(), inbox) {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(e) => tool_error(&id, &e),
                });
            }
            if let Err(error) = validate_args(&name, &args) {
                Err((-32602, error))
            } else {
                let (tx, rx) = mpsc::channel();
                let cancelled = Arc::new(AtomicBool::new(false));
                if let Some((access, auth)) = authorization {
                    let mut access = access.lock().unwrap();
                    let blocked = auth != format!("Bearer {}", access.token)
                        || (name.starts_with("browser_") && (!access.browser_enabled || access.browser_paused));
                    if blocked {
                        return Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                            "content": [{"type": "text", "text": "Browser access is paused, disabled, or this conversation has ended."}],
                            "isError": true
                        }}));
                    }
                    access.calls.retain(|(_, _, flag)| flag.strong_count() > 0);
                    access.calls.push((id.clone(), name.clone(), Arc::downgrade(&cancelled)));
                }
                inbox.lock().unwrap().push_back(Call { tool: name, args, reply: tx, cancelled: cancelled.clone() });
                crate::wake::poke();
                let outcome = rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| {
                    cancelled.store(true, Ordering::Release);
                    Err("gx didn't answer in time".into())
                });
                Ok(match outcome {
                    Ok(text) => match parse_image_reply(&text) {
                        Some((mime, caption, data)) => json!({"content": [
                            {"type": "image", "data": data, "mimeType": mime},
                            {"type": "text", "text": caption},
                        ]}),
                        None => json!({"content": [{"type": "text", "text": text}]}),
                    },
                    Err(text) => json!({"content": [{"type": "text", "text": text}], "isError": true}),
                })
            }
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

fn tool_error(id: &Value, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": true}})
}

/// Longest gx waits for the user to answer "Allow <agent> to use <app>?".
const CONSENT_WAIT: Duration = Duration::from_secs(600);

/// Run a computer-use tool, asking the user first when this conversation
/// hasn't been allowed to touch that app yet. Runs on the HTTP thread; only
/// the question goes to the UI thread.
fn call_desktop(name: &str, args: &Value, desktop: &Desktop, inbox: &Mutex<VecDeque<Call>>) -> Result<Value, String> {
    if let Some(consent) = desktop.consent(name, args)? {
        let (tx, rx) = mpsc::channel();
        inbox.lock().unwrap().push_back(Call {
            tool: DESKTOP_APPROVE.into(),
            args: json!({"key": consent.key, "ask": consent.ask, "tool": name}),
            reply: tx,
            cancelled: Arc::new(AtomicBool::new(false)),
        });
        crate::wake::poke();
        match rx.recv_timeout(CONSENT_WAIT) {
            Ok(Ok(_)) => desktop.grant(&consent.key),
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("The user didn't answer, so gx didn't allow it. Ask them in chat before trying again.".into()),
        }
    }
    Ok(desktop.call(name, args))
}

/// The UI-thread call that asks the user to allow computer use for an app.
/// Its args are {key, ask, tool}; reply Ok to allow, Err(reason) to refuse.
pub const DESKTOP_APPROVE: &str = "desktop_approve";

fn validate_args(name: &str, args: &Value) -> Result<(), String> {
    let tool = catalog().into_iter().find(|tool| tool["name"] == name).ok_or_else(|| format!("Unknown tool: {name}"))?;
    let schema = &tool["inputSchema"];
    let empty = serde_json::Map::new();
    let args = if args.is_null() { &empty } else { args.as_object().ok_or("arguments must be an object")? };
    for key in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !args.contains_key(key) { return Err(format!("{name} requires {key}")); }
    }
    for (key, value) in args {
        let property = &schema["properties"][key];
        let valid = match property["type"].as_str() {
            Some("string") => value.is_string(),
            Some("boolean") => value.is_boolean(),
            Some("integer") => value.is_i64() || value.is_u64(),
            _ => true,
        };
        if !valid { return Err(format!("Invalid {key} for {name}")); }
        if let Some(choices) = property["enum"].as_array() {
            if !choices.contains(value) { return Err(format!("Invalid {key} for {name}")); }
        }
    }
    Ok(())
}

pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "gx_search_tools",
            "description": "Find gx tools for a task. Returns up to three matching tool schemas. Available capabilities include browser navigation, reading, finding controls, clicking, typing, keys, waiting for something to appear, JavaScript, screenshots, the page's console and its network requests, terminal commands and output, the project's Run button, and (when the user turns on computer use) seeing and operating other Mac apps with desktop_* tools.",
            "inputSchema": {"type": "object", "properties": {"query": {"type": "string", "description": "Task or tool name, e.g. browser click, read terminal output, configure run"}}, "required": ["query"]}
        }),
        json!({
            "name": "gx_use_tool",
            "description": "Call a tool discovered with gx_search_tools. Supply its exact name and arguments according to the returned schema.",
            "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}, "arguments": {"type": "object"}}, "required": ["name", "arguments"]}
        }),
    ]
}

#[cfg(test)]
fn discover(query: &str) -> Value {
    discover_with(query, None)
}

/// Desktop words in a query, to say why no desktop tools came back.
fn wants_desktop(query: &str) -> bool {
    ["desktop", "app", "mac", "finder", "window", "screen", "computer", "clipboard"].iter().any(|w| query.contains(w))
}

fn discover_with(query: &str, desktop: Option<&Desktop>) -> Value {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let mut note = None;
    let mut all = catalog();
    match desktop.map(Desktop::catalog) {
        Some(Ok(tools)) => all.extend(tools),
        Some(Err(e)) if wants_desktop(&query) => note = Some(e),
        _ => {}
    }
    let mut matches: Vec<(usize, Value)> = all.into_iter().filter_map(|tool| {
        let name = tool["name"].as_str().unwrap_or_default().to_lowercase();
        let description = tool["description"].as_str().unwrap_or_default().to_lowercase();
        let score = if name == query { 1000 } else {
            words.iter().map(|word| if name.contains(word) { 10 } else if description.contains(word) { 1 } else { 0 }).sum()
        };
        (score > 0).then_some((score, tool))
    }).collect();
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = json!({"tools": matches.into_iter().take(3).map(|(_, tool)| tool).collect::<Vec<_>>()});
    if let Some(n) = note {
        out["note"] = n.into();
    }
    out
}

pub(crate) fn catalog() -> Vec<Value> {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    vec![
        json!({
            "name": "browser_open",
            "description": "Open a URL in the gx browser panel and wait until it can be used (images may still be loading; the answer says so). Accepts full URLs, bare domains (example.com) and localhost addresses.",
            "inputSchema": obj(json!({"url": {"type": "string", "description": "Address to open"}}), &["url"]),
        }),
        json!({
            "name": "browser_read",
            "description": "Get the current page's URL, title and visible text.",
            "inputSchema": obj(json!({"max_chars": {"type": "integer", "description": "Longest text to return (default 20000)"}}), &[]),
        }),
        json!({
            "name": "browser_find",
            "description": "List the page's visible links, buttons, form fields and other clickable things (shadow DOM and same-site frames included), each with a [ref] number for browser_click and browser_type, its role, name and state (checked, expanded, disabled, current value…). Controls inside an open dialog are grouped under it. A ref keeps pointing at the same element while it stays on the page.",
            "inputSchema": obj(
                json!({
                    "query": {"type": "string", "description": "Only elements whose name contains this"},
                    "only_new": {"type": "boolean", "description": "Only elements not listed by an earlier browser_find on this page, e.g. a menu or dialog that just opened"}
                }),
                &[],
            ),
        }),
        json!({
            "name": "browser_click",
            "description": "Click an element by the ref number browser_find gave it, with a real mouse click, then wait briefly for its effect, or for the page it opens. Fails if the element is disabled or covered by something else (say a popup); close that first.",
            "inputSchema": obj(
                json!({
                    "ref": {"type": "integer"},
                    "force": {"type": "boolean", "description": "Click even if something seems to cover it"}
                }),
                &["ref"],
            ),
        }),
        json!({
            "name": "browser_type",
            "description": "Type into a form field or text editor by ref with real key presses, replacing what's there; for a dropdown (<select>), picks the option with this text. Set submit to press Enter afterwards. Says so if the field ends up showing something else (input masks, length limits).",
            "inputSchema": obj(
                json!({"ref": {"type": "integer"}, "text": {"type": "string"}, "submit": {"type": "boolean"}}),
                &["ref", "text"],
            ),
        }),
        json!({
            "name": "browser_press",
            "description": "Press a key as a real key press: Enter, Escape, Tab, Backspace, Delete, ArrowUp/Down/Left/Right, Home, End, PageUp, PageDown, Space or a single character, with optional modifiers like Shift+Tab or Meta+a. With a ref, focuses that element first; otherwise the key goes to whatever has focus. Use it for menus, autocompletes and keyboard shortcuts.",
            "inputSchema": obj(
                json!({
                    "key": {"type": "string", "description": "e.g. Enter, Escape, ArrowDown, Shift+Tab"},
                    "ref": {"type": "integer", "description": "Element to focus first (optional)"}
                }),
                &["key"],
            ),
        }),
        json!({
            "name": "browser_navigate",
            "description": "Go back, go forward or reload the current page.",
            "inputSchema": obj(json!({"action": {"type": "string", "enum": ["back", "forward", "reload"]}}), &["action"]),
        }),
        json!({
            "name": "browser_wait",
            "description": "Wait until text, an element or an address shows up in the browser, or goes away. Clicks, typing and key presses already wait briefly for their effect, so use this for slower results: a save, a search, a redirect. Returns as soon as it happens, so prefer it to reading the page again and again. Give at least one of text, selector and url; with several, all must match.",
            "inputSchema": obj(
                json!({
                    "text": {"type": "string", "description": "Visible text, in any case"},
                    "selector": {"type": "string", "description": "CSS selector of a visible element"},
                    "url": {"type": "string", "description": "Part of the page's address, e.g. /dashboard"},
                    "gone": {"type": "boolean", "description": "Wait until none of them is there instead, e.g. for \"Loading…\" to disappear"},
                    "timeout_secs": {"type": "integer", "description": "How long to wait, 1-45 (default 10)"}
                }),
                &[],
            ),
        }),
        json!({
            "name": "run_configure",
            "description": "Add or update a target on gx's Run button, which runs the project in one click. Call it whenever you create something runnable or change how it starts, once per thing that can be run (e.g. \"Web\" for a Vite server and \"Mac app\" for a desktop app): with one target the button runs it, with several it shows a menu. Give ONE shell command per target, run from the project folder, that gets it running from a fresh checkout, install or build steps included (e.g. `npm install && npm run dev`, `swift run`, `cargo run`). If it serves a web page, give its local URL so gx opens it in the browser panel. Saving a name that exists replaces it; remove=true deletes it. Saved in .gx/run.json.",
            "inputSchema": obj(
                json!({
                    "name": {"type": "string", "description": "Short name shown in the menu, e.g. \"Web\", \"Mac app\", \"API\" (default \"App\")"},
                    "command": {"type": "string", "description": "Shell command that starts it"},
                    "url": {"type": "string", "description": "Local address it serves, e.g. http://localhost:5173 (omit if none)"},
                    "remove": {"type": "boolean", "description": "Delete this target instead"}
                }),
                &["name"],
            ),
        }),
        json!({
            "name": "run_app",
            "description": "Start a Run target exactly as the user's Run button does: it runs in its own terminal tab (restarting if already running), and its URL opens in the browser panel once it answers. With a name, waits a few seconds and returns its output; without one, starts every target.",
            "inputSchema": obj(json!({"name": {"type": "string", "description": "Target to start (default: all)"}}), &[]),
        }),
        json!({
            "name": "terminal_run",
            "description": "Run a shell command in a new tab of gx's terminal drawer, in the project folder, where the user can watch it. Waits for it to finish (up to timeout_secs) and returns the exit code and output. Long-running commands such as dev servers keep running in their tab; check them later with terminal_read.",
            "inputSchema": obj(
                json!({
                    "command": {"type": "string", "description": "Shell command line"},
                    "timeout_secs": {"type": "integer", "description": "How long to wait before returning, 1-55 (default 30)"},
                    "lines": {"type": "integer", "description": "Most output lines to return (default 200)"}
                }),
                &["command"],
            ),
        }),
        json!({
            "name": "terminal_list",
            "description": "List the terminal drawer's tabs: id, title, whether it's the user's shell or an agent command, and whether it's still running.",
            "inputSchema": obj(json!({}), &[]),
        }),
        json!({
            "name": "terminal_read",
            "description": "Read a terminal tab's recent output, scrollback included. Defaults to the tab in front, which is usually the one the user means.",
            "inputSchema": obj(
                json!({
                    "tab": {"type": "integer", "description": "Tab id from terminal_list (default: the tab in front)"},
                    "lines": {"type": "integer", "description": "Most lines to return, from the end (default 200)"}
                }),
                &[],
            ),
        }),
        json!({
            "name": "terminal_write",
            "description": "Type into a running terminal tab, e.g. to answer a prompt. Send \"\\u0003\" with enter=false for Ctrl-C to stop a program.",
            "inputSchema": obj(
                json!({
                    "tab": {"type": "integer", "description": "Tab id (default: the tab in front)"},
                    "text": {"type": "string"},
                    "enter": {"type": "boolean", "description": "Press Return afterwards (default true)"}
                }),
                &["text"],
            ),
        }),
        json!({
            "name": "browser_eval",
            "description": "Run a JavaScript expression in the page and return its result as text (objects as JSON, elements as HTML). Promises are awaited, for up to 20 seconds.",
            "inputSchema": obj(json!({"expression": {"type": "string"}}), &["expression"]),
        }),
        json!({
            "name": "browser_console",
            "description": "Read the page's console: console.log/warn/error output, uncaught errors and rejected promises, and the browser's own warnings (CSP, failed loads, deprecations). Use it to debug the page, especially a local dev server.",
            "inputSchema": obj(
                json!({
                    "level": {"type": "string", "enum": ["all", "warning", "error"], "description": "all (default), warning (warnings and errors) or error"},
                    "only_new": {"type": "boolean", "description": "Only lines since the last browser_console call"},
                    "limit": {"type": "integer", "description": "Most lines to return, newest kept (default 50)"}
                }),
                &[],
            ),
        }),
        json!({
            "name": "browser_network",
            "description": "List the page's network requests (method, URL, status, type, time, size), newest last, each with an #id; or, with id, show one request's response body. Use it to debug API calls and failed loads.",
            "inputSchema": obj(
                json!({
                    "filter": {"type": "string", "description": "Only URLs containing this, e.g. /api/"},
                    "failed_only": {"type": "boolean", "description": "Only failed requests and HTTP errors (status 400+)"},
                    "only_new": {"type": "boolean", "description": "Only requests since the last browser_network call"},
                    "limit": {"type": "integer", "description": "Most requests to list (default 50)"},
                    "id": {"type": "integer", "description": "A request's #id: show its details and response body"},
                    "max_chars": {"type": "integer", "description": "Longest body to return (default 20000)"}
                }),
                &[],
            ),
        }),
        json!({
            "name": "browser_screenshot",
            "description": "See the page as an image: what's visible now, the whole page, or one element by its browser_find ref. Use it to check layout, styling and anything the text doesn't show.",
            "inputSchema": obj(
                json!({
                    "ref": {"type": "integer", "description": "Only this element (scrolled into view)"},
                    "full_page": {"type": "boolean", "description": "The whole page, not just what's visible"}
                }),
                &[],
            ),
        }),
    ]
}

/// Marks a tool answer that is an image rather than text.
const IMAGE_MARK: &str = "\u{1}gx-image\n";

/// A tool answer carrying an image (base64) and a line about it; the MCP
/// reply turns it into image content.
pub fn image_reply(mime: &str, base64: &str, caption: &str) -> String {
    format!("{IMAGE_MARK}{mime}\n{}\n{base64}", caption.replace('\n', " "))
}

/// (mime type, caption, base64 data) for an `image_reply`.
pub fn parse_image_reply(text: &str) -> Option<(&str, &str, &str)> {
    let mut parts = text.strip_prefix(IMAGE_MARK)?.splitn(3, '\n');
    Some((parts.next()?, parts.next()?, parts.next()?))
}

/// The page-side code for the browser tools; see the file's header.
const PAGE_JS: &str = include_str!("browser_tools.js");

/// The script for a read-only tool that runs in the page: read, find, eval.
/// Clicks, typing and key presses go through `page_script` step by step.
pub fn script(tool: &str, args: &Value) -> Option<String> {
    let name = match tool {
        "browser_read" => "read",
        "browser_find" => "find",
        "browser_eval" => "eval",
        _ => return None,
    };
    Some(page_script(name, args))
}

/// Run one of browser_tools.js's tools. Arguments travel as JSON, never
/// spliced into code.
pub fn page_script(name: &str, args: &Value) -> String {
    format!("(function(tool,args){{{PAGE_JS}\nreturn run(tool,args);}})({},{args})", Value::from(name))
}

/// browser_find answers {text, next}: the listing, and the next free ref
/// number, which gx hands back as `base` so refs never repeat across pages.
pub fn find_result(raw: &str) -> (String, Option<u64>) {
    match serde_json::from_str::<Value>(raw) {
        Ok(v) if v.is_object() => (v["text"].as_str().unwrap_or_default().to_string(), v["next"].as_u64()),
        _ => (decode(raw), None),
    }
}

/// wry hands back the script's result JSON-encoded; unwrap a plain string.
pub fn decode(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::String(s)) => s,
        Ok(Value::Null) => String::new(),
        Ok(v) => v.to_string(),
        Err(_) => raw.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_replies_round_trip() {
        let text = image_reply("image/jpeg", "QUJD", "Screenshot\nof the page");
        assert_eq!(parse_image_reply(&text), Some(("image/jpeg", "Screenshot of the page", "QUJD")));
        assert_eq!(parse_image_reply("Clicked [3] button"), None);
    }

    #[test]
    fn protocol() {
        let inbox = Mutex::new(VecDeque::new());
        let init = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}), &inbox).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &inbox).is_none());
        let list = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), &inbox).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 2);
        let bad = handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "nope"}}), &inbox).unwrap();
        assert!(bad["error"].is_object());
    }

    #[test]
    fn discovery_is_bounded_and_invocation_preserves_tool_arguments() {
        assert_eq!(tools().len(), 2);
        assert!(discover("browser")["tools"].as_array().unwrap().len() <= 3);
        for tool in catalog() {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(discover(name)["tools"][0]["name"], name);
        }
        assert!(discover("unrecognized-capability")["tools"].as_array().unwrap().is_empty());
        assert!(validate_args("browser_type", &json!({"ref": 1})).is_err());
        assert!(validate_args("browser_click", &json!({"ref": "wrong"})).is_err());
        let inbox = Arc::new(Mutex::new(VecDeque::<Call>::new()));
        let queue = inbox.clone();
        let worker = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(call) = queue.lock().unwrap().pop_front() {
                    assert_eq!(call.tool, "browser_open");
                    assert_eq!(call.args, json!({"url": "https://example.com"}));
                    call.reply.send(Ok("Loaded".into())).unwrap();
                    return;
                }
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        });
        let answer = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "gx_use_tool", "arguments": {"name": "browser_open", "arguments": {"url": "https://example.com"}}
        }}), &inbox).unwrap();
        worker.join().unwrap();
        assert_eq!(answer["result"]["content"][0]["text"], "Loaded");
    }

    #[test]
    fn access_revocation_cancels_browser_calls_and_rotates_session_credentials() {
        let server = Server::start().unwrap();
        let browser = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));
        {
            let mut access = server.access.lock().unwrap();
            access.calls.push((json!(1), "browser_type".into(), Arc::downgrade(&browser)));
            access.calls.push((json!(2), "terminal_read".into(), Arc::downgrade(&terminal)));
        }
        let token = format!("Bearer {}", server.access.lock().unwrap().token);
        handle_authorized(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}), &server.inbox, Some((&server.access, &token)));
        assert!(browser.load(Ordering::Acquire));
        browser.store(false, Ordering::Release);
        server.pause_browser(true);
        assert!(browser.load(Ordering::Acquire));
        assert!(!terminal.load(Ordering::Acquire));
        let token = format!("Bearer {}", server.access.lock().unwrap().token);
        let blocked = handle_authorized(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "gx_use_tool", "arguments": {"name": "browser_open", "arguments": {"url": "https://example.com"}}
        }}), &server.inbox, Some((&server.access, &token))).unwrap();
        assert_eq!(blocked["result"]["isError"], true);
        assert!(server.take_calls().is_empty());
        server.new_session(true);
        assert!(terminal.load(Ordering::Acquire));
        assert_ne!(token, format!("Bearer {}", server.access.lock().unwrap().token));
        assert!(!server.access.lock().unwrap().browser_paused);
    }

    #[cfg(unix)] // The stand-in is an executable Python script with a Unix shebang.
    #[test]
    fn computer_use_is_searched_and_asks_once_per_app() {
        // A stand-in for `agent-desktop mcp`.
        let dir = std::env::temp_dir().join(format!("gx-fake-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent-desktop");
        std::fs::write(&bin, r#"#!/usr/bin/env python3
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    meth, r = m["method"], {}
    if meth == "tools/list":
        r = {"tools": [{"name": n, "description": d, "inputSchema": {"type": "object"}} for n, d in [
            ("desktop_snapshot", "Snapshot an app's accessibility tree"),
            ("desktop_click", "Click an element by ref"),
            ("desktop_find", "Find elements in an app"),
            ("desktop_batch", "Run many commands")]]}
    elif meth == "tools/call":
        a = m["params"]["arguments"]
        if m["params"]["name"] == "desktop_snapshot":
            env = {"ok": True, "data": {"app": a["app"], "snapshot_id": "s1", "ref_count": 2}}
        elif m["params"]["name"] == "desktop_find":
            env = {"ok": True, "data": {"matches": [{"ref_id": "@f1:e1"}], "snapshot_id": "f1", "total_matches": 1}}
        else:
            env = {"ok": True, "data": {"clicked": a.get("ref_id")}}
        r = {"content": [{"type": "text", "text": json.dumps(env)}], "structuredContent": env, "isError": False}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: only this test reads AGENT_DESKTOP_BIN.
        unsafe { std::env::set_var("AGENT_DESKTOP_BIN", &bin) };

        let server = Server::start().unwrap();
        let token = format!("Bearer {}", server.access.lock().unwrap().token);
        let call = |msg: Value| handle_authorized(&msg, &server.inbox, Some((&server.access, &token))).unwrap();
        let use_tool = |n: u64, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": n, "method": "tools/call", "params": {
            "name": "gx_use_tool", "arguments": {"name": name, "arguments": args}}});

        // Off: nothing offered, and a call is refused.
        let off = call(use_tool(1, "desktop_snapshot", json!({"app": "Finder"})));
        assert_eq!(off["result"]["isError"], true);

        server.desktop().configure(true, false);
        // The agent's tool list is still just the two gx tools.
        assert_eq!(call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))["result"]["tools"].as_array().unwrap().len(), 2);
        let found = call(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "gx_search_tools", "arguments": {"query": "desktop snapshot"}}}));
        let text = found["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("desktop_snapshot"), "{text}");
        assert!(!text.contains("desktop_batch"), "batch could get around consent: {text}");

        // First touch of Finder: gx asks the user (here, a stand-in UI thread).
        let queue = server.inbox.clone();
        let ui = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(c) = queue.lock().unwrap().pop_front() {
                    assert_eq!(c.tool, DESKTOP_APPROVE);
                    assert_eq!(c.args["ask"], "use Finder");
                    c.reply.send(Ok("allowed".into())).unwrap();
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "no consent request");
                thread::sleep(Duration::from_millis(5));
            }
        });
        let snap = call(use_tool(4, "desktop_snapshot", json!({"app": "Finder"})));
        ui.join().unwrap();
        assert_eq!(snap["result"]["isError"], false);
        assert!(snap["result"].get("structuredContent").is_none());

        // A ref from that snapshot is Finder's, already allowed: no second question.
        let click = call(use_tool(5, "desktop_click", json!({"ref_id": "@s1:e2"})));
        assert!(click["result"]["content"][0]["text"].as_str().unwrap().contains("@s1:e2"));
        assert!(server.take_calls().is_empty());

        // `find` names no app in its result: its refs belong to the app it searched.
        call(use_tool(51, "desktop_find", json!({"app": "Finder", "role": "button"})));
        let click = call(use_tool(52, "desktop_click", json!({"ref_id": "@f1:e1"})));
        assert_eq!(click["result"]["isError"], false, "{click}");
        assert!(server.take_calls().is_empty());

        // Hidden tools are refused even by name.
        assert_eq!(call(use_tool(6, "desktop_batch", json!({})))["result"]["isError"], true);

        // A new conversation asks again; a refusal comes back to the agent.
        server.new_session(true);
        let token2 = format!("Bearer {}", server.access.lock().unwrap().token);
        let queue = server.inbox.clone();
        let ui = thread::spawn(move || loop {
            if let Some(c) = queue.lock().unwrap().pop_front() {
                c.reply.send(Err("The user didn't allow this.".into())).unwrap();
                return;
            }
            thread::sleep(Duration::from_millis(5));
        });
        let denied = handle_authorized(&use_tool(7, "desktop_snapshot", json!({"app": "Finder"})), &server.inbox, Some((&server.access, &token2))).unwrap();
        ui.join().unwrap();
        assert_eq!(denied["result"]["isError"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_take_args_as_json() {
        let s = page_script("type", &json!({"ref": 2, "text": "a'); alert(1); ('"}));
        assert!(s.ends_with(r#"("type",{"ref":2,"text":"a'); alert(1); ('"})"#));
        assert_eq!(find_result(r#"{"text":"[7] button \"Go\"","next":8}"#), ("[7] button \"Go\"".to_string(), Some(8)));
        assert_eq!(find_result("\"Error: x\""), ("Error: x".to_string(), None));
        assert_eq!(decode("\"hi\""), "hi");
        assert_eq!(decode("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn http_round_trip_needs_the_token() {
        let server = Server::start().unwrap();
        let send = |auth: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
            write!(s, "POST /mcp HTTP/1.1\r\nHost: x\r\nAuthorization: {auth}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        assert!(send("Bearer wrong").starts_with("HTTP/1.1 401"));
        let ok = send(&format!("Bearer {}", server.access.lock().unwrap().token));
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("gx_search_tools"));
        assert!(!ok.contains("Mcp-Session-Id:"));
        let old_token = format!("Bearer {}", server.access.lock().unwrap().token);
        server.new_session(true);
        assert!(send(&old_token).starts_with("HTTP/1.1 401"));
    }
}
