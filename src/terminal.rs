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
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point as GridPoint, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{cell::Flags, Config, Term, TermMode},
    tty,
    vte::ansi::{Color, NamedColor},
};
use gpui::{
    canvas, div, prelude::*, Bounds, ClipboardItem, Context, ElementId, FontStyle, FontWeight, Hsla, KeyDownEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollWheelEvent, SharedString,
    StrikethroughStyle, StyledText, TextRun, UnderlineStyle, Window,
};

use serde_json::Value;

use crate::{
    browser_mcp::Call,
    compose::Attachment,
    theme::{self, px, rgb, rgba},
    Gx, ACCENT, FAINT, HOVER_BG, INK, MUTED,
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
    tx: EventLoopSender,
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
    /// Where a mouse drag started selecting, while it's held.
    selecting: bool,
}

impl Session {
    /// A login shell, or with `command`, that one command run by the shell.
    fn spawn(id: u64, dir: &Path, cols: usize, rows: usize, command: Option<&str>) -> Result<Self, String> {
        let shell = crate::platform::Shell::detect();
        let title = match command {
            Some(c) => c.to_string(),
            None => shell.program.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        };
        let opts = tty::Options {
            shell: Some(tty::Shell::new(shell.tty_program(), shell.args(command))),
            working_directory: Some(dir.to_path_buf()),
            drain_on_exit: command.is_some(),
            #[cfg(windows)]
            escape_args: shell.escape_args(),
            ..Default::default()
        };
        Self::spawn_pty(id, (cols, rows), opts, title, command, None)
    }

    fn spawn_remote(
        id: u64,
        size: (usize, usize),
        host: crate::remote::Host,
        folder: Option<&Path>,
        command: Option<&str>,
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
        let opts = tty::Options {
            shell: Some(tty::Shell::new(program, args)),
            working_directory: crate::platform::home_dir(),
            drain_on_exit: true,
            #[cfg(windows)]
            escape_args: true,
            ..Default::default()
        };
        Self::spawn_pty(id, size, opts, command.map(str::to_string).unwrap_or_else(|| format!("SSH {}", host.target())), command, Some(host))
    }

    fn spawn_pty(
        id: u64,
        (cols, rows): (usize, usize),
        mut opts: tty::Options,
        title: String,
        command: Option<&str>,
        remote: Option<crate::remote::Host>,
    ) -> Result<Self, String> {
        opts.env.insert("TERM".into(), "xterm-256color".into());
        opts.env.insert("COLORTERM".into(), "truecolor".into());
        opts.env.insert("TERM_PROGRAM".into(), "gx".into());
        let ws = WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&opts, ws, id).map_err(|e| format!("Couldn't start {title}: {e}"))?;
        let (etx, erx) = mpsc::channel();
        let listener = Listener(etx);
        let config = Config { scrolling_history: 10_000, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &Size { cols, rows }, listener.clone())));
        let ev = EventLoop::new(term.clone(), listener, pty, false, false).map_err(|e| e.to_string())?;
        let tx = ev.channel();
        ev.spawn();
        Ok(Self {
            id,
            term,
            tx,
            events: erx,
            title,
            remote,
            size: (cols, rows),
            cell: (8., 16.),
            exited: false,
            exit_code: None,
            command: command.map(str::to_string),
            selecting: false,
        })
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.tx.send(Msg::Input(bytes.into()));
    }

    fn resize(&mut self, cols: usize, rows: usize, cell: (f32, f32)) {
        if (cols, rows) == self.size || cols == 0 || rows == 0 {
            return;
        }
        self.size = (cols, rows);
        self.cell = cell;
        self.term.lock().resize(Size { cols, rows });
        let _ = self.tx.send(Msg::Resize(WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell.0 as u16,
            cell_height: cell.1 as u16,
        }));
    }

    /// Applies what the shell reported since last frame. True if the screen changed.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.events.try_recv() {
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
        let _ = self.tx.send(Msg::Shutdown);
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
}

struct Run {
    tab: u64,
    reply: mpsc::Sender<Result<String, String>>,
    deadline: Instant,
    max_lines: usize,
}

impl Terminal {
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
        self.term.next_id += 1;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let session = match &self.remote_host {
            Some(host) => Session::spawn_remote(self.term.next_id, (cols, rows), host.shell_only(), Some(&self.workspace), None),
            None => Session::spawn(self.term.next_id, &self.workspace, cols, rows, None),
        };
        match session {
            Ok(s) => {
                self.term.tabs.push(s);
                self.term.active = self.term.tabs.len() - 1;
                self.term.error = None;
            }
            Err(e) => self.term.error = Some(e),
        }
        self.term.open = true;
        self.term.focused = true;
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
            let session = Session::spawn_remote(self.term.next_id, size, host, folder, None)?;
            self.term.active = if let Some(index) = previous {
                self.term.tabs[index] = session;
                index
            } else {
                self.term.tabs.push(session);
                self.term.tabs.len() - 1
            };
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
        if i < self.term.tabs.len() {
            self.term.tabs.remove(i);
            if i < self.term.active {
                self.term.active -= 1;
            }
        }
        if self.term.tabs.is_empty() {
            self.term.open = false;
            self.term.focused = false;
            self.term.active = 0;
        } else {
            self.term.active = self.term.active.min(self.term.tabs.len() - 1);
        }
    }

    /// Called every frame from `tick`.
    pub fn tick_terminal(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for s in &mut self.term.tabs {
            changed |= s.drain();
        }
        if let Some(text) = CLIPBOARD_OUT.with(|c| c.take()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        changed |= self.service_runs();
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
        let app_cursor = self.term.current().is_some_and(|s| s.term.lock().mode().contains(TermMode::APP_CURSOR));
        if let Some(bytes) = key_bytes(ks, app_cursor) {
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
        if let Some(s) = self.term.current() {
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
        let cols = ((grid_w / cell_w).floor() as usize).max(10);
        let rows = ((grid_h / line_h).floor() as usize).max(2);
        for s in &mut self.term.tabs {
            s.resize(cols, rows, (cell_w, line_h));
        }

        let header = self.render_terminal_header(cx);
        let grid = match self.term.tabs.get(self.term.active) {
            Some(s) => render_grid(s, self.term.focused, cell_w, line_h, font_size),
            None => div()
                .p(px(PAD_X))
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child(self.term.error.clone().unwrap_or_else(|| "No shell running".into()))
                .into_any_element(),
        };

        let pill = self.render_add_to_chat(cell_w, line_h, grid_w, cx);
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
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.term.dragging_divider = false;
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
                            .child(
                                canvas(move |b: Bounds<Pixels>, _, _| origin.set(b.origin), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                            .child(grid)
                            .children(pill),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.term.focused = true;
                            let p = this.grid_point(ev.position, cell_w, line_h);
                            if let Some(s) = this.term.current() {
                                let mut t = s.term.lock();
                                t.selection = p.map(|(pt, side)| {
                                    let kind = match ev.click_count {
                                        2 => SelectionType::Semantic,
                                        3 => SelectionType::Lines,
                                        _ => SelectionType::Simple,
                                    };
                                    Selection::new(kind, pt, side)
                                });
                                drop(t);
                                s.selecting = true;
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if ev.pressed_button != Some(MouseButton::Left) {
                            if let Some(s) = this.term.current() {
                                s.selecting = false;
                            }
                            return;
                        }
                        let p = this.grid_point(ev.position, cell_w, line_h);
                        if let (Some((pt, side)), Some(s)) = (p, this.term.current()) {
                            if s.selecting {
                                if let Some(sel) = s.term.lock().selection.as_mut() {
                                    sel.update(pt, side);
                                }
                                cx.notify();
                            }
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.term.current() {
                                s.selecting = false;
                                let mut t = s.term.lock();
                                if t.selection.as_ref().is_some_and(|sel| sel.is_empty()) {
                                    t.selection = None;
                                }
                            }
                            cx.notify();
                        }),
                    )
                    .on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, _, cx| {
                        let dy = f32::from(ev.delta.pixel_delta(gpui::px(line_h)).y);
                        let lines = (dy / line_h).round() as i32;
                        if lines == 0 {
                            return;
                        }
                        if let Some(s) = this.term.current() {
                            let alt = s.term.lock().mode().contains(TermMode::ALT_SCREEN);
                            if alt {
                                // Full-screen programs (less, vim) scroll with arrow keys.
                                let key: &'static [u8] = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
                                for _ in 0..lines.unsigned_abs().min(10) {
                                    s.write(key);
                                }
                            } else {
                                s.term.lock().scroll_display(Scroll::Delta(lines));
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn grid_point(&self, pos: Point<Pixels>, cell_w: f32, line_h: f32) -> Option<(GridPoint, Side)> {
        let s = self.term.tabs.get(self.term.active)?;
        let o = self.term.grid_origin.get();
        let x = f32::from(pos.x - o.x).max(0.);
        let y = f32::from(pos.y - o.y).max(0.);
        let (cols, rows) = s.size;
        let col = ((x / cell_w) as usize).min(cols.saturating_sub(1));
        let row = ((y / line_h) as usize).min(rows.saturating_sub(1));
        let side = if (x / cell_w).fract() < 0.5 { Side::Left } else { Side::Right };
        let offset = s.term.lock().grid().display_offset() as i32;
        Some((GridPoint::new(Line(row as i32 - offset), Column(col)), side))
    }

    fn render_terminal_header(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut tabs = div().flex().items_center().gap_0p5().min_w_0().overflow_hidden();
        for (i, s) in self.term.tabs.iter().enumerate() {
            let on = i == self.term.active;
            let group: SharedString = format!("term-tab-{}", s.id).into();
            tabs = tabs.child(
                div()
                    .id(ElementId::NamedInteger("term-tab".into(), s.id))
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
                    .child(
                        div()
                            .id(ElementId::NamedInteger("term-tab-close".into(), s.id))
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
                                this.close_terminal_tab(i);
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.term.active = i;
                        this.term.focused = true;
                        cx.notify();
                    })),
            );
        }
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
        if s.selecting {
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
                .top(gpui::px(y.max(0.)))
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
            if let Some(i) = self.term.tabs.iter().position(|s| s.id == *id) {
                self.term.tabs.remove(i);
            }
        }
        self.term.next_id += 1;
        let id = self.term.next_id;
        let (cols, rows) = self.term.tabs.get(self.term.active).map(|s| s.size).unwrap_or((100, 14));
        let s = match &self.remote_host {
            Some(host) => Session::spawn_remote(id, (cols, rows), host.shell_only(), Some(&self.workspace), Some(command)),
            None => Session::spawn(id, &self.workspace, cols, rows, Some(command)),
        }?;
        self.term.tabs.push(s);
        self.term.active = self.term.tabs.len() - 1;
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

// ---------- drawing ----------

fn render_grid(s: &Session, focused: bool, cell_w: f32, line_h: f32, font_size: f32) -> gpui::AnyElement {
    let term = s.term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let cursor = content.cursor.point;
    let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR) && offset == 0;
    let colors = content.colors;
    let grid = term.grid();
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    let default_fg = term_fg();
    let font = gpui::font(FONT);

    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let line = Line(row as i32 - offset);
        let mut text = String::with_capacity(cols);
        let mut runs: Vec<TextRun> = Vec::new();
        for col in 0..cols {
            let cell = &grid[line][Column(col)];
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
            let point = GridPoint::new(line, Column(col));
            if selection.is_some_and(|r| r.contains(point)) {
                bg = Some(selection_bg());
            }
            if show_cursor && point == cursor && focused {
                bg = Some(default_fg);
                fg = term_bg();
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg.unwrap_or_else(term_bg);
            }
            let c = if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c };
            let start = text.len();
            text.push(c);
            if let Some(z) = cell.zerowidth() {
                for zc in z {
                    text.push(*zc);
                }
            }
            let len = text.len() - start;
            let mut f = font.clone();
            if cell.flags.intersects(Flags::BOLD | Flags::DIM_BOLD) {
                f.weight = FontWeight::BOLD;
            }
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
            let run = TextRun { len, font: f, color: fg, background_color: bg, underline, strikethrough: strike };
            match runs.last_mut() {
                Some(last)
                    if last.font == run.font
                        && last.color == run.color
                        && last.background_color == run.background_color
                        && last.underline == run.underline
                        && last.strikethrough == run.strikethrough =>
                {
                    last.len += len
                }
                _ => runs.push(run),
            }
        }
        lines.push(
            div()
                .h(gpui::px(line_h))
                .whitespace_nowrap()
                .child(StyledText::new(text).with_runs(runs))
                .into_any_element(),
        );
    }

    // Unfocused: a hollow cursor, so you can tell where typing would go.
    let hollow = (show_cursor && !focused).then(|| {
        let row = cursor.line.0 + offset;
        div()
            .absolute()
            .left(gpui::px(cursor.column.0 as f32 * cell_w))
            .top(gpui::px(row as f32 * line_h))
            .w(gpui::px(cell_w))
            .h(gpui::px(line_h))
            .border_1()
            .border_color(term_fg().opacity(0.5))
    });

    div()
        .relative()
        .font_family(FONT)
        .text_size(gpui::px(font_size))
        .line_height(gpui::px(line_h))
        .text_color(default_fg)
        .children(lines)
        .children(hollow)
        .into_any_element()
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
fn key_bytes(ks: &Keystroke, app_cursor: bool) -> Option<Cow<'static, [u8]>> {
    let m = ks.modifiers;
    let key = ks.key.as_str();
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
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
    fn command_tab_captures_output_and_exit_code() {
        let dir = std::env::temp_dir();
        let mut s = Session::spawn(1, &dir, 80, 10, Some(if cfg!(windows) { "Write-Output one; Write-Output two; exit 3" } else { "printf 'one\\ntwo\\n'; exit 3" })).unwrap();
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

    #[test]
    fn maps_control_and_arrows() {
        assert_eq!(key_bytes(&ks("ctrl-c"), false).as_deref(), Some(&b"\x03"[..]));
        assert_eq!(key_bytes(&ks("up"), false).as_deref(), Some(&b"\x1b[A"[..]));
        assert_eq!(key_bytes(&ks("up"), true).as_deref(), Some(&b"\x1bOA"[..]));
        assert_eq!(key_bytes(&ks("shift-up"), false).as_deref(), Some(&b"\x1b[1;2A"[..]));
        assert_eq!(key_bytes(&ks("enter"), false).as_deref(), Some(&b"\r"[..]));
        assert_eq!(key_bytes(&ks("alt-left"), false).as_deref(), Some(&b"\x1bb"[..]));
        assert_eq!(key_bytes(&ks("alt-f"), false).as_deref(), Some(&b"\x1bf"[..]));
    }
}
