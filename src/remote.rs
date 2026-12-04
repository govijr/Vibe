//! Saved SSH profiles and on-demand discovery through the local Tailscale client.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    net::Ipv6Addr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde::Deserialize;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Host {
    pub address: String,
    user: Option<String>,
    port: Option<u16>,
    forwards: BTreeMap<u16, u16>,
}

impl Host {
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut fields = input.split_whitespace();
        let target = fields.next().ok_or("Enter a host or SSH config alias.")?;
        let (user, address) = match target.split_once('@') {
            Some((user, address)) if safe_name(user) => (Some(user.to_string()), address),
            Some(_) => return Err("Enter a valid SSH username.".into()),
            None => (None, target),
        };
        let (address, port) = if let Some(rest) = address.strip_prefix('[') {
            let (address, suffix) = rest
                .split_once(']')
                .ok_or("Close the IPv6 address with ].")?;
            if address.parse::<Ipv6Addr>().is_err() {
                return Err("Enter a valid IPv6 address.".into());
            }
            let port = if suffix.is_empty() {
                None
            } else {
                Some(parse_port(
                    suffix
                        .strip_prefix(':')
                        .ok_or("Put the SSH port after ]:.")?,
                )?)
            };
            (address, port)
        } else if address.parse::<Ipv6Addr>().is_ok() {
            (address, None)
        } else if let Some((address, port)) = address.split_once(':') {
            (address, Some(parse_port(port)?))
        } else {
            (address, None)
        };
        if !safe_name(address) && address.parse::<Ipv6Addr>().is_err() {
            return Err("Enter a valid hostname, IP address, or SSH config alias.".into());
        }

        let mut forwards = BTreeMap::new();
        for field in fields {
            let (local, remote) = field
                .split_once(':')
                .ok_or("Use local:remote for each forwarded port.")?;
            let local = parse_port(local)?;
            if forwards.insert(local, parse_port(remote)?).is_some() {
                return Err(format!("Local port {local} appears twice."));
            }
        }
        Ok(Self {
            address: address.to_string(),
            user,
            port,
            forwards,
        })
    }

    pub fn target(&self) -> String {
        let mut target = match &self.user {
            Some(user) => format!("{user}@"),
            None => String::new(),
        };
        if self.address.contains(':') {
            target.push_str(&format!("[{}]", self.address));
        } else {
            target.push_str(&self.address);
        }
        if let Some(port) = self.port {
            target.push_str(&format!(":{port}"));
        }
        target
    }

    pub fn profile(&self) -> String {
        let mut profile = self.target();
        for (local, remote) in &self.forwards {
            profile.push_str(&format!(" {local}:{remote}"));
        }
        profile
    }

    pub fn shell_only(&self) -> Self {
        Self {
            address: self.address.clone(),
            user: self.user.clone(),
            port: self.port,
            forwards: BTreeMap::new(),
        }
    }

    pub fn local_ports(&self) -> impl Iterator<Item = u16> + '_ {
        self.forwards.keys().copied()
    }

    pub fn ssh_args(&self) -> Vec<String> {
        self.connection_args(true)
    }

    pub fn command_args(&self, command: String) -> Vec<String> {
        let mut args = self.connection_args(false);
        args.push(command);
        args
    }

    fn connection_args(&self, interactive: bool) -> Vec<String> {
        let mut args = [
            if interactive { "-tt" } else { "-T" },
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]
        .map(str::to_string)
        .to_vec();
        if !interactive {
            args.extend(
                [
                    "-o",
                    "BatchMode=yes",
                    "-o",
                    "StrictHostKeyChecking=yes",
                    "-o",
                    "ClearAllForwardings=yes",
                ]
                .map(str::to_string),
            );
        }
        if self.forwards.is_empty() || !interactive {
            #[cfg(unix)]
            if let Some(socket) = control_path(&self.target()) {
                args.extend([
                    "-o".into(),
                    "ControlMaster=auto".into(),
                    "-o".into(),
                    "ControlPersist=10m".into(),
                    "-o".into(),
                    format!("ControlPath={socket}"),
                ]);
            }
        } else {
            // The forwarding lifetime belongs to this tab, so give it its own connection.
            args.extend([
                "-S".into(),
                "none".into(),
                "-o".into(),
                "ExitOnForwardFailure=yes".into(),
            ]);
            for (local, remote) in &self.forwards {
                args.extend(["-L".into(), format!("127.0.0.1:{local}:127.0.0.1:{remote}")]);
            }
        }
        if let Some(user) = &self.user {
            args.extend(["-l".into(), user.clone()]);
        }
        if let Some(port) = self.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        args.extend(["--".into(), self.address.clone()]);
        args
    }
}

pub fn ssh_program() -> Result<PathBuf, String> {
    crate::platform::executable("ssh")
        .ok_or_else(|| "Install OpenSSH to connect to this host.".into())
}

pub fn in_folder(folder: &Path, command: &str) -> String {
    let folder = folder.to_string_lossy();
    let quote = crate::platform::quote_posix;
    let argument = match folder.as_ref() {
        "~" | "" => r#""$HOME""#.into(),
        path if path.starts_with("~/") => format!(r#""$HOME"/{}"#, quote(&path[2..])),
        path if path.starts_with('/') => quote(path),
        path => format!(r#""$HOME"/{}"#, quote(path)),
    };
    format!(
        "sh -c {}",
        quote(&format!("CDPATH=; cd {argument} || exit; {command}"))
    )
}

pub fn resolve_folder(host: &Host, folder: &Path) -> Result<PathBuf, String> {
    let command = in_folder(folder, r#"printf 'gx-folder:%s\n' "$(pwd -P)""#);
    let output = host.output_within(&command, None, Duration::from_secs(30), None)?;
    String::from_utf8_lossy(&output)
        .lines()
        .find_map(|line| {
            line.strip_prefix("gx-folder:")
                .filter(|path| path.starts_with('/'))
        })
        .map(PathBuf::from)
        .ok_or_else(|| "The host did not return an absolute folder path.".into())
}

/// How long a background SSH command may run before Vibe gives up on it.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

/// Errors from [`Host::output`] that mean SSH never got to run the command,
/// so callers can tell "the host is away" from "the command failed".
const UNREACHABLE: &str = "Can’t reach ";
const LOGIN: &str = " needs you to sign in";

/// True when the error says the host couldn't be reached at all.
pub fn unreachable(error: &str) -> bool {
    error.starts_with(UNREACHABLE)
}

/// True when the error says SSH needs a host key or password confirmed
/// interactively, which background commands can't do.
pub fn needs_login(error: &str) -> bool {
    // A failed command's own output comes back as "SSH host: …".
    !error.starts_with("SSH ") && error.contains(&format!("{LOGIN}. "))
}

/// Turns what SSH printed on a failed connection (exit status 255) into a
/// message that says what to do.
pub fn connection_error(target: &str, address: &str, detail: &str) -> String {
    let detail = detail.lines().filter(|l| !l.starts_with("Warning: Permanently added")).collect::<Vec<_>>().join(" ");
    let detail = detail.trim();
    if detail.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") || detail.contains("Host key for") && detail.contains("has changed") {
        return format!(
            "The SSH host key for {target} has changed, which can mean someone is intercepting the connection. \
             If the host was reinstalled, remove its old key with `ssh-keygen -R {address}` and connect again."
        );
    }
    let login = detail.contains("Host key verification failed")
        || detail.contains("Permission denied")
        || detail.contains("Too many authentication failures")
        || detail.contains("No more authentication methods");
    if login {
        let how = if cfg!(unix) {
            "Open an SSH terminal to it, accept its host key or enter your password there, and Vibe will use that connection."
        } else {
            "Connect once in an SSH terminal to accept its host key, and set up key-based SSH access."
        };
        return format!("{target}{LOGIN}. {how} ({detail})");
    }
    format!("{UNREACHABLE}{target}: {}", if detail.is_empty() { "the SSH connection failed." } else { detail })
}

impl Host {
    /// Runs `command` on the host and returns its stdout, giving up after
    /// [`DEFAULT_TIMEOUT`].
    pub fn output(&self, command: &str, input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        self.output_within(command, input, DEFAULT_TIMEOUT, None)
    }

    /// Runs `command` on the host and returns its stdout. Stops the command
    /// once `timeout` passes or `cancelled` is set.
    pub fn output_within(
        &self,
        command: &str,
        input: Option<Vec<u8>>,
        timeout: Duration,
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<u8>, String> {
        let mut process = crate::platform::background_command(ssh_program()?);
        process
            .args(self.command_args(command.into()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        process.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = process
            .spawn()
            .map_err(|e| format!("SSH {}: {e}", self.target()))?;
        let writer = input.map(|bytes| {
            use std::io::Write;
            let mut stdin = child.stdin.take().expect("SSH stdin is piped");
            std::thread::spawn(move || stdin.write_all(&bytes))
        });
        let read = |mut pipe: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                bytes
            })
        };
        let stdout = read(Box::new(child.stdout.take().expect("SSH stdout is piped")));
        let stderr = read(Box::new(child.stderr.take().expect("SSH stderr is piped")));
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => return Err(format!("SSH {}: {e}", self.target())),
            }
            let stop = if cancelled.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                Some("Stopped.".to_string())
            } else if Instant::now() >= deadline {
                Some(format!("{} didn’t answer within {} seconds.", self.target(), timeout.as_secs()))
            } else {
                None
            };
            if let Some(why) = stop {
                let _ = child.kill();
                let _ = child.wait();
                return Err(why);
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        if !status.success() {
            let stderr = String::from_utf8_lossy(&stderr);
            let detail = stderr.trim();
            // OpenSSH exits with 255 when the connection itself failed.
            if status.code() == Some(255) {
                return Err(connection_error(&self.target(), &self.address, detail));
            }
            return Err(format!(
                "SSH {}: {}",
                self.target(),
                if detail.is_empty() {
                    "Remote command failed."
                } else {
                    detail
                }
            ));
        }
        if let Some(writer) = writer {
            writer
                .join()
                .map_err(|_| "SSH input writer stopped.".to_string())?
                .map_err(|e| format!("Couldn’t send SSH input: {e}"))?;
        }
        Ok(stdout)
    }
}

fn safe_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
}

fn parse_port(port: &str) -> Result<u16, String> {
    port.parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| "Ports must be between 1 and 65535.".into())
}

#[cfg(unix)]
fn control_path(target: &str) -> Option<String> {
    use std::{
        hash::{DefaultHasher, Hash, Hasher},
        os::unix::fs::{DirBuilderExt, MetadataExt},
    };

    let home = crate::platform::home_dir()?;
    let dir = crate::platform::gx_dir()?.join("ssh");
    let path = dir.to_str()?;
    // Leave room for OpenSSH's hash and its temporary socket suffix.
    if path.len() > 36
        || path
            .chars()
            .any(|c| c.is_whitespace() || "\"#%\\".contains(c))
    {
        return None;
    }

    fs::create_dir_all(dir.parent()?).ok()?;
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = dir.symlink_metadata().ok()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != home.metadata().ok()?.uid() {
        return None;
    }
    // SSH aliases can select different identity files even for the same resolved endpoint.
    let mut hash = DefaultHasher::new();
    target.hash(&mut hash);
    Some(format!("{path}/{:08x}-%C", hash.finish() as u32))
}

fn profiles_path() -> Result<PathBuf, String> {
    crate::platform::gx_dir()
        .map(|dir| dir.join("remote-hosts"))
        .ok_or_else(|| "Vibe couldn’t locate your home directory.".into())
}

pub fn load_hosts() -> Result<Vec<Host>, String> {
    let contents = match fs::read_to_string(profiles_path()?) {
        Ok(contents) => contents,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Couldn’t read saved hosts: {e}")),
    };
    contents
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| Host::parse(line).map_err(|e| format!("Saved hosts, line {}: {e}", i + 1)))
        .collect()
}

pub fn save_hosts(hosts: &[Host]) -> Result<(), String> {
    let path = profiles_path()?;
    let temp = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
    let contents = hosts
        .iter()
        .map(Host::profile)
        .collect::<Vec<_>>()
        .join("\n");
    let result = fs::create_dir_all(path.parent().expect("profile path has a parent"))
        .and_then(|_| fs::write(&temp, contents))
        .and_then(|_| fs::rename(&temp, &path));
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(format!("Couldn’t save hosts: {e}"));
    }
    Ok(())
}

#[derive(Debug)]
pub struct Peer {
    pub label: String,
    pub host: Host,
    pub online: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    current_tailnet: Option<Tailnet>,
    peer: Option<BTreeMap<String, PeerStatus>>,
}

#[derive(Deserialize)]
struct Tailnet {
    #[serde(rename = "MagicDNSEnabled")]
    magic_dns: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PeerStatus {
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default)]
    ips: Option<Vec<std::net::IpAddr>>,
    #[serde(default)]
    host_name: String,
    #[serde(default)]
    online: bool,
}

fn parse_status(contents: &[u8]) -> Result<Vec<Peer>, String> {
    let status: Status = serde_json::from_slice(contents)
        .map_err(|e| format!("Couldn’t read Tailscale status: {e}"))?;
    if status.backend_state != "Running" {
        return Err("Connect Tailscale on this device, then refresh.".into());
    }
    let magic_dns = status
        .current_tailnet
        .is_some_and(|tailnet| tailnet.magic_dns);
    let mut peers: Vec<_> = status
        .peer
        .unwrap_or_default()
        .into_values()
        .filter_map(|peer| {
            let dns = peer.dns_name.trim_end_matches('.');
            let ips = peer.ips.unwrap_or_default();
            let address = if magic_dns && safe_name(dns) {
                dns.to_owned()
            } else {
                ips.iter()
                    .find(|ip| ip.is_ipv4())
                    .or(ips.first())?
                    .to_string()
            };
            let host = Host::parse(&address).ok()?;
            let label = if dns.is_empty() {
                peer.host_name.chars().filter(|c| !c.is_control()).collect()
            } else {
                dns.split('.').next().unwrap_or_default().to_owned()
            };
            let label = if safe_name(&label) {
                label
            } else {
                host.address.clone()
            };
            Some(Peer {
                label,
                host,
                online: peer.online,
            })
        })
        .collect();
    peers.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.label.cmp(&b.label)));
    Ok(peers)
}

pub fn discover() -> Result<Vec<Peer>, String> {
    let cli = crate::platform::executable("tailscale")
        .or_else(|| {
            let app = PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale");
            (cfg!(target_os = "macos") && app.is_file()).then_some(app)
        })
        .ok_or(
            "Tailscale CLI unavailable. You can add a MagicDNS name or Tailscale IP manually.",
        )?;
    let mut command = Command::new(cli);
    command.args(["status", "--json"]);
    // The standalone macOS app also exposes the CLI through its application binary.
    #[cfg(target_os = "macos")]
    command.env("TAILSCALE_BE_CLI", "1");
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn’t run Tailscale: {e}"))?;
    let mut stdout = child.stdout.take().expect("Tailscale stdout is piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut json = Vec::new();
        let _ = tx.send(stdout.read_to_end(&mut json).map(|_| json));
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => break Err("Tailscale didn’t respond. Check the client and refresh.".into()),
            Err(error) => break Err(format!("Couldn’t get Tailscale status: {error}")),
        }
    };
    let status = match result {
        Ok(status) => status,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let json = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| {
            "Tailscale didn’t return its status. Check the client and refresh.".to_string()
        })?
        .map_err(|e| format!("Couldn’t read Tailscale status: {e}"))?;
    // Some client versions emit status JSON even when disconnected.
    if json.is_empty() {
        return Err(format!(
            "Tailscale returned no status ({status}). Check the client and refresh."
        ));
    }
    parse_status(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn remote_folder_executes_in_the_exact_directory_and_fails_closed() {
        let root = std::env::temp_dir().join(format!("gx-folder-{:x}", rand::random::<u64>()));
        let folder = root.join("spaces ' $(printf wrong)");
        fs::create_dir_all(&folder).unwrap();
        let out = Command::new("sh")
            .args(["-c", &in_folder(&folder, "pwd -P")])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            folder.canonicalize().unwrap().to_string_lossy()
        );

        let out = Command::new("sh")
            .args([
                "-c",
                &in_folder(&root.join("missing"), "printf 'wrong host'; true"),
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }

    #[test]
    fn ssh_failures_say_whether_to_sign_in_or_wait() {
        let key = connection_error("dev.example.ts.net", "dev.example.ts.net", "Host key verification failed.");
        assert!(needs_login(&key) && !unreachable(&key), "{key}");
        let password = connection_error("me@box", "box", "me@box: Permission denied (publickey,password).");
        assert!(needs_login(&password));
        let down = connection_error("box", "box", "ssh: connect to host box port 22: Connection refused");
        assert!(unreachable(&down) && !needs_login(&down), "{down}");
        let changed = connection_error("box", "box", "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed.");
        assert!(!needs_login(&changed) && !unreachable(&changed));
        assert!(changed.contains("ssh-keygen -R box"));
        assert!(!needs_login("SSH box: needs you to sign in. git failed"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_commands_stop_when_cancelled() {
        // An address that never answers; cancel before SSH gives up on it.
        let host = Host::parse("192.0.2.1").unwrap();
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let started = Instant::now();
        let result = host.output_within("true", None, Duration::from_secs(60), Some(&cancelled));
        assert_eq!(result, Err("Stopped.".into()));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn profiles_round_trip_and_forwards_bind_loopback() {
        let host = Host::parse("dev@[fd7a:115c:a1e0::1]:2222 8080:80 3000:3001").unwrap();
        assert_eq!(host.target(), "dev@[fd7a:115c:a1e0::1]:2222");
        assert_eq!(Host::parse(&host.profile()).unwrap(), host);
        assert_eq!(host.local_ports().collect::<Vec<_>>(), [3000, 8080]);
        let args = host.ssh_args();
        assert!(args.windows(2).any(|pair| pair == ["-S", "none"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-L", "127.0.0.1:8080:127.0.0.1:80"])
        );
        assert!(args.contains(&"ExitOnForwardFailure=yes".into()));
        assert!(args.ends_with(&[
            "-l".into(),
            "dev".into(),
            "-p".into(),
            "2222".into(),
            "--".into(),
            "fd7a:115c:a1e0::1".into(),
        ]));
    }

    #[test]
    fn profiles_reject_ssh_options_and_conflicting_ports() {
        for input in [
            "-oProxyCommand=whoami",
            "host -L",
            "-user@host",
            "bad%host",
            "host 8080:80 8080:81",
            "host 0:3000",
            "host 3000:65536",
            "host:0",
        ] {
            assert!(Host::parse(input).is_err(), "{input}");
        }
        assert_eq!(Host::parse("build-box").unwrap().target(), "build-box");
    }

    #[test]
    fn discovery_uses_magic_dns_or_tailnet_ips_and_handles_disconnects() {
        let mut status = serde_json::json!({
            "BackendState": "Running",
            "CurrentTailnet": { "MagicDNSEnabled": true },
            "Peer": {
                "key1": { "DNSName": "dev.example.ts.net.", "TailscaleIPs": ["100.64.0.4"], "Online": true },
                "key2": { "HostName": "backup", "TailscaleIPs": ["fd7a:115c:a1e0::5"], "Online": false },
                "key3": { "TailscaleIPs": null }
            }
        });
        let peers = parse_status(&serde_json::to_vec(&status).unwrap()).unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].host.target(), "dev.example.ts.net");
        assert_eq!(peers[1].host.target(), "[fd7a:115c:a1e0::5]");
        assert!(!peers[1].online);

        status["CurrentTailnet"]["MagicDNSEnabled"] = false.into();
        let peers = parse_status(&serde_json::to_vec(&status).unwrap()).unwrap();
        assert_eq!(peers[0].host.target(), "100.64.0.4");
        assert!(parse_status(br#"{"BackendState":"Stopped","Peer":null}"#).is_err());
        assert!(
            parse_status(br#"{"BackendState":"Running","Peer":null}"#)
                .unwrap()
                .is_empty()
        );
    }
}
