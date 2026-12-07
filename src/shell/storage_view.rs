//! Drawing the storage manager: the disk, what's taking room, and whether
//! each thing is safe to delete.

use super::*;
use crate::storage::{format_age, format_bytes, Action, Category, Item, Safety};

/// Safety colours.
const SAFE: u32 = GREEN;
const REVIEW: u32 = AMBER;

impl Shell {
    pub(super) fn render_storage(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.storage;
        let vp = window.viewport_size();
        let width = 720_f32.min((f32::from(vp.width) - 32.).max(0.));
        let list_h = (vp.height - px(250.)).max(px(120.));

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(18.))
            .h(px(46.))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Storage"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(small_button("storage-rescan".into(), if s.scanning { "Scanning…" } else { "Rescan" }, BODY).on_click(cx.listener(
                        |this, _, _, cx| {
                            if !this.storage.scanning {
                                this.storage.message = None;
                                this.scan_storage(cx);
                            }
                            cx.notify();
                        },
                    )))
                    .child(small_button("storage-close".into(), "✕", MUTED).on_click(cx.listener(|this, _, window, cx| this.close_storage(window, cx)))),
            );

        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .px(px(18.))
            .pb(px(14.))
            .min_h_0()
            .child(self.render_disk())
            .child(self.render_storage_filters(cx))
            .child(self.render_storage_list(list_h, cx));

        let footer = self.render_storage_footer(cx);

        let card = div()
            .id("storage")
            .w(px(width))
            .max_h_full()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000020))
            .shadow_lg()
            .text_size(px(12.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(body)
            .child(footer);

        div()
            .id("storage-scrim")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(40.))
            .px_2()
            .pb_2()
            .bg(rgba(0x00000014))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.storage.confirm.take().is_some() {
                        cx.notify();
                    } else {
                        this.close_storage(window, cx);
                    }
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_storage(window, cx)))
            .child(card)
            .into_any_element()
    }

    /// The volume: used, free, and how much of it is ours to give back.
    fn render_disk(&self) -> impl IntoElement {
        let s = &self.storage;
        let mut col = div().flex().flex_col().gap_1p5();
        if let Some((total, free)) = s.disk.filter(|d| d.0 > 0) {
            let used = total.saturating_sub(free);
            let frac = used as f32 / total as f32;
            let free_frac = free as f32 / total as f32;
            let color = if free_frac < 0.1 { DANGER } else if free_frac < 0.2 { AMBER } else { ACCENT };
            col = col
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .child(div().text_color(rgb(INK)).child(format!("{} free", format_bytes(free))))
                        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(format!("{} used of {}", format_bytes(used), format_bytes(total)))),
                )
                .child(
                    div()
                        .h(px(8.))
                        .w_full()
                        .rounded_full()
                        .bg(rgb(HOVER_BG))
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(frac.clamp(0., 1.))).rounded_full().bg(rgb(color))),
                );
        }
        let safe: u64 = s.counted().filter(|i| i.safety == Safety::Safe && i.action.frees_all()).map(|i| i.bytes).sum();
        let review: u64 = s.counted().filter(|i| i.safety == Safety::Review && i.action.frees_all()).map(|i| i.bytes).sum();
        let summary = if s.items.is_empty() && s.scanning {
            "Looking through worktrees, build output and caches…".to_string()
        } else if safe == 0 && review == 0 {
            "Nothing large to clean up.".to_string()
        } else {
            let mut text = format!("{} can be freed safely", format_bytes(safe));
            if review > 0 {
                text.push_str(&format!(", and {} more after a look", format_bytes(review)));
            }
            text.push('.');
            text
        };
        col.child(div().text_size(px(11.5)).text_color(rgb(BODY)).child(summary))
    }

    fn render_storage_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.storage;
        let chip = |id: &'static str, label: String, active: bool| {
            crate::extensions::pill(id.into(), &label, active)
        };
        let mut row = div().flex().flex_wrap().gap_1().child(
            chip("storage-all", format!("All · {}", format_bytes(s.total(None))), s.filter.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.storage.filter = None;
                    cx.notify();
                })),
        );
        for c in Category::ALL {
            let n = s.items.iter().filter(|i| i.category == c).count();
            if n == 0 {
                continue;
            }
            let id: &'static str = match c {
                Category::Worktrees => "storage-worktrees",
                Category::BuildOutput => "storage-build",
                Category::Caches => "storage-caches",
                Category::Git => "storage-git",
            };
            row = row.child(chip(id, format!("{} · {}", c.label(), format_bytes(s.total(Some(c)))), s.filter == Some(c)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.storage.filter = Some(c);
                    cx.notify();
                }),
            ));
        }
        row
    }

    fn render_storage_list(&self, max_h: gpui::Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.storage;
        let shown = s.shown();
        let biggest = shown.first().map(|i| i.bytes).unwrap_or(0).max(1);
        let mut list = div()
            .id("storage-list")
            .flex()
            .flex_col()
            .gap_0p5()
            .min_h_0()
            .max_h(max_h)
            .overflow_y_scroll()
            .track_scroll(&s.scroll);
        if shown.is_empty() {
            let text = if s.scanning { "Measuring…" } else { "Nothing here." };
            list = list.child(div().py_6().text_center().text_color(rgb(MUTED)).child(text));
        }
        for (ix, item) in shown.into_iter().enumerate() {
            list = list.child(self.render_storage_row(ix, item, biggest, cx));
        }
        list
    }

    fn render_storage_row(&self, ix: usize, item: &Item, biggest: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.storage;
        let key = item.key();
        let busy = s.busy.contains(&key);
        let confirming = s.confirm.as_ref() == Some(&key);
        let safety_color = match item.safety {
            Safety::Safe => SAFE,
            Safety::Review => REVIEW,
            Safety::Keep => MUTED,
        };
        let id = |name: &str| ElementId::NamedInteger(format!("storage-{name}").into(), ix as u64);

        let mut info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(div().text_color(rgb(INK)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.title.clone()))
            .child(div().text_size(px(10.5)).text_color(rgb(MUTED)).overflow_hidden().whitespace_nowrap().text_ellipsis().child({
                let mut d = item.detail.clone();
                if let Some(m) = item.modified {
                    d.push_str(&format!(" · changed {}", format_age(m)));
                }
                d
            }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_1p5()
                    .child(div().flex_none().mt(px(4.)).size(px(6.)).rounded_full().bg(rgb(safety_color)))
                    .child(div().text_size(px(11.)).line_height(gpui::relative(1.4)).text_color(rgb(BODY)).child(format!("{}. {}", item.safety.label(), item.reason))),
            );
        // How big, next to the biggest shown.
        if item.bytes > 0 {
            let frac = (item.bytes as f32 / biggest as f32).clamp(0.02, 1.);
            info = info.child(
                div().mt_0p5().h(px(3.)).w_full().rounded_full().bg(rgb(HOVER_BG)).child(
                    div().h_full().w(gpui::relative(frac)).rounded_full().bg(rgba(if item.safety == Safety::Safe { 0x2f9e5a80 } else { 0x8a8a8e66 })),
                ),
            );
        }

        let mut actions = div().flex().flex_none().items_center().gap_1();
        if let Some(path) = item.path.clone().filter(|p| p.exists()) {
            if item.openable {
                let open = path.clone();
                actions = actions.child(small_button(id("open"), "Open", BODY).on_click(cx.listener(move |this, _, window, cx| {
                    let path = open.clone();
                    this.close_storage(window, cx);
                    this.activate_path(path, window, cx);
                })));
            }
            actions = actions.child(small_button(id("reveal"), reveal_label(), BODY).on_click(move |_, _, cx| cx.reveal_path(&path)));
        }
        if busy {
            actions = actions.child(div().px_1p5().text_size(px(11.)).text_color(rgb(MUTED)).child(working_label(&item.action)));
        } else if item.action != Action::None {
            let label = if confirming { confirm_label(item) } else { item.action.label().to_string() };
            let color = if confirming { DANGER } else if item.safety == Safety::Safe { ACCENT } else { BODY };
            let key = key.clone();
            actions = actions.child(
                small_button(id("act"), &label, color)
                    .when(confirming, |b| b.font_weight(FontWeight::MEDIUM))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.storage_action(key.clone(), cx);
                    })),
            );
        }

        div()
            .id(id("row"))
            .flex()
            .items_start()
            .gap_3()
            .px_2()
            .py_2()
            .rounded_md()
            .hover(|d| d.bg(rgb(0xfafafa)))
            .when(busy, |d| d.opacity(0.55))
            .child(info)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1()
                    .flex_none()
                    .child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child(if item.bytes > 0 {
                        format_bytes(item.bytes)
                    } else {
                        "—".into()
                    }))
                    .child(actions),
            )
    }

    fn render_storage_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.storage;
        let status = if let Some((text, bad)) = &s.message {
            (text.clone(), if *bad { DANGER } else { BODY })
        } else if s.scanning {
            let progress = if s.total > 0 { format!("Measuring {} of {}…", s.done.min(s.total), s.total) } else { "Finding repositories and worktrees…".into() };
            (progress, MUTED)
        } else {
            ("Deleted build output and caches come back on the next build or install.".into(), FAINT)
        };
        let batch: u64 = s.safe_batch().iter().map(|i| i.bytes).sum();
        let confirming = s.confirm.as_deref() == Some("free-safe");
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(18.))
            .py_2p5()
            .border_t_1()
            .border_color(rgba(0x0000000d))
            .child(div().min_w_0().text_size(px(11.5)).text_color(rgb(status.1)).child(status.0))
            .when(batch > 0 && !s.scanning, |d| {
                let label = if confirming {
                    format!("Delete {} of build output and caches?", format_bytes(batch))
                } else {
                    format!("Free {} safely", format_bytes(batch))
                };
                d.child(
                    small_button("storage-free-safe".into(), &label, if confirming { DANGER } else { ACCENT })
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .on_click(cx.listener(|this, _, _, cx| this.free_safe_space(cx))),
                )
            })
    }
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") { "Show in Finder" } else { "Show" }
}

fn confirm_label(item: &Item) -> String {
    match &item.action {
        Action::Delete { contents_only: true, .. } => format!("Empty {}? Can't be undone", format_bytes(item.bytes)),
        Action::Delete { .. } => format!("Delete {}?", format_bytes(item.bytes)),
        Action::RemoveWorktree { uncommitted, unique, .. } if *uncommitted > 0 || *unique > 0 => "Remove? Work is backed up".into(),
        Action::RemoveWorktree { .. } => "Remove worktree?".into(),
        Action::Command { program, args } => format!("Run {program} {}?", args.join(" ")),
        Action::GitGc { .. } => "Run git gc?".into(),
        Action::PruneWorktrees { .. } => "Prune?".into(),
        Action::None => String::new(),
    }
}

fn working_label(action: &Action) -> &'static str {
    match action {
        Action::GitGc { .. } => "Compacting…",
        Action::Command { .. } => "Cleaning…",
        Action::RemoveWorktree { .. } => "Removing…",
        Action::PruneWorktrees { .. } => "Pruning…",
        _ => "Deleting…",
    }
}
