//! Where the workspace's tools sit: Changes & Files, the browser and the
//! terminal each live in the left, right or bottom dock.
//!
//! The terminal starts at the bottom and everything else on the left. A dock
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

    fn id(self) -> &'static str {
        match self {
            Tool::Workbench => "workbench",
            Tool::Browser => "browser",
            Tool::Terminal => "terminal",
            Tool::Extension => "extension",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tool::Workbench => "Changes & Files",
            Tool::Browser => "Browser",
            Tool::Terminal => "Terminal",
            Tool::Extension => "Extensions",
        }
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

pub struct Docks {
    place: HashMap<Tool, Side>,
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
        let mut place = HashMap::new();
        let saved: Value = load_state("docks").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        for t in Tool::ALL {
            if let Some(side) = saved[t.id()].as_str().and_then(Side::from_id) {
                place.insert(t, side);
            }
        }
        let num = |k: &str| load_state(k).and_then(|w| w.parse().ok());
        Docks { place, left_w: num("panel_width"), right_w: num("panel_width_right"), bottom_h: num("bottom_height"), resizing: None }
    }

    pub fn side(&self, t: Tool) -> Side {
        self.place.get(&t).copied().unwrap_or(t.default_side())
    }

    fn save_place(&self) {
        let map: serde_json::Map<String, Value> = self.place.iter().map(|(t, s)| (t.id().to_string(), json!(s.id()))).collect();
        save_state("docks", &Value::Object(map).to_string());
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
    pub fn tool_open(&self, t: Tool) -> bool {
        match t {
            Tool::Workbench => self.bench.open,
            Tool::Browser => self.browser.open,
            Tool::Terminal => self.term.open,
            Tool::Extension => self.ext_panels.showing(),
        }
    }

    pub fn close_tool(&mut self, t: Tool) {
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
        let side = self.docks.side(t);
        for other in Tool::ALL {
            if other != t && self.docks.side(other) == side && self.tool_open(other) {
                self.close_tool(other);
            }
        }
    }

    /// The tool showing in a dock.
    pub fn tool_at(&self, side: Side) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| self.tool_open(*t) && self.docks.side(*t) == side)
    }

    fn move_tool(&mut self, t: Tool, side: Side) {
        self.docks.place.insert(t, side);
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
            .on_drag(DraggedTool { tool: t, label: t.label().into() }, |d, _, _, cx| cx.new(|_| d.clone()))
    }

    /// While a tool is dragged: the three docks to drop it on.
    pub fn render_drop_zones(&self, top: f32, cx: &mut Context<Self>) -> AnyElement {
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
