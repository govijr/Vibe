//! Real mouse and keyboard input for the browser panel's web view.
//!
//! Events made in script are marked untrusted, and many sites ignore them.
//! These are AppKit events handed straight to the WKWebView, the same way a
//! real click or key press reaches it, so the page sees `isTrusted` events.
//! The view doesn't need keyboard focus for this, so the user's typing in
//! gx is left alone.
//!
//! Also here: the editing commands gx's shortcuts send the page, snapshots
//! for browser_screenshot, the page's light or dark look, the sheets that
//! show a page's alert(), confirm() and prompt(), reports of failed loads,
//! closed windows and what the page's own frame posts, and what links a
//! window a page opens to that page.

use objc2::{msg_send, rc::Retained, runtime::AnyObject, sel, MainThreadOnly};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSProcessInfo, NSString};
use objc2_web_kit::{WKScriptMessageHandler, WKUserContentController, WKWebView, WKWebViewConfiguration};
use wry::raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};

/// A key the agent can press: AppKit's key code and the characters it types.
struct Key {
    code: u16,
    chars: String,
    /// What the key types without Shift: "1" for "!".
    plain: String,
    flags: NSEventModifierFlags,
}

/// Click at a point in the page's top-level viewport, in CSS pixels.
pub fn click(view: &WKWebView, x: f64, y: f64) -> Result<(), String> {
    let window_number = window_number(view)?;
    let at = to_window(view, x, y);
    let now = uptime();
    let mouse = |kind: NSEventType, clicks: isize, pressure: f32| {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            at,
            NSEventModifierFlags::empty(),
            now,
            window_number,
            None,
            0,
            clicks,
            pressure,
        )
        .ok_or_else(|| "couldn't make a mouse event".to_string())
    };
    let (moved, down, up) = (
        mouse(NSEventType::MouseMoved, 0, 0.)?,
        mouse(NSEventType::LeftMouseDown, 1, 1.)?,
        mouse(NSEventType::LeftMouseUp, 1, 0.)?,
    );
    unsafe {
        let _: () = msg_send![view, mouseMoved: &*moved];
        let _: () = msg_send![view, mouseDown: &*down];
        let _: () = msg_send![view, mouseUp: &*up];
    }
    Ok(())
}

/// Type text into whatever has focus in the page. Call `suspend_substitutions`
/// first, and restore them once the text has been checked.
pub fn type_text(view: &WKWebView, text: &str) -> Result<(), String> {
    let window_number = window_number(view)?;
    for c in text.chars() {
        // A character with no key on a US keyboard (accents, emoji, CJK)
        // still goes as a key press carrying it, so it keeps its place.
        let key = char_key(c).unwrap_or_else(|| Key { code: 10, chars: c.to_string(), plain: c.to_string(), flags: NSEventModifierFlags::empty() });
        send_key(view, window_number, &key)?;
    }
    Ok(())
}

/// WKWebView's automatic text substitutions that were on, now switched off.
/// macOS would turn ' into ’ and -- into —, and fix "typos", but the agent
/// means exactly what it typed. WebKit applies them a moment after the key
/// presses, so they stay off until the typed text has been checked.
#[derive(Default)]
pub struct Substitutions {
    quotes: bool,
    dashes: bool,
    replacement: bool,
    correction: bool,
}

pub fn suspend_substitutions(view: &WKWebView) -> Substitutions {
    let mut s = Substitutions::default();
    // Each pair only where this WebKit has it.
    macro_rules! off {
        ($field:ident, $get:ident, $set:ident) => {
            if view.respondsToSelector(sel!($get)) && view.respondsToSelector(sel!($set:)) {
                let on: bool = unsafe { msg_send![view, $get] };
                if on {
                    s.$field = true;
                    let _: () = unsafe { msg_send![view, $set: false] };
                }
            }
        };
    }
    off!(quotes, isAutomaticQuoteSubstitutionEnabled, setAutomaticQuoteSubstitutionEnabled);
    off!(dashes, isAutomaticDashSubstitutionEnabled, setAutomaticDashSubstitutionEnabled);
    off!(replacement, isAutomaticTextReplacementEnabled, setAutomaticTextReplacementEnabled);
    off!(correction, isAutomaticSpellingCorrectionEnabled, setAutomaticSpellingCorrectionEnabled);
    s
}

pub fn restore_substitutions(view: &WKWebView, s: Substitutions) {
    macro_rules! on {
        ($field:ident, $set:ident) => {
            if s.$field {
                let _: () = unsafe { msg_send![view, $set: true] };
            }
        };
    }
    on!(quotes, setAutomaticQuoteSubstitutionEnabled);
    on!(dashes, setAutomaticDashSubstitutionEnabled);
    on!(replacement, setAutomaticTextReplacementEnabled);
    on!(correction, setAutomaticSpellingCorrectionEnabled);
}

/// Press a key such as "Enter", "Escape", "ArrowDown", "Shift+Tab" or "Meta+a".
pub fn press(view: &WKWebView, combo: &str) -> Result<(), String> {
    let window_number = window_number(view)?;
    let key = parse_combo(combo)?;
    send_key(view, window_number, &key)
}

fn send_key(view: &WKWebView, window_number: isize, key: &Key) -> Result<(), String> {
    let now = uptime();
    let chars = NSString::from_str(&key.chars);
    let plain = NSString::from_str(&key.plain);
    let event = |kind: NSEventType| {
        NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::new(0., 0.),
            key.flags,
            now,
            window_number,
            None,
            &chars,
            &plain,
            false,
            key.code,
        )
        .ok_or_else(|| "couldn't make a key event".to_string())
    };
    let (down, up) = (event(NSEventType::KeyDown)?, event(NSEventType::KeyUp)?);
    unsafe {
        let _: () = msg_send![view, keyDown: &*down];
        let _: () = msg_send![view, keyUp: &*up];
    }
    Ok(())
}

fn window_number(view: &WKWebView) -> Result<isize, String> {
    let window = view.window().ok_or("the browser panel isn't in a window yet")?;
    Ok(window.windowNumber())
}

/// CSS pixels from the page's top left → the window's coordinates.
fn to_window(view: &WKWebView, x: f64, y: f64) -> NSPoint {
    let zoom = match unsafe { view.pageZoom() } {
        z if z > 0. => z,
        _ => 1.,
    };
    let (x, y) = (x * zoom, y * zoom);
    let y = if view.isFlipped() { y } else { view.bounds().size.height - y };
    let as_view: &NSView = view;
    as_view.convertPoint_toView(NSPoint::new(x, y), None)
}

fn uptime() -> f64 {
    NSProcessInfo::processInfo().systemUptime()
}

/// AppKit's code for each key on a US keyboard, and whether Shift is needed.
fn char_key(c: char) -> Option<Key> {
    const PLAIN: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.";
    const SHIFTED: &str = "ASDFHGZXCV\0BQWERYT!@#$^%+(&_*)}OU{IP\0LJ\"K:|<?NM>";
    let (code, shift, plain) = match c {
        ' ' => (49, false, ' '),
        '\t' => (48, false, '\t'),
        '`' => (50, false, '`'),
        '~' => (50, true, '`'),
        _ if c == '\0' => return None,
        _ => {
            if let Some(i) = PLAIN.chars().position(|p| p == c) {
                (i as u16, false, c)
            } else if let Some(i) = SHIFTED.chars().position(|p| p == c) {
                (i as u16, true, PLAIN.chars().nth(i).unwrap_or(c))
            } else {
                return None;
            }
        }
    };
    let flags = if shift { NSEventModifierFlags::Shift } else { NSEventModifierFlags::empty() };
    Some(Key { code, chars: c.to_string(), plain: plain.to_string(), flags })
}

fn parse_combo(combo: &str) -> Result<Key, String> {
    let combo = combo.trim();
    // "+" and "Shift++" mean the plus key itself.
    let (mods, name) = if combo == "+" || combo.ends_with("++") {
        (combo[..combo.len() - 1].trim_end_matches('+'), "+")
    } else {
        match combo.rsplit_once('+') {
            Some((mods, name)) => (mods, name),
            None => ("", combo),
        }
    };
    let (mods, name): (Vec<&str>, String) = (mods.split('+').map(str::trim).filter(|m| !m.is_empty()).collect(), name.trim().to_string());
    if name.is_empty() {
        return Err("give a key, e.g. Enter, Escape, ArrowDown or Shift+Tab".into());
    }
    let mut flags = NSEventModifierFlags::empty();
    for m in mods {
        flags |= match m.to_ascii_lowercase().as_str() {
            "shift" => NSEventModifierFlags::Shift,
            "control" | "ctrl" => NSEventModifierFlags::Control,
            "alt" | "option" | "opt" => NSEventModifierFlags::Option,
            "meta" | "cmd" | "command" => NSEventModifierFlags::Command,
            other => return Err(format!("unknown modifier {other:?}; use Shift, Control, Alt or Meta")),
        };
    }
    // Function keys carry AppKit's private-use characters.
    let special = |code: u16, ch: u32, function: bool| {
        let mut f = flags;
        if function {
            f |= NSEventModifierFlags::Function;
        }
        let chars = char::from_u32(ch).unwrap_or(' ').to_string();
        Key { code, plain: chars.clone(), chars, flags: f }
    };
    let key = match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => special(36, 0x0d, false),
        "tab" => special(48, 0x09, false),
        "space" => special(49, 0x20, false),
        "backspace" => special(51, 0x7f, false),
        "escape" | "esc" => special(53, 0x1b, false),
        "delete" => special(117, 0xf728, true),
        "arrowleft" | "left" => special(123, 0xf702, true),
        "arrowright" | "right" => special(124, 0xf703, true),
        "arrowdown" | "down" => special(125, 0xf701, true),
        "arrowup" | "up" => special(126, 0xf700, true),
        "home" => special(115, 0xf729, true),
        "end" => special(119, 0xf72b, true),
        "pageup" => special(116, 0xf72c, true),
        "pagedown" => special(121, 0xf72d, true),
        _ => {
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let mut k = char_key(c).ok_or_else(|| format!("no key for {c:?}"))?;
                    k.flags |= flags;
                    k
                }
                _ => return Err(format!("unknown key {name:?}")),
            }
        }
    };
    Ok(key)
}

/// Run one of WebKit's editing commands, as the Edit menu would: copy, cut,
/// paste, selectAll, undo or redo.
pub fn edit(view: &WKWebView, command: &str) {
    let none: *const AnyObject = std::ptr::null();
    unsafe {
        match command {
            "copy" => { let _: () = msg_send![view, copy: none]; }
            "cut" => { let _: () = msg_send![view, cut: none]; }
            "paste" => { let _: () = msg_send![view, paste: none]; }
            "selectAll" => { let _: () = msg_send![view, selectAll: none]; }
            "undo" | "redo" => {
                let manager: *mut AnyObject = msg_send![view, undoManager];
                if !manager.is_null() {
                    if command == "undo" { let _: () = msg_send![manager, undo]; } else { let _: () = msg_send![manager, redo]; }
                }
            }
            _ => {}
        }
    }
}

/// Follow gx's light or dark look, so `prefers-color-scheme` matches it.
pub fn set_dark(view: &WKWebView, dark: bool) {
    let name = NSString::from_str(if dark { "NSAppearanceNameDarkAqua" } else { "NSAppearanceNameAqua" });
    unsafe {
        let look: *mut AnyObject = msg_send![objc2::class!(NSAppearance), appearanceNamed: &*name];
        let _: () = msg_send![view, setAppearance: look];
    }
}

/// A picture WebKit took. It never changes, so any thread may read it.
pub struct Picture(objc2_core_foundation::CFRetained<objc2_core_graphics::CGImage>);

// SAFETY: a CGImage is immutable, and its reference count is atomic.
unsafe impl Send for Picture {}

impl Picture {
    /// The picture as RGB pixels, `width` across at most, with its size.
    /// Takes a while, so keep it off the main thread.
    pub fn rgb(&self, width: usize) -> Option<(u32, u32, Vec<u8>)> {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        use objc2_core_graphics::*;
        let (w0, h0) = (CGImage::width(Some(&self.0)), CGImage::height(Some(&self.0)));
        if w0 == 0 || h0 == 0 {
            return None;
        }
        let w = w0.min(width.max(1));
        let h = ((h0 as f64 * w as f64 / w0 as f64).round() as usize).max(1);
        let mut pixels = vec![0u8; w * h * 4];
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            let cx = CGBitmapContextCreate(pixels.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), CGImageAlphaInfo::NoneSkipLast.0)?;
            let all = CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64));
            // Under pages that leave their background clear.
            CGContext::set_rgb_fill_color(Some(&cx), 1., 1., 1., 1.);
            CGContext::fill_rect(Some(&cx), all);
            CGContext::set_interpolation_quality(Some(&cx), CGInterpolationQuality::High);
            CGContext::draw_image(Some(&cx), all, Some(&self.0));
        }
        let rgb = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        Some((w as u32, h as u32, rgb))
    }
}

/// A picture of part of the page: `rect` is in CSS pixels from the
/// viewport's top left, `width` the picture's width in points. `done` is
/// called on the main thread.
pub fn snapshot(view: &WKWebView, rect: (f64, f64, f64, f64), width: f64, done: impl FnOnce(Result<Picture, String>) + 'static) {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_web_kit::WKSnapshotConfiguration;
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        done(Err("snapshots need the main thread".into()));
        return;
    };
    let zoom = match unsafe { view.pageZoom() } {
        z if z > 0. => z,
        _ => 1.,
    };
    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    let (x, y, w, h) = rect;
    unsafe {
        config.setRect(CGRect::new(CGPoint::new(x * zoom, y * zoom), CGSize::new(w * zoom, h * zoom)));
        config.setSnapshotWidth(Some(&objc2_foundation::NSNumber::new_f64(width)));
    }
    let done = std::cell::Cell::new(Some(done));
    let handler = block2::RcBlock::new(move |image: *mut objc2_app_kit::NSImage, error: *mut objc2_foundation::NSError| {
        let Some(done) = done.take() else { return };
        let Some(image) = (unsafe { image.as_ref() }) else {
            let why = if error.is_null() { "WebKit gave no picture".to_string() } else { unsafe { (*error).localizedDescription().to_string() } };
            done(Err(why));
            return;
        };
        let picture = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) };
        done(picture.map(|p| Picture(p.into())).ok_or_else(|| "couldn't read the picture".to_string()));
    });
    unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler) };
}

// ---------- the page's alert(), confirm() and prompt() ----------

/// The dialog a page is showing, as (kind, message), while its sheet is up.
pub static DIALOG: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// Teach wry's UI delegate to show a page's dialogs as sheets on gx's
/// window; WKWebView otherwise drops alert() and answers confirm() with No.
/// WebKit checks what the delegate can do when it's set, so each new view
/// gets its delegate set again afterwards.
pub fn enable_dialogs(view: &WKWebView) {
    static ADDED: std::sync::Once = std::sync::Once::new();
    unsafe {
        let delegate: *mut AnyObject = msg_send![view, UIDelegate];
        if delegate.is_null() {
            return;
        }
        ADDED.call_once(|| {
            let cls: *const objc2::runtime::AnyClass = msg_send![delegate, class];
            let add = |name: &std::ffi::CStr, imp: objc2::runtime::Imp, types: &std::ffi::CStr| {
                objc2::ffi::class_addMethod(cls as *mut _, objc2::runtime::Sel::register(name), imp, types.as_ptr());
            };
            add(
                c"webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:",
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject, *mut NSString, *mut AnyObject, *mut block2::Block<dyn Fn()>), objc2::runtime::Imp>(alert_panel),
                c"v@:@@@@?",
            );
            add(
                c"webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:",
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject, *mut NSString, *mut AnyObject, *mut block2::Block<dyn Fn(objc2::runtime::Bool)>), objc2::runtime::Imp>(confirm_panel),
                c"v@:@@@@?",
            );
            add(
                c"webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:",
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject, *mut NSString, *mut NSString, *mut AnyObject, *mut block2::Block<dyn Fn(*mut NSString)>), objc2::runtime::Imp>(prompt_panel),
                c"v@:@@@@@?",
            );
            add(
                c"webViewDidClose:",
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject), objc2::runtime::Imp>(window_closed),
                c"v@:@",
            );
        });
        let none: *const AnyObject = std::ptr::null();
        let _: () = msg_send![view, setUIDelegate: none];
        let _: () = msg_send![view, setUIDelegate: delegate];
    }
}

unsafe fn ns_string(s: *mut NSString) -> String {
    if s.is_null() { String::new() } else { unsafe { (*s).to_string() } }
}

/// Show an alert as a sheet on the view's window; `done` gets whether the
/// first button (OK) was chosen and, for a prompt, the text.
unsafe fn sheet(webview: *mut AnyObject, kind: &str, message: String, field: Option<String>, done: impl Fn(bool, Option<String>) + 'static) {
    unsafe {
        *DIALOG.lock().unwrap() = Some((kind.to_string(), message.clone()));
        let alert: Retained<AnyObject> = msg_send![objc2::class!(NSAlert), new];
        let _: () = msg_send![&alert, setMessageText: &*NSString::from_str(&message)];
        let _: *mut AnyObject = msg_send![&alert, addButtonWithTitle: &*NSString::from_str("OK")];
        if kind != "alert" {
            let _: *mut AnyObject = msg_send![&alert, addButtonWithTitle: &*NSString::from_str("Cancel")];
        }
        let input: Option<Retained<AnyObject>> = field.map(|text| {
            let f: Retained<AnyObject> = msg_send![objc2::class!(NSTextField), textFieldWithString: &*NSString::from_str(&text)];
            let frame = objc2_foundation::NSRect::new(NSPoint::new(0., 0.), objc2_foundation::NSSize::new(260., 24.));
            let _: () = msg_send![&f, setFrame: frame];
            let _: () = msg_send![&alert, setAccessoryView: &*f];
            f
        });
        let window: *mut AnyObject = msg_send![webview, window];
        let finish = move |response: isize| {
            *DIALOG.lock().unwrap() = None;
            let text = input.as_ref().map(|f| {
                let s: *mut NSString = msg_send![&**f, stringValue];
                ns_string(s)
            });
            // NSAlertFirstButtonReturn
            done(response == 1000, text);
        };
        if window.is_null() {
            let response: isize = msg_send![&alert, runModal];
            finish(response);
        } else {
            let finish = std::cell::Cell::new(Some(finish));
            let handler = block2::RcBlock::new(move |response: isize| {
                if let Some(f) = finish.take() { f(response) }
            });
            let _: () = msg_send![&alert, beginSheetModalForWindow: window, completionHandler: &*handler];
        }
    }
}

unsafe extern "C-unwind" fn alert_panel(_: *mut AnyObject, _: objc2::runtime::Sel, webview: *mut AnyObject, message: *mut NSString, _: *mut AnyObject, handler: *mut block2::Block<dyn Fn()>) {
    unsafe {
        let handler = (*handler).copy();
        sheet(webview, "alert", ns_string(message), None, move |_, _| handler.call(()));
    }
}

unsafe extern "C-unwind" fn confirm_panel(_: *mut AnyObject, _: objc2::runtime::Sel, webview: *mut AnyObject, message: *mut NSString, _: *mut AnyObject, handler: *mut block2::Block<dyn Fn(objc2::runtime::Bool)>) {
    unsafe {
        let handler = (*handler).copy();
        sheet(webview, "confirm", ns_string(message), None, move |ok, _| handler.call((objc2::runtime::Bool::new(ok),)));
    }
}

unsafe extern "C-unwind" fn prompt_panel(_: *mut AnyObject, _: objc2::runtime::Sel, webview: *mut AnyObject, message: *mut NSString, default: *mut NSString, _: *mut AnyObject, handler: *mut block2::Block<dyn Fn(*mut NSString)>) {
    unsafe {
        let handler = (*handler).copy();
        sheet(webview, "prompt", ns_string(message), Some(ns_string(default)), move |ok, text| {
            match (ok, text) {
                (true, Some(t)) => {
                    let t = NSString::from_str(&t);
                    handler.call((Retained::as_ptr(&t) as *mut NSString,));
                }
                _ => handler.call((std::ptr::null_mut(),)),
            }
        });
    }
}

// ---------- loads that fail, and what pages report ----------

/// What WebKit says about loads that wry doesn't pass on.
pub enum Load {
    /// A load began. Nothing of it shows yet, and may not for seconds.
    Started,
    Failed(LoadFailure),
    /// Not a load: the page closed its window.
    Closed,
}

/// A page load that failed, as WebKit reported it.
pub struct LoadFailure {
    /// The address that failed; empty if WebKit didn't say.
    pub url: String,
    pub message: String,
    /// It failed before anything replaced the page that was showing.
    pub before_page: bool,
    /// Not an error: stopped, replaced by another load, or now a download.
    pub cancelled: bool,
}

type OnLoad = std::rc::Rc<dyn Fn(Load)>;

thread_local! {
    /// Who hears about each web view's loads, by the view's address.
    static ON_LOAD: std::cell::RefCell<std::collections::HashMap<usize, OnLoad>> = Default::default();
}

/// Stops the reports when dropped.
pub struct LoadReports(usize);

impl Drop for LoadReports {
    fn drop(&mut self) {
        let _ = ON_LOAD.try_with(|m| m.borrow_mut().remove(&self.0));
    }
}

/// Report `view`'s loads starting and failing. wry only reports them showing
/// and finishing, so this teaches its navigation delegate the rest, as `enable_dialogs` does for
/// the UI delegate. Views nobody asked about (extension panels) are ignored.
pub fn report_loads(view: &WKWebView, report: impl Fn(Load) + 'static) -> LoadReports {
    static ADDED: std::sync::Once = std::sync::Once::new();
    let key = view as *const WKWebView as usize;
    ON_LOAD.with(|m| m.borrow_mut().insert(key, std::rc::Rc::new(report)));
    unsafe {
        let delegate: *mut AnyObject = msg_send![view, navigationDelegate];
        if !delegate.is_null() {
            ADDED.call_once(|| {
                type Failed = unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject, *mut AnyObject, *mut objc2_foundation::NSError);
                let cls: *const objc2::runtime::AnyClass = msg_send![delegate, class];
                for (name, imp) in [
                    (c"webView:didFailProvisionalNavigation:withError:", failed_before_page as Failed),
                    (c"webView:didFailNavigation:withError:", failed_after_page as Failed),
                ] {
                    objc2::ffi::class_addMethod(
                        cls as *mut _,
                        objc2::runtime::Sel::register(name),
                        std::mem::transmute::<Failed, objc2::runtime::Imp>(imp),
                        c"v@:@@@".as_ptr(),
                    );
                }
                type Began = unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel, *mut AnyObject, *mut AnyObject);
                objc2::ffi::class_addMethod(
                    cls as *mut _,
                    objc2::runtime::Sel::register(c"webView:didStartProvisionalNavigation:"),
                    std::mem::transmute::<Began, objc2::runtime::Imp>(load_began),
                    c"v@:@@".as_ptr(),
                );
            });
            let none: *const AnyObject = std::ptr::null();
            let _: () = msg_send![view, setNavigationDelegate: none];
            let _: () = msg_send![view, setNavigationDelegate: delegate];
        }
    }
    LoadReports(key)
}

unsafe extern "C-unwind" fn load_began(_: *mut AnyObject, _: objc2::runtime::Sel, view: *mut AnyObject, _: *mut AnyObject) {
    let report = ON_LOAD.with(|m| m.borrow().get(&(view as usize)).cloned());
    if let Some(report) = report {
        report(Load::Started);
    }
}

/// Only reported: the view can't go away while WebKit is calling about it.
unsafe extern "C-unwind" fn window_closed(_: *mut AnyObject, _: objc2::runtime::Sel, view: *mut AnyObject) {
    let report = ON_LOAD.with(|m| m.borrow().get(&(view as usize)).cloned());
    if let Some(report) = report {
        report(Load::Closed);
    }
}

unsafe extern "C-unwind" fn failed_before_page(_: *mut AnyObject, _: objc2::runtime::Sel, view: *mut AnyObject, _: *mut AnyObject, error: *mut objc2_foundation::NSError) {
    unsafe { load_failed(view, error, true) }
}

unsafe extern "C-unwind" fn failed_after_page(_: *mut AnyObject, _: objc2::runtime::Sel, view: *mut AnyObject, _: *mut AnyObject, error: *mut objc2_foundation::NSError) {
    unsafe { load_failed(view, error, false) }
}

unsafe fn load_failed(view: *mut AnyObject, error: *mut objc2_foundation::NSError, before_page: bool) {
    // Cloned out first, so the report can't find the map borrowed.
    let Some(report) = ON_LOAD.with(|m| m.borrow().get(&(view as usize)).cloned()) else { return };
    let Some(error) = (unsafe { error.as_ref() }) else { return };
    // WebKit gives the address as a URL, a string, or both.
    let info = error.userInfo();
    let value = |key: &str| info.objectForKey(&NSString::from_str(key));
    let url = value("NSErrorFailingURLStringKey")
        .and_then(|v| v.downcast_ref::<NSString>().map(|s| s.to_string()))
        .or_else(|| value("NSErrorFailingURLKey")?.downcast_ref::<objc2_foundation::NSURL>()?.absoluteString().map(|s| s.to_string()))
        .unwrap_or_default();
    report(Load::Failed(LoadFailure {
        url,
        message: error.localizedDescription().to_string(),
        before_page,
        cancelled: is_cancel(&error.domain().to_string(), error.code() as i64),
    }));
}

/// NSURLErrorCancelled, or WebKit's "frame load interrupted" (a download).
fn is_cancel(domain: &str, code: i64) -> bool {
    matches!((domain, code), ("NSURLErrorDomain", -999) | ("WebKitErrorDomain", 102))
}

/// Whether WebKit itself is loading something, a load that hasn't shown
/// anything yet included.
pub fn is_loading(view: &WKWebView) -> bool {
    unsafe { view.isLoading() }
}

/// The most text one page message may carry.
pub const MAX_MESSAGE: usize = 1024 * 1024;

pub struct MessagesIvars {
    hear: Box<dyn Fn(String)>,
}

objc2::define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MessagesIvars]
    struct Messages;

    unsafe impl NSObjectProtocol for Messages {}

    unsafe impl WKScriptMessageHandler for Messages {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn received(&self, _: &objc2_web_kit::WKUserContentController, message: &objc2_web_kit::WKScriptMessage) {
            use objc2::DefinedClass;
            // Frames share the handler (an ad's, say) but don't speak for the page.
            if !unsafe { message.frameInfo().isMainFrame() } {
                return;
            }
            let body = unsafe { message.body() };
            if let Some(text) = body.downcast_ref::<NSString>().filter(|t| t.length() <= MAX_MESSAGE) {
                (self.ivars().hear)(text.to_string());
            }
        }
    }
);

/// Hear what the page's top frame posts to `messageHandlers.gx`. wry's own
/// channel doesn't say which frame a message came from.
pub fn listen(view: &WKWebView, hear: impl Fn(String) + 'static) {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return };
    let this = Messages::alloc(mtm).set_ivars(MessagesIvars { hear: Box::new(hear) });
    let handler: Retained<Messages> = unsafe { msg_send![super(this), init] };
    unsafe {
        view.configuration()
            .userContentController()
            .addScriptMessageHandler_name(objc2::runtime::ProtocolObject::from_ref(&*handler), &NSString::from_str("gx"));
    }
}

/// Let pages open windows only as you (or the agent) click or type, as
/// Safari does. Each is a live page, and any could open more.
pub fn block_unasked_windows(view: &WKWebView) {
    unsafe { view.configuration().preferences().setJavaScriptCanOpenWindowsAutomatically(false) };
}

/// Give a window a page opened its own scripts and messages. WebKit hands it
/// its opener's, and then one tab's reports would land in the other.
pub fn own_messages(config: &WKWebViewConfiguration) {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        unsafe { config.setUserContentController(&WKUserContentController::new(mtm)) };
    }
}

/// The view a web view sits in, for wry to put another one beside it.
pub struct ParentView(Retained<NSView>);

impl ParentView {
    pub fn of(view: &WKWebView) -> Option<Self> {
        // wry needs the window too.
        view.window()?;
        unsafe { view.superview() }.map(ParentView)
    }
}

impl HasWindowHandle for ParentView {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = std::ptr::NonNull::from(&*self.0).cast();
        // SAFETY: the view lives as long as `self` does.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
    }
}

/// The web view behind wry's handle.
pub fn view_of(w: &wry::WebView) -> Retained<WKWebView> {
    use wry::WebViewExtMacOS;
    let v = w.webview();
    // WryWebView is a WKWebView subclass.
    Retained::into_super(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_loads_are_not_failures() {
        assert!(is_cancel("NSURLErrorDomain", -999));
        assert!(is_cancel("WebKitErrorDomain", 102));
        // Nothing is listening at that address.
        assert!(!is_cancel("NSURLErrorDomain", -1004));
        assert!(!is_cancel("WebKitErrorDomain", -999));
    }

    #[test]
    fn keys() {
        let a = char_key('a').unwrap();
        assert_eq!((a.code, a.flags), (0, NSEventModifierFlags::empty()));
        let q = char_key('?').unwrap();
        assert_eq!((q.code, q.flags), (44, NSEventModifierFlags::Shift));
        assert_eq!(char_key('M').unwrap().code, 46);
        assert_eq!(char_key('0').unwrap().code, 29);
        assert!(char_key('é').is_none());
        let st = parse_combo("Shift+Tab").unwrap();
        assert_eq!((st.code, st.flags), (48, NSEventModifierFlags::Shift));
        assert_eq!(parse_combo("ArrowDown").unwrap().code, 125);
        assert_eq!(parse_combo("Meta+a").unwrap().flags, NSEventModifierFlags::Command);
        assert!(parse_combo("Hyper+x").is_err());
        assert_eq!(char_key('!').unwrap().plain, "1");
        let plus = parse_combo("Shift++").unwrap();
        assert_eq!((plus.code, plus.chars.as_str()), (24, "+"));
    }
}
