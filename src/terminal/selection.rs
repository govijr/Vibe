//! Sending a terminal selection to the chat.

use super::*;

impl Gx {
    /// Adds the selected terminal text to the next message. False if nothing is selected.
    pub fn terminal_selection_to_chat(&mut self) -> bool {
        let Some(s) = self.term.tabs.get(self.term.active) else { return false };
        let text = {
            let mut t = s.term.lock();
            let text = t.selection_to_string().filter(|x| !x.trim().is_empty());
            if text.is_some() {
                t.selection = None;
            }
            text
        };
        let Some(text) = text else { return false };
        let lines = text.trim_end().lines().count();
        let name = format!("{} · {} line{}", s.title, lines, if lines == 1 { "" } else { "s" });
        self.attachments.push(Attachment::Text { name, text });
        self.term.focused = false;
        self.focus_last_turn();
        true
    }

    /// The "Add to Chat ⌘L" pill at the end of a finished selection.
    pub(super) fn render_add_to_chat(&self, cell_w: f32, line_h: f32, grid_w: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.term.tabs.get(self.term.active)?;
        if s.selection_pointer.is_some() {
            return None;
        }
        let term = s.term.lock();
        let range = term.selection.as_ref().filter(|sel| !sel.is_empty())?.to_range(&*term)?;
        let offset = term.grid().display_offset() as i32;
        let rows = term.grid().screen_lines() as i32;
        drop(term);
        let row = (range.end.line.0 + offset).clamp(0, rows - 1);
        const W: f32 = 132.;
        let x = ((range.end.column.0 + 1) as f32 * cell_w + 8.).min(grid_w - W * theme::zoom()).max(0.);
        // Below the selection, or above it on the last rows.
        let y = if row + 2 < rows { (row + 1) as f32 * line_h + 4. } else { (row as f32) * line_h - 30. * theme::zoom() };
        Some(
            div()
                .id("term-add-to-chat")
                .absolute()
                .left(gpui::px(x))
                .top(gpui::px((y - s.scroll_fraction * line_h).max(0.)))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(26.))
                .rounded_lg()
                .bg(rgba(0xffffffee))
                .border_1()
                .border_color(rgba(0x00000014))
                .shadow_md()
                .font_family(".SystemUIFont")
                .text_size(px(12.))
                .text_color(rgb(INK))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(HOVER_BG)))
                .child("Add to Chat")
                .child(div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.5)).text_color(rgb(MUTED)).child(if cfg!(target_os = "macos") { "⌘L" } else { "Ctrl+Shift+L" }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.terminal_selection_to_chat();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }
}
