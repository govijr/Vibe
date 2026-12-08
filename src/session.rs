//! The window's workspaces, saved so they reopen as they were.
//!
//! Everything lives in ~/.gx/workspaces.json: each workspace's folder (and
//! machine), its conversation and the split-off chats beside it, which tools
//! were open (Changes or Files with the file being viewed, the browser's
//! page, the terminal's tabs and the shells behind them), how the window's
//! panes were split, which pane
//! had the keyboard and the order you last used them in.
//!
//! Conversations come back through the agent's `session/load`, so an agent
//! that can't reopen past sessions starts a fresh one in the same folder.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::shell::{Axis, Node};

const FILE: &str = "workspaces.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub views: Vec<SavedView>,
    /// The panes, with leaves indexing `views`.
    pub layout: Option<SavedNode>,
    pub focused: usize,
    pub zoomed: bool,
    /// Indexes into `views`, most recently used first.
    pub recent: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedView {
    pub path: PathBuf,
    /// The SSH host, as `Host::profile` writes it; None for this computer.
    pub machine: Option<String>,
    pub chat: SavedChat,
    pub tools: SavedTools,
    /// Split-off conversations, including ones with a closed pane.
    pub chats: Vec<SavedChat>,
    /// Visible panes: leaf 0 is `chat`, leaf i is `chats[i - 1]`.
    pub chat_layout: Option<SavedNode>,
    pub chat_focus: usize,
}

impl SavedView {
    fn restore_chat_layout(&self, ids: &[u64]) -> (Node, u64) {
        let id = |i: usize| if i == 0 { Some(0) } else { ids.get(i - 1).copied() };
        let tree = self.chat_layout.as_ref().and_then(|layout| layout.to_node(&id));
        let tree = tree.unwrap_or_else(|| {
            // Older saved views without a layout showed all their chats.
            let mut tree = Node::Leaf(0);
            let mut last = 0;
            for chat in ids {
                if !tree.contains(*chat) {
                    tree.split(last, Axis::Column, *chat);
                    last = *chat;
                }
            }
            tree
        });
        let focus = id(self.chat_focus).filter(|id| tree.contains(*id)).unwrap_or_else(|| {
            let mut leaves = Vec::new();
            tree.leaves(&mut leaves);
            leaves.first().copied().unwrap_or(0)
        });
        (tree, focus)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedChat {
    pub agent: Option<String>,
    pub session_id: Option<String>,
    pub title: Option<String>,
    /// A split-off chat's own folder, when it moved to another checkout
    /// (a worktree on another branch) than the workspace's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_kind: Option<crate::chat::PaneKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_tools: Option<SavedTools>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTools {
    /// "changes" or "files" while that panel is open.
    pub workbench: Option<String>,
    /// The file open in the editor, relative to the workspace.
    pub file: Option<String>,
    /// Other files kept in the editor, without a visible tab strip.
    pub open_files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<crate::workbench::Change>,
    pub browser_open: bool,
    pub browser_url: Option<String>,
    pub terminal_open: bool,
    pub terminal_tabs: usize,
    /// The terminal host's ids for the shell tabs, so they reconnect.
    pub terminal_ids: Vec<u64>,
    pub terminal_front: usize,
    /// Each tab's split panes; leaves index `terminal_ids`.
    pub terminal_layouts: Vec<SavedNode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedNode {
    Leaf(usize),
    Split { row: bool, ratio: f32, a: Box<SavedNode>, b: Box<SavedNode> },
}

impl SavedNode {
    /// `node` with each leaf id turned into its index by `index`; None if a leaf has none.
    pub fn from_node(node: &Node, index: &impl Fn(u64) -> Option<usize>) -> Option<SavedNode> {
        Some(match node {
            Node::Leaf(id) => SavedNode::Leaf(index(*id)?),
            Node::Split { axis, ratio, a, b } => {
                let (a, b) = (SavedNode::from_node(a, index), SavedNode::from_node(b, index));
                match (a, b) {
                    (Some(a), Some(b)) => SavedNode::Split { row: *axis == Axis::Row, ratio: *ratio, a: Box::new(a), b: Box::new(b) },
                    // A leaf that couldn't be saved gives its room to its sibling.
                    (Some(only), None) | (None, Some(only)) => only,
                    (None, None) => return None,
                }
            }
        })
    }

    /// Back to a pane tree, each index turned into an id by `id`. Leaves
    /// without one are dropped, and a leaf used twice keeps its first place.
    pub fn to_node(&self, id: &impl Fn(usize) -> Option<u64>) -> Option<Node> {
        let mut seen = Vec::new();
        self.to_node_inner(id, &mut seen)
    }

    fn to_node_inner(&self, id: &impl Fn(usize) -> Option<u64>, seen: &mut Vec<u64>) -> Option<Node> {
        match self {
            SavedNode::Leaf(i) => {
                let id = id(*i).filter(|id| !seen.contains(id))?;
                seen.push(id);
                Some(Node::Leaf(id))
            }
            SavedNode::Split { row, ratio, a, b } => {
                let (a, b) = (a.to_node_inner(id, seen), b.to_node_inner(id, seen));
                match (a, b) {
                    (Some(a), Some(b)) => Some(Node::Split {
                        axis: if *row { Axis::Row } else { Axis::Column },
                        ratio: ratio.clamp(0.15, 0.85),
                        a: Box::new(a),
                        b: Box::new(b),
                    }),
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                }
            }
        }
    }
}

/// The model and effort a conversation was using. Agents don't reliably
/// keep these with a conversation: some reopen it on whatever their own
/// settings say now. Each has its own file in ~/.gx/models, so windows
/// and other copies of gx can't overwrite each other's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Choice {
    fn file(session: &str) -> String {
        format!("models/{}", crate::compose::chat_file_name(session).replace(".md", ".json"))
    }

    /// What `session` was using, if it was with this agent.
    pub fn load(session: &str, agent: &str) -> Option<Choice> {
        let choice: Choice = serde_json::from_str(&crate::app_state::load_state(&Self::file(session))?).ok()?;
        (choice.agent == agent).then_some(choice)
    }

    pub fn save(&self, session: &str) {
        crate::app_state::save_state(&Self::file(session), &serde_json::to_string(self).unwrap_or_default());
    }

    pub fn forget(session: &str) {
        if let Some(file) = crate::app_state::state_file(&Self::file(session)) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// The next change that brings a session at `model` and `effort` back to
    /// this, or None once it's there. The model goes first: it decides which
    /// efforts there are. When the model is gone, its effort means nothing.
    pub fn next_step(&mut self, model: Option<&str>, models: &[&str], effort: Option<&str>, efforts: &[&str]) -> Option<Step> {
        if let Some(want) = self.model.take().filter(|m| model != Some(m.as_str())) {
            if !models.contains(&want.as_str()) {
                self.effort = None;
                return None;
            }
            return Some(Step::Model(want));
        }
        let want = self.effort.take().filter(|e| effort != Some(e.as_str()) && efforts.contains(&e.as_str()))?;
        Some(Step::Effort(want))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Model(String),
    Effort(String),
}

impl Saved {
    pub fn load() -> Option<Saved> {
        let text = crate::app_state::load_state(FILE)?;
        serde_json::from_str::<Saved>(&text).ok().filter(|s| !s.views.is_empty())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn write(json: &str) {
        crate::app_state::save_state(FILE, json);
    }
}

// ---------- what a workspace saves and how it comes back ----------

impl crate::chat::Gx {
    pub(crate) fn saved_chat(&self) -> SavedChat {
        SavedChat {
            agent: Some(self.conv.agent.id().to_string()),
            // Until the agent answers, the conversation still waiting to reopen.
            session_id: self.conv.session_id.clone().or_else(|| self.restore_session.clone()),
            title: self.conv.title.clone(),
            folder: self.host.is_some().then(|| self.workspace.clone()),
            pane_kind: (self.pane_kind != crate::chat::PaneKind::Agent).then(|| self.pane_kind.clone()),
            pane_tools: (self.pane_kind != crate::chat::PaneKind::Agent).then(|| self.saved_tools()),
        }
    }

    pub(crate) fn saved_tools(&self) -> SavedTools {
        let workbench = self.bench.open.then(|| match self.bench.tab {
            Some(crate::workbench::Tab::Files) => "files".to_string(),
            _ => "changes".to_string(),
        });
        let url = &self.browser.tab.url;
        let (terminal_ids, terminal_front, terminal_layouts) = self.kept_terminals();
        SavedTools {
            terminal_ids,
            terminal_front,
            terminal_layouts,
            workbench,
            file: self.bench.viewing_path().map(str::to_string),
            open_files: self.editor_open_files(),
            diff: self.editor_current_diff(),
            browser_open: self.browser.open,
            browser_url: (!url.is_empty() && url != "about:blank").then(|| url.clone()),
            terminal_open: self.term.open,
            terminal_tabs: self.term.tab_count(),
        }
    }

    /// This workspace as saved, with the chats split off beside it.
    pub(crate) fn saved_view(&self, cx: &gpui::App) -> SavedView {
        let ids: Vec<u64> = self.split_chats.iter().map(|(id, _)| *id).collect();
        let index = |id: u64| if id == 0 { Some(0) } else { ids.iter().position(|x| *x == id).map(|i| i + 1) };
        // Floating conversations remain visible in the restored split layout.
        let mut layout = self.chat_tree.clone();
        for floating in &self.floating_chats {
            if layout == crate::shell::Node::Leaf(crate::chat::EMPTY_CHAT) {
                layout = crate::shell::Node::Leaf(floating.id);
            } else if !layout.contains(floating.id) {
                let mut leaves = Vec::new();
                layout.leaves(&mut leaves);
                layout.split(leaves[0], crate::shell::Axis::Row, floating.id);
            }
        }
        SavedView {
            path: self.workspace.clone(),
            machine: self.remote_host.as_ref().map(|h| h.profile()),
            chat: self.saved_chat(),
            tools: self.saved_tools(),
            chats: self.split_chats.iter().map(|(_, g)| g.read(cx).saved_chat()).collect(),
            chat_layout: (!ids.is_empty()).then(|| SavedNode::from_node(&layout, &index)).flatten(),
            chat_focus: index(self.chat_focus).unwrap_or(0),
        }
    }

    /// Open the tools and chats `view` had. The keyboard stays with the chat.
    pub(crate) fn restore_view(&mut self, view: &SavedView, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        let tools = &view.tools;
        if !view.chats.is_empty() {
            let mut editor_id = None;
            let mut ids = Vec::new();
            for saved in &view.chats {
                let editor = saved.pane_kind.as_ref().is_some_and(|kind| kind.is_editor());
                if editor && let Some(id) = editor_id {
                    if let Some((_, pane)) = self.split_chats.iter().find(|(pane_id, _)| *pane_id == id) {
                        pane.update(cx, |pane, cx| pane.merge_restored_editor(saved, cx));
                    }
                    ids.push(id);
                } else {
                    let id = self.add_chat(Some(saved.clone()), window, cx);
                    if editor { editor_id = Some(id); }
                    ids.push(id);
                }
            }
            (self.chat_tree, self.chat_focus) = view.restore_chat_layout(&ids);
            // Extensions once opened as a pane of its own; it's a dialog now.
            let stale: Vec<u64> = self.split_chats.iter()
                .filter(|(_, pane)| pane.read(cx).pane_kind == crate::chat::PaneKind::Extensions)
                .map(|(id, _)| *id).collect();
            for id in stale {
                self.split_chats.retain(|(pane_id, _)| *pane_id != id);
                self.chat_tree = self.chat_tree.clone().remove(id).unwrap_or(crate::shell::Node::Leaf(0));
                if self.chat_focus == id { self.chat_focus = 0; }
            }
            if let Some(saved) = view.chat_focus.checked_sub(1).and_then(|index| view.chats.get(index)) {
                if saved.pane_kind.as_ref().is_some_and(|kind| kind.is_editor()) {
                    if let Some((_, pane)) = self.split_chats.iter().find(|(id, _)| Some(*id) == editor_id) {
                        pane.update(cx, |pane, cx| pane.merge_restored_editor(saved, cx));
                    }
                }
            }
        }
        // Older sessions stored tools on the workspace itself. Move those
        // surfaces into peer panes, reconnecting any saved terminal sessions.
        if let Some(tab) = &tools.workbench {
            let kind = if tab == "files" { crate::chat::PaneKind::Files } else { crate::chat::PaneKind::Changes };
            self.open_workspace_pane(kind, window, cx);
        }
        for file in &tools.open_files {
            if self.remote_host.is_some() || self.workspace.join(file).is_file() {
                self.open_workspace_pane(crate::chat::PaneKind::File(file.clone()), window, cx);
            }
        }
        if let Some(file) = &tools.file {
            if self.remote_host.is_some() || self.workspace.join(file).is_file() {
                self.open_workspace_pane(crate::chat::PaneKind::File(file.clone()), window, cx);
            }
        }
        if !tools.terminal_ids.is_empty() {
            for id in &tools.terminal_ids {
                let mut saved = tools.clone();
                saved.terminal_ids = vec![*id];
                saved.terminal_front = 0;
                saved.terminal_layouts.clear();
                self.open_workspace_pane_saved(crate::chat::PaneKind::Terminal, Some(saved), window, cx);
            }
        } else if tools.terminal_open {
            for _ in 0..tools.terminal_tabs.max(1) {
                self.open_workspace_pane_saved(crate::chat::PaneKind::Terminal, None, window, cx);
            }
        }
        if tools.browser_open {
            self.open_workspace_pane_saved(crate::chat::PaneKind::Browser, Some(tools.clone()), window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_layout_does_not_reopen_closed_primary_agent() {
        let view = SavedView { chat_layout: Some(SavedNode::Leaf(1)), chat_focus: 0, ..Default::default() };
        let (tree, focus) = view.restore_chat_layout(&[37]);
        assert_eq!(tree, Node::Leaf(37));
        assert_eq!(focus, 37);
    }

    #[test]
    fn utility_panes_round_trip_without_losing_terminal_ids() {
        let saved = Saved { views: vec![SavedView {
            chats: vec![
                SavedChat { pane_kind: Some(crate::chat::PaneKind::File("src/main.rs".into())), ..Default::default() },
                SavedChat { pane_kind: Some(crate::chat::PaneKind::Terminal),
                    pane_tools: Some(SavedTools { terminal_ids: vec![42], ..Default::default() }), ..Default::default() },
            ],
            chat_layout: Some(SavedNode::Split { row: true, ratio: 0.5,
                a: Box::new(SavedNode::Leaf(0)), b: Box::new(SavedNode::Split { row: false, ratio: 0.5,
                    a: Box::new(SavedNode::Leaf(1)), b: Box::new(SavedNode::Leaf(2)) }) }),
            ..Default::default()
        }], ..Default::default() };
        let restored: Saved = serde_json::from_str(&saved.to_json()).unwrap();
        assert_eq!(restored, saved);
        let (layout, _) = restored.views[0].restore_chat_layout(&[10, 11]);
        assert!(layout.contains(0) && layout.contains(10) && layout.contains(11));
    }

    #[test]
    fn legacy_editor_panes_can_share_one_restored_leaf() {
        let view = SavedView { chat_layout: Some(SavedNode::Split {
            row: true, ratio: 0.5,
            a: Box::new(SavedNode::Leaf(0)),
            b: Box::new(SavedNode::Split { row: false, ratio: 0.5,
                a: Box::new(SavedNode::Leaf(1)), b: Box::new(SavedNode::Leaf(2)) }),
        }), chat_focus: 2, ..Default::default() };
        let (tree, focus) = view.restore_chat_layout(&[7, 7]);
        let mut leaves = Vec::new();
        tree.leaves(&mut leaves);
        assert_eq!(leaves, [0, 7]);
        assert_eq!(focus, 7);
        let (fallback, _) = SavedView::default().restore_chat_layout(&[7, 7]);
        let mut leaves = Vec::new();
        fallback.leaves(&mut leaves);
        assert_eq!(leaves, [0, 7]);
    }

    #[test]
    fn editor_paths_round_trip_with_the_selected_file() {
        let saved = SavedTools { file: Some("src/main.rs".into()),
            open_files: vec!["src/main.rs".into(), "README.md".into()], ..Default::default() };
        let json = serde_json::to_string(&saved).unwrap();
        let restored: SavedTools = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, saved);
    }

    #[test]
    fn restoring_chat_layout_keeps_closed_panes_hidden() {
        let saved = SavedView {
            chats: vec![SavedChat::default(), SavedChat::default()],
            chat_layout: Some(SavedNode::Split {
                row: true,
                ratio: 0.5,
                a: Box::new(SavedNode::Leaf(0)),
                b: Box::new(SavedNode::Leaf(2)),
            }),
            chat_focus: 1,
            ..SavedView::default()
        };
        let saved: SavedView = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let (layout, focus) = saved.restore_chat_layout(&[10, 11]);
        assert_eq!(saved.chats.len(), 2);
        assert!(layout.contains(11));
        assert!(!layout.contains(10));
        assert_eq!(focus, 0);
    }

    #[test]
    fn restoring_legacy_chats_without_a_layout_shows_their_panes() {
        let saved: SavedView = serde_json::from_str(r#"{"chats":[{}],"chat_focus":1}"#).unwrap();
        let (layout, focus) = saved.restore_chat_layout(&[10]);
        assert!(layout.contains(0));
        assert!(layout.contains(10));
        assert_eq!(focus, 10);
    }

    #[test]
    fn layout_round_trips_through_indexes() {
        let mut t = Node::Leaf(7);
        t.split(7, Axis::Row, 9);
        t.split(9, Axis::Column, 4);
        t.set_ratio(&[], 0.3);
        let ids = [7u64, 9, 4];
        let saved = SavedNode::from_node(&t, &|id| ids.iter().position(|x| *x == id)).unwrap();
        let json = serde_json::to_string(&saved).unwrap();
        let back: SavedNode = serde_json::from_str(&json).unwrap();
        // New ids on the way back in, like a fresh launch gets.
        let node = back.to_node(&|i| Some(100 + i as u64)).unwrap();
        let mut leaves = Vec::new();
        node.leaves(&mut leaves);
        assert_eq!(leaves, vec![100, 101, 102]);
        assert!(matches!(node, Node::Split { axis: Axis::Row, ratio, .. } if (ratio - 0.3).abs() < 1e-6));
    }

    #[test]
    fn missing_leaves_collapse() {
        let saved = SavedNode::Split {
            row: true,
            ratio: 0.5,
            a: Box::new(SavedNode::Leaf(0)),
            b: Box::new(SavedNode::Leaf(5)),
        };
        assert_eq!(saved.to_node(&|i| (i == 0).then_some(1)), Some(Node::Leaf(1)));
        let twice = SavedNode::Split { row: false, ratio: 0.5, a: Box::new(SavedNode::Leaf(0)), b: Box::new(SavedNode::Leaf(0)) };
        assert_eq!(twice.to_node(&|i| Some(i as u64)), Some(Node::Leaf(0)));
    }

    #[test]
    fn a_choice_restores_the_model_then_its_effort() {
        let saved = Choice { agent: "codex".into(), model: Some("sol".into()), effort: Some("medium".into()) };
        // Reopened on another model: model first, then effort.
        let mut c = saved.clone();
        assert_eq!(c.next_step(Some("luna"), &["luna", "sol"], Some("high"), &["high"]), Some(Step::Model("sol".into())));
        assert_eq!(c.next_step(Some("sol"), &["luna", "sol"], Some("high"), &["medium", "high"]), Some(Step::Effort("medium".into())));
        assert_eq!(c.next_step(Some("sol"), &["luna", "sol"], Some("medium"), &["medium", "high"]), None);
        // Already right: nothing to send.
        assert_eq!(saved.clone().next_step(Some("sol"), &["sol"], Some("medium"), &["medium"]), None);
        // The model is gone: its effort isn't put on another model.
        let mut c = saved.clone();
        assert_eq!(c.next_step(Some("luna"), &["luna"], Some("high"), &["medium", "high"]), None);
        assert_eq!(c.next_step(Some("luna"), &["luna"], Some("high"), &["medium", "high"]), None);
    }

    #[test]
    fn old_or_partial_files_still_read() {
        let s: Saved = serde_json::from_str(r#"{"views":[{"path":"/tmp"}]}"#).unwrap();
        assert_eq!(s.views[0].path, PathBuf::from("/tmp"));
        assert_eq!(s.views[0].tools, SavedTools::default());
        assert!(s.layout.is_none());
    }
}
