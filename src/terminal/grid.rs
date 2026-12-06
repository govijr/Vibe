//! Drawing the grid: rows, colours, pictures and mouse encoding.

use super::*;

/// Alacritty keeps a whole-row offset. Its first row can be partly clipped.
pub(super) fn scroll_position(offset: i32, fraction: f32, delta: f32, history: usize) -> (i32, f32) {
    let position = (f64::from(offset) - f64::from(fraction) + f64::from(delta)).clamp(0., history as f64);
    let offset = position.ceil();
    (offset as i32, (offset - position) as f32)
}

/// One step per UI tick while the pointer is held outside the grid.
pub(super) fn selection_edge_scroll(row: f32, rows: f32) -> Option<f32> {
    if row < 0. {
        Some((1. - row).min(8.))
    } else if row >= rows {
        Some(-(1. + row - rows).min(8.))
    } else {
        None
    }
}

pub(super) fn render_grid(s: &mut Session, focused: bool, cell_w: f32, line_h: f32, font_size: f32, scale: f32, pics: &mut Pictures) -> gpui::AnyElement {
    let (below, above) = render_pictures(s, cell_w, line_h, scale, pics);
    let term = s.term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let fraction = if offset == 0 { 0. } else { s.scroll_fraction };
    let selection = content.selection;
    let cursor = content.cursor.point;
    let shape = content.cursor.shape;
    let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR) && offset == 0 && shape != CursorShape::Hidden;
    // A focused block cursor inverts its cell; other shapes are drawn over it.
    let block = show_cursor && focused && shape == CursorShape::Block;
    let colors = content.colors;
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    let default_fg = term_fg();
    let font = gpui::font(FONT);
    let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };

    let cache = &mut s.row_cache;
    let palette = std::array::from_fn(|index| colors[index]);
    let dark = theme::is_dark();
    if cache.dark != dark || cache.palette != palette {
        cache.rows.clear();
        cache.dark = dark;
        cache.palette = palette;
    }
    let first = -offset;
    let end = first + rows as i32 + i32::from(fraction > 0.);
    cache.rows.retain(|row, _| (first..end).contains(row));
    for row in first..end {
        let line = Line(row);
        let cells = &grid[line];
        let selected = selection.filter(|r| r.start.line <= line && line <= r.end.line).map(|r| {
            let start = if r.is_block || r.start.line == line { r.start.column.0 } else { 0 };
            let end = if r.is_block || r.end.line == line { r.end.column.0 } else { cols - 1 };
            (start, end)
        });
        let cursor_col = (block && cursor.line == line).then_some(cursor.column.0);
        let cached = cache.rows.entry(row).or_default();
        if cached.selected != selected || cached.cursor != cursor_col || &cached.cells != cells {
            cached.pieces = style_row(cells, selected, cursor_col, colors, &font, &bold);
            cached.cells = cells.clone();
            cached.selected = selected;
            cached.cursor = cursor_col;
        }
    }
    drop(term);
    let lines = (first..end).map(|row| {
        let y = ((row - first) as f32 - fraction) * line_h;
        div()
            .absolute()
            .top(gpui::px(y))
            .h(gpui::px(line_h))
            .w_full()
            .children(cache.rows[&row].pieces.iter().map(|piece| piece.render(cell_w)))
    });

    // The cursor when it isn't an inverted block: a bar, an underline, or a
    // hollow box (also how it shows while the terminal doesn't have the keyboard).
    let overlay = show_cursor.then(|| {
        let x = cursor.column.0 as f32 * cell_w;
        let y = (cursor.line.0 + offset) as f32 * line_h;
        let base = div().absolute().left(gpui::px(x)).top(gpui::px(y));
        match (focused, shape) {
            (true, CursorShape::Block) => None,
            (true, CursorShape::Beam) => Some(base.w(gpui::px(2.)).h(gpui::px(line_h)).bg(default_fg)),
            (true, CursorShape::Underline) => Some(base.top(gpui::px(y + line_h - 2.)).w(gpui::px(cell_w)).h(gpui::px(2.)).bg(default_fg)),
            _ => Some(base.w(gpui::px(cell_w)).h(gpui::px(line_h)).border_1().border_color(default_fg.opacity(0.5))),
        }
    }).flatten();

    div()
        .relative()
        .w_full()
        .h(gpui::px(rows as f32 * line_h))
        .overflow_hidden()
        .font_family(FONT)
        .text_size(gpui::px(font_size))
        .line_height(gpui::px(line_h))
        .text_color(default_fg)
        .children(below)
        .children(lines)
        .children(above)
        .children(overlay)
        .into_any_element()
}

#[derive(Default)]
pub(super) struct CachedRow {
    pub(super) cells: Row<Cell>,
    pub(super) selected: Option<(usize, usize)>,
    pub(super) cursor: Option<usize>,
    pub(super) pieces: Vec<StyledPiece>,
}

pub(super) struct RowCache {
    pub(super) dark: bool,
    pub(super) palette: [Option<alacritty_terminal::vte::ansi::Rgb>; color::COUNT],
    pub(super) rows: std::collections::HashMap<i32, CachedRow>,
}

impl Default for RowCache {
    fn default() -> Self {
        Self { dark: false, palette: [None; color::COUNT], rows: Default::default() }
    }
}

pub(super) fn style_row(
    cells: &Row<Cell>,
    selected: Option<(usize, usize)>,
    cursor: Option<usize>,
    colors: &color::Colors,
    font: &gpui::Font,
    bold: &gpui::Font,
) -> Vec<StyledPiece> {
    // A row is drawn in pieces, each pinned to its column: plain text in
    // one piece, and each run of wide or uncommon characters (CJK, emoji,
    // icons) in its own, so a glyph from a fallback font that's wider or
    // narrower than a cell can't push the rest of the row out of line.
    let mut pieces = Vec::new();
    let mut piece = Piece::new(0, false);
    for col in 0..cells.len() {
        let cell = &cells[Column(col)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let mut fg = resolve(cell.fg, colors, true);
        let mut bg = match cell.bg {
            Color::Named(NamedColor::Background) => None,
            c => Some(resolve(c, colors, false)),
        };
        if cell.flags.contains(Flags::DIM) {
            fg.a *= 0.6;
        }
        if cell.flags.contains(Flags::INVERSE) {
            let b = bg.unwrap_or_else(term_bg);
            bg = Some(fg);
            fg = b;
        }
        if selected.is_some_and(|(start, end)| start <= col && col <= end) {
            bg = Some(selection_bg());
        }
        if cursor == Some(col) {
            bg = Some(term_fg());
            fg = term_bg();
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg.unwrap_or_else(term_bg);
        }
        let c = if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c };
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        let odd = wide || !fits_cell(c);
        if odd != piece.odd || wide {
            piece.flush(&mut pieces);
            piece = Piece::new(col, odd);
        }
        let start = piece.text.len();
        piece.text.push(c);
        if let Some(z) = cell.zerowidth() {
            piece.text.extend(z.iter());
        }
        piece.cells += if wide { 2 } else { 1 };
        let len = piece.text.len() - start;
        let f = if cell.flags.intersects(Flags::BOLD | Flags::DIM_BOLD) { bold } else { font };
        let mut f = f.clone();
        if cell.flags.contains(Flags::ITALIC) {
            f.style = FontStyle::Italic;
        }
        let underline = cell.flags.intersects(Flags::ALL_UNDERLINES).then_some(UnderlineStyle {
            thickness: gpui::px(1.),
            color: Some(fg),
            wavy: cell.flags.contains(Flags::UNDERCURL),
        });
        let strike = cell
            .flags
            .contains(Flags::STRIKEOUT)
            .then_some(StrikethroughStyle { thickness: gpui::px(1.), color: Some(fg) });
        if piece.odd && piece.bg.is_none() {
            piece.bg = bg;
        }
        let run = TextRun { len, font: f, color: fg, background_color: bg, underline, strikethrough: strike };
        match piece.runs.last_mut() {
            Some(last)
                if last.font == run.font
                    && last.color == run.color
                    && last.background_color == run.background_color
                    && last.underline == run.underline
                    && last.strikethrough == run.strikethrough =>
            {
                last.len += len
            }
            _ => piece.runs.push(run),
        }
        // Anything after a wide character starts a new piece at its own column.
        if wide {
            piece.flush(&mut pieces);
            piece = Piece::new(col + 2, false);
        }
    }
    piece.flush(&mut pieces);
    pieces
}

/// The pictures on screen, as elements under the text (z < 0) and over it.
pub(super) fn render_pictures(s: &Session, cell_w: f32, line_h: f32, scale: f32, pics: &mut Pictures) -> (Vec<gpui::AnyElement>, Vec<gpui::AnyElement>) {
    let (history, offset, rows, alt) = {
        let t = s.term.lock();
        let g = t.grid();
        (g.history_size() as i64, g.display_offset() as i64, g.screen_lines() as i64, t.mode().contains(TermMode::ALT_SCREEN))
    };
    let fraction = if offset == 0 { 0. } else { s.scroll_fraction };
    let gfx = s.graphics.lock().unwrap();
    // Forget uploads of images the program has deleted.
    let gone: Vec<(u64, u32)> = pics.uploaded.keys().filter(|(tab, id)| *tab == s.id && !gfx.images.contains_key(id)).copied().collect();
    for key in gone {
        if let Some((_, img)) = pics.uploaded.remove(&key) {
            pics.retired.push(img);
        }
    }
    if gfx.placements.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut shown: Vec<&crate::kitty::Placement> = gfx.placements.iter().filter(|p| p.alt == alt).collect();
    shown.sort_by_key(|p| p.z);
    // Programs are told a whole number of pixels per cell (see `Session::resize`),
    // but the cell on screen is the font's advance, a fraction. Pictures are
    // scaled by the difference, so ones laid side by side by cell, like tiles,
    // meet without gaps.
    let (px_w, px_h) = (cell_w / (cell_w * scale).round().max(1.), line_h / (line_h * scale).round().max(1.));
    let (mut below, mut above) = (Vec::new(), Vec::new());
    for p in shown {
        let Some(img) = gfx.images.get(&p.image) else { continue };
        let row = p.row - history + offset;
        let (sx, sy) = (p.src.0.min(img.w), p.src.1.min(img.h));
        let sw = if p.src.2 == 0 { img.w - sx } else { p.src.2.min(img.w - sx) };
        let sh = if p.src.3 == 0 { img.h - sy } else { p.src.3.min(img.h - sy) };
        if sw == 0 || sh == 0 {
            continue;
        }
        let w = if p.cols > 0 { p.cols as f32 * cell_w } else { sw as f32 * px_w };
        let h = if p.rows > 0 { p.rows as f32 * line_h } else { sh as f32 * px_h };
        let top = (row as f32 - fraction) * line_h + p.y_off as f32 * px_h;
        if top + h < 0. || top > rows as f32 * line_h {
            continue;
        }
        let key = (s.id, p.image);
        let current = pics.uploaded.get(&key).filter(|(v, _)| *v == img.version).map(|(_, r)| r.clone());
        let render = match current {
            Some(r) => r,
            None => {
                let Some(buf) = image::RgbaImage::from_raw(img.w, img.h, img.bgra.clone()) else { continue };
                let r = Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buf)]));
                if let Some((_, old)) = pics.uploaded.insert(key, (img.version, r.clone())) {
                    pics.retired.push(old);
                }
                r
            }
        };
        // Show the chosen part of the image, scaled to the area it covers.
        let (kx, ky) = (w / sw as f32, h / sh as f32);
        let el = div()
            .absolute()
            .left(gpui::px(p.col as f32 * cell_w + p.x_off as f32 * px_w))
            .top(gpui::px(top))
            .w(gpui::px(w))
            .h(gpui::px(h))
            .overflow_hidden()
            .child(
                gpui::img(gpui::ImageSource::Render(render))
                    .absolute()
                    .left(gpui::px(-(sx as f32) * kx))
                    .top(gpui::px(-(sy as f32) * ky))
                    .w(gpui::px(img.w as f32 * kx))
                    .h(gpui::px(img.h as f32 * ky))
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .into_any_element();
        if p.z < 0 { below.push(el) } else { above.push(el) }
    }
    (below, above)
}

/// Part of a terminal row, drawn from the column it starts at.
pub(super) struct Piece {
    pub(super) col: usize,
    /// How many cells it covers.
    pub(super) cells: usize,
    /// Wide or uncommon characters, whose glyphs may not be a cell wide.
    pub(super) odd: bool,
    pub(super) text: String,
    pub(super) runs: Vec<TextRun>,
    /// For odd pieces: fills the cells, which the glyph alone might not.
    pub(super) bg: Option<Hsla>,
}

impl Piece {
    pub(super) fn new(col: usize, odd: bool) -> Self {
        Piece { col, cells: 0, odd, text: String::new(), runs: Vec::new(), bg: None }
    }

    pub(super) fn flush(&mut self, out: &mut Vec<StyledPiece>) {
        if !self.text.is_empty() {
            out.push(StyledPiece {
                col: self.col,
                width: self.odd.then_some(self.cells),
                text: std::mem::take(&mut self.text).into(),
                runs: std::mem::take(&mut self.runs),
                bg: self.bg,
            });
        }
    }
}

pub(super) struct StyledPiece {
    pub(super) col: usize,
    pub(super) width: Option<usize>,
    pub(super) text: SharedString,
    pub(super) runs: Vec<TextRun>,
    pub(super) bg: Option<Hsla>,
}

impl StyledPiece {
    pub(super) fn render(&self, cell_w: f32) -> gpui::AnyElement {
        let mut d = div().absolute().top_0().left(gpui::px(self.col as f32 * cell_w)).whitespace_nowrap();
        if let Some(width) = self.width {
            d = d.w(gpui::px(width as f32 * cell_w)).overflow_hidden();
            if let Some(bg) = self.bg {
                d = d.bg(bg);
            }
        }
        d.child(StyledText::new(self.text.clone()).with_runs(self.runs.clone())).into_any_element()
    }
}

/// Characters monospaced fonts draw a cell wide: ASCII, Latin-1, common
/// punctuation, box drawing and blocks (what TUIs draw their frames with).
pub(super) fn fits_cell(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a0}'..='\u{17f}' | '\u{2010}'..='\u{2027}' | '\u{2500}'..='\u{259f}')
}

/// The bytes for a mouse event, in the encoding the program turned on.
/// `button`: 0–2 for left, middle, right (+32 while moving, 3 for no button),
/// 64/65 for the wheel.
pub(super) fn mouse_bytes(mode: TermMode, button: u8, col: usize, row: usize, pressed: bool, mods: gpui::Modifiers) -> Option<Vec<u8>> {
    let mut b = button;
    if mods.shift {
        b += 4;
    }
    if mods.alt {
        b += 8;
    }
    if mods.control {
        b += 16;
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        return Some(format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes());
    }
    // The old encoding: one byte each, so only the first 223 columns and rows.
    if col >= 223 || row >= 223 {
        return None;
    }
    // A release doesn't say which button.
    let b = if pressed { b } else { (b & !3) | 3 };
    Some(vec![0x1b, b'[', b'M', 32 + b, 33 + col as u8, 33 + row as u8])
}

pub(super) fn term_fg() -> Hsla {
    rgb(INK).into()
}

pub(super) fn term_bg() -> Hsla {
    rgb(0xfcfcfd).into()
}

pub(super) fn selection_bg() -> Hsla {
    let c: Hsla = if theme::is_dark() { gpui::rgb(0x3a4a7a).into() } else { gpui::rgb(0xcfdcff).into() };
    c
}

pub(super) fn resolve(c: Color, colors: &alacritty_terminal::term::color::Colors, fg: bool) -> Hsla {
    match c {
        Color::Spec(rgb) => gpui::rgb((rgb.r as u32) << 16 | (rgb.g as u32) << 8 | rgb.b as u32).into(),
        Color::Indexed(i) => to_hsla(colors[i as usize].unwrap_or_else(|| palette(i as usize))),
        Color::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => term_fg(),
            NamedColor::Background => term_bg(),
            NamedColor::Cursor => term_fg(),
            n => {
                let i = n as usize;
                if i < 16 {
                    to_hsla(colors[i].unwrap_or_else(|| palette(i)))
                } else if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) {
                    let base = i - NamedColor::DimBlack as usize;
                    let mut h = to_hsla(palette(base));
                    h.a = 0.7;
                    h
                } else if fg {
                    term_fg()
                } else {
                    term_bg()
                }
            }
        },
    }
}

pub(super) fn to_hsla(c: alacritty_terminal::vte::ansi::Rgb) -> Hsla {
    gpui::rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}

/// The 256-colour palette: 16 ANSI colours tuned for gx's light and dark
/// pages, then the standard 6×6×6 cube and grey ramp.
pub(super) fn palette(i: usize) -> alacritty_terminal::vte::ansi::Rgb {
    const LIGHT: [u32; 16] = [
        0x1d1d1f, 0xc0392b, 0x2f7d32, 0x9a6a00, 0x2b6cb0, 0x8e3ab8, 0x1b7f86, 0x8a8a8e, //
        0x6b6b70, 0xe0503f, 0x3d9a41, 0xb5841c, 0x4a6cf7, 0xa855d6, 0x2a9aa3, 0xffffff,
    ];
    const DARK: [u32; 16] = [
        0x3a3a3f, 0xff6b5e, 0x9ccc65, 0xe6c07b, 0x82aaff, 0xc792ea, 0x89ddff, 0xd4d4d8, //
        0x6e6e74, 0xff8a80, 0xb5e48c, 0xffd88a, 0xa3bfff, 0xdcb0f5, 0xa8ebff, 0xf2f2f4,
    ];
    let hex = if i < 16 {
        if theme::is_dark() { DARK[i] } else { LIGHT[i] }
    } else if i < 232 {
        let n = i - 16;
        let v = |x: usize| if x == 0 { 0 } else { (x * 40 + 55) as u32 };
        v(n / 36) << 16 | v(n / 6 % 6) << 8 | v(n % 6)
    } else if i < 256 {
        let g = (8 + (i - 232) * 10) as u32;
        g << 16 | g << 8 | g
    } else {
        if theme::is_dark() { 0xf2f2f4 } else { 0x1d1d1f }
    };
    alacritty_terminal::vte::ansi::Rgb { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
}
