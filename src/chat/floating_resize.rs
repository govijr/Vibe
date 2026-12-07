//! Resize handles shared by detached conversations and terminals.

use super::*;

#[derive(Clone, Copy)]
pub(crate) enum FloatingPaneKind { Chat, Terminal }

#[derive(Clone, Copy)]
struct Edges { left: bool, right: bool, top: bool, bottom: bool }

#[derive(Clone, Copy)]
pub(crate) struct FloatingResize {
    kind: FloatingPaneKind,
    id: u64,
    edges: Edges,
    start: gpui::Point<Pixels>,
    rect: shell::Rect,
}

fn resized(rect: shell::Rect, edges: Edges, dx: f32, dy: f32, workspace: (f32, f32), zoom: f32) -> shell::Rect {
    let min_w = (280. * zoom).min(workspace.0.max(1.));
    let min_h = (200. * zoom).min(workspace.1.max(1.));
    let (mut left, mut top) = (rect.x, rect.y);
    let (mut right, mut bottom) = (rect.x + rect.w, rect.y + rect.h);
    if edges.left { left = (rect.x + dx).clamp(0., (right - min_w).max(0.)); }
    if edges.right { right = (right + dx).clamp(left + min_w, workspace.0.max(left + min_w)); }
    if edges.top { top = (rect.y + dy).clamp(0., (bottom - min_h).max(0.)); }
    if edges.bottom { bottom = (bottom + dy).clamp(top + min_h, workspace.1.max(top + min_h)); }
    shell::Rect { x: left, y: top, w: (right - left).max(1.), h: (bottom - top).max(1.) }
}

impl Gx {
    pub(crate) fn move_floating_resize(&mut self, ev: &MouseMoveEvent, window: &Window) -> bool {
        let Some(drag) = self.floating_resize else { return false };
        if !ev.dragging() { self.floating_resize = None; return false; }
        let (_, _, w, h) = self.pane_rect(window);
        let rect = resized(drag.rect, drag.edges, f32::from(ev.position.x - drag.start.x), f32::from(ev.position.y - drag.start.y), (w, h), self.zoom);
        match drag.kind {
            FloatingPaneKind::Chat => {
                if let Some(pane) = self.floating_chats.iter_mut().find(|pane| pane.id == drag.id && !pane.minimized) { pane.rect = rect; }
            }
            FloatingPaneKind::Terminal => self.set_floating_terminal_rect(drag.id, rect),
        }
        true
    }

    pub(crate) fn floating_resize_handles(&self, kind: FloatingPaneKind, id: u64, rect: shell::Rect, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut handles = Vec::new();
        for index in 0..8 {
            let edges = match index {
                0 => Edges { left: true, right: false, top: false, bottom: false },
                1 => Edges { left: false, right: true, top: false, bottom: false },
                2 => Edges { left: false, right: false, top: true, bottom: false },
                3 => Edges { left: false, right: false, top: false, bottom: true },
                4 => Edges { left: true, right: false, top: true, bottom: false },
                5 => Edges { left: false, right: true, top: true, bottom: false },
                6 => Edges { left: true, right: false, top: false, bottom: true },
                _ => Edges { left: false, right: true, top: false, bottom: true },
            };
            let handle = div().id(ElementId::NamedInteger("floating-resize".into(), index)).absolute();
            // Corners paint after edges so their diagonal cursor takes priority.
            let handle = match index {
                0 => handle.left_0().top(gpui::px(10.)).bottom(gpui::px(10.)).w(gpui::px(6.)).cursor(CursorStyle::ResizeLeftRight),
                1 => handle.right_0().top(gpui::px(10.)).bottom(gpui::px(10.)).w(gpui::px(6.)).cursor(CursorStyle::ResizeLeftRight),
                2 => handle.top_0().left(gpui::px(10.)).right(gpui::px(10.)).h(gpui::px(6.)).cursor(CursorStyle::ResizeUpDown),
                3 => handle.bottom_0().left(gpui::px(10.)).right(gpui::px(10.)).h(gpui::px(6.)).cursor(CursorStyle::ResizeUpDown),
                4 => handle.left_0().top_0().size(gpui::px(10.)).cursor(CursorStyle::ResizeUpLeftDownRight),
                5 => handle.right_0().top_0().size(gpui::px(10.)).cursor(CursorStyle::ResizeUpRightDownLeft),
                6 => handle.left_0().bottom_0().size(gpui::px(10.)).cursor(CursorStyle::ResizeUpRightDownLeft),
                _ => handle.right_0().bottom_0().size(gpui::px(10.)).cursor(CursorStyle::ResizeUpLeftDownRight),
            };
            handles.push(handle.on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                this.floating_resize = Some(FloatingResize { kind, id, edges, start: ev.position, rect });
                this.floating_drag = None;
                match kind {
                    FloatingPaneKind::Chat => {
                        this.chat_focus = id;
                        let focus = this.split_chats.iter().find(|(chat_id, _)| *chat_id == id)
                            .map(|(_, chat)| chat.read(cx).focus.clone()).unwrap_or_else(|| this.focus.clone());
                        window.focus(&focus);
                    }
                    FloatingPaneKind::Terminal => this.focus_floating_terminal(id, window),
                }
                cx.stop_propagation();
                cx.notify();
            })).into_any_element());
        }
        handles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizes_from_corners_and_clamps_to_workspace_and_minimum() {
        let rect = shell::Rect { x: 100., y: 100., w: 400., h: 300. };
        let corner = Edges { left: false, right: true, top: false, bottom: true };
        assert_eq!(resized(rect, corner, 100., 50., (800., 600.), 1.), shell::Rect { w: 500., h: 350., ..rect });
        assert_eq!(resized(rect, corner, -999., -999., (800., 600.), 1.), shell::Rect { w: 280., h: 200., ..rect });
        assert_eq!(resized(rect, corner, 999., 999., (800., 600.), 1.), shell::Rect { w: 700., h: 500., ..rect });
        let opposite = Edges { left: true, right: false, top: true, bottom: false };
        assert_eq!(resized(rect, opposite, 999., 999., (800., 600.), 1.), shell::Rect { x: 220., y: 200., w: 280., h: 200. });
    }
}
