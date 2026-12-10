//! The "Import cookies" dialog: pick a browser, pick sites, import. See
//! `cookies` for how they're read and what keeps that private.
//!
//! No site is picked to begin with, since the agent can use whatever you
//! bring in. Closing the dialog before the cookies are in (while macOS asks
//! about the Keychain, say) cancels the import.

use std::collections::BTreeSet;

use gpui::{div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight};

use crate::{
    cookies::{self, Profile, Site},
    editor::{Editor, PromptElement},
    extensions::pill,
    theme::{px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in},
};

/// The most sites listed at once; the filter finds the rest.
const LISTED: usize = 100;

#[derive(Default)]
pub struct Dialog {
    pub open: bool,
    profiles: Vec<Profile>,
    /// The browser being imported from, once picked.
    profile: Option<Profile>,
    sites: Vec<Site>,
    picked: BTreeSet<String>,
    pub filter: Editor,
    /// What's under way, shown in place of the buttons.
    busy: Option<String>,
    /// The last result, and whether it was a failure.
    message: Option<(String, bool)>,
    /// Remove was clicked once and waits for a confirm.
    confirm_clear: bool,
    /// Counts what's been started, so an answer that comes after you've
    /// moved on or closed the dialog is dropped.
    run: u64,
}

impl Dialog {
    fn matches(&self) -> impl Iterator<Item = &Site> {
        let filter = self.filter.text.trim().to_lowercase();
        self.sites.iter().filter(move |s| s.name.contains(&filter))
    }
}

fn count(n: usize, thing: &str) -> String {
    format!("{n} {thing}{}", if n == 1 { "" } else { "s" })
}

impl Gx {
    pub fn open_cookie_import(&mut self) {
        self.open_settings();
        self.bench.blur();
        self.browser.editing_address = false;
        self.picker.editing_hex = false;
        let run = self.cookie_import.run + 1;
        self.cookie_import = Dialog { open: true, profiles: cookies::profiles(), run, ..Dialog::default() };
        self.touch_caret();
    }

    /// While the dialog shows, typing goes to its filter.
    pub fn cookie_import_shown(&self) -> bool {
        self.settings && self.cookie_import.open
    }

    /// Start something whose answer should be dropped if you've moved on.
    fn start_cookie_step(&mut self, doing: String) -> u64 {
        let d = &mut self.cookie_import;
        d.busy = Some(doing);
        d.message = None;
        d.confirm_clear = false;
        d.run += 1;
        d.run
    }

    fn on_cookie_step(&self, run: u64) -> bool {
        self.cookie_import_shown() && self.cookie_import.run == run
    }

    fn pick_cookie_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        let run = self.start_cookie_step("Looking for sites…".into());
        cx.spawn(async move |this, cx| {
            let reading = profile.clone();
            let result = cx.background_executor().spawn(async move { cookies::sites(&reading) }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.on_cookie_step(run) {
                    return;
                }
                let d = &mut this.cookie_import;
                d.busy = None;
                match result {
                    Ok(sites) if sites.is_empty() => d.message = Some((format!("{} has no cookies to import.", profile.browser), false)),
                    Ok(sites) => {
                        d.sites = sites;
                        d.picked.clear();
                        d.filter.set_text("");
                        d.profile = Some(profile);
                    }
                    Err(e) => d.message = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_cookies(&mut self, cx: &mut Context<Self>) {
        let d = &self.cookie_import;
        let sites: Vec<Site> = d.sites.iter().filter(|s| d.picked.contains(&s.name)).cloned().collect();
        let (Some(profile), false, None) = (d.profile.clone(), sites.is_empty(), &d.busy) else { return };
        let run = self.start_cookie_step("Importing… macOS may ask you to allow it".into());
        cx.spawn(async move |this, cx| {
            let names: BTreeSet<String> = sites.iter().map(|s| s.name.clone()).collect();
            let result = cx.background_executor().spawn(async move { cookies::read(&profile, &sites) }).await;
            let (tx, stored) = async_channel::bounded(1);
            let Ok(Some(skipped)) = this.update(cx, |this, cx| {
                if !this.on_cookie_step(run) {
                    return None;
                }
                cx.notify();
                match result {
                    Ok(found) => {
                        // You decide when the agent may use these.
                        this.set_agent_browser_paused(true);
                        cookies::store(&found.cookies, move |n| { let _ = tx.try_send(n); });
                        Some(found.skipped)
                    }
                    Err(e) => {
                        this.cookie_import.busy = None;
                        this.cookie_import.message = Some((e, true));
                        None
                    }
                }
            }) else { return };
            let Ok(n) = stored.recv().await else { return };
            let _ = this.update(cx, |this, cx| {
                let mut text = format!("Imported {} from {}.", count(n, "cookie"), count(names.len(), "site"));
                if skipped > 0 {
                    text.push_str(&format!(" {} couldn't be unlocked.", count(skipped, "cookie")));
                }
                this.browser.notice = Some(format!("{text} Choose Resume agent to let the agent use the browser again."));
                if this.cookie_import.run == run {
                    this.cookie_import.busy = None;
                    this.cookie_import.picked.clear();
                    this.cookie_import.message = Some((format!("{text} The agent in this conversation is paused until you choose Resume agent."), false));
                }
                // Show the page signed in, if it's one of these.
                let host = url::Url::parse(&this.browser.tab.url).ok().and_then(|u| u.host_str().map(cookies::site_of));
                if host.is_some_and(|h| names.contains(&h)) {
                    this.browser.reload();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_browser_data(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.cookie_import.confirm_clear, true) {
            return;
        }
        let run = self.start_cookie_step("Removing…".into());
        let (tx, cleared) = async_channel::bounded(1);
        cookies::clear(move || { let _ = tx.try_send(()); });
        cx.spawn(async move |this, cx| {
            let done = cleared.recv().await.is_ok();
            let _ = this.update(cx, |this, cx| {
                if this.cookie_import.run == run {
                    this.cookie_import.busy = None;
                    this.cookie_import.message = Some(if done {
                        ("Removed. Reload any open pages to see it.".into(), false)
                    } else {
                        ("Couldn't remove the browser's data.".into(), true)
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn render_cookie_import(&self, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.cookie_import;
        let width = 520_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let note = |text: String| div().text_size(px(11.)).line_height(relative(1.5)).text_color(rgb(MUTED)).child(text);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(20.))
            .h(px(46.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(match &d.profile {
                Some(p) => format!("Import cookies from {} ({})", p.browser, p.name),
                None => "Import cookies".into(),
            }))
            .child(self.topbar_icon("cookies-close", "icons/close.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                this.settings = false;
                this.cookie_import.open = false;
                cx.notify();
            })));
        let content = if d.profile.is_some() { self.render_cookie_sites(width, cx) } else { self.render_cookie_browsers(cx) };
        let card = div()
            .id("cookie-import")
            .w(px(width))
            .max_h(gpui::px((self.window_size.1 - 48.).max(0.)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000013))
            .shadow_lg()
            .occlude()
            .text_size(px(12.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings = false;
                this.cookie_import.open = false;
                cx.notify();
            }))
            .child(header)
            .child(
                div()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px(px(20.))
                    .pb(px(18.))
                    .children(d.message.clone().map(|(text, bad)| {
                        div().flex_none().px_3().py_2().rounded_md().bg(rgb(HOVER_BG)).line_height(relative(1.45)).text_color(rgb(if bad { DANGER } else { BODY })).child(text)
                    }))
                    .child(content)
                    .children(d.busy.clone().map(note)),
            );
        self.overlay(fade_in(card, "cookie-import-in".into()).into_any_element(), None)
    }

    fn render_cookie_browsers(&self, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.cookie_import;
        let note = |text: &'static str| div().text_size(px(11.)).line_height(relative(1.5)).text_color(rgb(MUTED)).child(text);
        let mut list = div().id("cookie-browsers").flex().flex_col().min_h_0().overflow_y_scroll();
        if d.profiles.is_empty() {
            list = list.child(div().py_2().text_color(rgb(MUTED)).child("Vibe didn't find a browser it can import from."));
        }
        for (i, profile) in d.profiles.iter().enumerate() {
            let pick = profile.clone();
            list = list.child(
                div()
                    .id(ElementId::NamedInteger("cookie-browser".into(), i as u64))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(34.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(div().text_color(rgb(INK)).child(profile.browser))
                    .child(div().text_color(rgb(MUTED)).child(profile.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.cookie_import.busy.is_none() {
                            this.pick_cookie_profile(pick.clone(), cx);
                            cx.notify();
                        }
                    })),
            );
        }
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(note("Use sites you're already signed in to. Pick a browser, then the sites to bring into Vibe. Vibe reads only site names until you import."))
            .child(list)
            .child(note("Works with Chrome, Arc, Brave, Edge, Vivaldi, Chromium and Firefox. Safari's cookies are protected by macOS, so Vibe doesn't read them."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(note(if d.confirm_clear {
                        "This signs you out of every site in Vibe's browser, not in your other browsers. It can't be undone."
                    } else {
                        "Changed your mind about sites in Vibe?"
                    })
                    // Wraps, so it never pushes the button out of the dialog.
                    .flex_1()
                    .min_w_0()
                    .when(d.confirm_clear, |n| n.text_color(rgb(BODY))))
                    .children(d.busy.is_none().then(|| {
                        pill("cookie-clear".into(), if d.confirm_clear { "Remove everything" } else { "Remove all browser data…" }, d.confirm_clear)
                            .text_color(rgb(DANGER))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_browser_data(cx);
                                cx.notify();
                            }))
                    })),
            )
            .into_any_element()
    }

    fn render_cookie_sites(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.cookie_import;
        let filter = PromptElement {
            view: cx.entity(),
            placeholder: format!("Filter {}", count(d.sites.len(), "site")).into(),
            width: px((width - 64.).max(60.)),
            fit_height: None,
            reveal_scroll: None,
            track_caret: false,
            caret_on: self.caret_on,
            caret: rgb(ACCENT).into(),
            selection: rgba(0x4a6cf733).into(),
            placeholder_color: rgb(0xc4c4c9).into(),
            chips: Vec::new(),
            pick: |g: &Gx| &g.cookie_import.filter,
            pick_mut: |g: &mut Gx| &mut g.cookie_import.filter,
            takes_input: true,
        };
        let mut list = div().id("cookie-sites").flex().flex_col().min_h_0().h(px(300.)).overflow_y_scroll();
        let total = d.matches().count();
        for (i, site) in d.matches().take(LISTED).enumerate() {
            let picked = d.picked.contains(&site.name);
            let name = site.name.clone();
            list = list.child(
                div()
                    .id(ElementId::NamedInteger("cookie-site".into(), i as u64))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(30.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER_BG)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(if picked { ACCENT } else { FAINT }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(picked, |b| b.child(div().size(px(8.)).rounded_sm().bg(rgb(ACCENT)))),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(INK)).child(site.name.clone()))
                    .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child(count(site.cookies as usize, "cookie")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let d = &mut this.cookie_import;
                        if d.busy.is_none() && !d.picked.remove(&name) {
                            d.picked.insert(name.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        if total == 0 {
            list = list.child(div().p_2().text_color(rgb(MUTED)).child("No sites match"));
        } else if total > LISTED {
            list = list.child(div().flex_none().p_2().text_color(rgb(MUTED)).child(format!("{} more. Type to narrow the list.", total - LISTED)));
        }
        let mut warning = "Agents in every Vibe workspace share these sign-ins and can act as you on these sites, unless browser access is off or paused there. Import only what you need.".to_string();
        if let Some(item) = d.profile.as_ref().and_then(Profile::keychain_item) {
            warning.push_str(&format!(" macOS will ask to let Vibe use \"{item}\". Choose Allow, not Always Allow, so it asks every time."));
        }
        let ready = d.busy.is_none() && !d.picked.is_empty();
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .h(px(32.))
                    .px_2p5()
                    .flex()
                    .items_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0xcfcfd4))
                    .overflow_hidden()
                    .line_height(relative(1.4))
                    .text_color(rgb(INK))
                    .child(filter),
            )
            .child(list)
            .child(div().flex_none().text_size(px(11.)).line_height(relative(1.5)).text_color(rgb(BODY)).child(warning))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(pill("cookie-back".into(), "Back", false).on_click(cx.listener(|this, _, _, cx| {
                        let d = &mut this.cookie_import;
                        if d.busy.is_none() {
                            d.profile = None;
                            d.message = None;
                        }
                        cx.notify();
                    })))
                    .child(
                        div()
                            .id("cookie-go")
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(rgb(if ready { ACCENT } else { HOVER_BG }))
                            .text_color(rgb(if ready { 0xffffff } else { FAINT }))
                            .when(ready, |b| b.cursor_pointer())
                            .child(if d.picked.is_empty() { "Pick sites to import".into() } else { format!("Import {}", count(d.picked.len(), "site")) })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_cookies(cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_well() {
        assert_eq!((count(1, "site"), count(2, "cookie")), ("1 site".into(), "2 cookies".into()));
    }
}
