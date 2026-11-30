//! In-app updates for every platform, through Velopack.
//!
//! Release builds packaged with `vpk pack` (see packaging/package.py) know their
//! own install. They read the release feed from GitHub Releases, download the
//! newer full or delta package in the background, and ask before restarting.
//! An update the user postpones is applied the next time gx starts.
//! Development builds and other installs (cargo, the .deb, the tarballs) are not
//! Velopack installs, so they never check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, PromptLevel};
use velopack::{sources::GithubSource, UpdateCheck, UpdateInfo, UpdateManager, VelopackApp};

/// The public, downloads-only repository whose GitHub Releases carry the Velopack
/// feed. gx's source repository is private, so installed copies can't read it.
const RELEASES_REPO: &str = "https://github.com/govijr/gx-releases";
/// How often a long-running gx looks for a newer release.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// A check or download is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// An update is downloaded and waits for a restart; stop checking automatically.
static READY: AtomicBool = AtomicBool::new(false);

/// Velopack's install, update and uninstall hooks. It may apply an update that
/// was downloaded earlier and restart, so this runs before anything else.
pub fn init() {
    VelopackApp::build().run();
}

/// Check now and periodically, quietly unless an update is ready.
pub fn start(cx: &mut App) {
    if manager().is_err() {
        return;
    }
    cx.spawn(async move |cx| loop {
        if cx.update(|cx| run(false, cx)).is_err() {
            break;
        }
        cx.background_executor().timer(CHECK_INTERVAL).await;
    })
    .detach();
}

/// The "Check for Updates…" command: always reports what it found.
pub fn check(cx: &mut App) {
    run(true, cx);
}

enum Outcome {
    Ready(UpdateManager, Box<UpdateInfo>),
    UpToDate(String),
    Failed(String),
}

fn manager() -> Result<UpdateManager, velopack::Error> {
    UpdateManager::new(GithubSource::new(RELEASES_REPO, None, false), None, None)
}

fn run(manual: bool, cx: &mut App) {
    if !manual && READY.load(Ordering::SeqCst) {
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        if manual {
            show(PromptLevel::Info, "gx is already checking for updates.", None, cx);
        }
        return;
    }
    let task = cx.background_executor().spawn(async { fetch() });
    cx.spawn(async move |cx| {
        let outcome = task.await;
        BUSY.store(false, Ordering::SeqCst);
        let _ = cx.update(|cx| present(outcome, manual, cx));
    })
    .detach();
}

/// Blocking network work, kept off the UI thread.
fn fetch() -> Outcome {
    let manager = match manager() {
        Ok(manager) => manager,
        Err(_) => return Outcome::Failed("Updates are available in installed release builds of gx.".into()),
    };
    match manager.check_for_updates() {
        Ok(UpdateCheck::UpdateAvailable(info)) => match manager.download_updates(&info, None) {
            Ok(()) => Outcome::Ready(manager, info),
            Err(error) => Outcome::Failed(format!("Couldn't download gx {}: {error}", info.TargetFullRelease.Version)),
        },
        Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => {
            Outcome::UpToDate(manager.get_current_version_as_string())
        }
        Err(error) => Outcome::Failed(format!("Couldn't check for updates: {error}")),
    }
}

fn present(outcome: Outcome, manual: bool, cx: &mut App) {
    match outcome {
        Outcome::Ready(manager, info) => {
            READY.store(true, Ordering::SeqCst);
            let version = info.TargetFullRelease.Version.clone();
            let message = format!("gx {version} is ready to install");
            let detail = "Restart now to update. Otherwise it installs the next time gx starts.";
            let Some(answer) = prompt(PromptLevel::Info, &message, Some(detail), &["Restart Now", "Later"], cx) else {
                return;
            };
            cx.spawn(async move |cx| {
                if answer.await != Some(0) {
                    return;
                }
                let args: Vec<String> = std::env::args().skip(1).collect();
                match manager.wait_exit_then_apply_updates(&*info, false, true, args) {
                    // The updater waits for this process to exit, then swaps and relaunches.
                    Ok(()) => {
                        let _ = cx.update(|cx| cx.quit());
                    }
                    Err(error) => {
                        let message = format!("Couldn't install gx {version}: {error}");
                        let _ = cx.update(|cx| show(PromptLevel::Critical, &message, None, cx));
                    }
                }
            })
            .detach();
        }
        Outcome::UpToDate(version) if manual => {
            show(PromptLevel::Info, "gx is up to date", Some(&format!("You have the newest version, {version}.")), cx);
        }
        Outcome::Failed(message) if manual => show(PromptLevel::Warning, &message, None, cx),
        Outcome::Failed(message) => eprintln!("gx: {message}"),
        Outcome::UpToDate(_) => {}
    }
}

fn show(level: PromptLevel, message: &str, detail: Option<&str>, cx: &mut App) {
    if let Some(answer) = prompt(level, message, detail, &["OK"], cx) {
        cx.background_executor().spawn(async move { let _ = answer.await; }).detach();
    }
}

fn prompt(
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    answers: &[&str],
    cx: &mut App,
) -> Option<impl std::future::Future<Output = Option<usize>> + Send + 'static> {
    let window = cx.active_window().or_else(|| cx.windows().into_iter().next())?;
    let answer = window.update(cx, |_, window, cx| window.prompt(level, message, detail, answers, cx)).ok()?;
    Some(async move { answer.await.ok() })
}
