//! Turning keystrokes into the bytes a terminal expects.

use super::*;

/// The bytes a terminal sends for a keystroke (⌘ combos are handled by the caller).
/// `kitty`: the program turned on the kitty keyboard protocol's first level,
/// which tells apart keys the old encoding can't (Shift+Enter, Ctrl+I vs Tab, Escape).
pub(super) fn key_bytes(ks: &Keystroke, app_cursor: bool, kitty: bool) -> Option<Cow<'static, [u8]>> {
    let m = ks.modifiers;
    let key = ks.key.as_str();
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    if kitty {
        let code = match key {
            "enter" => Some(13),
            "tab" => Some(9),
            "backspace" => Some(127),
            "escape" => Some(27),
            "space" if m.control || m.alt => Some(32),
            _ => None,
        };
        match code {
            Some(c) if modcode > 1 => return Some(format!("\x1b[{c};{modcode}u").into_bytes().into()),
            Some(27) => return Some(b"\x1b[27u"[..].into()),
            Some(_) => {}
            None if (m.control || m.alt) && key.chars().count() == 1 => {
                let ch = key.chars().next()?;
                if ch.is_ascii_graphic() {
                    return Some(format!("\x1b[{};{modcode}u", ch.to_ascii_lowercase() as u32).into_bytes().into());
                }
            }
            None => {}
        }
    }
    let csi = |c: char| -> Cow<'static, [u8]> {
        if modcode > 1 {
            format!("\x1b[1;{modcode}{c}").into_bytes().into()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes().into()
        } else {
            format!("\x1b[{c}").into_bytes().into()
        }
    };
    let tilde = |n: u8| -> Cow<'static, [u8]> {
        if modcode > 1 { format!("\x1b[{n};{modcode}~") } else { format!("\x1b[{n}~") }.into_bytes().into()
    };
    let b = |s: &'static [u8]| Some(Cow::Borrowed(s));
    match key {
        "enter" => return if m.alt { b(b"\x1b\r") } else { b(b"\r") },
        "tab" => return if m.shift { b(b"\x1b[Z") } else { b(b"\t") },
        "backspace" => {
            return if m.alt {
                b(b"\x1b\x7f")
            } else if m.control {
                b(b"\x08")
            } else {
                b(b"\x7f")
            };
        }
        "escape" => return b(b"\x1b"),
        // Option-arrows move by word, as in most Mac terminals.
        "left" if m.alt && !m.shift && !m.control => return b(b"\x1bb"),
        "right" if m.alt && !m.shift && !m.control => return b(b"\x1bf"),
        "up" => return Some(csi('A')),
        "down" => return Some(csi('B')),
        "right" => return Some(csi('C')),
        "left" => return Some(csi('D')),
        "home" => return Some(csi('H')),
        "end" => return Some(csi('F')),
        "insert" => return Some(tilde(2)),
        "delete" => return Some(tilde(3)),
        "pageup" => return Some(tilde(5)),
        "pagedown" => return Some(tilde(6)),
        "f1" => return b(b"\x1bOP"),
        "f2" => return b(b"\x1bOQ"),
        "f3" => return b(b"\x1bOR"),
        "f4" => return b(b"\x1bOS"),
        "f5" => return Some(tilde(15)),
        "f6" => return Some(tilde(17)),
        "f7" => return Some(tilde(18)),
        "f8" => return Some(tilde(19)),
        "f9" => return Some(tilde(20)),
        "f10" => return Some(tilde(21)),
        "f11" => return Some(tilde(23)),
        "f12" => return Some(tilde(24)),
        _ => {}
    }
    if m.control {
        let ch = if key == "space" { ' ' } else { key.chars().next().filter(|_| key.chars().count() == 1)? };
        let byte = match ch {
            'a'..='z' => ch as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 27,
            '\\' | '4' => 28,
            ']' | '5' => 29,
            '^' | '6' => 30,
            '_' | '-' | '/' | '7' => 31,
            '8' => 127,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] }.into());
    }
    if m.alt && key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        // Option as Meta for letters and digits (readline word commands).
        let mut v = vec![0x1b];
        let k = if m.shift { key.to_ascii_uppercase() } else { key.to_string() };
        v.extend_from_slice(k.as_bytes());
        return Some(v.into());
    }
    // Plain text goes through the input handler (`terminal_insert_text`), so
    // dead keys, Option-characters and IMEs compose properly.
    None
}
