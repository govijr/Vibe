//! What a conversation is made of: turns, tool calls, plans, and the
//! requests still waiting on the agent.

use super::*;
pub(crate) use crate::engine::model::*;

/// How the built-in browser server is recorded when you turn it off.
pub(crate) const BUILTIN_BROWSER: &str = "builtin:gx-browser";

pub(crate) const FADE: usize = 28;

/// How long to wait before each try at restarting a remote agent whose
/// SSH connection dropped; after the last, it waits for Try again.
pub(crate) const RECONNECT_AFTER: [Duration; 6] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(30),
    Duration::from_secs(30),
];

/// Code blocks and diffs longer than this many lines start folded, showing
/// the first `FOLD_PREVIEW`.
pub(crate) const FOLD_AT: usize = 14;
pub(crate) const FOLD_PREVIEW: usize = 8;
/// Expansion keys for folded diffs and code blocks, above the ranges steps use.
pub(crate) const DIFF_FOLD: usize = 2_000_000;
pub(crate) const CODE_FOLD: usize = 3_000_000;

/// A chip in the prompt: its text token, and what it stands for.
#[derive(Clone)]
pub(crate) struct Mention {
    pub(crate) token: String,
    pub(crate) kind: Kind,
    /// A file or folder's absolute path, or a chat's title.
    pub(crate) target: String,
    /// A chat's transcript.
    pub(crate) text: Option<String>,
}

/// Text picked out of the conversation for the next message to quote.
pub(crate) struct Quote {
    pub(crate) turn: usize,
    pub(crate) span: (select::Place, select::Place),
    pub(crate) text: String,
}
