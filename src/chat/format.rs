//! Text helpers: previews, tool descriptions, model lists, relative times.

use super::*;

/// One paragraph of plain text from a markdown reply, for previews.
pub(crate) fn preview_text(md: &str) -> String {
    let mut out = String::new();
    for line in md.lines() {
        let l = line.trim().trim_start_matches(['#', '>', '-', '*', ' ']);
        if l.is_empty() || l.starts_with("```") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&l.replace("**", "").replace('`', ""));
        if out.len() > 400 {
            break;
        }
    }
    out
}

/// The message an agent gets: the quoted text, then what was typed.
pub(crate) fn quoted_prompt(quote: &str, latest: bool, text: &str) -> String {
    let from = if latest { "your last reply" } else { "our conversation" };
    let quote = quote.lines().map(|l| format!("> {l}").trim_end().to_string()).collect::<Vec<_>>().join("\n");
    format!("About this part of {from}:\n\n{quote}\n\n{text}")
}

pub(crate) fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(crate) fn push_model(models: &mut Vec<ModelOption>, m: &Value, group: Option<String>) {
    if let Some(value) = m["value"].as_str() {
        let mut name = m["name"].as_str().unwrap_or(value).to_string();
        let mut group = group;
        // fx names models by their id ("anthropic/claude-sonnet-5.5"): group by provider.
        if group.is_none() {
            if let Some((provider, rest)) = name.split_once('/') {
                group = Some(provider.to_string());
                name = rest.to_string();
            }
        }
        models.push(ModelOption { value: value.to_string(), name, group });
    }
    // Keep each provider's models together.
    models.sort_by(|a, b| a.group.cmp(&b.group));
}

/// macOS refuses to run a half-written binary ("Malformed Mach-o", error
/// -88), which is what npx leaves behind when a download is cut short.
pub(crate) fn damaged_download_hint(msg: &str) -> String {
    if msg.contains("error -88") || msg.contains("Malformed Mach-o") || msg.contains("EBADMACHO") {
        "\n\nA program the agent downloaded is damaged, likely from an interrupted first start. \
         Delete the folder ~/.npm/_npx (npx downloads it again), then click Try again."
            .into()
    } else {
        String::new()
    }
}

pub(crate) fn describe_tool(title: &str, raw: &Value) -> String {
    // Claude Code describes each command in plain words ("Find the key
    // bindings"), and puts the command itself in the title. Lead with the words.
    if let Some(d) = ["description", "command_description"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        return clip(d.lines().next().unwrap_or_default(), 90);
    }
    // A title can be a whole multi-line command: keep its first line.
    let first = clip(title.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim(), 90);
    // OpenCode names tools in lowercase ("read", "edit"); leave commands as typed.
    let title = if first.contains(' ') {
        first
    } else {
        let mut chars = first.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    };
    let title = title.as_str();
    let target = ["path", "file_path", "filePath", "command", "cmd", "pattern", "query", "url"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_str))
        .map(|s| clip(s.lines().next().unwrap_or_default(), 70));
    match target {
        Some(t) if !title.contains(&t) => format!("{title} {t}"),
        _ => title.to_string(),
    }
}

pub(crate) fn edit_from_input(name: &str, raw: &Value) -> Option<(String, String, String)> {
    let path = raw.get("path").or(raw.get("file_path")).or(raw.get("filePath"))?.as_str()?.to_string();
    let s = |k: &str| raw.get(k).and_then(Value::as_str).map(str::to_string);
    let old = s("old_string").or(s("old_text")).or(s("oldString"));
    let new = s("new_string").or(s("new_text")).or(s("newString"));
    if let (Some(old), Some(new)) = (old, new) {
        return Some((path, old, new));
    }
    if name.contains("write") {
        return Some((path, String::new(), s("content")?));
    }
    None
}

pub(crate) fn summarize_input(input: &Value) -> Vec<String> {
    let Some(obj) = input.as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for key in ["command", "cmd", "path", "file_path", "pattern", "query", "url", "description"] {
        if let Some(v) = obj.get(key).and_then(Value::as_str) {
            let is_cmd = key == "command" || key == "cmd";
            let max = if is_cmd { 40 } else { 4 };
            for (i, line) in v.lines().take(max).enumerate() {
                let prefix = if is_cmd && i == 0 { "$ " } else if is_cmd { "  " } else { "" };
                out.push(format!("{prefix}{}", clip(line, 140)));
            }
            if is_cmd && v.lines().count() > max {
                out.push(format!("  … {} more lines", v.lines().count() - max));
            }
        }
    }
    out
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// "2026-11-24T09:15:00Z" → "3h ago". Falls back to the date.
pub(crate) fn relative_time(iso: &str) -> String {
    let parse = || -> Option<i64> {
        let (date, time) = iso.split_once('T')?;
        let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
        let (y, m, day) = (d.next()??, d.next()??, d.next()??);
        let mut t = time.trim_end_matches('Z').split([':', '.', '+']).map(|x| x.parse::<i64>().ok());
        let (h, mi, s) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
        // Days from civil (Howard Hinnant).
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + s)
    };
    let Some(then) = parse() else { return iso.split('T').next().unwrap_or(iso).to_string() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(then);
    let secs = (now - then).max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        86400..=604799 => format!("{}d ago", secs / 86400),
        _ => iso.split('T').next().unwrap_or(iso).to_string(),
    }
}
