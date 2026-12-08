//! Light and dark appearance, and text size.
//!
//! The UI is written with light-mode hex colours and point sizes. `rgb`,
//! `rgba` and `px` here stand in for gpui's: they map each light colour to
//! its dark counterpart and scale sizes by the zoom level, so every view
//! follows the theme without carrying it around.

use std::{cell::{Cell, RefCell}, collections::HashMap};

use gpui::{Pixels, Rgba};

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(false) };
    static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    static THEMED_COLORS: RefCell<HashMap<u32, u32>> = RefCell::new(HashMap::new());
    static ZOOM: Cell<f32> = const { Cell::new(1.0) };
    static COLUMNS: Cell<(f32, f32)> = const { Cell::new((580., 220.)) };
}

/// Widths of the reading column and the notes margin beside it, in
/// unscaled points. They narrow when a side panel takes room.
pub fn set_columns(content: f32, margin: f32) {
    COLUMNS.with(|c| c.set((content, margin)));
}

pub fn content_w() -> f32 {
    COLUMNS.with(Cell::get).0
}

pub fn margin_w() -> f32 {
    COLUMNS.with(Cell::get).1
}

/// A theme drawn from three colours. Every grey in the light-mode palette is
/// placed between `bg` (white) and `fg` (ink) by its lightness, the accent
/// blue becomes `accent`, and other colours take their light or dark form.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Palette {
    pub bg: u32,
    pub fg: u32,
    pub accent: u32,
}

impl Palette {
    pub fn is_dark(&self) -> bool {
        luminance(self.bg) < 0.45
    }

    pub fn get(&self, slot: usize) -> u32 {
        [self.bg, self.fg, self.accent][slot.min(2)]
    }

    pub fn set(&mut self, slot: usize, c: u32) {
        match slot {
            0 => self.bg = c,
            1 => self.fg = c,
            _ => self.accent = c,
        }
    }

    /// `rrggbb,rrggbb,rrggbb`, as saved in ~/.gx/theme_custom.
    pub fn encode(&self) -> String {
        format!("{},{},{}", hex(self.bg), hex(self.fg), hex(self.accent))
    }

    pub fn decode(s: &str) -> Option<Palette> {
        let mut it = s.trim().split(',').map(parse_hex);
        Some(Palette { bg: it.next()??, fg: it.next()??, accent: it.next()?? })
    }
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub palette: Palette,
}

pub const PRESETS: [Preset; 15] = [
    Preset { id: "paper", name: "Paper", palette: Palette { bg: 0xf5efe3, fg: 0x3a3128, accent: 0xc0612b } },
    Preset { id: "mist", name: "Mist", palette: Palette { bg: 0xedf1f5, fg: 0x1e2833, accent: 0x2f74d0 } },
    Preset { id: "rose", name: "Rose", palette: Palette { bg: 0xfaf1f2, fg: 0x3b2a2f, accent: 0xcf3f68 } },
    Preset { id: "midnight", name: "Midnight", palette: Palette { bg: 0x0e1320, fg: 0xd9e0ee, accent: 0x6aa4ff } },
    Preset { id: "graphite", name: "Graphite", palette: Palette { bg: 0x1a1a1a, fg: 0xe4e4e4, accent: 0xf2a33a } },
    Preset { id: "forest", name: "Forest", palette: Palette { bg: 0x111d17, fg: 0xd5e4d9, accent: 0x58cf94 } },
    Preset { id: "dusk", name: "Dusk", palette: Palette { bg: 0x1c1828, fg: 0xe2dcf0, accent: 0xb996ff } },
    Preset { id: "linen", name: "Linen", palette: Palette { bg: 0xf8f4eb, fg: 0x343a46, accent: 0x008da3 } },
    Preset { id: "mint", name: "Mint", palette: Palette { bg: 0xeff8f4, fg: 0x29443d, accent: 0x008c70 } },
    Preset { id: "buttercream", name: "Buttercream", palette: Palette { bg: 0xfaf0d8, fg: 0x504033, accent: 0xc6532d } },
    Preset { id: "lavender", name: "Lavender", palette: Palette { bg: 0xf4f0fa, fg: 0x403650, accent: 0x8055bd } },
    Preset { id: "noir", name: "Noir", palette: Palette { bg: 0x101012, fg: 0xf0f0f0, accent: 0xef3945 } },
    Preset { id: "sonoran", name: "Sonoran", palette: Palette { bg: 0x1c1715, fg: 0xe7d8c6, accent: 0xeca754 } },
    Preset { id: "ocean", name: "Ocean", palette: Palette { bg: 0x17232e, fg: 0xdce9ee, accent: 0x57c4d8 } },
    Preset { id: "ember", name: "Ember", palette: Palette { bg: 0x281b20, fg: 0xf0dfe0, accent: 0xef8793 } },
];

/// A starting point for the custom theme before the user picks anything.
pub const DEFAULT_CUSTOM: Palette = Palette { bg: 0x101418, fg: 0xe8ecef, accent: 0x3ddc97 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Appearance {
    System,
    Light,
    Dark,
    Preset(usize),
    Custom,
}

impl Appearance {
    pub fn all() -> Vec<Appearance> {
        let mut v = vec![Appearance::System, Appearance::Light, Appearance::Dark];
        v.extend((0..PRESETS.len()).map(Appearance::Preset));
        v.push(Appearance::Custom);
        v
    }

    pub fn id(self) -> String {
        match self {
            Appearance::System => "system".into(),
            Appearance::Light => "light".into(),
            Appearance::Dark => "dark".into(),
            Appearance::Preset(i) => PRESETS[i.min(PRESETS.len() - 1)].id.into(),
            Appearance::Custom => "custom".into(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
            Appearance::Preset(i) => PRESETS[i.min(PRESETS.len() - 1)].name,
            Appearance::Custom => "Custom",
        }
    }

    pub fn from_id(id: &str) -> Appearance {
        match id.trim() {
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            "custom" => Appearance::Custom,
            other => PRESETS.iter().position(|p| p.id == other).map(Appearance::Preset).unwrap_or(Appearance::System),
        }
    }

    pub fn next(self) -> Appearance {
        let all = Appearance::all();
        let i = all.iter().position(|a| *a == self).unwrap_or(0);
        all[(i + 1) % all.len()]
    }
}

pub fn set_dark(dark: bool) {
    DARK.with(|d| d.set(dark));
}

pub fn is_dark() -> bool {
    DARK.with(Cell::get)
}

/// Use a three-colour theme, or `None` for the built-in light and dark.
pub fn set_palette(p: Option<Palette>) {
    PALETTE.with(|c| {
        if c.get() != p {
            c.set(p);
            THEMED_COLORS.with(|colors| colors.borrow_mut().clear());
        }
    });
    if let Some(p) = p {
        set_dark(p.is_dark());
    }
}

pub fn palette() -> Option<Palette> {
    PALETTE.with(Cell::get)
}

pub const ZOOM_STEPS: [f32; 16] = [0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7, 1.8, 1.9, 2.0];

pub fn clamp_zoom(z: f32) -> f32 {
    if z.is_finite() { z.clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]) } else { 1.0 }
}

pub fn set_zoom(z: f32) {
    ZOOM.with(|c| c.set(clamp_zoom(z)));
}

pub fn zoom() -> f32 {
    ZOOM.with(Cell::get)
}

/// The next zoom step up or down from the current one.
pub fn step_zoom(z: f32, up: bool) -> f32 {
    if up {
        ZOOM_STEPS.iter().copied().find(|s| *s > z + 0.001).unwrap_or(z)
    } else {
        ZOOM_STEPS.iter().rev().copied().find(|s| *s < z - 0.001).unwrap_or(z)
    }
}

/// A size in light-mode points, scaled by the zoom level.
pub fn px(v: f32) -> Pixels {
    gpui::px(v * zoom())
}

pub fn rgb(c: u32) -> Rgba {
    if let Some(p) = palette() {
        return gpui::rgb(cached_themed(p, c));
    }
    gpui::rgb(if is_dark() { dark(c) } else { c })
}

/// `0xRRGGBBAA`. Translucent black overlays become translucent white.
pub fn rgba(c: u32) -> Rgba {
    if let Some(p) = palette() {
        let mapped = match c >> 8 {
            0x000000 => p.fg,
            0xffffff => p.bg,
            color => cached_themed(p, color),
        };
        return gpui::rgba(mapped << 8 | (c & 0xff));
    }
    if !is_dark() {
        return gpui::rgba(c);
    }
    let alpha = c & 0xff;
    let color = c >> 8;
    let mapped = match color {
        0x000000 => 0xffffff,
        0xffffff => 0x232326,
        0xfcfcfd => 0x1f1f22,
        _ => dark(color),
    };
    gpui::rgba(mapped << 8 | alpha)
}

fn cached_themed(p: Palette, color: u32) -> u32 {
    THEMED_COLORS.with(|colors| {
        let mut colors = colors.borrow_mut();
        *colors.entry(color).or_insert_with(|| themed(p, color))
    })
}

/// The dark-mode colour for a light-mode one: hand-picked for the palette,
/// otherwise the same hue with lightness flipped.
pub fn dark(c: u32) -> u32 {
    match c {
        0xffffff => 0x161618, // page
        0x1d1d1f => 0xf2f2f4, // ink
        0x3a3a3c => 0xd4d4d8, // body
        0x2c2c30 => 0xe0e0e4,
        0x8a8a8e => 0x8e8e94, // muted
        0xc7c7cc => 0x55555b, // faint
        0xa5a5aa => 0x76767c,
        0xb0b0b5 => 0x6e6e74,
        0xa0a0a4 => 0x7a7a80,
        0xd4d4d8 => 0x4a4a50,
        0xc4c4c9 => 0x5c5c62, // placeholder
        0x6b6b70 => 0xa4a4aa,
        0x7a7a7f => 0x9a9aa0,
        0x4a6cf7 => 0x7b93ff, // accent
        0xe2f86b => 0x4b5a12, // highlight
        0xf2f2f4 => 0x2a2a2e, // hover
        0xf6f6f7 => 0x262629,
        0xf5f5f7 => 0x2a2a2e,
        0xf7f7f8 => 0x1f1f22, // code
        0xf9f9fa => 0x1e1e21,
        0xfafafb => 0x1e1e21,
        0xefeff2 => 0x2c2c30,
        0xebebed => 0x2e2e32,
        0xe3e3e6 => 0x3a3a3f,
        0xe6e6e9 => 0x38383d,
        0xe9e9ec => 0x343439,
        0xdedee2 => 0x3c3c41,
        0xcfcfd4 => 0x55555b,
        0xf0f0f2 => 0x29292d,
        0xc0392b => 0xff6b5e, // danger
        0x9fb59f => 0x6f9a6f,
        0x2d6a3e => 0x7fd093, // diff added
        0x9b2c2c => 0xff8a8a, // diff removed
        0x8e3ab8 => 0xc792ea, // code keyword
        0x2f7d32 => 0x9ccc65, // code string
        0xb5541c => 0xf0a35e, // code number
        0x2b6cb0 => 0x82aaff, // code type
        _ => flip_lightness(c),
    }
}

/// A light-mode colour in a three-colour theme.
pub fn themed(p: Palette, c: u32) -> u32 {
    let index = match c { 0x8e3ab8 => Some(0), 0x2f7d32 => Some(1), 0xb5541c => Some(2), 0x2b6cb0 => Some(3), _ => None };
    if let Some(i) = index {
        if let Some(colors) = preset_syntax(p) { return colors[i]; }
    }
    if c == 0x4a6cf7 {
        return p.accent;
    }
    if c == 0xe2f86b {
        return mix(p.bg, p.accent, 0.32);
    }
    let (r, g, b) = (c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff);
    if r.max(g).max(b) - r.min(g).min(b) <= 14 {
        // White is the page and #1d1d1f the ink; greys fall in between.
        let l = (r + g + b) as f32 / 3. / 255.;
        let t = ((1. - l) / (1. - 0.115)).clamp(0., 1.);
        return mix(p.bg, p.fg, t);
    }
    if p.is_dark() {
        dark(c)
    } else {
        c
    }
}

/// Coordinated keyword, string, number and type colours for built-in themes.
pub fn preset_syntax(p: Palette) -> Option<[u32; 4]> {
    let id = PRESETS.iter().find(|preset| preset.palette == p)?.id;
    Some(match id {
        "paper" | "buttercream" | "linen" => [0x945b9b, 0x628638, 0xb46925, 0x327ca8],
        "mist" | "mint" | "lavender" | "rose" => [0x9256a2, 0x43865d, 0xb66a2d, 0x347bae],
        "forest" | "ocean" => [0xc794d8, 0x85c99c, 0xe7ae6c, 0x7db8e0],
        "noir" | "ember" => [0xd79fdb, 0x9bd491, 0xe6b96e, 0x88b7e7],
        _ => [0xc4a2e8, 0xa8c97b, 0xe5ad68, 0x8db7e9],
    })
}

/// `a` moved toward `b` by `t`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| -> u32 {
        let (x, y) = ((a >> s & 0xff) as f32, (b >> s & 0xff) as f32);
        ((x + (y - x) * t).round().clamp(0., 255.) as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Relative lightness, 0 black to 1 white.
pub fn luminance(c: u32) -> f32 {
    let (r, g, b) = ((c >> 16 & 0xff) as f32, (c >> 8 & 0xff) as f32, (c & 0xff) as f32);
    (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.
}

pub fn hex(c: u32) -> String {
    format!("{:06x}", c & 0xffffff)
}

/// `#rgb`, `rgb`, `#rrggbb` or `rrggbb`.
pub fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        6 => u32::from_str_radix(s, 16).ok(),
        3 => {
            let v = u32::from_str_radix(s, 16).ok()?;
            let (r, g, b) = (v >> 8 & 0xf, v >> 4 & 0xf, v & 0xf);
            Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
        }
        _ => None,
    }
}

/// Hue (0–1), saturation and value for the colour picker.
pub fn to_hsv(c: u32) -> (f32, f32, f32) {
    let (r, g, b) = ((c >> 16 & 0xff) as f32 / 255., (c >> 8 & 0xff) as f32 / 255., (c & 0xff) as f32 / 255.);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0. {
        0.
    } else if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    (h / 6., if max == 0. { 0. } else { d / max }, max)
}

pub fn from_hsv(h: f32, s: f32, v: f32) -> u32 {
    let h = h.rem_euclid(1.) * 6.;
    let c = v * s;
    let x = c * (1. - (h % 2. - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = v - c;
    let byte = |x: f32| ((x + m).clamp(0., 1.) * 255.).round() as u32;
    byte(r) << 16 | byte(g) << 8 | byte(b)
}

/// Ease-out with a slight overshoot: things arrive, swing a hair past, and settle.
pub fn swing(t: f32) -> f32 {
    let t = t.clamp(0., 1.) - 1.;
    let c = 1.15;
    1. + (c + 1.) * t * t * t + c * t * t
}

fn flip_lightness(c: u32) -> u32 {
    let (r, g, b) = ((c >> 16 & 0xff) as f32 / 255., (c >> 8 & 0xff) as f32 / 255., (c & 0xff) as f32 / 255.);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.;
    let d = max - min;
    let (h, s) = if d == 0. {
        (0., 0.)
    } else {
        let s = if l > 0.5 { d / (2. - max - min) } else { d / (max + min) };
        let h = if max == r {
            (g - b) / d + if g < b { 6. } else { 0. }
        } else if max == g {
            (b - r) / d + 2.
        } else {
            (r - g) / d + 4.
        };
        (h / 6., s)
    };
    // Dark text on light becomes light text on dark, a little softened.
    let l2 = (1. - l) * 0.92 + 0.04;
    let to = |p: f32, q: f32, mut t: f32| {
        if t < 0. {
            t += 1.
        }
        if t > 1. {
            t -= 1.
        }
        if t < 1. / 6. {
            p + (q - p) * 6. * t
        } else if t < 0.5 {
            q
        } else if t < 2. / 3. {
            p + (q - p) * (2. / 3. - t) * 6.
        } else {
            p
        }
    };
    let (r, g, b) = if s == 0. {
        (l2, l2, l2)
    } else {
        let q = if l2 < 0.5 { l2 * (1. + s) } else { l2 + s - l2 * s };
        let p = 2. * l2 - q;
        (to(p, q, h + 1. / 3.), to(p, q, h), to(p, q, h - 1. / 3.))
    };
    let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u32;
    byte(r) << 16 | byte(g) << 8 | byte(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_flips_lightness() {
        let black = flip_lightness(0x000000);
        let white = flip_lightness(0xffffff);
        assert!(black > 0xe0e0e0, "black should become light: {black:06x}");
        assert!(white < 0x202020, "white should become dark: {white:06x}");
    }

    #[test]
    fn themes_round_trip() {
        let p = Palette { bg: 0x101418, fg: 0xe8ecef, accent: 0x3ddc97 };
        assert_eq!(Palette::decode(&p.encode()), Some(p));
        assert_eq!(themed(p, 0xffffff), p.bg);
        assert_eq!(themed(p, 0x1d1d1f), p.fg);
        assert_eq!(themed(p, 0x4a6cf7), p.accent);
        assert_eq!(parse_hex("#fa0"), Some(0xffaa00));
        for c in [0xff0000, 0x3ddc97, 0x123456, 0xffffff, 0] {
            let (h, s, v) = to_hsv(c);
            assert_eq!(from_hsv(h, s, v), c);
        }
        for a in Appearance::all() {
            assert_eq!(Appearance::from_id(&a.id()), a);
        }
        assert!(swing(0.7) > 1.0 && swing(1.0) == 1.0);
    }

    #[test]
    fn color_cache_tracks_palette_changes() {
        let first = DEFAULT_CUSTOM;
        let second = Palette { bg: 0xffffff, ..first };
        set_palette(Some(first));
        assert_eq!(cached_themed(first, 0xffffff), first.bg);
        set_palette(Some(second));
        assert_eq!(cached_themed(second, 0xffffff), second.bg);
        set_palette(None);
    }

    #[test]
    fn zoom_steps() {
        set_zoom(1.0);
        assert_eq!(step_zoom(1.0, true), 1.1);
        assert_eq!(step_zoom(1.0, false), 0.9);
        assert_eq!(step_zoom(0.5, false), 0.5);
        assert_eq!(step_zoom(2.0, true), 2.0);
        assert_eq!(clamp_zoom(0.1), 0.5);
        assert_eq!(clamp_zoom(3.0), 2.0);
        assert_eq!(clamp_zoom(f32::NAN), 1.0);
        set_zoom(1.0);
    }
}
