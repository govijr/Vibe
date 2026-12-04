//! Public HTTPS previews via a short-lived Cloudflare Quick Tunnel.

use std::{
    io::{BufRead, BufReader},
    net::{IpAddr, SocketAddr},
    path::Path,
    process::{Child, ChildStderr, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use ureq::{
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::Url;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(45);

pub(crate) enum Event {
    Ready(String),
    Failed(String),
}

pub(crate) struct TunnelHandle {
    child: Child,
    ready: Receiver<String>,
    _cancel: Sender<()>,
    deadline: Option<Instant>,
}

impl TunnelHandle {
    pub(crate) fn start(executable: &Path, local_url: &str) -> Result<Self, String> {
        let (origin, host_header) =
            local_origin(local_url).ok_or("Sharing currently supports local HTTP servers.")?;
        let mut command = crate::platform::background_command(executable);
        // Use the selected origin even when cloudflared is configured for another tunnel.
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("TUNNEL_") || name.starts_with("CLOUDFLARED_") {
                command.env_remove(key);
            }
        }
        let mut child = command
            .args([
                "tunnel",
                "--config=",
                "--no-autoupdate",
                "--loglevel",
                "info",
                "--metrics",
                "127.0.0.1:0",
                "--url",
                &origin,
                "--http-host-header",
                &host_header,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start cloudflared: {e}"))?;
        let stderr = child.stderr.take().expect("cloudflared stderr is piped");
        let (ready_tx, ready) = mpsc::channel();
        let (cancel, cancel_rx) = mpsc::channel();
        let handle = Self {
            child,
            ready,
            _cancel: cancel,
            deadline: Some(Instant::now() + STARTUP_TIMEOUT),
        };
        thread::Builder::new()
            .name("gx-preview-tunnel".into())
            .spawn(move || read_tunnel(stderr, ready_tx, cancel_rx))
            .map_err(|e| format!("Couldn't monitor cloudflared: {e}"))?;
        Ok(handle)
    }

    pub(crate) fn poll(&mut self) -> Option<Event> {
        match self.child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => {
                return Some(Event::Failed(format!(
                    "Cloudflare Tunnel stopped ({status})."
                )));
            }
            Err(error) => {
                return Some(Event::Failed(format!(
                    "Couldn't check cloudflared: {error}"
                )));
            }
        }
        let deadline = self.deadline?;
        if let Ok(url) = self.ready.try_recv() {
            self.deadline = None;
            return Some(Event::Ready(url));
        }
        if Instant::now() >= deadline {
            return Some(Event::Failed(
                "The Cloudflare preview didn't respond. Check the local server and your network, then retry."
                    .into(),
            ));
        }
        None
    }
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn local_origin(url: &str) -> Option<(String, String)> {
    let parsed = Url::parse(url).ok()?;
    if parsed.scheme() != "http" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = match parsed.host_str()? {
        "localhost" => "localhost",
        "0.0.0.0" | "127.0.0.1" => "127.0.0.1",
        "[::1]" => "[::1]",
        _ => return None,
    };
    let port = parsed.port_or_known_default().filter(|port| *port != 0)?;
    let authority = format!("{host}:{port}");
    Some((format!("http://{authority}"), authority))
}

fn quick_tunnel_host(line: &str) -> Option<&str> {
    let address = line
        .split_ascii_whitespace()
        .find_map(|word| word.strip_prefix("https://"))?;
    let label = address.strip_suffix(".trycloudflare.com")?;
    if label.is_empty()
        || !label
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
    {
        return None;
    }
    Some(address)
}

fn read_tunnel(stderr: ChildStderr, ready: Sender<String>, cancel: Receiver<()>) {
    let mut hostname = None;
    let mut checked = false;
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        if checked {
            continue;
        }
        if hostname.is_none() {
            hostname = quick_tunnel_host(&line).map(str::to_owned);
        }
        if line.contains(" INF Registered tunnel connection")
            && let Some(host) = hostname.take()
        {
            checked = true;
            let url = format!("https://{host}");
            // Cloudflare prints the hostname before the edge can route traffic to it.
            let config = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(7)))
                .timeout_resolve(Some(Duration::from_secs(1)))
                .http_status_as_error(false)
                .max_redirects(0)
                .build();
            let agent = ureq::Agent::with_parts(
                config,
                DefaultConnector::default(),
                QuickTunnelResolver(host),
            );
            loop {
                let reachable = agent.get(&url).call().is_ok_and(|response| {
                    !response.status().is_server_error()
                        && !response.headers().contains_key("cf-error-type")
                        && !response.headers().contains_key("cf-mitigated")
                });
                if reachable {
                    let _ = ready.send(url);
                    break;
                }
                if cancel.recv_timeout(Duration::from_secs(1))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    break;
                }
            }
        }
    }
}

/// A new public name can be reachable while the local resolver still has a
/// negative cache entry. Use Cloudflare DNS only for this preview's HTTPS probe.
#[derive(Debug)]
struct QuickTunnelResolver(String);

impl Resolver for QuickTunnelResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let system_result = DefaultResolver::default().resolve(uri, config, timeout);
        if system_result.is_ok() || uri.host() != Some(self.0.as_str()) {
            return system_result;
        }

        #[derive(serde::Deserialize)]
        struct DnsResponse {
            #[serde(rename = "Answer", default)]
            answers: Vec<DnsAnswer>,
        }

        #[derive(serde::Deserialize)]
        struct DnsAnswer {
            data: String,
        }

        let agent = ureq::Agent::new_with_config(
            Config::builder()
                .timeout_global(Some(Duration::from_secs(2)))
                .max_redirects(0)
                .build(),
        );
        let mut addresses = self.empty();
        for record_type in ["A", "AAAA"] {
            let result = agent
                .get("https://cloudflare-dns.com/dns-query")
                .header("Accept", "application/dns-json")
                .query("name", &self.0)
                .query("type", record_type)
                .call();
            if let Ok(mut response) = result
                && let Ok(dns) = serde_json::from_reader::<_, DnsResponse>(
                    response.body_mut().with_config().limit(4096).reader(),
                )
            {
                for ip in dns
                    .answers
                    .into_iter()
                    .filter_map(|answer| answer.data.parse::<IpAddr>().ok())
                {
                    let _ = addresses.try_push(SocketAddr::new(ip, 443));
                }
            }
        }
        if addresses.is_empty() {
            system_result
        } else {
            Ok(addresses)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_only_loopback_http_origins_to_cloudflared() {
        for (url, authority) in [
            ("http://localhost:5173/path", "localhost:5173"),
            ("http://127.0.0.1:5173", "127.0.0.1:5173"),
            ("http://0.0.0.0:8080", "127.0.0.1:8080"),
            ("http://[::1]:5173", "[::1]:5173"),
        ] {
            assert_eq!(
                local_origin(url),
                Some((format!("http://{authority}"), authority.into()))
            );
        }
        for url in [
            "http://example.com",
            "https://localhost",
            "http://a:b@localhost",
            "http://localhost:0",
        ] {
            assert_eq!(local_origin(url), None);
        }
    }

    #[test]
    fn accepts_only_cloudflare_quick_tunnel_hostnames() {
        assert_eq!(
            quick_tunnel_host("INF |  https://some-random-words.trycloudflare.com  |"),
            Some("some-random-words.trycloudflare.com")
        );
        for line in [
            "https://www.cloudflare.com/website-terms/",
            "https://fake.trycloudflare.com.example.com",
            "https://user@fake.trycloudflare.com",
            "https://trycloudflare.com",
        ] {
            assert_eq!(quick_tunnel_host(line), None);
        }
    }
}
