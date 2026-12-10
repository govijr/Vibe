<div align="center">

<!-- <img width="470" height="155" alt="vibe-wordmark-cutout" src="https://github.com/user-attachments/assets/24fa8318-8c9e-4b3a-9056-d2124c7411f8" /> -->

# Vibe

### Everything you need to build software, together in one quiet window.

Editor · Terminals · Git · Coding agents · Browser · iOS & Android simulators · Remote SSH · Extensions

<br />

[![Latest release](https://img.shields.io/github/v/release/govijr/Vibe?style=for-the-badge&label=release&color=8b5cf6)](https://github.com/govijr/Vibe/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-3b82f6?style=for-the-badge)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/built_with-Rust-f97316?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/macOS_·_Windows_·_Linux-111827?style=for-the-badge)](#-install)

<br />

**[⬇️ Download](https://github.com/govijr/Vibe/releases/latest)** &nbsp;·&nbsp;
**[📖 Docs](docs/)** &nbsp;·&nbsp;
**[🤝 Contributing](CONTRIBUTING.md)** &nbsp;·&nbsp;
**[🐛 Report a bug](https://github.com/govijr/Vibe/issues/new/choose)**

<br />

<img width="2624" height="1696" alt="Vibe running an agent next to the editor, terminal and browser" src="https://github.com/user-attachments/assets/1c2bf4a0-dcb0-46ee-97f4-36c36cfc50d0" />

<sub>One small, fast, native app. No account. Nothing passes through our servers.</sub>

</div>

> [!NOTE]
> Vibe is early. Things will change and some will break. The Windows and Linux builds are in beta.

<br />

## ✨ Why Vibe

Building software usually means a dozen windows: an editor, terminals, a git client, a
browser, simulators, and an agent that has to reach all of them. **Vibe puts them in one
window**, so you can write code, run it, review changes and try them in a browser or on a
phone, with your agent working alongside you.

<table>
<tr>
<td width="50%" valign="top">

### 🤖 Bring your own agent
Drives any agent that speaks the [Agent Client Protocol](https://agentclientprotocol.com),
including Claude Code, Codex and OpenCode. No account, no middleman.

</td>
<td width="50%" valign="top">

### ⚡ Native and fast
Built in Rust on [GPUI](https://www.gpui.rs), with Alacritty's terminal engine and the
OS's own web view. No Electron.

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 🌐 A browser your agent can use
The built-in browser is exposed to agents over MCP, so they can open pages, read them and
click around.

</td>
<td width="50%" valign="top">

### 📱 On your phone
Pair the companion app over your tailnet to follow and steer agents away from your desk.
→ [docs/mobile.md](docs/mobile.md)

</td>
</tr>
<tr>
<td colspan="2" valign="top">

### 🧩 Scriptable and extensible
A CLI, a socket and an MCP server operate the running app
([docs/automation.md](docs/automation.md)), and extensions can add tools and panels
([docs/extensions.md](docs/extensions.md)).

</td>
</tr>
</table>

## 📦 Install

Grab the installer for your platform from the
**[latest release](https://github.com/govijr/Vibe/releases/latest)**:

| Platform | Package |
| :-- | :-- |
|  **macOS** 13+ (Apple silicon and Intel) | `.dmg` |
| 🪟 **Windows** 10 1809+ (x64) | Setup `.exe` |
| 🐧 **Linux** x86-64 | AppImage, `.deb` or tarball |

Installed copies update themselves.

## 🛠️ Build from source

You need current stable Rust, Git, and your platform's C/C++ toolchain
(Xcode Command Line Tools on macOS, Visual Studio Build Tools on Windows).

```sh
git clone https://github.com/govijr/Vibe.git
cd Vibe
cargo run
```

Run the tests:

```sh
cargo test --locked -- --test-threads=1
```

> [!TIP]
> Linux needs some system libraries first. See [docs/platforms.md](docs/platforms.md) for
> the full list and per-platform notes.

## 📚 Documentation

| | |
| :-- | :-- |
| 🤖 [Agents](docs/agents.md) | 🧩 [Extensions](docs/extensions.md) |
| ⌨️ [Automation (CLI, socket, MCP)](docs/automation.md) | 🖱️ [Computer use](docs/computer-use.md) |
| 🔗 [Sharing a preview](docs/sharing.md) | 📱 [Mobile app](docs/mobile.md) · [Vibe Host](docs/host.md) |
| 📡 [Protocol](docs/protocol.md) | 💻 [Platforms and building](docs/platforms.md) |
| 🚀 [Releasing](RELEASING.md) | |

<details>
<summary><b>🗂️ Repository layout</b></summary>
<br />

| Path | What's in it |
| :-- | :-- |
| `src/` | The desktop app (Rust, GPUI) |
| `mobile/` | The companion phone app (React Native) |
| `host/` | The Tailscale helper for phone pairing |
| `site/` | The website (Vite, Cloudflare Workers) |
| `packaging/` | Installers, icons and third-party notices |
| `docs/` | User and protocol documentation |
| `skills/`, `catalog/`, `examples/` | Extension skills, the extension catalog and examples |
| `vendor/` | Patched copies of upstream crates |

</details>

## 🤝 Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md)
before you start, and please follow our [Code of Conduct](CODE_OF_CONDUCT.md).

> [!IMPORTANT]
> To report a security issue, don't open a public issue. See [SECURITY.md](SECURITY.md).

## 📄 License

Vibe is open source under the [MIT License](LICENSE). Third-party components keep their
own licenses. Installers include the full notices, which
[`packaging/notices.py`](packaging/notices.py) generates.

<details>
<summary>Fonts, icons and trademark</summary>
<br />

The fonts in `assets/fonts` are under the SIL Open Font License 1.1. The file icons are
from [Seti UI](assets/SETI-LICENSE), and the brand icons are from
[Simple Icons](assets/simple-icons/LICENSE.md).

The Vibe name and logo are not covered by the MIT license. If you distribute a modified version,
please give it a different name.

</details>

<br />

<div align="center">
<sub>Made with 🦀 and a lot of quiet. If Vibe helps you, a ⭐ goes a long way.</sub>
</div>
