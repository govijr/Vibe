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
    /// Chats split off beside the workspace's own.
    pub chats: Vec<SavedChat>,
    /// The chat area's splits: leaf 0 is `chat`, leaf i is `chats[i - 1]`.
    pub chat_layout: Option<SavedNode>,
    pub chat_focus: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedChat {
    pub agent: Option<String>,
    pub session_id: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTools {
    /// "changes" or "files" while that panel is open.
    pub workbench: Option<String>,
    /// The file open in the editor, relative to the workspace.
    pub file: Option<String>,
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

impl Saved {
    pub fn load() -> Option<Saved> {
        let text = crate::load_state(FILE)?;
        serde_json::from_str::<Saved>(&text).ok().filter(|s| !s.views.is_empty())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn write(json: &str) {
        crate::save_state(FILE, json);
    }
}

// ---------- what a workspace saves and how it comes back ----------

impl crate::Gx {
    pub(crate) fn saved_chat(&self) -> SavedChat {
        SavedChat {
            agent: Some(self.agent.id().to_string()),
            // Until the agent answers, the conversation still waiting to reopen.
            session_id: self.session_id.clone().or_else(|| self.restore_session.clone()),
            title: self.title.clone(),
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
        SavedView {
            path: self.workspace.clone(),
            machine: self.remote_host.as_ref().map(|h| h.profile()),
            chat: self.saved_chat(),
            tools: self.saved_tools(),
            chats: self.split_chats.iter().map(|(_, g)| g.read(cx).saved_chat()).collect(),
            chat_layout: (!ids.is_empty()).then(|| SavedNode::from_node(&self.chat_tree, &index)).flatten(),
            chat_focus: index(self.chat_focus).unwrap_or(0),
        }
    }

    /// Open the tools and chats `view` had. The keyboard stays with the chat.
    pub(crate) fn restore_view(&mut self, view: &SavedView, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        let tools = &view.tools;
        if let Some(url) = &tools.browser_url {
            self.browser.go(url);
        }
        if tools.browser_open {
            self.open_browser(None);
        }
        if !tools.terminal_ids.is_empty() {
            // The shells kept running while gx was closed: reconnect, drawer open or not.
            self.reopen_terminals(&tools.terminal_ids, tools.terminal_front, &tools.terminal_layouts);
            if tools.terminal_open {
                self.make_room(crate::docks::Tool::Terminal);
            }
            self.term.open = tools.terminal_open;
            self.term.focused = false;
        } else if tools.terminal_open {
            self.open_terminal();
            for _ in 1..tools.terminal_tabs {
                self.new_terminal_tab();
            }
            self.term.focused = false;
        }
        if let Some(tab) = &tools.workbench {
            let tab = if tab == "files" { crate::workbench::Tab::Files } else { crate::workbench::Tab::Changes };
            self.open_workbench(tab, cx);
        }
        if let Some(file) = &tools.file {
            if self.remote_host.is_some() || self.workspace.join(file).is_file() {
                self.view_file(file, cx);
            }
        }
        if !view.chats.is_empty() {
            let ids: Vec<u64> = view.chats.iter().map(|c| self.add_chat(Some(c.clone()), window, cx)).collect();
            let id = |i: usize| if i == 0 { Some(0) } else { ids.get(i - 1).copied() };
            let tree = view.chat_layout.as_ref().and_then(|l| l.to_node(&id));
            // Chats the saved splits don't place go below the rest.
            let mut tree = tree.unwrap_or(Node::Leaf(0));
            for chat in &ids {
                if !tree.contains(*chat) {
                    let mut leaves = Vec::new();
                    tree.leaves(&mut leaves);
                    tree.split(*leaves.last().unwrap_or(&0), Axis::Column, *chat);
                }
            }
            self.chat_tree = tree;
            self.chat_focus = id(view.chat_focus).filter(|c| self.chat_tree.contains(*c)).unwrap_or(0);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn old_or_partial_files_still_read() {
        let s: Saved = serde_json::from_str(r#"{"views":[{"path":"/tmp"}]}"#).unwrap();
        assert_eq!(s.views[0].path, PathBuf::from("/tmp"));
        assert_eq!(s.views[0].tools, SavedTools::default());
        assert!(s.layout.is_none());
    }
}
