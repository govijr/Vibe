use super::*;
use super::session::*;

fn ks(s: &str) -> Keystroke {
    Keystroke::parse(s).unwrap()
}

#[test]
fn detached_panes_keep_divider_paths_in_the_original_tree() {
    use crate::shell::{Axis, Node};
    let mut tree = Node::Leaf(1);
    tree.split(1, Axis::Row, 2);
    tree.split(2, Axis::Column, 3);
    tree.split(3, Axis::Row, 4);
    assert_eq!(panes::visible_divider_path(&tree, &[1], &[]), Some(vec![true]));
    assert_eq!(panes::visible_divider_path(&tree, &[1], &[true]), Some(vec![true, true]));
    assert_eq!(panes::visible_divider_path(&tree, &[1, 2], &[]), Some(vec![true, true]));
    assert_eq!(panes::visible_divider_path(&tree, &[1, 2, 3], &[]), None);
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
        host_id: None,
        pid: Default::default(),
        front: None,
        front_at: None,
        stirred: StdCell::new(false),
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
