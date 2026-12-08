//! Where the workspace's tools sit: Changes & Files, the browser and the
//! terminal each live in the left, right or bottom dock, or in a main tab.
//!
//! The terminal starts at the bottom, extensions on the right. A dock
//! shows one tool at a time: opening a tool closes whatever else was in its
//! dock. Dragging a tool by the grip in its header onto another dock moves
//! it there, and that dock is where it opens from then on (saved in
//! ~/.gx/docks).

use std::collections::HashMap;

use gpui::{div, prelude::*, AnyElement, Context, CursorStyle, MouseButton, Render, SharedString, Window};
use serde_json::{json, Value};

use crate::{
    theme::{px, rgb, rgba},
    app_state::{load_state, save_state},
    chat::Gx,
    ui::{ACCENT, FAINT, INK, MUTED},
    workbench::Doc,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tool {
    /// Changes and Files.
    Workbench,
    Browser,
    Terminal,
    /// Extensions' own panels.
    Extension,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Workbench, Tool::Browser, Tool::Terminal, Tool::Extension];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Tool::Workbench => "workbench",
            Tool::Browser => "browser",
            Tool::Terminal => "terminal",
            Tool::Extension => "extension",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Tool::Workbench => "Changes & Files",
            Tool::Browser => "Browser",
            Tool::Terminal => "Terminal",
            Tool::Extension => "Extensions",
        }
    }

    pub(crate) fn can_tab(self) -> bool {
        self != Tool::Workbench
    }

    pub(crate) fn dragged(self) -> DraggedTool {
        DraggedTool { tool: self, label: self.label().into() }
    }

    fn default_side(self) -> Side {
        match self {
            Tool::Terminal => Side::Bottom,
            Tool::Extension => Side::Right,
            _ => Side::Left,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 3] = [Side::Left, Side::Right, Side::Bottom];

    fn id(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Bottom => "bottom",
        }
    }

    fn from_id(s: &str) -> Option<Side> {
        Side::ALL.into_iter().find(|x| x.id() == s)
    }
}

#[derive(Default)]
pub struct Docks {
    place: HashMap<Tool, Side>,
    /// Tools in the main tab strip, in the order they were added. Their dock
    /// positions stay available if they are dragged back out.
    pub tabbed: Vec<Tool>,
    /// Widths of the left and right docks and height of the bottom one, in
    /// points; None is the default size.
    pub left_w: Option<f32>,
    pub right_w: Option<f32>,
    pub bottom_h: Option<f32>,
    /// The dock edge being dragged.
    pub resizing: Option<Side>,
}

impl Docks {
    pub fn load() -> Docks {
        let saved: Value = load_state("docks").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let mut docks = Self::from_saved(&saved);
        let num = |k: &str| load_state(k).and_then(|w| w.parse().ok());
        docks.left_w = num("panel_width");
        docks.right_w = num("panel_width_right");
        docks.bottom_h = num("bottom_height");
        docks
    }

    fn from_saved(saved: &Value) -> Docks {
        let mut place = HashMap::new();
        for t in Tool::ALL {
            if let Some(side) = saved[t.id()].as_str().and_then(Side::from_id) {
                place.insert(t, side);
            }
        }
        let tabbed = saved["tabs"].as_array().map(|ids| {
            let mut tabs = Vec::new();
            for id in ids {
                if let Some(t) = Tool::ALL.into_iter().find(|t| t.can_tab() && Some(t.id()) == id.as_str()) {
                    if !tabs.contains(&t) { tabs.push(t); }
                }
            }
            tabs
        }).unwrap_or_default();
        Docks { place, tabbed, ..Default::default() }
    }

    pub fn side(&self, t: Tool) -> Side {
        self.place.get(&t).copied().unwrap_or(t.default_side())
    }

    fn save_place(&self) {
        save_state("docks", &self.saved_place().to_string());
    }

    fn saved_place(&self) -> Value {
        let mut map: serde_json::Map<String, Value> = self.place.iter().map(|(t, s)| (t.id().to_string(), json!(s.id()))).collect();
        map.insert("tabs".into(), json!(self.tabbed.iter().map(|t| t.id()).collect::<Vec<_>>()));
        Value::Object(map)
    }

    fn tab(&mut self, t: Tool) {
        if t.can_tab() && !self.tabbed.contains(&t) {
            self.tabbed.push(t);
        }
    }

    fn dock(&mut self, t: Tool, side: Side) {
        self.tabbed.retain(|tool| *tool != t);
        self.place.insert(t, side);
    }

    fn occupies(&self, t: Tool, side: Side) -> bool {
        !self.tabbed.contains(&t) && self.side(t) == side
    }

    pub fn save_sizes(&self) {
        let put = |k: &str, v: Option<f32>| save_state(k, &v.map(|w| w.round().to_string()).unwrap_or_default());
        put("panel_width", self.left_w);
        put("panel_width_right", self.right_w);
        put("bottom_height", self.bottom_h);
    }
}

/// A tool being dragged by its grip to another dock.
#[derive(Clone)]
pub struct DraggedTool {
    tool: Tool,
    label: SharedString,
}

impl Render for DraggedTool {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x0000001a))
            .shadow_lg()
            .text_size(px(12.5))
            .text_color(rgb(INK))
            .child(self.label.clone())
    }
}

impl Gx {
    pub(crate) fn active_tool_tab(&self) -> Option<Tool> {
        match self.bench.doc {
            Some(Doc::Tool(t)) => Some(t),
            _ => None,
        }
    }

    pub(crate) fn tool_visible(&self, t: Tool) -> bool {
        self.tool_open(t) && (!self.docks.tabbed.contains(&t) || self.active_tool_tab() == Some(t))
    }

    pub(crate) fn dismiss_tool_tab(&mut self, t: Tool) {
        if self.active_tool_tab() == Some(t) {
            // Closing a tool must always leave a usable main tab, even while
            // a background file operation is finishing.
            self.bench.doc = None;
            self.show_conversation_with_tabs();
        }
    }

    pub(crate) fn move_tool_to_tab(&mut self, t: Tool) {
        if !t.can_tab() || self.bench.file_busy { return; }
        self.docks.tab(t);
        self.docks.save_place();
        self.activate_tool_tab(t);
    }

    pub fn tool_open(&self, t: Tool) -> bool {
        match t {
            Tool::Workbench => self.bench.open,
            Tool::Browser => self.browser.open,
            Tool::Terminal => self.term.open,
            Tool::Extension => self.ext_panels.showing(),
        }
    }

    pub fn close_tool(&mut self, t: Tool) {
        self.dismiss_tool_tab(t);
        match t {
            Tool::Workbench => self.close_workbench(),
            Tool::Browser => self.close_browser(),
            Tool::Terminal => {
                self.term.open = false;
                self.term.focused = false;
            }
            Tool::Extension => self.close_ext_panels(),
        }
    }

    /// Before opening `t`: close whatever else is open in its dock.
    pub fn make_room(&mut self, t: Tool) {
        if self.docks.tabbed.contains(&t) {
            self.activate_tool_tab(t);
            return;
        }
        let side = self.docks.side(t);
        for other in Tool::ALL {
            if other != t && self.docks.occupies(other, side) && self.tool_open(other) {
                self.close_tool(other);
            }
        }
    }

    /// The tool showing in a dock.
    pub fn tool_at(&self, side: Side) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| self.tool_open(*t) && self.docks.occupies(*t, side))
    }

    fn move_tool(&mut self, t: Tool, side: Side) {
        self.docks.dock(t, side);
        self.dismiss_tool_tab(t);
        self.docks.save_place();
        if self.tool_open(t) {
            self.make_room(t);
        }
    }

    /// The handle in a tool's header that drags it to another dock.
    pub fn tool_grip(&self, t: Tool) -> impl IntoElement {
        div()
            .id(SharedString::from(format!("grip-{}", t.id())))
            .flex_none()
            .w(px(14.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_size(px(11.))
            .text_color(rgb(FAINT))
            .hover(|s| s.text_color(rgb(MUTED)))
            .cursor(CursorStyle::OpenHand)
            .child("⠿")
            .on_drag(t.dragged(), |d, _, _, cx| cx.new(|_| d.clone()))
    }

    /// While a tool is dragged: the three docks and the main tab strip.
    pub fn render_drop_zones(&self, top: f32, tabs: (f32, f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let zone = |side: Side| {
            let label = match side {
                Side::Left => "Left",
                Side::Right => "Right",
                Side::Bottom => "Bottom",
            };
            let el = div()
                .id(SharedString::from(format!("drop-{}", side.id())))
                .absolute()
                .flex()
                .items_center()
                .justify_center()
                .rounded_xl()
                .border_1()
                .border_color(rgba(0x4a6cf733))
                .bg(rgba(0x4a6cf70d))
                .text_size(px(12.))
                .text_color(rgb(ACCENT))
                .drag_over::<DraggedTool>(|s, _, _, _| s.bg(rgba(0x4a6cf726)).border_color(rgba(0x4a6cf799)))
                .on_drop(cx.listener(move |this, d: &DraggedTool, _, cx| {
                    this.move_tool(d.tool, side);
                    cx.notify();
                }))
                .child(label);
            match side {
                Side::Left => el.left(px(10.)).top(px(top + 10.)).bottom(px(10.)).w(px(150.)),
                Side::Right => el.right(px(10.)).top(px(top + 10.)).bottom(px(10.)).w(px(150.)),
                Side::Bottom => el.left(px(170.)).right(px(170.)).bottom(px(10.)).h(px(120.)),
            }
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(rgba(0xffffff66))
            .child(zone(Side::Left))
            .child(zone(Side::Right))
            .child(zone(Side::Bottom))
            .child(div().id("drop-main-tabs").absolute()
                .left(px(tabs.0)).top(px(tabs.1)).w(px(tabs.2)).h(px(36.))
                .flex().items_center().justify_center().rounded_md()
                .border_1().border_color(rgba(0x4a6cf766)).bg(rgba(0x4a6cf71a))
                .text_size(px(12.)).text_color(rgb(ACCENT))
                .can_drop(|d, _, _| d.downcast_ref::<DraggedTool>().is_some_and(|d| d.tool.can_tab()))
                .drag_over::<DraggedTool>(|s, _, _, _| s.bg(rgba(0x4a6cf733)).border_color(rgb(ACCENT)))
                .on_drop(cx.listener(|this, d: &DraggedTool, window, cx| {
                    this.move_tool_to_tab(d.tool);
                    window.focus(&this.focus);
                    cx.notify();
                }))
                .child("Open as tab"))
            .into_any_element()
    }

    pub(crate) fn render_tool_tab(&mut self, t: Tool, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let top = if self.chat_only && self.under_bar { 76. } else { 38. };
        // A terminal pane's one header line shares the row with the pane's
        // own controls instead of sitting under an empty band for them.
        let terminal_pane = t == Tool::Terminal && self.pane_kind == crate::chat::PaneKind::Terminal;
        let top = if terminal_pane {
            crate::chat::terminal_controls_top(self.under_bar) + 12. - crate::terminal::PANE_HEADER_H / 2.
        } else { top };
        let body = self.render_tool(t, Side::Bottom, w, (h - top).max(1.), window, cx);
        div().size_full().flex().flex_col().pt(px(top)).bg(rgb(if terminal_pane { 0xfcfcfd } else { 0xffffff }))
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
            .into_any_element()
    }

    /// The draggable edge of a dock, on its chat side.
    pub fn render_dock_edge(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let on = self.docks.resizing == Some(side);
        let base = div().id(SharedString::from(format!("dock-edge-{}", side.id()))).absolute().hover(|s| s.bg(rgba(0x4a6cf722)));
        let base = match side {
            Side::Left => base.top_0().bottom_0().right(px(-3.)).w(px(6.)).cursor(CursorStyle::ResizeLeftRight),
            Side::Right => base.top_0().bottom_0().left(px(-3.)).w(px(6.)).cursor(CursorStyle::ResizeLeftRight),
            Side::Bottom => base.left_0().right_0().top(px(-3.)).h(px(6.)).cursor(CursorStyle::ResizeUpDown),
        };
        base.when(on, |d| d.bg(rgba(0x4a6cf744)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.docks.resizing = Some(side);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                // Double-click puts the dock back to its default size.
                if ev.click_count() >= 2 {
                    match side {
                        Side::Left => this.docks.left_w = None,
                        Side::Right => this.docks.right_w = None,
                        Side::Bottom => this.docks.bottom_h = None,
                    }
                    this.docks.save_sizes();
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// The tool in a dock, `w` by `h` points. Side docks leave room for the top bar.
    pub fn render_tool(&mut self, t: Tool, side: Side, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let inset = side != Side::Bottom;
        match t {
            Tool::Workbench => self.render_workbench(w, inset, cx),
            Tool::Browser => {
                self.browser.ensure(window, cx);
                self.render_browser(w, inset, cx)
            }
            Tool::Terminal => {
                let body = self.render_terminal(w * self.zoom, Some(if inset { h - 38. } else { h }), window, cx);
                div().size_full().bg(rgb(0xfcfcfd)).when(inset, |d| d.pt(px(38.))).child(body).into_any_element()
            }
            Tool::Extension => self.render_ext_panel(w, inset, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabbing_multiple_tools_frees_their_docks_without_duplicates() {
        let mut docks = Docks::default();
        docks.dock(Tool::Browser, Side::Right);
        for tool in [Tool::Browser, Tool::Terminal, Tool::Extension, Tool::Browser, Tool::Workbench] {
            docks.tab(tool);
        }
        assert_eq!(docks.tabbed, [Tool::Browser, Tool::Terminal, Tool::Extension]);
        for tool in [Tool::Browser, Tool::Terminal, Tool::Extension] {
            assert!(Side::ALL.into_iter().all(|side| !docks.occupies(tool, side)));
        }
        assert!(docks.occupies(Tool::Workbench, Side::Left));
        assert_eq!(docks.side(Tool::Browser), Side::Right);
    }

    #[test]
    fn dragging_back_to_a_dock_keeps_the_other_tabs() {
        let mut docks = Docks::default();
        docks.tab(Tool::Browser);
        docks.tab(Tool::Terminal);
        docks.dock(Tool::Browser, Side::Bottom);
        assert_eq!(docks.tabbed, [Tool::Terminal]);
        assert!(docks.occupies(Tool::Browser, Side::Bottom));
        assert!(!docks.occupies(Tool::Browser, Side::Left));
        assert!(!docks.occupies(Tool::Terminal, Side::Bottom));
    }

    #[test]
    fn saved_layout_restores_tabs_and_accepts_existing_dock_settings() {
        let old = json!({"browser": "right", "terminal": "left"});
        let mut docks = Docks::from_saved(&old);
        assert!(docks.tabbed.is_empty());
        assert!(docks.occupies(Tool::Browser, Side::Right));
        docks.tab(Tool::Terminal);
        docks.tab(Tool::Browser);
        let restored = Docks::from_saved(&docks.saved_place());
        assert_eq!(restored.tabbed, [Tool::Terminal, Tool::Browser]);
        assert_eq!(restored.side(Tool::Browser), Side::Right);
        assert_eq!(restored.side(Tool::Terminal), Side::Left);
    }

    #[test]
    fn saved_tabs_ignore_unknown_tools_duplicates_and_the_file_tree() {
        let docks = Docks::from_saved(&json!({"tabs": ["browser", "workbench", "unknown", "browser", null, "extension"]}));
        assert_eq!(docks.tabbed, [Tool::Browser, Tool::Extension]);
        assert!(docks.occupies(Tool::Workbench, Side::Left));
        assert!(Docks::from_saved(&Value::Null).tabbed.is_empty());
    }
}
