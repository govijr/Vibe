//! Keyboard shortcuts: every command you can rebind, its default keys, and
//! your changes, kept in ~/.gx/keybindings.json.
//!
//! The keys that make text editing work (arrows, Backspace, ⌘C, Enter…)
//! stay fixed; everything with a name in the shortcuts window can change.

use std::collections::HashMap;

use gpui::{KeyBinding, Keystroke};

use crate::*;

/// Where a shortcut works.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Anywhere in gx, even while a terminal or web page has the keyboard.
    App,
    /// In gx's own views (not while a terminal or web page has the keyboard).
    Gx,
    /// While editing a file.
    Code,
}

impl Scope {
    fn context(self) -> Option<&'static str> {
        match self {
            Scope::App => None,
            Scope::Gx => Some("Gx"),
            Scope::Code => Some("Code"),
        }
    }

    /// Whether two scopes can see the same keystroke.
    fn overlaps(self, other: Scope) -> bool {
        self == other || self == Scope::App || other == Scope::App || (self == Scope::Gx && other == Scope::Code) || (self == Scope::Code && other == Scope::Gx)
    }
}

pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub scope: Scope,
    pub defaults: &'static [&'static str],
    make: fn(&str, Option<&str>) -> KeyBinding,
}

macro_rules! commands {
    ($( $group:literal => [ $( ($action:ident, $label:literal, $scope:ident, [$($key:literal),*]) ),* $(,)? ] ),* $(,)?) => {
        pub const COMMANDS: &[Command] = &[
            $( $( Command {
                id: stringify!($action),
                label: $label,
                group: $group,
                scope: Scope::$scope,
                defaults: &[$($key),*],
                make: |k, c| KeyBinding::new(k, $action, c),
            }, )* )*
        ];
    };
}

commands! {
    "General" => [
        (TogglePalette, "Search and commands", App, ["cmd-k", "cmd-p"]),
        (NewConversation, "New conversation", App, ["cmd-n"]),
        (NewWindow, "New window", App, ["cmd-shift-n"]),
        (OpenFolder, "Open folder", App, ["cmd-o"]),
        (ToggleSwitcher, "Switch project", App, ["ctrl-r"]),
        (ExportConversation, "Export conversation", App, ["cmd-shift-e"]),
        (OpenSettings, "Settings", App, ["cmd-,"]),
        (OpenShortcuts, "Keyboard shortcuts", App, []),
        (CloseWindow, "Close window", App, ["cmd-w"]),
        (Minimize, "Minimize window", App, ["cmd-m"]),
        (Quit, "Quit gx", App, ["cmd-q"]),
    ],
    "Panels" => [
        (ToggleHistory, "Conversation history", App, ["cmd-shift-h"]),
        (ToggleChanges, "Changes (source control)", App, ["cmd-shift-g"]),
        (ToggleFiles, "Files", App, ["cmd-shift-o"]),
        (ToggleTerminal, "Terminal", App, ["ctrl-`", "cmd-j"]),
        (ToggleBrowser, "Browser", App, ["cmd-shift-b"]),
        (RunApp, "Run / stop the app", App, ["cmd-r"]),
    ],
    "Panes" => [
        (SplitRight, "Split pane right", App, ["cmd-\\"]),
        (SplitDown, "Split pane down", App, ["cmd-shift-\\"]),
        (TogglePaneZoom, "Maximize / restore pane", App, ["cmd-alt-enter"]),
        (ClosePane, "Close pane", App, ["cmd-shift-w"]),
    ],
    "Conversation" => [
        (CycleMode, "Switch agent mode", Gx, ["shift-tab"]),
    ],
    "Appearance" => [
        (ZoomIn, "Bigger text", App, ["cmd-=", "cmd-+", "cmd-shift-="]),
        (ZoomOut, "Smaller text", App, ["cmd--"]),
        (ZoomReset, "Actual size", App, ["cmd-0"]),
        (CycleAppearance, "Switch appearance", App, []),
    ],
    "Editor" => [
        (SaveFile, "Save file", App, ["cmd-s"]),
        (Find, "Find", App, ["cmd-f"]),
        (FindReplace, "Find and replace", App, ["cmd-alt-f"]),
        (FindNext, "Find next", Code, ["cmd-g"]),
        (FindPrevious, "Find previous", Code, ["cmd-shift-g"]),
        (ToggleComment, "Toggle line comment", Code, ["cmd-/"]),
        (IndentLines, "Indent lines", Code, ["cmd-]", "tab"]),
        (OutdentLines, "Outdent lines", Code, ["cmd-[", "shift-tab"]),
        (MoveLineUp, "Move line up", Code, ["alt-up"]),
        (MoveLineDown, "Move line down", Code, ["alt-down"]),
        (CopyLineUp, "Copy line up", Code, ["alt-shift-up"]),
        (CopyLineDown, "Copy line down", Code, ["alt-shift-down"]),
        (DeleteLines, "Delete line", Code, ["cmd-shift-k"]),
        (InsertLineBelow, "Insert line below", Code, ["cmd-enter"]),
        (InsertLineAbove, "Insert line above", Code, ["cmd-shift-enter"]),
        (SelectLine, "Select line", Code, ["cmd-l"]),
        (SelectNextOccurrence, "Select next occurrence", Code, ["cmd-d"]),
    ],
}

/// Your changes: command id → its keys (an empty list turns it off).
pub type Overrides = HashMap<String, Vec<String>>;

pub fn load() -> Overrides {
    load_state("keybindings").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(o: &Overrides) {
    save_state("keybindings", &serde_json::to_string_pretty(o).unwrap_or_default());
}

pub fn command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// The keys a command has now.
pub fn keys_for<'a>(o: &'a Overrides, c: &'static Command) -> Vec<String> {
    match o.get(c.id) {
        Some(k) => k.clone(),
        None => c.defaults.iter().map(|k| k.to_string()).collect(),
    }
}

fn valid(keys: &str) -> bool {
    !keys.trim().is_empty() && keys.split_whitespace().all(|k| Keystroke::parse(k).is_ok())
}

/// Every binding gx uses: the fixed editing keys first, then the commands,
/// so the commands win where they share a key and context.
pub fn bindings(o: &Overrides) -> Vec<KeyBinding> {
    let mut out = fixed();
    // App-wide ones first and editor ones last: later bindings win at the same depth.
    for scope in [Scope::App, Scope::Gx, Scope::Code] {
        for c in COMMANDS.iter().filter(|c| c.scope == scope) {
            for k in keys_for(o, c) {
                if valid(&k) {
                    out.push((c.make)(&k, c.scope.context()));
                }
            }
        }
    }
    // Enter in the file editor starts a new line, however the rest is bound.
    out.push(KeyBinding::new("enter", Submit, Some("Code")));
    out
}

/// The keys that make typing and moving around work.
fn fixed() -> Vec<KeyBinding> {
    let c = Some("Gx");
    vec![
        KeyBinding::new("enter", Submit, c),
        KeyBinding::new("cmd-enter", Submit, c),
        KeyBinding::new("shift-enter", Newline, c),
        KeyBinding::new("alt-enter", Newline, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("ctrl-h", Backspace, c),
        KeyBinding::new("alt-backspace", BackspaceWord, c),
        KeyBinding::new("cmd-backspace", BackspaceLine, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("ctrl-d", Delete, c),
        KeyBinding::new("alt-delete", DeleteWord, c),
        KeyBinding::new("cmd-delete", DeleteLine, c),
        KeyBinding::new("ctrl-k", DeleteLine, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("ctrl-b", Left, c),
        KeyBinding::new("ctrl-f", Right, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        KeyBinding::new("cmd-left", LineStart, c),
        KeyBinding::new("cmd-right", LineEnd, c),
        KeyBinding::new("ctrl-a", LineStart, c),
        KeyBinding::new("ctrl-e", LineEnd, c),
        KeyBinding::new("home", LineStart, c),
        KeyBinding::new("end", LineEnd, c),
        KeyBinding::new("cmd-shift-left", SelectLineStart, c),
        KeyBinding::new("cmd-shift-right", SelectLineEnd, c),
        KeyBinding::new("shift-home", SelectLineStart, c),
        KeyBinding::new("shift-end", SelectLineEnd, c),
        KeyBinding::new("cmd-up", DocStart, c),
        KeyBinding::new("cmd-down", DocEnd, c),
        KeyBinding::new("cmd-shift-up", SelectDocStart, c),
        KeyBinding::new("cmd-shift-down", SelectDocEnd, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("ctrl-p", Up, c),
        KeyBinding::new("ctrl-n", Down, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("cmd-a", SelectAll, c),
        KeyBinding::new("cmd-c", Copy, c),
        KeyBinding::new("cmd-x", Cut, c),
        KeyBinding::new("cmd-v", Paste, c),
        KeyBinding::new("cmd-z", Undo, c),
        KeyBinding::new("cmd-shift-z", Redo, c),
        KeyBinding::new("ctrl-cmd-space", CharacterPalette, c),
        KeyBinding::new("tab", Complete, c),
        // A plain space is offered to every view before typing; claim it so
        // the browser's web view doesn't take it for scrolling.
        KeyBinding::new("space", Space, c),
        KeyBinding::new("shift-space", Space, c),
    ]
}

/// Fixed keys, for spotting clashes: (keys, what they do).
const FIXED: &[(&str, &str)] = &[
    ("cmd-a", "Select all"),
    ("cmd-c", "Copy"),
    ("cmd-x", "Cut"),
    ("cmd-v", "Paste"),
    ("cmd-z", "Undo"),
    ("cmd-shift-z", "Redo"),
    ("cmd-left", "Line start"),
    ("cmd-right", "Line end"),
    ("cmd-up", "Top"),
    ("cmd-down", "Bottom"),
    ("cmd-backspace", "Delete to line start"),
    ("alt-backspace", "Delete word"),
    ("enter", "Send / new line"),
    ("escape", "Cancel"),
    ("tab", "Accept suggestion"),
];

/// Canonical form, so "shift-cmd-k" and "cmd-shift-k" compare equal.
pub fn normalize(keys: &str) -> String {
    keys.split_whitespace()
        .map(|k| Keystroke::parse(k).map(|ks| ks.unparse()).unwrap_or_else(|_| k.to_string()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What else uses these keys where this command works.
pub fn conflicts(o: &Overrides, c: &'static Command, keys: &str) -> Vec<&'static str> {
    let k = normalize(keys);
    let mut out: Vec<&'static str> = COMMANDS
        .iter()
        .filter(|other| other.id != c.id && other.scope.overlaps(c.scope))
        .filter(|other| keys_for(o, other).iter().any(|ok| normalize(ok) == k))
        .map(|other| other.label)
        .collect();
    out.extend(FIXED.iter().filter(|(fk, _)| normalize(fk) == k).map(|(_, label)| *label));
    out
}

/// Whether a recorded keystroke can be a shortcut: plain letters and the
/// like would get in the way of typing.
pub fn recordable(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    let fkey = ks.key.len() > 1 && ks.key.starts_with('f') && ks.key[1..].chars().all(|c| c.is_ascii_digit());
    m.platform || m.control || m.alt || m.function || fkey || (m.shift && ks.key.len() > 1 && ks.key != "space")
}

/// "cmd-shift-k" → "⇧⌘K", the way the Mac writes it.
pub fn pretty(keys: &str) -> String {
    keys.split_whitespace()
        .map(|k| {
            let Ok(ks) = Keystroke::parse(k) else { return k.to_string() };
            let m = &ks.modifiers;
            let mut s = String::new();
            if m.control {
                s.push('⌃');
            }
            if m.alt {
                s.push('⌥');
            }
            if m.shift {
                s.push('⇧');
            }
            if m.platform {
                s.push('⌘');
            }
            if m.function {
                s.push_str("fn ");
            }
            s.push_str(&match ks.key.as_str() {
                "enter" => "↩".to_string(),
                "backspace" => "⌫".into(),
                "delete" => "⌦".into(),
                "escape" => "⎋".into(),
                "tab" => "⇥".into(),
                "space" => "Space".into(),
                "up" => "↑".into(),
                "down" => "↓".into(),
                "left" => "←".into(),
                "right" => "→".into(),
                "pageup" => "⇞".into(),
                "pagedown" => "⇟".into(),
                "home" => "↖".into(),
                "end" => "↘".into(),
                k if k.len() == 1 => k.to_uppercase(),
                k => {
                    let mut c = k.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                }
            });
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_parses() {
        for c in COMMANDS {
            for k in c.defaults {
                assert!(valid(k), "{} has a bad default {k}", c.id);
            }
        }
        let _ = bindings(&Overrides::default());
    }

    #[test]
    fn overrides_replace_defaults() {
        let mut o = Overrides::default();
        o.insert("ToggleComment".into(), vec!["cmd-shift-7".into()]);
        o.insert("SplitRight".into(), vec![]);
        assert_eq!(keys_for(&o, command("ToggleComment").unwrap()), ["cmd-shift-7"]);
        assert!(keys_for(&o, command("SplitRight").unwrap()).is_empty());
    }

    #[test]
    fn finds_clashes() {
        let o = Overrides::default();
        let c = command("SplitRight").unwrap();
        assert_eq!(conflicts(&o, c, "cmd-k"), ["Search and commands"]);
        assert_eq!(conflicts(&o, c, "cmd-c"), ["Copy"]);
        assert!(conflicts(&o, c, "cmd-alt-ctrl-y").is_empty());
    }

    #[test]
    fn writes_keys_like_the_mac() {
        assert_eq!(pretty("cmd-shift-k"), "⇧⌘K");
        assert_eq!(pretty("ctrl-`"), "⌃`");
        assert_eq!(pretty("alt-up"), "⌥↑");
        assert_eq!(pretty("cmd-enter"), "⌘↩");
    }
}
