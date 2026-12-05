use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    os::unix::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex},
};

use rustix::fs::{self as fd, Mode, OFlags};
use serde_json::{Value, json};

use super::{Result, identifier};

#[derive(Clone)]
pub(super) struct Project {
    pub id: String,
    pub root: PathBuf,
    /// How the desktop lists it: kind, branch, parent folder, open.
    pub meta: Value,
}

impl Project {
    pub fn open(path: &Path) -> Result<Self> {
        use sha2::{Digest, Sha256};
        use std::os::unix::ffi::OsStrExt;
        let root = path.canonicalize().map_err(|e| e.to_string())?;
        if !root.is_dir() || root.parent().is_none() {
            return Err("Choose a project directory.".into());
        }
        let id = format!("{:x}", Sha256::digest(root.as_os_str().as_bytes()));
        Ok(Self { root, id, meta: json!({"kind": "folder"}) })
    }

    pub fn summary(&self) -> Value {
        let name = self.root.file_name().unwrap_or_default().to_string_lossy();
        let mut summary = json!({"id": self.id, "name": name, "path": name});
        if let (Some(out), Some(meta)) = (summary.as_object_mut(), self.meta.as_object()) {
            out.extend(meta.clone());
        }
        summary
    }

    fn open_at(&self, path: &str, directory: bool) -> Result<std::os::fd::OwnedFd> {
        let path = Path::new(path);
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let mut dir = fd::open(&self.root, flags | OFlags::DIRECTORY, Mode::empty())
            .map_err(|e| e.to_string())?;
        let mut parts = path.components().peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err("Use a project-relative path.".into());
            };
            let extra = if parts.peek().is_some() || directory {
                OFlags::DIRECTORY
            } else {
                OFlags::NONBLOCK
            };
            dir =
                fd::openat(&dir, name, flags | extra, Mode::empty()).map_err(|e| e.to_string())?;
        }
        Ok(dir)
    }

    pub fn files(&self, path: &str, offset: usize) -> Result<Value> {
        let dir = self.open_at(path, true)?;
        let mut files: Vec<_> = fd::Dir::read_from(&dir)
            .map_err(|e| e.to_string())?
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_str().ok()?.to_owned();
                if matches!(name.as_str(), "." | ".." | ".git") {
                    return None;
                }
                let stat =
                    fd::statat(&dir, OsStr::new(&name), fd::AtFlags::SYMLINK_NOFOLLOW).ok()?;
                match fd::FileType::from_raw_mode(stat.st_mode) {
                    fd::FileType::Directory => Some((name, true)),
                    fd::FileType::RegularFile => Some((name, false)),
                    _ => None,
                }
            })
            .collect();
        files.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let entries: Vec<_> = files
            .iter()
            .skip(offset)
            .take(200)
            .map(|(name, dir)| json!({"name": name, "directory": dir}))
            .collect();
        Ok(json!({"entries": entries, "total": files.len()}))
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let file = File::from(self.open_at(path, false)?);
        const LIMIT: u64 = 8 * 1024 * 1024;
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return Err("Select a regular file up to 8 MiB.".into());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err("File exceeded 8 MiB while being read.".into());
        }
        Ok(bytes)
    }
}

pub(super) struct Job {
    pub id: String,
    pub project: String,
    command: String,
    child: Child,
    tree: crate::platform::ProcessTree,
    output: Arc<Mutex<Vec<u8>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    result: Option<std::process::ExitStatus>,
}

impl Job {
    pub fn start(project: &Project, command: String) -> Result<Self> {
        let shell = crate::platform::Shell::detect();
        let mut child = crate::platform::background_command(shell.tty_program())
            .args(shell.args(Some(&command)))
            .current_dir(&project.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| e.to_string())?;
        let tree = crate::platform::ProcessTree::attach(&child).map_err(|e| e.to_string())?;
        let output = Arc::new(Mutex::new(Vec::new()));
        let readers = [
            pipe(child.stdout.take().unwrap(), &output),
            pipe(child.stderr.take().unwrap(), &output),
        ]
        .into();
        Ok(Self {
            id: identifier(),
            project: project.id.clone(),
            command,
            child,
            tree,
            output,
            readers,
            result: None,
        })
    }

    pub fn view(&mut self, detail: bool) -> Value {
        if self.result.is_none() {
            self.result = self.child.try_wait().ok().flatten();
        }
        let running =
            self.result.is_none() || self.readers.iter().any(|reader| !reader.is_finished());
        let mut view = json!({"id": self.id, "command": self.command, "running": running,
            "exit_code": self.result.and_then(|status| status.code()), "success": self.result.map(|status| status.success())});
        if detail {
            view["output"] = json!(String::from_utf8_lossy(&self.output.lock().unwrap()));
        }
        view
    }

    /// Changes whenever the job's output grows or it ends.
    pub fn signature(&mut self) -> (bool, usize, Vec<u8>) {
        let running = self.view(false)["running"] == true;
        let output = self.output.lock().unwrap();
        let tail = output[output.len().saturating_sub(32)..].to_vec();
        (running, output.len(), tail)
    }

    pub fn stop(&mut self) {
        if self.result.is_none() || self.readers.iter().any(|reader| !reader.is_finished()) {
            self.tree.terminate(&mut self.child);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pipe(
    mut reader: impl Read + Send + 'static,
    output: &Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    let output = output.clone();
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            let mut tail = output.lock().unwrap();
            let excess = (tail.len() + n).saturating_sub(128 * 1024);
            tail.drain(..excess);
            tail.extend_from_slice(&buf[..n]);
        }
    })
}

pub(super) fn save(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(value)?)?;
    fs::rename(temp, path)
}

// Use a unique staging file because separate desktop windows may save the same export.
pub(super) fn save_text(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temp = path.with_extension(format!("{}.tmp", identifier()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
