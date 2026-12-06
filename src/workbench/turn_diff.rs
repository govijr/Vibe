//! Drawing what one agent turn changed: a strip of its files and the diff
//! of the one picked, from the turn's checkpoints.

use super::*;
use crate::ui::DANGER;

impl Gx {
    /// Open `diff` in the main pane, in place of the conversation.
    pub(crate) fn show_turn_diff(&mut self, diff: TurnDiff) {
        self.save_on_tab_switch();
        self.bench.file_request += 1;
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.diff_scroll = Default::default();
        self.bench.doc = Some(Doc::TurnDiff(diff));
    }

    pub(super) fn render_turn_diff(&self, diff: &TurnDiff, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let (added, removed) = diff.files.iter().fold((0, 0), |(a, r), (c, _)| (a + c.added, r + c.removed));
        let count = diff.files.len();
        let header = div()
            .h(px(40.))
            .px_4()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgba(0x0000000d))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(format!("Changes in turn {}", diff.turn + 1)))
            .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(format!("{count} file{}", if count == 1 { "" } else { "s" })))
            .child(counts(added, removed))
            .child(div().flex_1())
            .child(div().id("discard-turn-diff").px_2().py_1().rounded_md().cursor_pointer()
                .text_size(px(11.5)).text_color(rgb(if self.discard_turn_armed(diff.turn) { DANGER } else { MUTED }))
                .hover(|s| s.bg(rgb(HOVER_BG)))
                .child(if self.discard_turn_armed(diff.turn) { "Discard turn? Click again" } else { "Discard turn changes" })
                .on_click(cx.listener({ let turn = diff.turn; move |this, _, _, cx| { this.discard_turn_changes(turn); cx.notify(); } })))
            .child(icon_button("turn-diff-close", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.close_doc();
                cx.notify();
            })));

        let mut strip = div()
            .id("turn-diff-files")
            .h(px(34.))
            .px_2()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(rgba(0x0000000d));
        for (i, (change, _)) in diff.files.iter().enumerate() {
            let on = i == diff.selected;
            strip = strip.child(
                div()
                    .id(ElementId::NamedInteger("turn-diff-file".into(), i as u64))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .h(px(24.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgb(HOVER_BG)))
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(file_icons::icon(file_name(&change.path)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(if on { INK } else { BODY }))
                            .when(change.status == 'D', |d| d.line_through())
                            .child(file_name(&change.path).to_string()),
                    )
                    .child(counts(change.added, change.removed))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Doc::TurnDiff(d)) = &mut this.bench.doc {
                            d.selected = i;
                        }
                        this.bench.diff_scroll = Default::default();
                        cx.notify();
                    })),
            );
        }

        let (change, lines) = &diff.files[diff.selected.min(count.saturating_sub(1))];
        let what = match change.status {
            'A' => "Added",
            'D' => "Deleted",
            _ => "Modified",
        };
        let path_bar = div()
            .h(px(28.))
            .px_4()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .text_size(px(11.5))
            .child(div().min_w_0().text_ellipsis().overflow_hidden().whitespace_nowrap().text_color(rgb(FAINT)).child(change.path.clone()))
            .child(div().flex_none().text_color(rgb(MUTED)).child(what));
        let body = if lines.is_empty() && change.added + change.removed == 0 {
            empty_state("A binary file, or only its permissions changed.", None)
        } else {
            self.render_diff_view(lines, &lang_for(&change.path), width, Some((diff.turn, change.path.clone(), diff.displayed[diff.selected].clone())), cx)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .pt(px(38.))
            .bg(rgb(0xffffff))
            .when(self.bench.files().next().is_some() || self.docks.tabbed.iter().any(|t| self.tool_open(*t)), |d| d.child(
                div().h(px(36.)).flex().flex_none().border_b_1().border_color(rgba(0x0000000d))
                    .child(self.render_file_tabs(false, cx)),
            ))
            .child(header)
            .child(strip)
            .child(path_bar)
            .child(body)
            .into_any_element()
    }
}

/// "+12 −3" in the diff colours, leaving out a side that's zero.
pub(crate) fn counts(added: usize, removed: usize) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .font_family(crate::platform::MONO_FONT)
        .text_size(px(11.))
        .when(added > 0, |d| d.child(div().text_color(rgb(ADD_FG)).child(format!("+{added}"))))
        .when(removed > 0, |d| d.child(div().text_color(rgb(DEL_FG)).child(format!("−{removed}"))))
}
