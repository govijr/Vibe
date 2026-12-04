//! Same-user workspace calls. The bearer API has its own project-scoped
//! methods and cannot invoke these absolute-path operations.
use std::{
    io::{self, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use serde::{Deserialize, Serialize};
#[cfg(not(test))]
use serde_json::Value;
use serde_json::json;

use crate::{automation::protocol, workbench::FileChange};

#[cfg(not(test))]
use super::ipc;

const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) enum Request {
    Command(super::command::Spec),
    Read {
        path: PathBuf,
        limit: Option<usize>,
    },
    Write {
        path: PathBuf,
        before: usize,
        after: usize,
    },
    Entries {
        root: PathBuf,
    },
    Change {
        root: PathBuf,
        change: FileChange,
    },
    Git {
        root: PathBuf,
        args: Vec<String>,
        #[serde(default)]
        env: Vec<(String, PathBuf)>,
    },
    Ssh {
        cwd: PathBuf,
        profile: String,
        command: String,
        timeout_ms: u64,
    },
}

#[cfg(not(test))]
pub(crate) fn call(request: Request, input: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
    let mut socket = ipc::connect_host()?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    protocol::write_line(&mut socket, &json!({"workspace": request}))?;
    socket.write_all(input)?;
    socket.shutdown(std::net::Shutdown::Write)?;
    let mut reader = BufReader::new(socket);
    let line = protocol::read_line(&mut reader)?
        .ok_or_else(|| io::Error::other("Vibe Host closed without a workspace reply."))?;
    let reply: Value = serde_json::from_slice(&line)?;
    if let Some(error) = reply["error"].as_str() {
        return Err(io::Error::other(error));
    }
    let size = reply["bytes"]
        .as_u64()
        .filter(|bytes| *bytes <= LIMIT as u64)
        .ok_or_else(|| io::Error::other("Invalid workspace reply."))?;
    let mut bytes = vec![0; size as usize];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(not(test))]
pub(crate) fn git(
    root: &std::path::Path,
    args: &[&str],
    env: &[(&str, &std::path::Path)],
) -> Result<String, String> {
    call(
        Request::Git {
            root: root.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: env
                .iter()
                .map(|(key, path)| ((*key).to_owned(), (*path).to_owned()))
                .collect(),
        },
        &[],
        Duration::from_secs(60),
    )
    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    .map_err(|error| error.to_string())
}

pub(super) fn serve(
    mut socket: UnixStream,
    reader: BufReader<UnixStream>,
    request: Request,
) -> io::Result<()> {
    let result = operate(reader, request);
    match result {
        Ok(bytes) if bytes.len() <= LIMIT => {
            protocol::write_line(&mut socket, &json!({"bytes": bytes.len()}))?;
            socket.write_all(&bytes)
        }
        Ok(_) => protocol::write_line(
            &mut socket,
            &json!({"error": "Workspace reply is too large."}),
        ),
        Err(error) => protocol::write_line(&mut socket, &json!({"error": error})),
    }
}

fn operate(mut reader: BufReader<UnixStream>, request: Request) -> Result<Vec<u8>, String> {
    static EDITS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let error = |error: io::Error| error.to_string();
    match request {
        Request::Command(spec) => super::command::execute(spec, reader, LIMIT).map_err(error),
        Request::Read { path, limit } => {
            let file = std::fs::File::open(path).map_err(error)?;
            if !file.metadata().map_err(error)?.is_file() {
                return Err("Expected a regular file.".into());
            }
            let limit = limit.unwrap_or(LIMIT + 1).min(LIMIT + 1);
            let mut bytes = Vec::new();
            file.take(limit as u64)
                .read_to_end(&mut bytes)
                .map_err(error)?;
            Ok(bytes)
        }
        Request::Write {
            path,
            before,
            after,
        } => {
            let size = before
                .checked_add(after)
                .filter(|bytes| *bytes <= LIMIT)
                .ok_or("Editor update is too large.")?;
            let mut body = vec![0; size];
            reader.read_exact(&mut body).map_err(error)?;
            let saved =
                crate::workbench::fs::write_local_file(&path, &body[..before], &body[before..])
                    .map_err(error)?;
            Ok(vec![u8::from(saved)])
        }
        Request::Entries { root } => {
            serde_json::to_vec(&crate::compose::list_project_entries(&root, true))
                .map_err(|error| error.to_string())
        }
        Request::Change { root, change } => {
            let _edit = EDITS.lock().unwrap();
            crate::workbench::fs::Directory {
                path: root,
                host: None,
            }
            .change_local(&change)?;
            Ok(Vec::new())
        }
        Request::Git { root, args, env } => {
            let args = args.iter().map(String::as_str).collect::<Vec<_>>();
            crate::workbench::git::git_local_with_env(&root, &args, &env).map(String::into_bytes)
        }
        Request::Ssh {
            cwd,
            profile,
            command,
            timeout_ms,
        } => {
            let host = crate::remote::Host::parse(&profile)?;
            let mut input = Vec::new();
            reader
                .take((LIMIT + 1) as u64)
                .read_to_end(&mut input)
                .map_err(error)?;
            if input.len() > LIMIT {
                return Err("SSH input is too large.".into());
            }
            host.output_within(
                &crate::remote::in_folder(&cwd, &command),
                (!input.is_empty()).then_some(input),
                Duration::from_millis(timeout_ms.min(120_000)),
                None,
            )
        }
    }
}
