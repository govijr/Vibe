//! A terminal session: starting its shell (hosted, remote or a local pty), I/O, selection.

use super::*;

/// A shell in the terminal host, read and written by two threads of gx's
/// own: the reader feeds alacritty's parser and pulls out picture commands
/// in step with the text, so each lands where the cursor was. None if the
/// host can't be reached.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn start_hosted(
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
    let host_id = spawn.id;
    let tx_shutdown = tx.clone();
    std::thread::Builder::new()
        .name("gx-term-read".into())
        .spawn(move || {
            read_loop(out, term, listener.clone(), graphics, replies);
            if let Some(status) = crate::pty_host::exit_status(host_id) {
                listener.send_event(Event::ChildExit(status));
            }
            let _ = tx_shutdown.send(IoMsg::Shutdown);
        })
        .ok()?;
    Some(Tx::Own(tx))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn start_hosted(
    _: &crate::pty_host::Spawn,
    _: Arc<FairMutex<Term<Listener>>>,
    _: Listener,
    _: Arc<std::sync::Mutex<crate::kitty::Graphics>>,
) -> Option<Tx> {
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn read_loop(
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
                        Piece::Text(bytes) => {
                            // CSI 16 t asks for one cell's size in pixels, which
                            // alacritty's parser doesn't answer.
                            const ASK: &[u8] = b"\x1b[16t";
                            let asks = bytes.windows(ASK.len()).filter(|w| *w == ASK).count();
                            if asks > 0 {
                                let (w, h) = graphics.lock().unwrap().cell_px;
                                let reply = format!("\x1b[6;{};{}t", h.round() as u32, w.round() as u32);
                                for _ in 0..asks {
                                    let _ = replies.send(IoMsg::Input(reply.clone().into_bytes().into()));
                                }
                            }
                            parser.advance(&mut *t, &bytes)
                        }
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
    pub(super) fn spawn(id: u64, dir: &Path, cols: usize, rows: usize, command: Option<&str>, keep: Option<u64>) -> Result<Self, String> {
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

    pub(super) fn spawn_remote(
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

    pub(super) fn spawn_pty(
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
        let host_id = crate::pty_host::enabled().then(|| keep.unwrap_or_else(rand::random));
        let pid: Arc<std::sync::atomic::AtomicI32> = Default::default();
        let tx = if let Some(host_id) = host_id {
            let spawn = crate::pty_host::Spawn {
                id: host_id,
                program: launch.program.clone(),
                args: launch.args.clone(),
                cwd: launch.cwd.clone(),
                drain_on_exit: launch.drain_on_exit,
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                cols: cols as u16,
                rows: rows as u16,
                cell_w: 8,
                cell_h: 16,
            };
            let tx = start_hosted(&spawn, term.clone(), listener.clone(), graphics.clone())
                .ok_or_else(|| format!("Couldn't connect {title} to Vibe Host."))?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                // Asked off the UI thread: the host answers once the shell has started.
                let pid = pid.clone();
                let _ = std::thread::Builder::new().name("gx-term-pid".into()).spawn(move || {
                    if let Some(p) = crate::pty_host::shell_pid(host_id) {
                        pid.store(p, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }
            tx
        } else {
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
                #[cfg(unix)]
                pid.store(pty.child().id() as i32, std::sync::atomic::Ordering::Relaxed);
                let ev = EventLoop::new(term.clone(), listener, pty, false, false).map_err(|e| e.to_string())?;
                let tx = ev.channel();
                ev.spawn();
                Tx::Loop(tx)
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
            keep: keep.filter(|_| host_id.is_some()),
            host_id,
            pid,
            front: None,
            front_at: None,
            stirred: StdCell::new(true),
            origin: Default::default(),
        })
    }

    pub(super) fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.stirred.set(true);
        self.tx.input(bytes.into());
    }

    /// Looks again at which program is in front, at most every quarter second
    /// after output or keys, and every two seconds regardless. True if it changed.
    pub(super) fn refresh_front(&mut self) -> bool {
        if self.remote.is_some() || self.exited {
            return false;
        }
        let pid = self.pid.load(std::sync::atomic::Ordering::Relaxed);
        if pid <= 0 {
            return false;
        }
        let since = self.front_at.map(|t| t.elapsed());
        let due = match since {
            None => true,
            Some(d) => (self.stirred.get() && d >= Duration::from_millis(250)) || d >= Duration::from_secs(2),
        };
        if !due {
            return false;
        }
        self.stirred.set(false);
        self.front_at = Some(Instant::now());
        let front = crate::procinfo::front(pid);
        let changed = front != self.front;
        self.front = front;
        changed
    }

    pub(super) fn front(&self) -> Option<&crate::procinfo::Front> {
        self.front.as_ref()
    }

    /// `cell`: one cell's size in device pixels, which is what programs drawing
    /// pictures are told.
    pub(super) fn resize(&mut self, cols: usize, rows: usize, cell: (f32, f32)) {
        if cols == 0 || rows == 0 {
            return;
        }
        let cell_changed = cell != self.cell;
        if cell_changed {
            self.cell = cell;
            self.graphics.lock().unwrap().cell_px = cell;
        }
        let grid_changed = (cols, rows) != self.size;
        if !grid_changed && !cell_changed {
            return;
        }
        // A new cell size alone still goes to the pty: programs drawing
        // pictures read the pixel size from it (TIOCGWINSZ).
        if grid_changed {
            self.size = (cols, rows);
            self.scroll_fraction = 0.;
            self.term.lock().resize(Size { cols, rows });
        }
        self.tx.resize(WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell.0.round() as u16,
            cell_height: cell.1.round() as u16,
        });
    }

    /// Applies what the shell reported since last frame. True if the screen changed.
    pub(super) fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.events.try_recv() {
            // Scroll already invalidates the pane when its viewport changes.
            if matches!(ev, Event::MouseCursorDirty) {
                continue;
            }
            changed = true;
            self.stirred.set(true);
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
                            cell_width: self.cell.0.round() as u16,
                            cell_height: self.cell.1.round() as u16,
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
    pub(super) fn scroll_viewport(&mut self, delta: f32) -> bool {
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

    pub(super) fn selection_point(&self, pos: Point<Pixels>, term: &Term<Listener>) -> (GridPoint, Side) {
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

    pub(super) fn extend_selection(&mut self, pos: Point<Pixels>) -> bool {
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

    pub(super) fn finish_selection(&mut self) -> bool {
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
    pub(super) fn text(&self, max_lines: usize) -> String {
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

    pub(super) fn status(&self) -> String {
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
        if let Some(id) = self.host_id.filter(|_| self.keep.is_none() || !crate::pty_host::is_quitting()) {
            crate::pty_host::kill(id);
        }
    }
}

thread_local! {
    /// Text a program asked to put on the clipboard (OSC 52), picked up on the UI thread.
    pub(super) static CLIPBOARD_OUT: StdCell<Option<String>> = const { StdCell::new(None) };
}
