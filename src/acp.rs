//! Minimal Agent Client Protocol client for `fx acp`:
//! newline-delimited JSON-RPC 2.0 over the child's stdin and stdout.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

use serde_json::{json, Value};

pub enum Incoming {
    /// A JSON-RPC message from fx (response, notification or request).
    Message(Value),
    /// fx exited or its stdout closed.
    Closed(String),
}

pub struct Acp {
    child: Child,
    stdin: ChildStdin,
    next_id: u64,
    inbox: Arc<Mutex<VecDeque<Incoming>>>,
}

impl Acp {
    pub fn spawn(program: &Path, args: &[String], cwd: &Path) -> std::io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let sink = inbox.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    sink.lock().unwrap().push_back(Incoming::Message(v));
                }
            }
            sink.lock().unwrap().push_back(Incoming::Closed("The agent stopped".into()));
        });
        Ok(Self { child, stdin, next_id: 1, inbox })
    }

    pub fn drain(&self) -> Vec<Incoming> {
        self.inbox.lock().unwrap().drain(..).collect()
    }

    fn send(&mut self, msg: Value) {
        let mut line = msg.to_string();
        line.push('\n');
        let _ = self.stdin.write_all(line.as_bytes());
        let _ = self.stdin.flush();
    }

    pub fn request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn respond(&mut self, id: Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn respond_error(&mut self, id: Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// A coding agent gx can drive over ACP.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Agent {
    Fx,
    OpenCode,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Fx, Agent::OpenCode];

    pub fn id(self) -> &'static str {
        match self {
            Agent::Fx => "fx",
            Agent::OpenCode => "opencode",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Agent::Fx => "fx",
            Agent::OpenCode => "OpenCode",
        }
    }

    pub fn from_id(id: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|a| a.id() == id.trim())
    }

    pub fn install_hint(self) -> &'static str {
        match self {
            Agent::Fx => "Install it with: curl -fsSL https://fx.sh/setup.sh | bash",
            Agent::OpenCode => "Install it from opencode.ai",
        }
    }

    /// Where the agent's binary lives: an env override, its installer's
    /// default folder, then PATH (a Dock-launched app has a minimal PATH).
    pub fn find(self) -> Option<PathBuf> {
        let (env, home_rel, bin) = match self {
            Agent::Fx => ("FX_BIN", ".local/bin/fx", "fx"),
            Agent::OpenCode => ("OPENCODE_BIN", ".opencode/bin/opencode", "opencode"),
        };
        if let Ok(p) = std::env::var(env) {
            return Some(PathBuf::from(p));
        }
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home).join(home_rel);
            if p.exists() {
                return Some(p);
            }
        }
        let extra = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
        std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .chain(extra)
            .map(|d| d.join(bin))
            .find(|p| p.exists())
    }

    pub fn args(self) -> Vec<String> {
        match self {
            Agent::Fx => {
                let log = std::env::temp_dir().join("gx-fx-acp.log");
                vec!["acp".into(), "--log-file".into(), log.to_string_lossy().into_owned()]
            }
            Agent::OpenCode => vec!["acp".into()],
        }
    }
}
