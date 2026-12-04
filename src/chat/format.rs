//! Text helpers for the view: previews, quotes, relative times. Tool and
//! model helpers live in `engine::format`.

pub(crate) use crate::engine::format::*;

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

pub(crate) fn history_timestamp(value: &str) -> Option<i64> {
    value.parse().ok().or_else(|| {
        let (date, time) = value.split_once('T')?;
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
    })
}

/// "2026-11-24T09:15:00Z" → "3h ago". Falls back to the date.
pub(crate) fn relative_time(iso: &str) -> String {
    let Some(then) = history_timestamp(iso) else { return iso.split('T').next().unwrap_or(iso).to_string() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(then);
    let secs = (now - then).max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        86400..=604799 => format!("{}d ago", secs / 86400),
        _ if iso.contains('T') => iso.split('T').next().unwrap_or(iso).to_string(),
        _ => format!("{}d ago", secs / 86400),
    }
}
