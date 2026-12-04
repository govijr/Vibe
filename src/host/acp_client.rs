//! Desktop-side state for the hosted ACP transport.
use std::{
    collections::VecDeque,
    io,
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde_json::Value;

use crate::{acp::Incoming, automation::protocol};

use super::ipc::{self, Launch};

pub(crate) struct Transport {
    socket: UnixStream,
    pub(crate) exit_code: Arc<Mutex<Option<i32>>>,
}

impl Transport {
    pub(crate) fn connect(
        launch: Launch,
        inbox: Arc<Mutex<VecDeque<Incoming>>>,
        stderr: Arc<Mutex<VecDeque<String>>>,
        installing: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let (socket, mut reader) = ipc::connect(launch)?;
        let exit_code = Arc::new(Mutex::new(None));
        let code = exit_code.clone();
        std::thread::spawn(move || {
            while let Ok(Some(line)) = protocol::read_line(&mut reader) {
                let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if let Some(active) = value["installing"].as_bool() {
                    installing.store(active, Ordering::Relaxed);
                    crate::wake::poke();
                } else if let Some(message) = value.get("message") {
                    inbox
                        .lock()
                        .unwrap()
                        .push_back(Incoming::Message(message.clone()));
                    crate::wake::poke();
                } else if let Some(why) = value["closed"].as_str() {
                    *code.lock().unwrap() = value["code"]
                        .as_i64()
                        .and_then(|code| i32::try_from(code).ok());
                    if let Some(tail) = value["stderr"].as_str() {
                        stderr
                            .lock()
                            .unwrap()
                            .extend(tail.lines().map(str::to_owned));
                    }
                    inbox
                        .lock()
                        .unwrap()
                        .push_back(Incoming::Closed(why.to_owned()));
                    crate::wake::poke();
                    return;
                }
            }
            inbox
                .lock()
                .unwrap()
                .push_back(Incoming::Closed("Lost the connection to Vibe Host.".into()));
            crate::wake::poke();
        });
        Ok(Self { socket, exit_code })
    }

    pub(crate) fn send(&mut self, message: &Value) {
        let _ = protocol::write_line(&mut self.socket, message);
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}
