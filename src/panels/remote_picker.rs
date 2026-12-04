//! Picking a remote host and folder, from saved hosts and the tailnet.

use super::*;

impl Gx {
    pub fn open_remote_hosts(&mut self, cx: &mut Context<Self>) {
        self.show_remote_hosts(false, cx);
    }

    pub fn show_remote_hosts(&mut self, select_machine: bool, cx: &mut Context<Self>) {
        self.remote.select_machine = select_machine;
        self.remote.message = None;
        match remote::load_hosts() {
            Ok(hosts) => {
                self.remote.hosts = hosts;
                self.remote.profile_error = None;
            }
            Err(error) => {
                self.remote.hosts.clear();
                self.remote.profile_error = Some(error);
            }
        }
        self.open_palette(PaletteMode::RemoteHosts, "");
        self.refresh_tailnet(cx);
        cx.notify();
    }

    pub fn open_remote_folder_input(&mut self, host: remote::Host) {
        self.remote.folder_request += 1;
        self.remote.resolving_folder = false;
        self.remote.login = None;
        self.remote.message = None;
        self.open_palette(PaletteMode::RemoteFolder { host }, "");
    }

    pub(super) fn select_remote_host(&mut self, host: remote::Host, cx: &mut Context<Self>) -> Result<(), String> {
        if self.remote.select_machine {
            self.palette = None;
            cx.emit(crate::shell::ShellEvent::SelectMachine(host));
            Ok(())
        } else {
            self.connect_remote(host)
        }
    }

    pub(super) fn resolve_remote_folder(&mut self, host: remote::Host, cx: &mut Context<Self>) {
        if self.remote.resolving_folder {
            return;
        }
        let text = self.query.text.trim();
        let path = std::path::PathBuf::from(if text.is_empty() { "~" } else { text });
        self.remote.message = None;
        self.remote.resolving_folder = true;
        let request = self.remote.folder_request;
        cx.spawn(async move |this, cx| {
            let (remote, typed) = (host.clone(), path.clone());
            let result = cx.background_executor().spawn(async move { remote::resolve_folder(&remote, &typed) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.remote.folder_request != request {
                    return;
                }
                this.remote.resolving_folder = false;
                // The palette can be dismissed while the connection is being checked.
                if !matches!(this.palette.as_ref().map(|p| &p.mode), Some(PaletteMode::RemoteFolder { host: current }) if *current == host) {
                    return;
                }
                match result {
                    Ok(path) => {
                        this.palette = None;
                        cx.emit(crate::shell::ShellEvent::OpenRemoteFolder(host, path));
                    }
                    Err(error) if cfg!(unix) && remote::needs_login(&error) => this.sign_in_first(host, path, error),
                    Err(error) => this.remote.message = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    /// SSH wants a host key confirmed or a password, which background
    /// commands can't ask for. Open an SSH terminal for that: once it has
    /// connected, Vibe's commands share its connection, so keep retrying the
    /// folder and open it as soon as that works.
    fn sign_in_first(&mut self, host: remote::Host, path: std::path::PathBuf, error: String) {
        match self.connect_remote(host.shell_only()) {
            Ok(()) => {
                self.palette = None;
                self.show_flash(format!("Sign in to {} in the terminal; the folder opens once you're connected.", host.target()));
                let now = Instant::now();
                self.remote.login = Some(PendingLogin {
                    host,
                    path,
                    until: now + Duration::from_secs(300),
                    next: now + Duration::from_secs(2),
                    checking: false,
                });
            }
            Err(_) => self.remote.message = Some(error),
        }
    }

    /// Retries a folder waiting on a terminal sign-in (see `sign_in_first`).
    pub(crate) fn tick_remote_login(&mut self, cx: &mut Context<Self>) -> Option<Instant> {
        let login = self.remote.login.as_mut()?;
        let now = Instant::now();
        if now >= login.until {
            self.remote.login = None;
            return None;
        }
        if login.checking || now < login.next {
            return Some(login.next);
        }
        login.checking = true;
        let (host, path) = (login.host.clone(), login.path.clone());
        cx.spawn(async move |this, cx| {
            let remote = host.clone();
            let result = cx.background_executor().spawn(async move { remote::resolve_folder(&remote, &path) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(login) = this.remote.login.as_mut().filter(|l| l.host == host) else { return };
                login.checking = false;
                login.next = Instant::now() + Duration::from_secs(2);
                match result {
                    Ok(path) => {
                        this.remote.login = None;
                        cx.emit(crate::shell::ShellEvent::OpenRemoteFolder(host, path));
                    }
                    Err(error) if remote::needs_login(&error) => {}
                    Err(error) => {
                        this.remote.login = None;
                        this.show_flash(error);
                    }
                }
                cx.notify();
            });
        }).detach();
        // Its answer pokes the tick; this is only a fallback.
        Some(now + Duration::from_secs(2))
    }

    pub(super) fn refresh_tailnet(&mut self, cx: &mut Context<Self>) {
        if self.remote.discovering {
            return;
        }
        self.remote.discovering = true;
        self.remote.discovery_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { remote::discover() }).await;
            let _ = this.update(cx, |this, cx| {
                this.remote.discovering = false;
                match result {
                    Ok(peers) => this.remote.peers = peers,
                    Err(error) => {
                        this.remote.peers.clear();
                        this.remote.discovery_error = Some(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn edit_remote_host(&mut self, index: Option<usize>, input: &str) {
        self.remote.message = None;
        self.open_palette(PaletteMode::RemoteEdit { index }, input);
        self.query.doc_end(false);
    }

    pub(super) fn update_remote_host(&mut self, index: Option<usize>, remove: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(error) = &self.remote.profile_error {
            return Err(error.clone());
        }
        let mut hosts = self.remote.hosts.clone();
        let connect = if remove {
            if let Some(index) = index {
                hosts.remove(index);
            }
            None
        } else {
            let host = remote::Host::parse(&self.query.text)?;
            if hosts.iter().enumerate().any(|(i, saved)| Some(i) != index && saved.target() == host.target()) {
                return Err("That SSH destination is already saved. Edit it from Remote Hosts.".into());
            }
            if let Some(index) = index {
                hosts[index] = host;
                None
            } else {
                hosts.push(host.clone());
                Some(host)
            }
        };
        remote::save_hosts(&hosts)?;
        self.remote.hosts = hosts;
        self.remote.message = None;
        if let Some(host) = connect {
            match self.select_remote_host(host, cx) {
                Ok(()) => self.palette = None,
                Err(error) => {
                    self.open_palette(PaletteMode::RemoteHosts, "");
                    self.remote.message = Some(error);
                }
            }
        } else {
            self.open_palette(PaletteMode::RemoteHosts, "");
        }
        Ok(())
    }

    pub(super) fn remote_entries(&self) -> Vec<Entry> {
        let mut entries = vec![Entry {
            group: "Remote Hosts", label: "Add SSH host…".into(), detail: String::new(),
            act: Act::AddHost(String::new()),
        }];
        for (index, host) in self.remote.hosts.iter().enumerate() {
            let ports = host.local_ports().map(|port| port.to_string()).collect::<Vec<_>>();
            entries.push(Entry {
                group: "Saved hosts", label: host.target(),
                detail: if ports.is_empty() { "SSH".into() } else { format!("Ports {}", ports.join(", ")) },
                act: Act::ConnectHost(index),
            });
        }
        for peer in &self.remote.peers {
            let mut saved = self.remote.hosts.iter().enumerate()
                .filter(|(_, host)| host.address == peer.host.address);
            let act = match (saved.next(), saved.next()) {
                (Some((index, _)), None) => Act::ConnectHost(index),
                _ => Act::AddHost(peer.host.target()),
            };
            entries.push(Entry {
                group: "Tailscale", label: peer.label.clone(),
                detail: if peer.online { peer.host.address.clone() } else { format!("{} · Offline", peer.host.address) },
                act,
            });
        }
        entries.push(Entry {
            group: "Tailscale",
            label: if self.remote.discovering { "Looking for devices…".into() } else { "Refresh devices".into() },
            detail: if !self.remote.discovering && self.remote.discovery_error.is_none() && self.remote.peers.is_empty() {
                "No other devices found".into()
            } else {
                String::new()
            },
            act: Act::RefreshTailnet,
        });
        entries
    }
}

