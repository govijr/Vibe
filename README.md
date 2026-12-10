<div align="center">

<!-- <img width="470" height="155" alt="vibe-wordmark-cutout" src="https://github.com/user-attachments/assets/24fa8318-8c9e-4b3a-9056-d2124c7411f8" /> -->

**Everything you need to build software, together in one quiet window.**

A code editor, terminals, git, coding agents, a browser, iOS and Android simulators,
remote SSH and extensions you write yourself. It's one small, fast, native app for macOS,
Windows and Linux. Vibe is early. Things will change and some will break. The Windows and Linux builds are in beta.



[Download](https://github.com/govijr/agent-phone-v2/releases/latest) ·
[Docs](docs/) ·
[Contributing](CONTRIBUTING.md) ·
[Report a bug](https://github.com/govijr/agent-phone-v2/issues/new/choose)

<img width="2624" height="1696" alt="2026-12-10_09-37-43" src="https://github.com/user-attachments/assets/1c2bf4a0-dcb0-46ee-97f4-36c36cfc50d0" />


</div>

## Why Vibe

Building software usually means a dozen windows: an editor, terminals, a git client, a
browser, simulators, and an agent that has to reach all of them. Vibe puts them in one
window, so you can write code, run it, review changes and try them in a browser or on a
phone, with your agent working alongside you.

- **Bring your own agent.** Vibe drives any agent that speaks the
  [Agent Client Protocol](https://agentclientprotocol.com), including Claude Code,
  Codex and OpenCode. You don't need an account, and nothing passes through our servers.
- **Native and fast.** Vibe is built in Rust on [GPUI](https://www.gpui.rs), with
  Alacritty's terminal engine and the OS's own web view.
- **A browser your agent can use.** The built-in browser is exposed to agents over MCP,
  so they can open pages, read them and click around.
- **On your phone.** Pair the companion app over your tailnet to follow and steer agents
  away from your desk ([docs/mobile.md](docs/mobile.md)).
- **Scriptable and extensible.** A CLI, a socket and an MCP server operate the running
  app ([docs/automation.md](docs/automation.md)), and extensions can add tools and panels
  ([docs/extensions.md](docs/extensions.md)).

## Install

Download the installer for your platform from the
[latest release](https://github.com/govijr/agent-phone-v2/releases/latest):

| Platform | Package |
| --- | --- |
| macOS 13+ (Apple silicon and Intel) | `.dmg` |
| Windows 10 1809+ (x64) | Setup `.exe` |
| Linux x86-64 | AppImage, `.deb` or tarball |

Installed copies update themselves.

## Build from source

You need current stable Rust, Git, and your platform's C/C++ toolchain
(Xcode Command Line Tools on macOS, Visual Studio Build Tools on Windows).

```sh
git clone https://github.com/govijr/agent-phone-v2.git
cd agent-phone-v2
cargo run
```

Linux needs some system libraries first. See [docs/platforms.md](docs/platforms.md) for
the full list and per-platform notes.

Run the tests with:

```sh
cargo test --locked -- --test-threads=1
```

## Repository layout

| Path | What's in it |
| --- | --- |
| `src/` | The desktop app (Rust, GPUI) |
| `mobile/` | The companion phone app (React Native) |
| `host/` | The Tailscale helper for phone pairing |
| `site/` | The website (Vite, Cloudflare Workers) |
| `packaging/` | Installers, icons and third-party notices |
| `docs/` | User and protocol documentation |
| `skills/`, `catalog/`, `examples/` | Extension skills, the extension catalog and examples |
| `vendor/` | Patched copies of upstream crates |

## Documentation

- [Agents](docs/agents.md)
- [Automation (CLI, socket, MCP)](docs/automation.md)
- [Extensions](docs/extensions.md)
- [Computer use](docs/computer-use.md)
- [Sharing a preview](docs/sharing.md)
- [Mobile app](docs/mobile.md) and [Vibe Host](docs/host.md)
- [Protocol](docs/protocol.md)
- [Platforms and building](docs/platforms.md)
- [Releasing](RELEASING.md)

## Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md)
before you start, and please follow our [Code of Conduct](CODE_OF_CONDUCT.md).

To report a security issue, don't open a public issue. See [SECURITY.md](SECURITY.md).

## License

Vibe is free software, licensed under the
[GNU General Public License v3.0 or later](LICENSE). Third-party components keep their
own licenses. Installers include the full notices, which
[`packaging/notices.py`](packaging/notices.py) generates.

The fonts in `assets/fonts` are under the SIL Open Font License 1.1. The file icons are
from [Seti UI](assets/SETI-LICENSE), and the brand icons are from
[Simple Icons](assets/simple-icons/LICENSE.md).

The Vibe name and logo are not covered by the GPL. If you distribute a modified version,
please give it a different name.
