# Desktop platforms

gx uses Rust, GPUI, Alacritty's terminal engine, and Chromium over CDP on macOS,
Linux, and Windows. Native builds and runtime checks are required on each OS;
passing the Mac suite alone does not certify the other platforms.

## Build targets

The desktop workflow builds and packages macOS on Apple silicon and Intel,
Linux x86-64 (Ubuntu 24.04), and Windows x86-64. Linux supports GPUI's X11 and
Wayland backends and requires a working Vulkan driver. Windows requires Windows
10 version 1809 or newer for ConPTY and a DirectX-capable GPU. The macOS package
declares macOS 13 or newer; the oldest supported OS still needs release QA.

Linux ARM64 can use an installed native Chromium via `GX_CHROME`; Google does
not provide a Chrome for Testing download for that architecture. Windows 11 ARM64
can use x64 emulation, which still needs native QA; native ARM64
packages are not part of the current CI matrix.

## Building

Install current stable Rust, Git, and the platform's native C/C++ toolchain.
The current lockfile is verified with Rust 1.100.0.

On macOS, install Xcode Command Line Tools. On Windows, install Visual Studio
Build Tools with Desktop development with C++ and the Windows SDK. Release
builds use the SDK's `fxc.exe`; set `GPUI_FXC_PATH` if GPUI cannot locate it.

On Ubuntu 24.04:

```sh
sudo apt-get install clang cmake pkg-config libfontconfig1-dev libx11-xcb-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libasound2-dev libglib2.0-dev libssl-dev libzstd-dev fonts-dejavu-core
cargo build --locked
cargo test --locked -- --test-threads=1
```

Linux's native file picker needs a desktop portal, such as
`xdg-desktop-portal-gtk` or the portal appropriate for your desktop. Desktop
notifications need the session's D-Bus notification service.

## Shells, agents and saved data

gx uses `$SHELL` on Unix, with Bash or `/bin/sh` as a fallback. Windows uses
PowerShell 7 when installed, then Windows PowerShell, then `%COMSPEC%`.
Set `GX_SHELL` to choose an explicit shell executable. Run targets are commands
for that shell; commands using Bash syntax need Bash on Windows or a matching
PowerShell command. gx does not translate arbitrary project scripts.

Executable discovery handles Windows `PATHEXT`, including npm's `.cmd` shims.
Agents and project tooling still need to be installed and authenticated for
the OS where gx runs. Stopping an agent terminates its process group on Unix
or its Windows Job Object, including adapter descendants.

Saved data stays under `~/.gx` on Unix and the native user's profile `.gx`
folder on Windows. Existing Unix data remains in place. History, MCP settings,
agents, browser data, worktrees and keybindings use the same location. Files
export to the OS's Downloads folder by default. Attachments use standard file
URLs, including Windows drive letters and UNC paths.

macOS shortcuts use Command; Windows/Linux shortcuts use Ctrl. Terminal copy
and paste use Ctrl+Shift+C/V on Windows/Linux, leaving Ctrl+C/D/R for the shell.
Run uses F5 and the terminal toggle uses Ctrl+backtick. The keyboard shortcuts
window shows the bindings for the current platform and any saved overrides.

## Browser

gx can discover Chrome, Edge, Brave, Chromium and Vivaldi, or use `GX_CHROME`
with an explicit browser executable. The download button fetches Chrome for
Testing through Rust HTTPS and ZIP libraries, without requiring curl, tar,
unzip or Python. Linux Chromium still requires its platform shared libraries.

The CI workflow downloads an isolated headless shell and runs the eight
browser integration tests as well as the regular suite. Tests use temporary
browser profiles, separate from user data.

## Packaging

With Python 3.9 or newer, run this on the destination OS:

```sh
python3 packaging/package.py
```

On Windows use `python`. Self-updating packages are built with the Velopack CLI
(`dotnet tool install -g vpk --version 1.3.39-g8d2844f`, needs the .NET SDK);
keep its version in step with the `velopack` crate. `--no-updater` skips it and
builds plain archives only. Outputs go to `target/packages` with SHA-256
checksums, and the update feed and installers go to `target/packages/velopack`:

- macOS: drag-to-Applications DMG holding the self-updating app, plus
  Velopack's `.pkg`, portable ZIP and update packages. Signed ad hoc unless the
  `GX_MACOS_*` signing variables are set (see RELEASING.md).
- Linux: self-updating `.AppImage`, plus an archive with the executable, desktop
  entry and icon; Debian/Ubuntu also get a `.deb` when `dpkg-deb` and
  `dpkg-shlibdeps` are installed (`dpkg-dev`). The archive and `.deb` do not
  update themselves.
- Windows: Velopack `Setup.exe` (per user, `%LocalAppData%\gx`, Start menu
  shortcut) and a self-updating portable ZIP.

The packaging command does not install or launch gx. `--skip-build` packages an
existing binary; `--profile debug` is available for local packaging checks.
These are development distribution packages: Apple Developer ID signing,
notarization, and Windows publisher signing are not configured by this change.

The desktop workflow uploads packages as CI artifacts; it does not publish
releases. Before a release, test first launch, file pickers, text input/IME,
clipboard, terminal resize/interrupts, agent login and cancellation, browser
typing/sign-in, notifications, Trash, and installation/uninstallation on each
native OS. Linux needs both X11 and Wayland coverage.
