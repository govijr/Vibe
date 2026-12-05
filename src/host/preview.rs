//! Vibe Host publishes preview URLs while the owning client keeps a lease.
use std::{
    collections::HashMap,
    io::{self, Read},
    os::unix::net::UnixStream,
    path::Path,
    sync::{Mutex, OnceLock, mpsc},
    time::Duration,
};

use serde_json::{Value, json};

use super::{ipc, project::Project};
use crate::{
    automation::protocol,
    share::{Event, TunnelHandle},
};

struct Preview {
    project: String,
    name: String,
    url: String,
}

fn previews() -> &'static Mutex<HashMap<String, Preview>> {
    static PREVIEWS: OnceLock<Mutex<HashMap<String, Preview>>> = OnceLock::new();
    PREVIEWS.get_or_init(Default::default)
}

/// The shared previews, for noticing when one starts or stops.
pub(super) fn signature() -> Vec<(String, String)> {
    let mut all: Vec<_> = previews()
        .lock()
        .unwrap()
        .values()
        .map(|preview| (preview.project.clone(), preview.url.clone()))
        .collect();
    all.sort();
    all
}

pub(super) fn list(project: &str) -> Value {
    json!(
        previews()
            .lock()
            .unwrap()
            .values()
            .filter(|preview| preview.project == project)
            .map(|preview| json!({"name": preview.name, "share_url": preview.url}))
            .collect::<Vec<_>>()
    )
}

pub(super) fn serve(mut socket: UnixStream, exe: &Path, url: &str, cwd: &Path) -> io::Result<()> {
    let project = Project::open(cwd).map_err(io::Error::other)?;
    let mut tunnel = match TunnelHandle::start(exe, url) {
        Ok(tunnel) => tunnel,
        Err(error) => return protocol::write_line(&mut socket, &json!({"error": error})),
    };
    protocol::write_line(&mut socket, &json!({"ready": true}))?;
    socket.set_read_timeout(Some(Duration::from_millis(150)))?;
    let id = super::identifier();
    let result = loop {
        match socket.read(&mut [0]) {
            Ok(_) => break Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => break Err(error),
        }
        match tunnel.poll() {
            Some(Event::Ready(url)) => {
                previews().lock().unwrap().insert(
                    id.clone(),
                    Preview {
                        project: project.id.clone(),
                        name: project
                            .root
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                        url: url.clone(),
                    },
                );
                if let Err(error) = protocol::write_line(&mut socket, &json!({"url": url})) {
                    break Err(error);
                }
            }
            Some(Event::Failed(error)) => {
                break protocol::write_line(&mut socket, &json!({"error": error}));
            }
            None => {}
        }
    };
    previews().lock().unwrap().remove(&id);
    result
}

pub(crate) struct Client {
    socket: UnixStream,
    events: mpsc::Receiver<Event>,
}

impl Client {
    pub(crate) fn start(exe: &Path, url: &str, cwd: &Path) -> Result<Self, String> {
        let (socket, mut reader) =
            ipc::open_preview(exe, url, cwd).map_err(|error| error.to_string())?;
        let (send, events) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(line)) = protocol::read_line(&mut reader) {
                let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if let Some(error) = value["error"].as_str() {
                    let _ = send.send(Event::Failed(error.into()));
                    return;
                }
                if let Some(url) = value["url"].as_str() {
                    if send.send(Event::Ready(url.into())).is_err() {
                        return;
                    }
                }
            }
            let _ = send.send(Event::Failed("The preview host disconnected.".into()));
        });
        Ok(Self { socket, events })
    }

    pub(crate) fn poll(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}
