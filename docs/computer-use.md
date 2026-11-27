# Computer use

gx can let the agent see and use other apps on your Mac. It uses [agent-desktop](https://github.com/vercel-labs/agent-desktop), which reads apps through the macOS accessibility tree instead of screenshots and pixel guessing. Every agent gets it (fx, OpenCode, Claude Code, Codex and any you add).

## Turning it on

1. Install agent-desktop: `brew install agent-desktop` or `npm i -g agent-desktop`.
2. Run `agent-desktop permissions --guide` and grant Accessibility. Agents run inside gx, so macOS may ask to allow **gx** too.
3. Open **Settings (⌘,) → Tools** and turn on **Computer use**.

It's off by default.

## It doesn't fill up the model's context

agent-desktop has about 60 tools. gx never puts them in the agent's tool list. The agent always sees just two gx tools, `gx_search_tools` and `gx_use_tool`. It searches when it needs something ("desktop snapshot", "desktop click") and gets back at most three tool schemas. A conversation that never touches another app pays nothing, and one that does only loads the tools it actually uses.

gx also starts agent-desktop on first use, not when gx opens.

## Asking first

Every call goes through gx before it reaches agent-desktop:

- **Per app.** The first time a conversation touches an app, gx asks: *"Claude Code wants to use Finder"*, with **Allow for this conversation** or **Don't allow**. Each app needs its own OK.
- **Refs stay with their app.** An action on an element (`@s1:e4`) counts against the app whose snapshot it came from. A ref from an unknown snapshot is refused, so a ref can't reach an app you didn't allow.
- **Whole screen** (screenshots or snapshots with no app, raw mouse clicks) is a separate, broader OK that covers every app.
- **Clipboard** reads and writes need their own OK, even with the whole screen allowed.
- **New conversation, new OKs.** Turning computer use off refuses anything still waiting.
- Listing apps and windows (names only) doesn't ask.

Some tools aren't offered at all: `batch` (it could run many commands past these checks), sandboxes, sessions, notifications, and the raw key/mouse up/down commands.

## Real mouse and keyboard

By default agent-desktop acts through accessibility, without moving your pointer or typing into whatever has focus. Some actions (hover, drag, raw mouse clicks) need the real mouse. Turn on **Real mouse and keyboard** under Computer use to allow them. gx then starts agent-desktop with `--headed`.

## Privacy

Snapshots, screenshots and clipboard reads can contain anything on screen, and they go to the agent's model. Only allow apps you're happy to share with it.
