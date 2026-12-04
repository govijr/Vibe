# Vibe Host and the desktop

On macOS and Linux, the desktop auto-starts a private Vibe Host on its first workspace operation. The daemon uses same-user Unix sockets under `~/.gx/host`. Desktop startup requires neither device pairing nor `--automation`.

The host the desktop starts has no TCP listener until a device is paired. Within a few seconds of `gx host pair`, it opens the bearer listener on `127.0.0.1:47821`. If a `vibe-tailnet` helper sits next to the Vibe executable, it also joins the tailnet. No restart is needed. If the listener cannot start, for example because the port is taken, the host logs the error to `~/.gx/host/desktop-host.log` and keeps serving the desktop.

On its first connection, each desktop process asks the running host for its build. A host the desktop started from a different build (after an update or a rebuild) is asked to exit, and this build starts a fresh one. Any agent turns still running in the old host stop. A host you started yourself with `gx host serve` is never replaced: the desktop logs a warning and keeps using it.

The host owns ACP child processes, PTYs, Run preview tunnels, the conversation journal, and normal editor file and Git operations. The desktop renders conversation and terminal events, owns its window and editor buffers, and answers requests that need its native browser, clipboard, or desktop tools. The old desktop automation socket still exists for external callers that explicitly enable the legacy UI API.

`gx host call projects.list` and `gx host mcp` use the local daemon by default. The chat API can inspect a desktop-started conversation and send a prompt, stop it, or answer an approval through the same ACP connection. To use a non-default port or a separate Tailscale helper, start `gx host serve` yourself before opening the desktop, since only one host can run per user.

Desktop-started agent turns can finish after the client disconnects, and the host records the result in `~/.gx/host/chats`. A disconnected desktop cannot answer native UI requests. The relay cancels pending permissions and returns an error for other requests that need the desktop. Idle ACP connections are released on detach, and provider sessions reopen through ACP when available. Interactive terminal tabs with saved IDs can reattach to their existing shell. Preview URLs expire when their desktop lease ends.

Windows retains the existing in-process implementation. The older standalone PTY host's running shells belong to that older process and cannot be transferred into the new daemon.
