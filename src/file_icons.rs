//! File-type icons from VS Code's Seti theme: a glyph in the bundled `seti`
//! font, coloured per language.

use std::{collections::HashMap, sync::OnceLock};

use gpui::{div, prelude::*, Rgba};

use crate::theme::{self, px};

#[path = "file_icons_table.rs"]
mod table;

pub const FONT: &[u8] = include_bytes!("../assets/seti.ttf");

struct Maps {
    names: HashMap<&'static str, (u32, u32)>,
    exts: HashMap<&'static str, (u32, u32)>,
}

fn maps() -> &'static Maps {
    static MAPS: OnceLock<Maps> = OnceLock::new();
    MAPS.get_or_init(|| Maps { names: table::NAMES.iter().copied().collect(), exts: table::EXTENSIONS.iter().copied().collect() })
}

/// Glyph and colour for a file name, trying the whole name, then the longest
/// compound extension (`d.ts` before `ts`).
fn lookup(name: &str) -> (u32, u32) {
    let lower = name.to_lowercase();
    let m = maps();
    if let Some(v) = m.names.get(lower.as_str()) {
        return *v;
    }
    for (i, c) in lower.char_indices() {
        if c == '.' {
            if let Some(v) = m.exts.get(&lower[i + 1..]) {
                return *v;
            }
        }
    }
    table::DEFAULT
}

/// Seti's colours are tuned for dark backgrounds; deepen them a little on light.
fn tint(c: u32) -> Rgba {
    if theme::is_dark() {
        return gpui::rgb(c);
    }
    let f = |s: u32| ((s as f32) * 0.82) as u32;
    gpui::rgb(f(c >> 16 & 0xff) << 16 | f(c >> 8 & 0xff) << 8 | f(c & 0xff))
}

/// The glyph and colour for a file name, for drawing it yourself.
pub fn glyph(name: &str) -> (char, Rgba) {
    let (g, c) = lookup(name);
    (char::from_u32(g).unwrap_or(' '), tint(c))
}

pub fn icon(name: &str) -> gpui::Div {
    let (glyph, color) = lookup(name);
    div()
        .w(px(16.))
        .flex_none()
        .flex()
        .justify_center()
        .font_family("seti")
        .text_size(px(17.))
        .line_height(px(16.))
        .text_color(tint(color))
        .child(char::from_u32(glyph).unwrap_or(' ').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_icons() {
        assert_eq!(lookup("main.rs"), lookup("lib.rs"));
        assert_ne!(lookup("main.rs"), table::DEFAULT);
        assert_ne!(lookup("Cargo.toml"), table::DEFAULT);
        assert_eq!(lookup("weird.unknownext"), table::DEFAULT);
    }
}
