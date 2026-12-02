//! The terminal drawer: real shells in a PTY under the conversation.
//!
//! `alacritty_terminal` runs the shell and parses its output into a grid on
//! its own thread; gx only draws that grid and turns keystrokes into the
//! bytes a terminal would send.

use std::{
    borrow::Cow,
    cell::Cell as StdCell,
    path::Path,
    rc::Rc,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Row, Scroll},
    index::{Column, Line, Point as GridPoint, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{cell::{Cell, Flags}, color, Config, Term, TermMode},
    tty,
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{
    canvas, div, prelude::*, Bounds, ClipboardItem, Context, DispatchPhase, ElementId, ElementInputHandler, FontStyle, FontWeight, Hsla, KeyDownEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollWheelEvent, SharedString,
    StrikethroughStyle, StyledText, TextRun, UnderlineStyle, Window,
};

use serde_json::Value;

use crate::{
    browser_mcp::Call,
    compose::Attachment,
    theme::{self, px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, FAINT, HOVER_BG, INK, MUTED},
};

const FONT: &str = crate::platform::MONO_FONT;
const FONT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 1.35;
const PAD_X: f32 = 14.;
const HEADER_H: f32 = 34.;
const MIN_H: f32 = 120.;

/// Forwards terminal events to the UI thread.
#[derive(Clone)]
struct Listener(Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
        crate::wake::poke();
    }
}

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

pub struct Session {
    id: u64,
    term: Arc<FairMutex<Term<Listener>>>,
    tx: Tx,
    /// Pictures the program drew (kitty graphics), for shells in the terminal host.
    graphics: Arc<std::sync::Mutex<crate::kitty::Graphics>>,
    events: Receiver<Event>,
    title: String,
    remote: Option<crate::remote::Host>,
    size: (usize, usize),
    cell: (f32, f32),
    exited: bool,
    /// Exit code, once a command tab's program has finished.
    exit_code: Option<i32>,
    /// Set for tabs the agent started: the command they run. They stay open
    /// after it finishes so you can read the output.
    command: Option<String>,
    /// The pointer while selecting, even when it leaves the pane.
    selection_pointer: Option<Point<Pixels>>,
    logical_cell: (f32, f32),
    /// Fraction of a row hidden above the viewport, per pane.
    scroll_fraction: f32,
    /// Fractional input for programs that consume whole-line mouse reports.
    program_scroll: f32,
    row_cache: RowCache,
    /// Where the selection last ended, so a move within the same cell doesn't redraw.
    sel_last: Option<(GridPoint, Side)>,
    /// The cell and button last reported to a program that asked for the mouse.
    mouse_last: Option<(usize, usize, u8)>,
    /// Whether the program was last told it has focus (for focus reporting).
    focus_in: Option<bool>,
    /// The terminal host's id for this shell, when it runs there.
    keep: Option<u64>,
    /// Where its pane was drawn last frame, for mapping mouse positions.
    origin: Rc<StdCell<Point<Pixels>>>,
}

/// What a tab runs.
struct Launch {
    program: String,
    args: Vec<String>,
    cwd: Option<std::path::PathBuf>,
    drain_on_exit: bool,
    #[cfg(windows)]
    escape_args: bool,
}

/// Where a tab's keystrokes and size changes go: alacritty's own loop, or
/// gx's (for shells in the terminal host, which also reads pictures).
enum Tx {
    Loop(EventLoopSender),
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    Own(Sender<IoMsg>),
}

enum IoMsg {
    Input(Cow<'static, [u8]>),
    Resize(WindowSize),
    Shutdown,
}

impl Tx {
    fn input(&self, bytes: Cow<'static, [u8]>) {
        match self {
            Tx::Loop(tx) => {
                let _ = tx.send(Msg::Input(bytes));
            }
            Tx::Own(tx) => {
                let _ = tx.send(IoMsg::Input(bytes));
            }
        }
    }

    fn resize(&self, ws: WindowSize) {
        match self {
            Tx::Loop(tx) => {
                let _ = tx.send(Msg::Resize(ws));
            }
            Tx::Own(tx) => {
                let _ = tx.send(IoMsg::Resize(ws));
            }
        }
    }

    fn shutdown(&self) {
        match self {
            Tx::Loop(tx) => {
                let _ = tx.send(Msg::Shutdown);
            }
            Tx::Own(tx) => {
                let _ = tx.send(IoMsg::Shutdown);
            }
        }
    }
}

/// A shell in the terminal host, read and written by two threads of gx's
/// own: the reader feeds alacritty's parser and pulls out picture commands
/// in step with the text, so each lands where the cursor was. None if the
/// host can't be reached.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_hosted(
    spawn: &crate::pty_host::Spawn,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    graphics: Arc<std::sync::Mutex<crate::kitty::Graphics>>,
) -> Option<Tx> {
    let (out, mut input) = crate::pty_host::connect_shell(spawn).ok()?;
    let closer = out.try_clone().ok()?;
    let (tx, rx) = mpsc::channel::<IoMsg>();
    std::thread::Builder::new()
        .name("gx-term-write".into())
        .spawn(move || {
            while let Ok(msg) = rx.recv() {
                match msg {
                    IoMsg::Input(b) => {
                        if crate::pty_host::send_input(&mut input, &b).is_err() {
                            break;
                        }
                    }
                    IoMsg::Resize(ws) => {
                        let _ = crate::pty_host::send_resize(&mut input, ws);
                    }
                    IoMsg::Shutdown => break,
                }
            }
            // Ends the reader too.
            let _ = closer.shutdown(std::net::Shutdown::Both);
        })
        .ok()?;
    let replies = tx.clone();
    std::thread::Builder::new()
        .name("gx-term-read".into())
        .spawn(move || read_loop(out, term, listener, graphics, replies))
        .ok()?;
    Some(Tx::Own(tx))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn start_hosted(
    _: &crate::pty_host::Spawn,
    _: Arc<FairMutex<Term<Listener>>>,
    _: Listener,
    _: Arc<std::sync::Mutex<crate::kitty::Graphics>>,
) -> Option<Tx> {
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_loop(
    mut out: std::os::unix::net::UnixStream,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    graphics: Arc<std::sync::Mutex<crate::kitty::Graphics>>,
    replies: Sender<IoMsg>,
) {
    use std::io::{ErrorKind, Read};

    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use crate::kitty::{Cursor, Piece, Splitter};

    let mut parser: Processor<StdSyncHandler> = Processor::new();
    let mut split = Splitter::default();
    let mut buf = vec![0u8; 64 * 1024];
    let mut alt = false;
    loop {
        // A synchronized update (mode 2026) is shown when it ends or times out.
        let deadline = parser.sync_timeout().sync_timeout();
        let wait = deadline.map(|t| t.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)));
        let _ = out.set_read_timeout(wait);
        match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let mut t = term.lock();
                for piece in split.feed(&buf[..n]) {
                    match piece {
                        Piece::Text(bytes) => parser.advance(&mut *t, &bytes),
                        Piece::Graphics(body) => {
                            // Text held back for a synchronized update goes first,
                            // so the cursor is where the program put it.
                            if parser.sync_timeout().sync_timeout().is_some() {
                                parser.stop_sync(&mut *t);
                            }
                            let cursor = {
                                let g = t.grid();
                                Cursor {
                                    row: g.history_size() as i64 + g.cursor.point.line.0 as i64,
                                    col: g.cursor.point.column.0,
                                    alt: t.mode().contains(TermMode::ALT_SCREEN),
                                }
                            };
                            let done = graphics.lock().unwrap().handle(&body, &cursor);
                            if let Some(reply) = done.reply {
                                let _ = replies.send(IoMsg::Input(reply.into_bytes().into()));
                            }
                            // Past the picture: its last row, the column after it.
                            if let Some((rows, cols)) = done.advance {
                                let mut mv = "\n".repeat(rows.saturating_sub(1) as usize);
                                mv.push_str(&format!("\x1b[{cols}C"));
                                parser.advance(&mut *t, mv.as_bytes());
                            }
                        }
                    }
                }
                let now_alt = t.mode().contains(TermMode::ALT_SCREEN);
                if alt && !now_alt {
                    graphics.lock().unwrap().clear_alt();
                }
                alt = now_alt;
                drop(t);
                listener.send_event(Event::Wakeup);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if deadline.is_some_and(|t| t <= Instant::now()) {
                    parser.stop_sync(&mut *term.lock());
                    listener.send_event(Event::Wakeup);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // The shell ended (or the tab closed).
    term.lock().exit();
}

impl Session {
    /// A login shell, or with `command`, that one command run by the shell.
    /// With `keep`, the shell runs in the terminal host under that id and
    /// outlives gx (see `pty_host`); if it's already running there, this
    /// connects back to it.
    fn spawn(id: u64, dir: &Path, cols: usize, rows: usize, command: Option<&str>, keep: Option<u64>) -> Result<Self, String> {
        let shell = crate::platform::Shell::detect();
        let title = match command {
            Some(c) => c.to_string(),
            None => shell.program.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        };
        let launch = Launch {
            program: shell.tty_program(),
            args: shell.args(command),
            cwd: Some(dir.to_path_buf()),
            drain_on_exit: command.is_some(),
            #[cfg(windows)]
            escape_args: shell.escape_args(),
        };
        Self::spawn_pty(id, (cols, rows), launch, title, command, None, keep)
    }

    fn spawn_remote(
        id: u64,
        size: (usize, usize),
        host: crate::remote::Host,
        folder: Option<&Path>,
        command: Option<&str>,
        keep: Option<u64>,
    ) -> Result<Self, String> {
        let ssh = crate::remote::ssh_program()?;
        let program = ssh.to_string_lossy();
        // ConPTY inserts the program verbatim into CreateProcessW.
        let program = if cfg!(windows) { format!("\"{program}\"") } else { program.into_owned() };
        let mut args = host.ssh_args();
        if let Some(folder) = folder {
            let script = command.unwrap_or(r#"exec "${SHELL:-/bin/sh}" -l"#);
            args.push(crate::remote::in_folder(folder, script));
        }
        let launch = Launch {
            program,
            args,
            cwd: crate::platform::home_dir(),
            drain_on_exit: true,
            #[cfg(windows)]
            escape_args: true,
        };
        let title = command.map(str::to_string).unwrap_or_else(|| format!("SSH {}", host.target()));
        Self::spawn_pty(id, size, launch, title, command, Some(host), keep)
    }

    fn spawn_pty(
        id: u64,
        (cols, rows): (usize, usize),
        launch: Launch,
        title: String,
        command: Option<&str>,
        remote: Option<crate::remote::Host>,
        keep: Option<u64>,
    ) -> Result<Self, String> {
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "gx")];
        let ws = WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: 8, cell_height: 16 };
        let (etx, erx) = mpsc::channel();
        let listener = Listener(etx);
        let config = Config { scrolling_history: 10_000, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &Size { cols, rows }, listener.clone())));
        let graphics: Arc<std::sync::Mutex<crate::kitty::Graphics>> = Default::default();
        // In the terminal host when asked (and it can start); else right here.
        let hosted = keep.filter(|_| crate::pty_host::enabled()).and_then(|keep| {
            let spawn = crate::pty_host::Spawn {
                id: keep,
                program: launch.program.clone(),
                args: launch.args.clone(),
                cwd: launch.cwd.clone(),
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                cols: cols as u16,
                rows: rows as u16,
                cell_w: 8,
                cell_h: 16,
            };
            start_hosted(&spawn, term.clone(), listener.clone(), graphics.clone())
        });
        let hosted_ok = hosted.is_some();
        let tx = match hosted {
            Some(tx) => tx,
            None => {
                let mut opts = tty::Options {
                    shell: Some(tty::Shell::new(launch.program, launch.args)),
                    working_directory: launch.cwd,
                    drain_on_exit: launch.drain_on_exit,
                    #[cfg(windows)]
                    escape_args: launch.escape_args,
                    ..Default::default()
                };
                for (k, v) in env {
                    opts.env.insert(k.into(), v.into());
                }
                let pty = tty::new(&opts, ws, id).map_err(|e| format!("Couldn't start {title}: {e}"))?;
                let ev = EventLoop::new(term.clone(), listener, pty, false, false).map_err(|e| e.to_string())?;
                let tx = ev.channel();
                ev.spawn();
                Tx::Loop(tx)
            }
        };
        Ok(Self {
            id,
            term,
            tx,
            graphics,
            events: erx,
            title,
            remote,
            size: (cols, rows),
            cell: (8., 16.),
            exited: false,
            exit_code: None,
            command: command.map(str::to_string),
            selection_pointer: None,
            logical_cell: (8., 16.),
            scroll_fraction: 0.,
            program_scroll: 0.,
            row_cache: RowCache::default(),
            sel_last: None,
            mouse_last: None,
            focus_in: None,
            keep: keep.filter(|_| hosted_ok),
            origin: Default::default(),
        })
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.tx.input(bytes.into());
    }

    /// `cell`: one cell's size in device pixels, which is what programs drawing
    /// pictures are told.
    fn resize(&mut self, cols: usize, rows: usize, cell: (f32, f32)) {
        if cell != self.cell {
            self.cell = cell;
            self.graphics.lock().unwrap().cell_px = cell;
        }
        if (cols, rows) == self.size || cols == 0 || rows == 0 {
            return;
        }
        self.size = (cols, rows);
        self.scroll_fraction = 0.;
        self.term.lock().resize(Size { cols, rows });
        self.tx.resize(WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell.0.round() as u16,
            cell_height: cell.1.round() as u16,
        });
    }

    /// Applies what the shell reported since last frame. True if the screen changed.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.events.try_recv() {
            // Scroll already invalidates the pane when its viewport changes.
            if matches!(ev, Event::MouseCursorDirty) {
                continue;
            }
            changed = true;
            match ev {
                // A command tab keeps the command as its name.
                Event::Title(t) if self.command.is_none() && self.remote.is_none() => self.title = t,
                Event::ResetTitle => {}
                Event::PtyWrite(s) => self.write(s.into_bytes()),
                Event::ColorRequest(i, f) => {
                    let c = self.term.lock().colors()[i].unwrap_or_else(|| palette(i));
                    self.write(f(c).into_bytes());
                }
                Event::TextAreaSizeRequest(f) => {
                    let (cols, rows) = self.size;
                    self.write(
                        f(WindowSize {
                            num_lines: rows as u16,
                            num_cols: cols as u16,
                            cell_width: self.cell.0 as u16,
                            cell_height: self.cell.1 as u16,
                        })
                        .into_bytes(),
                    );
                }
                Event::ClipboardStore(_, text) if self.remote.is_none() => {
                    CLIPBOARD_OUT.with(|c| c.set(Some(text)));
                }
                Event::ChildExit(status) => {
                    self.exited = true;
                    self.exit_code = Some(status.code().unwrap_or(-1));
                }
                Event::Exit => self.exited = true,
                _ => {}
            }
        }
        changed
    }
}

impl Session {
    fn scroll_viewport(&mut self, delta: f32) -> bool {
        let mut term = self.term.lock();
        let grid = term.grid();
        let offset = grid.display_offset() as i32;
        let fraction = if offset == 0 { 0. } else { self.scroll_fraction };
        let (next, next_fraction) = scroll_position(offset, fraction, delta, grid.history_size());
        if next != offset {
            term.scroll_display(Scroll::Delta(next - offset));
        }
        self.scroll_fraction = next_fraction;
        next != offset || next_fraction != fraction
    }

    fn selection_point(&self, pos: Point<Pixels>, term: &Term<Listener>) -> (GridPoint, Side) {
        let origin = self.origin.get();
        let (cell_w, line_h) = self.logical_cell;
        let (cols, rows) = self.size;
        let grid = term.grid();
        let offset = grid.display_offset() as i32;
        let fraction = if offset == 0 { 0. } else { self.scroll_fraction };
        let x = f32::from(pos.x - origin.x) / cell_w;
        let y = f32::from(pos.y - origin.y) / line_h;
        let col = (x as usize).min(cols - 1);
        let row = ((y + fraction).floor() as i32).clamp(0, rows as i32 - i32::from(fraction == 0.));
        let side = if x - (col as f32) < 0.5 { Side::Left } else { Side::Right };
        (GridPoint::new(Line(row - offset), Column(col)), side)
    }

    fn extend_selection(&mut self, pos: Point<Pixels>) -> bool {
        let mut term = self.term.lock();
        let p = self.selection_point(pos, &term);
        if self.sel_last == Some(p) {
            return false;
        }
        let Some(selection) = term.selection.as_mut() else { return false };
        selection.update(p.0, p.1);
        self.sel_last = Some(p);
        true
    }

    fn finish_selection(&mut self) -> bool {
        if self.selection_pointer.take().is_none() {
            return false;
        }
        self.sel_last = None;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(|selection| selection.is_empty()) {
            term.selection = None;
        }
        true
    }

    /// The last `max_lines` lines of output, scrollback included, as plain text.
    fn text(&self, max_lines: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        let mut lines: Vec<String> = Vec::new();
        let mut current = String::new();
        for l in top..=bottom {
            let row = &grid[Line(l)];
            let cols = grid.columns();
            for c in 0..cols {
                let cell = &row[Column(c)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                current.push(if cell.c == '\0' { ' ' } else { cell.c });
            }
            // A wrapped line continues on the next row.
            if !row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                lines.push(current.trim_end().to_string());
                current.clear();
            }
        }
        if !current.is_empty() {
            lines.push(current.trim_end().to_string());
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let start = lines.len().saturating_sub(max_lines);
        let cut = if start > 0 { format!("… ({start} earlier lines)\n") } else { String::new() };
        cut + &lines[start..].join("\n")
    }

    fn status(&self) -> String {
        match (self.exited, self.exit_code) {
            (true, Some(c)) => format!("exited with code {c}"),
            (true, None) => "exited".into(),
            _ => "running".into(),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.tx.shutdown();
        // A tab closed (or its workspace) ends its shell; quitting gx keeps it.
        if let Some(id) = self.keep.filter(|_| !crate::pty_host::is_quitting()) {
            crate::pty_host::kill(id);
        }
    }
}

thread_local! {
    /// Text a program asked to put on the clipboard (OSC 52), picked up on the UI thread.
    static CLIPBOARD_OUT: StdCell<Option<String>> = const { StdCell::new(None) };
}

#[derive(Default)]
pub struct Terminal {
    pub open: bool,
    /// Keystrokes go to the shell rather than the prompt.
    pub focused: bool,
    tabs: Vec<Session>,
    active: usize,
    next_id: u64,
    /// Drawer height in unscaled points.
    height: Option<f32>,
    dragging_divider: bool,
    error: Option<String>,
    /// Where the grid was drawn last frame, for mapping mouse positions.
    grid_origin: Rc<StdCell<Point<Pixels>>>,
    /// Width available to the grid last frame, in window pixels.
    avail_w: f32,
    /// Agent `terminal_run` calls waiting for their command to finish.
    runs: Vec<Run>,
    pictures: Pictures,
    /// The header's tabs, each a set of panes side by side or stacked
    /// (leaves are tab ids in `tabs`).
    groups: Vec<Group>,
    /// A divider between panes being dragged: which split, its axis, its area.
    pane_drag: Option<(Vec<bool>, crate::shell::Axis, crate::shell::Rect)>,
}

struct Group {
    tree: crate::shell::Node,
    /// The pane last used, which gets the keyboard when the tab comes back.
    focus: u64,
}

/// Programs' pictures uploaded for drawing, by tab and image id.
#[derive(Default)]
struct Pictures {
    uploaded: std::collections::HashMap<(u64, u32), (u64, Arc<gpui::RenderImage>)>,
    /// Replaced uploads, freed on the next draw.
    retired: Vec<Arc<gpui::RenderImage>>,
}

struct Run {
    tab: u64,
    reply: mpsc::Sender<Result<String, String>>,
    deadline: Instant,
    max_lines: usize,
}

impl Terminal {
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|s| s.id == id)
    }

    fn by_id_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.tabs.iter_mut().find(|s| s.id == id)
    }

    fn group_of(&self, id: u64) -> Option<usize> {
        self.groups.iter().position(|g| g.tree.contains(id))
    }

    fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|s| s.id)
    }

    /// Give pane `id` the keyboard (and its tab the front).
    fn focus_session(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.active = i;
        }
        if let Some(g) = self.group_of(id) {
            self.groups[g].focus = id;
        }
    }

    /// Add a shell: as a new tab, or with `split` beside the pane in front.
    fn add(&mut self, s: Session, split: Option<crate::shell::Axis>) {
        let id = s.id;
        let beside = self.active_id().and_then(|a| self.group_of(a).map(|g| (a, g)));
        self.tabs.push(s);
        match (split, beside) {
            (Some(axis), Some((at, g))) => self.groups[g].tree.split(at, axis, id),
            _ => self.groups.push(Group { tree: crate::shell::Node::Leaf(id), focus: id }),
        }
        self.focus_session(id);
    }

    /// A new shell in place of tab `i` (a closed SSH session reconnecting).
    fn replace_at(&mut self, i: usize, s: Session) {
        let (old, new) = (self.tabs[i].id, s.id);
        self.tabs[i] = s;
        for g in &mut self.groups {
            g.tree.replace(old, new);
            if g.focus == old {
                g.focus = new;
            }
        }
    }

    /// Take tab `i` away; its pane's room goes to its neighbour, which gets the keyboard.
    fn remove_at(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let id = self.tabs[i].id;
        let was_active = i == self.active;
        self.tabs.remove(i);
        if i < self.active {
            self.active -= 1;
        }
        let mut next = None;
        self.groups.retain_mut(|g| {
            if !g.tree.contains(id) {
                return true;
            }
            match g.tree.clone().remove(id) {
                Some(t) => {
                    g.tree = t;
                    if g.focus == id {
                        let mut l = Vec::new();
                        g.tree.leaves(&mut l);
                        g.focus = l[0];
                    }
                    next = Some(g.focus);
                    true
                }
                None => false,
            }
        });
        if self.tabs.is_empty() {
            self.active = 0;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            if let Some(n) = next.filter(|_| was_active).and_then(|n| self.index_of(n)) {
                self.active = n;
            }
        }
    }

    /// The panes of the tab in front.
    fn front_group(&self) -> Option<&Group> {
        self.active_id().and_then(|a| self.group_of(a)).map(|g| &self.groups[g])
    }

    /// Move the keyboard to the next (or previous) pane in the tab.
    fn cycle_pane(&mut self, back: bool) {
        let Some(g) = self.front_group() else { return };
        let mut l = Vec::new();
        g.tree.leaves(&mut l);
        let Some(at) = self.active_id().and_then(|a| l.iter().position(|x| *x == a)) else { return };
        let n = l.len();
        let next = l[if back { (at + n - 1) % n } else { (at + 1) % n }];
        self.focus_session(next);
    }

    fn current(&mut self) -> Option<&mut Session> {
        self.tabs.get_mut(self.active)
    }

    fn by_id(&self, id: u64) -> Option<&Session> {
        self.tabs.iter().find(|s| s.id == id)
    }

    /// The tab a tool call names by `tab` id, else the one in front.
    fn pick(&self, args: &Value) -> Result<&Session, String> {
        let session = match args.get("tab").and_then(Value::as_u64) {
            Some(id) => self.by_id(id).ok_or_else(|| format!("No terminal tab {id}. Call terminal_list to see them.")),
            None => self.tabs.get(self.active).ok_or_else(|| "No terminal is open.".to_string()),
        }?;
        if session.remote.is_some() {
            return Err("Select a local terminal tab to use this tool.".into());
        }
        Ok(session)
    }
}

// ---------- drawer ----------

impl Gx {
    /// ⌃`: open the drawer, focus it, or close it when it already has focus.
    pub fn toggle_terminal(&mut self) {
        let t = &mut self.term;
        if !t.open {
            self.open_terminal();
        } else if t.focused {
            t.open = false;
            t.focused = false;
        } else {
            t.focused = true;
        }
    }

    pub fn open_terminal(&mut self) {
        self.make_room(crate::docks::Tool::Terminal);
        self.term.open = true;
        self.term.focused = true;
        if self.term.tabs.is_empty() {
            self.new_terminal_tab();
        }
    }

    pub fn new_terminal_tab(&mut self) {
        self.open_terminal_tab(rand::random(), None);
    }

    /// Split the pane in front, starting a shell beside (or below) it.
    pub fn split_terminal(&mut self, axis: crate::shell::Axis) {
        if self.term.tabs.is_empty() {
            self.open_terminal();
            return;
        }
        self.make_room(crate::docks::Tool::Terminal);
        self.open_terminal_tab(rand::random(), Some(axis));
    }

    /// A shell kept in the terminal host as `keep`: a new shell, or the one
    /// already running there under that id. A tab of its own, or with
    /// `split`, a pane beside the one in front.
    fn open_terminal_tab(&mut self, keep: u64, split: Option<crate::shell::Axis>) {
        self.term.next_id += 1;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let session = match &self.remote_host {
            Some(host) => Session::spawn_remote(self.term.next_id, (cols, rows), host.shell_only(), Some(&self.workspace), None, Some(keep)),
            None => Session::spawn(self.term.next_id, &self.workspace, cols, rows, None, Some(keep)),
        };
        match session {
            Ok(s) => {
                self.term.add(s, split);
                self.term.error = None;
            }
            Err(e) => self.term.error = Some(e),
        }
        self.term.open = true;
        self.term.focused = true;
    }

    /// The terminal host's ids for this workspace's shells, which of those
    /// is in front, and how each tab's panes split (leaves index the ids).
    pub(crate) fn kept_terminals(&self) -> (Vec<u64>, usize, Vec<crate::session::SavedNode>) {
        let kept: Vec<(u64, u64)> = self.term.tabs.iter().filter(|s| !s.exited).filter_map(|s| s.keep.map(|k| (s.id, k))).collect();
        let front = self.term.active_id().and_then(|a| kept.iter().position(|(id, _)| *id == a)).unwrap_or(0);
        let index = |id: u64| kept.iter().position(|(t, _)| *t == id);
        let layouts = self.term.groups.iter().filter_map(|g| crate::session::SavedNode::from_node(&g.tree, &index)).collect();
        (kept.into_iter().map(|(_, k)| k).collect(), front, layouts)
    }

    /// Connect back to shells from the last launch, `front` in front, split
    /// as `layouts` says. One that's gone starts afresh in the same folder.
    pub(crate) fn reopen_terminals(&mut self, ids: &[u64], front: usize, layouts: &[crate::session::SavedNode]) {
        let first = self.term.tabs.len();
        for id in ids {
            self.open_terminal_tab(*id, None);
        }
        let opened: Vec<u64> = self.term.tabs[first..].iter().map(|s| s.id).collect();
        if !layouts.is_empty() && opened.len() == ids.len() {
            let id_of = |i: usize| opened.get(i).copied();
            let mut groups: Vec<Group> = layouts
                .iter()
                .filter_map(|l| l.to_node(&id_of))
                .map(|tree| {
                    let mut l = Vec::new();
                    tree.leaves(&mut l);
                    Group { focus: l[0], tree }
                })
                .collect();
            // Shells the layouts don't place get tabs of their own.
            for id in &opened {
                if !groups.iter().any(|g| g.tree.contains(*id)) {
                    groups.push(Group { tree: crate::shell::Node::Leaf(*id), focus: *id });
                }
            }
            self.term.groups.retain(|g| !opened.iter().any(|id| g.tree.contains(*id)));
            self.term.groups.extend(groups);
        }
        if let Some(id) = opened.get(front).or(opened.first()) {
            self.term.focus_session(*id);
        }
    }

    pub(crate) fn connect_remote(&mut self, host: crate::remote::Host) -> Result<(), String> {
        let tabs = &self.term.tabs;
        let previous = tabs.iter().position(|session| session.remote.as_ref() == Some(&host) && session.exited);
        let running = tabs.iter().position(|session| session.remote.as_ref() == Some(&host) && !session.exited);
        if let Some(index) = running.filter(|_| host.local_ports().next().is_some()) {
            self.term.active = index;
        } else {
            self.term.next_id += 1;
            let size = tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
            let folder = self.remote_host.as_ref().filter(|current| current.target() == host.target()).map(|_| self.workspace.as_path());
            let session = Session::spawn_remote(self.term.next_id, size, host, folder, None, Some(rand::random()))?;
            if let Some(index) = previous {
                self.term.replace_at(index, session);
                self.term.active = index;
            } else {
                self.term.add(session, None);
            }
        }
        self.make_room(crate::docks::Tool::Terminal);
        self.term.error = None;
        self.term.open = true;
        self.term.focused = true;
        Ok(())
    }

    pub(crate) fn active_remote_shell(&self) -> Option<crate::remote::Host> {
        self.term.tabs.get(self.term.active)?.remote.as_ref().map(crate::remote::Host::shell_only)
    }

    pub(crate) fn forwarded_ports(&self) -> impl Iterator<Item = u16> + '_ {
        self.term.tabs.get(self.term.active).filter(|s| !s.exited)
            .and_then(|s| s.remote.as_ref()).into_iter().flat_map(crate::remote::Host::local_ports)
    }

    fn close_terminal_tab(&mut self, i: usize) {
        self.term.remove_at(i);
        if self.term.tabs.is_empty() {
            self.term.open = false;
            self.term.focused = false;
            self.term.active = 0;
        } else {
            self.term.active = self.term.active.min(self.term.tabs.len() - 1);
        }
    }

    /// Called every frame from `tick`.
    /// A drag-select is held past the edge, scrolling the terminal.
    pub fn terminal_hot(&self) -> bool {
        self.window_active && self.term.tabs.iter().any(|s| s.selection_pointer.is_some())
    }

    pub fn tick_terminal(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        let selecting = self.term.active_id().filter(|_| self.term.open && self.window_active);
        for s in &mut self.term.tabs {
            changed |= s.drain();
            if let Some(pos) = s.selection_pointer {
                if selecting == Some(s.id) {
                    let line_h = s.logical_cell.1;
                    let y = f32::from(pos.y - s.origin.get().y);
                    let rows = s.size.1 as f32;
                    if let Some(lines) = selection_edge_scroll(y / line_h, rows) {
                        changed |= s.scroll_viewport(lines);
                        changed |= s.extend_selection(pos);
                    }
                } else {
                    changed |= s.finish_selection();
                }
            }
        }
        if let Some(text) = CLIPBOARD_OUT.with(|c| c.take()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        changed |= self.service_runs();
        self.report_terminal_focus();
        let before = self.term.tabs.len();
        let mut i = 0;
        while i < self.term.tabs.len() {
            if self.term.tabs[i].exited && self.term.tabs[i].command.is_none() && self.term.tabs[i].remote.is_none() {
                self.close_terminal_tab(i);
            } else {
                i += 1;
            }
        }
        if changed || before != self.term.tabs.len() {
            cx.notify();
        }
    }

    /// Tell programs that asked (vim, tmux, TUIs) when the terminal gains or loses the keyboard.
    fn report_terminal_focus(&mut self) {
        let want = self.term.open && self.term.focused && self.has_focus && self.window_active;
        let active = self.term.active;
        for (i, s) in self.term.tabs.iter_mut().enumerate() {
            let f = want && i == active;
            if s.focus_in == Some(f) {
                continue;
            }
            let first = s.focus_in.is_none();
            s.focus_in = Some(f);
            if (!first || !f) && s.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
                s.write(if f { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
            }
        }
    }

    /// Root key handler: while the terminal has focus, keys go to the shell.
    pub fn terminal_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !(self.term.open && self.term.focused) {
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let macos = cfg!(target_os = "macos");
        if (macos && m.platform) || (!macos && m.control && m.shift && !m.alt) {
            match ks.key.as_str() {
                "c" if !macos || !m.shift => {
                    let text = self.term.current().and_then(|s| s.term.lock().selection_to_string());
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        cx.stop_propagation();
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.paste_into_terminal(&text);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                "l" => {
                    if self.terminal_selection_to_chat() {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
                "t" => {
                    self.new_terminal_tab();
                    cx.stop_propagation();
                    cx.notify();
                }
                // ⌘D splits right, ⇧⌘D down (Ctrl+Shift+D / Ctrl+Shift+E elsewhere).
                "d" | "e" if macos == (ks.key == "d") || !macos => {
                    let down = if macos { m.shift } else { ks.key == "e" };
                    self.split_terminal(if down { crate::shell::Axis::Column } else { crate::shell::Axis::Row });
                    cx.stop_propagation();
                    cx.notify();
                }
                // ⌘[ / ⌘]: the previous or next pane.
                "[" | "]" => {
                    self.term.cycle_pane(ks.key == "[");
                    cx.stop_propagation();
                    cx.notify();
                }
                "left" | "right" | "backspace" if macos => {
                    let bytes: &'static [u8] = match ks.key.as_str() {
                        "left" => b"\x01",
                        "right" => b"\x05",
                        _ => b"\x15",
                    };
                    self.send_to_terminal(bytes);
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        if m.platform { return; }
        let mode = self.term.current().map(|s| *s.term.lock().mode()).unwrap_or_default();
        if let Some(bytes) = key_bytes(ks, mode.contains(TermMode::APP_CURSOR), mode.contains(TermMode::DISAMBIGUATE_ESC_CODES)) {
            self.send_to_terminal(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Text from the platform input handler (typing, IME commits). True if
    /// the terminal took it.
    pub fn terminal_insert_text(&mut self, text: &str) -> bool {
        if !(self.term.open && self.term.focused) {
            return false;
        }
        if !text.is_empty() {
            self.send_to_terminal(text.as_bytes().to_vec());
        }
        true
    }

    pub fn terminal_has_focus(&self) -> bool {
        self.term.open && self.term.focused
    }

    fn send_to_terminal(&mut self, bytes: impl Into<Cow<'static, [u8]>>) {
        if let Some(s) = self.term.tabs.get_mut(self.term.active) {
            s.scroll_fraction = 0.;
            s.selection_pointer = None;
            s.sel_last = None;
            {
                let mut t = s.term.lock();
                t.scroll_display(Scroll::Bottom);
                t.selection = None;
            }
            s.write(bytes);
        }
    }

    fn paste_into_terminal(&mut self, text: &str) {
        let bracketed = self.term.current().is_some_and(|s| s.term.lock().mode().contains(TermMode::BRACKETED_PASTE));
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let out = if bracketed { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")) } else { text };
        self.send_to_terminal(out.into_bytes());
    }

    /// Drawer under the conversation. `main_w` is the width it gets, in window pixels.
    /// `fill_h`: the height to fill, in points, when a dock sizes it.
    pub fn render_terminal(&mut self, main_w: f32, fill_h: Option<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let zoom = theme::zoom();
        let font_size = FONT_SIZE * zoom;
        let line_h = (font_size * LINE_HEIGHT).round();
        let font = gpui::font(FONT);
        let ts = window.text_system();
        let cell_w = ts.advance(ts.resolve_font(&font), gpui::px(font_size), 'm').map(|s| f32::from(s.width)).unwrap_or(font_size * 0.6);

        let window_h = self.pane_rect(window).3;
        let height = fill_h.unwrap_or_else(|| self.term.height.unwrap_or(260.).clamp(MIN_H, (window_h / zoom - 140.).max(MIN_H)));
        let grid_h = height * zoom - HEADER_H * zoom - 8. * zoom;
        let grid_w = main_w - 2. * PAD_X * zoom;
        self.term.avail_w = grid_w;
        let scale = window.scale_factor();
        for old in self.term.pictures.retired.drain(..) {
            let _ = window.drop_image(old);
        }

        // The tab in front, split into panes.
        let area = crate::shell::Rect { x: 0., y: 0., w: grid_w, h: grid_h };
        let (mut leaves, mut dividers) = (Vec::new(), Vec::new());
        if let Some(g) = self.term.front_group() {
            g.tree.layout(area, &mut Vec::new(), &mut leaves, &mut dividers);
        }
        // A little room around each pane when there are several.
        let inset = if leaves.len() > 1 { 4. * zoom } else { 0. };
        for (id, r) in &mut leaves {
            *r = crate::shell::Rect { x: r.x + inset, y: r.y + inset, w: (r.w - 2. * inset).max(cell_w), h: (r.h - 2. * inset).max(line_h) };
            let cols = ((r.w / cell_w).floor() as usize).max(2);
            let rows = ((r.h / line_h).floor() as usize).max(1);
            if let Some(s) = self.term.by_id_mut(*id) {
                s.logical_cell = (cell_w, line_h);
                s.resize(cols, rows, (cell_w * scale, line_h * scale));
            }
        }

        let header = self.render_terminal_header(cx);
        let active = self.term.active_id();
        let mut panes: Vec<gpui::AnyElement> = Vec::new();
        for (id, r) in leaves.clone() {
            panes.push(self.render_terminal_pane(id, r, active == Some(id), cell_w, line_h, font_size, scale, cx));
        }
        if panes.is_empty() {
            panes.push(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(self.term.error.clone().unwrap_or_else(|| "No shell running".into()))
                    .into_any_element(),
            );
        }
        let lines: Vec<gpui::AnyElement> = dividers
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let (path, axis, area) = (d.path.clone(), d.axis, d.area);
                let grab = match d.axis {
                    crate::shell::Axis::Row => crate::shell::Rect { x: d.line.x - 3., w: d.line.w + 6., ..d.line },
                    crate::shell::Axis::Column => crate::shell::Rect { y: d.line.y - 3., h: d.line.h + 6., ..d.line },
                };
                div()
                    .id(ElementId::NamedInteger("term-pane-divider".into(), i as u64))
                    .absolute()
                    .left(gpui::px(grab.x))
                    .top(gpui::px(grab.y))
                    .w(gpui::px(grab.w))
                    .h(gpui::px(grab.h))
                    .flex()
                    .justify_center()
                    .items_center()
                    .cursor(match axis {
                        crate::shell::Axis::Row => gpui::CursorStyle::ResizeLeftRight,
                        crate::shell::Axis::Column => gpui::CursorStyle::ResizeUpDown,
                    })
                    .child(
                        div()
                            .bg(rgba(0x0000001a))
                            .when(axis == crate::shell::Axis::Row, |d| d.w(gpui::px(1.)).h_full())
                            .when(axis == crate::shell::Axis::Column, |d| d.h(gpui::px(1.)).w_full()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.term.pane_drag = Some((path.clone(), axis, area));
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element()
            })
            .collect();

        let origin = self.term.grid_origin.clone();
        let divider = div()
            .id("term-divider")
            .absolute()
            .top(px(-3.))
            .left_0()
            .right_0()
            .h(px(6.))
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.term.dragging_divider = true;
                    cx.stop_propagation();
                }),
            );

        div()
            .id("terminal")
            .relative()
            .flex_none()
            .h(px(height))
            .w_full()
            .flex()
            .flex_col()
            .when(fill_h.is_none(), |d| d.border_t_1().border_color(rgba(0x00000014)))
            .bg(rgb(0xfcfcfd))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, window, cx| {
                if this.term.dragging_divider {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.term.dragging_divider = false;
                        return;
                    }
                    let (_, top, _, h) = this.pane_rect(window);
                    this.term.height = Some((top + h - f32::from(ev.position.y)) / theme::zoom());
                    cx.notify();
                }
                // Resizing panes.
                if let Some((path, axis, area)) = this.term.pane_drag.clone() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.term.pane_drag = None;
                        return;
                    }
                    let o = this.term.grid_origin.get();
                    let r = match axis {
                        crate::shell::Axis::Row => (f32::from(ev.position.x - o.x) - area.x) / area.w,
                        crate::shell::Axis::Column => (f32::from(ev.position.y - o.y) - area.y) / area.h,
                    };
                    if let Some(g) = this.term.active_id().and_then(|a| this.term.group_of(a)) {
                        this.term.groups[g].tree.set_ratio(&path, r);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.term.dragging_divider = false;
                    this.term.pane_drag = None;
                }),
            )
            .when(fill_h.is_none(), |d| d.child(divider))
            .child(header)
            .child(
                div()
                    .id("term-grid")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .px(px(PAD_X))
                    .overflow_hidden()
                    .cursor(gpui::CursorStyle::IBeam)
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(
                                canvas(move |b: Bounds<Pixels>, _, _| origin.set(b.origin), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                            .children(panes)
                            .children(lines),
                    ),
            )
            .into_any_element()
    }

    /// One pane: a shell's screen, where the mouse selects, scrolls or goes
    /// to the program.
    #[allow(clippy::too_many_arguments)]
    fn render_terminal_pane(
        &mut self,
        id: u64,
        r: crate::shell::Rect,
        active: bool,
        cell_w: f32,
        line_h: f32,
        font_size: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(i) = self.term.index_of(id) else { return div().into_any_element() };
        let focused = self.term.focused && active;
        let grid = render_grid(&mut self.term.tabs[i], focused, cell_w, line_h, font_size, scale, &mut self.term.pictures);
        let origin = self.term.tabs[i].origin.clone();
        let pill = if active { self.render_add_to_chat(cell_w, line_h, r.w, cx) } else { None };
        let input_entity = cx.entity().clone();
        let entity = input_entity.downgrade();
        let focus = self.focus.clone();
        div()
            .id(ElementId::NamedInteger("term-pane".into(), id))
            .absolute()
            .left(gpui::px(r.x))
            .top(gpui::px(r.y))
            .w(gpui::px(r.w))
            .h(gpui::px(r.h))
            .overflow_hidden()
            .child(canvas(
                move |b: Bounds<Pixels>, _, _| origin.set(b.origin),
                move |bounds, _, window, cx| {
                    if focused {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, input_entity.clone()), cx);
                    }
                    // The pane's ordinary mouse-move handler only sees hovered events.
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(s) = this.term.by_id_mut(id) {
                                if s.selection_pointer.is_none() {
                                    return;
                                }
                                let changed = if ev.pressed_button == Some(MouseButton::Left) {
                                    s.selection_pointer = Some(ev.position);
                                    s.extend_selection(ev.position)
                                } else {
                                    s.finish_selection()
                                };
                                if changed {
                                    cx.notify();
                                }
                            }
                        });
                    });
                },
            ).absolute().size_full())
            .child(grid)
            .children(pill)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            if this.report_mouse(id, ev.position, Some(MouseButton::Left), true, ev.modifiers, cell_w, line_h) {
                                cx.notify();
                                return;
                            }
                            if let Some(s) = this.term.by_id_mut(id) {
                                let mut t = s.term.lock();
                                let (point, side) = s.selection_point(ev.position, &t);
                                let kind = match ev.click_count {
                                    2 => SelectionType::Semantic,
                                    3 => SelectionType::Lines,
                                    _ => SelectionType::Simple,
                                };
                                t.selection = Some(Selection::new(kind, point, side));
                                drop(t);
                                s.selection_pointer = Some(ev.position);
                                s.sel_last = Some((point, side));
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            this.report_mouse(id, ev.position, Some(MouseButton::Middle), true, ev.modifiers, cell_w, line_h);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            this.term.focus_session(id);
                            this.report_mouse(id, ev.position, Some(MouseButton::Right), true, ev.modifiers, cell_w, line_h);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, _| {
                            this.report_mouse(id, ev.position, Some(MouseButton::Middle), false, ev.modifiers, cell_w, line_h);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, _| {
                            this.report_mouse(id, ev.position, Some(MouseButton::Right), false, ev.modifiers, cell_w, line_h);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, _| {
                        if !this.term.by_id(id).is_some_and(|s| s.selection_pointer.is_some()) {
                            this.report_mouse(id, ev.position, ev.pressed_button, true, ev.modifiers, cell_w, line_h);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                            if this.term.by_id_mut(id).is_some_and(|s| s.finish_selection()) {
                                cx.notify();
                            } else {
                                this.report_mouse(id, ev.position, Some(MouseButton::Left), false, ev.modifiers, cell_w, line_h);
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.term.by_id_mut(id).is_some_and(|s| s.finish_selection()) {
                                cx.notify();
                            }
                        }),
                    )
                    .on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, _, cx| {
                        let moved = ev.delta.pixel_delta(gpui::px(line_h));
                        // Sideways isn't the terminal's: it may be a swipe between workspaces.
                        if moved.x.abs() > moved.y.abs() {
                            return;
                        }
                        let delta = f32::from(moved.y) / line_h;
                        cx.stop_propagation();
                        if delta == 0. {
                            return;
                        }
                        let cell = this.screen_cell(id, ev.position, cell_w, line_h);
                        if let Some(s) = this.term.by_id_mut(id) {
                            let mode = *s.term.lock().mode();
                            let mouse = mode.intersects(TermMode::MOUSE_MODE) && !ev.modifiers.shift;
                            let alternate = mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL);
                            if s.selection_pointer.is_some() || !(mouse || alternate) {
                                s.program_scroll = 0.;
                                if s.scroll_viewport(delta) {
                                    if s.selection_pointer.is_some() {
                                        s.selection_pointer = Some(ev.position);
                                        s.extend_selection(ev.position);
                                    }
                                    cx.notify();
                                }
                                return;
                            }
                            s.program_scroll += delta;
                            let lines = s.program_scroll.trunc() as i32;
                            if lines == 0 {
                                return;
                            }
                            s.program_scroll -= lines as f32;
                            let n = lines.unsigned_abs().min(10);
                            if mouse {
                                // The wheel as mouse buttons 4 and 5.
                                if let Some((col, row)) = cell {
                                    let button = if lines > 0 { 64 } else { 65 };
                                    for _ in 0..n {
                                        if let Some(b) = mouse_bytes(mode, button, col, row, true, ev.modifiers) {
                                            s.write(b);
                                        }
                                    }
                                }
                            } else {
                                // Full-screen programs (less, man) scroll with arrow keys.
                                let app = mode.contains(TermMode::APP_CURSOR);
                                let key: &'static [u8] = match (lines > 0, app) {
                                    (true, true) => b"\x1bOA",
                                    (true, false) => b"\x1b[A",
                                    (false, true) => b"\x1bOB",
                                    (false, false) => b"\x1b[B",
                                };
                                for _ in 0..n {
                                    s.write(key);
                                }
                            }
                        }
                    }))
            .into_any_element()
    }

    /// The cell under `pos` on screen (scrollback not counted), for mouse reports.
    fn screen_cell(&self, id: u64, pos: Point<Pixels>, cell_w: f32, line_h: f32) -> Option<(usize, usize)> {
        let s = self.term.tabs.iter().find(|s| s.id == id)?;
        let o = s.origin.get();
        let x = f32::from(pos.x - o.x).max(0.);
        let y = f32::from(pos.y - o.y).max(0.);
        let (cols, rows) = s.size;
        Some((((x / cell_w) as usize).min(cols.saturating_sub(1)), ((y / line_h) as usize).min(rows.saturating_sub(1))))
    }

    /// Send a mouse press, release or move to a program that turned on mouse
    /// reporting. False when it didn't (or Shift is held, which always
    /// selects text), so the caller selects instead.
    fn report_mouse(
        &mut self,
        id: u64,
        pos: Point<Pixels>,
        button: Option<MouseButton>,
        pressed: bool,
        mods: gpui::Modifiers,
        cell_w: f32,
        line_h: f32,
    ) -> bool {
        if mods.shift {
            return false;
        }
        let cell = self.screen_cell(id, pos, cell_w, line_h);
        let Some(s) = self.term.by_id_mut(id) else { return false };
        let mode = *s.term.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        let Some((col, row)) = cell else { return true };
        let code = match button {
            Some(MouseButton::Left) => 0,
            Some(MouseButton::Middle) => 1,
            Some(MouseButton::Right) => 2,
            Some(_) => return true,
            None => 3,
        };
        // A move is a press with 32 added: with a button held (drag) or without (motion).
        let moving = s.mouse_last.is_some_and(|(_, _, b)| b == code) && pressed || button.is_none();
        let wanted = if !moving {
            true
        } else if button.is_some() {
            mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        } else {
            mode.contains(TermMode::MOUSE_MOTION)
        };
        if moving && s.mouse_last == Some((col, row, code)) {
            return true;
        }
        if wanted {
            let b = if moving { code + 32 } else { code };
            if let Some(bytes) = mouse_bytes(mode, b, col, row, pressed, mods) {
                s.write(bytes);
            }
        }
        s.mouse_last = if pressed { Some((col, row, code)) } else { None };
        s.term.lock().selection = None;
        true
    }

    fn render_terminal_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut tabs = div().flex().items_center().gap_0p5().min_w_0().overflow_hidden();
        let front = self.term.active_id().and_then(|a| self.term.group_of(a));
        for (gi, g) in self.term.groups.iter().enumerate() {
            let Some(s) = self.term.tabs.iter().find(|s| s.id == g.focus) else { continue };
            let on = front == Some(gi);
            let mut leaves = Vec::new();
            g.tree.leaves(&mut leaves);
            let panes = leaves.len();
            let (focus, gid) = (g.focus, s.id);
            let group: SharedString = format!("term-tab-{gid}").into();
            tabs = tabs.child(
                div()
                    .id(ElementId::NamedInteger("term-tab".into(), gid))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pr_1()
                    .h(px(22.))
                    .rounded_md()
                    .text_size(px(11.5))
                    .text_color(rgb(if on { INK } else { MUTED }))
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .hover(|d| d.text_color(rgb(INK)))
                    .cursor_pointer()
                    .children(s.command.as_ref().map(|_| {
                        let color = match (s.exited, s.exit_code) {
                            (false, _) => ACCENT,
                            (true, Some(0)) => 0x2f7d32,
                            _ => 0xc0392b,
                        };
                        div().size(px(6.)).rounded_full().bg(rgb(color))
                    }))
                    .when(s.remote.is_some() && s.exited, |d| d.child(
                        div().text_size(px(10.)).text_color(rgb(FAINT)).child("Closed"),
                    ))
                    .child(div().max_w(px(160.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s.title.clone()))
                    // How many panes the tab is split into.
                    .when(panes > 1, |d| d.child(div().text_size(px(10.)).text_color(rgb(FAINT)).child(format!("{panes}"))))
                    .child(
                        div()
                            .id(ElementId::NamedInteger("term-tab-close".into(), gid))
                            .size(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_size(px(9.))
                            .text_color(rgb(FAINT))
                            .opacity(if on { 1. } else { 0. })
                            .group_hover(group, |d| d.opacity(1.))
                            .hover(|d| d.text_color(rgb(INK)))
                            .child("✕")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // The whole tab: every pane in it.
                                for id in &leaves {
                                    if let Some(i) = this.term.index_of(*id) {
                                        this.close_terminal_tab(i);
                                    }
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.term.focus_session(focus);
                        this.term.focused = true;
                        cx.notify();
                    })),
            );
        }
        let split_in_front = self.term.front_group().is_some_and(|g| matches!(g.tree, crate::shell::Node::Split { .. }));
        let split = |this: &Self, key: &'static str, icon: &'static str, axis: crate::shell::Axis| {
            this.topbar_icon(key, icon, false, false).on_click(cx.listener(move |this, _, _, cx| {
                this.split_terminal(axis);
                this.term.focused = true;
                cx.notify();
            }))
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_size(px(13.))
                .text_color(rgb(MUTED))
                .hover(|d| d.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
                .cursor_pointer()
                .child(label)
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(HEADER_H))
            .flex_none()
            .px(px(PAD_X - 6.))
            .child(self.tool_grip(crate::docks::Tool::Terminal))
            .child(div().pl_1().pr_1().text_size(px(11.)).text_color(rgb(FAINT)).child("Terminal"))
            .child(tabs)
            .child(button("term-new", "+").on_click(cx.listener(|this, _, _, cx| {
                this.new_terminal_tab();
                cx.notify();
            })))
            .child(div().flex_1())
            .child(split(self, "term-split-right", "icons/split-right.svg", crate::shell::Axis::Row))
            .child(split(self, "term-split-down", "icons/split-down.svg", crate::shell::Axis::Column))
            // Close the pane with the keyboard, when the tab has several.
            .when(split_in_front, |d| {
                d.child(self.topbar_icon("term-close-pane", "icons/close.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                    let i = this.term.active;
                    this.close_terminal_tab(i);
                    cx.notify();
                })))
            })
            .child(button("term-hosts", "Hosts").w(px(44.)).flex_none().text_size(px(11.))
                .on_click(cx.listener(|this, _, _, cx| this.open_remote_hosts(cx))))
            .child(button("term-hide", "⌄").on_click(cx.listener(|this, _, _, cx| {
                this.term.open = false;
                this.term.focused = false;
                cx.notify();
            })))
            .into_any_element()
    }
}

// ---------- selection to chat ----------

impl Gx {
    /// Adds the selected terminal text to the next message. False if nothing is selected.
    pub fn terminal_selection_to_chat(&mut self) -> bool {
        let Some(s) = self.term.tabs.get(self.term.active) else { return false };
        let text = {
            let mut t = s.term.lock();
            let text = t.selection_to_string().filter(|x| !x.trim().is_empty());
            if text.is_some() {
                t.selection = None;
            }
            text
        };
        let Some(text) = text else { return false };
        let lines = text.trim_end().lines().count();
        let name = format!("{} · {} line{}", s.title, lines, if lines == 1 { "" } else { "s" });
        self.attachments.push(Attachment::Text { name, text });
        self.term.focused = false;
        self.focus_last_turn();
        true
    }

    /// The "Add to Chat ⌘L" pill at the end of a finished selection.
    fn render_add_to_chat(&self, cell_w: f32, line_h: f32, grid_w: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.term.tabs.get(self.term.active)?;
        if s.selection_pointer.is_some() {
            return None;
        }
        let term = s.term.lock();
        let range = term.selection.as_ref().filter(|sel| !sel.is_empty())?.to_range(&*term)?;
        let offset = term.grid().display_offset() as i32;
        let rows = term.grid().screen_lines() as i32;
        drop(term);
        let row = (range.end.line.0 + offset).clamp(0, rows - 1);
        const W: f32 = 132.;
        let x = ((range.end.column.0 + 1) as f32 * cell_w + 8.).min(grid_w - W * theme::zoom()).max(0.);
        // Below the selection, or above it on the last rows.
        let y = if row + 2 < rows { (row + 1) as f32 * line_h + 4. } else { (row as f32) * line_h - 30. * theme::zoom() };
        Some(
            div()
                .id("term-add-to-chat")
                .absolute()
                .left(gpui::px(x))
                .top(gpui::px((y - s.scroll_fraction * line_h).max(0.)))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(26.))
                .rounded_lg()
                .bg(rgba(0xffffffee))
                .border_1()
                .border_color(rgba(0x00000014))
                .shadow_md()
                .font_family(".SystemUIFont")
                .text_size(px(12.))
                .text_color(rgb(INK))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(HOVER_BG)))
                .child("Add to Chat")
                .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.5)).text_color(rgb(MUTED)).child(if cfg!(target_os = "macos") { "⌘L" } else { "Ctrl+Shift+L" }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.terminal_selection_to_chat();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }
}

// ---------- agent tools ----------

/// How long `terminal_run` waits by default, and at most (the MCP request
/// itself gives up after 60 s).
const RUN_WAIT: u64 = 30;
const RUN_WAIT_MAX: u64 = 55;
/// Finished command tabs kept around before the oldest are closed.
const KEEP_FINISHED: usize = 4;

impl Gx {
    /// One `terminal_*` tool call from the agent.
    pub fn handle_terminal_call(&mut self, call: Call) {
        let args = &call.args;
        let max_lines = args.get("lines").and_then(Value::as_u64).unwrap_or(200).clamp(1, 5000) as usize;
        let reply = match call.tool.as_str() {
            "terminal_list" => {
                let list = self.term
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.remote.is_none())
                    .map(|(i, s)| {
                        let front = if i == self.term.active && self.term.open { ", in front" } else { "" };
                        let who = if s.command.is_some() { "agent command" } else { "shell" };
                        format!("[{}] \"{}\" ({who}, {}{front})", s.id, s.title, s.status())
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(if list.is_empty() { "No local terminal tabs are open.".into() } else { list })
            }
            "terminal_read" => self.term.pick(args).map(|s| format!("Tab {} \"{}\" ({})\n\n{}", s.id, s.title, s.status(), s.text(max_lines))),
            "terminal_write" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                let enter = args.get("enter").and_then(Value::as_bool).unwrap_or(true);
                match self.term.pick(args) {
                    Ok(s) if s.exited => Err(format!("Tab {} has exited.", s.id)),
                    Ok(s) => {
                        let mut bytes = text.replace('\n', "\r").into_bytes();
                        if enter {
                            bytes.push(b'\r');
                        }
                        s.write(bytes);
                        Ok(format!("Sent to tab {}. Call terminal_read to see the result.", s.id))
                    }
                    Err(e) => Err(e),
                }
            }
            "terminal_run" => {
                let command = args.get("command").and_then(Value::as_str).unwrap_or_default().trim().to_string();
                if command.is_empty() {
                    Err("command is empty".into())
                } else {
                    let wait = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(RUN_WAIT).clamp(1, RUN_WAIT_MAX);
                    match self.spawn_command_tab(&command) {
                        Ok(tab) => {
                            self.term.runs.push(Run {
                                tab,
                                reply: call.reply,
                                deadline: Instant::now() + Duration::from_secs(wait),
                                max_lines,
                            });
                            return;
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            other => Err(format!("Unknown tool: {other}")),
        };
        let _ = call.reply.send(reply);
    }

    /// For the ▶ Run button: whether a command tab has exited (and how), and
    /// its last `lines` of output. None once the tab is closed.
    pub(crate) fn command_tab_state(&self, id: u64, lines: usize) -> Option<(bool, Option<i32>, String)> {
        self.term.by_id(id).map(|s| (s.exited, s.exit_code, s.text(lines)))
    }

    /// Ctrl-C to a tab's program.
    pub(crate) fn interrupt_tab(&self, id: u64) {
        if let Some(s) = self.term.by_id(id).filter(|s| !s.exited) {
            s.write(&b"\x03"[..]);
        }
    }

    /// A new tab running `command`, shown in front without taking the keyboard.
    pub(crate) fn spawn_command_tab(&mut self, command: &str) -> Result<u64, String> {
        let finished: Vec<u64> = self.term.tabs.iter().filter(|s| s.command.is_some() && s.exited).map(|s| s.id).collect();
        for id in finished.iter().take(finished.len().saturating_sub(KEEP_FINISHED - 1)) {
            if let Some(i) = self.term.index_of(*id) {
                self.term.remove_at(i);
            }
        }
        self.term.next_id += 1;
        let id = self.term.next_id;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let s = match &self.remote_host {
            Some(host) => Session::spawn_remote(id, (cols, rows), host.shell_only(), Some(&self.workspace), Some(command), None),
            None => Session::spawn(id, &self.workspace, cols, rows, Some(command), None),
        }?;
        self.term.add(s, None);
        self.term.open = true;
        Ok(id)
    }

    /// Answers `terminal_run` calls whose command finished or ran out of time.
    fn service_runs(&mut self) -> bool {
        if self.term.runs.is_empty() {
            return false;
        }
        let now = Instant::now();
        let runs = std::mem::take(&mut self.term.runs);
        for run in runs {
            let Some(s) = self.term.by_id(run.tab) else {
                let _ = run.reply.send(Err("The tab was closed before the command finished.".into()));
                continue;
            };
            if s.exited {
                let code = s.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
                let _ = run.reply.send(Ok(format!("Exit code {code} (tab {})\n\n{}", s.id, s.text(run.max_lines))));
            } else if now >= run.deadline {
                let _ = run.reply.send(Ok(format!(
                    "Still running in tab {} (left running; the user can see it). Output so far:\n\n{}\n\n\
                     Call terminal_read with tab={} to check on it, or terminal_write with text \"\\u0003\" and enter=false to stop it.",
                    s.id,
                    s.text(run.max_lines),
                    s.id
                )));
            } else {
                self.term.runs.push(run);
            }
        }
        true
    }
}

/// Alacritty keeps a whole-row offset. Its first row can be partly clipped.
fn scroll_position(offset: i32, fraction: f32, delta: f32, history: usize) -> (i32, f32) {
    let position = (f64::from(offset) - f64::from(fraction) + f64::from(delta)).clamp(0., history as f64);
    let offset = position.ceil();
    (offset as i32, (offset - position) as f32)
}

/// One step per UI tick while the pointer is held outside the grid.
fn selection_edge_scroll(row: f32, rows: f32) -> Option<f32> {
    if row < 0. {
        Some((1. - row).min(8.))
    } else if row >= rows {
        Some(-(1. + row - rows).min(8.))
    } else {
        None
    }
}

// ---------- drawing ----------

fn render_grid(s: &mut Session, focused: bool, cell_w: f32, line_h: f32, font_size: f32, scale: f32, pics: &mut Pictures) -> gpui::AnyElement {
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
struct CachedRow {
    cells: Row<Cell>,
    selected: Option<(usize, usize)>,
    cursor: Option<usize>,
    pieces: Vec<StyledPiece>,
}

struct RowCache {
    dark: bool,
    palette: [Option<alacritty_terminal::vte::ansi::Rgb>; color::COUNT],
    rows: std::collections::HashMap<i32, CachedRow>,
}

impl Default for RowCache {
    fn default() -> Self {
        Self { dark: false, palette: [None; color::COUNT], rows: Default::default() }
    }
}

fn style_row(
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
fn render_pictures(s: &Session, cell_w: f32, line_h: f32, scale: f32, pics: &mut Pictures) -> (Vec<gpui::AnyElement>, Vec<gpui::AnyElement>) {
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
        let w = if p.cols > 0 { p.cols as f32 * cell_w } else { sw as f32 / scale };
        let h = if p.rows > 0 { p.rows as f32 * line_h } else { sh as f32 / scale };
        let top = (row as f32 - fraction) * line_h + p.y_off as f32 / scale;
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
            .left(gpui::px(p.col as f32 * cell_w + p.x_off as f32 / scale))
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
struct Piece {
    col: usize,
    /// How many cells it covers.
    cells: usize,
    /// Wide or uncommon characters, whose glyphs may not be a cell wide.
    odd: bool,
    text: String,
    runs: Vec<TextRun>,
    /// For odd pieces: fills the cells, which the glyph alone might not.
    bg: Option<Hsla>,
}

impl Piece {
    fn new(col: usize, odd: bool) -> Self {
        Piece { col, cells: 0, odd, text: String::new(), runs: Vec::new(), bg: None }
    }

    fn flush(&mut self, out: &mut Vec<StyledPiece>) {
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

struct StyledPiece {
    col: usize,
    width: Option<usize>,
    text: SharedString,
    runs: Vec<TextRun>,
    bg: Option<Hsla>,
}

impl StyledPiece {
    fn render(&self, cell_w: f32) -> gpui::AnyElement {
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
fn fits_cell(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a0}'..='\u{17f}' | '\u{2010}'..='\u{2027}' | '\u{2500}'..='\u{259f}')
}

/// The bytes for a mouse event, in the encoding the program turned on.
/// `button`: 0–2 for left, middle, right (+32 while moving, 3 for no button),
/// 64/65 for the wheel.
fn mouse_bytes(mode: TermMode, button: u8, col: usize, row: usize, pressed: bool, mods: gpui::Modifiers) -> Option<Vec<u8>> {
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

fn term_fg() -> Hsla {
    rgb(INK).into()
}

fn term_bg() -> Hsla {
    rgb(0xfcfcfd).into()
}

fn selection_bg() -> Hsla {
    let c: Hsla = if theme::is_dark() { gpui::rgb(0x3a4a7a).into() } else { gpui::rgb(0xcfdcff).into() };
    c
}

fn resolve(c: Color, colors: &alacritty_terminal::term::color::Colors, fg: bool) -> Hsla {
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

fn to_hsla(c: alacritty_terminal::vte::ansi::Rgb) -> Hsla {
    gpui::rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}

/// The 256-colour palette: 16 ANSI colours tuned for gx's light and dark
/// pages, then the standard 6×6×6 cube and grey ramp.
fn palette(i: usize) -> alacritty_terminal::vte::ansi::Rgb {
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

// ---------- keys ----------

/// The bytes a terminal sends for a keystroke (⌘ combos are handled by the caller).
/// `kitty`: the program turned on the kitty keyboard protocol's first level,
/// which tells apart keys the old encoding can't (Shift+Enter, Ctrl+I vs Tab, Escape).
fn key_bytes(ks: &Keystroke, app_cursor: bool, kitty: bool) -> Option<Cow<'static, [u8]>> {
    let m = ks.modifiers;
    let key = ks.key.as_str();
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    if kitty {
        let code = match key {
            "enter" => Some(13),
            "tab" => Some(9),
            "backspace" => Some(127),
            "escape" => Some(27),
            "space" if m.control || m.alt => Some(32),
            _ => None,
        };
        match code {
            Some(c) if modcode > 1 => return Some(format!("\x1b[{c};{modcode}u").into_bytes().into()),
            Some(27) => return Some(b"\x1b[27u"[..].into()),
            Some(_) => {}
            None if (m.control || m.alt) && key.chars().count() == 1 => {
                let ch = key.chars().next()?;
                if ch.is_ascii_graphic() {
                    return Some(format!("\x1b[{};{modcode}u", ch.to_ascii_lowercase() as u32).into_bytes().into());
                }
            }
            None => {}
        }
    }
    let csi = |c: char| -> Cow<'static, [u8]> {
        if modcode > 1 {
            format!("\x1b[1;{modcode}{c}").into_bytes().into()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes().into()
        } else {
            format!("\x1b[{c}").into_bytes().into()
        }
    };
    let tilde = |n: u8| -> Cow<'static, [u8]> {
        if modcode > 1 { format!("\x1b[{n};{modcode}~") } else { format!("\x1b[{n}~") }.into_bytes().into()
    };
    let b = |s: &'static [u8]| Some(Cow::Borrowed(s));
    match key {
        "enter" => return if m.alt { b(b"\x1b\r") } else { b(b"\r") },
        "tab" => return if m.shift { b(b"\x1b[Z") } else { b(b"\t") },
        "backspace" => {
            return if m.alt {
                b(b"\x1b\x7f")
            } else if m.control {
                b(b"\x08")
            } else {
                b(b"\x7f")
            };
        }
        "escape" => return b(b"\x1b"),
        // Option-arrows move by word, as in most Mac terminals.
        "left" if m.alt && !m.shift && !m.control => return b(b"\x1bb"),
        "right" if m.alt && !m.shift && !m.control => return b(b"\x1bf"),
        "up" => return Some(csi('A')),
        "down" => return Some(csi('B')),
        "right" => return Some(csi('C')),
        "left" => return Some(csi('D')),
        "home" => return Some(csi('H')),
        "end" => return Some(csi('F')),
        "insert" => return Some(tilde(2)),
        "delete" => return Some(tilde(3)),
        "pageup" => return Some(tilde(5)),
        "pagedown" => return Some(tilde(6)),
        "f1" => return b(b"\x1bOP"),
        "f2" => return b(b"\x1bOQ"),
        "f3" => return b(b"\x1bOR"),
        "f4" => return b(b"\x1bOS"),
        "f5" => return Some(tilde(15)),
        "f6" => return Some(tilde(17)),
        "f7" => return Some(tilde(18)),
        "f8" => return Some(tilde(19)),
        "f9" => return Some(tilde(20)),
        "f10" => return Some(tilde(21)),
        "f11" => return Some(tilde(23)),
        "f12" => return Some(tilde(24)),
        _ => {}
    }
    if m.control {
        let ch = if key == "space" { ' ' } else { key.chars().next().filter(|_| key.chars().count() == 1)? };
        let byte = match ch {
            'a'..='z' => ch as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 27,
            '\\' | '4' => 28,
            ']' | '5' => 29,
            '^' | '6' => 30,
            '_' | '-' | '/' | '7' => 31,
            '8' => 127,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] }.into());
    }
    if m.alt && key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        // Option as Meta for letters and digits (readline word commands).
        let mut v = vec![0x1b];
        let k = if m.shift { key.to_ascii_uppercase() } else { key.to_string() };
        v.extend_from_slice(k.as_bytes());
        return Some(v.into());
    }
    // Plain text goes through the input handler (`terminal_insert_text`), so
    // dead keys, Option-characters and IMEs compose properly.
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn viewport_scroll_keeps_fractional_motion_and_clamps_at_ends() {
        assert_eq!(scroll_position(0, 0., 0.25, 10), (1, 0.75));
        assert_eq!(scroll_position(1, 0.75, 1., 10), (2, 0.75));
        assert_eq!(scroll_position(2, 0.75, -1., 10), (1, 0.75));
        assert_eq!(scroll_position(1, 0.75, -0.5, 10), (0, 0.));
        assert_eq!(scroll_position(10, 0.25, 5., 10), (10, 0.));
        assert_eq!(scroll_position(0, 0., 0.25, 0), (0, 0.));
    }

    #[test]
    fn dragging_above_the_viewport_copies_scrollback() {
        let (events, rx) = mpsc::channel();
        let mut term = Term::new(Config::default(), &Size { cols: 12, rows: 2 }, Listener(events));
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        parser.advance(&mut term, b"first\r\nsecond\r\nthird\r\nfourth");
        let mut session = Session {
            id: 1,
            term: Arc::new(FairMutex::new(term)),
            tx: Tx::Own(mpsc::channel().0),
            graphics: Default::default(),
            events: rx,
            title: String::new(),
            remote: None,
            size: (12, 2),
            cell: (8., 16.),
            exited: false,
            exit_code: None,
            command: None,
            selection_pointer: None,
            logical_cell: (8., 16.),
            scroll_fraction: 0.,
            program_scroll: 0.,
            row_cache: Default::default(),
            sel_last: None,
            mouse_last: None,
            focus_in: None,
            keep: None,
            origin: Default::default(),
        };
        let start = gpui::point(gpui::px(48.), gpui::px(24.));
        {
            let mut term = session.term.lock();
            let (point, side) = session.selection_point(start, &term);
            term.selection = Some(Selection::new(SelectionType::Simple, point, side));
        }
        let above = gpui::point(gpui::px(0.), gpui::px(-16.));
        session.selection_pointer = Some(above);
        assert!(session.scroll_viewport(selection_edge_scroll(-1., 2.).unwrap()));
        assert!(session.extend_selection(above));
        assert!(session.finish_selection());
        assert_eq!(session.term.lock().selection_to_string().as_deref(), Some("first\nsecond\nthird\nfourth"));
    }

    #[test]
    fn command_tab_captures_output_and_exit_code() {
        let dir = std::env::temp_dir();
        let mut s = Session::spawn(1, &dir, 80, 10, Some(if cfg!(windows) { "Write-Output one; Write-Output two; exit 3" } else { "printf 'one\\ntwo\\n'; exit 3" }), None).unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        while !s.exited && Instant::now() < end {
            s.drain();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(s.exited, "command didn't finish");
        assert_eq!(s.exit_code, Some(3));
        let text = s.text(50);
        assert!(text.contains("one\ntwo"), "got: {text:?}");
    }

    /// The reader puts a picture where the cursor was when its command
    /// arrived (after the text before it), answers the program, and keeps
    /// the text after it.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reader_places_pictures_in_step_with_text() {
        use std::io::Write;
        let (etx, _erx) = mpsc::channel();
        let listener = Listener(etx);
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &Size { cols: 20, rows: 5 }, listener.clone())));
        let graphics: Arc<std::sync::Mutex<crate::kitty::Graphics>> = Default::default();
        graphics.lock().unwrap().cell_px = (10., 20.);
        let (ours, mut shell) = std::os::unix::net::UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let (t2, g2) = (term.clone(), graphics.clone());
        let reader = std::thread::spawn(move || read_loop(ours, t2, listener, g2, tx));
        shell.write_all(b"hello\r\nab\x1b_Ga=T,i=3,f=24,s=1,v=1;AAAA\x1b\\cd").unwrap();
        let reply = match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            IoMsg::Input(b) => String::from_utf8(b.into_owned()).unwrap(),
            _ => panic!("expected a reply"),
        };
        assert_eq!(reply, "\x1b_Gi=3;OK\x1b\\");
        drop(shell);
        reader.join().unwrap();
        let g = graphics.lock().unwrap();
        assert_eq!(g.placements.len(), 1);
        assert_eq!((g.placements[0].row, g.placements[0].col), (1, 2), "after \"ab\" on the second line");
        // The picture covers one cell; "cd" follows it.
        let t = term.lock();
        let line: String = (0..6).map(|c| t.grid()[Line(1)][Column(c)].c).collect();
        assert_eq!(line, "ab cd ");
    }

    #[cfg(unix)]
    #[test]
    fn panes_split_close_and_hand_over_the_keyboard() {
        use crate::shell::{Axis, Node};
        let dir = std::env::temp_dir();
        let shell = |id| Session::spawn(id, &dir, 20, 5, Some("sleep 2"), None).unwrap();
        let mut t = Terminal::default();
        t.add(shell(1), None);
        t.add(shell(2), Some(Axis::Row));
        t.add(shell(3), Some(Axis::Column));
        assert_eq!(t.groups.len(), 1, "splits stay in one tab");
        assert_eq!(t.active_id(), Some(3));
        let mut l = Vec::new();
        t.groups[0].tree.leaves(&mut l);
        assert_eq!(l, vec![1, 2, 3]);
        t.add(shell(4), None);
        assert_eq!(t.groups.len(), 2, "a new tab of its own");
        // Back to the first tab: its last pane gets the keyboard.
        t.focus_session(t.groups[0].focus);
        assert_eq!(t.active_id(), Some(3));
        t.cycle_pane(false);
        assert_eq!(t.active_id(), Some(1));
        // Closing the pane in front gives the keyboard to the tab's next one.
        t.remove_at(t.index_of(1).unwrap());
        assert_eq!(t.active_id(), Some(2));
        assert_eq!(t.groups[0].tree, Node::Split { axis: Axis::Column, ratio: 0.5, a: Box::new(Node::Leaf(2)), b: Box::new(Node::Leaf(3)) });
        t.remove_at(t.index_of(2).unwrap());
        t.remove_at(t.index_of(3).unwrap());
        assert_eq!(t.groups.len(), 1, "an emptied tab goes");
        assert_eq!(t.active_id(), Some(4));
    }

    #[test]
    fn maps_control_and_arrows() {
        assert_eq!(key_bytes(&ks("ctrl-c"), false, false).as_deref(), Some(&b"\x03"[..]));
        assert_eq!(key_bytes(&ks("up"), false, false).as_deref(), Some(&b"\x1b[A"[..]));
        assert_eq!(key_bytes(&ks("up"), true, false).as_deref(), Some(&b"\x1bOA"[..]));
        assert_eq!(key_bytes(&ks("shift-up"), false, false).as_deref(), Some(&b"\x1b[1;2A"[..]));
        assert_eq!(key_bytes(&ks("enter"), false, false).as_deref(), Some(&b"\r"[..]));
        assert_eq!(key_bytes(&ks("alt-left"), false, false).as_deref(), Some(&b"\x1bb"[..]));
        assert_eq!(key_bytes(&ks("alt-f"), false, false).as_deref(), Some(&b"\x1bf"[..]));
    }

    #[test]
    fn kitty_keys_tell_apart_what_legacy_cannot() {
        assert_eq!(key_bytes(&ks("shift-enter"), false, true).as_deref(), Some(&b"\x1b[13;2u"[..]));
        assert_eq!(key_bytes(&ks("enter"), false, true).as_deref(), Some(&b"\r"[..]));
        assert_eq!(key_bytes(&ks("escape"), false, true).as_deref(), Some(&b"\x1b[27u"[..]));
        assert_eq!(key_bytes(&ks("ctrl-c"), false, true).as_deref(), Some(&b"\x1b[99;5u"[..]));
        assert_eq!(key_bytes(&ks("up"), false, true).as_deref(), Some(&b"\x1b[A"[..]));
    }

    #[test]
    fn mouse_reports() {
        let none = gpui::Modifiers::default();
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(mouse_bytes(sgr, 0, 4, 2, true, none).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(mouse_bytes(sgr, 0, 4, 2, false, none).unwrap(), b"\x1b[<0;5;3m");
        assert_eq!(mouse_bytes(sgr, 64, 0, 0, true, none).unwrap(), b"\x1b[<64;1;1M");
        let old = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(mouse_bytes(old, 0, 0, 0, true, none).unwrap(), vec![0x1b, b'[', b'M', 32, 33, 33]);
        assert_eq!(mouse_bytes(old, 0, 0, 0, false, none).unwrap(), vec![0x1b, b'[', b'M', 35, 33, 33]);
        assert!(mouse_bytes(old, 0, 300, 0, true, none).is_none());
    }

    #[test]
    fn cell_safe_characters() {
        assert!(fits_cell('a') && fits_cell('─') && fits_cell('é'));
        assert!(!fits_cell('\u{e0b0}') && !fits_cell('⠿') && !fits_cell('日'));
    }
}
