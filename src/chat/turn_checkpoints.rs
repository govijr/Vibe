//! Checkpoints around each turn (see `crate::checkpoints`): a snapshot of
//! the files just before a prompt goes out and another when the turn ends.
//! They give each turn its own diff and an Undo that puts the files back.
//!
//! Git runs on a worker thread per conversation, one job at a time, so a
//! turn's "before" is always taken ahead of its "after". A prompt waits for
//! its "before" (briefly: see `BEFORE_WAIT`) so the agent can't change a
//! file before it's copied.

use std::sync::mpsc;

use super::*;
use crate::checkpoints::{FileChange, Side, Store};
use crate::workbench::{self as wb, Change, Doc, TurnDiff};

/// Longest a prompt waits for its "before" checkpoint. Copying a large
/// folder for the first time can take longer; the prompt goes anyway.
const BEFORE_WAIT: Duration = Duration::from_secs(3);
/// How long an armed Undo or Redo waits for its second click.
const CONFIRM_FOR: Duration = Duration::from_secs(4);

enum Job {
    Before { turn: usize, session: String },
    After { turn: usize, session: String, before: Option<String> },
    Diff { turn: usize, from: String, to: String, files: Vec<FileChange> },
    Undo { turn: usize, session: String, target: String },
    Redo { turn: usize, session: String, to: String },
    DiscardTurn { before: String, files: Vec<(String, String)> },
    DiscardLine { turn: usize, before: String, displayed: String, path: String, old: Option<usize>, new: Option<usize>, insertion: usize },
    Load { session: String },
    /// A Redo that no longer makes sense (new work happened since the undo).
    Forget { session: String, turn: usize },
}

enum Done {
    Before { turn: usize, result: Result<String, String> },
    After { turn: usize, after: Result<String, String>, before: Option<String>, files: Option<Vec<FileChange>> },
    Diff { turn: usize, files: Vec<(FileChange, String)> },
    Undone { turn: usize, result: Result<String, String> },
    Redone { turn: usize, result: Result<(), String> },
    Discarded { result: Result<(), String> },
    LineDiscarded { turn: usize, path: String, result: Result<(String, String, Vec<FileChange>), String> },
    Loaded { kept: HashMap<(usize, Side), String>, files: HashMap<usize, Vec<FileChange>> },
    Nothing,
}

struct Worker {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
}

impl Worker {
    fn start(store: Store) -> Option<Self> {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (outbox, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("gx-checkpoints".into())
            .spawn(move || {
                // Each turn's "before", for an "after" asked for before its answer arrived.
                let mut befores: HashMap<usize, String> = HashMap::new();
                for job in inbox {
                    let result = run(&store, job, &mut befores);
                    if outbox.send(result).is_err() {
                        break;
                    }
                    wake::poke();
                }
            })
            .ok()?;
        Some(Self { jobs, done })
    }
}

fn run(store: &Store, job: Job, befores: &mut HashMap<usize, String>) -> Done {
    match job {
        Job::Before { turn, session } => {
            let result = store.snapshot(&format!("Before turn {}", turn + 1));
            if let Ok(commit) = &result {
                befores.insert(turn, commit.clone());
                let _ = store.keep(&session, turn, Side::Before, commit);
            }
            Done::Before { turn, result }
        }
        Job::After { turn, session, before } => {
            let before = before.or_else(|| befores.remove(&turn));
            let after = store.snapshot(&format!("After turn {}", turn + 1));
            let files = match (&before, &after) {
                (Some(b), Ok(a)) => {
                    let _ = store.keep(&session, turn, Side::After, a);
                    store.changes(b, a).ok()
                }
                _ => None,
            };
            Done::After { turn, after, before, files }
        }
        Job::Diff { turn, from, to, files } => Done::Diff {
            turn,
            files: files.into_iter().map(|f| {
                let text = store.file_diff(&from, &to, &f.path).unwrap_or_default();
                (f, text)
            }).collect(),
        },
        Job::Undo { turn, session, target } => {
            let result = store.restore(&target);
            if let Ok(safety) = &result {
                let _ = store.keep(&session, turn, Side::Undone, safety);
            }
            Done::Undone { turn, result }
        }
        Job::Redo { turn, session, to } => {
            let result = store.restore(&to).map(|_| ());
            if result.is_ok() {
                let _ = store.forget(&session, turn, Side::Undone);
            }
            Done::Redone { turn, result }
        }
        Job::DiscardTurn { before, files } => Done::Discarded { result: store.discard_turn(&before, &files) },
        Job::DiscardLine { turn, before, displayed, path, old, new, insertion } => {
            let result = store.discard_line(&before, &displayed, &path, old, new, insertion);
            Done::LineDiscarded { turn, path, result }
        }
        Job::Load { session } => {
            let kept = store.list(&session).unwrap_or_default();
            let files = kept
                .iter()
                .filter(|((_, side), _)| *side == Side::Before)
                .filter_map(|((turn, _), before)| {
                    let after = kept.get(&(*turn, Side::After))?;
                    Some((*turn, store.changes(before, after).ok()?))
                })
                .collect();
            Done::Loaded { kept, files }
        }
        Job::Forget { session, turn } => {
            let _ = store.forget(&session, turn, Side::Undone);
            Done::Nothing
        }
    }
}

/// A conversation's checkpoint state.
#[derive(Default)]
pub(crate) struct Checkpoints {
    worker: Option<Worker>,
    /// The worker couldn't start here (a remote folder, home, turned off).
    unavailable: bool,
    /// A prompt held back until its "before" checkpoint is taken: its
    /// `session/prompt` params, which turn, and when it goes regardless.
    held: Option<(Value, usize, Instant)>,
    /// Undo or Redo clicked once on this turn; a second click before the
    /// time runs out does it.
    armed: Option<(usize, Instant)>,
    discard_armed: Option<(usize, Instant)>,
    /// Said to the agent with the next prompt: the files changed under it.
    note: Option<String>,
}

impl Gx {
    fn checkpoint_jobs(&mut self) -> Option<&mpsc::Sender<Job>> {
        let c = &mut self.checkpoints;
        if c.worker.is_none() && !c.unavailable {
            c.worker = if self.remote_host.is_none() {
                Store::for_workspace(&self.workspace).and_then(Worker::start)
            } else {
                None
            };
            c.unavailable = c.worker.is_none();
        }
        c.worker.as_ref().map(|w| &w.jobs)
    }

    fn checkpoint_job(&mut self, job: Job) -> bool {
        self.checkpoint_jobs().is_some_and(|jobs| jobs.send(job).is_ok())
    }

    /// Send a `session/prompt`, first taking the "before" checkpoint of the
    /// turn it starts (the last one).
    pub(crate) fn send_prompt(&mut self, params: Value) {
        let turn = self.conv.turns.len().saturating_sub(1);
        let session = self.conv.session_id.clone().unwrap_or_default();
        // New work after an undo: redoing it now would throw that work away.
        let undone: Vec<usize> = self.conv.turns.iter_mut().enumerate().filter_map(|(t, turn)| turn.checkpoint.undone.take().map(|_| t)).collect();
        for t in undone {
            self.checkpoint_job(Job::Forget { session: session.clone(), turn: t });
        }
        if self.checkpoint_job(Job::Before { turn, session }) {
            self.checkpoints.held = Some((params, turn, Instant::now() + BEFORE_WAIT));
        } else {
            self.conv.request("session/prompt", params, Pending::Prompt);
        }
    }

    fn release_prompt(&mut self) {
        if let Some((params, _, _)) = self.checkpoints.held.take() {
            self.conv.request("session/prompt", params, Pending::Prompt);
        }
    }

    /// A stop pressed while the prompt still waits for its checkpoint: it
    /// never reaches the agent. True if that's what happened.
    pub(crate) fn drop_held_prompt(&mut self) -> bool {
        if self.checkpoints.held.take().is_none() {
            return false;
        }
        if let Some(t) = self.conv.turns.last_mut() {
            t.running = false;
            t.ended = Some(Instant::now());
            t.stopped = Some("Stopped".into());
        }
        true
    }

    /// What to tell the agent before the next prompt, if the files were
    /// put back since its last turn.
    pub(crate) fn take_checkpoint_note(&mut self) -> Option<String> {
        self.checkpoints.note.take()
    }

    /// The last turn just ended: take its "after" checkpoint.
    pub(crate) fn checkpoint_turn_end(&mut self) {
        let Some(t) = self.conv.turns.len().checked_sub(1) else { return };
        if self.checkpoints.worker.is_none() {
            return;
        }
        let session = self.conv.session_id.clone().unwrap_or_default();
        let before = self.conv.turns[t].checkpoint.before.clone();
        self.checkpoint_job(Job::After { turn: t, session, before });
    }

    /// A conversation was reopened: find the checkpoints its turns had.
    pub(crate) fn load_checkpoints(&mut self) {
        if let Some(session) = self.conv.session_id.clone() {
            self.checkpoint_job(Job::Load { session });
        }
    }

    /// Show what turn `t` changed, in the main pane.
    pub(crate) fn open_turn_diff(&mut self, t: usize) {
        let Some(turn) = self.conv.turns.get(t) else { return };
        let c = &turn.checkpoint;
        let (Some(from), Some(to), Some(files)) = (c.before.clone(), c.after.clone(), c.files.clone()) else { return };
        if !self.checkpoint_job(Job::Diff { turn: t, from, to, files }) {
            self.show_flash("Checkpoints aren't available for this folder");
        }
    }

    /// The Undo or Redo under turn `t`: the first click arms it, the second does it.
    pub(crate) fn undo_or_redo(&mut self, t: usize) {
        if self.busy() {
            self.show_flash(self.wait_message());
            return;
        }
        if !self.checkpoint_armed(t) {
            self.checkpoints.armed = Some((t, Instant::now() + CONFIRM_FOR));
            wake::poke();
            return;
        }
        self.checkpoints.armed = None;
        let session = self.conv.session_id.clone().unwrap_or_default();
        let c = &self.conv.turns[t].checkpoint;
        let job = match (&c.undone, &c.before) {
            (Some(to), _) => Job::Redo { turn: t, session, to: to.clone() },
            (None, Some(target)) => Job::Undo { turn: t, session, target: target.clone() },
            _ => return,
        };
        self.checkpoint_job(job);
    }

    pub(crate) fn discard_turn_changes(&mut self, turn: usize) {
        if self.busy() { self.show_flash(self.wait_message()); return; }
        if !self.discard_turn_armed(turn) {
            self.checkpoints.discard_armed = Some((turn, Instant::now() + CONFIRM_FOR));
            wake::poke();
            return;
        }
        self.checkpoints.discard_armed = None;
        let Some(c) = self.conv.turns.get(turn).map(|t| &t.checkpoint) else { return };
        let Some(before) = c.before.clone() else { return };
        let Some(Doc::TurnDiff(diff)) = &self.bench.doc else { return };
        if diff.turn != turn { return; }
        let files = diff.files.iter().zip(&diff.displayed).map(|((change, _), displayed)| (change.path.clone(), displayed.clone())).collect();
        self.checkpoint_job(Job::DiscardTurn { before, files });
    }

    pub(crate) fn discard_turn_line(&mut self, turn: usize, path: String, displayed: String, old: Option<usize>, new: Option<usize>, insertion: usize) {
        if self.busy() { self.show_flash(self.wait_message()); return; }
        let Some(before) = self.conv.turns.get(turn).and_then(|t| t.checkpoint.before.clone()) else { return };
        self.checkpoint_job(Job::DiscardLine { turn, before, displayed, path, old, new, insertion });
    }

    pub(crate) fn discard_turn_armed(&self, turn: usize) -> bool {
        self.checkpoints.discard_armed.is_some_and(|(t, until)| t == turn && Instant::now() < until)
    }

    pub(crate) fn checkpoint_armed(&self, t: usize) -> bool {
        self.checkpoints.armed.is_some_and(|(turn, until)| turn == t && Instant::now() < until)
    }

    /// Whether a later turn than `t` changed files too (an undo of `t` puts
    /// those back as well).
    pub(crate) fn later_turns_changed(&self, t: usize) -> bool {
        self.conv.turns.iter().skip(t + 1).any(|turn| turn.checkpoint.files.as_ref().is_some_and(|f| !f.is_empty()))
    }

    /// Take finished checkpoint work. Returns whether anything changed, and
    /// how soon the tick must come back.
    pub(crate) fn tick_checkpoints(&mut self, cx: &mut Context<Self>) -> (bool, Option<Duration>) {
        let mut changed = false;
        let mut done = Vec::new();
        if let Some(w) = &self.checkpoints.worker {
            while let Ok(d) = w.done.try_recv() {
                done.push(d);
            }
        }
        for d in done {
            changed = true;
            self.checkpoint_done(d, cx);
        }
        let now = Instant::now();
        let mut next = None;
        if let Some((_, _, until)) = &self.checkpoints.held {
            if now >= *until {
                self.release_prompt();
                changed = true;
            } else {
                next = Some(*until - now);
            }
        }
        if let Some((_, until)) = self.checkpoints.armed {
            if now >= until {
                self.checkpoints.armed = None;
                changed = true;
            } else {
                next = Some(next.map_or(until - now, |n: Duration| n.min(until - now)));
            }
        }
        if let Some((_, until)) = self.checkpoints.discard_armed {
            if now >= until { self.checkpoints.discard_armed = None; changed = true; }
            else { next = Some(next.map_or(until - now, |n: Duration| n.min(until - now))); }
        }
        (changed, next)
    }

    fn checkpoint_done(&mut self, done: Done, cx: &mut Context<Self>) {
        match done {
            Done::Before { turn, result } => {
                if let (Some(t), Ok(commit)) = (self.conv.turns.get_mut(turn), result) {
                    t.checkpoint.before = Some(commit);
                }
                if self.checkpoints.held.as_ref().is_some_and(|(_, t, _)| *t == turn) {
                    self.release_prompt();
                }
            }
            Done::After { turn, after, before, files } => {
                if let Some(t) = self.conv.turns.get_mut(turn) {
                    t.checkpoint.after = after.ok();
                    t.checkpoint.before = t.checkpoint.before.take().or(before);
                    t.checkpoint.files = files;
                }
            }
            Done::Diff { turn, files } => {
                let files: Vec<(Change, Vec<wb::DiffLine>)> = files
                    .into_iter()
                    .map(|(f, text)| {
                        let change = Change { path: f.path, status: f.status, staged: false, added: f.added, removed: f.removed };
                        (change, wb::parse_diff(&text))
                    })
                    .collect();
                if files.is_empty() {
                    self.show_flash("This turn didn't change any files");
                } else {
                    let displayed = vec![self.conv.turns.get(turn).and_then(|t| t.checkpoint.after.clone()).unwrap_or_default(); files.len()];
                    self.show_turn_diff(TurnDiff { turn, files, selected: 0, displayed });
                }
            }
            Done::Undone { turn, result } => match result {
                Ok(safety) => {
                    let prompt = self.conv.turns.get(turn).map(|t| clip(t.prompt.lines().next().unwrap_or_default(), 80)).unwrap_or_default();
                    if let Some(t) = self.conv.turns.get_mut(turn) {
                        t.checkpoint.undone = Some(safety);
                    }
                    self.checkpoints.note = Some(format!(
                        "(Note from Vibe: I undid the file changes from my message \"{prompt}\" and everything after it, so the project's \
                         files are back to how they were before that message. Read files again before relying on edits made since then.)"
                    ));
                    self.files_changed_on_disk(cx);
                    self.show_flash("Files are back to how they were before that turn");
                }
                Err(e) => self.show_flash(format!("Couldn't undo: {e}")),
            },
            Done::Redone { turn, result } => match result {
                Ok(()) => {
                    if let Some(t) = self.conv.turns.get_mut(turn) {
                        t.checkpoint.undone = None;
                    }
                    self.checkpoints.note = Some(
                        "(Note from Vibe: I redid the file changes I had undone, so the project's files are back to how they were just before the undo.)".into(),
                    );
                    self.files_changed_on_disk(cx);
                    self.show_flash("Changes are back");
                }
                Err(e) => self.show_flash(format!("Couldn't redo: {e}")),
            },
            Done::Discarded { result } => match result {
                Ok(()) => {
                    self.checkpoints.note = Some("(Note from Vibe: I discarded changes from an earlier turn. Read affected files again.)".into());
                    self.files_changed_on_disk(cx);
                    self.show_flash("Turn changes discarded");
                }
                Err(e) => self.show_flash(format!("Couldn't discard turn: {e}")),
            },
            Done::LineDiscarded { turn, path, result } => match result {
                Ok((snapshot, text, changes)) => {
                    if let Some(Doc::TurnDiff(d)) = &mut self.bench.doc {
                        if d.turn == turn {
                            if let Some(i) = d.files.iter().position(|(c, _)| c.path == path) {
                                if let Some(f) = changes.into_iter().next() {
                                    d.files[i] = (Change { path: f.path, status: f.status, staged: false, added: f.added, removed: f.removed }, wb::parse_diff(&text));
                                    d.displayed[i] = snapshot;
                                } else {
                                    d.files.remove(i); d.displayed.remove(i);
                                    d.selected = d.selected.min(d.files.len().saturating_sub(1));
                                }
                            }
                        }
                    }
                    if matches!(&self.bench.doc, Some(Doc::TurnDiff(d)) if d.files.is_empty()) { self.bench.doc = None; }
                    self.refresh_file_tree(cx);
                    self.checkpoints.note = Some("(Note from Vibe: I discarded a line from an earlier turn. Read affected files again.)".into());
                    self.show_flash("Line change discarded");
                }
                Err(e) => self.show_flash(format!("Couldn't discard line: {e}")),
            },
            Done::Loaded { kept, files } => {
                for (t, turn) in self.conv.turns.iter_mut().enumerate() {
                    let c = &mut turn.checkpoint;
                    c.before = c.before.take().or_else(|| kept.get(&(t, Side::Before)).cloned());
                    c.after = c.after.take().or_else(|| kept.get(&(t, Side::After)).cloned());
                    c.undone = c.undone.take().or_else(|| kept.get(&(t, Side::Undone)).cloned());
                    if c.files.is_none() {
                        c.files = files.get(&t).cloned();
                    }
                }
            }
            Done::Nothing => {}
        }
    }

    /// Files were put back behind the editor's and file tree's backs.
    fn files_changed_on_disk(&mut self, cx: &mut Context<Self>) {
        if matches!(self.bench.doc, Some(Doc::TurnDiff(_))) {
            self.bench.doc = None;
        }
        self.refresh_file_tree(cx);
    }
}
