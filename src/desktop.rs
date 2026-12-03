//! Computer use: lets the agent see and operate other apps on this Mac
//! through agent-desktop (github.com/vercel-labs/agent-desktop), which reads
//! apps through the OS accessibility tree.
//!
//! gx runs `agent-desktop mcp` itself rather than handing it to the agent,
//! for two reasons:
//!
//! - **Context.** agent-desktop has ~60 tools. The agent never sees them in
//!   its tool list; they sit in gx's searchable catalog behind
//!   `gx_search_tools` / `gx_use_tool`, so a search returns only the few it
//!   needs, when it needs them.
//! - **Consent.** Every call passes through here first. The first time a
//!   conversation touches an app, the user is asked to allow it; the whole
//!   screen and the clipboard are separate grants. Tools that could get
//!   around this (`batch`, sandboxes, sessions, notifications) aren't offered.
//!
//! It's off until turned on in Settings → Tools, starts on first use, and
//! uses the real mouse and keyboard only with a second opt-in (`--headed`).

use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

const PREFIX: &str = "desktop_";
/// Longest gx waits for one agent-desktop call.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// What a tool needs the user's OK for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scope {
    /// Lists apps, windows or displays: names only.
    Meta,
    /// Reads or acts on one app, named by `app` or by the snapshot a ref came from.
    App,
    /// Moves the real pointer or acts wherever it is: no app to scope it to.
    Screen,
    Clipboard,
}

/// The agent-desktop commands gx offers, by name after `desktop_` (a name
/// also covers its subcommands, `desktop_get_…`). Anything else isn't offered.
const OFFERED: &[(&str, Scope)] = &[
    ("list_apps", Scope::Meta),
    ("list_windows", Scope::Meta),
    ("list_displays", Scope::Meta),
    ("snapshot", Scope::App),
    ("find", Scope::App),
    ("get", Scope::App),
    ("is", Scope::App),
    ("screenshot", Scope::App),
    ("wait", Scope::App),
    ("click", Scope::App),
    ("double_click", Scope::App),
    ("triple_click", Scope::App),
    ("right_click", Scope::App),
    ("type", Scope::App),
    ("set_value", Scope::App),
    ("clear", Scope::App),
    ("focus", Scope::App),
    ("select", Scope::App),
    ("toggle", Scope::App),
    ("check", Scope::App),
    ("uncheck", Scope::App),
    ("expand", Scope::App),
    ("collapse", Scope::App),
    ("scroll", Scope::App),
    ("scroll_to", Scope::App),
    ("press", Scope::App),
    ("hover", Scope::App),
    ("drag", Scope::App),
    ("launch", Scope::App),
    ("close_app", Scope::App),
    ("focus_window", Scope::App),
    ("mouse_move", Scope::Screen),
    ("mouse_click", Scope::Screen),
    ("mouse_wheel", Scope::Screen),
    ("clipboard_get", Scope::Clipboard),
    ("clipboard_set", Scope::Clipboard),
];

/// The grant that covers every app (and the whole screen).
const SCREEN: &str = "screen";
const CLIPBOARD: &str = "clipboard";

fn scope_of(tool: &str) -> Option<Scope> {
    let rest = tool.strip_prefix(PREFIX)?;
    OFFERED
        .iter()
        .find(|(name, _)| rest == *name || rest.strip_prefix(name).is_some_and(|r| r.starts_with('_')))
        .map(|(_, s)| *s)
}

pub fn is_desktop_tool(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// The user's OK that a call needs first: a grant key and how to ask for it.
#[derive(Debug, PartialEq)]
pub struct Consent {
    pub key: String,
    /// Finishes "<agent> wants to …", e.g. "use Finder".
    pub ask: String,
}

#[derive(Default)]
struct State {
    enabled: bool,
    headed: bool,
    client: Option<Client>,
    /// Offered tools, as agent-desktop describes them. Loaded on first use.
    tools: Option<Vec<Value>>,
    /// Snapshot id → the app it was taken of, so refs map back to their app.
    snapshots: HashMap<String, String>,
    /// Grants for this conversation: lowercased app names, SCREEN, CLIPBOARD.
    grants: HashSet<String>,
}

pub struct Desktop {
    state: Mutex<State>,
}

impl Default for Desktop {
    fn default() -> Self {
        Desktop { state: Mutex::new(State::default()) }
    }
}

impl Desktop {
    /// Turn computer use on or off, and whether it may use the real mouse
    /// and keyboard. A change restarts agent-desktop.
    pub fn configure(&self, enabled: bool, headed: bool) {
        let mut s = self.state.lock().unwrap();
        if s.enabled != enabled || s.headed != headed {
            s.client = None;
            s.tools = None;
        }
        s.enabled = enabled;
        s.headed = headed;
        if !enabled {
            s.grants.clear();
            s.snapshots.clear();
        }
    }

    /// A new conversation starts with no grants.
    pub fn new_session(&self) {
        let mut s = self.state.lock().unwrap();
        s.grants.clear();
        s.snapshots.clear();
    }

    pub fn grant(&self, key: &str) {
        self.state.lock().unwrap().grants.insert(key.to_string());
    }

    /// The offered tools (starting agent-desktop if needed), or why there are none.
    pub fn catalog(&self) -> Result<Vec<Value>, String> {
        let mut s = self.state.lock().unwrap();
        if !s.enabled {
            return Err("Computer use is off. The user can turn it on in Vibe Settings → Tools.".into());
        }
        if let Some(tools) = &s.tools {
            return Ok(tools.clone());
        }
        let headed = s.headed;
        let client = s.client_mut(headed)?;
        let listed = client.request("tools/list", json!({}))?;
        let tools: Vec<Value> = listed["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["name"].as_str().and_then(scope_of).is_some())
            .map(|t| json!({"name": t["name"], "description": t["description"], "inputSchema": t["inputSchema"]}))
            .collect();
        s.tools = Some(tools.clone());
        Ok(tools)
    }

    /// What `tool` needs before it can run: Ok(None) to go ahead, Ok(Some)
    /// to ask the user first, Err if it can't run at all.
    pub fn consent(&self, tool: &str, args: &Value) -> Result<Option<Consent>, String> {
        let s = self.state.lock().unwrap();
        if !s.enabled {
            return Err("Computer use is off. The user can turn it on in Vibe Settings → Tools.".into());
        }
        let scope = scope_of(tool).ok_or_else(|| format!("{tool} isn't available. Find tools with gx_search_tools."))?;
        let screen = Consent { key: SCREEN.into(), ask: "see and control your whole screen".into() };
        let needed = match scope {
            Scope::Meta => return Ok(None),
            Scope::Clipboard => Consent { key: CLIPBOARD.into(), ask: "read and change your clipboard".into() },
            Scope::Screen => screen,
            Scope::App => {
                let mut apps = Vec::new();
                for r in refs(args) {
                    let id = snapshot_id(&r).ok_or_else(|| format!("{r} isn't a ref from desktop_snapshot (@<snapshot>:eN)"))?;
                    let app = s.snapshots.get(id).ok_or_else(|| {
                        format!("Vibe doesn't know the snapshot {r} came from. Take a new desktop_snapshot with app set, then use its refs.")
                    })?;
                    if app == WHOLE_SCREEN {
                        let granted = s.grants.contains(SCREEN);
                        return Ok((!granted).then_some(screen));
                    }
                    apps.push(app.clone());
                }
                if let Some(app) = args["app"].as_str().map(str::trim).filter(|a| !a.is_empty()) {
                    apps.push(app.to_string());
                }
                apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                match apps.as_slice() {
                    [] => screen,
                    [app] => Consent { key: app.to_lowercase(), ask: format!("use {app}") },
                    _ => return Err("Act on one app per call.".into()),
                }
            }
        };
        let granted = s.grants.contains(&needed.key) || (needed.key != CLIPBOARD && s.grants.contains(SCREEN));
        Ok((!granted).then_some(needed))
    }

    /// Run an offered tool. Returns agent-desktop's MCP result (text, and
    /// images for screenshots).
    pub fn call(&self, tool: &str, args: &Value) -> Value {
        let mut s = self.state.lock().unwrap();
        let headed = s.headed;
        let result = s.client_mut(headed).and_then(|c| c.request("tools/call", json!({"name": tool, "arguments": args})));
        match result {
            Ok(mut r) => {
                // `find` makes a snapshot too but doesn't name its app: take
                // the one asked for, or the whole screen when none was.
                if let Some((id, app)) = snapshot_of(&r) {
                    let app = app
                        .or_else(|| args["app"].as_str().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string))
                        .unwrap_or_else(|| WHOLE_SCREEN.to_string());
                    s.snapshots.insert(id, app);
                }
                // The same envelope as the text block: drop the copy.
                if let Some(o) = r.as_object_mut() {
                    o.remove("structuredContent");
                }
                r
            }
            Err(e) => {
                // A stuck or dead agent-desktop gets a fresh start next call.
                s.client = None;
                json!({"content": [{"type": "text", "text": e}], "isError": true})
            }
        }
    }
}

impl State {
    fn client_mut(&mut self, headed: bool) -> Result<&mut Client, String> {
        if self.client.is_none() {
            self.client = Some(Client::start(headed)?);
        }
        Ok(self.client.as_mut().unwrap())
    }
}

/// Every `@snapshot:eN` ref in the arguments.
fn refs(args: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut walk = vec![args];
    while let Some(v) = walk.pop() {
        match v {
            Value::String(s) if s.starts_with('@') && s.contains(':') => out.push(s.clone()),
            Value::Array(a) => walk.extend(a),
            Value::Object(o) => walk.extend(o.values()),
            _ => {}
        }
    }
    out
}

fn snapshot_id(r: &str) -> Option<&str> {
    r.strip_prefix('@')?.split_once(':').map(|(id, _)| id).filter(|id| !id.is_empty())
}

/// Stands in for the app of a snapshot taken without one.
const WHOLE_SCREEN: &str = "\u{0}screen";

/// The snapshot id a result made, and its app when the result names one
/// (`snapshot` does, `find` doesn't).
fn snapshot_of(result: &Value) -> Option<(String, Option<String>)> {
    let envelope = match result.get("structuredContent") {
        Some(v) if !v.is_null() => v.clone(),
        _ => serde_json::from_str(result["content"][0]["text"].as_str()?).ok()?,
    };
    [&envelope, &envelope["data"], &envelope["result"]]
        .into_iter()
        .find_map(|v| Some((v["snapshot_id"].as_str()?.to_string(), v["app"].as_str().map(str::to_string))))
}

/// Where agent-desktop is installed, if it is.
pub fn find_bin() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AGENT_DESKTOP_BIN") {
        return Some(PathBuf::from(p));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let extra = ["/opt/homebrew/bin", "/usr/local/bin"]
        .map(PathBuf::from)
        .into_iter()
        .chain(home.iter().flat_map(|h| [h.join(".local/bin"), h.join(".npm-global/bin"), h.join(".bun/bin")]));
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(extra)
        .map(|d| d.join("agent-desktop"))
        .find(|p| p.is_file())
}

pub const INSTALL_HINT: &str = "brew install agent-desktop, or npm i -g agent-desktop";

/// A minimal MCP client for `agent-desktop mcp` over stdio.
struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl Client {
    fn start(headed: bool) -> Result<Client, String> {
        let bin = find_bin().ok_or_else(|| format!("agent-desktop isn't installed. Install it with: {INSTALL_HINT}"))?;
        let mut cmd = Command::new(bin);
        cmd.arg("mcp");
        if headed {
            cmd.arg("--headed");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Couldn't start agent-desktop: {e}"))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut c = Client { child, stdin, lines, next_id: 1 };
        c.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "Vibe", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(c)
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("agent-desktop stopped: {e}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let deadline = std::time::Instant::now() + CALL_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(l) => l,
                Err(mpsc::RecvTimeoutError::Timeout) => return Err("agent-desktop didn't answer in time".into()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("agent-desktop stopped".into()),
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if msg["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(e) = msg.get("error") {
                return Err(e["message"].as_str().unwrap_or("agent-desktop returned an error").to_string());
            }
            return Ok(msg["result"].clone());
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Desktop {
        let d = Desktop::default();
        d.state.lock().unwrap().enabled = true;
        d
    }

    #[test]
    fn only_offered_tools() {
        assert_eq!(scope_of("desktop_snapshot"), Some(Scope::App));
        assert_eq!(scope_of("desktop_get_text"), Some(Scope::App));
        assert_eq!(scope_of("desktop_list_apps"), Some(Scope::Meta));
        assert_eq!(scope_of("desktop_mouse_click"), Some(Scope::Screen));
        // Could get around consent, or aren't needed.
        for t in ["desktop_batch", "desktop_sandbox_exec", "desktop_session_start", "desktop_dismiss_notification", "desktop_key_down", "desktop_status"] {
            assert_eq!(scope_of(t), None, "{t}");
        }
        assert_eq!(scope_of("desktop_isx"), None);
        assert_eq!(scope_of("browser_open"), None);
    }

    #[test]
    fn consent_per_app_screen_and_clipboard() {
        let d = on();
        assert_eq!(d.consent("desktop_list_apps", &json!({})), Ok(None));
        let c = d.consent("desktop_snapshot", &json!({"app": "Finder"})).unwrap().unwrap();
        assert_eq!(c, Consent { key: "finder".into(), ask: "use Finder".into() });
        d.grant(&c.key);
        assert_eq!(d.consent("desktop_snapshot", &json!({"app": "finder"})), Ok(None));
        // Another app needs its own OK.
        assert!(d.consent("desktop_launch", &json!({"app": "Mail"})).unwrap().is_some());
        // No app: the whole screen.
        assert_eq!(d.consent("desktop_screenshot", &json!({})).unwrap().unwrap().key, SCREEN);
        assert_eq!(d.consent("desktop_mouse_click", &json!({"xy": "1,2"})).unwrap().unwrap().key, SCREEN);
        // Screen covers every app, but not the clipboard.
        d.grant(SCREEN);
        assert_eq!(d.consent("desktop_launch", &json!({"app": "Mail"})), Ok(None));
        assert_eq!(d.consent("desktop_clipboard_get", &json!({})).unwrap().unwrap().key, CLIPBOARD);
        // Hidden tools are refused outright.
        assert!(d.consent("desktop_batch", &json!({})).is_err());
    }

    #[test]
    fn refs_map_to_their_snapshot_app() {
        let d = on();
        // Unknown snapshot: refused, so a ref can't reach an app nobody allowed.
        assert!(d.consent("desktop_click", &json!({"ref_id": "@s1:e3"})).is_err());
        let result = json!({"content": [{"type": "text", "text": r#"{"ok":true,"data":{"app":"Finder","snapshot_id":"s1","ref_count":3}}"#}]});
        assert_eq!(snapshot_of(&result), Some(("s1".into(), Some("Finder".into()))));
        // `find`'s real output: a snapshot id, no app.
        let found = json!({"content": [{"type": "text", "text": r#"{"ok":true,"data":{"matches":[{"ref_id":"@s9:e1"}],"snapshot_id":"s9","total_matches":1}}"#}]});
        assert_eq!(snapshot_of(&found), Some(("s9".into(), None)));
        // Its refs then need the whole screen when no app was asked for.
        d.state.lock().unwrap().snapshots.insert("s9".into(), WHOLE_SCREEN.into());
        assert_eq!(d.consent("desktop_click", &json!({"ref_id": "@s9:e1"})).unwrap().unwrap().key, SCREEN);
        d.state.lock().unwrap().snapshots.insert("s1".into(), "Finder".into());
        assert_eq!(d.consent("desktop_click", &json!({"ref_id": "@s1:e3"})).unwrap().unwrap().key, "finder");
        d.grant("finder");
        assert_eq!(d.consent("desktop_click", &json!({"ref_id": "@s1:e3"})), Ok(None));
        d.state.lock().unwrap().snapshots.insert("s2".into(), "Mail".into());
        assert!(d.consent("desktop_drag", &json!({"from": "@s1:e3", "to": "@s2:e1"})).is_err());
        // New conversation: grants and snapshots are gone.
        d.new_session();
        assert!(d.consent("desktop_click", &json!({"ref_id": "@s1:e3"})).is_err());
    }

    /// Drives the real agent-desktop: opens Calculator, reads it, presses
    /// a button and closes it. Run with `cargo test real_agent_desktop -- --ignored`.
    #[test]
    #[ignore = "requires agent-desktop and an interactive desktop with Calculator"]
    fn real_agent_desktop() {
        let d = on();
        let tools = d.catalog().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"desktop_snapshot") && names.contains(&"desktop_click"));
        assert!(!names.contains(&"desktop_batch") && !names.iter().any(|n| n.starts_with("desktop_sandbox")));
        eprintln!("offered {} of agent-desktop's tools", names.len());
        d.grant("calculator");
        let launched = d.call("desktop_launch", &json!({"app": "Calculator"}));
        assert_eq!(launched["isError"], false, "{launched}");
        let snap = d.call("desktop_snapshot", &json!({"app": "Calculator", "compact": true}));
        assert_eq!(snap["isError"], false, "{snap}");
        let found = d.call("desktop_find", &json!({"app": "Calculator", "role": "button", "name": "All Clear", "first": true}));
        assert_eq!(found["isError"], false, "{found}");
        let text = found["content"][0]["text"].as_str().unwrap();
        let r = text.split('"').find(|p| p.starts_with('@') && p.contains(':')).expect("a ref").to_string();
        // A ref from find belongs to Calculator: allowed, no question.
        assert_eq!(d.consent("desktop_click", &json!({"ref_id": r})), Ok(None));
        let clicked = d.call("desktop_click", &json!({"ref_id": r}));
        assert_eq!(clicked["isError"], false, "{clicked}");
        // Another app still needs asking.
        assert!(d.consent("desktop_snapshot", &json!({"app": "Finder"})).unwrap().is_some());
        let _ = d.call("desktop_close_app", &json!({"app": "Calculator"}));
    }

    #[test]
    fn off_means_off() {
        let d = Desktop::default();
        assert!(d.consent("desktop_list_apps", &json!({})).is_err());
        assert!(d.catalog().is_err());
    }
}
