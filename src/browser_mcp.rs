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
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

pub const NAME: &str = "gx-browser";

/// One tool call waiting for the UI thread.
pub struct Call {
    pub tool: String,
    pub args: Value,
    pub reply: mpsc::Sender<Result<String, String>>,
}

pub struct Server {
    pub port: u16,
    pub token: String,
    pub inbox: Arc<Mutex<VecDeque<Call>>>,
}

impl Server {
    pub fn start() -> std::io::Result<Server> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let token = random_token();
        let inbox: Arc<Mutex<VecDeque<Call>>> = Arc::default();
        let (t, q) = (token.clone(), inbox.clone());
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
        Ok(Server { port, token, inbox })
    }

    /// The server as ACP's `mcpServers` entry.
    pub fn to_acp(&self) -> Value {
        json!({
            "type": "http",
            "name": NAME,
            "url": format!("http://127.0.0.1:{}/mcp", self.port),
            "headers": [{"name": "Authorization", "value": format!("Bearer {}", self.token)}],
        })
    }

    pub fn take_calls(&self) -> Vec<Call> {
        self.inbox.lock().unwrap().drain(..).collect()
    }
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        bytes[..16].copy_from_slice(&t.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------- HTTP ----------

fn serve(stream: TcpStream, token: &str, inbox: &Mutex<VecDeque<Call>>) -> std::io::Result<()> {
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
                    "connection" => close = v.trim().eq_ignore_ascii_case("close"),
                    _ => {}
                }
            }
        }
        let mut body = vec![0u8; length.min(8 << 20)];
        reader.read_exact(&mut body)?;

        let (status, payload) = if path.split('?').next() != Some("/mcp") {
            (404, String::new())
        } else if auth != format!("Bearer {token}") {
            (401, String::new())
        } else if method == "POST" {
            match serde_json::from_slice::<Value>(&body) {
                Ok(msg) => match handle(&msg, inbox) {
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
            _ => "Method Not Allowed",
        };
        let mut head = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n", payload.len());
        if status == 200 && !payload.is_empty() {
            head.push_str("Content-Type: application/json\r\nMcp-Session-Id: gx\r\n");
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
pub fn handle(msg: &Value, inbox: &Mutex<VecDeque<Call>>) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "title": "gx browser and terminal", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "These tools drive the browser panel in gx, which the user can see. \
                Use browser_open to load a page, browser_read to get its text, browser_find to list \
                links, buttons and fields with [ref] numbers, then browser_click and browser_type \
                with those refs. A ref stays valid while its element is on the page, so you don't \
                need browser_find before every action; after navigating, call it again. After a click \
                opens a menu or dialog, browser_find with only_new=true lists just what appeared. \
                Clicks and typing are real input; use browser_press for keys like Escape, Tab or \
                ArrowDown (menus, autocompletes). \
                The terminal_* tools use the terminal drawer under the conversation, which the user \
                also types in. Use terminal_run for commands the user should see (builds, tests, dev \
                servers): each runs in its own tab and its output comes back. When the user asks about \
                something in their terminal (\"why did the build fail?\"), call terminal_list and \
                terminal_read to see it rather than asking them to paste it. \
                gx has a one-click Run button. Whatever you make must be runnable by the user in one \
                click: whenever you create something runnable, or change how it starts, call \
                run_configure for it with a short name, the single command that starts it (including \
                any install or build step, e.g. `npm install && npm run dev`) and the local URL it \
                serves, if any. A project with several runnable parts (say a web app and a Mac app) \
                gets one target each, and the button shows them as a menu. Use run_app to start one \
                the way the user would, then check it with the browser and terminal tools.",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or_default().to_string();
            let args = msg["params"]["arguments"].clone();
            if !tools().iter().any(|t| t["name"] == name.as_str()) {
                Err((-32602, format!("Unknown tool: {name}")))
            } else {
                let (tx, rx) = mpsc::channel();
                inbox.lock().unwrap().push_back(Call { tool: name, args, reply: tx });
                let outcome = rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| Err("gx didn't answer in time".into()));
                Ok(match outcome {
                    Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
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

pub fn tools() -> Vec<Value> {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    vec![
        json!({
            "name": "browser_open",
            "description": "Open a URL in the gx browser panel and wait for it to load. Accepts full URLs, bare domains (example.com) and localhost addresses.",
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
            "description": "Click an element by the ref number browser_find gave it, with a real mouse click, then wait for any page load it starts. Fails if the element is disabled or covered by something else (say a popup); close that first.",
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
            "description": "Run a JavaScript expression in the page and return its result as text (objects as JSON). Promises are not awaited.",
            "inputSchema": obj(json!({"expression": {"type": "string"}}), &["expression"]),
        }),
    ]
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
    fn protocol() {
        let inbox = Mutex::new(VecDeque::new());
        let init = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}), &inbox).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &inbox).is_none());
        let list = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), &inbox).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 14);
        let bad = handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "nope"}}), &inbox).unwrap();
        assert!(bad["error"].is_object());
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
        let ok = send(&format!("Bearer {}", server.token));
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("browser_open"));
    }
}
