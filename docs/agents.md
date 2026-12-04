# Agents

gx drives coding agents over the [Agent Client Protocol](https://agentclientprotocol.com) (ACP). Pick one from the model menu, the command palette (**Switch to …**) or **Settings → Agent**. gx remembers your choice.

To continue a conversation with a different agent, open the model menu and choose an agent under **Continue conversation with**. gx starts a new session in the same workspace and prepares a selection of earlier turns as an editable prompt. The selection has a 48,000-byte limit and favors the original request and recent complete turns; it says when turns were omitted. Review and send it when ready. The original session remains in its agent's history when that agent supports history. Attachments are identified by name in the transcript; attach them again if the new agent needs their contents. The workspace and its uncommitted changes stay in place. Switching back starts another new session, so prompt cache reuse is not guaranteed.

## Start without a folder

Choose **No folder** on the opening screen, in the workspace switcher, or in the command palette. You can also use **File → New Workspace (No Folder)**. Each one starts empty, next to any workspaces you already have open.

Tell the agent what you want to build. gx creates a dedicated directory under `~/.gx/workspaces/` and uses it for the agent, Files, and the terminal. Files stay there when you close gx; you can reopen the workspace from the switcher.

In these workspaces, agents that support MCP over stdio get two built-in tools: `workspace_info` finds the project root, and `workspace_setup` creates relative directories such as `src`, `public`, and `tests`. The agent uses its usual coding tools to write files and run the project.

## Built in

| Agent | How gx starts it | Needs |
| --- | --- | --- |
| fx | `~/.local/bin/fx acp` (or `fx` on PATH, or `$FX_BIN`) | fx |
| OpenCode | `~/.opencode/bin/opencode acp` (or `opencode`, or `$OPENCODE_BIN`) | OpenCode |
| Claude Code | `claude-agent-acp` if installed, else `npx -y @agentclientprotocol/claude-agent-acp` (or `$CLAUDE_ACP_BIN`) | Node.js |
| Gemini CLI | `gemini --acp` if installed, else `npx -y @google/gemini-cli --acp` (or `$GEMINI_BIN`) | Node.js |
| Codex | `codex-acp` if installed, else `npx -y @agentclientprotocol/codex-acp` (or `$CODEX_ACP_BIN`) | Node.js |

If you have the agent's own CLI installed (`claude` or `codex`), gx tells the adapter to use it through `CLAUDE_CODE_EXECUTABLE` or `CODEX_PATH`. That way it runs your version with your login, and doesn't need its own downloaded copy. Set either variable yourself to choose a different binary.

The npx route downloads the adapter the first time, so the first start is slow. If that first start is interrupted, npx can leave a damaged copy behind. gx then says so, and deleting `~/.npm/_npx` fixes it. To pin a version or start faster, install it globally:

```bash
npm i -g @agentclientprotocol/claude-agent-acp @agentclientprotocol/codex-acp
```

## More agents: the ACP registry

**Browse agents…** (at the bottom of the agent list, or in the command palette) lists every agent in the official [ACP registry](https://agentclientprotocol.com): Cursor, Google Antigravity, Grok Build, GitHub Copilot, Qwen Code, Kimi, goose, Junie, Cline and more. Click **Install**, check where it comes from, then **Confirm**.

- gx installs each agent into `~/.gx/agents/<id>/<version>/`, in this order of preference:
  - **Downloads** (Cursor, Antigravity, …): the archive is fetched over https and checked against its published sha256 when the registry lists one.
  - **npm packages** (Grok Build, Copilot, …): installed with `npm install` into that folder. They don't go through the shared npx cache.
  - **Python packages**: run with `uvx`.
- Each install is built in a temporary folder and moved into place only when it's complete. An interrupted install leaves nothing half-written.
- Versions are pinned to what the registry lists. When the registry has a newer one, the agent shows **update**. **Remove** deletes its folder.
- Installed agents join the agent list like the built-ins. Logging in works the same way (see below): Cursor and Grok open your browser.
- gx keeps a copy of the registry in `~/.gx/acp-registry.json`, so the list still shows when you're offline. `GX_ACP_REGISTRY` points it at another URL or file.
- An `agents.json` entry with the same id replaces an installed agent.

## Logging in

If an agent needs you to log in, gx shows the login methods it offers instead of starting a conversation:

- **Terminal logins** (Claude subscription, Anthropic Console, OpenCode): gx runs the agent's login command in the terminal panel. When it finishes, gx starts the conversation. Click **I've logged in** if it doesn't.
- **Other logins** (ChatGPT for Codex, Google for Gemini): gx asks the agent to log in, which usually opens your browser.
- **API keys:** set the variable the agent reads (for example `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` / `CODEX_API_KEY`, or `GEMINI_API_KEY`) in your shell profile. gx takes your login shell's environment, or you can put it in the agent's `env` in `agents.json` (below).

If an agent fails to start, gx shows the last lines it printed to stderr.

## Checkpoints: each turn's changes, and Undo

gx copies your project's files just before each prompt goes to the agent, and again when the agent's turn ends. Under every turn that changed something you'll see:

- **N files +a −r**: opens that turn's diff in the main pane, one file at a time.
- **Undo**: click once, then again to confirm. The files go back to how they were before that turn. Later turns' changes go too, and so do any edits you made since. Undo first saves the files as they are, so **Redo** brings them back. Redo is offered until you send your next prompt.

After an Undo or Redo, your next prompt starts with a short note telling the agent the files changed under it.

- The copies live in a separate git repository under `~/.gx/checkpoints/`. Your project's own `.git` (branches, staging area, stashes) is never touched, and folders that aren't git repositories work too.
- Files your `.gitignore` excludes are never copied or undone. Neither are `node_modules`, `target`, `.venv`, `venv`, `__pycache__` and `.next`.
- A prompt waits up to 3 seconds for its first copy. In a very large folder the first copy can take longer, and then the prompt goes anyway.
- Checkpoints are off for remote (SSH) folders, and for your home folder or any folder that contains `~/.gx`. Set `GX_CHECKPOINTS=0` to turn them off everywhere.
- Reopened conversations keep their checkpoints.

## How much the agent may do without asking

Agents check with you before acting. Claude Code, Codex and Gemini have permission modes of their own (Claude Code's Manual, Accept edits, Plan, Auto and Bypass permissions, for example): set them with the mode picker under the prompt box, and gx leaves those agents' questions to you.

For other agents, a second picker beside the mode picker sets how many of those checks gx answers for you:

- **Ask first** (the default): every check comes to you.
- **Auto-accept edits**: reading, searching and changing files go ahead. Running commands, fetching from the web and anything else still ask.
- **Full access**: everything goes ahead, commands included. Use it in folders you can restore, for example with checkpoints' Undo.

The setting belongs to the conversation and is kept when you reopen it. **Use … for new conversations here** at the bottom of the menu makes it the project's default; task worktrees share their project's default. Requests gx answers show in the conversation as *Allowed (auto-edit)*. gx picks the agent's "allow once" option, so the agent never keeps a standing yes after you change the setting.

This works through ACP's permission requests, so it behaves the same with every agent. gx's own questions, such as controlling other apps with computer use, always ask. Settings are saved in `~/.gx/access.json`.

## Adding your own

Any ACP agent can be added in `~/.gx/agents.json`. gx picks up changes right away. There's no need to restart.

```json
{
  "agents": {
    "gemini": {
      "label": "Gemini CLI (pinned)",
      "command": "npx",
      "args": ["-y", "@google/gemini-cli@0.71.1", "--acp"]
    },
    "my-agent": {
      "label": "My agent",
      "command": "~/bin/my-agent",
      "args": ["acp"],
      "env": { "MY_AGENT_LOG": "debug" },
      "installHint": "Build it with: make install"
    }
  }
}
```

- `command` is a program name looked up on PATH (plus Homebrew, `~/.local/bin`, `~/.npm-global/bin` and `~/.bun/bin`), or a path. A leading `~/` means your home folder.
- An entry with a built-in's id (`fx`, `opencode`, `claude`, `codex`, `gemini`) replaces that built-in, as the pinned Gemini above does.
- `"disabled": true` hides an entry.

### Cursor, Grok and Antigravity

All three are in the ACP registry: install them from **Browse agents…**. OpenCode can also use xAI's Grok models through its own xAI provider.

## What gx uses from each agent

gx reads these from the agent when it starts, so features appear only where the agent supports them:

- Image prompts, MCP over HTTP or SSE, and deleting conversations.
- Conversation history (`sessionCapabilities.list`) and reopening past conversations (`loadSession`).
- Models and modes, from `configOptions` or the older `models` and `modes` fields.
- Reasoning effort (a `thought_level` option, such as Claude's `effort` or Codex's `reasoning_effort`), shown under **Reasoning** in the model menu.

The history sidebar lists conversations from the selected agent. On a local project, use **All folders** to see that agent's history across folders, or **This folder** for the current project. Opening a conversation uses the folder where it was started.

## Control Vibe from an external agent

The [automation guide](automation.md) covers the CLI, local socket protocol, and MCP setup for controlling the running IDE.
