//! Interactive shells for the phone. The host runs each shell in a PTY and
//! keeps its screen in a terminal emulator, so a client only draws the rows
//! `pty.screen` returns and sends keystrokes with `pty.input`. Every change
//! to a screen bumps topic `pty:<id>`; opening and exits bump `ptys:<project>`.
use std::{
    borrow::Cow,
    path::Path,
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::Dimensions,
    index::{Column, Line},
    sync::FairMutex,
    term::{Config, Term, TermMode, cell::Flags},
    tty,
    vte::ansi::{Color, CursorShape, NamedColor},
};
use serde_json::{Value, json};

use super::{Result, changes, identifier};

/// Shells one host keeps for phones at once.
const LIMIT: usize = 8;

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Default)]
struct Shared {
    title: Mutex<String>,
    /// Some once the shell exited, with its exit code when it had one.
    exit: Mutex<Option<Option<i32>>>,
    sender: OnceLock<EventLoopSender>,
}

#[derive(Clone)]
struct Listener {
    id: String,
    project: String,
    shared: Arc<Shared>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup => changes::bump(format!("pty:{}", self.id)),
            Event::Title(title) => {
                *self.shared.title.lock().unwrap() = title.chars().take(200).collect();
                changes::bump_all([format!("pty:{}", self.id), format!("ptys:{}", self.project)]);
            }
            Event::ResetTitle => self.shared.title.lock().unwrap().clear(),
            // Replies to the shell's own queries (cursor position, colours).
            Event::PtyWrite(text) => {
                if let Some(sender) = self.shared.sender.get() {
                    let _ = sender.send(Msg::Input(Cow::Owned(text.into_bytes())));
                }
            }
            Event::ChildExit(status) => {
                *self.shared.exit.lock().unwrap() = Some(status.code());
                changes::bump_all([format!("pty:{}", self.id), format!("ptys:{}", self.project)]);
            }
            Event::Exit => {
                let mut exit = self.shared.exit.lock().unwrap();
                if exit.is_none() {
                    *exit = Some(None);
                }
                drop(exit);
                changes::bump_all([format!("pty:{}", self.id), format!("ptys:{}", self.project)]);
            }
            _ => {}
        }
    }
}

struct Pty {
    id: String,
    project: String,
    cwd: String,
    term: Arc<FairMutex<Term<Listener>>>,
    shared: Arc<Shared>,
    created: u64,
}

impl Pty {
    fn sender(&self) -> Result<&EventLoopSender> {
        self.shared.sender.get().ok_or_else(|| "The terminal isn't ready.".into())
    }

    fn running(&self) -> bool {
        self.shared.exit.lock().unwrap().is_none()
    }

    fn title(&self) -> String {
        let title = self.shared.title.lock().unwrap().clone();
        if title.trim().is_empty() { self.cwd.clone() } else { title }
    }

    fn summary(&self) -> Value {
        let exit = *self.shared.exit.lock().unwrap();
        json!({"id": self.id, "title": self.title(), "running": exit.is_none(),
            "exit_code": exit.flatten(), "created": self.created})
    }
}

static PTYS: LazyLock<Mutex<Vec<Arc<Pty>>>> = LazyLock::new(Default::default);

fn find(project: &str, id: &str) -> Result<Arc<Pty>> {
    PTYS.lock()
        .unwrap()
        .iter()
        .find(|pty| pty.id == id && pty.project == project)
        .cloned()
        .ok_or_else(|| "That terminal has closed.".into())
}

fn size(params: &Value) -> (usize, usize) {
    let cols = params["cols"].as_u64().unwrap_or(80).clamp(20, 400) as usize;
    let rows = params["rows"].as_u64().unwrap_or(24).clamp(4, 200) as usize;
    (cols, rows)
}

fn window(cols: usize, rows: usize) -> WindowSize {
    WindowSize { num_cols: cols as u16, num_lines: rows as u16, cell_width: 8, cell_height: 16 }
}

pub(super) fn list(project: &str) -> Value {
    let ptys = PTYS.lock().unwrap();
    json!(ptys.iter().filter(|pty| pty.project == project).map(|pty| pty.summary()).collect::<Vec<_>>())
}

pub(super) fn open(project: &str, root: &Path, params: &Value) -> Result<Value> {
    {
        let mut ptys = PTYS.lock().unwrap();
        if ptys.len() >= LIMIT {
            // Make room by forgetting a shell that already ended.
            let ended = ptys.iter().position(|pty| !pty.running()).ok_or("Close a terminal first: the host keeps up to 8.")?;
            ptys.remove(ended);
        }
    }
    let (cols, rows) = size(params);
    let id = identifier()[..12].to_owned();
    let shared = Arc::new(Shared::default());
    let listener = Listener { id: id.clone(), project: project.to_owned(), shared: shared.clone() };
    let config = Config { scrolling_history: 5_000, ..Default::default() };
    let term = Arc::new(FairMutex::new(Term::new(config, &Size { cols, rows }, listener.clone())));
    let shell = crate::platform::Shell::detect();
    let mut options = tty::Options {
        shell: Some(tty::Shell::new(shell.tty_program(), shell.args(None))),
        working_directory: Some(root.to_path_buf()),
        drain_on_exit: true,
        ..Default::default()
    };
    for (key, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "vibe")] {
        options.env.insert(key.into(), value.into());
    }
    let pty = tty::new(&options, window(cols, rows), rand::random()).map_err(|e| format!("Couldn't start a shell: {e}"))?;
    let event_loop = EventLoop::new(term.clone(), listener, pty, true, false).map_err(|e| e.to_string())?;
    let _ = shared.sender.set(event_loop.channel());
    event_loop.spawn();
    let cwd = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "~".into());
    PTYS.lock().unwrap().push(Arc::new(Pty {
        id: id.clone(),
        project: project.to_owned(),
        cwd,
        term,
        shared,
        created: super::agent::now(),
    }));
    changes::bump(format!("ptys:{project}"));
    Ok(json!({"id": id}))
}

pub(super) fn input(project: &str, params: &Value) -> Result<Value> {
    let pty = find(project, super::field(params, "id")?)?;
    let data = params["data"].as_str().ok_or("Missing data.")?;
    if data.len() > 64 * 1024 {
        return Err("Send at most 64 KiB at a time.".into());
    }
    if !pty.running() {
        return Err("This shell has exited.".into());
    }
    // Typing puts the view back at the bottom, like a desktop terminal.
    pty.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
    pty.sender()?
        .send(Msg::Input(Cow::Owned(data.as_bytes().to_vec())))
        .map_err(|_| "This shell has exited.")?;
    Ok(json!({"accepted": true}))
}

pub(super) fn resize(project: &str, params: &Value) -> Result<Value> {
    let pty = find(project, super::field(params, "id")?)?;
    let (cols, rows) = size(params);
    let mut term = pty.term.lock();
    if term.columns() != cols || term.screen_lines() != rows {
        term.resize(Size { cols, rows });
        drop(term);
        let _ = pty.sender()?.send(Msg::Resize(window(cols, rows)));
        changes::bump(format!("pty:{}", pty.id));
    }
    Ok(json!({"cols": cols, "rows": rows}))
}

pub(super) fn close(project: &str, params: &Value) -> Result<Value> {
    let id = super::field(params, "id")?;
    let pty = {
        let mut ptys = PTYS.lock().unwrap();
        let index = ptys.iter().position(|pty| pty.id == id && pty.project == project).ok_or("That terminal has closed.")?;
        ptys.remove(index)
    };
    if let Ok(sender) = pty.sender() {
        let _ = sender.send(Msg::Shutdown);
    }
    changes::bump(format!("ptys:{project}"));
    Ok(json!({"closed": true}))
}

/// The visible rows as runs of styled text, `offset` rows back into the
/// scrollback. Colours are 0xRRGGBB, or null for the client's default.
pub(super) fn screen(project: &str, params: &Value) -> Result<Value> {
    let pty = find(project, super::field(params, "id")?)?;
    let term = pty.term.lock();
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    let history = grid.history_size();
    let mode = *term.mode();
    let alt = mode.contains(TermMode::ALT_SCREEN);
    let offset = if alt { 0 } else { (params["offset"].as_u64().unwrap_or(0) as usize).min(history) };
    let colors = term.colors();
    let resolve = |color: Color| -> Option<u32> {
        let index = match color {
            Color::Spec(rgb) => return Some(u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b)),
            Color::Indexed(index) => index as usize,
            Color::Named(named) => match named as usize {
                index @ 0..16 => index,
                index @ 259..=266 => index - 259,
                _ => return None,
            },
        };
        let rgb = colors[index].map(|rgb| u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b));
        Some(rgb.unwrap_or_else(|| ansi(index)))
    };
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let line = &grid[Line(row as i32 - offset as i32)];
        let mut runs: Vec<Value> = Vec::new();
        let mut text = String::new();
        let mut style: Option<(Option<u32>, Option<u32>, u8)> = None;
        for col in 0..cols {
            let cell = &line[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let (mut fg, mut bg) = (resolve(cell.fg), resolve(cell.bg));
            if cell.fg == Color::Named(NamedColor::Foreground) || matches!(cell.fg, Color::Named(NamedColor::DimForeground | NamedColor::BrightForeground)) {
                fg = None;
            }
            if cell.bg == Color::Named(NamedColor::Background) {
                bg = None;
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
                fg = fg.or(Some(DEFAULT_BG));
                bg = bg.or(Some(DEFAULT_FG));
            }
            let mut flags = 0u8;
            if cell.flags.contains(Flags::BOLD) { flags |= 1 }
            if cell.flags.contains(Flags::DIM) { flags |= 2 }
            if cell.flags.contains(Flags::ITALIC) { flags |= 4 }
            if cell.flags.intersects(Flags::ALL_UNDERLINES) { flags |= 8 }
            let hidden = cell.flags.contains(Flags::HIDDEN);
            let next = (fg, bg, flags);
            if style != Some(next) {
                if let Some((fg, bg, flags)) = style.take() {
                    runs.push(json!({"t": std::mem::take(&mut text), "fg": fg, "bg": bg, "f": flags}));
                }
                style = Some(next);
            }
            text.push(if hidden || cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c });
            if let Some(extra) = cell.zerowidth() {
                text.extend(extra);
            }
        }
        if let Some((fg, bg, flags)) = style {
            runs.push(json!({"t": text, "fg": fg, "bg": bg, "f": flags}));
        }
        // Trailing blanks with no background draw nothing.
        while let Some(last) = runs.last_mut() {
            if !last["bg"].is_null() {
                break;
            }
            let trimmed = last["t"].as_str().unwrap_or_default().trim_end().to_owned();
            if trimmed.is_empty() {
                runs.pop();
            } else {
                last["t"] = json!(trimmed);
                break;
            }
        }
        lines.push(json!(runs));
    }
    let cursor = grid.cursor.point;
    let visible = offset == 0
        && mode.contains(TermMode::SHOW_CURSOR)
        && term.cursor_style().shape != CursorShape::Hidden;
    let exit = *pty.shared.exit.lock().unwrap();
    Ok(json!({
        "id": pty.id, "title": pty.title(), "cols": cols, "rows": rows,
        "running": exit.is_none(), "exit_code": exit.flatten(),
        "cursor": {"row": cursor.line.0, "col": cursor.column.0, "visible": visible},
        "lines": lines, "history": if alt { 0 } else { history }, "offset": offset,
        "alt": alt, "app_cursor": mode.contains(TermMode::APP_CURSOR),
        "bracketed_paste": mode.contains(TermMode::BRACKETED_PASTE),
    }))
}

const DEFAULT_FG: u32 = 0xe6e6e6;
const DEFAULT_BG: u32 = 0x0a0a0a;

/// The xterm palette: 16 named colours, a 6×6×6 cube, then greys.
fn ansi(index: usize) -> u32 {
    const NAMED: [u32; 16] = [
        0x1c1c1c, 0xff6b5e, 0x5fd38d, 0xf2c94c, 0x6aa7ff, 0xc792ea, 0x5ccfe6, 0xd0d0d0,
        0x6c6c6c, 0xff8a80, 0x7ee2a8, 0xffd866, 0x8ab8ff, 0xd7a9f5, 0x89ddf0, 0xffffff,
    ];
    match index {
        0..16 => NAMED[index],
        16..232 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { 55 + v as u32 * 40 };
            level(i / 36) << 16 | level(i / 6 % 6) << 8 | level(i % 6)
        }
        _ => {
            let v = 8 + (index.min(255) - 232) as u32 * 10;
            v << 16 | v << 8 | v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_runs_what_is_typed_and_shows_it() {
        let dir = std::env::temp_dir();
        let id = open("test", &dir, &json!({"cols": 60, "rows": 10})).unwrap()["id"].as_str().unwrap().to_owned();
        input("test", &json!({"id": id, "data": "echo vibe-$((40+2))\r"})).unwrap();
        let mut seen = false;
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let screen = screen("test", &json!({"id": id})).unwrap();
            assert_eq!((screen["cols"].as_u64(), screen["rows"].as_u64()), (Some(60), Some(10)));
            if screen["lines"].to_string().contains("vibe-42") {
                seen = true;
                break;
            }
        }
        assert!(seen, "the shell's output never reached the screen");
        resize("test", &json!({"id": id, "cols": 40, "rows": 8})).unwrap();
        assert_eq!(screen("test", &json!({"id": id})).unwrap()["cols"], 40);
        assert_eq!(list("test").as_array().unwrap().len(), 1);
        close("test", &json!({"id": id})).unwrap();
        assert!(list("test").as_array().unwrap().is_empty());
    }

    #[test]
    fn palette_covers_cube_and_greys() {
        assert_eq!(ansi(16), 0);
        assert_eq!(ansi(231), 0xffffff);
        assert_eq!(ansi(232), 0x080808);
    }
}
