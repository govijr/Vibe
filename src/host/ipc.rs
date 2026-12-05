//! Same-user desktop connection to the agent process hosted by Vibe.
use std::{
    fs::OpenOptions,
    io::{self, BufReader},
    os::unix::{
        fs::OpenOptionsExt,
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    acp::{Acp, Incoming},
    automation::protocol,
};

#[derive(Serialize, Deserialize)]
pub(crate) enum Launch {
    Local {
        agent: String,
        program: PathBuf,
        args: Vec<String>,
        env: Vec<(String, String)>,
        cwd: PathBuf,
    },
    Remote {
        profile: String,
        agent: String,
        cwd: PathBuf,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Request {
    Call {
        control: Value,
    },
    Transcript {
        transcript: Transcript,
    },
    Preview {
        preview: Preview,
    },
    Workspace {
        workspace: super::workspace::Request,
    },
    Launch(Launch),
}

#[derive(Serialize, Deserialize)]
struct Transcript {
    session: String,
    markdown: String,
}

#[derive(Serialize, Deserialize)]
struct Preview {
    executable: PathBuf,
    url: String,
    cwd: PathBuf,
}

pub(crate) fn save_transcript(session: String, markdown: String) -> io::Result<()> {
    let mut stream = connect_host()?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    protocol::write_line(
        &mut stream,
        &serde_json::to_value(Request::Transcript {
            transcript: Transcript { session, markdown },
        })?,
    )?;
    let line = protocol::read_line(&mut BufReader::new(stream))?
        .ok_or_else(|| io::Error::other("Vibe Host closed without saving the transcript."))?;
    let reply: Value = serde_json::from_slice(&line)?;
    if let Some(error) = reply["error"].as_str() {
        return Err(io::Error::other(error));
    }
    Ok(())
}

pub(crate) fn open_preview(
    executable: &Path,
    url: &str,
    cwd: &Path,
) -> io::Result<(UnixStream, BufReader<UnixStream>)> {
    let mut stream = connect_host()?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    protocol::write_line(
        &mut stream,
        &serde_json::to_value(Request::Preview {
            preview: Preview {
                executable: executable.to_owned(),
                url: url.into(),
                cwd: cwd.to_owned(),
            },
        })?,
    )?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let line = protocol::read_line(&mut reader)?
        .ok_or_else(|| io::Error::other("Preview host disconnected."))?;
    let reply: Value = serde_json::from_slice(&line)?;
    if let Some(error) = reply["error"].as_str() {
        return Err(io::Error::other(error));
    }
    stream.set_read_timeout(None)?;
    Ok((stream, reader))
}

pub(super) fn call(params: Value) -> super::Result<Value> {
    let stream = connect_host().map_err(|error| error.to_string())?;
    control(stream, params, Duration::from_secs(20))
}

/// One control call on an open host connection.
fn control(mut stream: UnixStream, params: Value, timeout: Duration) -> super::Result<Value> {
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    protocol::write_line(&mut stream, &json!({"control": params}))
        .map_err(|error| error.to_string())?;
    let reply = protocol::read_line(&mut BufReader::new(stream))
        .map_err(|error| error.to_string())?
        .ok_or("Vibe Host closed without replying.")?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    if let Some(error) = reply["error"].as_str() {
        return Err(error.into());
    }
    reply
        .get("result")
        .cloned()
        .ok_or_else(|| "Invalid Vibe Host reply.".into())
}

/// A host the desktop started from another build speaks a protocol this
/// build may not. Ask it to exit so the next connection starts this build.
/// A host someone started by hand is left alone.
fn retire_stale_host(path: &Path) {
    let Ok(stream) = UnixStream::connect(path) else {
        return;
    };
    let info = match control(stream, json!({"method": "host.info"}), Duration::from_secs(3)) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("vibe: Vibe Host did not report its build ({error}). Quit it to pick up this version.");
            return;
        }
    };
    if info["build"].as_str() == Some(super::build_id()) {
        return;
    }
    if info["managed"] != true {
        eprintln!("vibe: the running Vibe Host is from another build. Restart it to pick up this version.");
        return;
    }
    if let Err(error) = stop_host(path) {
        eprintln!("vibe: could not stop the old Vibe Host: {error}");
    }
}

/// Ask the host to exit and wait for its socket to go quiet.
fn stop_host(path: &Path) -> super::Result<()> {
    let Ok(stream) = UnixStream::connect(path) else {
        return Ok(());
    };
    control(stream, json!({"method": "host.shutdown"}), Duration::from_secs(3))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(path).is_ok() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn socket(dir: &Path) -> PathBuf {
    dir.join("agent-v1.sock")
}

pub(crate) fn connect(launch: Launch) -> io::Result<(UnixStream, BufReader<UnixStream>)> {
    let mut stream = connect_host()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    protocol::write_line(&mut stream, &serde_json::to_value(launch)?)?;
    let mut incoming = BufReader::new(stream.try_clone()?);
    let reply = protocol::read_line(&mut incoming)?
        .ok_or_else(|| io::Error::other("Vibe Host closed during agent launch."))?;
    let value: Value = serde_json::from_slice(&reply)?;
    if value["ready"] != true {
        return Err(io::Error::other(
            value["error"]
                .as_str()
                .unwrap_or("Vibe Host could not start the agent."),
        ));
    }
    stream.set_read_timeout(None)?;
    // ACP messages only take this socket. Browser and terminal capabilities
    // are requested independently by the attached desktop client.
    Ok((stream, incoming))
}

pub(crate) fn connect_host() -> io::Result<UnixStream> {
    let dir = super::host_dir().map_err(io::Error::other)?;
    let path = socket(&dir);
    static CHECKED: OnceLock<()> = OnceLock::new();
    CHECKED.get_or_init(|| retire_stale_host(&path));
    if let Ok(stream) = UnixStream::connect(&path) {
        return Ok(stream);
    }
    static START: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    let _start = START.get_or_init(Default::default).lock().unwrap();
    if let Ok(stream) = UnixStream::connect(&path) {
        return Ok(stream);
    }
    // A host never starts another host: that chain would exhaust processes.
    if super::in_host() {
        return Err(io::Error::other("Vibe Host can't start another host."));
    }
    let exe = super::launch_exe()?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("desktop-host.log"))?;
    let mut child = Command::new(exe)
        .args(["host", "serve", "--local"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Ok(stream) = UnixStream::connect(&path) {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(stream);
        }
        if child.try_wait()?.is_some() || Instant::now() >= deadline {
            return Err(io::Error::other(format!(
                "Vibe Host did not start. See {}.",
                dir.join("desktop-host.log").display()
            )));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub(super) fn listen(dir: &Path, state: Arc<Mutex<super::State>>) -> io::Result<()> {
    // The process-wide host lock is held before binding this path.
    let path = socket(dir);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(path)?;
    thread::spawn(move || {
        let active = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming().flatten() {
            if active.load(Ordering::Acquire) >= 128 {
                let _ = protocol::write_line(
                    &mut &stream,
                    &json!({"error": "Vibe Host has reached its connection limit."}),
                );
                continue;
            }
            active.fetch_add(1, Ordering::AcqRel);
            let active = active.clone();
            let state = state.clone();
            thread::spawn(move || {
                let _ = serve(stream, state);
                active.fetch_sub(1, Ordering::AcqRel);
            });
        }
    });
    Ok(())
}

fn serve(mut stream: UnixStream, state: Arc<Mutex<super::State>>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(line) = protocol::read_line(&mut reader)? else {
        return Ok(());
    };
    let launch = match serde_json::from_slice::<Request>(&line)? {
        Request::Call { control } => {
            let result = match super::call(&state, super::LOCAL, &control) {
                Ok(result) => json!({"result": result}),
                Err(error) => json!({"error": error}),
            };
            return protocol::write_line(&mut stream, &result);
        }
        Request::Transcript { transcript } => {
            let result = (|| {
                let dir = crate::compose::chats_dir()
                    .ok_or_else(|| io::Error::other("No chat directory."))?;
                std::fs::create_dir_all(&dir)?;
                let name = crate::compose::chat_file_name(&transcript.session);
                super::project::save_text(&dir.join(name), &transcript.markdown)
            })();
            let reply = match result {
                Ok(()) => json!({"result": true}),
                Err(error) => json!({"error": error.to_string()}),
            };
            return protocol::write_line(&mut stream, &reply);
        }
        Request::Preview { preview } => {
            return super::preview::serve(stream, &preview.executable, &preview.url, &preview.cwd);
        }
        Request::Workspace { workspace } => {
            return super::workspace::serve(stream, reader, workspace);
        }
        Request::Launch(launch) => launch,
    };
    let (commands, control) = std::sync::mpsc::sync_channel(16);
    let journal = match &launch {
        Launch::Local { agent, cwd, .. } => {
            super::journal::Journal::new(state, agent.clone(), cwd, None, commands)
        }
        Launch::Remote {
            agent,
            cwd,
            profile,
        } => super::journal::Journal::new(state, agent.clone(), cwd, Some(profile), commands),
    };
    let opened = match launch {
        Launch::Local {
            program,
            args,
            env,
            cwd,
            ..
        } => Acp::spawn(&program, &args, &env, &cwd),
        Launch::Remote {
            profile,
            agent,
            cwd,
        } => crate::remote::Host::parse(&profile)
            .and_then(|host| {
                let agent = crate::acp::Agent::from_id(&agent).ok_or("Agent is unavailable.")?;
                Acp::spawn_remote(&host, &agent, &cwd)
            })
            .map_err(io::Error::other),
    };
    let mut acp = match opened {
        Ok(acp) => acp,
        Err(error) => {
            return protocol::write_line(&mut stream, &json!({"error": error.to_string()}));
        }
    };
    protocol::write_line(&mut stream, &json!({"ready": true}))?;
    stream.set_read_timeout(None)?;
    let (input, receive) = std::sync::mpsc::sync_channel::<Value>(64);
    thread::spawn(move || {
        while let Ok(Some(line)) = protocol::read_line(&mut reader) {
            let Ok(message) = serde_json::from_slice(&line) else {
                break;
            };
            if input.send(message).is_err() {
                break;
            }
        }
    });
    let result = relay(&mut stream, &mut acp, receive, journal, control);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    result
}

/// Desktop clients with a live agent connection, for `desktop.status`.
pub(super) static DESKTOPS: AtomicUsize = AtomicUsize::new(0);

struct Attached;

impl Attached {
    fn new() -> Self {
        DESKTOPS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        DESKTOPS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn relay(
    stream: &mut UnixStream,
    acp: &mut Acp,
    input: std::sync::mpsc::Receiver<Value>,
    mut journal: super::journal::Journal,
    control: std::sync::mpsc::Receiver<super::journal::Command>,
) -> io::Result<()> {
    use std::sync::mpsc::RecvTimeoutError;
    let mut installing = false;
    let mut host_id: u64 = 1 << 52;
    let mut detached = None;
    let mut requests = std::collections::HashMap::<String, (Value, bool)>::new();
    let mut desktop = Some(Attached::new());
    loop {
        while let Ok(command) = control.try_recv() {
            use super::journal::Command;
            match command {
                Command::Prompt(text, extra) if !journal.running() => {
                    host_id += 1;
                    let session = journal.session().map(str::to_owned);
                    let request = json!({"jsonrpc":"2.0","id":host_id,"method":"session/prompt",
                        "params":{"sessionId":session,"prompt":[{"type":"text","text":text}]}});
                    // The journal records what was typed; the agent also gets the attachments.
                    journal.request(&request);
                    let mut request = request;
                    if !extra.is_empty() {
                        request["params"]["prompt"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"type":"text","text":extra.trim_start()}));
                    }
                    let notice = json!({"jsonrpc":"2.0","method":"vibe/host_prompt",
                        "params":{"sessionId":session,"requestId":host_id,"text":text}});
                    if detached.is_none()
                        && protocol::write_line(stream, &json!({"message": notice})).is_err()
                    {
                        detached = Some(Instant::now());
                    }
                    acp.send(request);
                }
                Command::Prompt(..) => journal.rejected_prompt(),
                Command::Stop => {
                    acp.notify("session/cancel", json!({"sessionId":journal.session()}))
                }
                Command::Approve(id, option) if requests.remove(&id.to_string()).is_some() => {
                    acp.respond(
                        id.clone(),
                        json!({"outcome":{"outcome":"selected","optionId":option}}),
                    );
                    journal.resolved(&id);
                    let notice = json!({"jsonrpc":"2.0","method":"vibe/host_approval","params":{"requestId":id,"option":option}});
                    if detached.is_none()
                        && protocol::write_line(stream, &json!({"message": notice})).is_err()
                    {
                        detached = Some(Instant::now());
                    }
                }
                Command::Approve(_, _) => {}
            }
        }
        if detached.is_none() {
            match input.recv_timeout(Duration::from_millis(20)) {
                Ok(message) => {
                    if let Some(request) = message.get("conversation") {
                        if !journal.may_open(request)
                            || (request["method"] == "session/prompt" && journal.running())
                        {
                            let error = json!({"jsonrpc":"2.0", "id": request["id"], "error":{"code":-32001,"message":"That conversation is already active in Vibe Host."}});
                            if protocol::write_line(stream, &json!({"message": error})).is_err() {
                                detached = Some(Instant::now());
                            }
                        } else {
                            journal.request(request);
                            acp.send(request.clone());
                        }
                    } else {
                        if message["method"].is_null() {
                            if let Some(id) = message.get("id") {
                                if requests.remove(&id.to_string()).is_none() {
                                    continue;
                                }
                                journal.resolved(id);
                            }
                        }
                        acp.send(message);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => detached = Some(Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        } else {
            thread::sleep(Duration::from_millis(20));
        }
        let updated = acp.installing();
        if updated != installing && detached.is_none() {
            installing = updated;
            if protocol::write_line(stream, &json!({"installing": installing})).is_err() {
                detached = Some(Instant::now());
            }
        }
        for event in acp.drain() {
            match event {
                Incoming::Message(message) => {
                    journal.receive(&message);
                    if detached.is_none()
                        && protocol::write_line(stream, &json!({"message": message})).is_err()
                    {
                        detached = Some(Instant::now());
                    }
                    if message["method"].is_string() {
                        if let Some(id) = message.get("id") {
                            requests.insert(
                                id.to_string(),
                                (
                                    id.clone(),
                                    message["method"] == "session/request_permission",
                                ),
                            );
                        }
                    }
                }
                Incoming::Closed(why) => {
                    let code = acp.exit_code();
                    let stderr = acp.stderr_tail(6);
                    return protocol::write_line(
                        stream,
                        &json!({"closed": why, "code": code, "stderr": stderr}),
                    );
                }
            }
        }
        if detached.is_some() {
            desktop.take();
            // A phone can still answer permissions through the host's
            // journal. Anything else needs the desktop's native tools.
            requests.retain(|_, (id, permission)| {
                if !*permission {
                    acp.respond_error(id.clone(), -32000, "The desktop client detached.");
                }
                *permission
            });
        }
        if detached.is_some_and(|since| {
            !journal.running() || since.elapsed() >= Duration::from_secs(30 * 60)
        }) {
            return Ok(());
        }
    }
}
