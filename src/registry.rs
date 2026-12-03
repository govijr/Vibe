//! The ACP agent registry: the public list of coding agents that speak the
//! Agent Client Protocol (cdn.agentclientprotocol.com), with how to run each
//! one on each platform. gx lists it under "Browse agents…" and installs an
//! agent with a click.
//!
//! Each install goes in its own folder, `~/.gx/agents/<id>/<version>/`. It's
//! built in a temporary folder next to that and renamed into place only once
//! it's complete, so an interrupted download never leaves a half-written
//! agent behind (the npx cache can). A `gx-agent.json` receipt in the folder
//! says how to start it.

use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const RECEIPT: &str = "gx-agent.json";

/// Registry agents gx already has built in, by registry id → gx id.
const BUILT_IN: &[(&str, &str)] =
    &[("claude-acp", "claude"), ("codex-acp", "codex"), ("gemini", "gemini"), ("opencode", "opencode"), ("opencode-v2", "opencode")];

// ---------- the registry ----------

#[derive(Clone, Debug, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub website: Option<String>,
    pub repository: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub distribution: Distribution,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Distribution {
    pub npx: Option<Package>,
    pub uvx: Option<Package>,
    /// Platform ("darwin-aarch64", "linux-x86_64", …) → download.
    #[serde(default)]
    pub binary: HashMap<String, Binary>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Package {
    /// With an exact version, like "@google/gemini-cli@0.71.1".
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Binary {
    pub archive: String,
    /// The program inside the archive, like "./dist-package/cursor-agent".
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    pub sha256: Option<String>,
}

/// How gx would install an entry on this computer.
#[derive(Clone, Debug, PartialEq)]
pub enum Method {
    Binary,
    Npm,
    Uvx,
}

impl Entry {
    /// The gx built-in this entry is the same agent as, if any.
    pub fn built_in(&self) -> Option<&'static str> {
        BUILT_IN.iter().find(|(r, _)| *r == self.id).map(|(_, g)| *g)
    }

    pub fn binary(&self) -> Option<&Binary> {
        self.distribution.binary.get(&platform_key())
    }

    /// A download for this platform first, then npm, then uv, whichever
    /// this computer can do.
    pub fn method(&self) -> Option<Method> {
        if self.binary().is_some() {
            Some(Method::Binary)
        } else if self.distribution.npx.is_some() && crate::platform::executable("npm").is_some() {
            Some(Method::Npm)
        } else if self.distribution.uvx.is_some() && crate::platform::executable("uvx").is_some() {
            Some(Method::Uvx)
        } else {
            None
        }
    }

    /// Why it can't be installed here, when it can't.
    pub fn missing(&self) -> Option<String> {
        if self.method().is_some() {
            return None;
        }
        Some(if self.distribution.npx.is_some() {
            "Needs Node.js (npm), which isn't installed".into()
        } else if self.distribution.uvx.is_some() {
            "Needs uv (uvx), which isn't installed".into()
        } else {
            "Not available for this computer".into()
        })
    }

    /// One line on where it comes from, shown before installing.
    pub fn source(&self) -> String {
        match (self.method(), self.binary()) {
            (Some(Method::Binary), Some(b)) => {
                let host = url::Url::parse(&b.archive).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
                format!("Download from {host}{}", if b.sha256.is_some() { ", checksum verified" } else { "" })
            }
            (Some(Method::Npm), _) => format!("npm package {}", self.distribution.npx.as_ref().map(|p| p.package.as_str()).unwrap_or("")),
            (Some(Method::Uvx), _) => format!("Python package {} (run with uvx)", self.distribution.uvx.as_ref().map(|p| p.package.as_str()).unwrap_or("")),
            _ => String::new(),
        }
    }
}

/// The registry's name for this computer, like "darwin-aarch64".
pub fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    #[derive(Deserialize)]
    struct Registry {
        agents: Vec<serde_json::Value>,
    }
    let r: Registry = serde_json::from_str(text).map_err(|e| e.to_string())?;
    // One malformed entry doesn't hide the rest.
    let mut list: Vec<Entry> = r
        .agents
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Entry>(v).ok())
        .filter(|e| valid_part(&e.id) && valid_part(&e.version))
        .collect();
    list.sort_by_key(|e| e.name.to_lowercase());
    Ok(list)
}

/// Safe as a single folder name.
fn valid_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

fn cache_path() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|d| d.join("acp-registry.json"))
}

/// The copy saved the last time the registry was fetched.
pub fn cached() -> Vec<Entry> {
    cache_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| parse(&t).ok()).unwrap_or_default()
}

/// One entry of the saved copy, re-read only when the file changes.
pub fn cached_entry(id: &str, version: &str) -> Option<Entry> {
    static CACHE: std::sync::Mutex<Option<(Option<std::time::SystemTime>, Vec<Entry>)>> = std::sync::Mutex::new(None);
    let mtime = cache_path().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
    let mut cache = CACHE.lock().unwrap();
    if cache.as_ref().is_none_or(|(t, _)| *t != mtime) {
        *cache = Some((mtime, cached()));
    }
    cache.as_ref()?.1.iter().find(|e| e.id == id && e.version == version).cloned()
}

/// The program inside a download, relative to its folder, when it's safe.
pub fn binary_program(b: &Binary) -> Option<String> {
    let cmd = b.cmd.trim_start_matches("./").to_string();
    (!cmd.is_empty() && !cmd.starts_with('/') && !cmd.split(['/', '\\']).any(|p| p == "..")).then_some(cmd)
}

/// The file name a download is saved under.
pub fn archive_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(str::to_string)))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "download".into())
}

/// Fetch the registry (or `GX_ACP_REGISTRY`, a URL or file, for testing)
/// and save a copy for next time.
pub fn fetch() -> Result<Vec<Entry>, String> {
    let source = std::env::var("GX_ACP_REGISTRY").unwrap_or_else(|_| REGISTRY_URL.into());
    let bytes = if source.starts_with("https://") || source.starts_with("http://") {
        let mut resp = http().get(&source).call().map_err(|e| e.to_string())?;
        resp.body_mut().with_config().limit(10 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?
    } else {
        std::fs::read(&source).map_err(|e| format!("{source}: {e}"))?
    };
    let text = String::from_utf8_lossy(&bytes);
    let list = parse(&text)?;
    if let Some(p) = cache_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, text.as_bytes());
    }
    Ok(list)
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).build().into()
}

// ---------- installed agents ----------

/// How to start an installed agent, saved next to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The program: relative to the install folder for downloads and npm
    /// packages, or a bare name like "uvx".
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

impl Receipt {
    /// The program to run, as a path when it lives in `dir`.
    pub fn program(&self, dir: &Path) -> PathBuf {
        if self.cmd.contains('/') || self.cmd.contains('\\') {
            dir.join(&self.cmd)
        } else {
            crate::platform::executable(&self.cmd).unwrap_or_else(|| PathBuf::from(&self.cmd))
        }
    }
}

pub fn agents_dir() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|d| d.join("agents"))
}

/// Every agent installed from the registry, with its folder.
pub fn installed() -> Vec<(Receipt, PathBuf)> {
    let Some(root) = agents_dir() else { return vec![] };
    let Ok(ids) = std::fs::read_dir(&root) else { return vec![] };
    let mut out = Vec::new();
    for id in ids.flatten() {
        let Ok(versions) = std::fs::read_dir(id.path()) else { continue };
        // Normally one version; take the newest complete one.
        let newest = versions
            .flatten()
            .filter(|v| !v.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|v| {
                let dir = v.path();
                let text = std::fs::read_to_string(dir.join(RECEIPT)).ok()?;
                let receipt: Receipt = serde_json::from_str(&text).ok()?;
                let modified = std::fs::metadata(dir.join(RECEIPT)).and_then(|m| m.modified()).ok()?;
                Some((modified, receipt, dir))
            })
            .max_by_key(|(m, _, _)| *m);
        if let Some((_, receipt, dir)) = newest {
            out.push((receipt, dir));
        }
    }
    out.sort_by_key(|(r, _)| r.name.to_lowercase());
    out
}

#[cfg(test)]
pub fn installed_version(id: &str) -> Option<String> {
    installed().into_iter().find(|(r, _)| r.id == id).map(|(r, _)| r.version)
}

/// Remove an installed agent and all its versions.
pub fn remove(id: &str) -> Result<(), String> {
    if !valid_part(id) {
        return Err("Not a valid agent id".into());
    }
    let dir = agents_dir().ok_or("No home folder")?.join(id);
    std::fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't remove {}: {e}", dir.display()))
}

// ---------- install ----------

/// Install an entry, replacing any other version of it. Returns the receipt.
pub fn install(entry: &Entry) -> Result<Receipt, String> {
    if !valid_part(&entry.id) || !valid_part(&entry.version) {
        return Err(format!("\"{}\" has an id or version Vibe can't use", entry.name));
    }
    let method = entry.method().ok_or_else(|| entry.missing().unwrap_or_default())?;
    let root = agents_dir().ok_or("No home folder")?.join(&entry.id);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let final_dir = root.join(&entry.version);
    let partial = root.join(format!(".{}.partial-{}", entry.version, std::process::id()));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial).map_err(|e| e.to_string())?;

    let built = match method {
        Method::Binary => install_binary(entry, &partial),
        Method::Npm => install_npm(entry, &partial),
        Method::Uvx => {
            let p = entry.distribution.uvx.as_ref().ok_or("No uvx package")?;
            let mut args = vec![p.package.clone()];
            args.extend(p.args.iter().cloned());
            Ok(Receipt {
                id: entry.id.clone(),
                name: entry.name.clone(),
                version: entry.version.clone(),
                cmd: "uvx".into(),
                args,
                env: sorted(&p.env),
            })
        }
    };
    let receipt = match built {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(e);
        }
    };
    let text = serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?;
    std::fs::write(partial.join(RECEIPT), text).map_err(|e| e.to_string())?;

    // Swap it in, then clear out older versions and leftovers.
    let _ = std::fs::remove_dir_all(&final_dir);
    std::fs::rename(&partial, &final_dir).map_err(|e| format!("Couldn't finish installing: {e}"))?;
    if let Ok(entries) = std::fs::read_dir(&root) {
        for e in entries.flatten() {
            if e.path() != final_dir {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    Ok(receipt)
}

fn sorted(env: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut v: Vec<_> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    v.sort();
    v
}

fn install_binary(entry: &Entry, dir: &Path) -> Result<Receipt, String> {
    let b = entry.binary().ok_or("No download for this computer")?;
    if !b.archive.starts_with("https://") {
        return Err("The download isn't over https".into());
    }
    let name = archive_name(&b.archive);
    let archive = dir.join(format!(".download-{name}"));
    let digest = download(&b.archive, &archive)?;
    if let Some(want) = &b.sha256 {
        if !digest.eq_ignore_ascii_case(want) {
            return Err(format!("The download of {} didn't match its published checksum, so it wasn't installed", entry.name));
        }
    }
    extract(&archive, &name, dir)?;
    let _ = std::fs::remove_file(&archive);

    let cmd = binary_program(b).ok_or("The agent's program path isn't inside its download")?;
    let program = dir.join(&cmd);
    if !program.is_file() {
        return Err(format!("The download doesn't contain {}", b.cmd));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&program) {
            let mut perms = meta.permissions();
            perms.set_mode(perms.mode() | 0o755);
            let _ = std::fs::set_permissions(&program, perms);
        }
    }
    Ok(Receipt {
        id: entry.id.clone(),
        name: entry.name.clone(),
        version: entry.version.clone(),
        cmd,
        args: b.args.clone(),
        env: sorted(&b.env),
    })
}

/// Stream a URL to a file, returning its sha256 in hex.
fn download(url: &str, to: &Path) -> Result<String, String> {
    let mut resp = http().get(url).call().map_err(|e| format!("Couldn't download: {e}"))?;
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("The download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    file.flush().map_err(|e| e.to_string())?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn extract(archive: &Path, name: &str, dir: &Path) -> Result<(), String> {
    let lower = name.to_lowercase();
    if lower.ends_with(".zip") {
        let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Couldn't open the download: {e}"))?;
        // `extract` refuses paths that would land outside `dir`.
        zip.extract(dir).map_err(|e| format!("Couldn't unpack the download: {e}"))
    } else if [".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar"].iter().any(|s| lower.ends_with(s)) {
        let tar = crate::platform::executable("tar").ok_or("Unpacking this agent needs tar, which isn't installed")?;
        let status = Command::new(tar)
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(dir)
            .status()
            .map_err(|e| format!("Couldn't run tar: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("Couldn't unpack the download".into())
        }
    } else {
        // A bare program rather than an archive.
        std::fs::rename(archive, dir.join(name)).map_err(|e| e.to_string())
    }
}

fn install_npm(entry: &Entry, dir: &Path) -> Result<Receipt, String> {
    let p = entry.distribution.npx.as_ref().ok_or("No npm package")?;
    let npm = crate::platform::executable("npm").ok_or("Needs Node.js (npm), which isn't installed")?;
    let out = Command::new(npm)
        .args(["install", "--no-audit", "--no-fund", "--loglevel=error", "--prefix"])
        .arg(dir)
        .arg(&p.package)
        .output()
        .map_err(|e| format!("Couldn't run npm: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
        return Err(format!("npm couldn't install {}:\n{}", p.package, tail[tail.len().saturating_sub(4)..].join("\n")));
    }
    let bin = npm_bin(dir, &package_name(&p.package))?;
    Ok(Receipt {
        id: entry.id.clone(),
        name: entry.name.clone(),
        version: entry.version.clone(),
        cmd: format!("node_modules/.bin/{bin}"),
        args: p.args.clone(),
        env: sorted(&p.env),
    })
}

/// "@scope/name@1.2.3" → "@scope/name".
fn package_name(spec: &str) -> String {
    match spec[1..].find('@') {
        Some(i) => spec[..i + 1].to_string(),
        None => spec.to_string(),
    }
}

/// Which of the package's programs to run: its only one, or the one named
/// after the package.
fn npm_bin(dir: &Path, package: &str) -> Result<String, String> {
    let manifest = dir.join("node_modules").join(package).join("package.json");
    let text = std::fs::read_to_string(&manifest).map_err(|_| format!("npm didn't install {package}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let short = package.rsplit('/').next().unwrap_or(package).to_string();
    match &v["bin"] {
        serde_json::Value::String(_) => Ok(short),
        serde_json::Value::Object(m) if m.len() == 1 => Ok(m.keys().next().cloned().unwrap_or(short)),
        serde_json::Value::Object(m) if m.contains_key(&short) => Ok(short),
        serde_json::Value::Object(m) => m.keys().next().cloned().ok_or_else(|| format!("{package} has no program to run")),
        _ => Err(format!("{package} has no program to run")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"version": "1.0.0", "agents": [
        {"id": "grok-build", "name": "Grok Build", "version": "1.0.94", "description": "xAI's coding agent",
         "distribution": {"npx": {"package": "@xai-official/grok@1.0.94", "args": ["agent", "stdio"]}}},
        {"id": "cursor", "name": "Cursor", "version": "2026.11.22",
         "distribution": {"binary": {"darwin-aarch64": {"archive": "https://downloads.cursor.com/x.tar.gz", "cmd": "./dist-package/cursor-agent", "args": ["acp"]}}}},
        {"id": "claude-acp", "name": "Claude Agent", "version": "0.113.0", "distribution": {"npx": {"package": "@agentclientprotocol/claude-agent-acp@0.113.0"}}},
        {"id": "../evil", "name": "Bad", "version": "1", "distribution": {}},
        {"name": "No id"}
    ]}"#;

    #[test]
    fn parses_and_skips_bad_entries() {
        let list = parse(SAMPLE).unwrap();
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["claude-acp", "cursor", "grok-build"]);
        assert_eq!(list[0].built_in(), Some("claude"));
        assert_eq!(list[2].distribution.npx.as_ref().unwrap().args, ["agent", "stdio"]);
        assert_eq!(list[1].distribution.binary["darwin-aarch64"].cmd, "./dist-package/cursor-agent");
    }

    #[test]
    fn package_names() {
        assert_eq!(package_name("@xai-official/grok@1.0.94"), "@xai-official/grok");
        assert_eq!(package_name("cline@3.0.76"), "cline");
        assert_eq!(package_name("cline"), "cline");
    }

    #[test]
    fn platform_names_match_registry() {
        let k = platform_key();
        assert!(["darwin-aarch64", "darwin-x86_64", "linux-x86_64", "linux-aarch64", "windows-x86_64", "windows-aarch64"].contains(&k.as_str()), "{k}");
    }

    #[test]
    fn folder_names_are_safe() {
        assert!(valid_part("grok-build") && valid_part("2026.11.22") && valid_part("1.0.0+b1"));
        assert!(!valid_part("..") && !valid_part("a/b") && !valid_part(""));
    }

    #[test]
    fn receipt_programs() {
        let r = Receipt { id: "x".into(), name: "X".into(), version: "1".into(), cmd: "node_modules/.bin/x".into(), args: vec![], env: vec![] };
        assert_eq!(r.program(Path::new("/a")), PathBuf::from("/a/node_modules/.bin/x"));
    }

    /// Installs a real agent from the live registry. Run with
    /// `cargo test registry_live -- --ignored`.
    #[test]
    #[ignore]
    fn registry_live() {
        let list = fetch().unwrap();
        assert!(list.len() > 10);
        let id = std::env::var("GX_TEST_AGENT").unwrap_or_else(|_| "cursor".into());
        let entry = list.iter().find(|e| e.id == id).unwrap();
        let receipt = install(entry).unwrap();
        let dir = agents_dir().unwrap().join(&entry.id).join(&entry.version);
        assert!(receipt.program(&dir).exists());
        assert_eq!(installed_version(&entry.id).as_deref(), Some(entry.version.as_str()));
    }
}

// ---------- panel ----------

use gpui::{div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight};

use crate::{
    acp::Agent,
    extensions::{badge, pill},
    theme::{px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in},
};

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub entries: Vec<Entry>,
    pub loading: bool,
    fetched: bool,
    /// True once the live registry arrived this session.
    pub online: bool,
    /// The entry whose Install was clicked once and waits for a confirm.
    pub confirm: Option<String>,
    pub installing: Option<String>,
    /// The last result, and whether it was a failure.
    pub message: Option<(String, bool)>,
}

impl Gx {
    pub fn open_agent_registry(&mut self, cx: &mut Context<Self>) {
        self.model_menu = false;
        self.open_settings();
        self.agent_reg.open = true;
        self.agent_reg.confirm = None;
        self.agent_reg.message = None;
        if self.agent_reg.entries.is_empty() {
            self.agent_reg.entries = cached();
        }
        if !self.agent_reg.fetched && !self.agent_reg.loading {
            self.agent_reg.loading = true;
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async { fetch() }).await;
                let _ = this.update(cx, |this, cx| {
                    this.agent_reg.loading = false;
                    this.agent_reg.fetched = true;
                    match result {
                        Ok(list) if !list.is_empty() => {
                            this.agent_reg.entries = list;
                            this.agent_reg.online = true;
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if this.agent_reg.entries.is_empty() {
                                this.agent_reg.message = Some((format!("Couldn't reach the ACP registry: {e}"), true));
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn close_agent_registry(&mut self) {
        self.settings = false;
        self.agent_reg.open = false;
    }

    fn install_registry_agent(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.agent_reg.confirm = None;
        self.agent_reg.installing = Some(entry.id.clone());
        self.agent_reg.message = None;
        cx.spawn(async move |this, cx| {
            let name = entry.name.clone();
            let result = cx.background_executor().spawn(async move { install(&entry) }).await;
            let _ = this.update(cx, |this, cx| {
                this.agent_reg.installing = None;
                this.agent_reg.message = Some(match result {
                    Ok(r) => (format!("Installed {} {}. Click Use to switch to it.", r.name, r.version), false),
                    Err(e) => (format!("Couldn't install {name}: {e}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn use_registry_agent(&mut self, id: &str) {
        match Agent::from_id(id) {
            Some(agent) => {
                self.close_agent_registry();
                self.set_agent(agent);
            }
            None => self.agent_reg.message = Some((format!("\"{id}\" isn't installed"), true)),
        }
    }

    fn remove_registry_agent(&mut self, id: &str, name: &str) {
        if self.conv.agent.id() == id {
            if self.busy() {
                self.agent_reg.message = Some((self.wait_message(), true));
                return;
            }
            self.set_agent(Agent::default_agent());
        }
        self.agent_reg.message = Some(match remove(id) {
            Ok(()) => (format!("Removed {name}"), false),
            Err(e) => (e, true),
        });
    }

    pub fn render_agent_registry(&self, cx: &mut Context<Self>) -> AnyElement {
        let width = 620_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let padding = if width < 420. { 16. } else { 24. };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .px(px(padding))
            .h(px(46.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Agents"))
            .child(self.topbar_icon("agents-close", "icons/close.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                this.close_agent_registry();
                cx.notify();
            })));

        let message = self.agent_reg.message.clone().map(|(text, bad)| {
            div()
                .mb_3()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(rgb(HOVER_BG))
                .text_size(px(11.5))
                .line_height(relative(1.45))
                .text_color(rgb(if bad { DANGER } else { BODY }))
                .child(text)
        });
        let note = if self.agent_reg.loading && self.agent_reg.entries.is_empty() {
            "Loading the ACP registry…".to_string()
        } else if self.agent_reg.loading {
            "Checking the ACP registry for updates…".to_string()
        } else if self.agent_reg.online {
            "Coding agents from the ACP registry (agentclientprotocol.com). They run on your computer with your permissions, so install ones you trust.".to_string()
        } else {
            "Showing the saved copy of the ACP registry; the live one couldn't be reached.".to_string()
        };
        let body = div()
            .id("agents-body")
            .min_h_0()
            .overflow_y_scroll()
            .px(px(padding))
            .pt(px(4.))
            .pb(px(20.))
            .children(message)
            .child(div().pb_2().text_size(px(11.)).line_height(relative(1.45)).text_color(rgb(FAINT)).child(note))
            .child(self.render_registry_rows(cx));

        let card = div()
            .id("agents")
            .w(px(width))
            .max_h(gpui::px((self.window_size.1 - 48.).max(0.)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000013))
            .shadow_lg()
            .occlude()
            .text_size(px(11.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_agent_registry();
                cx.notify();
            }))
            .child(header)
            .child(body);
        self.overlay(fade_in(card, "agents-in".into()).into_any_element(), None)
    }

    fn render_registry_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let installed: HashMap<String, String> = installed().into_iter().map(|(r, _)| (r.id, r.version)).collect();
        // Installed agents first, then the rest by name.
        let mut entries: Vec<(usize, &Entry)> = self.agent_reg.entries.iter().enumerate().collect();
        entries.sort_by_key(|(_, e)| (!(installed.contains_key(&e.id) || e.built_in().is_some()), e.name.to_lowercase()));

        let mut col = div().flex().flex_col();
        for (i, e) in entries {
            let i = i as u64;
            let have = installed.get(&e.id);
            let built_in = e.built_in();
            let gx_id = built_in.unwrap_or(e.id.as_str()).to_string();
            let current = self.conv.agent.id() == gx_id && (built_in.is_some() || have.is_some());
            let confirming = self.agent_reg.confirm.as_deref() == Some(e.id.as_str());
            let busy = self.agent_reg.installing.as_deref() == Some(e.id.as_str());
            let missing = if built_in.is_none() && have.is_none() { e.missing() } else { None };

            let mut title = div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child(e.name.clone()))
                .child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child(e.version.clone()));
            if built_in.is_some() {
                title = title.child(badge("built in"));
            } else if have.is_some_and(|v| *v != e.version) {
                title = title.child(badge("update"));
            }
            if !e.authors.is_empty() {
                title = title.child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child(format!("by {}", e.authors.join(", "))));
            }
            if let Some(url) = e.website.clone().or_else(|| e.repository.clone()) {
                title = title.child(
                    div()
                        .id(ElementId::NamedInteger("agent-home".into(), i))
                        .text_size(px(10.5))
                        .text_color(rgb(FAINT))
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .cursor_pointer()
                        .child("site ↗")
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                );
            }
            let detail = match &missing {
                Some(m) => div().text_color(rgb(DANGER)).child(m.clone()),
                None if built_in.is_some() => div().text_color(rgb(FAINT)).child("Comes with Vibe"),
                None => div()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(10.5))
                    .text_color(rgb(if confirming { BODY } else { FAINT }))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(match have {
                        Some(v) => format!("Installed {v} in ~/.gx/agents/{}", e.id),
                        None if confirming => format!("Will install: {}", e.source()),
                        None => e.source(),
                    }),
            };

            let mut controls = div().flex().flex_none().items_center().gap_1();
            if busy {
                controls = controls.child(div().px(px(8.)).text_color(rgb(MUTED)).child("Installing…"));
            } else if current {
                controls = controls.child(div().px(px(8.)).text_color(rgb(MUTED)).child("In use"));
            } else if built_in.is_some() || have.is_some() {
                let id = gx_id.clone();
                controls = controls.child(pill(ElementId::NamedInteger("agent-use".into(), i), "Use", false).text_color(rgb(ACCENT)).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.use_registry_agent(&id);
                        cx.notify();
                    }),
                ));
            }
            if !busy && built_in.is_none() {
                if let Some(v) = have {
                    if *v != e.version && missing.is_none() && e.method().is_some() {
                        let entry = e.clone();
                        controls = controls.child(pill(ElementId::NamedInteger("agent-update".into(), i), "Update", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.install_registry_agent(entry.clone(), cx);
                                cx.notify();
                            }),
                        ));
                    }
                    let (id, name) = (e.id.clone(), e.name.clone());
                    controls = controls.child(pill(ElementId::NamedInteger("agent-remove".into(), i), "Remove", false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.remove_registry_agent(&id, &name);
                            cx.notify();
                        }),
                    ));
                } else if missing.is_none() {
                    let entry = e.clone();
                    controls = controls.child(
                        pill(ElementId::NamedInteger("agent-install".into(), i), if confirming { "Confirm" } else { "Install" }, confirming)
                            .text_color(rgb(ACCENT))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.agent_reg.confirm.as_deref() == Some(entry.id.as_str()) {
                                    this.install_registry_agent(entry.clone(), cx);
                                } else {
                                    this.agent_reg.confirm = Some(entry.id.clone());
                                }
                                cx.notify();
                            })),
                    );
                }
            }

            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(title)
                            .when(!e.description.is_empty(), |d| {
                                d.child(div().text_color(rgb(BODY)).line_height(relative(1.4)).child(e.description.clone()))
                            })
                            .child(detail),
                    )
                    .child(controls),
            );
        }
        col.into_any_element()
    }
}
