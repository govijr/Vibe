//! Minimal Agent Client Protocol client: newline-delimited JSON-RPC 2.0 over
//! the agent's stdin and stdout, plus the registry of agents gx can drive.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::SystemTime,
};

use serde_json::{json, Value};

/// How many of the agent's last stderr lines to keep for error messages.
const STDERR_LINES: usize = 40;

pub enum Incoming {
    /// A JSON-RPC message from the agent (response, notification or request).
    Message(Value),
    /// The agent exited or its stdout closed.
    Closed(String),
}

pub struct Acp {
    child: Child,
    process_tree: crate::platform::ProcessTree,
    stdin: ChildStdin,
    next_id: u64,
    inbox: Arc<Mutex<VecDeque<Incoming>>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl Acp {
    pub fn spawn(program: &Path, args: &[String], env: &[(String, String)], cwd: &Path) -> std::io::Result<Self> {
        let mut cmd = crate::platform::background_command(program);
        cmd.args(args).envs(env.iter().map(|(k, v)| (k, v))).current_dir(cwd);
        Self::spawn_command(cmd)
    }

    pub fn spawn_remote(host: &crate::remote::Host, agent: &Agent, cwd: &Path) -> Result<Self, String> {
        let mut cmd = crate::platform::background_command(crate::remote::ssh_program()?);
        let command = crate::remote::in_folder(cwd, &agent.remote_command(&[]));
        cmd.args(host.command_args(command));
        Self::spawn_command(cmd).map_err(|e| e.to_string())
    }

    fn spawn_command(mut cmd: std::process::Command) -> std::io::Result<Self> {
        // Its own process group, so stopping it also stops what it started
        // (npx runs the adapter as a child, which runs the agent's CLI).
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let process_tree = match crate::platform::ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => { let _ = child.kill(); let _ = child.wait(); return Err(error); }
        };
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr_pipe = child.stderr.take().expect("piped stderr");
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let stderr = Arc::new(Mutex::new(VecDeque::new()));

        // Keep the tail of stderr: that's where adapters explain why they
        // failed to start (not logged in, Node missing, bad flag…).
        let tail = stderr.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines() {
                let Ok(line) = line else { break };
                let mut t = tail.lock().unwrap();
                if t.len() == STDERR_LINES {
                    t.pop_front();
                }
                t.push_back(line);
            }
        });

        let sink = inbox.clone();
        let tail = stderr.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    sink.lock().unwrap().push_back(Incoming::Message(v));
                    crate::wake::poke();
                }
            }
            // Give the stderr reader a moment to catch the last words.
            thread::sleep(std::time::Duration::from_millis(100));
            let why = match last_lines(&tail, 6) {
                Some(t) => format!("The agent stopped:\n{t}"),
                None => "The agent stopped".into(),
            };
            sink.lock().unwrap().push_back(Incoming::Closed(why));
            crate::wake::poke();
        });
        Ok(Self { child, process_tree, stdin, next_id: 1, inbox, stderr })
    }

    pub fn drain(&self) -> Vec<Incoming> {
        self.inbox.lock().unwrap().drain(..).collect()
    }

    /// The agent's last few stderr lines, if it wrote any.
    pub fn stderr_tail(&self, n: usize) -> Option<String> {
        last_lines(&self.stderr, n)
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
        self.process_tree.terminate(&mut self.child);
    }
}

fn last_lines(buf: &Mutex<VecDeque<String>>, n: usize) -> Option<String> {
    let b = buf.lock().unwrap();
    let lines: Vec<&str> = b.iter().map(|s| s.trim_end()).filter(|s| !s.is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    Some(lines[lines.len().saturating_sub(n)..].join("\n"))
}

/// JSON-RPC error code ACP agents use when the user has to log in first.
pub const AUTH_REQUIRED: i64 = -32000;

/// A way to log in that the agent offered in its `initialize` reply.
#[derive(Clone, Debug, PartialEq)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    pub description: String,
    /// For `"type": "terminal"` methods: the arguments to run the agent's own
    /// command with, in a terminal, to log in. Other methods go through
    /// `authenticate`.
    pub terminal_args: Option<Vec<String>>,
}

impl AuthMethod {
    pub fn parse_all(init_result: &Value) -> Vec<AuthMethod> {
        init_result["authMethods"]
            .as_array()
            .into_iter()
            .flatten()
            // Gateway logins are only offered to clients that ask for them
            // (`auth._meta.gateway`); gx doesn't, so leave out any that slip through.
            .filter(|m| m["_meta"].get("gateway").is_none())
            .filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                let terminal_args = (m["type"].as_str() == Some("terminal")).then(|| {
                    m["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
                });
                Some(AuthMethod {
                    name: m["name"].as_str().unwrap_or(&id).to_string(),
                    description: m["description"].as_str().unwrap_or_default().to_string(),
                    id,
                    terminal_args,
                })
            })
            .collect()
    }
}

/// One way to start an agent: a program (a bare name looked up on PATH, or a
/// path, `~/` allowed) and its arguments.
#[derive(Clone, Debug, PartialEq)]
struct Launch {
    bin: String,
    args: Vec<String>,
}

impl Launch {
    fn new(bin: &str, args: &[&str]) -> Self {
        Launch { bin: bin.into(), args: args.iter().map(|s| s.to_string()).collect() }
    }

    fn resolve(&self) -> Option<PathBuf> {
        crate::platform::executable(expand_home(&self.bin))
    }
}

/// A coding agent gx can drive over ACP: one of the built-ins, or one you
/// add in `~/.gx/agents.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    id: String,
    label: String,
    /// Tried in order; the first whose program exists is used.
    launches: Vec<Launch>,
    /// An environment variable that, when set, names the program to run.
    bin_env: Option<String>,
    env: Vec<(String, String)>,
    install_hint: String,
    /// Message text starting with one of these is housekeeping, shown as a
    /// quiet hint rather than part of the reply.
    notices: Vec<String>,
    /// Messages the agent sends as it starts, before anything is asked
    /// (config warnings): left out of the conversation.
    startup_noise: Vec<String>,
    /// An environment variable the adapter reads to find the agent's own
    /// CLI, and that CLI's name: when you have it installed, gx points the
    /// adapter at it, so it uses your login and version rather than the copy
    /// npx downloads.
    cli: Option<(String, String)>,
}

impl Agent {
    fn builtins() -> Vec<Agent> {
        let fx_log = std::env::temp_dir().join("gx-fx-acp.log").to_string_lossy().into_owned();
        let fx_args = ["acp", "--log-file", fx_log.as_str()];
        vec![
            Agent {
                id: "fx".into(),
                label: "fx".into(),
                launches: vec![Launch::new("~/.local/bin/fx", &fx_args), Launch::new("fx", &fx_args)],
                bin_env: Some("FX_BIN".into()),
                env: vec![],
                install_hint: "Install fx for your operating system from fx.sh".into(),
                notices: vec!["skill discovery warning".into(), "[context]".into()],
                startup_noise: vec![],
                cli: None,
            },
            Agent {
                id: "opencode".into(),
                label: "OpenCode".into(),
                launches: vec![Launch::new("~/.opencode/bin/opencode", &["acp"]), Launch::new("opencode", &["acp"])],
                bin_env: Some("OPENCODE_BIN".into()),
                env: vec![],
                install_hint: "Install it from opencode.ai".into(),
                notices: vec![],
                startup_noise: vec![],
                cli: None,
            },
            Agent {
                id: "claude".into(),
                label: "Claude Code".into(),
                launches: vec![
                    Launch::new("claude-agent-acp", &[]),
                    Launch::new("npx", &["-y", "@agentclientprotocol/claude-agent-acp"]),
                ],
                bin_env: Some("CLAUDE_ACP_BIN".into()),
                env: vec![],
                install_hint: "It needs Node.js. Install Node, or run: npm i -g @agentclientprotocol/claude-agent-acp".into(),
                notices: vec![],
                startup_noise: vec![],
                cli: Some(("CLAUDE_CODE_EXECUTABLE".into(), "claude".into())),
            },
            Agent {
                id: "codex".into(),
                label: "Codex".into(),
                launches: vec![
                    Launch::new("codex-acp", &[]),
                    Launch::new("npx", &["-y", "@agentclientprotocol/codex-acp"]),
                ],
                bin_env: Some("CODEX_ACP_BIN".into()),
                env: vec![],
                install_hint: "It needs Node.js. Install Node, or run: npm i -g @agentclientprotocol/codex-acp".into(),
                notices: vec![],
                // e.g. "Warning: loading hooks from both … hooks.json and … config.toml".
                startup_noise: vec!["Warning: ".into()],
                cli: Some(("CODEX_PATH".into(), "codex".into())),
            },
            Agent {
                id: "gemini".into(),
                label: "Gemini CLI".into(),
                // Gemini CLI speaks ACP itself; no adapter needed.
                launches: vec![
                    Launch::new("gemini", &["--acp"]),
                    Launch::new("npx", &["-y", "@google/gemini-cli", "--acp"]),
                ],
                bin_env: Some("GEMINI_BIN".into()),
                env: vec![],
                install_hint: "It needs Node.js. Install Node, or run: npm i -g @google/gemini-cli".into(),
                notices: vec![],
                startup_noise: vec![],
                cli: None,
            },
        ]
    }

    /// Built-ins plus `~/.gx/agents.json`. An entry there with a built-in's
    /// id replaces it.
    pub fn all() -> Vec<Agent> {
        let mut agents = Self::builtins();
        // Agents installed from the ACP registry, then your own agents.json,
        // which can replace either.
        agents.extend(Self::from_registry());
        for a in user_agents() {
            match agents.iter_mut().find(|b| b.id == a.id) {
                Some(b) => *b = a,
                None => agents.push(a),
            }
        }
        agents
    }

    /// Agents installed from the ACP registry ("Browse agents…").
    fn from_registry() -> Vec<Agent> {
        crate::registry::installed()
            .into_iter()
            .map(|(r, dir)| Agent {
                launches: vec![Launch { bin: r.program(&dir).to_string_lossy().into_owned(), args: r.args.clone() }],
                id: r.id,
                label: r.name,
                bin_env: None,
                env: r.env,
                install_hint: "Install it again from Browse agents…".into(),
                notices: vec![],
                startup_noise: vec![],
                cli: None,
            })
            .collect()
    }

    pub fn default_agent() -> Agent {
        Self::builtins().remove(0)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn from_id(id: &str) -> Option<Agent> {
        Self::all().into_iter().find(|a| a.id == id.trim())
    }

    pub fn install_hint(&self) -> &str {
        &self.install_hint
    }

    /// The environment to start the agent with: its own `env`, plus the
    /// path to your installed CLI when the adapter can use it.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        if let Some((var, bin)) = &self.cli {
            let set = std::env::var_os(var).is_some() || env.iter().any(|(k, _)| k == var);
            if !set {
                if let Some(p) = Launch::new(bin, &[]).resolve() {
                    env.push((var.clone(), p.to_string_lossy().into_owned()));
                }
            }
        }
        env
    }

    pub fn is_notice(&self, text: &str) -> bool {
        self.notices.iter().any(|p| text.starts_with(p.as_str()))
    }

    pub fn is_startup_noise(&self, text: &str) -> bool {
        self.startup_noise.iter().any(|p| text.starts_with(p.as_str()))
    }

    /// The program to run and its arguments: the env override, else the
    /// first launch whose program exists.
    pub fn find(&self) -> Option<(PathBuf, Vec<String>)> {
        if let Some(p) = self.bin_env.as_ref().and_then(std::env::var_os) {
            let args = self.launches.first().map(|l| l.args.clone()).unwrap_or_default();
            return Some((PathBuf::from(p), args));
        }
        self.launches.iter().find_map(|l| {
            let bin = l.resolve()?;
            // `npx -y pkg` keeps an idle `npm exec` process (50–80 MB) alive
            // for the agent's whole life; run npx's cached copy with node instead.
            if l.bin == "npx" && l.args.first().is_some_and(|a| a == "-y") {
                if let Some((node, script)) = l.args.get(1).and_then(|pkg| npx_cached(pkg)) {
                    let args = std::iter::once(script.to_string_lossy().into_owned()).chain(l.args[2..].iter().cloned()).collect();
                    return Some((node, args));
                }
            }
            Some((bin, l.args.clone()))
        })
    }

    pub fn remote_command(&self, extra: &[String]) -> String {
        use crate::platform::quote_posix;
        let mut script = String::from(
            "PATH=\"$PATH:$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.npm-global/bin:$HOME/.bun/bin:/opt/homebrew/bin:/usr/local/bin\"; export PATH; ",
        );
        for launch in &self.launches {
            // Remote dependencies and credentials are managed on the selected host.
            if launch.bin == "npx" && launch.args.first().is_some_and(|arg| arg == "-y") {
                continue;
            }
            let bin = match launch.bin.strip_prefix("~/") {
                Some(rel) => format!("\"$HOME\"/{}", quote_posix(rel)),
                None => quote_posix(&launch.bin),
            };
            let mut args = launch.args.as_slice();
            if self.id == "fx" && args.first().is_some_and(|arg| arg == "acp") && args.get(1).is_some_and(|arg| arg == "--log-file") {
                args = &args[..1];
            }
            let args = args.iter().chain(extra).map(|arg| quote_posix(arg)).collect::<Vec<_>>().join(" ");
            script.push_str(&format!("if command -v {bin} >/dev/null 2>&1; then exec {bin} {args}; fi; "));
        }
        let error = quote_posix(&format!("Install {} and its ACP adapter (if required) on the remote host, then retry.", self.label()));
        script.push_str(&format!("printf '%s\\n' {error} >&2; exit 127"));
        format!("sh -c {}", quote_posix(&script))
    }

    pub fn installed(&self) -> bool {
        self.find().is_some()
    }

    /// A shell command that runs the agent with `extra` arguments, for
    /// terminal logins.
    pub fn shell_command(&self, extra: &[String]) -> Option<String> {
        let (bin, args) = self.find()?;
        let args = args.into_iter().chain(extra.iter().cloned()).collect::<Vec<_>>();
        Some(crate::platform::Shell::detect().command_line(&bin, &args, &self.env()))
    }
}

/// How long a cached npx package is run directly before gx goes through
/// npx once more, so npx can bring it up to date.
const NPX_REFRESH: std::time::Duration = std::time::Duration::from_secs(3 * 24 * 3600);

/// npx's cached copy of `spec` (`name` or `name@version`): node and the
/// package's bin script. None when it isn't cached yet, or it's due for
/// npx to check for an update (this launch goes through npx then).
fn npx_cached(spec: &str) -> Option<(PathBuf, PathBuf)> {
    let name = match spec.strip_prefix('@') {
        Some(rest) => &spec[..rest.find('@').map_or(spec.len(), |i| i + 1)],
        None => spec.split('@').next()?,
    };
    let cache = match std::env::var_os("npm_config_cache").or_else(|| std::env::var_os("NPM_CONFIG_CACHE")) {
        Some(c) => PathBuf::from(c),
        None if cfg!(windows) => dirs::data_local_dir()?.join("npm-cache"),
        None => dirs::home_dir()?.join(".npm"),
    };
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    // The newest cache folder that has the package.
    let (dir, manifest) = std::fs::read_dir(cache.join("_npx"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .map(|d| {
            let m = d.join("node_modules").join(name).join("package.json");
            (d, m)
        })
        .filter(|(_, m)| m.is_file())
        .max_by_key(|(_, m)| mtime(m))?;
    let stamp = dir.join(".gx-checked");
    let checked = mtime(&stamp).max(mtime(&manifest))?;
    if checked.elapsed().map_or(true, |age| age > NPX_REFRESH) {
        let _ = std::fs::write(&stamp, b"");
        return None;
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&manifest).ok()?).ok()?;
    let short = name.rsplit('/').next().unwrap_or(name);
    let bin = match &v["bin"] {
        Value::String(b) => b.as_str(),
        Value::Object(map) => map.get(short).or_else(|| (map.len() == 1).then(|| map.values().next()).flatten())?.as_str()?,
        _ => return None,
    };
    let script = manifest.parent()?.join(bin);
    let node = crate::platform::executable("node")?;
    script.is_file().then_some((node, script))
}

pub fn agents_path() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("agents.json"))
}

/// Agents from `~/.gx/agents.json`, re-read only when the file changes.
fn user_agents() -> Vec<Agent> {
    static CACHE: Mutex<Option<(Option<SystemTime>, Vec<Agent>)>> = Mutex::new(None);
    let Some(path) = agents_path() else { return vec![] };
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let mut cache = CACHE.lock().unwrap();
    if let Some((t, agents)) = cache.as_ref() {
        if *t == mtime {
            return agents.clone();
        }
    }
    let agents = match std::fs::read_to_string(&path) {
        Ok(text) => parse_agents(&text).unwrap_or_else(|e| {
            eprintln!("gx: {}: {e}", path.display());
            vec![]
        }),
        Err(_) => vec![],
    };
    *cache = Some((mtime, agents.clone()));
    agents
}

/// `{"agents": {id: {"label", "command", "args", "env", "installHint"}}}`.
pub fn parse_agents(text: &str) -> Result<Vec<Agent>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let map = v.get("agents").unwrap_or(&v).as_object().ok_or("expected an \"agents\" object")?;
    let mut out = Vec::new();
    for (id, cfg) in map {
        if cfg.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let command = cfg["command"].as_str().ok_or_else(|| format!("\"{id}\" needs a \"command\""))?;
        let args = cfg["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let env = cfg["env"]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
            .unwrap_or_default();
        out.push(Agent {
            id: id.clone(),
            label: cfg["label"].as_str().unwrap_or(id).to_string(),
            launches: vec![Launch { bin: command.to_string(), args }],
            bin_env: None,
            env,
            install_hint: cfg["installHint"].as_str().map(str::to_string).unwrap_or_else(|| format!("gx couldn't find `{command}`.")),
            notices: vec![],
            startup_noise: vec![],
            cli: None,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn expand_home(s: &str) -> String {
    crate::platform::expand_home(s).to_string_lossy().into_owned()
}

#[cfg(test)]
use crate::platform::quote_posix as shell_quote;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn remote_launch_uses_the_remote_folder_and_does_not_copy_local_environment() {
        let agents = parse_agents(r#"{"test": {"command": "/bin/sh", "args": ["-c", "pwd -P; printf '%s\\n' \"$GX_TEST_LOCAL\""], "env": {"GX_TEST_LOCAL": "private"}}}"#).unwrap();
        let path = std::env::temp_dir();
        let script = crate::remote::in_folder(&path, &agents[0].remote_command(&[]));
        let output = std::process::Command::new("sh").args(["-c", &script])
            .env_remove("GX_TEST_LOCAL").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), path.canonicalize().unwrap().to_string_lossy());
    }

    #[test]
    fn user_agents_parse_and_override() {
        let text = r#"{"agents": {
            "gemini": {"label": "Gemini CLI", "command": "gemini", "args": ["--experimental-acp"], "env": {"A": "1"}},
            "off": {"command": "x", "disabled": true}
        }}"#;
        let a = parse_agents(text).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].label(), "Gemini CLI");
        assert_eq!(a[0].launches[0].args, ["--experimental-acp"]);
        assert_eq!(a[0].env(), [("A".to_string(), "1".to_string())]);
        assert_eq!(a[0].cli, None);
        assert!(parse_agents(r#"{"agents": {"bad": {}}}"#).is_err());
    }

    #[test]
    fn builtins_include_claude_codex_gemini() {
        let ids: Vec<String> = Agent::builtins().iter().map(|a| a.id().to_string()).collect();
        assert_eq!(ids, ["fx", "opencode", "claude", "codex", "gemini"]);
        assert!(Agent::default_agent().is_notice("[context] 40%"));
    }

    #[test]
    fn auth_methods_parse() {
        let init = json!({"authMethods": [
            {"id": "claude-ai-login", "name": "Claude Subscription", "type": "terminal", "args": ["--cli", "auth", "login"]},
            {"id": "chat-gpt", "name": "ChatGPT", "description": "Use ChatGPT"},
            {"id": "gateway", "name": "AI API Gateway", "_meta": {"gateway": {"protocol": "google"}}}
        ]});
        let m = AuthMethod::parse_all(&init);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].terminal_args.as_deref(), Some(&["--cli".to_string(), "auth".into(), "login".into()][..]));
        assert_eq!(m[1].terminal_args, None);
        assert_eq!(m[1].description, "Use ChatGPT");
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("--cli"), "--cli");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }
}
