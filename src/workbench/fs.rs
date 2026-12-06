//! Reading and writing workspace files, locally or over SSH.

use super::*;

/// Returns false if another writer has changed the file since it was opened or saved.
pub(crate) fn write_local_file(path: &Path, before: &[u8], after: &[u8]) -> std::io::Result<bool> {
    let mut current = Vec::with_capacity(before.len());
    std::fs::File::open(path)?.take(before.len() as u64 + 1).read_to_end(&mut current)?;
    if current != before {
        return Ok(false);
    }
    std::fs::write(path, after)?;
    Ok(true)
}

pub(super) fn save_local_file(path: &Path, before: &[u8], after: &[u8]) -> std::io::Result<bool> {
    #[cfg(all(unix, not(test)))]
    {
        use crate::host::workspace::{Request, call};
        let mut body = before.to_vec();
        body.extend_from_slice(after);
        return call(Request::Write { path: path.to_owned(), before: before.len(), after: after.len() },
            &body, Duration::from_secs(5)).map(|reply| reply == [1]);
    }
    #[cfg(any(not(unix), test))]
    write_local_file(path, before, after)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Directory {
    pub(crate) path: PathBuf,
    pub(crate) host: Option<crate::remote::Host>,
}

impl Directory {
    pub(super) fn from_view(view: &Gx) -> Self {
        Self { path: view.workspace.clone(), host: view.remote_host.clone() }
    }

    pub(super) fn remote(&self, shell: &str, input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
        self.remote_within(shell, input, crate::remote::DEFAULT_TIMEOUT)
    }

    pub(super) fn remote_within(&self, shell: &str, input: Option<Vec<u8>>, timeout: Duration) -> Result<Vec<u8>, String> {
        let host = self.host.as_ref().expect("remote directory");
        #[cfg(all(unix, not(test)))]
        {
            use crate::host::workspace::{Request, call};
            return call(Request::Ssh { cwd: self.path.clone(), profile: host.profile(), command: shell.into(),
                timeout_ms: timeout.as_millis().min(120_000) as u64 }, input.as_deref().unwrap_or_default(),
                timeout + Duration::from_secs(3)).map_err(|e| e.to_string());
        }
        #[cfg(any(not(unix), test))]
        host.output_within(&crate::remote::in_folder(&self.path, shell), input, timeout, None)
    }

    /// The POSIX `cksum` of a file on the remote host, to compare with
    /// [`posix_cksum`] of the copy Vibe has.
    pub(super) fn remote_checksum(&self, rel: &str) -> Result<String, String> {
        let out = self.remote_within(&format!("cksum < {}", Self::safe_file(rel)?), None, Duration::from_secs(20))?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// A fingerprint of the file names in a remote folder outside git.
    pub(super) fn remote_tree_fingerprint(&self) -> Result<String, String> {
        let out = self.remote_within(&remote_tree_fingerprint_script(), None, Duration::from_secs(60))?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    pub(super) fn safe_file(rel: &str) -> Result<String, String> {
        if rel.is_empty() || rel.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err("Expected a file inside the workspace.".into());
        }
        Ok(crate::platform::quote_posix(&format!("./{rel}")))
    }

    pub(super) fn read_file(&self, rel: &str) -> Result<Vec<u8>, String> {
        if self.host.is_some() {
            self.remote(&format!("head -c {} {}", EDIT_MAX_BYTES + 1, Self::safe_file(rel)?), None)
        } else {
            self.read_local(rel, None)
        }
    }

    pub(super) fn read_file_preview(&self, rel: &str) -> Result<Vec<u8>, String> {
        let limit = if matches!(media_kind_for(rel), Some(MediaKind::Image(_))) {
            MEDIA_PREVIEW_MAX_BYTES
        } else {
            EDIT_MAX_BYTES
        };
        if self.host.is_some() {
            self.remote(&format!("head -c {} {}", limit + 1, Self::safe_file(rel)?), None)
        } else {
            self.read_local(rel, Some(limit + 1))
        }
    }

    fn read_local(&self, rel: &str, limit: Option<usize>) -> Result<Vec<u8>, String> {
        let path = self.path.join(rel);
        #[cfg(all(unix, not(test)))]
        return crate::host::workspace::call(crate::host::workspace::Request::Read { path, limit },
            &[], Duration::from_secs(15)).map_err(|error| error.to_string());
        #[cfg(any(not(unix), test))]
        {
            let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
            let mut bytes = Vec::new();
            file.take(limit.map_or(u64::MAX, |limit| limit as u64)).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
            Ok(bytes)
        }
    }

    pub(super) fn write_remote_file(&self, rel: &str, before: String, after: &str) -> Result<(), String> {
        let script = remote_save_script(rel, before.len(), before.len() + after.len())?;
        let mut upload = before.into_bytes();
        upload.extend_from_slice(after.as_bytes());
        self.remote(&script, Some(upload)).map(|_| ())
    }

    /// Every file and folder (folders end in `/`), for quick open.
    pub(super) fn files(&self) -> Result<Vec<String>, String> {
        if self.host.is_none() {
            #[cfg(all(unix, not(test)))]
            {
                let bytes = crate::host::workspace::call(crate::host::workspace::Request::Entries {root: self.path.clone()},
                    &[], Duration::from_secs(30)).map_err(|error| error.to_string())?;
                return serde_json::from_slice(&bytes).map_err(|error| error.to_string());
            }
            #[cfg(any(not(unix), test))]
            return Ok(compose::list_project_entries(&self.path, true));
        }
        self.remote_listing("", QUICK_OPEN_LIMIT).map(|listing| listing.paths)
    }

    /// The files and folders in `sub` (a folder of the workspace, or "" for
    /// all of it) on the remote host, at most `limit` of them. In a git
    /// repository it's what git tracks or would (so `.gitignore` is
    /// respected); elsewhere `find`, skipping dependency and build folders.
    pub(super) fn remote_listing(&self, sub: &str, limit: usize) -> Result<Listing, String> {
        if sub.split('/').any(|part| matches!(part, "" | "." | "..")) && !sub.is_empty() {
            return Err("Expected a folder inside the workspace.".into());
        }
        let folder = if sub.is_empty() { self.path.clone() } else { self.path.join(sub) };
        let host = self.host.as_ref().expect("remote directory");
        let output = host.output(&crate::remote::in_folder(&folder, &remote_listing_script()), None)?;
        let mut listing = parse_remote_listing(&output, limit);
        if !sub.is_empty() {
            let under = |path: String| if path.is_empty() { sub.to_string() } else { format!("{sub}/{path}") };
            listing.paths = listing.paths.into_iter().map(under).collect();
            listing.partial = listing.partial.into_iter().map(under).collect();
        }
        Ok(listing)
    }

    pub(super) fn change_file(&self, change: &FileChange) -> Result<(), String> {
        if self.host.is_some() {
            return self.remote(&remote_file_change(change)?, None).map(|_| ());
        }
        #[cfg(all(unix, not(test)))]
        return crate::host::workspace::call(crate::host::workspace::Request::Change {root: self.path.clone(), change: change.clone()},
            &[], Duration::from_secs(10)).map(|_| ()).map_err(|error| error.to_string());
        #[cfg(any(not(unix), test))]
        self.change_local(change)
    }

    pub(crate) fn change_local(&self, change: &FileChange) -> Result<(), String> {
        let local = |relative| self.local_entry(relative);
        match change {
            FileChange::Create { path, directory: true } => std::fs::create_dir(local(path)?),
            FileChange::Create { path, directory: false } => {
                std::fs::OpenOptions::new().write(true).create_new(true).open(local(path)?).map(|_| ())
            }
            FileChange::Rename { from, to } => rename_without_replace(&local(from)?, &local(to)?),
            FileChange::Delete(path) => return trash(&local(path)?),
        }.map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => "An item with that name already exists.".into(),
            _ => e.to_string(),
        })
    }

    pub(super) fn local_entry(&self, relative: &str) -> Result<PathBuf, String> {
        entry_path(relative)?;
        let root = self.path.canonicalize().map_err(|e| e.to_string())?;
        let parent = root.join(parent_path(relative)).canonicalize().map_err(|e| e.to_string())?;
        if !parent.starts_with(&root) {
            return Err("Expected a folder inside the workspace.".into());
        }
        Ok(parent.join(file_name(relative)))
    }
}

/// What POSIX `cksum` prints for `bytes` ("CRC LENGTH"), so a remote copy
/// can be compared without downloading it.
pub(super) fn posix_cksum(bytes: &[u8]) -> String {
    fn step(crc: u32, byte: u8) -> u32 {
        let mut crc = crc ^ ((byte as u32) << 24);
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
        crc
    }
    let mut crc = bytes.iter().fold(0, |crc, &b| step(crc, b));
    let mut len = bytes.len();
    while len > 0 {
        crc = step(crc, len as u8);
        len >>= 8;
    }
    format!("{} {}", !crc, bytes.len())
}

pub(super) fn entry_path(relative: &str) -> Result<String, String> {
    if relative.split('/').any(|part| part.eq_ignore_ascii_case(".git") || part.contains('\0')
        || (cfg!(windows) && part.contains(['\\', ':'])))
        || !Path::new(relative).components().all(|p| matches!(p, std::path::Component::Normal(_)))
    {
        return Err("Expected a path inside the workspace.".into());
    }
    Directory::safe_file(relative)
}

pub(super) fn remote_file_change(change: &FileChange) -> Result<String, String> {
    let path = match change {
        FileChange::Create { path, .. } | FileChange::Delete(path) => path,
        FileChange::Rename { from, .. } => from,
    };
    let file = entry_path(path)?;
    // A folder replaced by a symlink must never redirect a workspace mutation.
    let mut parent = parent_path(path);
    let mut guards = String::new();
    while !parent.is_empty() {
        let dir = entry_path(parent)?;
        guards.push_str(&format!("[ -d {dir} ] && [ ! -L {dir} ] || exit 1\n"));
        parent = parent_path(parent);
    }
    let operation = match change {
        FileChange::Create { directory: true, .. } => format!("mkdir {file}"),
        FileChange::Create { directory: false, .. } => format!(
            "if [ -e {file} ] || [ -L {file} ]; then echo 'An item with that name already exists.' >&2; exit 1; fi\nset -C; : > {file}"
        ),
        FileChange::Delete(_) => format!("rm -rf {file}"),
        FileChange::Rename { from: _, to } => {
            let destination = entry_path(to)?;
            let mut dest_parent = parent_path(to);
            while !dest_parent.is_empty() {
                let dir = entry_path(dest_parent)?;
                guards.push_str(&format!("[ -d {dir} ] && [ ! -L {dir} ] || exit 1\n"));
                dest_parent = parent_path(dest_parent);
            }
            format!(r#"
                if [ -e {destination} ] || [ -L {destination} ]; then
                    echo 'An item with that name already exists.' >&2
                    exit 1
                fi
                if mv -nT --help >/dev/null 2>&1; then
                    mv -nT {file} {destination} || exit
                else
                    mv -n {file} {destination} || exit
                fi
                if [ -e {file} ] || [ -L {file} ]; then
                    echo 'An item with that name already exists.' >&2
                    exit 1
                fi
            "#)
        }
    };
    Ok(format!("{guards}{operation}"))
}

/// Copy an external item without following symlinks or replacing existing items.
pub(super) fn import_local(dir: &Directory, source: &Path, folder: &str) -> Result<(), String> {
    if dir.host.is_some() { return Err("Importing files into a remote workspace is not supported yet.".into()); }
    let name = source.file_name().and_then(|n| n.to_str()).ok_or("Invalid file name.")?;
    let relative = named_child(folder, name)?;
    let destination = dir.local_entry(&relative)?;
    fn copy(source: &Path, destination: &Path) -> std::io::Result<()> {
        let metadata = std::fs::symlink_metadata(source)?;
        if metadata.is_symlink() { return Err(std::io::Error::other("Symlinks cannot be imported.")); }
        if metadata.is_dir() {
            std::fs::create_dir(destination)?;
            let result = (|| {
                for entry in std::fs::read_dir(source)? {
                    let entry = entry?;
                    copy(&entry.path(), &destination.join(entry.file_name()))?;
                }
                Ok(())
            })();
            if result.is_err() { let _ = std::fs::remove_dir_all(destination); }
            result
        } else if metadata.is_file() {
            let mut input = std::fs::File::open(source)?;
            let mut output = std::fs::OpenOptions::new().write(true).create_new(true).open(destination)?;
            let result = std::io::copy(&mut input, &mut output).map(|_| ());
            if result.is_err() { let _ = std::fs::remove_file(destination); }
            result
        } else { Err(std::io::Error::other("Only files and folders can be imported.")) }
    }
    let canonical_source = source.canonicalize().map_err(|e| e.to_string())?;
    if destination.parent().is_some_and(|p| p.starts_with(&canonical_source)) {
        return Err("Cannot copy a folder into itself.".into());
    }
    copy(source, &destination).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists {
        format!("An item named “{name}” already exists.")
    } else { e.to_string() })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    // On a case-insensitive volume the two names can refer to the same file.
    let from_name = from.file_name().and_then(|name| name.to_str());
    let to_name = to.file_name().and_then(|name| name.to_str());
    if let (Some(a), Some(b)) = (from_name, to_name)
        && a != b && a.eq_ignore_ascii_case(b)
        && let (Ok(source), Ok(target)) = (from.symlink_metadata(), to.symlink_metadata())
    {
        use std::os::unix::fs::MetadataExt;
        if source.dev() == target.dev() && source.ino() == target.ino() {
            // A second spelling that exists as its own directory entry is a hard link.
            if !std::fs::read_dir(to.parent().unwrap())?.flatten().any(|entry| entry.file_name() == b) {
                return std::fs::rename(from, to);
            }
        }
    }
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
pub(super) fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |path: &Path| path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let (from, to) = (wide(from), wide(to));
    // MoveFileW fails if another item already occupies the destination.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) fn rename_without_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

pub(super) fn remote_save_script(rel: &str, before_len: usize, total: usize) -> Result<String, String> {
    let file = Directory::safe_file(rel)?;
    Ok(format!(r#"
            set -e
            file={file}
            [ -f "$file" ] || {{ printf '%s\n' 'Expected a regular file.' >&2; exit 1; }}
            received= replacement=
            trap 'if [ -n "$received" ]; then rm -f "$received"; fi; if [ -n "$replacement" ]; then rm -f "$replacement"; fi' EXIT
            received=$(mktemp)
            cat > "$received"
            [ "$(wc -c < "$received" | tr -d ' ')" = {total} ] || exit 1
            if ! head -c {before_len} "$received" | cmp -s "$file" -; then
                printf '%s\n' 'The file changed on the host. Copy your edits before reopening it.' >&2
                exit 1
            fi
            if [ -L "$file" ]; then
                # Write through the link, as saving locally does, so it stays a link.
                tail -c +{start} "$received" > "$file"
                exit
            fi
            replacement=$(mktemp "${{file%/*}}/.gx-save.XXXXXXXX")
            cp -p "$file" "$replacement"
            tail -c +{start} "$received" > "$replacement"
            mv -f "$replacement" "$file"
        "#, start = before_len + 1))
}
