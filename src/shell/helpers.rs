//! Small helpers: inbox icons, project lists, labels, cards and hashes.

use super::*;

/// An agent state's icon and its colour.
pub(super) fn inbox_icon(state: &inbox::AgentState) -> (&'static str, u32) {
    use inbox::AgentState as S;
    match state {
        S::NeedsInput | S::NeedsAuth => ("icons/state-ask.svg", AMBER),
        S::Failed(_) => ("icons/state-failed.svg", DANGER),
        S::Starting => ("icons/state-starting.svg", ACCENT),
        S::Working => ("icons/state-working.svg", ACCENT),
        S::Done => ("icons/state-done.svg", GREEN),
        S::Stopped(_) => ("icons/state-stopped.svg", AMBER),
        S::Idle => ("icons/state-idle.svg", MUTED),
    }
}

/// A section's header: a band across the list, tinted with its colour.
pub(super) fn inbox_section(group: inbox::Group, count: usize) -> gpui::Div {
    let (icon, color) = inbox_icon(&match group {
        inbox::Group::NeedsYou => inbox::AgentState::NeedsInput,
        inbox::Group::Working => inbox::AgentState::Working,
        inbox::Group::Finished => inbox::AgentState::Done,
        inbox::Group::Idle => inbox::AgentState::Idle,
    });
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2p5()
        .h(px(32.))
        .px_4()
        .mt(px(2.))
        .bg(rgba(color << 8 | 0x12))
        .text_size(px(12.5))
        .child(line_icon(icon, color))
        .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(group.label()))
        .child(div().text_color(rgb(MUTED)).child(count.to_string()))
}

pub(super) fn load_projects() -> Vec<PathBuf> {
    load_state("projects")
        .and_then(|text| serde_json::from_str::<Vec<PathBuf>>(&text).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

pub(super) fn load_remote_projects() -> HashMap<String, Vec<PathBuf>> {
    load_state("remote-projects")
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(super) fn switcher_label(label: &'static str) -> gpui::Div {
    div().px_2().pt_1().pb_0p5().text_size(px(11.)).font_weight(FontWeight::MEDIUM).text_color(rgb(MUTED)).child(label)
}

pub(super) fn small_button(id: ElementId, label: &str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .text_size(px(11.))
        .text_color(rgb(color))
        .hover(|d| d.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.to_string())
}

/// A switcher footer button: quiet, or `primary` with a soft fill.
pub(super) fn footer_button(id: ElementId, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px_2()
        .rounded_md()
        .text_size(px(12.))
        .text_color(rgb(if primary { INK } else { BODY }))
        .when(primary, |d| d.bg(rgb(HOVER_BG)).font_weight(FontWeight::MEDIUM))
        .hover(move |d| d.text_color(rgb(INK)).bg(rgb(if primary { 0xe8e8eb } else { HOVER_BG })))
        .cursor_pointer()
}

/// Size of a workspace card's picture.
pub(super) const CARD_W: f32 = 232.;
pub(super) const CARD_H: f32 = 146.;

/// A small picture of a workspace: its browser page when that's open,
/// else the latest exchange of its conversation.
pub(super) fn card_preview(g: &Gx) -> AnyElement {
    if g.browser.open {
        if let Some(frame) = g.browser.snapshot() {
            return gpui::img(gpui::ImageSource::Render(frame))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element();
        }
    }
    let mut page = div().size_full().flex().flex_col().gap(px(5.)).px(px(9.)).pt(px(8.)).pb(px(36.)).overflow_hidden();
    let Some(turn) = g.conv.turns.iter().rev().find(|t| !t.prompt.trim().is_empty() || !t.items.is_empty()) else {
        return page
            .items_center()
            .justify_center()
            .pb(px(8.))
            .text_size(px(9.5))
            .text_color(rgb(FAINT))
            .child(match g.conv.status {
                Status::Starting if g.restore_session.is_some() || g.restoring => "Reopening…".to_string(),
                Status::Starting => g.starting_label(),
                _ => g.conv.agent.label().to_string(),
            })
            .into_any_element();
    };
    let clip = |s: &str, n: usize| {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s }
    };
    if !turn.prompt.trim().is_empty() {
        page = page.child(
            div().flex().justify_end().child(
                div()
                    .max_w(px(CARD_W * 0.78))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(rgb(HOVER_BG))
                    .text_size(px(8.))
                    .line_height(px(10.5))
                    .text_color(rgb(INK))
                    .max_h(px(24.))
                    .overflow_hidden()
                    .child(clip(&turn.prompt, 90)),
            ),
        );
    }
    let reply = turn.items.iter().rev().find_map(|i| match i {
        crate::chat::Item::Text { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    });
    let steps = turn.items.iter().filter(|i| matches!(i, crate::chat::Item::Tool(_))).count();
    if let Some(reply) = reply {
        page = page.child(div().text_size(px(8.)).line_height(px(11.)).text_color(rgb(BODY)).overflow_hidden().child(clip(&reply, 260)));
    } else if steps > 0 {
        page = page.child(div().text_size(px(8.)).text_color(rgb(MUTED)).child(format!("{steps} step{}", if steps == 1 { "" } else { "s" })));
    }
    page.into_any_element()
}

/// One or two letters for a workspace's badge, from its project's name
/// (the title's "project › task" or "host · folder"): "gx" → "Gx", "my-app" → "MA".
pub(super) fn monogram(place: &str, path: &Path) -> String {
    let name = place.split(" › ").next().map(|s| s.rsplit(" · ").next().unwrap_or(s)).filter(|s| !s.is_empty());
    let name = name.map(str::to_string).unwrap_or_else(|| folder_name(path));
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => "•".into(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    let mut out = letters.to_uppercase();
    if words.len() == 1 && out.chars().count() == 2 {
        // "gx" → "Gx": a single word reads better with one capital.
        let mut c = out.chars();
        out = c.next().into_iter().collect::<String>() + &c.as_str().to_lowercase();
    }
    out
}

pub(super) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(super) fn folder_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// What the title bar shows for a folder: "project" or "project › task".
pub fn place_label(path: &Path) -> String {
    if !path.is_dir() || path == Path::new("/") {
        return String::new();
    }
    if crate::blank_workspace::is_managed(path) {
        return "Blank workspace".into();
    }
    let project = project_of(path);
    if project == path {
        folder_name(path)
    } else {
        format!("{} › {}", folder_name(&project), folder_name(path))
    }
}

pub(super) fn same_machine(a: Option<&crate::remote::Host>, b: Option<&crate::remote::Host>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.target() == b.target(),
        _ => false,
    }
}

pub fn workspace_label(path: &Path, machine: Option<&crate::remote::Host>) -> String {
    match machine {
        Some(host) => format!("{} · {}", host.target(), folder_name(path)),
        None => place_label(path),
    }
}

pub(super) fn base36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut s = Vec::new();
    loop {
        s.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

pub(super) fn hash(s: &str) -> u64 {
    // FNV-1a: stable across runs, unlike std's hasher.
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}
