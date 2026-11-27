//! Real mouse and keyboard input for the browser panel's web view.
//!
//! Events made in script are marked untrusted, and many sites ignore them.
//! These are AppKit events handed straight to the WKWebView, the same way a
//! real click or key press reaches it, so the page sees `isTrusted` events.
//! The view doesn't need keyboard focus for this, so the user's typing in
//! gx is left alone.

use objc2::{msg_send, rc::Retained, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSProcessInfo, NSString};
use objc2_web_kit::WKWebView;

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
