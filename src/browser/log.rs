//! The console and network log the agent reads.

use super::*;

/// The most console lines and requests a tab keeps.
pub(super) const LOG_KEEP: usize = 300;

pub(super) struct LogLine {
    pub(super) seq: u64,
    /// error, warning, info, log or debug.
    pub(super) level: &'static str,
    pub(super) text: String,
    /// Where it came from: console, exception, network, security…
    pub(super) source: String,
}

pub(super) struct Request {
    pub(super) seq: u64,
    /// The page's own number for a fetch or XMLHttpRequest, whose body it
    /// keeps; 0 for other resources.
    pub(super) id: u64,
    pub(super) document: u64,
    pub(super) method: String,
    pub(super) url: String,
    pub(super) kind: String,
    pub(super) status: Option<i64>,
    pub(super) mime: String,
    /// Why it failed, for requests that never got a response.
    pub(super) error: Option<String>,
    pub(super) ms: Option<f64>,
    pub(super) bytes: Option<f64>,
}

impl Request {
    pub(super) fn failed(&self) -> bool {
        self.error.is_some() || self.status.is_some_and(|s| s >= 400)
    }

    pub(super) fn done(&self) -> bool {
        self.status.is_some() || self.error.is_some() || self.ms.is_some()
    }

    pub(super) fn line(&self) -> String {
        let outcome = match (&self.error, self.status) {
            (Some(e), _) => format!("FAILED {e}"),
            (None, Some(s)) => s.to_string(),
            (None, None) if self.ms.is_some() => "done".into(),
            (None, None) => "pending".into(),
        };
        let mut line = format!("#{} {} {} → {}", self.seq, self.method, cut(&self.url, 160), outcome);
        if !self.kind.is_empty() {
            line.push_str(&format!(" [{}]", self.kind));
        }
        if let Some(ms) = self.ms {
            line.push_str(&format!(" {ms:.0} ms"));
        }
        if let Some(b) = self.bytes.filter(|b| *b > 0.0) {
            line.push_str(&format!(" {}", human_bytes(b)));
        }
        line
    }
}

pub(super) fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

pub(super) fn human_bytes(b: f64) -> String {
    if b < 1024.0 { format!("{b:.0} B") } else if b < 1024.0 * 1024.0 { format!("{:.1} KB", b / 1024.0) } else { format!("{:.1} MB", b / 1024.0 / 1024.0) }
}

pub(super) fn push_log(tab: &mut Tab, level: &'static str, source: &str, text: String) {
    if level == "error" {
        if tab.page_errors.last() != Some(&text) {
            tab.page_errors.push(cut(&text, 2000));
        }
        let extra = tab.page_errors.len().saturating_sub(20);
        tab.page_errors.drain(..extra);
    }
    tab.next_seq += 1;
    tab.console.push_back(LogLine { seq: tab.next_seq, level, text, source: source.to_string() });
    while tab.console.len() > LOG_KEEP {
        tab.console.pop_front();
    }
}

/// A request the page script reported: one starting, one ending, or a
/// finished resource (a script, image, stylesheet, the document itself).
pub(super) fn record_request(tab: &mut Tab, m: &Value) {
    let num = |k: &str| m[k].as_f64();
    let text = |k: &str| m[k].as_str().unwrap_or_default().to_string();
    match m["ph"].as_str().unwrap_or_default() {
        "end" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let document = tab.document;
            let Some(q) = tab.network.iter_mut().rev().find(|q| q.id == id && q.document == document) else { return };
            q.status = m["status"].as_i64().filter(|s| *s > 0);
            q.mime = text("mime");
            q.error = m["error"].as_str().map(str::to_string);
            q.ms = num("ms");
            q.bytes = num("bytes");
            return;
        }
        "start" | "res" => {}
        _ => return,
    }
    let url = text("url");
    if url.is_empty() || url.starts_with("data:") || url.starts_with("blob:") {
        return;
    }
    tab.next_seq += 1;
    let finished = m["ph"] == "res";
    tab.network.push_back(Request {
        seq: tab.next_seq,
        id: if finished { 0 } else { m["id"].as_u64().unwrap_or(0) },
        document: tab.document,
        method: m["method"].as_str().unwrap_or("GET").to_string(),
        url,
        kind: text("type"),
        status: m["status"].as_i64().filter(|s| *s > 0),
        mime: String::new(),
        error: None,
        ms: if finished { num("ms") } else { None },
        bytes: if finished { num("bytes") } else { None },
    });
    while tab.network.len() > LOG_KEEP {
        tab.network.pop_front();
    }
}
