//! Turning what agents send into what a conversation shows: tool titles
//! and details, edits, model lists.

use serde_json::Value;

use super::model::ModelOption;

pub fn push_model(models: &mut Vec<ModelOption>, m: &Value, group: Option<String>) {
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

pub fn describe_tool(title: &str, raw: &Value) -> String {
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

pub fn edit_from_input(name: &str, raw: &Value) -> Option<(String, String, String)> {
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

pub fn summarize_input(input: &Value) -> Vec<String> {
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

pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}
