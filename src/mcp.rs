//! MCP servers gx hands to the agent, so every agent gets the same tools.
//!
//! Servers come from `~/.gx/mcp.json` (yours, on by default) and the
//! project's `.mcp.json` (off until you allow them, since a cloned repo
//! shouldn't be able to run commands on its own). Both use the common
//! `{"mcpServers": {name: {...}}}` format other apps use, so configs can be
//! pasted in as they are.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Global,
    Project,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Spec {
    Stdio { command: String, args: Vec<String>, env: Vec<(String, String)> },
    Http { url: String, headers: Vec<(String, String)>, sse: bool },
}

#[derive(Clone, Debug)]
pub struct Server {
    pub name: String,
    pub source: Source,
    pub spec: Spec,
}

impl Server {
    pub fn summary(&self) -> String {
        match &self.spec {
            Spec::Stdio { command, args, .. } => {
                let cmd = Path::new(command).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(command.clone());
                std::iter::once(cmd).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ")
            }
            Spec::Http { url, .. } => url.clone(),
        }
    }

    /// The server in the shape ACP's `mcpServers` expects.
    pub fn to_acp(&self) -> Value {
        let pairs = |v: &[(String, String)]| v.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>();
        match &self.spec {
            Spec::Stdio { command, args, env } => json!({
                "name": self.name,
                "command": resolve_command(command),
                "args": args,
                "env": pairs(env),
            }),
            Spec::Http { url, headers, sse } => json!({
                "type": if *sse { "sse" } else { "http" },
                "name": self.name,
                "url": url,
                "headers": pairs(headers),
            }),
        }
    }
}

/// Which servers you've turned off, and which project servers you've allowed.
#[derive(Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub disabled: Vec<String>,
    /// Project folder → server names allowed there.
    #[serde(default)]
    pub allowed: HashMap<String, Vec<String>>,
}

impl State {
    pub fn load() -> State {
        state_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = state_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, serde_json::to_string_pretty(self).unwrap_or_default());
        }
    }

    fn key(s: &Server, workspace: &Path) -> String {
        match s.source {
            Source::Global => s.name.clone(),
            Source::Project => format!("{}#{}", workspace.display(), s.name),
        }
    }

    pub fn is_allowed(&self, s: &Server, workspace: &Path) -> bool {
        s.source == Source::Global
            || self.allowed.get(&workspace.to_string_lossy().into_owned()).is_some_and(|names| names.contains(&s.name))
    }

    pub fn is_on(&self, s: &Server, workspace: &Path) -> bool {
        self.is_allowed(s, workspace) && !self.disabled.contains(&Self::key(s, workspace))
    }

    pub fn set_on(&mut self, s: &Server, workspace: &Path, on: bool) {
        if on && s.source == Source::Project {
            let names = self.allowed.entry(workspace.to_string_lossy().into_owned()).or_default();
            if !names.contains(&s.name) {
                names.push(s.name.clone());
            }
        }
        let key = Self::key(s, workspace);
        self.disabled.retain(|k| *k != key);
        if !on {
            self.disabled.push(key);
        }
    }
}

fn state_path() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("mcp-state.json"))
}

pub fn global_path() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|h| h.join("mcp.json"))
}

pub fn project_path(workspace: &Path) -> PathBuf {
    workspace.join(".mcp.json")
}

/// Every configured server, plus a note for each file that didn't parse.
pub fn load(workspace: &Path) -> (Vec<Server>, Vec<String>) {
    let mut servers = Vec::new();
    let mut errors = Vec::new();
    let files = [(global_path(), Source::Global), (Some(project_path(workspace)), Source::Project)];
    for (path, source) in files {
        let Some(path) = path else { continue };
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        match parse(&text, source) {
            Ok((mut found, problems)) => {
                // A project server never shadows one of yours with the same name.
                found.retain(|s| !servers.iter().any(|o: &Server| o.name == s.name));
                servers.extend(found);
                errors.extend(problems.into_iter().map(|e| format!("{}: {e}", path.display())));
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    (servers, errors)
}

/// The servers in a config file, plus a note for each entry that was
/// skipped because it's malformed. Only a file that isn't a server map at
/// all is an error, so one bad entry doesn't hide the rest.
pub fn parse(text: &str, source: Source) -> Result<(Vec<Server>, Vec<String>), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    // Accept {"mcpServers": {...}}, {"servers": {...}} (VS Code) or a bare map.
    let map = v
        .get("mcpServers")
        .or_else(|| v.get("servers"))
        .unwrap_or(&v)
        .as_object()
        .ok_or("expected an \"mcpServers\" object")?;
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for (name, cfg) in map {
        if cfg.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let str_of = |k: &str| cfg.get(k).and_then(Value::as_str).map(expand);
        let kind = str_of("type").unwrap_or_default();
        let pairs = |k: &str| -> Vec<(String, String)> {
            cfg.get(k)
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), expand(v.as_str().unwrap_or_default()))).collect())
                .unwrap_or_default()
        };
        let spec = if let Some(command) = str_of("command") {
            let args = cfg
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(expand).collect())
                .unwrap_or_default();
            Spec::Stdio { command, args, env: pairs("env") }
        } else if let Some(url) = str_of("url").or_else(|| str_of("serverUrl")) {
            Spec::Http { url, headers: pairs("headers"), sse: kind == "sse" }
        } else {
            problems.push(format!("\"{name}\" needs a \"command\" or a \"url\", so it was skipped"));
            continue;
        };
        out.push(Server { name: name.clone(), source, spec });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((out, problems))
}

/// `${VAR}` and a leading `~/` in config values.
fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        match rest[start..].find('}') {
            Some(end) => {
                let var = &rest[start + 2..start + end];
                let (var, default) = var.split_once(":-").unwrap_or((var, ""));
                let value = std::env::var(var).ok().or_else(|| {
                    (var == "HOME").then(crate::platform::home_dir).flatten().map(|h| h.to_string_lossy().into_owned())
                }).unwrap_or_else(|| default.to_string());
                out.push_str(&value);
                rest = &rest[start + end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    crate::platform::expand_home(&out).to_string_lossy().into_owned()
}

/// A full path for bare commands like `npx`, since the agent may not search
/// the same PATH.
fn resolve_command(command: &str) -> String {
    crate::platform::executable(command)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| command.to_string())
}

/// A starter config with one example left off, written the first time you
/// choose to edit servers.
pub const TEMPLATE: &str = r#"{
  "mcpServers": {
    "example": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-everything"],
      "disabled": true
    }
  }
}
"#;

/// A Dock-launched app gets a bare PATH (/usr/bin:/bin…), so `npx`, `node`,
/// `uvx` and friends aren't found. Ask the login shell for the real one.
#[cfg(target_os = "macos")]
pub fn adopt_login_path() {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let Ok(mut child) = std::process::Command::new(shell)
        .args(["-l", "-c", "printf '%s' \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return;
    };
    // Give a slow shell profile two seconds, then carry on without it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return;
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut out);
    }
    let path = out.trim();
    if path.contains('/') {
        // SAFETY: called at startup before any other threads exist.
        unsafe { std::env::set_var("PATH", path) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_formats() {
        let text = r#"{"mcpServers": {
            "fs": {"command": "npx", "args": ["-y", "server-fs", "${HOME}/x"], "env": {"A": "1"}},
            "web": {"type": "http", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer t"}},
            "old": {"type": "sse", "url": "https://example.com/sse"},
            "off": {"command": "x", "disabled": true}
        }}"#;
        let (s, problems) = parse(text, Source::Global).unwrap();
        assert!(problems.is_empty());
        assert_eq!(s.len(), 3);
        let home = crate::platform::home_dir().unwrap().to_string_lossy().into_owned();
        assert!(matches!(&s[0].spec, Spec::Stdio { args, env, .. } if args[2] == format!("{home}/x") && env[0] == ("A".into(), "1".into())));
        assert!(matches!(&s[1].spec, Spec::Http { sse: true, .. }));
        assert!(matches!(&s[2].spec, Spec::Http { sse: false, headers, .. } if headers.len() == 1));
        assert!(parse("[]", Source::Global).is_err());
    }

    #[test]
    fn bad_entry_is_skipped_not_fatal() {
        let text = r#"{"mcpServers": {
            "bad": {},
            "good": {"command": "python3", "args": ["s.py"]},
            "off": {"disabled": true}
        }}"#;
        let (s, problems) = parse(text, Source::Global).unwrap();
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["good"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("\"bad\""));
    }

    #[test]
    fn docs_examples_parse() {
        // The configs shown in docs/extensions.md.
        let home = crate::platform::home_dir().unwrap().to_string_lossy().into_owned();
        let notes = parse(r#"{"mcpServers": {"notes": {"command": "python3", "args": ["~/gx-extensions/notes/server.py"]}}}"#, Source::Global).unwrap().0;
        assert!(matches!(&notes[0].spec, Spec::Stdio { args, .. } if args[0] == PathBuf::from(&home).join("gx-extensions/notes/server.py").to_string_lossy()));
        let docs = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/extensions.md")).unwrap();
        let block = docs.split("```json").nth(2).and_then(|b| b.split("```").next()).unwrap();
        let servers = parse(block, Source::Global).unwrap().0;
        assert_eq!(servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["local-tool", "remote-tool"]);
    }

    #[test]
    fn acp_shape() {
        let s = Server { name: "w".into(), source: Source::Global, spec: Spec::Http { url: "u".into(), headers: vec![("H".into(), "v".into())], sse: false } };
        assert_eq!(s.to_acp(), json!({"type": "http", "name": "w", "url": "u", "headers": [{"name": "H", "value": "v"}]}));
    }

    #[test]
    fn project_servers_need_allowing() {
        let ws = Path::new("/p");
        let s = Server { name: "x".into(), source: Source::Project, spec: Spec::Http { url: "u".into(), headers: vec![], sse: false } };
        let mut st = State::default();
        assert!(!st.is_on(&s, ws));
        st.set_on(&s, ws, true);
        assert!(st.is_on(&s, ws));
        st.set_on(&s, ws, false);
        assert!(!st.is_on(&s, ws));
        assert!(st.is_allowed(&s, ws));
    }
}
