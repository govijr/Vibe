//! Phone pairing for the desktop and the CLI: paired devices, the host's
//! phone address, pairing links, and starting the host when you log in.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

use serde_json::Value;

use super::{Result, host_dir, identifier};

const PREFIX: &str = "device-";

/// The file the Tailscale helper writes its HTTPS address to.
pub(super) fn tailnet_url_file(dir: &std::path::Path) -> PathBuf {
    dir.join("tailnet-url")
}

/// Labels are lowercase: phone keyboards capitalize a pasted credential.
fn label(device: &str) -> Result<String> {
    let device = device.to_ascii_lowercase();
    if device.is_empty()
        || device.len() > 48
        || !device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("Use a device label containing letters, digits, or hyphens.".into());
    }
    Ok(device)
}

/// Pair `device` and return its credential, `label.token`.
pub(crate) fn pair(device: &str) -> Result<String> {
    let device = label(device)?;
    let file = host_dir()?.join(format!("{PREFIX}{device}"));
    let token = identifier();
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut file| file.write_all(token.as_bytes()))
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("Device {device} is already paired. Revoke it first or use another label.")
            } else {
                error.to_string()
            }
        })?;
    Ok(format!("{device}.{token}"))
}

/// Pair a phone under a fresh label, such as `phone-3fa1`.
pub(crate) fn pair_phone() -> Result<String> {
    let taken = devices();
    let id = identifier();
    let device = (0..id.len() - 4)
        .map(|start| format!("phone-{}", &id[start..start + 4]))
        .find(|name| !taken.contains(name))
        .ok_or("Could not choose a device label.")?;
    pair(&device)
}

pub(crate) fn revoke(device: &str) -> Result<()> {
    let file = host_dir()?.join(format!("{PREFIX}{}", label(device)?));
    fs::remove_file(file).map_err(|e| e.to_string())
}

/// Paired device labels, sorted.
pub(crate) fn devices() -> Vec<String> {
    let Ok(dir) = host_dir() else { return Vec::new() };
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_prefix(PREFIX)
                .map(str::to_owned)
        })
        .collect();
    names.sort();
    names
}

/// Start the host if it isn't running, and read what it reports:
/// `build`, `listening`, `url` (its tailnet address, once known) and `port`.
pub(crate) fn status() -> Result<Value> {
    super::ipc::call(serde_json::json!({"method": "host.info"}))
}

fn tailnet_report() -> Option<String> {
    let text = fs::read_to_string(tailnet_url_file(&host_dir().ok()?)).ok()?;
    Some(text.trim().to_owned())
}

/// The Tailscale helper the host would start, if one is built.
pub(crate) fn helper(dir: &std::path::Path) -> Option<PathBuf> {
    [std::env::current_exe().ok()?.with_file_name("vibe-tailnet"), dir.join("vibe-tailnet")]
        .into_iter()
        .find(|helper| helper.is_file())
}

/// Whether a helper is built that the running host hasn't started.
pub(crate) fn helper_built() -> bool {
    host_dir().is_ok_and(|dir| helper(&dir).is_some())
}

/// The tailnet HTTPS address the helper reported, if it has joined.
pub(super) fn tailnet_url() -> Option<String> {
    tailnet_report().filter(|url| url.starts_with("https://"))
}

/// Why the helper stopped, such as HTTPS certificates being off.
pub(super) fn tailnet_error() -> Option<String> {
    tailnet_report()?.strip_prefix("error ").map(str::to_owned)
}

/// The Tailscale sign-in link, while the helper waits for one.
pub(super) fn tailnet_login() -> Option<String> {
    let text = tailnet_report()?;
    let url = text.strip_prefix("login ")?;
    url.starts_with("https://").then(|| url.to_owned())
}

/// What the phone scans or pastes: the host's address and a credential.
pub(crate) fn link(origin: &str, credential: &str) -> String {
    let encode = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    format!("vibe://pair?host={}&code={}", encode(origin), encode(credential))
}

/// Where the login item lives: a LaunchAgent on macOS, an XDG autostart
/// entry elsewhere.
fn login_item() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents/dev.gx.vibe-host.plist")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("autostart/vibe-host.desktop")
    })
}

pub(crate) fn starts_at_login() -> bool {
    login_item().is_some_and(|path| path.is_file())
}

/// Start the host when you log in, or stop doing so. Turning it on writes
/// the item only; the host the desktop started keeps running either way.
pub(crate) fn set_starts_at_login(on: bool) -> Result<()> {
    let path = login_item().ok_or("No home directory.")?;
    if !on {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    let exe = super::launch_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("The Vibe executable's path is not valid UTF-8.")?;
    let log = host_dir()?.join("desktop-host.log");
    let log = log.to_str().ok_or("The Vibe Host folder's path is not valid UTF-8.")?;
    let text = if cfg!(target_os = "macos") {
        let xml = |text: &str| {
            text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        };
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>dev.gx.vibe-host</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>host</string>
		<string>serve</string>
		<string>--local</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Background</string>
	<key>StandardErrorPath</key>
	<string>{}</string>
</dict>
</plist>
"#,
            xml(exe),
            xml(log)
        )
    } else {
        // Desktop entry Exec quoting: escape backslash, quote, backtick and dollar.
        let quoted = exe
            .chars()
            .flat_map(|c| match c {
                '\\' | '"' | '`' | '$' => vec!['\\', c],
                c => vec![c],
            })
            .collect::<String>();
        format!(
            "[Desktop Entry]\nType=Application\nName=Vibe Host\nComment=Lets your paired phone reach this computer\nExec=\"{quoted}\" host serve --local\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
        )
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    super::project::save_text(&path, &text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn link_encodes_the_address_and_credential() {
        assert_eq!(
            super::link("https://vibe.tail1.ts.net", "phone-ab12.00ff"),
            "vibe://pair?host=https%3A%2F%2Fvibe.tail1.ts.net&code=phone-ab12.00ff"
        );
    }
}
