//! Persistent workspaces created without asking the user for a folder.
//! ACP still needs a real cwd; gx's stdio MCP tools use that same directory.

use std::{
    fs, io,
    io::{BufRead, Write},
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

const NAME: &str = "gx-workspace";
pub const SERVE_FLAG: &str = "--workspace-mcp";

fn base() -> Option<PathBuf> {
    crate::platform::gx_dir().map(|dir| dir.join("workspaces"))
}

pub fn create() -> io::Result<PathBuf> {
    let base = base().ok_or_else(|| io::Error::other("Home folder not found"))?;
    fs::create_dir_all(&base)?;
    allocate(&base.canonicalize()?)
}

fn allocate(base: &Path) -> io::Result<PathBuf> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for _ in 0..8 {
        let root = base.join(format!("blank-{:012x}", rand::random::<u64>() >> 16));
        match builder.create(&root) {
            Ok(()) => return Ok(root),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(
        "Couldn't allocate a unique workspace directory",
    ))
}

pub fn is_managed(path: &Path) -> bool {
    let Some(id) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("blank-"))
    else {
        return false;
    };
    id.len() == 12
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && base().and_then(|p| p.canonicalize().ok()).as_deref() == path.parent()
}

pub fn acp_server(root: &Path) -> Option<Value> {
    if !is_managed(root) {
        return None;
    }
    Some(json!({
        "name": NAME,
        "command": std::env::current_exe().ok()?,
        "args": [SERVE_FLAG, root],
        "env": [],
    }))
}

pub fn serve(root: &Path) -> io::Result<()> {
    if !is_managed(root) || !root.is_dir() || root.canonicalize()? != root {
        return Err(io::Error::other(
            "Expected a gx-managed workspace directory",
        ));
    }
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if let Ok(msg) = serde_json::from_str(&line)
            && let Some(response) = handle(root, &msg)
        {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn handle(root: &Path, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?; // Notifications don't get a reply.
    let result = match msg["method"].as_str()? {
        "initialize" => {
            let version = match msg["params"]["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                _ => "2025-11-25",
            };
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": NAME, "version": env!("CARGO_PKG_VERSION")},
                "instructions": "The user started with No folder. Build in the Vibe-managed workspace that is already your cwd. Use workspace_info to find it and workspace_setup to create project directories. Use your normal coding tools to write files and install or run the project.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": [
            {"name": "workspace_info", "description": "Find the persistent root of this No folder workspace. It is already the agent and Vibe tools' working directory.",
             "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}},
            {"name": "workspace_setup", "description": "Create the directory layout for the user's project inside this workspace. Existing directories are kept; this does not write files or run commands.",
             "inputSchema": {"type": "object", "properties": {"directories": {
                "type": "array", "maxItems": 32, "items": {"type": "string"},
                "description": "Relative directory paths, using / for nested folders (for example src/components, public, tests)."
             }}, "required": ["directories"], "additionalProperties": false}},
        ]}),
        "tools/call" => {
            let params = &msg["params"];
            let reply = match params["name"].as_str() {
                Some("workspace_info") => Ok(json!({"root": root, "managed": true})),
                Some("workspace_setup") => setup(root, &params["arguments"]["directories"]),
                _ => Err("Unknown workspace tool".into()),
            };
            match reply {
                Ok(data) => json!({"content": [{"type": "text", "text": data.to_string()}]}),
                Err(error) => {
                    json!({"isError": true, "content": [{"type": "text", "text": error}]})
                }
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn setup(root: &Path, directories: &Value) -> Result<Value, String> {
    let paths = directories
        .as_array()
        .filter(|p| p.len() <= 32)
        .ok_or("Expected up to 32 directory paths")?;
    let paths = paths
        .iter()
        .map(|path| {
            let path = path
                .as_str()
                .filter(|p| p.len() <= 512)
                .ok_or("Expected a relative directory path of at most 512 bytes")?;
            if path.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || part.ends_with(['.', ' '])
                    || part
                        .chars()
                        .any(|c| c.is_control() || "\\:<>\"|?*".contains(c))
            }) {
                return Err(format!("Invalid relative directory path: {path:?}"));
            }
            Ok(path)
        })
        .collect::<Result<Vec<_>, String>>()?;
    if root.canonicalize().ok().as_deref() != Some(root) {
        return Err("The workspace root moved".into());
    }
    for path in &paths {
        let mut dir = root.to_path_buf();
        for part in path.split('/') {
            dir.push(part);
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("Couldn't make {path:?}: {e}")),
            }
            // Never descend into a symlink, junction, or non-directory.
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
                || dir.canonicalize().ok().as_ref() != Some(&dir)
            {
                return Err(format!("{path:?} crosses a link or non-directory"));
            }
        }
    }
    Ok(json!({"root": root, "directories": paths}))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            Self(allocate(&std::env::temp_dir().canonicalize().unwrap()).unwrap())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn workspaces_start_empty_and_have_distinct_roots() {
        let a = Scratch::new();
        let b = Scratch::new();
        assert_ne!(a.0, b.0);
        assert!(fs::read_dir(&a.0).unwrap().next().is_none());
    }

    #[test]
    fn tool_discovery_and_setup_use_the_same_root() {
        let root = Scratch::new();
        let list = handle(&root.0, &json!({"id": 1, "method": "tools/list"})).unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "workspace_info");
        let init = handle(
            &root.0,
            &json!({"id": 2, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(handle(&root.0, &json!({"method": "notifications/initialized"})).is_none());
        for _ in 0..2 {
            let result = handle(&root.0, &json!({"id": 3, "method": "tools/call", "params": {
                "name": "workspace_setup", "arguments": {"directories": ["src/components", "tests"]}
            }})).unwrap();
            assert!(result["result"]["isError"].is_null(), "{result}");
        }
        assert!(root.0.join("src/components").is_dir());
        assert!(root.0.join("tests").is_dir());
    }

    #[test]
    fn rejects_absolute_and_traversal_paths_before_creating_directories() {
        let root = Scratch::new();
        for path in [
            "../escape",
            "/absolute",
            "C:/absolute",
            "src\\..\\escape",
            "src/..",
        ] {
            assert!(setup(&root.0, &json!(["valid", path])).is_err(), "{path}");
        }
        assert!(!root.0.join("valid").exists());
    }

    #[cfg(unix)]
    #[test]
    fn will_not_follow_links_outside_the_workspace() {
        let root = Scratch::new();
        let outside = Scratch::new();
        std::os::unix::fs::symlink(&outside.0, root.0.join("linked")).unwrap();
        assert!(setup(&root.0, &json!(["linked/new"])).is_err());
        assert!(!outside.0.join("new").exists());
    }
}
