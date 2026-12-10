//! Publishing a folder to GitHub.

use super::*;

impl Gx {
    pub(super) fn open_publish(&mut self) {
        let b = &mut self.bench;
        b.publish_open = true;
        b.commit_menu = false;
        let name = self.workspace.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
        b.repo_name.set_text(&repo_slug(&name));
        b.repo_name.select_all();
        b.blur();
        b.editing_repo = true;
        self.touch_caret();
    }

    pub fn cancel_publish(&mut self) {
        self.bench.publish_open = false;
        self.bench.blur();
    }

    pub fn publish_repo(&mut self, cx: &mut Context<Self>) {
        let name = repo_slug(self.bench.repo_name.text.trim());
        if name.is_empty() {
            self.set_notice("Give the repository a name");
            return;
        }
        let public = self.bench.public;
        self.bench.publish_open = false;
        self.bench.blur();
        self.git_action(cx, move |dir| publish_to_github(dir, &name, public));
    }
}

impl Gx {
    pub(super) fn render_publish_form(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bench;
        let input = PromptElement {
            view: cx.entity(),
            placeholder: "repository-name".into(),
            width: px(width - 80.),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
            caret_on: self.caret_on && b.editing_repo,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xb0b0b5).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.bench.repo_name,
            pick_mut: |g: &mut Gx| &mut g.bench.repo_name,
            takes_input: b.editing_repo && self.palette.is_none(),
        };
        let field = div()
            .id("repo-name")
            .px_2p5()
            .py(px(6.))
            .rounded_md()
            .bg(rgb(if b.editing_repo { 0xffffff } else { 0xf5f5f7 }))
            .border_1()
            .border_color(rgb(if b.editing_repo { 0xcfcfd4 } else { 0xf5f5f7 }))
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(px(12.5))
            .line_height(relative(1.4))
            .text_color(rgb(INK))
            .child(input)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus);
                    this.browser.editing_address = false;
                    this.bench.blur();
                    this.bench.editing_repo = true;
                    this.touch_caret();
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let choice = |id: &'static str, label: &'static str, detail: &'static str, public: bool| {
            let on = b.public == public;
            div()
                .id(id)
                .flex_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if on { rgb(ACCENT) } else { rgba(0x00000014) })
                .when(on, |d| d.bg(rgba(0x4a6cf70f)))
                .cursor_pointer()
                .child(div().text_size(px(12.)).text_color(rgb(INK)).child(label))
                .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).child(detail))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bench.public = public;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x0000000f))
            .bg(rgb(0xfafafb))
            .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Publish to GitHub"))
            .child(field)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(choice("vis-private", "Private", "Only you and people you add", false))
                    .child(choice("vis-public", "Public", "Anyone can see it", true)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(text_button("publish-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.bench.publish_open = false;
                        this.bench.blur();
                        cx.notify();
                    })))
                    .child(
                        div()
                            .id("publish-go")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(ACCENT))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::rgb(0xffffff))
                            .hover(|s| s.opacity(0.9))
                            .cursor_pointer()
                            .child(if b.public { "Publish public repository" } else { "Publish private repository" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.publish_repo(cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}
