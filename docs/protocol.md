# Vibe protocol

How Vibe apps (the phone app, `gx host call`, `gx host mcp`, and later other clients) talk to Vibe Host. The goal: anything you can do in the desktop app, a client can do through this protocol, and a client never downloads data it already has.

Protocol version: **2**. Version 1 methods keep working unchanged; version 2 adds the change feed, revisions, and the methods marked *v2* below.

## Transport

| | |
|---|---|
| Phone | HTTPS on the tailnet (`https://vibe.<tailnet>.ts.net`), proxied by `vibe-tailnet` to `127.0.0.1:47821`. |
| Same machine | `gx host call METHOD JSON` over the Unix socket in `~/.gx/host`. |
| Auth | `Authorization: Bearer <device>.<token>` from pairing. Every endpoint needs it. |
| Connections | HTTP/1.1 keep-alive. A client keeps one connection for calls and one for the change feed. |

### Endpoints

- `POST /v1/call` with a JSON body `{"method": "...", ...params}`. Replies `{"result": ...}` with 200, or `{"error": "message"}` with 4xx/5xx. Bodies are at most 64 KiB.
- `GET /v1/file?project=ID&path=REL` returns a project file's raw bytes.
- `GET /v1/changes?since=SEQ&epoch=EPOCH&wait=SECONDS` is the change feed (below).

### Mutations

Every method that changes something (`theme.set`, `chat.start`, `chat.send`, `chat.stop`, `chat.approve`, `chat.reopen`, `chat.resume`, `job.start`, `job.stop`) needs a `request_id`, unique per device, up to 128 characters. Repeating a request with the same `request_id` and the same params returns the first result without doing it again, so a client can always retry after a dropped connection.

## Change feed and caching

The host keeps a sequence number `seq` and an `epoch` (a random ID chosen when the host starts). Every piece of data a client can fetch belongs to a **topic**, and each topic remembers the `seq` of its last change.

```
GET /v1/changes?since=41&epoch=9f2c…&wait=20
→ {"epoch": "9f2c…", "seq": 44, "changed": ["chat:ab12…", "chats:5e0d…"]}
```

- If anything changed after `since`, the reply comes at once. Otherwise the host holds the request for up to `wait` seconds (at most 25) and replies as soon as something changes, or with an empty `changed` when the wait ends.
- If `epoch` doesn't match (the host restarted), or `since` is ahead of the host, the reply has `"reset": true`: the client marks everything stale and refetches what's on screen.
- `since=0` returns the current `seq` and epoch with `"reset": true`; use it to start.

### Topics

| Topic | Refetch with | Changes when |
|---|---|---|
| `theme` | `theme.get` | the desktop appearance or custom colors change |
| `projects` | `projects.list` | a workspace opens or closes on the desktop, or a project is shared |
| `agents` | `agents.list` | an agent's models, efforts or modes change |
| `live` | `live.list` | a conversation starts, finishes a turn, fails, or needs or gets an approval, in any project |
| `chats:<project>` | `chats.list`, `history.list` | a conversation in that project is created or changes status or title |
| `chat:<id>` | `chat.get` with `from` | that conversation gets new text, tools, plan, approvals, commands or status |
| `index:<project>` | `complete.index` | files or skills in that project change (checked every few seconds while a client is using the index) |
| `jobs:<project>` | `jobs.list` | a command starts or ends |
| `job:<id>` | `job.get` | that command prints output or ends |
| `previews:<project>` | `previews.list` | a preview is shared or stops |
| `desktop` | `desktop.status` | a desktop connects or disconnects |
| `git:<project>` | `git.branches` | the phone switches or makes a branch or worktree there |
| `ptys:<project>` | `pty.list` | a shell opens, closes, exits or changes its title |
| `pty:<id>` | `pty.screen` | that shell's screen changes |

### Client rules

1. Keep everything you fetch in a cache keyed by method and params, saved to disk, and show it at once on launch.
2. Keep one `/v1/changes` request open. When topics come back, mark them stale. Refetch a stale topic right away if it's on screen, otherwise when it's next shown.
3. Never poll a method on a timer. The only loop is the change feed. On network errors, back off (1s, 2s, 4s… up to 30s) and show the cached data as offline.
4. For a conversation, keep the turns you have and call `chat.get` with `from` = the number of turns you have minus one (the last turn is the only one that can still change).

## Methods

`project` is always a project ID from `projects.list`.

### Host

| Method | | Result |
|---|---|---|
| `host.hello` | v2 | `{protocol: 2, epoch, seq, build, terminal, methods: [...]}`. Call it first; `methods` says what this host supports. |
| `desktop.status` | | `{connected, desktops}` |
| `theme.get` | v2 | `{appearance, dark, palette, custom}`: desktop appearance and resolved dark mode. Color objects contain 24-bit `bg`, `fg`, and `accent`. |
| `theme.set` | v2, `appearance`, `custom?` | Saves a theme for the desktop and paired clients. `appearance` is system, light, dark, a preset ID, or custom; optional `custom` supplies all three 24-bit colors. Returns the updated theme. |

### Projects and agents

| Method | | Result |
|---|---|---|
| `projects.list` | | `{projects: [{id, name, path}], terminal, version}`. On a desktop-started host, this follows the desktop's open workspaces. |
| `agents.list` | | `[{id, name, config}]` installed agents. `config` is the agent's `AgentConfig` as its latest conversation saw it, or null, so a new conversation can offer choices before it starts. Topic `agents`. |

### Conversations

| Method | Params | Result |
|---|---|---|
| `chats.list` | `project`, `offset?` | up to 50 `ChatSummary`, newest first |
| `live.list` | v2 | `ChatSummary` for every conversation that isn't archived or failed, in every project, each with `project_name` |
| `chat.get` | `project`, `id`, `from?` or `offset?` | `ChatDetail`. With `from` (v2): turns from index `from` on, up to 50. With `offset` (v1): 8 turns from `offset`, or the last 5. |
| `chat.start` | `project`, `agent`, `model?`, `effort?`, `mode?` | `{id}`. The choices are applied, in that order, once the session opens and before it is `ready`; one the agent doesn't offer is skipped. |
| `chat.warm` | v2, `project`, `agent`, `model?`, `effort?`, `mode?` | `{id}`: a conversation started ahead of its first prompt, so its `config` is known while the prompt is written. Reuses that agent's unused one in the project and stops other agents' unused ones there. Unused conversations stay out of `live.list` and `history.list`. |
| `chat.config` | v2, `project`, `id`, `kind` (`model`, `effort` or `mode`), `value` | `{accepted, config}`. Only between turns, and only for conversations the host runs (not the desktop's). |
| `chat.send` | `project`, `id`, `text`, `skills?`, `chats?` | `{accepted}`. v2: `skills` is a list of skill names and `chats` a list of past-chat IDs from `complete.index`/`history.list`; the host attaches their contents the way the desktop does. |
| `chat.stop` | `project`, `id` | `{accepted}` |
| `chat.approve` | `project`, `id`, `approval`, `option` | `{resolved}` |
| `chat.reopen` | `project`, `id` | `{id}`, reconnects an archived conversation's agent session |
| `history.list` | v2, `project` | `[HistoryItem]`: the host's conversations plus the desktop's saved transcripts for that folder, newest first |
| `history.read` | v2, `project`, `id` | `{title, markdown}` for a saved transcript |
| `chat.resume` | v2, `project`, `session`, `agent` | `{id}`: opens a desktop transcript's agent session as a live conversation |

```ts
ChatSummary = { id, project, agent, status, session, error, title, total, rev, updated, live, pending_approvals, config }
AgentConfig = { models?: Choice[], model?, efforts?: Choice[], effort?, modes?: Choice[], mode? }   // null until the agent reports them
Choice      = { id, name, description?, group? }
ChatDetail  = ChatSummary & { offset, turns: Turn[], commands: Command[] }
Turn        = { prompt, text, thought, plan, tools: [{id, title, status, content?, locations?}] }
Command     = { name, description, hint? }            // the agent's own slash commands
HistoryItem = { id, kind: "chat" | "transcript", title, updated, agent?, session? }
```

`status` is one of `starting`, `opening`, `loading`, `ready`, `working`, `archived`, `failed`. `rev` goes up on every change, and `updated` is a Unix time in seconds.

### Composer (`@` and `/`)

| Method | | Result |
|---|---|---|
| `complete.index` | v2, `project` | `{files: string[], truncated, skills: [{name, description}], actions: [{name, description}]}` |

The client matches locally, the way the desktop does:

- `/` lists the conversation's `commands` (from `chat.get`), then `skills` not shadowed by a command, then `actions`. A command goes at the start of the prompt. A skill is sent in `chat.send`'s `skills`, and its token becomes `(use the "name" skill)`. An action runs in the client (`new`, `history`, `files`, `terminal`, …).
- `@` lists `files` (folders end in `/`) and past chats from `history.list`. A file becomes `@path` in the text, which agents read themselves. A chat goes in `chat.send`'s `chats`.
- Ranking is a subsequence match with gap penalties (`compose::fuzzy`), shorter paths first.

### Files

| Method | | Result |
|---|---|---|
| `files.list` | `project`, `path?`, `offset?` | `{entries: [{name, directory}], total}` |
| `GET /v1/file` | | raw bytes |

### Terminal (host started with `--terminal`, or by the desktop)

| Method | | Result |
|---|---|---|
| `jobs.list` | `project` | `[Job]` |
| `job.get` | `project`, `id` | `Job` with `output` |
| `job.start` | `project`, `command` | `{id}` |
| `job.stop` | `project`, `id` | `Job` |

### Branches (topic `git:<project>`)

| Method | | Result |
|---|---|---|
| `git.branches` | v2, `project` | `{repo, current, dirty, branches: [{name, current, worktree}]}`, most recently committed first. `worktree` is the folder a branch is checked out in elsewhere. |
| `git.switch` | v2, `project`, `branch`, `create?` | `{branch}`: `git switch`, or `git switch -c` with `create`. |
| `git.worktree` | v2, `project`, `branch`, `create?` | `{project}`: a new worktree on `branch` (made first with `create`), shared as a project at once. |

### Interactive terminals (host started with `--terminal`, or by the desktop)

The host runs each shell in a PTY with its own terminal emulator, so a client only draws rows and sends bytes. Every screen change bumps `pty:<id>`; opening, closing, title changes and exits bump `ptys:<project>`. Up to 8 shells per host.

| Method | | Result |
|---|---|---|
| `pty.list` | v2, `project` | `[{id, title, running, exit_code, created}]`, oldest first |
| `pty.open` | v2, `project`, `cols`, `rows` | `{id}`: a login shell in the project folder |
| `pty.screen` | v2, `project`, `id`, `offset?` | `Screen`, `offset` rows back into the scrollback |
| `pty.input` | v2, `project`, `id`, `data` | `{accepted}`. `data` is the bytes to type: `\r` for Return, `\x7f` for Backspace, `\x1b[A` (or `\x1bOA` with `app_cursor`) for Up. |
| `pty.resize` | v2, `project`, `id`, `cols`, `rows` | `{cols, rows}` |
| `pty.close` | v2, `project`, `id` | `{closed}`: hangs up the shell |

```ts
Screen = { id, title, cols, rows, running, exit_code, cursor: {row, col, visible}, lines: Run[][],
           history, offset, alt, app_cursor, bracketed_paste }
Run    = { t, fg, bg, f }   // colours 0xRRGGBB or null for the default; f bits: 1 bold, 2 dim, 4 italic, 8 underline
```

`pty.*` calls need no `request_id`: input is not safe to replay.

### Previews

| Method | | Result |
|---|---|---|
| `previews.list` | `project` | `[{name, share_url}]` |

## Desktop parity

What the desktop does and where it is in the protocol. Planned items are the next things to add; each gets methods plus a topic so it follows the same caching rules.

| Desktop feature | Protocol | Status |
|---|---|---|
| Open workspaces / projects | `projects.list`, topic `projects` | done |
| Start, continue, stop conversations; approvals | `chat.*` | done |
| Live agents across projects | `live.list`, topic `live` | done |
| Past conversations | `history.list`, `history.read`, `chat.resume` | done |
| `@` files, folders, past chats | `complete.index`, `history.list` | done |
| `/` agent commands, skills, Vibe actions | `chat.get.commands`, `complete.index` | done |
| Files panel (browse, read) | `files.list`, `/v1/file` | done |
| Run commands | `job.*` | done |
| Previews | `previews.list` | done |
| Model, effort and mode choice | `agents.list` config, `chat.start` choices, `chat.config` | done |
| Branch picker, new branch or worktree | `git.branches`, `git.switch`, `git.worktree` | done |
| Images and file attachments | `POST /v1/upload` + `chat.send.attachments` | planned |
| Changes panel (git status, diffs, commit) | `git.status`, `git.diff`, `git.commit`, topic `git:<project>` | planned |
| Editing files | `file.write` with the file's revision | planned |
| Interactive terminal tabs (PTY) | `pty.*`, topics `pty:<id>`, `ptys:<project>` | done |
| Export a conversation | `history.read` (markdown) | done |
| Settings | `settings.get` / `settings.set` for the agent-facing ones | planned |
| Browser panel | not planned: it needs the desktop's web view |
