//! Best-effort account quota for the selected local agent. Never store credentials.
use std::{collections::HashMap, sync::{Mutex, OnceLock}, time::{Duration, Instant}};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Window { pub label: String, pub left: u8 }
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Reading { Loading, Unavailable, Ready(Vec<Window>) }
struct Entry { reading: Reading, requested: Instant }
static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

pub(crate) fn reading(agent: &str, remote: bool) -> Reading {
    if remote || !matches!(agent, "codex" | "claude") { return Reading::Unavailable; }
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.get(agent).is_none_or(|e| e.requested.elapsed() >= Duration::from_secs(300)) {
        cache.insert(agent.to_string(), Entry { reading: Reading::Loading, requested: Instant::now() });
        let agent = agent.to_string();
        std::thread::spawn(move || {
            let windows = if agent == "codex" { codex() } else { claude() };
            let reading = if windows.is_empty() { Reading::Unavailable } else { Reading::Ready(windows) };
            if let Some(cache) = CACHE.get() {
                if let Some(entry) = cache.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&agent) { entry.reading = reading; }
            }
            crate::wake::poke();
        });
    }
    cache.get(agent).map(|e| e.reading.clone()).unwrap_or(Reading::Unavailable)
}
fn left(used: f64) -> Option<u8> {
    (used.is_finite() && (0. ..=1_000_000.).contains(&used)).then(|| (100. - used).clamp(0., 100.).round() as u8)
}
fn codex_windows(v: &Value) -> Vec<Window> {
    [ ("primary_window", "Session"), ("secondary_window", "Weekly") ].into_iter().filter_map(|(key, fallback)| {
        let w = v.get("rate_limit")?.get(key)?;
        let used = w.get("used_percent")?.as_f64()?;
        let label = match w.get("limit_window_seconds").and_then(Value::as_u64) {
            Some(seconds) if seconds >= 604_800 => "Weekly".to_string(),
            Some(seconds) if seconds >= 3600 && seconds % 3600 == 0 => format!("{}h", seconds / 3600),
            _ => fallback.to_string(),
        };
        Some(Window { label, left: left(used)? })
    }).collect()
}
fn codex() -> Vec<Window> {
    let Some(home) = std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".codex"))) else { return vec![] };
    let Some(auth) = std::fs::read(home.join("auth.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return vec![] };
    let Some(token) = auth.pointer("/tokens/access_token").and_then(Value::as_str).filter(|v| !v.is_empty()) else { return vec![] };
    let Some(account) = auth.pointer("/tokens/account_id").and_then(Value::as_str).filter(|v| !v.is_empty()) else { return vec![] };
    let http: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).max_redirects(0).build().into();
    let result = http.get("https://chatgpt.com/backend-api/wham/usage")
        .header("Authorization", &format!("Bearer {token}"))
        .header("ChatGPT-Account-Id", account).header("Accept", "application/json").call();
    result.ok().and_then(|mut r| r.body_mut().read_to_string().ok())
        .and_then(|s| serde_json::from_str(&s).ok()).map(|v| codex_windows(&v)).unwrap_or_default()
}
fn claude_lines(text: &str) -> Vec<Window> {
    let re = regex::Regex::new(r"(?m)^Current (session|week \(([^)]+)\)):\s*(\d+(?:\.\d+)?)%\s*used\b").unwrap();
    let mut windows = Vec::new();
    for m in re.captures_iter(text) {
        let label = match m.get(2).map(|v| v.as_str()) {
            None => "5h".to_string(), Some("all models") => "Weekly".to_string(), Some(name) => format!("{name} weekly"),
        };
        if let Some(percent) = m.get(3).and_then(|x| x.as_str().parse().ok()).and_then(left) {
            if !windows.iter().any(|w: &Window| w.label == label) { windows.push(Window { label, left: percent }); }
        }
    }
    if !windows.iter().any(|w| w.label == "5h") { return vec![]; }
    windows.sort_by_key(|w| if w.label == "5h" { 0 } else if w.label == "Weekly" { 1 } else { 2 });
    windows
}
fn claude() -> Vec<Window> {
    let executable = which::which("claude").ok().or_else(|| dirs::home_dir().map(|h| h.join(".local/bin/claude")).filter(|p| p.is_file()));
    let Some(executable) = executable else { return vec![] };
    let mut process = match std::process::Command::new(executable)
        .args(["--print", "--no-session-persistence", "--strict-mcp-config", "--setting-sources", "", "--settings", r#"{"disableAllHooks":true}"#, "--tools", "", "--", "/usage"])
        .current_dir(std::env::temp_dir()).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn() {
        Ok(p) => p, Err(_) => return vec![],
    };
    let start = Instant::now();
    loop {
        match process.try_wait() {
            Ok(Some(status)) if status.success() => return process.wait_with_output().ok().map(|o| claude_lines(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default(),
            Ok(Some(_)) | Err(_) => return vec![],
            _ if start.elapsed() >= Duration::from_secs(20) => { let _ = process.kill(); let _ = process.wait(); return vec![]; }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn parse_reported_windows() {
        let v = serde_json::json!({"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000},"secondary_window":{"used_percent":99,"limit_window_seconds":604800}}});
        assert_eq!(codex_windows(&v), vec![Window { label:"5h".into(), left:75 }, Window { label:"Weekly".into(), left:1 }]);
        assert_eq!(claude_lines("Current session: 20% used\nCurrent week (all models): 35% used"), vec![Window { label:"5h".into(), left:80 }, Window { label:"Weekly".into(), left:65 }]);
        assert!(codex_windows(&serde_json::json!({"rate_limit":{"primary_window":{"used_percent":null}}})).is_empty());
    }
}
