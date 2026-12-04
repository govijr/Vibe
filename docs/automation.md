# Vibe automation

Vibe's CLI, Unix socket, and stdio MCP server share the same commands and operate the running IDE. Scripts can discover IDE objects and pass their IDs between calls, including when a different window or pane gains focus.

## Start Vibe

Launch the installed Vibe executable with `--automation`. On macOS, substitute the path to your installed bundle.

```sh
VIBE="/Applications/Vibe.app/Contents/MacOS/gx"
"$VIBE" --automation "/absolute/path/to/project"
```

Automation is opt-in for each launch. The socket lives at `/tmp/vibe-<uid>/control.sock` in a private directory owned by the current user. One Vibe process per user can listen on that socket and serve all of its IDE windows. Clients running under that account can read IDE state, edit files, and run commands through terminals, so connect clients you trust. The local socket is available on macOS and Linux.

## CLI workflows

`gx ctl tools` prints the command catalog and JSON argument schemas. Call any listed command with `gx ctl <method> '<JSON object>'`. Successful calls print JSON to stdout. Failed calls print an error to stderr and exit with a nonzero status.

This example starts a project build in a new terminal tab and uses the returned tab ID to read its state and exit code.

```sh
window=$("$VIBE" ctl window_list | jq -r '.active // .windows[0]')
workspace=$("$VIBE" ctl workspace_list "{\"window\":$window}" | jq -r .focused)
target=$(jq -nc --argjson window "$window" --argjson workspace "$workspace" \
  '{window:$window, workspace:$workspace}')

tab=$("$VIBE" ctl terminal_start "$(echo "$target" | jq -c '. + {command:"make test"}')" | jq -r .tab)
"$VIBE" ctl terminal_read "$(echo "$target" | jq -c --argjson tab "$tab" '. + {tab:$tab}')"
```

Use `terminal_run` when you want one call to wait for command output, or repeat `terminal_read` until `exited` is true when you need a structured exit code. Use `chat_status` and `chat_transcript` to follow agent work, and `browser_wait` to wait for a page condition.

| Area | Example commands |
| --- | --- |
| Windows and workspaces | `window_list`, `window_open`, `workspace_list`, `workspace_create`, `pane_split`, `pane_zoom` |
| Agent conversations | `chat_list`, `chat_split`, `chat_status`, `chat_send`, `chat_cancel`, `chat_transcript`, `chat_agent`, `chat_model`, `chat_mode`, `chat_effort` |
| Editor and files | `files_list`, `files_search`, `editor_open`, `editor_list`, `editor_read`, `editor_replace`, `editor_save` |
| Source control | `git_status`, `git_diff`, `git_stage`, `git_unstage`, `git_commit`, `worktree_list`, `worktree_create` |
| Browser | `browser_tabs`, `browser_new_tab`, `browser_find`, `browser_click`, `browser_read`, `browser_wait` |
| Terminal and Run | `terminal_open`, `terminal_split`, `terminal_start`, `terminal_read`, `terminal_interrupt`, `run_list`, `run_configure`, `run_app`, `run_stop` |

Window IDs last for the running process. Workspace IDs are scoped to windows, and chat and tab IDs are scoped to their workspace and tool. Pass those IDs on subsequent calls, especially if a human or another script may change focus. A targeted editor read, replacement, or save requires the requested tab to be active. Replacement checks the full expected buffer text, and saves use the IDE's disk-change detection. Browser page interactions act on the selected tab and honor Vibe's browser access and takeover controls. Agent prompts use the selected conversation's existing permission settings and approval dialogs.

## Unix socket

Run `gx ctl socket` to discover the path. Send UTF-8 JSON-RPC 2.0 request objects separated by newlines. Each request has a string or number ID, a method from the catalog and object parameters. Multiple calls can share a connection. Vibe answers each call in order on that connection. The API uses polling for IDE state, with no subscription stream.

```python
import json
import socket
import subprocess

path = subprocess.check_output(["gx", "ctl", "socket"], text=True).strip()

with socket.socket(socket.AF_UNIX) as connection:
    connection.settimeout(65)
    connection.connect(path)
    with connection.makefile("rwb") as stream:
        request = {"jsonrpc": "2.0", "id": "windows", "method": "window_list", "params": {}}
        stream.write((json.dumps(request) + "\n").encode())
        stream.flush()
        reply = json.loads(stream.readline())
        if "error" in reply:
            raise RuntimeError(reply["error"]["message"])
        print(reply["result"])
```

Call `tools/list` for schemas and `vibe_info` for the API version. The request limit is 8 MiB per line. Operational failures return JSON-RPC errors. A timed-out call may already have acted, so check IDE state before retrying a mutation.

## MCP

Register the executable as a stdio server using your client's MCP configuration. Start Vibe with `--automation` before calling tools.

```json
{
  "mcpServers": {
    "vibe": {
      "command": "/Applications/Vibe.app/Contents/MacOS/gx",
      "args": ["ctl", "mcp"]
    }
  }
}
```

`gx --mcp` is equivalent. The server exposes the command catalog through `tools/list`. Tool results include structured JSON and a text representation.
