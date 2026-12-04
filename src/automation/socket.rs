use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use serde_json::Value;

use super::{Outcome, Request, Result, protocol};

const TIMEOUT: Duration = Duration::from_secs(65);
const MAX_CLIENTS: usize = 16;

pub(super) fn path() -> PathBuf {
    PathBuf::from(format!(
        "/tmp/vibe-{}/control.sock",
        rustix::process::getuid().as_raw()
    ))
}

pub(super) struct Server(PathBuf);

impl Server {
    pub(super) fn remove_socket(&self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn listen(tx: async_channel::Sender<Request>) -> io::Result<Server> {
    let path = path();
    let dir = path.parent().unwrap();
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    check_directory(dir)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("control.lock"))?;
    lock.try_lock()
        .map_err(|e| io::Error::other(format!("Could not acquire the automation lock: {e}")))?;
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new()
        .name("vibe-control".into())
        .spawn(move || accept(listener, tx, lock))?;
    Ok(Server(path))
}

fn accept(listener: UnixListener, tx: async_channel::Sender<Request>, _lock: File) {
    let clients = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
            continue;
        }
        clients.fetch_add(1, Ordering::Relaxed);
        let client = Client(clients.clone());
        let tx = tx.clone();
        let _ = std::thread::Builder::new()
            .name("vibe-control-client".into())
            .spawn(move || {
                let _client = client;
                let _ = serve(stream, tx);
            });
    }
}

struct Client(Arc<AtomicUsize>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn serve(mut stream: UnixStream, tx: async_channel::Sender<Request>) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    while let Some(line) = protocol::read_line(&mut reader)? {
        if let Some(reply) =
            protocol::socket_message(&line, |method, params| invoke(&tx, method, params))
        {
            protocol::write_line(&mut stream, &reply)?;
        }
    }
    Ok(())
}

fn invoke(tx: &async_channel::Sender<Request>, method: &str, params: Value) -> Result<Value> {
    let (reply, rx) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    tx.try_send(Request {
        method: method.into(),
        params,
        reply,
        cancelled: cancelled.clone(),
    })
    .map_err(|_| "Vibe's automation queue is unavailable or busy.")?;
    let result = (|| {
        let outcome = rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .map_err(|e| format!("Vibe did not answer: {e}"))??;
        match outcome {
            Outcome::Value(value) => Ok(value),
            Outcome::Tool(rx) => rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|e| format!("Tool did not finish: {e}"))?
                .map(|text| serde_json::json!({"text": text})),
            Outcome::Pending(rx) => rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|e| format!("Operation did not finish: {e}"))?,
        }
    })();
    cancelled.store(true, Ordering::Release);
    crate::wake::poke();
    result
}

pub(crate) fn call(method: &str, params: Value) -> Result<Value> {
    call_with_timeout(method, params, TIMEOUT)
}

fn call_with_timeout(method: &str, params: Value, timeout: Duration) -> Result<Value> {
    let path = path();
    let mut stream = check_directory(path.parent().unwrap())
        .and_then(|()| UnixStream::connect(path))
        .map_err(|e| format!("Could not connect to Vibe ({e}). Start Vibe with --automation."))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    protocol::write_line(
        &mut stream,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": method, "params": params
        }),
    )
    .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let line = protocol::read_line(&mut BufReader::new(stream))
        .map_err(|e| e.to_string())?
        .ok_or("Vibe closed the connection.")?;
    let reply: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
    if let Some(message) = reply["error"]["message"].as_str() {
        return Err(message.to_string());
    }
    reply
        .get("result")
        .cloned()
        .ok_or_else(|| "Invalid Vibe response".into())
}

fn check_directory(dir: &std::path::Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::getuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other(
            "The automation directory must be private and owned by the current user.",
        ));
    }
    Ok(())
}
