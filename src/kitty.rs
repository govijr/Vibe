//! Pictures in the terminal: the kitty graphics protocol.
//!
//! Programs send images inside `ESC _ G … ESC \` sequences: the image data
//! (inline base64, or a file to read, optionally zlib-compressed; raw RGB,
//! RGBA or PNG), then "put image N at the cursor, this big", patches to
//! part of an image, and deletes. That's how fix-storage's dot map, image
//! previews in file managers, plots in notebooks and `kitty icat` draw.
//!
//! The terminal's reader hands each command here with the cursor where the
//! command arrived; placements are pinned to that cell, scroll with the text
//! and are drawn by `terminal::render_grid`, under the text (z < 0) or over it.
//!
//! Not supported: shared-memory transfer (`t=s`, refused so programs fall
//! back to files or inline data), animation playback, and Unicode
//! placeholders (accepted, not drawn).

use std::{collections::HashMap, io::Read};

use base64::Engine;

/// Image data kept at most, across all images; the oldest go first.
const BUDGET: usize = 320 << 20;

pub struct Image {
    pub w: u32,
    pub h: u32,
    /// BGRA, as gpui draws.
    pub bgra: Vec<u8>,
    /// Bumped on every change, so the drawing side knows to upload again.
    pub version: u64,
    /// When it was last transmitted or placed, for evicting the oldest.
    used: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub image: u32,
    /// `p=`: 0 when the program didn't name it.
    pub id: u32,
    /// The cell it starts at: row counted from the top of the scrollback.
    pub row: i64,
    pub col: usize,
    /// Placed on the alternate screen (full-screen programs).
    pub alt: bool,
    /// Pixel offset inside that first cell.
    pub x_off: u32,
    pub y_off: u32,
    /// The part of the image shown: x, y, width, height (0 = to the edge).
    pub src: (u32, u32, u32, u32),
    /// Size in cells; 0 = the image's own size.
    pub cols: u32,
    pub rows: u32,
    pub z: i32,
}

/// What a command needs from the terminal, and what it asks of it.
pub struct Cursor {
    /// Row from the top of the scrollback, and column.
    pub row: i64,
    pub col: usize,
    pub alt: bool,
}

#[derive(Default)]
pub struct Outcome {
    /// To write back to the program.
    pub reply: Option<String>,
    /// Move the cursor past a placed image: (rows, cols) it covers.
    pub advance: Option<(u32, u32)>,
}

#[derive(Default)]
pub struct Graphics {
    pub images: HashMap<u32, Image>,
    pub placements: Vec<Placement>,
    /// `I=` numbers to the ids they were given.
    numbers: HashMap<u32, u32>,
    /// A transfer split over several commands (`m=1`): its first command and the data so far.
    partial: Option<(Keys, String)>,
    next_id: u32,
    clock: u64,
    /// Bumped on any change to images or placements.
    pub version: u64,
    /// One cell's size in the pixels programs are told about.
    pub cell_px: (f32, f32),
}

/// A command's `key=value` pairs.
#[derive(Clone, Default, Debug)]
struct Keys(HashMap<u8, String>);

impl Keys {
    fn parse(control: &str) -> Keys {
        let mut map = HashMap::new();
        for pair in control.split(',') {
            if let Some((k, v)) = pair.split_once('=') {
                if let [k] = k.as_bytes() {
                    map.insert(*k, v.to_string());
                }
            }
        }
        Keys(map)
    }

    fn char(&self, k: u8, default: u8) -> u8 {
        self.0.get(&k).and_then(|v| v.bytes().next()).unwrap_or(default)
    }

    fn num(&self, k: u8) -> u32 {
        self.0.get(&k).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    fn int(&self, k: u8) -> i32 {
        self.0.get(&k).and_then(|v| v.parse().ok()).unwrap_or(0)
    }
}

impl Graphics {
    /// One command: `body` is what's between `ESC _ G` and `ESC \`.
    pub fn handle(&mut self, body: &[u8], cursor: &Cursor) -> Outcome {
        let text = String::from_utf8_lossy(body);
        let (control, payload) = text.split_once(';').unwrap_or((&text, ""));
        let mut keys = Keys::parse(control);
        // Later chunks of a split transfer carry only m= (and q=).
        if let Some((first, mut data)) = self.partial.take() {
            data.push_str(payload);
            if keys.num(b'm') == 1 {
                self.partial = Some((first, data));
                return Outcome::default();
            }
            let q = keys.0.get(&b'q').cloned();
            keys = first;
            if let Some(q) = q {
                keys.0.insert(b'q', q);
            }
            return self.run(keys, data, cursor);
        }
        if keys.num(b'm') == 1 {
            self.partial = Some((keys, payload.to_string()));
            return Outcome::default();
        }
        self.run(keys, payload.to_string(), cursor)
    }

    fn run(&mut self, keys: Keys, payload: String, cursor: &Cursor) -> Outcome {
        let action = keys.char(b'a', b't');
        let result = match action {
            b'q' => self.decode(&keys, &payload).map(|_| None),
            b't' | b'T' => self.transmit(&keys, &payload).and_then(|id| {
                if action == b'T' {
                    self.place(id, &keys, cursor).map(Some)
                } else {
                    Ok(None)
                }
            }),
            b'p' => self.image_id(&keys).ok_or_else(|| "ENOENT:no such image".to_string()).and_then(|id| self.place(id, &keys, cursor).map(Some)),
            b'f' => self.patch(&keys, &payload).map(|_| None),
            b'd' => {
                self.delete(&keys, cursor);
                return Outcome::default();
            }
            // Animation control and frame composition: nothing to play here.
            b'a' | b'c' => Ok(None),
            _ => Err("EINVAL:unknown action".to_string()),
        };
        let reply = self.reply(&keys, result.as_ref().map(|_| ()).map_err(String::as_str));
        let advance = match result {
            Ok(Some(cells)) if keys.num(b'C') != 1 && keys.num(b'U') != 1 => Some(cells),
            _ => None,
        };
        Outcome { reply, advance }
    }

    /// The answer the program asked for: none without an id, none for
    /// success with q=1, none at all with q=2.
    fn reply(&self, keys: &Keys, result: Result<(), &str>) -> Option<String> {
        let (i, n) = (keys.num(b'i'), keys.num(b'I'));
        if (i == 0 && n == 0) || keys.num(b'q') >= 2 || (result.is_ok() && keys.num(b'q') == 1) {
            return None;
        }
        let mut ids = String::new();
        if i != 0 {
            ids.push_str(&format!("i={i}"));
        } else if let Some(id) = self.numbers.get(&n) {
            ids.push_str(&format!("i={id}"));
        }
        if n != 0 {
            ids.push_str(&format!("{}I={n}", if ids.is_empty() { "" } else { "," }));
        }
        let p = keys.num(b'p');
        if p != 0 {
            ids.push_str(&format!(",p={p}"));
        }
        Some(format!("\x1b_G{ids};{}\x1b\\", result.err().unwrap_or("OK")))
    }

    fn image_id(&self, keys: &Keys) -> Option<u32> {
        match (keys.num(b'i'), keys.num(b'I')) {
            (0, 0) => None,
            (0, n) => self.numbers.get(&n).copied(),
            (i, _) => Some(i),
        }
    }

    /// The pixels a command carries, as BGRA with their size.
    fn decode(&self, keys: &Keys, payload: &str) -> Result<(u32, u32, Vec<u8>), String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .map_err(|_| "EINVAL:bad base64".to_string())?;
        let mut bytes = match keys.char(b't', b'd') {
            b'd' => raw,
            b'f' | b't' => {
                let path = String::from_utf8(raw).map_err(|_| "EINVAL:bad path".to_string())?;
                let mut data = std::fs::read(&path).map_err(|e| format!("EBADF:{e}"))?;
                let (offset, size) = (keys.num(b'O') as usize, keys.num(b'S') as usize);
                if offset > 0 || size > 0 {
                    let end = if size > 0 { (offset + size).min(data.len()) } else { data.len() };
                    data = data.get(offset..end).map(<[u8]>::to_vec).unwrap_or_default();
                }
                // A temporary file is the terminal's to remove, if it's clearly one.
                if keys.char(b't', b'd') == b't' && path.contains("tty-graphics-protocol") {
                    let _ = std::fs::remove_file(&path);
                }
                data
            }
            _ => return Err("EINVAL:shared memory isn't supported".into()),
        };
        if keys.char(b'o', b'-') == b'z' {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(&bytes[..]).read_to_end(&mut out).map_err(|_| "EINVAL:bad zlib data".to_string())?;
            bytes = out;
        }
        let format = keys.num(b'f');
        if format == 100 {
            let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .map_err(|_| "EINVAL:bad PNG".to_string())?
                .into_rgba8();
            let (w, h) = img.dimensions();
            let mut px = img.into_raw();
            rgba_to_bgra(&mut px);
            return Ok((w, h, px));
        }
        let (w, h) = (keys.num(b's'), keys.num(b'v'));
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return Err("EINVAL:bad size".into());
        }
        let n = (w * h) as usize;
        let px = match format {
            24 => {
                if bytes.len() < n * 3 {
                    return Err("ENODATA:not enough data".into());
                }
                let mut out = Vec::with_capacity(n * 4);
                for p in bytes[..n * 3].chunks_exact(3) {
                    out.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
                out
            }
            0 | 32 => {
                if bytes.len() < n * 4 {
                    return Err("ENODATA:not enough data".into());
                }
                bytes.truncate(n * 4);
                rgba_to_bgra(&mut bytes);
                bytes
            }
            _ => return Err("EINVAL:unknown format".into()),
        };
        Ok((w, h, px))
    }

    fn transmit(&mut self, keys: &Keys, payload: &str) -> Result<u32, String> {
        let (w, h, bgra) = self.decode(keys, payload)?;
        let id = match (keys.num(b'i'), keys.num(b'I')) {
            (0, 0) => self.fresh_id(),
            (0, n) => {
                let id = self.fresh_id();
                self.numbers.insert(n, id);
                id
            }
            (i, _) => i,
        };
        // A new image under an old id replaces it, and its placements go.
        self.placements.retain(|p| p.image != id || keys.char(b'a', b't') == b'T');
        self.clock += 1;
        self.version += 1;
        self.images.insert(id, Image { w, h, bgra, version: self.version, used: self.clock });
        self.evict();
        Ok(id)
    }

    fn fresh_id(&mut self) -> u32 {
        loop {
            // Ids we pick stay clear of small ones programs choose themselves.
            self.next_id = self.next_id.wrapping_add(1).max(1 << 24);
            if !self.images.contains_key(&self.next_id) {
                return self.next_id;
            }
        }
    }

    /// Put image `id` at the cursor. Returns the (rows, cols) it covers.
    fn place(&mut self, id: u32, keys: &Keys, cursor: &Cursor) -> Result<(u32, u32), String> {
        let img = self.images.get_mut(&id).ok_or_else(|| "ENOENT:no such image".to_string())?;
        self.clock += 1;
        img.used = self.clock;
        let src = (keys.num(b'x'), keys.num(b'y'), keys.num(b'w'), keys.num(b'h'));
        let (sw, sh) = (
            if src.2 == 0 { img.w.saturating_sub(src.0) } else { src.2 },
            if src.3 == 0 { img.h.saturating_sub(src.1) } else { src.3 },
        );
        // The whole-pixel cell programs are told, which their sizes are in.
        let (cw, ch) = (self.cell_px.0.round().max(1.), self.cell_px.1.round().max(1.));
        let (x_off, y_off) = (keys.num(b'X'), keys.num(b'Y'));
        let cols = match keys.num(b'c') {
            0 => ((sw + x_off) as f32 / cw).ceil() as u32,
            c => c,
        };
        let rows = match keys.num(b'r') {
            0 => ((sh + y_off) as f32 / ch).ceil() as u32,
            r => r,
        };
        let placement = Placement {
            image: id,
            id: keys.num(b'p'),
            row: cursor.row,
            col: cursor.col,
            alt: cursor.alt,
            x_off,
            y_off,
            src,
            cols: keys.num(b'c'),
            rows: keys.num(b'r'),
            z: keys.int(b'z'),
        };
        // Unicode placeholders draw through the text, which isn't supported: keep nothing on screen.
        if keys.num(b'U') == 1 {
            return Ok((rows, cols));
        }
        // Placing the same placement id again moves it.
        if placement.id != 0 {
            self.placements.retain(|p| !(p.image == id && p.id == placement.id));
        }
        self.placements.push(placement);
        self.version += 1;
        Ok((rows.max(1), cols.max(1)))
    }

    /// `a=f`: new pixels for part of an image (the program redraws only what changed).
    fn patch(&mut self, keys: &Keys, payload: &str) -> Result<(), String> {
        let id = self.image_id(keys).ok_or_else(|| "ENOENT:no such image".to_string())?;
        if payload.is_empty() {
            return Ok(());
        }
        let (w, h, px) = self.decode(keys, payload)?;
        let img = self.images.get_mut(&id).ok_or_else(|| "ENOENT:no such image".to_string())?;
        let (x0, y0) = (keys.num(b'x'), keys.num(b'y'));
        let blend = keys.num(b'X') != 1;
        for row in 0..h {
            let y = y0 + row;
            if y >= img.h {
                break;
            }
            let cols = w.min(img.w.saturating_sub(x0));
            let src = &px[(row * w * 4) as usize..][..(cols * 4) as usize];
            let dst = &mut img.bgra[((y * img.w + x0) * 4) as usize..][..(cols * 4) as usize];
            if blend {
                for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    let a = s[3] as u32;
                    if a == 255 {
                        d.copy_from_slice(s);
                    } else if a > 0 {
                        for c in 0..3 {
                            d[c] = ((s[c] as u32 * a + d[c] as u32 * (255 - a)) / 255) as u8;
                        }
                        d[3] = (a + d[3] as u32 * (255 - a) / 255).min(255) as u8;
                    }
                }
            } else {
                dst.copy_from_slice(src);
            }
        }
        self.version += 1;
        img.version = self.version;
        Ok(())
    }

    /// `a=d`: lower-case letters remove placements, upper-case also frees the images.
    fn delete(&mut self, keys: &Keys, cursor: &Cursor) {
        let what = keys.char(b'd', b'a');
        let free = what.is_ascii_uppercase();
        let gone_images: Vec<u32> = match what.to_ascii_lowercase() {
            b'a' => {
                self.placements.retain(|p| p.alt != cursor.alt);
                if free { self.images.keys().copied().collect() } else { Vec::new() }
            }
            b'i' | b'n' => {
                let id = if what.to_ascii_lowercase() == b'n' { self.numbers.get(&keys.num(b'I')).copied() } else { Some(keys.num(b'i')) };
                let Some(id) = id else { return };
                let p = keys.num(b'p');
                self.placements.retain(|pl| !(pl.image == id && (p == 0 || pl.id == p)));
                if free { vec![id] } else { Vec::new() }
            }
            b'z' => {
                let z = keys.int(b'z');
                self.placements.retain(|p| p.z != z);
                Vec::new()
            }
            b'r' => {
                let (lo, hi) = (keys.num(b'x'), keys.num(b'y'));
                self.placements.retain(|p| !(lo..=hi).contains(&p.image));
                if free { self.images.keys().copied().filter(|i| (lo..=hi).contains(i)).collect() } else { Vec::new() }
            }
            _ => return,
        };
        for id in gone_images {
            if !self.placements.iter().any(|p| p.image == id) {
                self.images.remove(&id);
                self.numbers.retain(|_, v| *v != id);
            }
        }
        self.version += 1;
    }

    /// Leaving the alternate screen takes its pictures with it.
    pub fn clear_alt(&mut self) {
        let before = self.placements.len();
        self.placements.retain(|p| !p.alt);
        if self.placements.len() != before {
            self.version += 1;
        }
    }

    fn evict(&mut self) {
        let mut total: usize = self.images.values().map(|i| i.bgra.len()).sum();
        while total > BUDGET && self.images.len() > 1 {
            let Some(oldest) = self.images.iter().min_by_key(|(_, i)| i.used).map(|(id, _)| *id) else { break };
            if let Some(img) = self.images.remove(&oldest) {
                total -= img.bgra.len();
            }
            self.placements.retain(|p| p.image != oldest);
        }
    }
}

fn rgba_to_bgra(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
}

/// Splits a terminal's output into text and graphics commands, across
/// reads: a command may arrive in pieces.
#[derive(Default)]
pub struct Splitter {
    state: Split,
    apc: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum Split {
    #[default]
    Text,
    /// An ESC ended the last read.
    Esc,
    /// Inside `ESC _`.
    Apc,
    /// An ESC inside it: the end, if `\` follows.
    ApcEsc,
}

pub enum Piece<'a> {
    Text(std::borrow::Cow<'a, [u8]>),
    /// A graphics command's body (after `G`).
    Graphics(Vec<u8>),
}

/// Commands larger than this are dropped (a runaway or broken stream).
const MAX_APC: usize = 64 << 20;

impl Splitter {
    pub fn feed<'a>(&mut self, bytes: &'a [u8]) -> Vec<Piece<'a>> {
        let mut out = Vec::new();
        let mut start = 0;
        let mut i = 0;
        if self.state == Split::Esc {
            if bytes.first() == Some(&b'_') {
                self.state = Split::Apc;
                self.apc.clear();
                i = 1;
                start = 1;
            } else {
                out.push(Piece::Text(std::borrow::Cow::Borrowed(b"\x1b")));
                self.state = Split::Text;
            }
        }
        while i < bytes.len() {
            match self.state {
                Split::Text => {
                    match memchr(0x1b, &bytes[i..]) {
                        None => {
                            i = bytes.len();
                        }
                        Some(at) => {
                            let esc = i + at;
                            match bytes.get(esc + 1) {
                                Some(b'_') => {
                                    if esc > start {
                                        out.push(Piece::Text(std::borrow::Cow::Borrowed(&bytes[start..esc])));
                                    }
                                    self.state = Split::Apc;
                                    self.apc.clear();
                                    i = esc + 2;
                                    start = i;
                                }
                                None => {
                                    if esc > start {
                                        out.push(Piece::Text(std::borrow::Cow::Borrowed(&bytes[start..esc])));
                                    }
                                    self.state = Split::Esc;
                                    return out;
                                }
                                Some(_) => i = esc + 1,
                            }
                        }
                    }
                }
                Split::Apc | Split::ApcEsc => {
                    let b = bytes[i];
                    i += 1;
                    if self.state == Split::ApcEsc {
                        if b == b'\\' {
                            let body = std::mem::take(&mut self.apc);
                            if body.first() == Some(&b'G') {
                                out.push(Piece::Graphics(body[1..].to_vec()));
                            }
                            self.state = Split::Text;
                            start = i;
                            continue;
                        }
                        self.apc.push(0x1b);
                        self.state = Split::Apc;
                    }
                    if b == 0x1b {
                        self.state = Split::ApcEsc;
                    } else if self.apc.len() < MAX_APC {
                        self.apc.push(b);
                    }
                }
                Split::Esc => unreachable!(),
            }
        }
        if self.state == Split::Text && start < bytes.len() {
            out.push(Piece::Text(std::borrow::Cow::Borrowed(&bytes[start..])));
        }
        out
    }
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|b| *b == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(pieces: &[Piece]) -> (String, Vec<String>) {
        let mut t = String::new();
        let mut g = Vec::new();
        for p in pieces {
            match p {
                Piece::Text(b) => t.push_str(&String::from_utf8_lossy(b)),
                Piece::Graphics(b) => g.push(String::from_utf8_lossy(b).into_owned()),
            }
        }
        (t, g)
    }

    #[test]
    fn splits_commands_out_of_text_across_reads() {
        let mut s = Splitter::default();
        let (t, g) = texts(&s.feed(b"ab\x1b_Ga=q,i=1;AAAA\x1b\\cd\x1b[1m"));
        assert_eq!(t, "abcd\x1b[1m");
        assert_eq!(g, vec!["a=q,i=1;AAAA".to_string()]);
        // A command cut at every awkward point still comes out whole.
        let whole = b"x\x1b_Gi=5;QUJD\x1b\\y\x1b]0;t\x1b\\z";
        for cut in 0..whole.len() {
            let mut s = Splitter::default();
            let mut all = s.feed(&whole[..cut]).into_iter().map(own).collect::<Vec<_>>();
            all.extend(s.feed(&whole[cut..]).into_iter().map(own));
            let (t, g) = texts(&all);
            assert_eq!(t, "xy\x1b]0;t\x1b\\z", "cut at {cut}");
            assert_eq!(g, vec!["i=5;QUJD".to_string()], "cut at {cut}");
        }
    }

    fn own(p: Piece) -> Piece<'static> {
        match p {
            Piece::Text(b) => Piece::Text(std::borrow::Cow::Owned(b.into_owned())),
            Piece::Graphics(b) => Piece::Graphics(b),
        }
    }

    fn at() -> Cursor {
        Cursor { row: 10, col: 3, alt: false }
    }

    #[test]
    fn query_answers_ok_for_what_it_can_draw() {
        let mut g = Graphics::default();
        let out = g.handle(b"i=4207,a=q,t=d,f=24,s=1,v=1;AAAA", &at());
        assert_eq!(out.reply.as_deref(), Some("\x1b_Gi=4207;OK\x1b\\"));
        assert!(g.images.is_empty(), "a query keeps nothing");
        let out = g.handle(b"i=9,a=q,t=s,f=32,s=1,v=1;AAAA", &at());
        assert!(out.reply.unwrap().contains("EINVAL"), "shared memory is refused");
    }

    #[test]
    fn transmit_place_patch_delete() {
        let mut g = Graphics { cell_px: (10., 20.), ..Default::default() };
        // A 2×1 RGBA image in two chunks, displayed at the cursor.
        let data = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0, 255, 0, 0, 255, 255]);
        let (a, b) = data.split_at(4);
        assert!(g.handle(format!("a=T,f=32,s=2,v=1,i=7,m=1;{a}").as_bytes(), &at()).reply.is_none());
        let out = g.handle(format!("m=0;{b}").as_bytes(), &at());
        assert_eq!(out.reply.as_deref(), Some("\x1b_Gi=7;OK\x1b\\"));
        assert_eq!(out.advance, Some((1, 1)));
        assert_eq!(g.images[&7].bgra, vec![0, 0, 255, 255, 255, 0, 0, 255], "stored as BGRA");
        assert_eq!(g.placements.len(), 1);
        assert_eq!((g.placements[0].row, g.placements[0].col), (10, 3));
        // C=1 leaves the cursor; the same placement id moves rather than copies.
        let out = g.handle(b"a=p,i=7,p=1,C=1,q=2", &at());
        assert!(out.advance.is_none() && out.reply.is_none());
        g.handle(b"a=p,i=7,p=1,C=1,q=2", &Cursor { row: 2, col: 0, alt: false });
        assert_eq!(g.placements.len(), 2);
        // Patch the second pixel green, overwriting.
        let green = base64::engine::general_purpose::STANDARD.encode([0u8, 255, 0, 255]);
        g.handle(format!("a=f,i=7,f=32,s=1,v=1,x=1,y=0,X=1;{green}").as_bytes(), &at());
        assert_eq!(&g.images[&7].bgra[4..], &[0, 255, 0, 255]);
        g.handle(b"a=d,d=I,i=7", &at());
        assert!(g.placements.is_empty() && g.images.is_empty());
    }

    #[test]
    fn zlib_and_rgb() {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&[1, 2, 3]).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(z.finish().unwrap());
        let mut g = Graphics::default();
        let out = g.handle(format!("a=t,f=24,o=z,s=1,v=1,i=3;{data}").as_bytes(), &at());
        assert_eq!(out.reply.as_deref(), Some("\x1b_Gi=3;OK\x1b\\"));
        assert_eq!(g.images[&3].bgra, vec![3, 2, 1, 255]);
    }
}
