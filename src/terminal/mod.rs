//! The terminal drawer: real shells in a PTY under the conversation.
//!
//! `alacritty_terminal` runs the shell and parses its output into a grid on
//! its own thread; gx only draws that grid and turns keystrokes into the
//! bytes a terminal would send.

mod drawer;
mod grid;
mod keys;
mod panes;
mod selection;
mod session;
mod tools;
mod view;

#[cfg(test)]
mod tests;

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

use grid::*;
use keys::*;

const FONT: &str = crate::platform::MONO_FONT;
const FONT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 1.35;
const PAD_X: f32 = 14.;
const HEADER_H: f32 = 34.;
/// The one header line of a terminal opened as a workspace pane.
pub(crate) const PANE_HEADER_H: f32 = HEADER_H;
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
    host_id: Option<u64>,
    /// The shell's process id, 0 until known (a hosted shell's comes from the host).
    pid: Arc<std::sync::atomic::AtomicI32>,
    /// What's in front on its terminal, checked now and then (`refresh_front`).
    front: Option<crate::procinfo::Front>,
    front_at: Option<Instant>,
    /// Output or keys since the last check.
    stirred: StdCell<bool>,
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
    layout_motion: crate::shell::LayoutMotion,
    /// A divider between panes being dragged: which split, its axis, its area.
    pane_drag: Option<(Vec<bool>, crate::shell::Axis, crate::shell::Rect)>,
    floating: Vec<FloatingTerminal>,
    floating_drag: Option<(u64, Point<Pixels>, crate::shell::Rect)>,
    /// The visible docked group while a floating session owns keyboard focus.
    dock_front: Option<u64>,
}

#[derive(Clone)]
struct FloatingTerminal {
    id: u64,
    rect: crate::shell::Rect,
    minimized: bool,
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
