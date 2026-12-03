//! Notifications and the app menu bar.

use super::*;

/// Native desktop notifications are delivered away from the UI thread.
pub fn post_notification(title: &str, body: &str) {
    crate::platform::notify(title.into(), body.into());
}

pub fn menus() -> Vec<Menu> {
    use crate::actions::*;
    vec![
        Menu {
            name: "Vibe".into(),
            items: vec![
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Keyboard Shortcuts…", OpenShortcuts),
                MenuItem::separator(),
                MenuItem::action("Quit Vibe", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Conversation", NewConversation),
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::action("New Workspace (No Folder)", NewBlankWorkspace),
                MenuItem::separator(),
                MenuItem::action("Export Conversation…", ExportConversation),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Search…", TogglePalette),
                MenuItem::action("Conversation History", ToggleHistory),
                MenuItem::action("Changes", ToggleChanges),
                MenuItem::action("Files", ToggleFiles),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Browser", ToggleBrowser),
                MenuItem::action("Run", RunApp),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::action("Maximize Pane", TogglePaneZoom),
                MenuItem::action("Close Pane", ClosePane),
                MenuItem::separator(),
                MenuItem::action("Bigger Text", ZoomIn),
                MenuItem::action("Smaller Text", ZoomOut),
                MenuItem::action("Actual Size", ZoomReset),
                MenuItem::separator(),
                MenuItem::action("Switch Appearance", CycleAppearance),
            ],
        },
        Menu { name: "Window".into(), items: vec![MenuItem::action("Minimize", Minimize)] },
    ]
}
