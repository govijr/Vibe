//! Which program a terminal is running: the process group in front on the
//! shell's terminal, as the system sees it. A window title is only what a
//! program last wrote, and many never write one.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Front {
    /// The program's name as people know it: `claude` for `node …/bin/claude`.
    pub name: String,
    /// Its working folder.
    pub cwd: Option<PathBuf>,
    /// The shell itself is in front: nothing is running.
    pub at_prompt: bool,
}

/// What's in front on the terminal of `shell` (the shell's process id).
pub fn front(shell: i32) -> Option<Front> {
    if shell <= 0 {
        return None;
    }
    let group = sys::foreground_group(shell)?;
    // The group's leader: the first program of a pipeline, or `bun` for
    // `bun run dev` and the server it starts.
    let (pid, at_prompt) = if group <= 0 || group == shell { (shell, true) } else { (group, false) };
    let argv = sys::argv(pid).unwrap_or_default();
    let exe = sys::exe(pid).or_else(|| argv.first().cloned())?;
    Some(Front { name: program_name(&exe, &argv), cwd: sys::cwd(pid), at_prompt })
}

/// Programs that run a script, which is then the program people mean.
const INTERPRETERS: &[&str] = &["node", "nodejs", "bun", "deno", "ruby", "perl", "php", "pypy", "pypy3"];
/// Parts of a script's path that say nothing about which program it is.
const GENERIC: &[&str] = &["cli", "index", "main", "bin", "dist", "build", "lib", "src", "out", "node_modules", "run", "start", "entry"];

/// `exe` is the executable's path; `argv` its arguments, `argv[0]` first.
pub fn program_name(exe: &str, argv: &[String]) -> String {
    let base = file_name(exe).trim_start_matches('-');
    if base.starts_with("python") || INTERPRETERS.contains(&base) {
        let mut args = argv.iter().skip(1);
        while let Some(a) = args.next() {
            if a == "-m" {
                // `python -m http.server`: the module's package.
                if let Some(m) = args.next() {
                    return m.split('.').next().unwrap_or(m).to_string();
                }
                break;
            }
            if a.starts_with('-') {
                continue;
            }
            if looks_like_script(a) {
                if let Some(name) = script_name(a) {
                    return name;
                }
            }
            break;
        }
    }
    base.to_string()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn looks_like_script(arg: &str) -> bool {
    arg.contains('/') || [".js", ".mjs", ".cjs", ".ts", ".mts", ".py", ".rb", ".pl", ".php"].iter().any(|e| arg.ends_with(e))
}

/// The most telling part of a script's path, from the end:
/// `…/@anthropic-ai/claude-code/cli.js` is `claude-code`.
fn script_name(path: &str) -> Option<String> {
    Path::new(path)
        .iter()
        .rev()
        .map(|part| {
            let part = part.to_string_lossy();
            let stem = part.split('.').next().unwrap_or(&part).trim_start_matches('@').to_string();
            stem
        })
        .find(|stem| !stem.is_empty() && !GENERIC.contains(&stem.as_str()))
}

#[cfg(target_os = "macos")]
mod sys {
    use std::{ffi::OsStr, mem, os::unix::ffi::OsStrExt, path::PathBuf, ptr};

    /// The foreground process group of `pid`'s terminal.
    pub fn foreground_group(pid: i32) -> Option<i32> {
        let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
        let size = mem::size_of::<libc::proc_bsdinfo>() as i32;
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        (n == size).then_some(info.e_tpgid as i32)
    }

    pub fn exe(pid: i32) -> Option<String> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
    }

    /// From `KERN_PROCARGS2`: argc, the executable's path, padding, then the arguments.
    pub fn argv(pid: i32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut len = 0usize;
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, ptr::null_mut(), &mut len, ptr::null_mut(), 0) } != 0 || len < 4 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, ptr::null_mut(), 0) } != 0 {
            return None;
        }
        buf.truncate(len);
        let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?).max(0) as usize;
        let rest = &buf[4..];
        // Past the executable's path and the NULs after it.
        let start = rest.iter().position(|&b| b == 0)?;
        let start = start + rest[start..].iter().position(|&b| b != 0)?;
        Some(rest[start..].split(|&b| b == 0).take(argc).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
    }

    pub fn cwd(pid: i32) -> Option<PathBuf> {
        let mut info: libc::proc_vnodepathinfo = unsafe { mem::zeroed() };
        let size = mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&mut info as *mut libc::proc_vnodepathinfo).cast(), size) };
        if n != size {
            return None;
        }
        let path = &info.pvi_cdir.vip_path;
        let bytes = unsafe { std::slice::from_raw_parts(path.as_ptr().cast::<u8>(), mem::size_of_val(path)) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&bytes[..end])))
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use std::path::PathBuf;

    pub fn foreground_group(pid: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // After the name in parentheses: state ppid pgrp session tty_nr tpgid.
        stat.rsplit_once(')')?.1.split_whitespace().nth(5)?.parse().ok()
    }

    pub fn exe(pid: i32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned())
    }

    pub fn argv(pid: i32) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(raw.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
    }

    pub fn cwd(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod sys {
    use std::path::PathBuf;

    pub fn foreground_group(_: i32) -> Option<i32> {
        None
    }
    pub fn exe(_: i32) -> Option<String> {
        None
    }
    pub fn argv(_: i32) -> Option<Vec<String>> {
        None
    }
    pub fn cwd(_: i32) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::program_name;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn names_programs_not_their_interpreters() {
        assert_eq!(program_name("/opt/homebrew/bin/bun", &argv(&["bun", "run", "dev"])), "bun");
        assert_eq!(program_name("/opt/homebrew/bin/node", &argv(&["node", "/opt/homebrew/bin/claude"])), "claude");
        assert_eq!(
            program_name("/usr/local/bin/node", &argv(&["node", "--no-warnings", "/x/node_modules/@anthropic-ai/claude-code/cli.js"])),
            "claude-code"
        );
        assert_eq!(program_name("/usr/bin/python3.12", &argv(&["python3", "-m", "http.server"])), "http");
        assert_eq!(program_name("/usr/bin/python3", &argv(&["python3"])), "python3");
        assert_eq!(program_name("/bin/zsh", &argv(&["-zsh"])), "zsh");
        assert_eq!(program_name("/Users/me/ax/build/vibe", &argv(&["vibe"])), "vibe");
    }

    #[cfg(unix)]
    #[test]
    fn finds_a_real_process() {
        // This test process has no terminal of its own under Cargo, but its
        // name and folder can still be read.
        let pid = std::process::id() as i32;
        assert!(super::sys::exe(pid).is_some());
        assert_eq!(super::sys::cwd(pid), std::env::current_dir().ok());
    }

    #[cfg(unix)]
    #[test]
    fn sees_the_program_in_front_of_a_real_terminal() {
        use alacritty_terminal::{event::WindowSize, tty};
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let opts = tty::Options {
            shell: Some(tty::Shell::new("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])),
            working_directory: Some(dir.clone()),
            ..Default::default()
        };
        let pty = tty::new(&opts, WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 }, 0).unwrap();
        let pid = pty.child().id() as i32;
        // The shell may still be starting.
        let mut front = None;
        for _ in 0..50 {
            front = super::front(pid);
            if front.as_ref().is_some_and(|f| f.name == "sleep" || f.name == "sh") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let front = front.expect("no foreground process");
        assert!(front.name == "sleep" || front.name == "sh", "{front:?}");
        assert_eq!(front.cwd.as_deref(), Some(dir.as_path()));
        assert_eq!(super::sys::foreground_group(pid).map(|g| g > 0), Some(true));
    }
}
