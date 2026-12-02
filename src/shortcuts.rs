//! The keyboard shortcuts window: every command, its keys, and a recorder
//! to change them. Changes apply at once and are saved for next time.

use gpui::{div, prelude::*, AnyElement, Context, ElementId, FontWeight, Keystroke};

use crate::{
    keymap::{self, Command},
    panels,
    theme::{px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in},
};

impl Gx {
    pub fn open_shortcuts(&mut self) {
        self.settings = false;
        self.palette = None;
        self.shortcuts = true;
        self.recording = None;
        self.shortcut_note = None;
    }

    /// Install the current shortcuts everywhere: keys and the menu bar.
    fn apply_keymap(&self, cx: &mut Context<Self>) {
        cx.clear_key_bindings();
        cx.bind_keys(keymap::bindings(&keymap::load()));
        cx.set_menus(panels::menus());
    }

    fn set_keys(&mut self, id: &'static str, keys: Option<Vec<String>>, cx: &mut Context<Self>) {
        let mut o = keymap::load();
        match keys {
            Some(k) => o.insert(id.to_string(), k),
            None => o.remove(id),
        };
        keymap::save(&o);
        self.apply_keymap(cx);
    }

    /// Called for every keystroke before bindings see it. Returns true when
    /// it was taken as a new shortcut (or to cancel recording).
    pub fn record_keystroke(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.recording else { return false };
        let Some(c) = keymap::command(id) else { return false };
        let plain = !(ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt || ks.modifiers.shift);
        if plain && ks.key == "escape" {
            self.recording = None;
            self.shortcut_note = None;
        } else if plain && (ks.key == "backspace" || ks.key == "delete") {
            self.recording = None;
            self.shortcut_note = Some(format!("{} has no shortcut now", c.label));
            self.set_keys(id, Some(Vec::new()), cx);
        } else if !keymap::recordable(ks) {
            self.shortcut_note = Some(if cfg!(target_os = "macos") { "Use ⌘, ⌃ or ⌥ with a key (or an F-key), so it doesn't get in the way of typing" } else { "Use Ctrl or Alt with a key (or an F-key), so it doesn't get in the way of typing" }.into());
        } else {
            let keys = ks.unparse();
            let clash = keymap::conflicts(&keymap::load(), c, &keys);
            self.recording = None;
            self.shortcut_note = (!clash.is_empty())
                .then(|| format!("{} is also used by {}", keymap::pretty(&keys), clash.join(", ")));
            self.set_keys(id, Some(vec![keys]), cx);
        }
        cx.notify();
        true
    }

    pub fn render_shortcuts(&self, cx: &mut Context<Self>) -> AnyElement {
        let o = keymap::load();
        let changed = !o.is_empty();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .pb_2()
            .child(div().flex_1().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("Keyboard Shortcuts"))
            .when(changed, |d| {
                d.child(small_button("shortcuts-reset-all", "Reset all").on_click(cx.listener(|this, _, _, cx| {
                    keymap::save(&Default::default());
                    this.recording = None;
                    this.shortcut_note = Some("All shortcuts are back to their defaults".into());
                    this.apply_keymap(cx);
                    cx.notify();
                })))
            })
            .child(small_button("shortcuts-close", "Done").on_click(cx.listener(|this, _, _, cx| {
                this.shortcuts = false;
                this.recording = None;
                cx.notify();
            })));

        let mut list = div().id("shortcuts-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().pr_1();
        let mut group = "";
        for (i, c) in keymap::COMMANDS.iter().enumerate() {
            if c.group != group {
                group = c.group;
                list = list.child(
                    div()
                        .pt(px(if i == 0 { 4. } else { 14. }))
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(MUTED))
                        .child(group),
                );
            }
            list = list.child(self.render_shortcut_row(i, c, &o, cx));
        }

        let note = self.shortcut_note.clone().unwrap_or_else(|| {
            "Click a shortcut to record a new one. ⌫ removes it, Esc cancels. Saved in ~/.gx/keybindings.json.".into()
        });
        let warn = self.shortcut_note.as_ref().is_some_and(|n| n.contains("also used") || n.starts_with("Use "));
        let card = div()
            .id("shortcuts")
            .w(px(560.))
            .h(gpui::px((self.window_size.1 - 120. * self.zoom - 24.).max(260.)))
            .flex()
            .flex_col()
            .p(px(20.))
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000012))
            .shadow_lg()
            .occlude()
            .text_size(px(12.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.shortcuts = false;
                this.recording = None;
                cx.notify();
            }))
            .child(header)
            .child(list)
            .child(
                div()
                    .pt_3()
                    .mt_2()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .text_size(px(11.))
                    .text_color(rgb(if warn { DANGER } else { FAINT }))
                    .child(note),
            );
        self.overlay(fade_in(card, "shortcuts-in".into()).into_any_element(), Some(120.))
    }

    fn render_shortcut_row(&self, i: usize, c: &'static Command, o: &keymap::Overrides, cx: &mut Context<Self>) -> AnyElement {
        let id = c.id;
        let recording = self.recording == Some(id);
        let keys = keymap::keys_for(o, c);
        let customized = o.contains_key(id);
        let clash = keys.iter().any(|k| !keymap::conflicts(o, c, k).is_empty());
        let group = format!("shortcut-{i}");

        let mut chips = div().flex().items_center().gap_1();
        if recording {
            chips = chips.child(chip(true).text_color(rgb(ACCENT)).child("Press keys…"));
        } else if keys.is_empty() {
            chips = chips.child(div().text_size(px(11.5)).text_color(rgb(FAINT)).child("—"));
        } else {
            for k in &keys {
                chips = chips.child(chip(false).when(clash, |d| d.border_color(rgba(0xc0392b55))).child(keymap::pretty(k)));
            }
        }
        let record = div()
            .id(ElementId::NamedInteger("shortcut-record".into(), i as u64))
            .px_1()
            .py_0p5()
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER_BG)))
            .cursor_pointer()
            .child(chips)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.recording = if this.recording == Some(id) { None } else { Some(id) };
                this.shortcut_note = None;
                cx.notify();
            }));
        let reset = div()
            .id(ElementId::NamedInteger("shortcut-reset".into(), i as u64))
            .w(px(22.))
            .h(px(22.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .when(!customized, |d| d.invisible())
            .hover(|s| s.bg(rgb(HOVER_BG)).text_color(rgb(INK)))
            .cursor_pointer()
            .child("↺")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.recording = None;
                this.shortcut_note = None;
                this.set_keys(id, None, cx);
                cx.notify();
            }));
        let scope = match c.scope {
            keymap::Scope::Code => Some("in the editor"),
            _ => None,
        };
        div()
            .id(ElementId::Name(group.into()))
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(32.))
            .px_2()
            .rounded_md()
            .when(recording, |d| d.bg(rgba(0x4a6cf70f)))
            .hover(|s| s.bg(rgb(0xf9f9fa)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .child(div().text_color(rgb(if customized { INK } else { BODY })).child(c.label))
                    .children(scope.map(|s| div().text_size(px(10.5)).text_color(rgb(FAINT)).child(s))),
            )
            .child(record)
            .child(reset)
            .into_any_element()
    }
}

fn chip(active: bool) -> gpui::Div {
    div()
        .px_1p5()
        .py(px(1.))
        .rounded_md()
        .border_1()
        .border_color(if active { rgb(ACCENT) } else { rgba(0x00000014) })
        .bg(rgb(0xf7f7f8))
        .font_family(crate::platform::MONO_FONT)
        .text_size(px(11.))
        .text_color(rgb(BODY))
}

fn small_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2p5()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgba(0x00000014))
        .text_size(px(11.5))
        .text_color(rgb(BODY))
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label)
}
