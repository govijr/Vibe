# Agents

gx drives coding agents over the [Agent Client Protocol](https://agentclientprotocol.com) (ACP). Pick one from the model menu, the command palette (**Switch to …**) or **Settings → Agent**. gx remembers your choice.

## Built in

| Agent | How gx starts it | Needs |
| --- | --- | --- |
| fx | `~/.local/bin/fx acp` (or `fx` on PATH, or `$FX_BIN`) | fx |
| OpenCode | `~/.opencode/bin/opencode acp` (or `opencode`, or `$OPENCODE_BIN`) | OpenCode |
| Claude Code | `claude-agent-acp` if installed, else `npx -y @agentclientprotocol/claude-agent-acp` (or `$CLAUDE_ACP_BIN`) | Node.js |
| Codex | `codex-acp` if installed, else `npx -y @agentclientprotocol/codex-acp` (or `$CODEX_ACP_BIN`) | Node.js |

If you have the agent's own CLI installed (`claude` or `codex`), gx tells the adapter to use it through `CLAUDE_CODE_EXECUTABLE` or `CODEX_PATH`. That way it runs your version with your login, and doesn't need its own downloaded copy. Set either variable yourself to choose a different binary.

The npx route downloads the adapter the first time, so the first start is slow. If that first start is interrupted, npx can leave a damaged copy behind. gx then says so, and deleting `~/.npm/_npx` fixes it. To pin a version or start faster, install it globally:

```bash
npm i -g @agentclientprotocol/claude-agent-acp @agentclientprotocol/codex-acp
```

## Logging in

If an agent needs you to log in, gx shows the login methods it offers instead of starting a conversation:

- **Terminal logins** (Claude subscription, Anthropic Console, OpenCode): gx runs the agent's login command in the terminal panel. When it finishes, gx starts the conversation. Click **I've logged in** if it doesn't.
- **Other logins** (ChatGPT for Codex): gx asks the agent to log in, which usually opens your browser.
- **API keys:** set the variable the agent reads (for example `ANTHROPIC_API_KEY`, or `OPENAI_API_KEY` / `CODEX_API_KEY`) in your shell profile. gx takes your login shell's environment, or you can put it in the agent's `env` in `agents.json` (below).

If an agent fails to start, gx shows the last lines it printed to stderr.

## Adding your own

Any ACP agent can be added in `~/.gx/agents.json`. gx picks up changes right away. There's no need to restart.

```json
{
  "agents": {
    "gemini": {
      "label": "Gemini CLI",
      "command": "gemini",
      "args": ["--experimental-acp"]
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
- An entry with a built-in's id (`fx`, `opencode`, `claude`, `codex`) replaces that built-in, for example to pin `npx -y @agentclientprotocol/claude-agent-acp@0.113.0`.
- `"disabled": true` hides an entry.

### Cursor and Grok

- **Cursor:** add the Cursor CLI here once it speaks ACP. Check its docs for the flag. Until then it needs an adapter that turns its headless JSON output into ACP.
- **Grok:** OpenCode can use xAI's Grok models. Set up the xAI provider in OpenCode, and Grok shows up in gx's model menu under OpenCode.

## What gx uses from each agent

gx reads these from the agent when it starts, so features appear only where the agent supports them:

- Image prompts, MCP over HTTP or SSE, and deleting conversations.
- Conversation history (`sessionCapabilities.list`) and reopening past conversations (`loadSession`).
- Models and modes, from `configOptions` or the older `models` and `modes` fields.
- Reasoning effort (a `thought_level` option, such as Claude's `effort` or Codex's `reasoning_effort`), shown under **Reasoning** in the model menu.
