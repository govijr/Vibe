//! The agent inbox: what every conversation in the window is doing, and which
//! ones want you. Each `Gx` (and each split-off chat inside one) reports an
//! [`Entry`]; the shell gathers them, sorts them by urgency and draws them in
//! a sidebar on the window's left, where the chat history opens too.

use std::time::Instant;

use gpui::{App, Entity};

use crate::chat::{clip, Gx, Item, Status};

/// Where an agent stands, from your side of it.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentState {
    /// The agent process is starting or opening its conversation.
    Starting,
    Working,
    /// It's waiting for you to answer a permission question.
    NeedsInput,
    /// It wants you to log in before it starts.
    NeedsAuth,
    Failed(String),
    /// It stopped early (length limit, too many steps, declined) and you
    /// haven't looked since.
    Stopped(String),
    /// It finished a reply you haven't looked at yet.
    Done,
    Idle,
}

/// The sidebar's width, in points.
pub const WIDTH: f32 = 360.;

/// A conversation in the window: the shell's view, and its split chat there.
pub type Id = (u64, Option<u64>);

/// The open inbox. The picked row is kept by conversation, not position: the
/// list reorders as agents work, and a key mustn't answer another's question.
#[derive(Default)]
pub struct Inbox {
    pub picked: Option<Id>,
    /// Only this section, or all of them.
    pub only: Option<Group>,
    pub scroll: gpui::ScrollHandle,
}

/// The tabs along the top.
pub const TABS: [Option<Group>; 4] = [None, Some(Group::NeedsYou), Some(Group::Working), Some(Group::Finished)];

impl Inbox {
    /// Step to the next tab, or the one before, around the ends.
    pub fn step_tab(&mut self, back: bool) {
        let i = TABS.iter().position(|t| *t == self.only).unwrap_or(0);
        self.only = TABS[(i + if back { TABS.len() - 1 } else { 1 }) % TABS.len()];
    }

    /// Where the picked row is in `ids`. When it's gone, the first row is
    /// picked instead, before anything can act on it.
    pub fn settle(&mut self, ids: &[Id]) -> Option<usize> {
        let at = self.picked.and_then(|p| ids.iter().position(|id| *id == p));
        let at = at.or((!ids.is_empty()).then_some(0));
        self.picked = at.map(|i| ids[i]);
        at
    }
}

/// The inbox's sections, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    NeedsYou,
    Working,
    Finished,
    Idle,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::NeedsYou => "Needs you",
            Group::Working => "Working",
            Group::Finished => "Finished",
            Group::Idle => "Idle",
        }
    }

    /// What the list says when there's nothing in the section.
    pub fn empty(self) -> &'static str {
        match self {
            Group::NeedsYou => "Nothing needs you",
            Group::Working => "No agents working",
            Group::Finished => "Nothing new to read",
            Group::Idle => "No idle conversations",
        }
    }
}

impl AgentState {
    pub fn group(&self) -> Group {
        match self {
            AgentState::NeedsInput | AgentState::NeedsAuth | AgentState::Failed(_) => Group::NeedsYou,
            AgentState::Starting | AgentState::Working => Group::Working,
            AgentState::Done | AgentState::Stopped(_) => Group::Finished,
            AgentState::Idle => Group::Idle,
        }
    }

    /// Counts toward the inbox button's badge.
    pub fn wants_you(&self) -> bool {
        matches!(self.group(), Group::NeedsYou | Group::Finished)
    }
}

/// What changes the inbox or its badge, for noticing when to redraw.
pub type Key = (std::mem::Discriminant<AgentState>, bool);

pub fn key(state: &AgentState) -> Key {
    (std::mem::discriminant(state), state.wants_you())
}

/// A permission question waiting in a conversation.
pub struct Ask {
    pub turn: usize,
    pub item: usize,
    /// (option id, its name, whether it allows)
    pub options: Vec<(String, String, bool)>,
}

/// One conversation's line in the inbox.
pub struct Entry {
    /// The conversation itself, to answer or mark read.
    pub gx: Entity<Gx>,
    /// The shell's view it lives in, and its split chat there (None for the
    /// view's own conversation).
    pub view: u64,
    pub chat: Option<u64>,
    pub agent: String,
    pub title: String,
    pub place: String,
    pub state: AgentState,
    pub summary: String,
    /// Since when it has been in this state, where that's known.
    pub since: Option<Instant>,
    pub ask: Option<Ask>,
}

impl Entry {
    pub fn id(&self) -> Id {
        (self.view, self.chat)
    }
}

impl Gx {
    /// The permission question waiting in the latest turn, if any.
    fn waiting_ask(&self) -> Option<(usize, usize, &str, Ask)> {
        let t = self.conv.turns.len().checked_sub(1)?;
        let turn = &self.conv.turns[t];
        turn.items.iter().enumerate().find_map(|(i, it)| match it {
            Item::Ask { title, options, chosen: None, .. } => Some((
                t,
                i,
                title.as_str(),
                Ask {
                    turn: t,
                    item: i,
                    options: options.iter().map(|o| (o.id.clone(), o.name.clone(), o.kind.starts_with("allow"))).collect(),
                },
            )),
            _ => None,
        })
    }

    pub(crate) fn agent_state(&self) -> AgentState {
        match &self.conv.status {
            Status::NeedsFolder => return AgentState::Idle,
            Status::Starting => return AgentState::Starting,
            Status::NeedsAuth(_) => return AgentState::NeedsAuth,
            Status::Failed(e) => return AgentState::Failed(e.clone()),
            Status::Ready => {}
        }
        if self.waiting_ask().is_some() {
            return AgentState::NeedsInput;
        }
        if self.busy() {
            return AgentState::Working;
        }
        let Some(turn) = self.conv.turns.last() else { return AgentState::Idle };
        if !self.unread {
            return AgentState::Idle;
        }
        if let Some(Item::Notice(e)) = turn.items.last() {
            return AgentState::Failed(e.clone());
        }
        match &turn.stopped {
            // Stopping it yourself isn't news.
            Some(why) if why != "Stopped" => AgentState::Stopped(why.clone()),
            _ => AgentState::Done,
        }
    }

    fn last_reply(&self) -> Option<String> {
        let turn = self.conv.turns.last()?;
        turn.items.iter().rev().find_map(|i| match i {
            Item::Text { text, .. } => text.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()),
            _ => None,
        })
    }

    /// What it's doing right now: the running tool, else the plan step in
    /// progress, else the latest text.
    fn current_step(&self) -> Option<String> {
        let turn = self.conv.turns.last()?;
        turn.items.iter().rev().find_map(|i| match i {
            Item::Tool(tc) if tc.status != "completed" && tc.status != "failed" => Some(tc.title.clone()),
            Item::Plan(entries) => entries.iter().find(|e| e.status == "in_progress").map(|e| e.content.clone()),
            _ => None,
        })
        .or_else(|| self.last_reply())
    }

    fn inbox_entry(&self, gx: Entity<Gx>, chat: Option<u64>) -> Entry {
        let state = self.agent_state();
        let ask = self.waiting_ask();
        let turn = self.conv.turns.last();
        let first_line = |s: &str| s.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string();
        let summary = match &state {
            AgentState::Starting => format!("Starting {}…", self.conv.agent.label()),
            AgentState::Working => self.current_step().unwrap_or_else(|| "Thinking…".into()),
            AgentState::NeedsInput => ask.as_ref().map(|a| format!("Wants to {}", a.2)).unwrap_or_default(),
            AgentState::NeedsAuth => "Log in to start a conversation".into(),
            AgentState::Failed(e) | AgentState::Stopped(e) => first_line(e),
            AgentState::Done | AgentState::Idle if self.conv.turns.is_empty() => "No messages yet".into(),
            AgentState::Done | AgentState::Idle => self.last_reply().unwrap_or_else(|| "Finished".into()),
        };
        let since = match state.group() {
            Group::Working | Group::NeedsYou => turn.filter(|t| t.running).map(|t| t.started),
            Group::Finished | Group::Idle => turn.and_then(|t| t.ended),
        };
        let title = self
            .conv.title
            .clone()
            .or_else(|| self.conv.turns.first().map(|t| t.prompt.clone()).filter(|p| !p.trim().is_empty()))
            .unwrap_or_else(|| "New conversation".into());
        Entry {
            gx,
            view: 0,
            chat,
            agent: self.conv.agent.label().to_string(),
            title: clip(&first_line(&title), 80),
            place: self.place.clone(),
            state,
            summary: clip(&summary, 160),
            since,
            ask: ask.map(|a| a.3),
        }
    }

    /// This view's conversation and the chats split off inside it.
    pub(crate) fn inbox_entries(&self, me: &Entity<Gx>, view: u64, cx: &App) -> Vec<Entry> {
        let mut out = vec![self.inbox_entry(me.clone(), None)];
        for (id, chat) in &self.split_chats {
            out.push(chat.read(cx).inbox_entry(chat.clone(), Some(*id)));
        }
        for e in &mut out {
            e.view = view;
        }
        out
    }

    /// Bring split chat `id` to the keyboard.
    pub(crate) fn focus_split_chat(&mut self, id: u64, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        if let Some((_, g)) = self.split_chats.iter().find(|(c, _)| *c == id) {
            self.chat_focus = id;
            window.focus(&g.read(cx).focus);
        }
    }
}

/// Most urgent first; within a section, the latest change first.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        a.state.group().cmp(&b.state.group()).then_with(|| match (a.since, b.since) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
    });
}

/// "now", "12s", "4m", "2h", "3d".
pub fn ago(since: Instant) -> String {
    let s = since.elapsed().as_secs();
    match s {
        0..5 => "now".into(),
        5..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn groups_put_what_wants_you_first() {
        let mut states = vec![
            AgentState::Idle,
            AgentState::Done,
            AgentState::Working,
            AgentState::NeedsInput,
            AgentState::Failed("boom".into()),
            AgentState::Stopped("Reply hit the length limit".into()),
            AgentState::Starting,
            AgentState::NeedsAuth,
        ];
        states.sort_by_key(|s| s.group());
        let groups: Vec<Group> = states.iter().map(|s| s.group()).collect();
        assert_eq!(
            groups,
            [Group::NeedsYou, Group::NeedsYou, Group::NeedsYou, Group::Working, Group::Working, Group::Finished, Group::Finished, Group::Idle]
        );
    }

    #[test]
    fn only_waiting_and_finished_count_for_the_badge() {
        assert!(AgentState::NeedsInput.wants_you());
        assert!(AgentState::Failed(String::new()).wants_you());
        assert!(AgentState::Done.wants_you());
        assert!(!AgentState::Working.wants_you());
        assert!(!AgentState::Idle.wants_you());
        assert_ne!(key(&AgentState::Working), key(&AgentState::Done));
        assert_eq!(key(&AgentState::Failed("a".into())), key(&AgentState::Failed("b".into())));
    }

    #[test]
    fn the_pick_follows_its_conversation() {
        let (a, b, c) = ((1, None), (1, Some(2)), (3, None));
        let mut inbox = Inbox::default();
        assert_eq!(inbox.settle(&[a, b, c]), Some(0));
        inbox.picked = Some(b);
        // Another conversation jumps ahead: still the same one.
        assert_eq!(inbox.settle(&[c, a, b]), Some(2));
        assert_eq!(inbox.picked, Some(b));
        // It's gone: the first row, and nothing once there are none.
        assert_eq!(inbox.settle(&[c, a]), Some(0));
        assert_eq!(inbox.picked, Some(c));
        assert_eq!(inbox.settle(&[]), None);
        assert_eq!(inbox.picked, None);
    }

    #[test]
    fn tabs_go_around() {
        let mut inbox = Inbox::default();
        inbox.step_tab(true);
        assert_eq!(inbox.only, Some(Group::Finished));
        inbox.step_tab(false);
        assert_eq!(inbox.only, None);
        inbox.step_tab(false);
        assert_eq!(inbox.only, Some(Group::NeedsYou));
    }

    #[test]
    fn ago_reads_short() {
        let now = Instant::now();
        assert_eq!(ago(now), "now");
        assert_eq!(ago(now - Duration::from_secs(42)), "42s");
        assert_eq!(ago(now - Duration::from_secs(5 * 60 + 3)), "5m");
        assert_eq!(ago(now - Duration::from_secs(3 * 3600)), "3h");
    }
}
