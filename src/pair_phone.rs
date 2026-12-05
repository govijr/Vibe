//! The "Pair a phone" dialog. Opening it starts Vibe Host, asks whether the
//! host should start when you log in, and shows a QR code the phone app
//! reads to connect. The phone app is built from source, so the dialog also
//! hands the agent the build instructions in `mobile/AGENT_BUILD.md`.
//!
//! A pairing link carries a device credential, so it's shown only until the
//! dialog closes and never saved.

use std::{rc::Rc, time::Duration};

use gpui::{
    canvas, div, fill, point, prelude::*, relative, size, AnyElement, Bounds, ClipboardItem, Context, FontWeight,
};
use serde_json::Value;

use crate::{
    chat::Gx,
    extensions::pill,
    theme::{px, rgb, rgba},
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in},
};

/// What the agent is asked to do; shown in the chat as the short line.
const BUILD_REQUEST: &str = "Build the Vibe phone app from source and install it on my phone.";
const BUILD_PROMPT: &str = include_str!("../mobile/AGENT_BUILD.md");

/// How often the open dialog rereads the host, to pick up the tailnet
/// address and sign-in link once the helper reports them.
const REFRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Dialog {
    pub open: bool,
    /// What the host reported (`host.info`), once it's running.
    status: Option<Value>,
    devices: Vec<String>,
    starts_at_login: bool,
    /// The phone just paired, until the dialog closes.
    pairing: Option<Pairing>,
    /// A paired phone whose Remove was clicked once and waits for a confirm.
    confirm_remove: Option<String>,
    busy: Option<String>,
    /// The last result, and whether it was a failure.
    message: Option<(String, bool)>,
    /// Bumped on open and close, so a refresh loop or an answer from an
    /// earlier opening is dropped.
    run: u64,
}

struct Pairing {
    device: String,
    credential: String,
    /// The address the link was made for, so it's remade when the tailnet
    /// address arrives.
    origin: String,
    link: String,
    qr: Option<Qr>,
}

#[derive(Clone)]
struct Qr {
    width: usize,
    dark: Rc<Vec<bool>>,
}

fn qr(text: &str) -> Option<Qr> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let dark = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Some(Qr { width: code.width(), dark: Rc::new(dark) })
}

/// The address a phone uses: the tailnet's HTTPS address once the helper
/// has joined, otherwise loopback, which only the iOS Simulator can reach.
fn origin(status: &Value) -> String {
    match status["url"].as_str() {
        Some(url) => url.to_owned(),
        None => format!("http://127.0.0.1:{}", status["port"].as_u64().unwrap_or(47821)),
    }
}

/// The host calls, which exist only where Vibe Host runs.
#[cfg(unix)]
mod host {
    pub(super) use crate::host::pairing::{
        devices, helper_built, link, pair_phone, revoke, set_starts_at_login, starts_at_login, status,
    };
}

#[cfg(not(unix))]
mod host {
    use serde_json::Value;
    const UNSUPPORTED: &str = "Vibe Host runs on macOS and Linux.";
    pub fn devices() -> Vec<String> { Vec::new() }
    pub fn helper_built() -> bool { false }
    pub fn link(_: &str, _: &str) -> String { String::new() }
    pub fn pair_phone() -> Result<String, String> { Err(UNSUPPORTED.into()) }
    pub fn revoke(_: &str) -> Result<(), String> { Err(UNSUPPORTED.into()) }
    pub fn set_starts_at_login(_: bool) -> Result<(), String> { Err(UNSUPPORTED.into()) }
    pub fn starts_at_login() -> bool { false }
    pub fn status() -> Result<Value, String> { Err(UNSUPPORTED.into()) }
}

impl Gx {
    pub fn open_pair_phone(&mut self, cx: &mut Context<Self>) {
        self.open_settings();
        self.bench.blur();
        self.browser.editing_address = false;
        self.picker.editing_hex = false;
        let run = self.pair_phone.run + 1;
        self.pair_phone = Dialog {
            open: true,
            devices: host::devices(),
            starts_at_login: host::starts_at_login(),
            busy: Some("Starting Vibe Host…".into()),
            run,
            ..Dialog::default()
        };
        // Reread the host while the dialog stays open.
        cx.spawn(async move |this, cx| {
            loop {
                let status = cx.background_executor().spawn(async { host::status() }).await;
                let open = this
                    .update(cx, |this, cx| {
                        if !this.pair_phone_shown() || this.pair_phone.run != run {
                            return false;
                        }
                        this.took_host_status(status);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
    }

    pub fn pair_phone_shown(&self) -> bool {
        self.settings && self.pair_phone.open
    }

    fn close_pair_phone(&mut self) {
        self.settings = false;
        // Forget the link: it works like a password.
        self.pair_phone = Dialog { run: self.pair_phone.run + 1, ..Dialog::default() };
    }

    fn took_host_status(&mut self, status: Result<Value, String>) {
        let d = &mut self.pair_phone;
        if d.busy.as_deref() == Some("Starting Vibe Host…") {
            d.busy = None;
        }
        match status {
            Ok(status) => {
                if let Some(p) = &mut d.pairing {
                    let origin = origin(&status);
                    if origin != p.origin {
                        p.link = host::link(&origin, &p.credential);
                        p.qr = qr(&p.link);
                        p.origin = origin;
                    }
                }
                d.status = Some(status);
                if matches!(&d.message, Some((_, true))) && d.busy.is_none() {
                    d.message = None;
                }
            }
            Err(error) => {
                d.status = None;
                d.message = Some((format!("Vibe Host didn't start: {error}"), true));
            }
        }
        d.devices = host::devices();
    }

    fn pair_new_phone(&mut self, cx: &mut Context<Self>) {
        let d = &mut self.pair_phone;
        if d.busy.is_some() {
            return;
        }
        d.busy = Some("Pairing…".into());
        d.message = None;
        let run = d.run;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { host::pair_phone() }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.pair_phone_shown() || this.pair_phone.run != run {
                    return;
                }
                let d = &mut this.pair_phone;
                d.busy = None;
                match result {
                    Ok(credential) => {
                        let device = credential.split('.').next().unwrap_or_default().to_owned();
                        let origin = d.status.as_ref().map(origin).unwrap_or_else(|| "http://127.0.0.1:47821".into());
                        let link = host::link(&origin, &credential);
                        d.pairing = Some(Pairing { device, credential, qr: qr(&link), origin, link });
                        d.devices = host::devices();
                    }
                    Err(error) => d.message = Some((error, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_phone(&mut self, device: String) {
        let d = &mut self.pair_phone;
        if d.confirm_remove.as_ref() != Some(&device) {
            d.confirm_remove = Some(device);
            return;
        }
        d.confirm_remove = None;
        match host::revoke(&device) {
            Ok(()) => {
                if d.pairing.as_ref().is_some_and(|p| p.device == device) {
                    d.pairing = None;
                }
                d.message = Some((format!("Removed {device}. It can't reach this computer any more."), false));
            }
            Err(error) => d.message = Some((error, true)),
        }
        d.devices = host::devices();
    }

    fn set_host_login(&mut self, on: bool) {
        let d = &mut self.pair_phone;
        match host::set_starts_at_login(on) {
            Ok(()) => d.message = None,
            Err(error) => d.message = Some((format!("Couldn't change the login item: {error}"), true)),
        }
        d.starts_at_login = host::starts_at_login();
    }

    /// Hand the build instructions to the agent in this conversation.
    fn build_phone_app(&mut self, cx: &mut Context<Self>) {
        let problem = if self.remote_host.is_some() {
            Some("This conversation runs on a remote host. Ask from a local workspace, since the phone connects to this computer.")
        } else if self.conv.session_id.is_none() {
            Some("The agent isn't ready yet. Try again once the conversation has started.")
        } else if self.busy() {
            Some("The agent is busy. Try again when its reply finishes, or copy the instructions.")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.pair_phone.message = Some((problem.into(), true));
            return;
        }
        self.close_pair_phone();
        self.send(BUILD_REQUEST.into(), BUILD_PROMPT.into(), Vec::new(), cx);
    }

    pub fn render_pair_phone(&self, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.pair_phone;
        let width = 520_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let note = |text: String| div().text_size(px(11.)).line_height(relative(1.5)).text_color(rgb(MUTED)).child(text);
        let heading = |text: &'static str| {
            div().mt(px(6.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child(text)
        };
        let close = cx.listener(|this: &mut Gx, _, _, cx| {
            this.close_pair_phone();
            cx.notify();
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(20.))
            .h(px(46.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Pair a phone"))
            .child(self.topbar_icon("pair-phone-close", "icons/close.svg", false, false).on_click(close));

        let mut body = div()
            .id("pair-phone-body")
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .px(px(20.))
            .pb(px(18.))
            .children(d.message.clone().map(|(text, bad)| {
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(HOVER_BG))
                    .line_height(relative(1.45))
                    .text_color(rgb(if bad { DANGER } else { BODY }))
                    .child(text)
            }));

        // Vibe Host: whether it runs, where phones reach it, and login.
        body = body.child(heading("Vibe Host")).child(self.render_host_state());
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().text_color(rgb(BODY)).child("Start Vibe Host when you log in?"))
                .child(pill("pair-login-yes".into(), "Yes", d.starts_at_login).on_click(cx.listener(|this, _, _, cx| {
                    this.set_host_login(true);
                    cx.notify();
                })))
                .child(pill("pair-login-no".into(), "No", !d.starts_at_login).on_click(cx.listener(|this, _, _, cx| {
                    this.set_host_login(false);
                    cx.notify();
                }))),
        );
        body = body.child(note(
            "Yes lets your phone reach this computer while Vibe is closed. With No, the phone can connect only while Vibe is open.".into(),
        ));

        // Pairing.
        body = body.child(heading("Pair"));
        match &d.pairing {
            Some(p) => body = body.child(self.render_pairing(p, cx)),
            None => {
                body = body.child(
                    div().flex().child(
                        pill("pair-new".into(), "Pair a new phone", false)
                            .text_color(rgb(ACCENT))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pair_new_phone(cx);
                                cx.notify();
                            })),
                    ),
                )
            }
        }

        // Paired phones.
        if !d.devices.is_empty() {
            body = body.child(heading("Paired devices"));
            for device in &d.devices {
                let confirming = d.confirm_remove.as_ref() == Some(device);
                let id = device.clone();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .min_h(px(26.))
                        .child(div().text_color(rgb(BODY)).child(device.clone()))
                        .child(
                            pill(gpui::ElementId::Name(format!("pair-remove-{device}").into()), if confirming { "Remove — sure?" } else { "Remove" }, false)
                                .when(confirming, |p| p.text_color(rgb(DANGER)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_phone(id.clone());
                                    cx.notify();
                                })),
                        ),
                );
            }
        }

        // Getting the app.
        body = body
            .child(heading("Get the app"))
            .child(note(
                "The Vibe phone app isn't on the App Store or Play Store: you build it from source on this computer. The agent can do it for you, asking whenever it needs you (picking a phone, signing in Xcode).".into(),
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        pill("pair-build".into(), "Build it with the agent", false)
                            .text_color(rgb(ACCENT))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.build_phone_app(cx);
                                cx.notify();
                            })),
                    )
                    .child(pill("pair-build-copy".into(), "Copy instructions", false).on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(BUILD_PROMPT.into()));
                        this.pair_phone.message = Some(("Copied the build instructions. Paste them to any coding agent.".into(), false));
                        cx.notify();
                    }))),
            );
        body = body.children(d.busy.clone().map(note));

        let card = div()
            .id("pair-phone")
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
                this.close_pair_phone();
                cx.notify();
            }))
            .child(header)
            .child(body);
        self.overlay(fade_in(card, "pair-phone-in".into()).into_any_element(), None)
    }

    fn render_host_state(&self) -> AnyElement {
        let d = &self.pair_phone;
        let line = |dot: u32, text: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .line_height(relative(1.45))
                .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(dot)))
                .child(div().text_color(rgb(BODY)).child(text))
        };
        let Some(status) = &d.status else {
            return line(FAINT, "Not running".into()).into_any_element();
        };
        let mut col = div().flex().flex_col().gap_1();
        let listening = status["listening"] == true;
        let tailscale = status["tailscale"] == true;
        if !listening {
            col = col.child(line(ACCENT, "Running. Phones can connect once one is paired.".into()));
        } else if let Some(url) = status["url"].as_str() {
            col = col.child(line(0x34c759, format!("Reachable on your tailnet at {url}")));
        } else if let Some(login) = status["login"].as_str() {
            let login = login.to_owned();
            col = col
                .child(line(ACCENT, "Sign in to Tailscale so your phone can reach this computer.".into()))
                .child(
                    div().flex().child(
                        pill("pair-tailscale-login".into(), "Sign in to Tailscale", false)
                            .text_color(rgb(ACCENT))
                            .on_click(move |_, _, cx| cx.open_url(&login)),
                    ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child("Then turn on HTTPS certificates in the Tailscale admin console (DNS page)."),
                );
        } else if let Some(error) = status["tailnet_error"].as_str() {
            let text = if error.contains("HTTPS") {
                "Tailscale needs HTTPS certificates: turn them on in the Tailscale admin console (DNS page). Vibe Host retries on its own.".to_owned()
            } else {
                format!("Tailscale stopped: {error}. Vibe Host retries on its own.")
            };
            col = col.child(line(DANGER, text));
        } else if tailscale {
            col = col.child(line(ACCENT, "Joining your tailnet…".into()));
        } else {
            col = col.child(line(
                FAINT,
                format!("Listening on this computer only (port {}).", status["port"].as_u64().unwrap_or(47821)),
            ));
        }
        if listening && !tailscale {
            col = col.child(div().text_size(px(11.)).line_height(relative(1.5)).text_color(rgb(MUTED)).child(
                if host::helper_built() {
                    "Found the Tailscale helper. Starting it…"
                } else {
                    "To reach it from your phone, build the Tailscale helper (the agent's build instructions include it) and install Tailscale on the phone. Vibe Host starts it a few seconds after it's built."
                },
            ));
        }
        col.into_any_element()
    }

    fn render_pairing(&self, p: &Pairing, cx: &mut Context<Self>) -> AnyElement {
        const SIDE: f32 = 196.;
        let code = match p.qr.clone() {
            Some(Qr { width, dark }) => canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let module = bounds.size.width / width as f32;
                    for (i, on) in dark.iter().enumerate() {
                        if *on {
                            let at = point(
                                bounds.origin.x + module * (i % width) as f32,
                                bounds.origin.y + module * (i / width) as f32,
                            );
                            // A hair larger, so neighbours don't show seams.
                            window.paint_quad(fill(Bounds::new(at, size(module + px(0.5), module + px(0.5))), gpui::black()));
                        }
                    }
                },
            )
            .size(px(SIDE))
            .into_any_element(),
            None => div().size(px(SIDE)).child("The link is too long for a QR code.").into_any_element(),
        };
        let link = p.link.clone();
        div()
            .flex()
            .gap_4()
            .items_start()
            // White all round, with the quiet zone scanners need.
            .child(div().flex_none().p(px(14.)).bg(rgb(0xffffff)).border_1().border_color(rgba(0x00000013)).rounded_lg().child(code))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .min_w_0()
                    .line_height(relative(1.5))
                    .child(div().text_color(rgb(INK)).child(format!("Paired as {}", p.device)))
                    .child(div().text_size(px(11.)).text_color(rgb(BODY)).child(
                        "In the Vibe app on your phone, tap Scan QR code and point it at this code. Or copy the link and paste it into the app.",
                    ))
                    .child(div().flex().child(pill("pair-copy".into(), "Copy link", false).text_color(rgb(ACCENT)).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                            this.pair_phone.message = Some(("Copied the pairing link.".into(), false));
                            cx.notify();
                        }),
                    )))
                    .when(p.origin.starts_with("http://"), |d| {
                        d.child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                            "This address works only from the iOS Simulator on this computer. Set up Tailscale above to reach it from your phone; the code updates on its own.",
                        ))
                    })
                    .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                        "The link works like a password for this computer: don't share it. Remove the device below to revoke it.",
                    )),
            )
            .into_any_element()
    }
}
