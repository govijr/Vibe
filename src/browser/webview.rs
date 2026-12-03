//! Building wry web views, hearing their messages, and native input.

use super::*;

/// gpui's bounds (window points, top left) as wry's.
pub(crate) fn rect_of(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        position: dpi::LogicalPosition::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)).into(),
        size: dpi::LogicalSize::new(f64::from(bounds.size.width).max(1.), f64::from(bounds.size.height).max(1.)).into(),
    }
}

pub(super) const TABS_FULL: &str = "This page tried to open another tab, but too many are open. Close some, then try again.";

/// A tab's web view, and what keeps its loads reported.
pub(super) struct View {
    pub(super) web: WebView,
    #[cfg(target_os = "macos")]
    pub(super) loads: crate::native_input::LoadReports,
}

/// A web view for the browser panel, reporting into `events`.
#[cfg(not(windows))]
pub(super) fn build_view(window: &Window, events: &Events, count: &Rc<()>, start: &str) -> Result<View, String> {
    let view = attach(view_builder(events, count), window, events)?;
    // The page loads once everything that listens to it is in place.
    view.web.load_url(start).map_err(|e| e.to_string())?;
    Ok(view)
}

/// How every tab's web view is set up, popups included.
pub(super) fn view_builder(events: &Events, count: &Rc<()>) -> WebViewBuilder<'static> {
    configure_view(WebViewBuilder::new(), events, count)
}

pub(super) fn configure_view<'a>(builder: WebViewBuilder<'a>, events: &Events, count: &Rc<()>) -> WebViewBuilder<'a> {
    let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
    // Views mustn't count themselves as tabs.
    let count = Rc::downgrade(count);
    builder
        .with_bounds(Rect { position: dpi::LogicalPosition::new(0, 0).into(), size: dpi::LogicalSize::new(1, 1).into() })
        .with_accept_first_mouse(true)
        .with_focused(false)
        .with_devtools(true)
        .with_back_forward_navigation_gestures(true)
        .with_initialization_script(PAGE_HOOKS)
        .with_on_page_load_handler(move |event, url| {
            e1.push(match event {
                PageLoadEvent::Started => Event::Loading(url),
                PageLoadEvent::Finished => Event::Loaded(url),
            });
        })
        .with_document_title_changed_handler(move |title| e2.push(Event::Title(title)))
        // What opens a new window opens a new tab of the panel.
        .with_new_window_req_handler(move |url, features| {
            let Some(count) = count.upgrade() else { return NewWindowResponse::Deny };
            // The browser and this handler each hold one too.
            if Rc::strong_count(&count) - 2 >= MAX_TABS {
                e3.push(Event::TabsFull);
                return NewWindowResponse::Deny;
            }
            new_window(url, features, &e3, &count)
        })
        // Downloads go to the Downloads folder, as in any browser.
        .with_download_started_handler(|url, path| {
            let Some(dir) = dirs::download_dir() else { return false };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .or_else(|| url.rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string))
                .unwrap_or_else(|| "download".into());
            *path = dir.join(name);
            true
        })
        // wry allows these unless told otherwise, and gx has no way to ask yet.
        .with_permission_handler(|kind| match kind {
            PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::DisplayCapture => PermissionResponse::Deny,
            _ => PermissionResponse::Default,
        })
}

/// Build the view inside `parent`, with all that listens to its page.
#[cfg(target_os = "macos")]
pub(super) fn attach(builder: WebViewBuilder<'_>, parent: &impl HasWindowHandle, events: &Events) -> Result<View, String> {
    use crate::native_input::{self, Load};
    use wry::WebViewBuilderExtDarwin;
    let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
    let web = builder
        .with_on_web_content_process_terminate_handler(move || e1.push(Event::Crashed))
        .build_as_child(parent)
        .map_err(|e| e.to_string())?;
    let view = native_input::view_of(&web);
    native_input::enable_dialogs(&view);
    native_input::block_unasked_windows(&view);
    native_input::listen(&view, move |text| hear(&e2, &text));
    let loads = native_input::report_loads(&view, move |load| {
        e3.push(match load {
            Load::Started => Event::Starting,
            Load::Failed(f) => Event::Failed { url: f.url, message: f.message, before_page: f.before_page, cancelled: f.cancelled },
            Load::Closed => Event::Closed,
        });
    });
    Ok(View { web, loads })
}

#[cfg(not(target_os = "macos"))]
pub(super) fn attach(builder: WebViewBuilder<'_>, parent: &impl HasWindowHandle, events: &Events) -> Result<View, String> {
    let events = events.clone();
    let web = builder.with_ipc_handler(move |req| hear(&events, req.body())).build_as_child(parent).map_err(|e| e.to_string())?;
    Ok(View { web })
}

/// A page in the tab `opener` opened a window at `url`. On macOS its view is
/// made right here and WebKit loads it, so the two pages stay linked:
/// sign-in windows report back through `window.opener`.
pub(super) fn new_window(url: String, features: NewWindowFeatures, opener: &Events, count: &Rc<()>) -> NewWindowResponse {
    let mut tab = Tab { opener: Some(Rc::downgrade(opener)), _counted: Some(count.clone()), ..Tab::default() };
    #[cfg(target_os = "macos")]
    match linked_view(features, &tab.events, count) {
        Ok(view) => {
            let webview = crate::native_input::view_of(&view.web);
            tab.set_view(view, count);
            // Until its page shows, the opener can write what it likes here,
            // so it mustn't have that page's address yet.
            tab.loading = !matches!(url.as_str(), "" | "about:blank");
            tab.url = "about:blank".into();
            opener.push(Event::NewWindow(Box::new(tab)));
            return NewWindowResponse::Create { webview };
        }
        Err(e) => push_log(&mut tab, "warning", "Vibe", format!("Opened without a link to the page that opened it: {e}")),
    }
    #[cfg(not(target_os = "macos"))]
    let _ = features;
    (tab.start, tab.url, tab.loading) = (Some(url.clone()), url, true);
    opener.push(Event::NewWindow(Box::new(tab)));
    NewWindowResponse::Deny
}

/// The view for a window a page opened: hidden until its tab shows, but as
/// big as its opener, as pages lay themselves out from the start.
#[cfg(target_os = "macos")]
pub(super) fn linked_view(features: NewWindowFeatures, events: &Events, count: &Rc<()>) -> Result<View, String> {
    use wry::WebViewBuilderExtMacos;
    let (opener, config) = (features.opener.webview, features.opener.target_configuration);
    let parent = crate::native_input::ParentView::of(&opener).ok_or("the page isn't in a window")?;
    crate::native_input::own_messages(&config);
    let builder = view_builder(events, count).with_webview_configuration(config).with_visible(false);
    let view = attach(builder, &parent, events)?;
    crate::native_input::view_of(&view.web).setFrame(opener.frame());
    Ok(view)
}

/// The most text one message from a page may carry.
pub(super) const MAX_MESSAGE: usize = 1024 * 1024;

/// Take a message from the page's hooks: one report, or a list of them. The
/// page could have sent it itself, so nothing here is trusted: it can only
/// add to the page's own log, or hint that focus or the address changed.
pub(super) fn hear(events: &Queue, body: &str) {
    if body.len() > MAX_MESSAGE {
        return;
    }
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(list)) => list.into_iter().take(LOG_KEEP).for_each(|m| hear_one(events, m)),
        Ok(m) => hear_one(events, m),
        Err(_) => {}
    }
}

pub(super) fn hear_one(events: &Queue, mut m: Value) {
    let text = |k: &str| cut(m[k].as_str().unwrap_or_default(), 2000);
    events.push(match m["k"].as_str().unwrap_or_default() {
        "focus" => Event::Focused,
        "url" => Event::Moved,
        "log" => Event::Log {
            level: match m["level"].as_str().unwrap_or_default() {
                "error" => "error",
                "warning" => "warning",
                "info" => "info",
                "debug" => "debug",
                _ => "log",
            },
            source: cut(&text("source"), 40),
            text: text("text"),
        },
        "net" => {
            // Only what `record_request` reads, at lengths worth keeping.
            let Some(fields) = m.as_object_mut() else { return };
            fields.retain(|k, v| {
                if let Value::String(s) = v { *s = cut(s, 2000); }
                !v.is_array() && !v.is_object()
                    && matches!(k.as_str(), "ph" | "id" | "method" | "url" | "type" | "status" | "mime" | "ms" | "bytes" | "error")
            });
            Event::Net(m)
        }
        _ => return,
    });
}

/// The alert, confirm or prompt a page is showing, as (kind, message).
pub(super) fn page_dialog() -> Option<(String, String)> {
    #[cfg(target_os = "macos")]
    return crate::native_input::DIALOG.lock().unwrap().clone();
    #[cfg(not(target_os = "macos"))]
    None
}

/// A picture from WebKit as an image reply: JPEG, at most `width` pixels wide.
#[cfg(target_os = "macos")]
pub(super) fn jpeg_reply(picture: &crate::native_input::Picture, width: usize, caption: &str) -> Result<String, String> {
    use base64::Engine;
    let (w, h, rgb) = picture.rgb(width).ok_or("Couldn't read the screenshot")?;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("Couldn't encode the screenshot: {e}"))?;
    Ok(browser_mcp::image_reply("image/jpeg", &base64::engine::general_purpose::STANDARD.encode(jpeg), caption))
}

#[cfg(target_os = "macos")]
pub(super) fn native_click(w: &WebView, x: f64, y: f64) -> Result<(), String> {
    crate::native_input::click(&crate::native_input::view_of(w), x, y)
}

#[cfg(target_os = "macos")]
pub(super) fn native_type(w: &WebView, text: &str) -> Result<(), String> {
    crate::native_input::type_text(&crate::native_input::view_of(w), text)
}

#[cfg(target_os = "macos")]
pub(super) fn suspend_switches(w: &WebView) -> TextSwitches {
    crate::native_input::suspend_substitutions(&crate::native_input::view_of(w))
}

#[cfg(target_os = "macos")]
pub(super) fn restore_switches(w: &WebView, saved: TextSwitches) {
    crate::native_input::restore_substitutions(&crate::native_input::view_of(w), saved)
}

#[cfg(target_os = "macos")]
pub(super) fn native_press(w: &WebView, key: &str) -> Result<(), String> {
    crate::native_input::press(&crate::native_input::view_of(w), key)
}

// Elsewhere there's no real input yet: clicks and typing fall back to
// script events, and browser_press says it can't.
#[cfg(not(target_os = "macos"))]
pub(super) fn native_click(_: &WebView, _: f64, _: f64) -> Result<(), String> {
    Err("Real input isn't available here".into())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn native_type(_: &WebView, _: &str) -> Result<(), String> {
    Err("Real input isn't available here".into())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn suspend_switches(_: &WebView) -> TextSwitches {
    TextSwitches
}

#[cfg(not(target_os = "macos"))]
pub(super) fn restore_switches(_: &WebView, _: TextSwitches) {}

#[cfg(not(target_os = "macos"))]
pub(super) fn native_press(_: &WebView, _: &str) -> Result<(), String> {
    Err("Pressing keys isn't available here".into())
}

/// "example.com" → https, "localhost:3000" → http, anything with spaces or
/// no dot → a web search.
pub fn normalize(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return String::new();
    }
    if s.contains("://") || s.starts_with("about:") || s.starts_with("data:") {
        return s.to_string();
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or(s);
    let local = host.starts_with("localhost") || host.starts_with("127.0.0.1") || host.starts_with("0.0.0.0") || host.ends_with(".local");
    if local {
        return format!("http://{s}");
    }
    if !s.contains(' ') && host.contains('.') && !host.ends_with('.') {
        return format!("https://{s}");
    }
    search_url(s)
}

/// A web search for `q`.
pub(super) fn search_url(q: &str) -> String {
    let q: String = q
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://duckduckgo.com/?q={q}")
}

/// Share of the window the panel takes, in unscaled points.
pub fn panel_width(window_w: f32) -> f32 {
    (window_w * 0.48).clamp(380., 820.)
}
