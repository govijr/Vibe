//! Minimal Agent Client Protocol client: newline-delimited JSON-RPC 2.0 over
//! the agent's stdin and stdout, plus the registry of agents gx can drive.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    thread,
    time::SystemTime,
};

use serde_json::{json, Value};

/// How many of the agent's last stderr lines to keep for error messages.
const STDERR_LINES: usize = 40;

/// How a remote install announces itself on stderr (see [`RemoteInstall`]).
const INSTALLING: &str = "Vibe is installing ";

pub enum Incoming {
    /// A JSON-RPC message from the agent (response, notification or request).
    Message(Value),
    /// The agent exited or its stdout closed.
    Closed(String),
}

enum Transport {
    Process { child: Child, tree: crate::platform::ProcessTree, stdin: ChildStdin },
    #[cfg(unix)]
    Host(crate::host::acp_client::Transport),
}

pub struct Acp {
    transport: Transport,
    next_id: u64,
    inbox: Arc<Mutex<VecDeque<Incoming>>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    /// The agent is being installed on the remote host before its first start.
    installing: Arc<AtomicBool>,
}

impl Acp {
    pub fn connect(agent: &str, program: &Path, args: &[String], env: &[(String, String)], cwd: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        return Self::connect_host(crate::host::ipc::Launch::Local {
            agent: agent.to_owned(), program: program.to_owned(), args: args.to_vec(), env: env.to_vec(), cwd: cwd.to_owned(),
        });
        #[cfg(not(unix))]
        { let _ = agent; Self::spawn(program, args, env, cwd) }
    }

    pub fn connect_remote(host: &crate::remote::Host, agent: &Agent, cwd: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        return Self::connect_host(crate::host::ipc::Launch::Remote {
            profile: host.profile(), agent: agent.id().into(), cwd: cwd.to_owned(),
        }).map_err(|error| error.to_string());
        #[cfg(not(unix))]
        Self::spawn_remote(host, agent, cwd)
    }

    #[cfg(unix)]
    fn connect_host(launch: crate::host::ipc::Launch) -> std::io::Result<Self> {
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let installing = Arc::new(AtomicBool::new(false));
        let transport = crate::host::acp_client::Transport::connect(launch, inbox.clone(), stderr.clone(), installing.clone())?;
        Ok(Self { transport: Transport::Host(transport), next_id: 1, inbox, stderr, installing })
    }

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
        let installing = Arc::new(AtomicBool::new(false));
        let install_flag = installing.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines() {
                let Ok(line) = line else { break };
                if line.starts_with(INSTALLING) && !install_flag.swap(true, Ordering::Relaxed) {
                    crate::wake::poke();
                }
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
        Ok(Self { transport: Transport::Process { child, tree: process_tree, stdin }, next_id: 1, inbox, stderr, installing })
    }

    pub fn drain(&self) -> Vec<Incoming> {
        self.inbox.lock().unwrap().drain(..).collect()
    }

    /// gx is installing the agent on the remote host, so this start is slow.
    pub fn installing(&self) -> bool {
        self.installing.load(Ordering::Relaxed)
    }

    /// How the agent's process exited, once its output has closed. Waits a
    /// moment for it, since stdout closes just before the process ends.
    pub fn exit_code(&mut self) -> Option<i32> {
        let child = match &mut self.transport {
            Transport::Process { child, .. } => child,
            #[cfg(unix)]
            Transport::Host(host) => return *host.exit_code.lock().unwrap(),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if std::time::Instant::now() < deadline => thread::sleep(std::time::Duration::from_millis(10)),
                _ => return None,
            }
        }
    }

    /// The agent's last few stderr lines, if it wrote any.
    pub fn stderr_tail(&self, n: usize) -> Option<String> {
        last_lines(&self.stderr, n)
    }

    pub(crate) fn send(&mut self, msg: Value) {
        match &mut self.transport {
            Transport::Process { stdin, .. } => {
                let mut line = msg.to_string();
                line.push('\n');
                let _ = stdin.write_all(line.as_bytes());
                let _ = stdin.flush();
            }
            #[cfg(unix)]
            Transport::Host(host) => host.send(&msg),
        }
    }

    pub fn request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    pub fn conversation_request(&mut self, method: &str, params: Value) -> u64 {
        #[cfg(unix)]
        if let Transport::Host(host) = &mut self.transport {
            let id = self.next_id;
            self.next_id += 1;
            host.send(&json!({"conversation": {"jsonrpc": "2.0", "id": id, "method": method, "params": params}}));
            return id;
        }
        self.request(method, params)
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
        match &mut self.transport {
            Transport::Process { child, tree, .. } => tree.terminate(child),
            #[cfg(unix)]
            Transport::Host(_) => {}
        }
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

/// How ready an agent is to start here; see [`Agent::readiness`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Installed,
    Npx,
    Missing,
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
    /// How gx installs the agent on a remote host that doesn't have it.
    remote_install: Option<RemoteInstall>,
    /// `launches` name programs on this computer only (a registry install),
    /// so a remote host runs `remote_install` instead.
    local_launches: bool,
}

/// An agent gx sets up on a remote host itself, in your home folder there,
/// so it needs no root.
#[derive(Clone, Debug, PartialEq)]
enum RemoteInstall {
    /// An npm package installed with `npm install --prefix ~/<dir>`.
    Npm { dir: String, package: String, bin: String, args: Vec<String> },
    /// Registry downloads, by platform ("linux-x86_64"…), unpacked into `~/<dir>`.
    Binary { dir: String, builds: Vec<(String, crate::registry::Binary)> },
}

impl RemoteInstall {
    /// For a built-in whose adapter is on npm.
    fn npm(package: &str, bin: &str, args: &[&str]) -> Option<Self> {
        Some(RemoteInstall::Npm {
            dir: ".gx/npm".into(),
            package: package.into(),
            bin: bin.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        })
    }

    /// A shell snippet that installs the agent if it isn't yet, then runs
    /// it with `extra` arguments. It writes only to stderr until the agent
    /// starts, since stdout is the agent's connection to gx. It expects
    /// `gx_fail` (see [`Agent::remote_command`]).
    fn script(&self, label: &str, extra: &[String]) -> String {
        use crate::platform::quote_posix as q;
        let fail = |text: String| format!("gx_fail {}", q(&text));
        let join = |args: &mut dyn Iterator<Item = &String>| args.map(|a| q(a)).collect::<Vec<_>>().join(" ");
        match self {
            RemoteInstall::Npm { dir, package, bin, args } => {
                let manual = format!("npm install -g --prefix \"$HOME/.local\" {package}");
                let no_npm = fail(format!(
                    "{label} needs {package} on the remote host, and Node.js (npm) isn't installed there. \
                     Install Node.js, or install the package yourself: {manual}"
                ));
                let failed = fail(format!(
                    "Vibe couldn't install {package} on the remote host (npm's error is above). Install it yourself with: {manual}"
                ));
                let installing = q(&format!("{INSTALLING}{package} on this host…"));
                let args = join(&mut args.iter().chain(extra));
                format!(
                    r#"d="$HOME"/{dir}; b="$d"/node_modules/.bin/{bin}; if [ ! -x "$b" ]; then command -v npm >/dev/null 2>&1 || {no_npm}; printf '%s\n' {installing} >&2; mkdir -p "$d" && npm install --no-audit --no-fund --loglevel=error --prefix "$d" {pkg} </dev/null >&2 || {failed}; [ -x "$b" ] || {failed}; fi; exec "$b" {args}"#,
                    dir = q(dir),
                    bin = q(bin),
                    pkg = q(package),
                )
            }
            RemoteInstall::Binary { dir, builds } => {
                let mut cases = String::new();
                for (platform, b) in builds {
                    let Some(cmd) = crate::registry::binary_program(b).filter(|_| b.archive.starts_with("https://")) else { continue };
                    let name = crate::registry::archive_name(&b.archive);
                    let lower = name.to_lowercase();
                    let kind = if lower.ends_with(".zip") {
                        "zip"
                    } else if [".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar"].iter().any(|s| lower.ends_with(s)) {
                        "tar"
                    } else {
                        "file"
                    };
                    let env: String = b.env.iter()
                        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                        .map(|(k, v)| format!("; {k}={}; export {k}", q(v)))
                        .collect();
                    cases.push_str(&format!(
                        "{platform}) url={url}; sum={sum}; cmd={cmd}; name={name}; kind={kind}; set -- {args}{env};; ",
                        platform = q(platform),
                        url = q(&b.archive),
                        sum = q(&b.sha256.as_deref().unwrap_or_default().to_lowercase()),
                        cmd = q(&cmd),
                        name = q(&name),
                        args = join(&mut b.args.iter().chain(extra)),
                    ));
                }
                let no_build = format!("{} \"($os-$arch).\"", q(&format!("The ACP registry has no {label} build for this remote host")));
                let no_download = fail(format!("Vibe couldn't download {label} on the remote host. It needs curl or wget, and internet access."));
                let mismatch = fail(format!("The {label} download on the remote host didn't match its published checksum, so it wasn't installed."));
                let unpack = fail(format!("Vibe couldn't unpack {label} on the remote host. It needs tar, or unzip (or python3) for a .zip."));
                let missing = fail(format!("The {label} download doesn't contain its program."));
                let installing = q(&format!("{INSTALLING}{label} on this host…"));
                format!(
                    r#"os=$(uname -s | tr '[:upper:]' '[:lower:]'); arch=$(uname -m); case "$arch" in amd64) arch=x86_64;; arm64) arch=aarch64;; esac; case "$os-$arch" in {cases}*) gx_fail {no_build};; esac; d="$HOME"/{dir}; if [ ! -x "$d/$cmd" ]; then printf '%s\n' {installing} >&2; t="$d.partial.$$"; rm -rf "$t"; mkdir -p "$t" || exit 127; f="$t/.download-$name"; if command -v curl >/dev/null 2>&1; then curl -fsSL -o "$f" "$url"; elif command -v wget >/dev/null 2>&1; then wget -q -O "$f" "$url"; else false; fi || {{ rm -rf "$t"; {no_download}; }}; if [ -n "$sum" ]; then got=$( (sha256sum "$f" 2>/dev/null || shasum -a 256 "$f") | cut -d' ' -f1); [ "$got" = "$sum" ] || {{ rm -rf "$t"; {mismatch}; }}; fi; case "$kind" in zip) unzip -q "$f" -d "$t" >&2 || python3 -m zipfile -e "$f" "$t" >&2;; tar) tar -xf "$f" -C "$t" >&2;; *) mv "$f" "$t/$name";; esac || {{ rm -rf "$t"; {unpack}; }}; rm -f "$f"; chmod +x "$t/$cmd" 2>/dev/null; [ -f "$t/$cmd" ] || {{ rm -rf "$t"; {missing}; }}; rm -rf "$d"; mkdir -p "$(dirname "$d")" && mv "$t" "$d" || exit 127; fi; exec "$d/$cmd" "$@""#,
                    dir = q(dir),
                )
            }
        }
    }
}

impl Agent {
    fn builtins() -> Vec<Agent> {
        let fx_log = std::env::temp_dir().join("gx-fx-acp.log").to_string_lossy().into_owned();
        let fx_args = ["acp", "--log-file", fx_log.as_str()];
        vec![
            Agent {
                id: "vibe".into(),
                label: "vibe CLI".into(),
                launches: vec![Launch::new("~/.local/bin/vibe", &["acp"]), Launch::new("vibe", &["acp"])],
                bin_env: Some("VIBE_BIN".into()),
                env: vec![],
                install_hint: "Build vibe, then install it with: cmake --install build --prefix ~/.local --strip".into(),
                notices: vec![],
                startup_noise: vec![],
                cli: None,
                remote_install: None,
                local_launches: false,
            },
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
                remote_install: None,
                local_launches: false,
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
                remote_install: None,
                local_launches: false,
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
                remote_install: RemoteInstall::npm("@agentclientprotocol/claude-agent-acp", "claude-agent-acp", &[]),
                local_launches: false,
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
                remote_install: RemoteInstall::npm("@agentclientprotocol/codex-acp", "codex-acp", &[]),
                local_launches: false,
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
                remote_install: RemoteInstall::npm("@google/gemini-cli", "gemini", &["--acp"]),
                local_launches: false,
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
            .map(|(r, dir)| {
                // A bare program (uvx) is looked up on whichever computer runs it.
                let bare = !r.cmd.contains(['/', '\\']);
                let remote_install = if bare { None } else { Self::registry_remote(&r) };
                Agent {
                    launches: vec![Launch {
                        bin: if bare { r.cmd.clone() } else { r.program(&dir).to_string_lossy().into_owned() },
                        args: r.args.clone(),
                    }],
                    install_hint: if bare {
                        format!("Install {} on the computer that runs it.", r.cmd)
                    } else {
                        "Install it again from Browse agents…".into()
                    },
                    id: r.id,
                    label: r.name,
                    bin_env: None,
                    env: r.env,
                    notices: vec![],
                    startup_noise: vec![],
                    cli: None,
                    remote_install,
                    local_launches: !bare,
                }
            })
            .collect()
    }

    /// How a remote host gets its own copy of a registry agent: the
    /// download for its platform, or the same npm package.
    fn registry_remote(r: &crate::registry::Receipt) -> Option<RemoteInstall> {
        let entry = crate::registry::cached_entry(&r.id, &r.version)?;
        let dir = format!(".gx/agents/{}/{}", r.id, r.version);
        if let Some(bin) = r.cmd.strip_prefix("node_modules/.bin/") {
            let p = entry.distribution.npx?;
            return Some(RemoteInstall::Npm { dir, package: p.package, bin: bin.into(), args: r.args.clone() });
        }
        let mut builds: Vec<_> = entry.distribution.binary.into_iter().collect();
        builds.sort_by(|a, b| a.0.cmp(&b.0));
        (!builds.is_empty()).then_some(RemoteInstall::Binary { dir, builds })
    }

    pub fn default_agent() -> Agent {
        Self::builtins().into_iter().find(|agent| agent.id == "fx").unwrap()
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
        self.find_with(true)
    }

    /// The same, for work nobody asked for: only what's already on this
    /// computer, leaving npx's cache and its update check alone.
    pub fn find_installed(&self) -> Option<(PathBuf, Vec<String>)> {
        self.find_with(false).filter(|(bin, _)| bin.file_stem().is_none_or(|name| name != "npx"))
    }

    fn find_with(&self, update: bool) -> Option<(PathBuf, Vec<String>)> {
        if let Some(p) = self.bin_env.as_ref().and_then(std::env::var_os) {
            let args = self.launches.first().map(|l| l.args.clone()).unwrap_or_default();
            return Some((PathBuf::from(p), args));
        }
        self.launches.iter().find_map(|l| {
            let bin = l.resolve()?;
            // `npx -y pkg` keeps an idle `npm exec` process (50–80 MB) alive
            // for the agent's whole life; run npx's cached copy with node instead.
            if l.bin == "npx" && l.args.first().is_some_and(|a| a == "-y") {
                if let Some((node, script)) = l.args.get(1).and_then(|pkg| npx_cached(pkg, update)) {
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
            "PATH=\"$PATH:$HOME/.local/bin:$HOME/.opencode/bin:$HOME/.npm-global/bin:$HOME/.bun/bin:/opt/homebrew/bin:/usr/local/bin\"; export PATH; \
             gx_fail() { printf '%s\\n' \"$1\" >&2; exit 127; }; ",
        );
        // Point the adapter at the host's own CLI (its login and version), as on this computer.
        if let Some((var, bin)) = &self.cli {
            let bin = quote_posix(bin);
            script.push_str(&format!(
                "if [ -z \"${{{var}:-}}\" ] && command -v {bin} >/dev/null 2>&1; then {var}=$(command -v {bin}); export {var}; fi; "
            ));
        }
        for launch in self.launches.iter().filter(|_| !self.local_launches) {
            // npx would download the adapter again on every start; `remote_install` keeps a copy.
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
        match &self.remote_install {
            Some(install) => script.push_str(&install.script(self.label(), extra)),
            None => {
                let program = self.launches.iter()
                    .find(|l| !self.local_launches && l.bin != "npx")
                    .map(|l| l.bin.rsplit('/').next().unwrap_or(&l.bin).to_string());
                let hint = self.install_hint.trim_end_matches('.');
                let action = if hint.starts_with("Vibe couldn't find") { "Install it there".into() } else { format!("{hint} (on the remote host)") };
                let error = quote_posix(&match program {
                    Some(program) => format!(
                        "{} isn't installed on the remote host (Vibe looked for `{program}` on its PATH). {action}, then retry.",
                        self.label(),
                    ),
                    None => format!(
                        "Vibe can't set up {} on the remote host: open Browse agents… once so Vibe has its registry entry, then retry.",
                        self.label(),
                    ),
                });
                script.push_str(&format!("gx_fail {error}"));
            }
        }
        format!("sh -c {}", quote_posix(&script))
    }

    pub fn installed(&self) -> bool {
        self.find().is_some()
    }

    /// Whether the agent can start on this computer without fetching
    /// anything (`Installed`), through npx (`Npx`), or not yet (`Missing`).
    /// Looks only at what's here: no npx update check.
    pub fn readiness(&self) -> Readiness {
        if self.find_installed().is_some() {
            Readiness::Installed
        } else if self.launches.iter().any(|l| l.bin == "npx" && l.resolve().is_some()) {
            Readiness::Npx
        } else {
            Readiness::Missing
        }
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
fn npx_cached(spec: &str, update: bool) -> Option<(PathBuf, PathBuf)> {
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
    if update && checked.elapsed().map_or(true, |age| age > NPX_REFRESH) {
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
            install_hint: cfg["installHint"].as_str().map(str::to_string).unwrap_or_else(|| format!("Vibe couldn't find `{command}`.")),
            notices: vec![],
            startup_noise: vec![],
            cli: None,
            remote_install: None,
            local_launches: false,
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

    /// Runs a remote install snippet with `sh`, a temporary home folder,
    /// and fake programs (`npm`, `curl`) first on PATH.
    #[cfg(unix)]
    fn run_install(install: &RemoteInstall, fakes: &[(&str, &str)], tag: &str) -> (std::process::Output, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("gx-remote-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let bin = home.join("fake-bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, body) in fakes {
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let script = format!("gx_fail() {{ printf '%s\\n' \"$1\" >&2; exit 127; }}; {}", install.script("Test Agent", &["--extra".into()]));
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let out = std::process::Command::new("sh").args(["-c", &script]).env("HOME", &home).env("PATH", path).output().unwrap();
        (out, home)
    }

    #[cfg(unix)]
    #[test]
    fn remote_npm_install_goes_in_home_and_names_the_package_when_it_cant() {
        let install = RemoteInstall::npm("@scope/test-acp", "test-acp", &["--acp"]).unwrap();
        // npm --prefix DIR pkg: make DIR/node_modules/.bin/test-acp, which prints its arguments.
        let npm = r#"while [ $# -gt 0 ]; do [ "$1" = --prefix ] && d=$2; shift; done
mkdir -p "$d/node_modules/.bin"; printf '#!/bin/sh\necho ran "$@"\n' > "$d/node_modules/.bin/test-acp"; chmod +x "$d/node_modules/.bin/test-acp""#;
        let (out, home) = run_install(&install, &[("npm", npm)], "npm");
        let _ = std::fs::remove_dir_all(&home);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ran --acp --extra");

        let (out, home) = run_install(&install, &[], "no-npm");
        let _ = std::fs::remove_dir_all(&home);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(127));
        assert!(err.contains("@scope/test-acp") && err.contains("npm install -g --prefix \"$HOME/.local\""), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn remote_binary_install_downloads_this_hosts_build_and_checks_it() {
        let src = std::env::temp_dir().join(format!("gx-remote-bin-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(src.join("pkg")).unwrap();
        std::fs::write(src.join("pkg/agent"), "#!/bin/sh\necho agent \"$@\"\n").unwrap();
        let tarball = src.join("agent.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(&tarball).arg("-C").arg(&src).arg("pkg").status().unwrap().success());
        let sum = {
            use sha2::{Digest, Sha256};
            Sha256::digest(std::fs::read(&tarball).unwrap()).iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let uname = |flag| String::from_utf8(std::process::Command::new("uname").arg(flag).output().unwrap().stdout).unwrap().trim().to_lowercase();
        let arch = match uname("-m").as_str() { "arm64" => "aarch64".to_string(), "amd64" => "x86_64".to_string(), a => a.to_string() };
        let platform = format!("{}-{arch}", uname("-s"));
        let build = |sha: &str| crate::registry::Binary {
            archive: "https://example.invalid/agent.tar.gz".into(),
            cmd: "./pkg/agent".into(),
            args: vec!["acp".into()],
            env: Default::default(),
            sha256: Some(sha.into()),
        };
        // curl -fsSL -o FILE URL: copy the local tarball.
        let curl = format!("cp {} \"$3\"", tarball.display());
        let good = RemoteInstall::Binary { dir: ".gx/agents/t/1".into(), builds: vec![(platform.clone(), build(&sum.to_uppercase()))] };
        let (out, home) = run_install(&good, &[("curl", &curl)], "bin");
        let installed = home.join(".gx/agents/t/1/pkg/agent").is_file();
        let _ = std::fs::remove_dir_all(&home);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "agent acp --extra");
        assert!(installed);

        let bad = RemoteInstall::Binary { dir: ".gx/agents/t/1".into(), builds: vec![(platform, build(&"0".repeat(64)))] };
        let (out, home) = run_install(&bad, &[("curl", &curl)], "bad");
        let leftover = home.join(".gx/agents/t/1").exists();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(out.status.code(), Some(127));
        assert!(String::from_utf8_lossy(&out.stderr).contains("checksum"));
        assert!(!leftover);

        let other = RemoteInstall::Binary { dir: ".gx/agents/t/1".into(), builds: vec![("plan9-mips".into(), build(&sum))] };
        let (out, home) = run_install(&other, &[], "none");
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&src);
        assert!(String::from_utf8_lossy(&out.stderr).contains("no Test Agent build for this remote host"), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn remote_error_names_what_is_missing() {
        let agents = parse_agents(r#"{"x": {"label": "X Agent", "command": "x-acp", "installHint": "Get it from x.dev"}}"#).unwrap();
        let command = agents[0].remote_command(&[]);
        assert!(command.contains("x-acp") && command.contains("Get it from x.dev"), "{command}");
        let claude = Agent::builtins().into_iter().find(|a| a.id == "claude").unwrap();
        assert!(claude.remote_command(&[]).contains("@agentclientprotocol/claude-agent-acp"));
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
        assert_eq!(ids, ["vibe", "fx", "opencode", "claude", "codex", "gemini"]);
        let vibe = Agent::builtins().into_iter().find(|agent| agent.id == "vibe").unwrap();
        assert_eq!(vibe.label(), "vibe CLI");
        assert_eq!(vibe.launches[1].bin, "vibe");
        assert_eq!(vibe.launches[1].args, ["acp"]);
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
