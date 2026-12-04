#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Vibe: one window for building software with coding agents.
//!
//! `main` starts the app and opens windows. The window's root is
//! `shell::Shell`; each conversation in it is a `chat::Gx`. Shared look lives
//! in `ui`, keyboard actions in `actions`, and small saved settings in
//! `app_state`.

mod access;
mod acp;
mod actions;
mod app_state;
mod blank_workspace;
mod browser;
mod browser_mcp;
mod chat;
mod checkpoints;
mod code_keys;
mod code_search;
mod compose;
mod cookie_import;
mod cookies;
mod desktop;
mod docks;
mod editor;
mod engine;
mod ext_panel;
mod extensions;
mod file_icons;
mod inbox;
mod keymap;
mod kitty;
mod mcp;
mod md;
mod media;
#[cfg(target_os = "macos")]
mod native_input;
mod panels;
mod platform;
mod pty_host;
mod registry;
mod remote;
mod run;
mod share;
mod select;
mod session;
mod shell;
mod shortcuts;
mod snapshot;
mod swipe;
mod terminal;
mod theme;
mod themes;
mod ui;
mod updates;
mod wake;
mod workbench;
#[cfg(windows)]
mod windows_host;

use std::{borrow::Cow, path::PathBuf};

use gpui::{point, size, App, AppContext as _, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions};

use crate::{actions::{CheckForUpdates, Quit}, app_state::load_state, theme::px, ui::icons::Assets};

fn main() {
    let arg = std::env::args_os().nth(1);
    if arg.as_deref().is_some_and(|arg| arg == blank_workspace::SERVE_FLAG) {
        let result = std::env::args_os().nth(2)
            .ok_or_else(|| std::io::Error::other("Missing workspace directory"))
            .and_then(|root| blank_workspace::serve(std::path::Path::new(&root)));
        if let Err(e) = result {
            eprintln!("gx-workspace: {e}");
            std::process::exit(1);
        }
        return;
    }
    // The background process that keeps terminal shells running (see pty_host).
    if arg.as_deref().is_some_and(|arg| arg == "--pty-host") {
        pty_host::serve();
        return;
    }
    // The browser panel's WebKitGTK needs GTK set up first.
    #[cfg(target_os = "linux")]
    if let Err(e) = gtk::init() {
        eprintln!("gx: GTK didn't start, so the browser panel won't work: {e}");
    }
    // Velopack install/update hooks; may apply a downloaded update and relaunch.
    updates::init();
    // Desktop launchers commonly use the user's home or the filesystem root.
    // Reopen the last project there; explicit command-line folders still win.
    let launched_from_desktop = std::env::current_dir().map(|dir| {
        dir.parent().is_none() || platform::home_dir().as_ref() == Some(&dir)
    }).unwrap_or(true);
    let saved = load_state("workspace").map(PathBuf::from).filter(|p| p.is_dir());
    let workspace = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or(if launched_from_desktop { saved } else { std::env::current_dir().ok() })
        .unwrap_or_default(); // No saved or requested folder: offer Open folder and No folder.
    let workspace = workspace.canonicalize().unwrap_or(workspace);
    if launched_from_desktop {
        #[cfg(target_os = "macos")]
        mcp::adopt_login_path();
    }

    Application::new().with_assets(Assets).run(move |cx: &mut App| {
        updates::start(cx);
        cx.set_global(workbench::EditorSettings::load());
        cx.bind_keys(keymap::bindings(&keymap::load()));
        if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(file_icons::FONT)]) {
            eprintln!("gx: couldn't load the file icon font: {e}");
        }
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &CheckForUpdates, cx| updates::check(cx));
        // Extension panel processes go when gx does.
        cx.on_app_quit(|_| {
            // Terminal shells keep running for next time.
            pty_host::quitting();
            ext_panel::shutdown();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.set_menus(panels::menus());
        // The first window reopens the workspaces you left open.
        open_main_window(workspace.clone(), true, cx);
        cx.activate(true);
    });
}

/// A Vibe window on a folder.
pub fn open_main_window(workspace: PathBuf, restore: bool, cx: &mut App) {
        let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("dev.gx.app".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("GX".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: cfg!(target_os = "macos").then(|| point(px(12.), px(12.))),
                }),
                ..Default::default()
            },
            |window, cx| {
                #[cfg(windows)]
                windows_host::enable_native_caption(window);
                cx.new(|cx| shell::Shell::new(workspace.clone(), restore, window, cx))
            },
        )
        .unwrap();
}
