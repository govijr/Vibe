# Vibe Mobile development

The desktop starts Vibe Host on its own. For the phone, build the Tailscale helper next to the `gx` executable, then pair a device:

```sh
cargo build
(cd host/tailscale && go build -o ../../target/debug/vibe-tailnet .)
target/debug/gx host pair iphone
```

Within a few seconds of pairing, the running host opens its phone listener and starts `vibe-tailnet`, which joins the tailnet as `vibe`. On first run, follow its sign-in URL in `~/.gx/host/desktop-host.log` and enable tailnet HTTPS certificates. Without the helper, the listener stays on loopback, and Tailscale Serve on the Mac can proxy HTTPS to `127.0.0.1:47821`.

To run the host without the desktop, start it yourself: `target/debug/gx host serve --tailscale "$(pwd)/target/debug/vibe-tailnet" --terminal /path/to/project`. Omit the project paths to load saved local workspaces.

Revoke a phone with `target/debug/gx host revoke iphone`.

Install NitroUI dependencies from `mobile/` with `bun install`. Run on iOS with `bun run ios --device <UDID>` or Android with `bun run android --device <serial>`.

`POST /v1/call` accepts a method and JSON arguments. File reads use `GET /v1/file?project=ID&path=RELATIVE_PATH`. Both endpoints require a paired-device bearer credential. For local scripts, set `VIBE_HOST_TOKEN` to a pairing credential, then use `gx host call projects.list`. `gx host mcp` exposes the host operations as an MCP tool.

Desktop-started conversations are journaled by Vibe Host and use the same chat operations. The host the desktop starts listens for phones only after a device is paired.
