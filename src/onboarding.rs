//! The first-run welcome: a few short steps to pick an agent and a look,
//! connect Tailscale, and learn the keys that matter. It shows once (until
//! ~/.gx/onboarded exists) and can be run again from the palette or Settings.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{div, prelude::*, svg, AnyElement, Context, ElementId, FontWeight, Keystroke};

use crate::{
    acp::{Agent, Readiness},
    app_state::{load_state, save_state},
    chat::Gx,
    keymap,
    theme::{self, px, rgb, rgba, Appearance},
    ui::{swing_x, ACCENT, BODY, FAINT, HOVER_BG, INK, MUTED},
};

const WELCOME: usize = 0;
const AGENT: usize = 1;
const LOOK: usize = 2;
const REMOTE: usize = 3;
const KEYS: usize = 4;
const DONE: usize = 5;
const STEPS: usize = 6;

const GREEN: u32 = 0x2f9e5a;
const AMBER: u32 = 0xb7791f;

/// The commands worth knowing on day one, in the order they're shown.
const KEY_TOUR: [&str; 8] = [
    "TogglePalette",
    "NewConversation",
    "ToggleSwitcher",
    "ToggleInbox",
    "ToggleTerminal",
    "ToggleBrowser",
    "SplitRight",
    "CycleMode",
];

#[derive(Default)]
pub(crate) struct Onboarding {
    step: usize,
    /// Which way the last step change went, for the slide: +1 forward.
    dir: f32,
    /// Bumped on every step change so the slide replays.
    shown: u64,
    agents: Option<Vec<(Agent, Readiness)>>,
    /// Look the agents over again once the agent registry closes.
    rescan_agents: bool,
    tailnet: Tailnet,
    window: Option<gpui::WindowId>,
}

#[derive(Default)]
enum Tailnet {
    #[default]
    Checking,
    /// Your devices: name and whether each is online.
    Peers(Vec<(String, bool)>),
    /// No Tailscale on this computer.
    Missing,
    /// Installed but not connected, or it didn't answer.
    Offline(String),
}

/// Only one view in the whole app shows the welcome.
static CLAIMED: AtomicBool = AtomicBool::new(false);

/// True once, for the first view to ask, on a computer that hasn't been
/// through setup yet. `GX_ONBOARDING=1` shows it again; tests never see it.
pub(crate) fn claim_first_run() -> bool {
    if cfg!(test) {
        return false;
    }
    let forced = std::env::var_os("GX_ONBOARDING").is_some_and(|v| v != "0");
    if !forced && load_state("onboarded").is_some() {
        return false;
    }
    !CLAIMED.swap(true, Ordering::Relaxed)
}

impl Gx {
    pub(crate) fn start_onboarding(&mut self, window: Option<gpui::WindowId>, cx: &mut Context<Self>) {
        self.settings = false;
        self.shortcuts = false;
        self.palette = None;
        self.onboarding = Some(Onboarding { dir: 1., window, ..Default::default() });
        self.scan_agents(cx);
        self.check_tailnet(cx);
        cx.notify();
    }

    /// Close the welcome for good (until it's asked for again).
    pub(crate) fn finish_onboarding(&mut self) {
        if self.onboarding.take().is_some() {
            save_state("onboarded", "1");
        }
    }

    fn onboarding_go(&mut self, step: usize) {
        let Some(ob) = self.onboarding.as_mut() else { return };
        let step = step.min(STEPS - 1);
        if step == ob.step {
            return;
        }
        ob.dir = if step > ob.step { 1. } else { -1. };
        ob.step = step;
        ob.shown += 1;
    }

    fn scan_agents(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let list = cx
                .background_executor()
                .spawn(async { Agent::all().into_iter().map(|a| { let r = a.readiness(); (a, r) }).collect::<Vec<_>>() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ob) = this.onboarding.as_mut() {
                    ob.agents = Some(list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn check_tailnet(&mut self, cx: &mut Context<Self>) {
        if let Some(ob) = self.onboarding.as_mut() {
            ob.tailnet = Tailnet::Checking;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async {
                    crate::remote::discover().map(|peers| peers.into_iter().map(|p| (p.label, p.online)).collect::<Vec<_>>())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ob) = this.onboarding.as_mut() {
                    ob.tailnet = match result {
                        Ok(peers) => Tailnet::Peers(peers),
                        Err(e) if e.starts_with("Tailscale CLI unavailable") => Tailnet::Missing,
                        Err(e) => Tailnet::Offline(e),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Keys while the welcome is in front in its own window: Return goes on,
    /// arrows step, Escape closes. Everything else is kept from the prompt
    /// behind it. False when something else (a card it opened) is in front.
    pub(crate) fn onboarding_keystroke(&mut self, ks: &Keystroke, window: gpui::WindowId, cx: &mut Context<Self>) -> bool {
        let Some(ob) = self.onboarding.as_ref() else { return false };
        if ob.window != Some(window) || self.settings || self.shortcuts || self.palette.is_some() {
            return false;
        }
        let m = &ks.modifiers;
        if m.platform || m.control {
            // Leave ⌘Q, ⌘W and the like alone.
            return false;
        }
        let step = ob.step;
        match ks.key.as_str() {
            "enter" | "right" if step == DONE => self.finish_onboarding(),
            "enter" | "right" => self.onboarding_go(step + 1),
            "left" => self.onboarding_go(step.saturating_sub(1)),
            "escape" => self.finish_onboarding(),
            _ => {}
        }
        cx.notify();
        true
    }

    /// Before drawing: start the welcome on first run, and look the agents
    /// over again once Browse agents… closes.
    pub(crate) fn prepare_onboarding(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        if self.onboarding.is_none() {
            if self.shown && self.remote_host.is_none() && claim_first_run() {
                self.start_onboarding(Some(window.window_handle().window_id()), cx);
            }
            return;
        }
        if let Some(ob) = self.onboarding.as_mut() {
            if ob.window.is_none() {
                ob.window = Some(window.window_handle().window_id());
            }
            if ob.rescan_agents && !self.settings {
                ob.rescan_agents = false;
                self.scan_agents(cx);
            }
        }
    }

    pub(crate) fn render_onboarding(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ob = self.onboarding.as_ref()?;
        let width = 600_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let pad = if width < 460. { 20. } else { 32. };
        let inner = (width - 2. * pad).max(0.);

        let (title, subtitle, body): (&str, String, AnyElement) = match ob.step {
            WELCOME => (
                "Welcome to Vibe",
                "A home for your coding agents, with a terminal, browser and editor beside them. A minute of setup and you're in.".into(),
                self.onboarding_welcome().into_any_element(),
            ),
            AGENT => (
                "Pick your agent",
                "Vibe drives any agent that speaks ACP. Choose the one new conversations start with; you can switch any time.".into(),
                self.onboarding_agents(ob, cx),
            ),
            LOOK => (
                "Make it yours",
                "Pick a look and a text size. There are more themes, and a custom one, in Settings.".into(),
                self.onboarding_look(inner, cx),
            ),
            REMOTE => (
                "Work from anywhere",
                "With Tailscale, Vibe finds your other machines to run agents on, and your phone can reach this one.".into(),
                self.onboarding_remote(ob, cx),
            ),
            KEYS => (
                "Keys worth knowing",
                "Everything is a keystroke away. These are the ones to start with.".into(),
                self.onboarding_keys(inner, cx),
            ),
            _ => (
                "You're all set",
                format!("Press {} any time to find a command, a file or a conversation.", keymap::hint("TogglePalette")),
                self.onboarding_done().into_any_element(),
            ),
        };

        let step = ob.step;
        let content = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(step != WELCOME && step != DONE, |d| {
                d.child(div().text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(rgb(ACCENT)).child(format!("STEP {} OF {}", step, STEPS - 2)))
            })
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child(title))
            .child(div().text_size(px(12.5)).line_height(gpui::relative(1.5)).text_color(rgb(MUTED)).child(subtitle))
            .child(div().pt(px(16.)).child(body));
        let content = swing_x(content, format!("onboarding-step-{}", ob.shown), 18. * ob.dir);

        let mut dots = div().flex().items_center().gap(px(5.));
        for i in 0..STEPS {
            let active = i == step;
            dots = dots.child(
                div()
                    .id(ElementId::NamedInteger("onboarding-dot".into(), i as u64))
                    .h(px(6.))
                    .w(px(if active { 18. } else { 6. }))
                    .rounded_full()
                    .bg(if active { rgb(ACCENT) } else if i < step { rgba(0x4a6cf766) } else { rgba(0x0000001a) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.onboarding_go(i);
                        cx.notify();
                    })),
            );
        }

        let primary_label = match step {
            WELCOME => "Get started",
            DONE => "Start building",
            _ => "Continue",
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(pad))
            .py(px(14.))
            .border_t_1()
            .border_color(rgba(0x0000000d))
            .child(dots)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(step != DONE, |d| {
                        d.child(link("onboarding-skip", "Skip setup").on_click(cx.listener(|this, _, _, cx| {
                            this.finish_onboarding();
                            cx.notify();
                        })))
                    })
                    .when(step > WELCOME, |d| {
                        d.child(secondary("onboarding-back", "Back").on_click(cx.listener(move |this, _, _, cx| {
                            this.onboarding_go(step.saturating_sub(1));
                            cx.notify();
                        })))
                    })
                    .child(primary("onboarding-next", primary_label).on_click(cx.listener(move |this, _, _, cx| {
                        if step == DONE {
                            this.finish_onboarding();
                        } else {
                            this.onboarding_go(step + 1);
                        }
                        cx.notify();
                    }))),
            );

        let card = div()
            .id("onboarding")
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
            .text_size(px(11.5))
            .child(
                div()
                    .id("onboarding-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(pad))
                    .pt(px(pad))
                    .pb(px(24.))
                    .child(content),
            )
            .child(footer);
        Some(self.overlay(crate::ui::fade_in(card, "onboarding-in".into()).into_any_element(), None))
    }

    fn onboarding_welcome(&self) -> impl IntoElement {
        let feature = |icon: &'static str, title: &'static str, detail: &'static str| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .p(px(12.))
                .rounded_lg()
                .bg(rgba(0x00000005))
                .child(
                    div()
                        .size(px(30.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(rgba(0x4a6cf71a))
                        .child(svg().path(icon).size(px(15.)).text_color(rgb(ACCENT))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(title))
                        .child(div().text_size(px(11.)).line_height(gpui::relative(1.45)).text_color(rgb(MUTED)).child(detail)),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(feature("icons/chat.svg", "Any agent, one place", "Claude, Codex, Gemini and more, each with your tools and the built-in browser."))
            .child(feature("icons/split-right.svg", "Everything beside the chat", "Terminal, files, changes and a real browser, split however you like."))
            .child(feature("icons/globe.svg", "Your machines, your phone", "Run agents on remote hosts over SSH and Tailscale, and check in from your phone."))
    }

    fn onboarding_agents(&self, ob: &Onboarding, cx: &mut Context<Self>) -> AnyElement {
        let Some(agents) = &ob.agents else {
            return div().py(px(20.)).text_color(rgb(MUTED)).child("Looking for agents on this computer…").into_any_element();
        };
        let current = self.conv.agent.id().to_string();
        let mut list = div().flex().flex_col().gap(px(6.));
        let mut hint = None;
        for (i, (agent, ready)) in agents.iter().enumerate() {
            let selected = agent.id() == current;
            let (badge, color) = match ready {
                Readiness::Installed => ("Ready", GREEN),
                Readiness::Npx => ("Fetched on first use", AMBER),
                Readiness::Missing => ("Not installed", MUTED),
            };
            if selected && *ready == Readiness::Missing {
                hint = Some(agent.install_hint().to_string());
            }
            let pick = agent.clone();
            list = list.child(
                div()
                    .id(ElementId::NamedInteger("onboarding-agent".into(), i as u64))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded_lg()
                    .border_1()
                    .border_color(if selected { rgba(0x4a6cf799) } else { rgba(0x00000010) })
                    .when(selected, |d| d.bg(rgba(0x4a6cf70f)))
                    .hover(|d| d.bg(rgba(if selected { 0x4a6cf714 } else { 0x00000006 })))
                    .cursor_pointer()
                    .child(radio(selected))
                    .child(div().flex_1().min_w_0().text_color(rgb(INK)).when(selected, |d| d.font_weight(FontWeight::MEDIUM)).child(agent.label().to_string()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(10.5))
                            .text_color(rgb(color))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
                            .child(badge),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_agent(pick.clone());
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(list)
            .children(hint.map(|h| {
                div()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded_lg()
                    .bg(rgba(0xb7791f14))
                    .text_size(px(11.))
                    .line_height(gpui::relative(1.45))
                    .text_color(rgb(BODY))
                    .child(h)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(link("onboarding-browse-agents", "Browse more agents…").text_color(rgb(ACCENT)).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ob) = this.onboarding.as_mut() {
                            ob.rescan_agents = true;
                        }
                        this.open_agent_registry(cx);
                        cx.notify();
                    })))
                    .child(link("onboarding-rescan-agents", "Check again").on_click(cx.listener(|this, _, _, cx| {
                        this.scan_agents(cx);
                    }))),
            )
            .into_any_element()
    }

    fn onboarding_look(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        const GAP: f32 = 8.;
        let columns = (((width + GAP) / (96. + GAP)).floor() as usize).clamp(2, 5);
        let card_width = ((width - GAP * (columns - 1) as f32) / columns as f32).floor();
        let mut looks = div().flex().flex_wrap().gap(px(GAP));
        let presets = (0..theme::PRESETS.len()).take(columns * 2 - 3).map(Appearance::Preset);
        for appearance in [Appearance::System, Appearance::Light, Appearance::Dark].into_iter().chain(presets) {
            looks = looks.child(self.theme_card(appearance, card_width, cx));
        }
        let size = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(secondary("onboarding-zoom-out", "A−").on_click(cx.listener(|this, _, _, cx| this.set_zoom(theme::step_zoom(false), cx))))
            .child(div().w(px(52.)).text_center().text_color(rgb(BODY)).child(format!("{}%", (self.zoom * 100.).round())))
            .child(secondary("onboarding-zoom-in", "A+").on_click(cx.listener(|this, _, _, cx| this.set_zoom(theme::step_zoom(true), cx))));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(looks)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded_lg()
                    .bg(rgba(0x00000005))
                    .child(div().text_color(rgb(BODY)).child("Text size"))
                    .child(size),
            )
            .into_any_element()
    }

    fn onboarding_remote(&self, ob: &Onboarding, cx: &mut Context<Self>) -> AnyElement {
        let (dot, headline, detail): (u32, String, Option<String>) = match &ob.tailnet {
            Tailnet::Checking => (FAINT, "Looking for Tailscale…".into(), None),
            Tailnet::Peers(peers) => {
                let online = peers.iter().filter(|p| p.1).count();
                (GREEN, "Tailscale is connected".into(), Some(match peers.len() {
                    0 => "No other devices on your tailnet yet.".into(),
                    n => format!("{online} of {n} device{} online.", if n == 1 { "" } else { "s" }),
                }))
            }
            Tailnet::Missing => (MUTED, "Tailscale isn't installed".into(), Some("It's free for personal use. Install it, sign in, then check again.".into())),
            Tailnet::Offline(e) => (AMBER, "Tailscale isn't connected".into(), Some(e.clone())),
        };
        let mut status = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x00000010))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().size(px(8.)).rounded_full().bg(rgb(dot)))
                    .child(div().flex_1().font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(headline))
                    .child(match ob.tailnet {
                        Tailnet::Missing => secondary("onboarding-tailscale-get", "Get Tailscale")
                            .on_click(|_, _, cx| cx.open_url("https://tailscale.com/download"))
                            .into_any_element(),
                        Tailnet::Checking => div().into_any_element(),
                        _ => link("onboarding-tailscale-check", "Check again")
                            .on_click(cx.listener(|this, _, _, cx| this.check_tailnet(cx)))
                            .into_any_element(),
                    }),
            )
            .children(detail.map(|d| div().text_size(px(11.)).line_height(gpui::relative(1.45)).text_color(rgb(MUTED)).child(d)));
        if matches!(ob.tailnet, Tailnet::Missing) {
            status = status.child(link("onboarding-tailscale-recheck", "Check again").on_click(cx.listener(|this, _, _, cx| this.check_tailnet(cx))));
        }
        if let Tailnet::Peers(peers) = &ob.tailnet {
            let mut chips = div().flex().flex_wrap().gap(px(6.));
            for (name, online) in peers.iter().take(8) {
                chips = chips.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(rgb(HOVER_BG))
                        .text_size(px(10.5))
                        .text_color(rgb(if *online { BODY } else { MUTED }))
                        .child(div().size(px(5.)).rounded_full().bg(rgb(if *online { GREEN } else { FAINT })))
                        .child(name.clone()),
                );
            }
            if !peers.is_empty() {
                status = status.child(chips);
            }
        }
        let action = |id: &'static str, icon: &'static str, title: &'static str, detail: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(180.))
                .flex()
                .items_start()
                .gap(px(10.))
                .p(px(12.))
                .rounded_lg()
                .bg(rgba(0x00000005))
                .hover(|d| d.bg(rgba(0x0000000b)))
                .cursor_pointer()
                .child(svg().path(icon).size(px(15.)).mt(px(1.)).text_color(rgb(ACCENT)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(title))
                        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(detail)),
                )
        };
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(action("onboarding-remote-hosts", "icons/terminal.svg", "Add a remote host…", "SSH or a tailnet machine").on_click(cx.listener(|this, _, _, cx| {
                this.open_remote_hosts(cx);
            })))
            .when(cfg!(unix), |d| {
                d.child(action("onboarding-pair-phone", "icons/inbox.svg", "Pair a phone…", "Vibe for iPhone and Android").on_click(cx.listener(|this, _, _, cx| {
                    this.open_pair_phone(cx);
                    cx.notify();
                })))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(status)
            .child(actions)
            .child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child("Optional. Everything works on this computer without it."))
            .into_any_element()
    }

    fn onboarding_keys(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let two = width >= 420.;
        let mut grid = div().flex().flex_wrap().gap(px(6.));
        for id in KEY_TOUR {
            let Some(command) = keymap::command(id) else { continue };
            let keys = keymap::hint(id);
            grid = grid.child(
                div()
                    .when(two, |d| d.w(px(((width - 6.) / 2.).floor())))
                    .when(!two, |d| d.w_full())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded_lg()
                    .bg(rgba(0x00000005))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(BODY)).child(command.label))
                    .child(keycap(if keys.is_empty() { "—".into() } else { keys })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(grid)
            .child(link("onboarding-shortcuts", "Customize shortcuts…").text_color(rgb(ACCENT)).on_click(cx.listener(|this, _, _, cx| {
                this.open_shortcuts();
                cx.notify();
            })))
            .into_any_element()
    }

    fn onboarding_done(&self) -> impl IntoElement {
        let tip = |text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(svg().path("icons/state-done.svg").size(px(14.)).text_color(rgb(GREEN)))
                .child(div().text_color(rgb(BODY)).child(text))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .rounded_lg()
            .bg(rgba(0x00000005))
            .child(tip(format!("{} is ready for your first message.", self.conv.agent.label())))
            .child(tip(format!("Open a project with {}.", keymap::hint("OpenFolder"))))
            .child(tip(format!("Settings live under {}. Run this setup again from there.", keymap::hint("OpenSettings"))))
    }
}

fn radio(on: bool) -> impl IntoElement {
    div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if on { rgb(ACCENT) } else { rgba(0x00000033) })
        .when(on, |d| d.child(div().size(px(6.)).rounded_full().bg(rgb(ACCENT))))
}

fn keycap(keys: String) -> impl IntoElement {
    div()
        .flex_none()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_b_2()
        .border_color(rgba(0x0000001a))
        .bg(rgb(0xffffff))
        .text_size(px(11.))
        .text_color(rgb(INK))
        .child(keys)
}

fn primary(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(14.))
        .py(px(6.))
        .rounded_md()
        .bg(gpui::rgb(ACCENT))
        .hover(|s| s.opacity(0.9))
        .text_color(gpui::rgb(0xffffff))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label)
}

fn secondary(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(5.))
        .rounded_md()
        .border_1()
        .border_color(rgba(0x00000014))
        .text_color(rgb(BODY))
        .hover(|s| s.bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label)
}

fn link(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .text_color(rgb(MUTED))
        .hover(|s| s.text_color(rgb(INK)))
        .cursor_pointer()
        .child(label)
}
