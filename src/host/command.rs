//! Captured subprocesses for same-user desktop operations.
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::Stdio,
};

#[cfg(not(test))]
use std::process::{Command, ExitStatus, Output};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Spec {
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, Option<OsString>)>,
    cwd: Option<PathBuf>,
    input_size: Option<usize>,
}

#[cfg(not(test))]
pub(crate) fn output(command: &Command, input: Option<&[u8]>) -> io::Result<Output> {
    use std::time::Duration;

    let spec = Spec {
        program: command.get_program().to_owned(),
        args: command.get_args().map(ToOwned::to_owned).collect(),
        env: command
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(ToOwned::to_owned)))
            .collect(),
        cwd: command.get_current_dir().map(ToOwned::to_owned),
        input_size: input.map(<[u8]>::len),
    };
    let bytes = super::workspace::call(
        super::workspace::Request::Command(spec),
        input.unwrap_or_default(),
        Duration::from_secs(90),
    )?;
    let head = bytes
        .get(..8)
        .ok_or_else(|| io::Error::other("Invalid command reply."))?;
    let status = ExitStatus::from_raw(i32::from_le_bytes(head[..4].try_into().unwrap()));
    let stdout_len = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
    let payload = &bytes[8..];
    let (stdout, stderr) = payload
        .split_at_checked(stdout_len)
        .ok_or_else(|| io::Error::other("Invalid command output length."))?;
    Ok(Output {
        status,
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
    })
}

pub(super) fn execute(spec: Spec, mut reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut command = crate::platform::background_command(spec.program);
    command.args(spec.args);
    if let Some(cwd) = spec.cwd {
        command.current_dir(cwd);
    }
    for (key, value) in spec.env {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    let output = match spec.input_size {
        None => command.output()?,
        Some(size) if size <= limit => {
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes)?;
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let mut stdin = child.stdin.take().expect("configured pipe");
            let writer = std::thread::spawn(move || stdin.write_all(&bytes));
            let output = child.wait_with_output();
            let written = writer
                .join()
                .map_err(|_| io::Error::other("Could not write command input."))?;
            let output = output?;
            if output.status.success() {
                written?;
            }
            output
        }
        Some(_) => return Err(io::Error::other("Command input is too large.")),
    };
    if output.stdout.len().saturating_add(output.stderr.len()) > limit.saturating_sub(8) {
        return Err(io::Error::other("Command output is too large."));
    }
    let mut reply = Vec::with_capacity(8 + output.stdout.len() + output.stderr.len());
    reply.extend(output.status.into_raw().to_le_bytes());
    reply.extend((output.stdout.len() as u32).to_le_bytes());
    reply.extend(output.stdout);
    reply.extend(output.stderr);
    Ok(reply)
}
