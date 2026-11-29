//! Headless Chromium, driven over the DevTools protocol (CDP).
//!
//! gx starts one Chromium per process, with its own profile under
//! ~/.gx/chromium/profile, and talks to it over a WebSocket on 127.0.0.1.
//! Every conversation gets an isolated browser context. Its tabs and sign-in
//! popups share that context, each with its own CDP target and session on
//! the connection. Pages stream their pixels as JPEG frames
//! (`Page.startScreencast`), which a decoder thread turns into gpui images;
//! clicks, keys and scrolling go back as `Input.dispatch*` events, which
//! pages see as real (trusted) input.
//!
//! The connection runs on its own thread. Answers to commands come back
//! through callbacks on that thread; events queue per session until the UI
//! thread drains them.

use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use base64::Engine;
use gpui::RenderImage;
use serde_json::{json, Value};
use tungstenite::{Message, WebSocket};

type Callback = Box<dyn FnOnce(Result<Value, String>) + Send>;

/// A page's latest picture, ready to draw.
pub struct Frame {
    pub image: Arc<RenderImage>,
}

/// One running Chromium and the connection to it.
pub struct Chrome {
    conn: Arc<Conn>,
    /// None when gx found a Chromium it started earlier still running.
    child: Mutex<Option<Child>>,
    /// The real browser's user agent, without "Headless".
    pub user_agent: String,
    /// The DevTools port on 127.0.0.1, for the DevTools frontend to connect to.
    port: u16,
}

struct Conn {
    out: Mutex<mpsc::Sender<String>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Callback>>,
    /// Events by session id; "" holds the browser's own.
    events: Mutex<HashMap<String, VecDeque<(String, Value)>>>,
    /// Page target id → its session, so target events reach their panel.
    routes: Mutex<HashMap<String, String>>,
    /// Frames waiting to be decoded, latest per session, with their ack id.
    raw_frames: Mutex<HashMap<String, (String, i64)>>,
    raw_ready: Condvar,
    frames: Mutex<HashMap<String, Frame>>,
    closed: AtomicBool,
}

impl Conn {
    fn send(&self, session: Option<&str>, method: &str, params: Value, cb: Option<Callback>) {
        if self.closed.load(Ordering::Relaxed) {
            if let Some(cb) = cb {
                cb(Err("The browser has stopped".into()));
            }
            return;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = s.into();
        }
        if let Some(cb) = cb {
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::Acquire) {
                drop(pending);
                cb(Err("The browser has stopped".into()));
                return;
            }
            pending.insert(id, cb);
        }
        let sent = self.out.lock().unwrap().send(msg.to_string());
        if sent.is_err() { self.close(); }
    }

    fn handle(&self, text: &str) {
        let Ok(mut msg) = serde_json::from_str::<Value>(text) else { return };
        if let Some(id) = msg["id"].as_u64() {
            let callback = self.pending.lock().unwrap().remove(&id);
            if let Some(cb) = callback {
                let result = match msg.get("error") {
                    Some(e) => Err(e["message"].as_str().unwrap_or("CDP error").to_string()),
                    None => Ok(msg["result"].take()),
                };
                cb(result);
            }
            return;
        }
        let Some(method) = msg["method"].as_str().map(str::to_string) else { return };
        let session = msg["sessionId"].as_str().unwrap_or_default().to_string();
        let params = msg["params"].take();
        if method == "Page.screencastFrame" {
            // Only the newest frame matters; an older one still waiting is dropped
            // (and acked, so Chromium keeps sending).
            let data = params["data"].as_str().unwrap_or_default().to_string();
            let ack = params["sessionId"].as_i64().unwrap_or_default();
            let old = self.raw_frames.lock().unwrap().insert(session.clone(), (data, ack));
            if let Some((_, old_ack)) = old {
                self.send(Some(&session), "Page.screencastFrameAck", json!({"sessionId": old_ack}), None);
            }
            self.raw_ready.notify_one();
            return;
        }
        // Target events are the browser's; route them to the page they're
        // about (or the page that opened them).
        let session = if method.starts_with("Target.") && session.is_empty() {
            let info = &params["targetInfo"];
            let routes = self.routes.lock().unwrap();
            [info["targetId"].as_str(), info["openerId"].as_str(), params["targetId"].as_str()]
                .into_iter()
                .flatten()
                .find_map(|t| routes.get(t).cloned())
                .unwrap_or_default()
        } else {
            session
        };
        let mut events = self.events.lock().unwrap();
        let q = events.entry(session).or_default();
        q.push_back((method, params));
        // Nobody drains the browser's own queue; keep it small.
        while q.len() > 500 {
            q.pop_front();
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        // Wake the writing thread so it sees `closed` and lets go of the socket.
        let _ = self.out.lock().unwrap().send(String::new());
        let pending: Vec<Callback> = self.pending.lock().unwrap().drain().map(|(_, cb)| cb).collect();
        for cb in pending {
            cb(Err("The browser has stopped".into()));
        }
        let sessions: Vec<String> = self.routes.lock().unwrap().values().cloned().collect();
        let mut events = self.events.lock().unwrap();
        for s in sessions {
            events.entry(s).or_default().push_back(("gx.closed".into(), Value::Null));
        }
        self.raw_ready.notify_all();
    }
}

/// One panel's page in the shared Chromium.
pub struct Page {
    chrome: Arc<Chrome>,
    context: Arc<BrowserContext>,
    pub target: String,
    pub session: String,
    pub frame_id: String,
}

/// Tabs opened by one conversation share storage, including their sign-in popups.
struct BrowserContext {
    conn: Arc<Conn>,
    id: String,
}

impl Drop for BrowserContext {
    fn drop(&mut self) {
        self.conn.send(None, "Target.disposeBrowserContext", json!({"browserContextId": self.id}), None);
    }
}

impl Page {
    /// Send a command to this page; `cb` gets the answer on the connection's thread.
    pub fn call(&self, method: &str, params: Value, cb: impl FnOnce(Result<Value, String>) + Send + 'static) {
        self.chrome.conn.send(Some(&self.session), method, params, Some(Box::new(cb)));
    }

    /// Send a command and don't wait for its answer.
    pub fn send(&self, method: &str, params: Value) {
        self.chrome.conn.send(Some(&self.session), method, params, None);
    }

    /// Events since the last call, oldest first.
    pub fn events(&self) -> Vec<(String, Value)> {
        self.chrome.conn.events.lock().unwrap().get_mut(&self.session).map(|q| q.drain(..).collect()).unwrap_or_default()
    }

    /// The newest decoded frame, if one arrived since the last call.
    pub fn take_frame(&self) -> Option<Frame> {
        self.chrome.conn.frames.lock().unwrap().remove(&self.session)
    }

    pub fn user_agent(&self) -> &str {
        &self.chrome.user_agent
    }

    /// A handle that can send this page commands from a CDP callback.
    pub fn handle(&self) -> PageHandle {
        PageHandle { conn: self.chrome.conn.clone(), session: self.session.clone() }
    }

    /// Where Chromium's own DevTools frontend loads, attached to this page.
    pub fn devtools_url(&self) -> String {
        format!("devtools://devtools/bundled/devtools_app.html?ws=127.0.0.1:{}/devtools/page/{}", self.chrome.port, self.target)
    }

    /// Attach a popup without changing its opener or navigating it again.
    pub fn popup(&self, target: String) -> mpsc::Receiver<Result<Page, StartError>> {
        let chrome = self.chrome.clone();
        let context = self.context.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(attach_page(chrome, context, target));
        });
        rx
    }

    /// Run a page expression and hand back its result JSON-encoded, the way
    /// the page tools expect: a JSON string of the value, or `"Error: …"`.
    pub fn eval(&self, expression: &str, cb: impl FnOnce(String) + Send + 'static) {
        let params = json!({
            "expression": format!("JSON.stringify(({expression}))"),
            "returnByValue": true,
            "userGesture": true,
        });
        self.call("Runtime.evaluate", params, move |r| {
            cb(match r {
                Ok(v) if v.get("exceptionDetails").is_some() => {
                    let d = &v["exceptionDetails"];
                    let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("the script failed");
                    Value::from(format!("Error: {text}")).to_string()
                }
                Ok(v) => v["result"]["value"].as_str().unwrap_or("null").to_string(),
                Err(e) => Value::from(format!("Error: {e}")).to_string(),
            })
        });
    }

}

/// A page's connection and session, for sending it commands from callbacks.
#[derive(Clone)]
pub struct PageHandle {
    conn: Arc<Conn>,
    session: String,
}

impl PageHandle {
    pub fn call(&self, method: &str, params: Value, cb: impl FnOnce(Result<Value, String>) + Send + 'static) {
        self.conn.send(Some(&self.session), method, params, Some(Box::new(cb)));
    }

    pub fn emit(&self, method: &str, params: Value) {
        self.conn.events.lock().unwrap().entry(self.session.clone()).or_default().push_back((method.to_string(), params));
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.chrome.conn.routes.lock().unwrap().remove(&self.target);
        self.chrome.conn.events.lock().unwrap().remove(&self.session);
        self.chrome.conn.raw_frames.lock().unwrap().remove(&self.session);
        self.chrome.conn.frames.lock().unwrap().remove(&self.session);
        self.chrome.conn.send(None, "Target.closeTarget", json!({"targetId": self.target}), None);
    }
}

static CHROME: Mutex<Option<Arc<Chrome>>> = Mutex::new(None);

/// Why a page couldn't start.
pub enum StartError {
    /// No Chromium-based browser on this machine.
    NoBrowser,
    Failed(String),
}

/// Open a new page at `url`, starting Chromium first if it isn't running
/// (drawing at `scale` device pixels per CSS pixel). Blocks; call it off the
/// UI thread.
pub fn open_page(url: &str, scale: f32) -> Result<Page, StartError> {
    let chrome = shared(scale.clamp(1., 4.))?;
    let conn = chrome.conn.clone();
    let context_id = call_blocking(&conn, None, "Target.createBrowserContext", json!({"disposeOnDetach": true}))
        .map_err(StartError::Failed)?["browserContextId"].as_str().ok_or_else(|| StartError::Failed("No browser context returned".into()))?.to_string();
    let context = Arc::new(BrowserContext { conn: conn.clone(), id: context_id });
    let target = call_blocking(&conn, None, "Target.createTarget", json!({"url": url, "browserContextId": context.id}))
        .map_err(StartError::Failed)?["targetId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    attach_page(chrome, context, target)
}

fn attach_page(chrome: Arc<Chrome>, context: Arc<BrowserContext>, target: String) -> Result<Page, StartError> {
    let conn = &chrome.conn;
    let attached = match call_blocking(conn, None, "Target.attachToTarget", json!({"targetId": target, "flatten": true})) {
        Ok(attached) => attached,
        Err(error) => {
            conn.send(None, "Target.closeTarget", json!({"targetId": target}), None);
            return Err(StartError::Failed(error));
        }
    };
    let session = attached["sessionId"].as_str().unwrap_or_default().to_string();
    conn.routes.lock().unwrap().insert(target.clone(), session.clone());
    let mut page = Page { chrome, context, target, session, frame_id: String::new() };
    // Finish attaching to the initial document before callers navigate it.
    call_blocking(&page.chrome.conn, Some(&page.session), "Page.enable", json!({})).map_err(StartError::Failed)?;
    let tree = call_blocking(&page.chrome.conn, Some(&page.session), "Page.getFrameTree", json!({})).map_err(StartError::Failed)?;
    page.frame_id = tree["frameTree"]["frame"]["id"].as_str().ok_or_else(|| StartError::Failed("The browser returned no main frame".into()))?.to_string();
    Ok(page)
}

fn shared(scale: f32) -> Result<Arc<Chrome>, StartError> {
    let mut slot = CHROME.lock().unwrap();
    if let Some(c) = slot.as_ref().filter(|c| !c.conn.closed.load(Ordering::Relaxed)) {
        return Ok(c.clone());
    }
    let exe = find_browser().ok_or(StartError::NoBrowser)?;
    let chrome = Arc::new(launch(&exe, scale).map_err(StartError::Failed)?);
    *slot = Some(chrome.clone());
    Ok(chrome)
}

/// Close Chromium; for when gx quits.
pub fn shutdown() {
    if let Some(chrome) = CHROME.lock().unwrap().take() {
        close(&chrome);
    }
}

fn call_blocking(conn: &Conn, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
    let (tx, rx) = mpsc::channel();
    conn.send(session, method, params, Some(Box::new(move |r| {
        let _ = tx.send(r);
    })));
    rx.recv_timeout(Duration::from_secs(15)).map_err(|_| format!("Chromium didn't answer {method}"))?
}

fn chromium_dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        return Some(std::env::temp_dir().join(format!("gx-browser-tests-{}", std::process::id())));
    }
    #[cfg(not(test))]
    crate::platform::gx_dir().map(|d| d.join("chromium"))
}

fn launch(exe: &Path, scale: f32) -> Result<Chrome, String> {
    let profile = chromium_dir().ok_or("No home folder for the browser profile")?.join("profile");
    std::fs::create_dir_all(&profile).map_err(|e| format!("Couldn't make {}: {e}", profile.display()))?;
    // A Chromium gx started before (if gx crashed) still owns the profile;
    // use it rather than fight over the profile lock.
    if let Ok(chrome) = connect_existing(&profile.join("DevToolsActivePort"), None) {
        return Ok(chrome);
    }
    // gx's profile keeps its secrets with a fixed key: no keychain or keyring prompts.
    // DevTools pages may connect (for Inspect); no web page can.
    spawn(
        exe,
        &profile,
        &[&format!("--force-device-scale-factor={scale}"), "--use-mock-keychain", "--password-store=basic", "--remote-allow-origins=devtools://devtools"],
    )
}

/// Start a headless Chromium on a profile folder and connect to it.
fn spawn(exe: &Path, profile: &Path, extra: &[&str]) -> Result<Chrome, String> {
    spawn_with(exe, profile, extra, true)
}

/// `headless: false` runs the full browser with no windows open, for the one
/// thing headless can't do: unlock the real profile's keys (headless uses a
/// stand-in keychain on macOS).
fn spawn_with(exe: &Path, profile: &Path, extra: &[&str], headless: bool) -> Result<Chrome, String> {
    let port_file = profile.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&port_file);
    let shell = exe.file_name().is_some_and(|n| n.to_string_lossy().contains("headless-shell"));
    let mut cmd = Command::new(exe);
    if !shell && headless {
        cmd.arg("--headless=new");
    } else if !headless {
        cmd.args(["--no-startup-window", "--silent-launch"]);
    }
    cmd.arg("--remote-debugging-port=0")
        .arg(format!("--user-data-dir={}", profile.display()))
        // Headless screencasts come at the forced scale whatever the page is
        // told, so gx passes the display's, for sharp text.
        .args(extra)
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-features=Translate,MediaRouter,OptimizationHints",
            "--hide-crash-restore-bubble",
            "about:blank",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Keep startup diagnostics visible in the integration tests.
    #[cfg(test)]
    cmd.stderr(Stdio::inherit());
    // Its own process group, so it isn't killed by a Ctrl-C meant for gx's terminal.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {}: {e}", exe.display()))?;
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(chrome) = connect_existing(&port_file, None) {
            *chrome.child.lock().unwrap() = Some(child);
            return Ok(chrome);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("{} quit at startup ({status})", exe.display()));
        }
        if Instant::now() > end {
            let _ = child.kill();
            return Err("Chromium took too long to start".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Connect to the Chromium whose DevToolsActivePort file this is.
fn connect_existing(port_file: &Path, child: Option<Child>) -> Result<Chrome, String> {
    let text = std::fs::read_to_string(port_file).map_err(|e| e.to_string())?;
    let mut lines = text.lines();
    let port: u16 = lines.next().and_then(|l| l.trim().parse().ok()).ok_or("no port yet")?;
    let path = lines.next().ok_or("no path yet")?.trim().to_string();
    let stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let write_stream = stream.try_clone().map_err(|e| e.to_string())?;
    let (ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}{path}"), stream).map_err(|e| e.to_string())?;
    // The timeout only lets the reader notice the connection closing; reads
    // no longer hold up writes.
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string())?;
    let writer = WebSocket::from_raw_socket(write_stream, tungstenite::protocol::Role::Client, None);
    let (tx, rx) = mpsc::channel::<String>();
    let conn = Arc::new(Conn {
        out: Mutex::new(tx),
        next_id: AtomicU64::new(1),
        pending: Mutex::default(),
        events: Mutex::default(),
        routes: Mutex::default(),
        raw_frames: Mutex::default(),
        raw_ready: Condvar::new(),
        frames: Mutex::default(),
        closed: AtomicBool::new(false),
    });
    let c = conn.clone();
    thread::Builder::new().name("gx-cdp".into()).spawn(move || read_loop(ws, &c)).map_err(|e| e.to_string())?;
    let c = conn.clone();
    thread::Builder::new().name("gx-cdp-write".into()).spawn(move || write_loop(writer, rx, &c)).map_err(|e| e.to_string())?;
    let c = conn.clone();
    thread::Builder::new().name("gx-cdp-frames".into()).spawn(move || decode_frames(&c)).map_err(|e| e.to_string())?;
    let version = call_blocking(&conn, None, "Browser.getVersion", json!({}))?;
    // Tell the browser about new pages, so popups can load in the panel instead.
    call_blocking(&conn, None, "Target.setDiscoverTargets", json!({"discover": true}))?;
    let user_agent = version["userAgent"].as_str().unwrap_or_default().replace("HeadlessChrome", "Chrome");
    Ok(Chrome { conn, child: Mutex::new(child), user_agent, port })
}

/// The connection's writing thread. Each command goes out as soon as it's
/// queued (clicks, keys and scrolling included), even while a big frame is
/// still arriving on the reading thread. Two WebSocket halves on one socket
/// are safe because each only does one direction; Chromium never pings, so
/// the reader never has a pong of its own to write.
fn write_loop(mut ws: WebSocket<TcpStream>, rx: mpsc::Receiver<String>, conn: &Conn) {
    while let Ok(text) = rx.recv() {
        if conn.closed.load(Ordering::Relaxed) {
            return;
        }
        if ws.write(Message::text(text)).is_err() {
            break;
        }
        // Send whatever else is already queued in the same flush.
        while let Ok(text) = rx.try_recv() {
            if ws.write(Message::text(text)).is_err() {
                conn.close();
                return;
            }
        }
        if ws.flush().is_err() {
            break;
        }
    }
    conn.close();
}

/// The connection's reading thread: hand each message to `Conn::handle`.
fn read_loop(mut ws: WebSocket<TcpStream>, conn: &Conn) {
    loop {
        if conn.closed.load(Ordering::Relaxed) {
            return;
        }
        match ws.read() {
            Ok(msg) => {
                if let Ok(text) = msg.to_text() {
                    if !text.is_empty() {
                        conn.handle(text);
                    }
                }
                if msg.is_close() {
                    conn.close();
                    return;
                }
            }
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => {
                conn.close();
                return;
            }
        }
    }
}

/// The decoder's thread: JPEG frames → BGRA images gpui can draw.
fn decode_frames(conn: &Conn) {
    loop {
        let next = {
            let mut raw = conn.raw_frames.lock().unwrap();
            loop {
                if conn.closed.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(key) = raw.keys().next().cloned() {
                    let (data, ack) = raw.remove(&key).unwrap();
                    break (key, data, ack);
                }
                raw = conn.raw_ready.wait(raw).unwrap();
            }
        };
        let (session, data, ack) = next;
        if let Some(image) = decode_jpeg(&data) {
            conn.frames.lock().unwrap().insert(session.clone(), Frame { image: Arc::new(image) });
            wake_for_frame();
        }
        // Acking last paces Chromium to how fast frames can be shown.
        conn.send(Some(&session), "Page.screencastFrameAck", json!({"sessionId": ack}), None);
    }
}

/// JPEG straight to the BGRA gpui draws, with no RGBA buffer or swizzle pass
/// in between (about 10% faster than going through `image`).
fn decode_jpeg(b64: &str) -> Option<RenderImage> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&bytes), options);
    let bgra = decoder.decode().ok()?;
    let info = decoder.info()?;
    let buffer = image::RgbaImage::from_raw(u32::from(info.width), u32::from(info.height), bgra)?;
    Some(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// Windows to wake when a frame is ready to draw, so it shows on the next
/// display refresh instead of waiting for the UI's 16 ms tick.
static FRAME_WAKERS: Mutex<Vec<async_channel::Sender<()>>> = Mutex::new(Vec::new());

/// A channel that gets a message whenever any page has a new frame. Several
/// frames before the receiver looks count as one.
pub fn frame_signal() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(1);
    FRAME_WAKERS.lock().unwrap().push(tx);
    rx
}

fn wake_for_frame() {
    FRAME_WAKERS.lock().unwrap().retain(|tx| !matches!(tx.try_send(()), Err(async_channel::TrySendError::Closed(_))));
}

// ---------- finding a browser ----------

/// A Chromium-based browser to run: $GX_CHROME, one gx downloaded, or one
/// installed on the machine.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("GX_CHROME").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = downloaded() {
        return Some(p);
    }
    installed_candidates().into_iter().find(|p| p.is_file())
}

fn installed_candidates() -> Vec<PathBuf> {
    let home = crate::platform::home_dir();
    let table: [(&str, &str, &[&str]); 5] = [
        ("Google Chrome", r"Google\Chrome\Application\chrome.exe", &["google-chrome", "google-chrome-stable"]),
        ("Microsoft Edge", r"Microsoft\Edge\Application\msedge.exe", &["microsoft-edge", "microsoft-edge-stable"]),
        ("Brave Browser", r"BraveSoftware\Brave-Browser\Application\brave.exe", &["brave-browser"]),
        ("Chromium", r"Chromium\Application\chrome.exe", &["chromium", "chromium-browser"]),
        ("Vivaldi", r"Vivaldi\Application\vivaldi.exe", &["vivaldi"]),
    ];
    let mut candidates = Vec::new();
    for (app, win, linux) in table {
        if cfg!(target_os = "macos") {
            let relative = format!("{app}.app/Contents/MacOS/{app}");
            candidates.push(PathBuf::from("/Applications").join(&relative));
            if let Some(home) = &home { candidates.push(home.join("Applications").join(&relative)); }
        } else if cfg!(windows) {
            for variable in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
                if let Some(root) = std::env::var_os(variable) { candidates.push(PathBuf::from(root).join(win)); }
            }
        } else {
            for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
                for name in linux { candidates.push(dir.join(name)); }
            }
        }
    }
    if cfg!(target_os = "linux") { candidates.push(PathBuf::from("/snap/bin/chromium")); }
    candidates
}

/// Close a Chromium gx started and wait for it to go.
fn close(chrome: &Chrome) {
    chrome.conn.send(None, "Browser.close", json!({}), None);
    if let Some(mut child) = chrome.child.lock().unwrap().take() {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Chrome for Testing's headless shell, for each platform it's built for.
fn cft_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("mac-arm64"),
        ("macos", "x86_64") => Some("mac-x64"),
        ("linux", "x86_64") => Some("linux64"),
        ("windows", "x86_64") => Some("win64"),
        ("windows", "x86") => Some("win32"),
        _ => None,
    }
}

pub fn can_download() -> bool {
    cft_platform().is_some()
}

fn shell_name() -> &'static str {
    if cfg!(windows) { "chrome-headless-shell.exe" } else { "chrome-headless-shell" }
}

fn downloaded() -> Option<PathBuf> {
    let platform = cft_platform()?;
    let p = chromium_dir()?.join("shell").join(format!("chrome-headless-shell-{platform}")).join(shell_name());
    p.is_file().then_some(p)
}

/// Download Chrome for Testing without requiring external command-line utilities.
pub fn download() -> Result<PathBuf, String> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _download = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(exe) = downloaded() { return Ok(exe); }
    let platform = cft_platform().ok_or("There's no Chromium download for this architecture; install Chromium or set GX_CHROME to its executable")?;
    let dir = chromium_dir().ok_or("No home folder to download into")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let staging = dir.join(format!("shell-download-{:x}", rand::random::<u64>()));
    std::fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let result = (|| -> Result<PathBuf, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).build().into();
        let index = agent.get("https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json")
            .call().map_err(|e| format!("Couldn't fetch browser versions: {e}"))?
            .body_mut().read_to_string().map_err(|e| e.to_string())?;
        let index: Value = serde_json::from_str(&index).map_err(|e| format!("Unexpected download index: {e}"))?;
        let url = index["channels"]["Stable"]["downloads"]["chrome-headless-shell"]
            .as_array().and_then(|list| list.iter().find(|d| d["platform"] == platform))
            .and_then(|d| d["url"].as_str())
            .ok_or("The download index has no headless shell for this platform")?;
        if !url.starts_with("https://storage.googleapis.com/") { return Err(format!("Unexpected download address {url}")); }
        let archive_path = staging.join("shell.zip");
        let mut archive = std::fs::File::create(&archive_path).map_err(|e| e.to_string())?;
        let response = agent.get(url).call().map_err(|e| format!("Couldn't download Chromium: {e}"))?;
        std::io::copy(&mut response.into_body().into_reader(), &mut archive).map_err(|e| e.to_string())?;
        drop(archive);
        let archive = std::fs::File::open(&archive_path).map_err(|e| e.to_string())?;
        zip::ZipArchive::new(archive).map_err(|e| e.to_string())?.extract(&staging).map_err(|e| format!("Couldn't extract Chromium: {e}"))?;
        std::fs::remove_file(archive_path).map_err(|e| e.to_string())?;
        let relative = PathBuf::from(format!("chrome-headless-shell-{platform}")).join(shell_name());
        let exe = staging.join(&relative);
        if !exe.is_file() { return Err("The download didn't contain the browser".into()); }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        let shell = dir.join("shell");
        if shell.exists() { std::fs::remove_dir_all(&shell).map_err(|e| e.to_string())?; }
        std::fs::rename(&staging, &shell).map_err(|e| e.to_string())?;
        Ok(shell.join(relative))
    })();
    if staging.exists() { let _ = std::fs::remove_dir_all(staging); }
    result
}

pub fn modifier_bits(m: &gpui::Modifiers) -> i64 {
    (m.alt as i64) | (m.control as i64) << 1 | (m.platform as i64) << 2 | (m.shift as i64) << 3
}

/// What CDP needs to send one key: its `key`, `code`, Windows key code
/// and the text it types (if any).
#[derive(Debug, PartialEq)]
pub struct KeyDef {
    pub key: String,
    pub code: String,
    pub vk: i64,
    pub text: Option<String>,
}

/// A named key ("Enter", "ArrowDown", "a", "F5") or gpui's names for them
/// ("enter", "down", "pageup").
pub fn key_def(name: &str, shift: bool) -> Option<KeyDef> {
    let k = |key: &str, code: &str, vk: i64, text: Option<&str>| {
        Some(KeyDef { key: key.into(), code: code.into(), vk, text: text.map(Into::into) })
    };
    match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => return k("Enter", "Enter", 13, Some("\r")),
        "tab" => return k("Tab", "Tab", 9, None),
        "backspace" => return k("Backspace", "Backspace", 8, None),
        "escape" | "esc" => return k("Escape", "Escape", 27, None),
        "space" | " " => return k(" ", "Space", 32, Some(" ")),
        "delete" => return k("Delete", "Delete", 46, None),
        "insert" => return k("Insert", "Insert", 45, None),
        "arrowleft" | "left" => return k("ArrowLeft", "ArrowLeft", 37, None),
        "arrowup" | "up" => return k("ArrowUp", "ArrowUp", 38, None),
        "arrowright" | "right" => return k("ArrowRight", "ArrowRight", 39, None),
        "arrowdown" | "down" => return k("ArrowDown", "ArrowDown", 40, None),
        "home" => return k("Home", "Home", 36, None),
        "end" => return k("End", "End", 35, None),
        "pageup" => return k("PageUp", "PageUp", 33, None),
        "pagedown" => return k("PageDown", "PageDown", 34, None),
        f if f.len() >= 2 && f.starts_with('f') && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) => {
            let n: i64 = f[1..].parse().unwrap();
            let name = format!("F{n}");
            return k(&name, &name, 111 + n, None);
        }
        _ => {}
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    Some(char_def(c, shift))
}

/// One typed character as a key press on a US layout.
pub fn char_def(c: char, shift: bool) -> KeyDef {
    const PUNCT: [(char, char, &str, i64); 11] = [
        ('-', '_', "Minus", 189),
        ('=', '+', "Equal", 187),
        ('[', '{', "BracketLeft", 219),
        (']', '}', "BracketRight", 221),
        ('\\', '|', "Backslash", 220),
        (';', ':', "Semicolon", 186),
        ('\'', '"', "Quote", 222),
        (',', '<', "Comma", 188),
        ('.', '>', "Period", 190),
        ('/', '?', "Slash", 191),
        ('`', '~', "Backquote", 192),
    ];
    const DIGITS: &str = ")!@#$%^&*(";
    let typed = if shift && c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c };
    let (code, vk) = if c.is_ascii_alphabetic() {
        (format!("Key{}", c.to_ascii_uppercase()), c.to_ascii_uppercase() as i64)
    } else if c.is_ascii_digit() {
        (format!("Digit{c}"), c as i64)
    } else if let Some(i) = DIGITS.find(c) {
        (format!("Digit{i}"), 48 + i as i64)
    } else if c == ' ' {
        ("Space".into(), 32)
    } else if let Some((_, _, code, vk)) = PUNCT.iter().find(|(a, b, _, _)| *a == c || *b == c) {
        (code.to_string(), *vk)
    } else {
        (String::new(), 0)
    };
    KeyDef { key: typed.to_string(), code, vk, text: Some(typed.to_string()) }
}

/// "Shift+Tab", "Control+a", "Meta+Enter" → modifier bits and the key.
pub fn parse_combo(combo: &str) -> Result<(i64, KeyDef), String> {
    let combo = combo.trim();
    let (mods, name) = if combo == "+" || combo.ends_with("++") {
        (combo[..combo.len() - 1].trim_end_matches('+'), "+")
    } else {
        combo.rsplit_once('+').unwrap_or(("", combo))
    };
    let name = name.trim();
    if name.is_empty() {
        return Err("give a key, e.g. Enter, Escape, ArrowDown or Shift+Tab".into());
    }
    let mut bits = 0;
    for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
        bits |= match m.to_ascii_lowercase().as_str() {
            "alt" | "option" | "opt" => 1,
            "control" | "ctrl" => 2,
            "meta" | "cmd" | "command" => 4,
            "shift" => 8,
            other => return Err(format!("unknown modifier {other:?}; use Shift, Control, Alt or Meta")),
        };
    }
    let mut def = key_def(name, bits & 8 != 0).ok_or_else(|| format!("unknown key {name:?}"))?;
    // With Control, Alt or Meta held the key is a shortcut, not typing.
    if bits & 7 != 0 {
        def.text = None;
    }
    Ok((bits, def))
}

/// The editing command a macOS shortcut stands for. Headless Chromium
/// doesn't map them itself on macOS; elsewhere Blink handles Ctrl keys.
pub fn mac_command(bits: i64, key: &str) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || bits & 4 == 0 {
        return None;
    }
    let shift = bits & 8 != 0;
    Some(match key.to_ascii_lowercase().as_str() {
        "a" => "selectAll",
        "z" if shift => "redo",
        "z" => "undo",
        "arrowleft" if shift => "moveToBeginningOfLineAndModifySelection",
        "arrowleft" => "moveToBeginningOfLine",
        "arrowright" if shift => "moveToEndOfLineAndModifySelection",
        "arrowright" => "moveToEndOfLine",
        "arrowup" => "moveToBeginningOfDocument",
        "arrowdown" => "moveToEndOfDocument",
        "backspace" => "deleteToBeginningOfLine",
        _ => return None,
    })
}

/// Send one key press (down, then up) to a page.
pub fn press(page: &Page, bits: i64, def: &KeyDef) {
    let mut down = json!({
        "type": if def.text.is_some() { "keyDown" } else { "rawKeyDown" },
        "modifiers": bits,
        "key": def.key,
        "code": def.code,
        "windowsVirtualKeyCode": def.vk,
    });
    if let Some(t) = &def.text {
        down["text"] = t.as_str().into();
        down["unmodifiedText"] = t.as_str().into();
    }
    if let Some(cmd) = mac_command(bits, &def.key) {
        down["commands"] = json!([cmd]);
    }
    page.send("Input.dispatchKeyEvent", down);
    page.send("Input.dispatchKeyEvent", json!({"type": "keyUp", "modifiers": bits, "key": def.key, "code": def.code, "windowsVirtualKeyCode": def.vk}));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames come out in gpui's byte order (BGRA), at the JPEG's size.
    #[test]
    fn frames_decode_to_bgra() {
        let pixels = image::RgbImage::from_pixel(48, 32, image::Rgb([230, 20, 10]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&pixels).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
        let image = decode_jpeg(&b64).expect("decodes");
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (48, 32));
        let bytes = image.as_bytes(0).unwrap();
        assert_eq!(bytes.len(), 48 * 32 * 4);
        let (b, g, r, a) = (bytes[0], bytes[1], bytes[2], bytes[3]);
        assert!(r > 200 && g < 50 && b < 50 && a == 255, "got b={b} g={g} r={r} a={a}");
        assert!(decode_jpeg("bm90IGEganBlZw==").is_none(), "garbage is rejected, not drawn");
    }

    #[test]
    fn combos() {
        let (bits, def) = parse_combo("Shift+Tab").unwrap();
        assert_eq!((bits, def.key.as_str(), def.vk), (8, "Tab", 9));
        let (bits, def) = parse_combo("Control+a").unwrap();
        assert_eq!((bits, def.code.as_str(), def.text), (2, "KeyA", None));
        let (_, def) = parse_combo("Enter").unwrap();
        assert_eq!(def.text.as_deref(), Some("\r"));
        let (bits, def) = parse_combo("Shift++").unwrap();
        assert_eq!((bits, def.code.as_str()), (8, "Equal"));
        assert!(parse_combo("Hyper+x").is_err());
        assert_eq!(key_def("f5", false).unwrap().vk, 116);
        assert_eq!(key_def("down", false).unwrap().key, "ArrowDown");
    }

    #[test]
    fn typed_characters() {
        assert_eq!(char_def('A', false), KeyDef { key: "A".into(), code: "KeyA".into(), vk: 65, text: Some("A".into()) });
        assert_eq!(char_def('@', false).code, "Digit2");
        assert_eq!(char_def('?', false).code, "Slash");
        assert_eq!(char_def('é', false).vk, 0);
    }
}

/// Live tests share one Chromium, so they take turns.
#[cfg(test)]
pub static LIVE_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub struct LiveBrowserTest {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
pub fn live_test() -> LiveBrowserTest {
    LiveBrowserTest { _lock: LIVE_TEST.lock().unwrap_or_else(|error| error.into_inner()) }
}

#[cfg(test)]
impl Drop for LiveBrowserTest {
    fn drop(&mut self) {
        shutdown();
        if let Some(directory) = chromium_dir() { let _ = std::fs::remove_dir_all(directory); }
    }
}

#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore = "downloads Chromium over HTTPS"]
    fn downloaded_shell_answers_cdp() {
        let _turn = live_test();
        let exe = download().expect("download and extract Chromium");
        let chrome = Arc::new(launch(&exe, 1.).expect("start the downloaded shell"));
        *CHROME.lock().unwrap() = Some(chrome.clone());
        let version = call_blocking(&chrome.conn, None, "Browser.getVersion", json!({})).unwrap();
        assert!(version["product"].as_str().is_some_and(|product| product.contains("Chrome")), "{version}");
    }

    /// Needs a Chromium on the machine: `cargo test -- --ignored live`.
    #[test]
    #[ignore]
    fn live_page_renders_and_runs_script() {
        let _turn = live_test();
        let page = match open_page("about:blank", 2.) {
            Ok(p) => p,
            Err(StartError::NoBrowser) => panic!("no Chromium found"),
            Err(StartError::Failed(e)) => panic!("{e}"),
        };
        page.send("Page.enable", json!({}));
        page.send("Emulation.setDeviceMetricsOverride", json!({"width": 400, "height": 300, "deviceScaleFactor": 2, "mobile": false}));
        page.send("Page.navigate", json!({"url": "data:text/html,<input id=i autofocus><h1>hello</h1>"}));
        page.send("Page.startScreencast", json!({"format": "jpeg", "quality": 85, "maxWidth": 8192, "maxHeight": 8192}));
        let end = Instant::now() + Duration::from_secs(10);
        let mut frame = None;
        while Instant::now() < end && (frame.is_none() || Instant::now() + Duration::from_secs(8) < end) {
            if let Some(f) = page.take_frame() {
                let s = f.image.size(0);
                println!("frame {}x{}", s.width.0, s.height.0);
                frame = Some(f);
            }
            thread::sleep(Duration::from_millis(30));
        }
        let frame = frame.expect("no frame");
        let size = frame.image.size(0);
        assert_eq!((size.width.0, size.height.0), (800, 600));
        let eval = |expression: &str| {
            let (tx, rx) = mpsc::channel();
            page.eval(expression, move |r| { let _ = tx.send(r); });
            rx.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        // Wait for focus before sending real keys, then let Chromium process
        // the asynchronous input before reading the field.
        assert_eq!(eval("document.getElementById('i').focus(), document.activeElement.id"), r#""i""#);
        for c in "Hi!".chars() {
            press(&page, 0, &char_def(c, false));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let contents = eval("[document.getElementById('i').value, document.querySelector('h1').textContent]");
            if contents == r#"["Hi!","hello"]"# {
                break;
            }
            assert!(Instant::now() < deadline, "unexpected page contents: {contents}");
            thread::sleep(Duration::from_millis(30));
        }
        println!("ua: {}", eval("navigator.userAgent"));
        drop(page);
        shutdown();
    }
}

