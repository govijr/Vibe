//! Small settings files under ~/.gx, such as "workspace" and "agent".

use std::path::PathBuf;

use crate::platform;

/// Small settings files under ~/.gx: "workspace", "agent".
pub(crate) fn state_file(name: &str) -> Option<PathBuf> {
    platform::gx_dir().map(|d| d.join(name))
}

pub(crate) fn save_state(name: &str, value: &str) {
    if let Some(file) = state_file(name) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, value.as_bytes());
    }
}

pub(crate) fn load_state(name: &str) -> Option<String> {
    state_file(name).and_then(|f| std::fs::read_to_string(f).ok()).map(|s| s.trim().to_string())
}

pub(crate) fn save_workspace(path: &std::path::Path) {
    save_state("workspace", &path.to_string_lossy());
}
