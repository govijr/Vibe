# Extending gx

gx gives agents new abilities through **MCP servers**: small programs that offer the agent tools. A server you add to gx is handed to whichever agent you use (fx, OpenCode, Claude Code, Codex, or [one you add](agents.md)), so you write a tool once and every agent can use it.

The built-in browser works the same way: gx runs its own MCP server, and that's how an agent opens pages, reads them and clicks around in the browser panel.

An extension can also have a [panel](#panels): a web page gx shows in a dock, next to the browser and terminal.

## Reels

Install **Reels** from Browse and open its panel. Choose Instagram or TikTok
at the top. On macOS, it uses the same website data store as the built-in
browser, including cookies you imported there. To import a sign-in, choose
**Import sign-in**, select a browser and the sites, then reload the panel.
You can also sign in on the website directly. The panel keeps login and
verification pages intact, and hides selected navigation on the video sites.
The sites may change their layouts, and some sessions may require another
sign-in. Reels currently requires macOS; other extension panels stay isolated.

## The Extensions panel

Click the puzzle piece in the top bar (or press ⇧⌘X) to open it.

- **Browse** lists the gx catalog. **Install** shows the command it will run, then adds the extension to `~/.gx/mcp.json` and puts any files it ships in `~/.gx/extensions/<id>/`. Start a new conversation to use it.
- **Installed** is the same list as Settings → Tools, with an On/Off switch for each server, and **Open** and **Pin** for each one with a panel. **Pin** puts a button for the panel in the top bar, beside the puzzle piece; it needs the extension to have an [icon](#panels). In Browse, installed extensions with a panel show **Open** too, and ones whose catalog entry gained a panel show **Update**, which refreshes their files and leaves your `mcp.json` entry alone.
- **Create** either fills in the message box so the agent builds an extension for you, or copies the template to `~/.gx/extensions/my-extension/` and adds it to your tools.

The catalog is `index.json` in the public [gx-extensions](https://github.com/govijr/gx-extensions) repository, read from GitHub. To list your extension, add an entry there with a pull request; its README describes the fields. [`catalog/index.json`](../catalog/index.json) here is the copy built into gx for when GitHub can't be reached: update it when releasing, along with `BUNDLED_FILES` in `src/extensions.rs` for any files an entry ships.

## Contents

- [Five-minute extension](#five-minute-extension)
- [Adding servers to gx](#adding-servers-to-gx)
- [Writing tools agents use well](#writing-tools-agents-use-well)
- [Testing](#testing)
- [The built-in browser tools](#the-built-in-browser-tools)
- [Panels](#panels)
- [Example: iOS Simulator](#example-ios-simulator)
- [Using an agent to build extensions](#using-an-agent-to-build-extensions)
- [Reference](#reference)

## Five-minute extension

1. Copy the template, a complete server with no dependencies:

   ```bash
   mkdir -p ~/gx-extensions/notes
   cp skills/gx-extension/templates/server.py ~/gx-extensions/notes/server.py
   ```

2. Add a tool. A tool is a Python function with `@tool` on it:

   ```python
   import os  # at the top, with the other imports

   @tool("Save a note for later.", {"text": ("string", "The note")}, required=["text"])
   def save_note(text):
       with open(os.path.expanduser("~/notes.txt"), "a") as f:
           f.write(text + "\n")
       return "Saved"
   ```

   Return a string for text, `image(png_bytes)` to show the agent a picture, or `raise ToolError("…")` to report a problem.

3. Tell gx about it. Open **Settings (⌘,) → Tools → Edit servers…**, or edit `~/.gx/mcp.json` directly:

   ```json
   {
     "mcpServers": {
       "notes": {
         "command": "python3",
         "args": ["~/gx-extensions/notes/server.py"]
       }
     }
   }
   ```

4. Start a new conversation (⌘N) and ask the agent to save a note. Agents pick up tools when a conversation starts, so a running conversation won't see new ones.

## Adding servers to gx

gx reads servers from two places:

| File | Who it's for | Starts |
| --- | --- | --- |
| `~/.gx/mcp.json` | You, in every project | On |
| `.mcp.json` in the project folder | Everyone working on that project | Off until you click **Allow** in settings |

Project servers stay off until you allow them, because cloning a repository shouldn't be enough to run commands on your Mac.

Both files use the `mcpServers` format Claude Desktop, Cursor and Claude Code use, so you can paste existing configs in as they are.

```json
{
  "mcpServers": {
    "local-tool": {
      "command": "npx",
      "args": ["-y", "some-mcp-server"],
      "env": { "API_KEY": "${MY_API_KEY}" }
    },
    "remote-tool": {
      "type": "http",
      "url": "https://example.com/mcp",
      "headers": { "Authorization": "Bearer ${TOKEN}" }
    },
    "paused": { "command": "python3", "args": ["x.py"], "disabled": true }
  }
}
```

- `${VAR}` takes the value of an environment variable, and `${VAR:-fallback}` gives a fallback if it isn't set. A leading `~/` means your home folder.
- Settings has an **On/Off** switch for each server. Changes apply from the next conversation.
- A server with a bad entry is skipped, and settings shows what's wrong.

### Which agents support what

| | Local (`command`) | Remote (`"type": "http"`) | Remote (`"type": "sse"`) |
| --- | --- | --- | --- |
| fx | Yes | Yes | No |
| OpenCode | Yes | Yes | No |
| Claude Code, Codex, others | Yes | Whatever the agent reports | Whatever the agent reports |

gx reads this from each agent when it starts. A server the current agent can't use is marked in red in settings and isn't passed to it.

Computer use (letting the agent operate other Mac apps) is built in too. See [computer-use.md](computer-use.md).

## Writing tools agents use well

- **Describe when to use the tool, not just what it does.** The description is all the agent knows. "Take a screenshot of a running simulator" beats "screenshot".
- **Give parameters plain names and a one-line description each.** Mark only what's truly needed as required.
- **Return short, useful text.** Summarise, cut long output, and say how to get more (for example "call `x` with `page: 2`").
- **Report failures as results.** `raise ToolError("No simulator is running. Call sim_boot first.")` tells the agent what to do next. A crash tells it nothing.
- **Use `INSTRUCTIONS`** to explain how your tools fit together. Agents read it when they connect.
- **Keep stdout for the protocol.** Write logs to stderr (`print(..., file=sys.stderr)`).

### Things to know

- **PATH.** When gx is opened from the Dock it uses your shell's `PATH`, so `npx`, `uvx` and `node` are found. If a command still isn't found, use its full path (`which npx`).
- **Images.** Tools can return images. Whether the agent can look at them depends on the model, so check that your model can read images.
- **Working folder.** The server starts in the agent's working folder, which is the project gx has open.
- **Lifetime.** The agent starts the server for a conversation and stops it afterwards, so keep state in files if it has to last.

## Testing

You can talk to a server by hand before adding it. Each line in is one JSON-RPC message:

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"word_count","arguments":{"text":"a b c"}}}' \
  | python3 server.py
```

For a visual tester, the official MCP Inspector works with any server:

```bash
npx @modelcontextprotocol/inspector python3 server.py
```

Then add the server to gx, start a new conversation, and ask the agent to use the tool. With OpenCode, MCP tools show as an **Execute** step. Expand it to see the call.

## The built-in browser tools

gx's own server, `gx-browser`, lets the agent use the browser panel, terminal drawer and Run button. It advertises two tools to keep the agent's context small.

- `gx_search_tools` takes a task description or tool name and returns up to three matching tool schemas.
- `gx_use_tool` invokes a discovered tool by its exact `name` and `arguments`.

For example, search with `{"query":"browser click"}`, then invoke with `{"name":"browser_click","arguments":{"ref":7}}`. The browser capabilities below are available through discovery. Direct calls to existing tool names continue to work.

Browser access is on by default and can be turned off immediately in **Settings → Tools**. **Take over** cancels pending browser calls and pauses further agent input. Clicking the page or address bar also takes control. Choose **Resume agent** when you finish.

| Tool | What it does |
| --- | --- |
| `browser_open` | Opens a URL (or `example.com`, `localhost:3000`) and waits until it can be used. Images and the like may still be loading, and the answer says so |
| `browser_read` | Returns the page's URL, title and visible text |
| `browser_find` | Lists links, buttons, fields and other clickable things, each with a `[ref]` number, role, name and state. Covers shadow DOM and same-site frames, and groups controls inside an open dialog. `query` filters by name; `only_new` lists only what appeared since the last call (a menu that just opened) |
| `browser_click` | Clicks an element by `ref` with a real mouse click, then waits for its effect or the page it opens (see below). Fails if the element is disabled or covered, unless `force: true` |
| `browser_type` | Types into a field or rich-text editor by `ref` with real key presses, or picks a `<select>` option by its text; `submit: true` presses Enter. Says so if the field ends up showing something else |
| `browser_press` | Presses a key such as `Enter`, `Escape`, `ArrowDown` or `Shift+Tab`, optionally after focusing a `ref` |
| `browser_navigate` | `back`, `forward` or `reload` |
| `browser_wait` | Waits up to 45 seconds (10 by default) for visible `text`, an element matching a CSS `selector`, or part of the `url`; `gone: true` waits for them to go away. Covers open shadow DOM and same-site frames |
| `browser_eval` | Runs a JavaScript expression in the page and returns the result |

On macOS, clicks, key presses, submitted text and back/forward/reload answer once their effect is over: something on the page changed, then nothing happened for 150 ms, with no requests, short timers, animations, scripts or "Loading…" placeholders from the action still under way. If nothing visibly changes, or something keeps going, gx answers after about 700 ms, or once a page the action opened has loaded. An action that opens a page waits for it for up to 15 seconds, even if its server is slow to answer. Elsewhere, gx always waits at least 700 ms.

A page can't tell when an `import()` is under way. If an action shows a placeholder gx doesn't recognise (say "Preparing view", with no spinner or `aria-busy`) while it imports code, the answer can come before the result. It recognises common English words, a trailing ellipsis, `aria-busy="true"`, `role="progressbar"` and class names containing `skeleton`, `spinner` or `loading`. Use `browser_wait` when you know what should appear.

It's a good model for your own servers: a few small tools, short text results, and refs that let the agent point at things.

A ref keeps naming the same element for as long as it stays on the page, so the agent doesn't need to list the page again before every action. Ref numbers are never reused, even after a navigation, so a ref from an old page fails with a clear error instead of hitting something else. If a framework replaces an element, its old ref fails and the agent must call `browser_find` again.

The panel is the system web view (WKWebView on macOS, WebView2 on Windows, WebKitGTK on Linux). On macOS clicks and key presses are real AppKit events, so pages see trusted input; elsewhere gx sends script events. Browser calls execute in order so typing, clicking and navigation cannot race with another agent call. A fallback to script input is reported in the result. `browser_console` and `browser_network` come from a script gx adds to each page: they see console output, uncaught errors, `fetch`, `XMLHttpRequest` (with response bodies) and the resources the page loaded. They don't see requests made by workers or iframes, and they see nothing on `data:` pages. Reports are limited so logging can't slow a page down: about 200 console lines and new requests a second, 2,000 characters a line, and the first 200,000 of a response body. Bodies of event streams, and of responses with no content type, aren't kept. A page can forge its own reports, so treat them as page content; the address bar never uses them, and messages from embedded frames are ignored on macOS.

On macOS, a load that fails ends right away: the panel says why and offers **Try again**, and the agent gets the error. Camera, microphone and screen capture requests are turned down on every platform.

Links and scripts that open a new window open a new tab in the panel. On macOS the two pages stay linked, as in other browsers: sign-in windows can report back through `window.opener`, named windows, forms posted to a new window and `noopener` work, and a page can close a tab that a page opened, which goes back to its opener. A new tab shows `about:blank` until its first page appears, since its opener could write into it before then. Pages can open a window only in response to a click or key press, up to about 20 tabs. On Windows and Linux, new tabs load the address without that link, so sign-ins that need it don't finish.

When a page opens or closes the tab being shown, the agent call under way says so and any calls waiting behind it don't run. If the tab changed between calls, the next call (other than `browser_open`) does nothing and says which page is showing. Some providers, such as Google, may refuse to sign people in inside an embedded browser like this one, whether or not the window is linked.

JavaScript alerts, confirmations and prompts appear as native sheets for the user to answer (macOS); while one is open, browser calls report that the page is waiting.

Use **Browser: sign in** in the command palette to sign in directly while agent access is paused. Sign-ins are kept in the system web view's store for gx, like a normal browser's, so they last across conversations. Starting or loading another conversation closes the panel's tabs and rotates its MCP credential.

### Importing cookies

On macOS, **Browser: import cookies…** in the command palette (also on the browser's empty page) brings over sites you're signed in to in Chrome, Arc, Brave, Edge, Vivaldi, Chromium or Firefox. Safari isn't supported: reading its cookies needs Full Disk Access.

- You pick the browser profile and each site; none is picked to begin with. Listing sites reads only their names and cookie counts. A site is a registered domain, so `alice.github.io` doesn't bring in `bob.github.io`.
- Only you can start an import; none of gx's agent tools or page messages can. For every browser but Firefox, macOS asks whether gx may use that browser's key in the Keychain. Choose **Allow** rather than **Always Allow** to be asked each time. Closing the dialog before the cookies are read cancels the import.
- Imported sign-ins are shared by the browser panels of **every gx workspace**, and agents there can act as you on those sites. Importing pauses browser access for the agent in this conversation until you choose **Resume agent**. It doesn't pause agents in other workspaces.
- `HttpOnly`, `Secure`, `SameSite`, host-only and expiry rules are kept. `HttpOnly` cookies stay hidden from page scripts and `browser_eval`, but other cookies, and what's on a signed-in page, can be read by the agent.
- Expired cookies, partitioned cookies and Firefox container cookies are skipped. Firefox doesn't keep session cookies in this database, so they aren't imported. Cookies without an expiry last until gx quits. Some sites tie a sign-in to one browser, or keep it outside cookies; sign in to those in gx.
- **Remove all browser data…** in the same dialog clears every site's cookies and stored data from gx's browser. Your other browsers aren't changed.

The other browser's database is copied to a private temporary folder, read with macOS's `sqlite3`, and the copy deleted when the read ends. If gx is force-quit or crashes mid-read, a `gx-cookies-…` folder can be left in the temporary folder.

To try the tools by hand while working on gx, start it with `GX_PRINT_BROWSER_MCP=1`; it prints the server's address and token to the terminal.

gx serves MCP over HTTP on `127.0.0.1`, on a random port, with a credential scoped to the conversation. Browser-origin requests are rejected, and access is checked when a call is admitted. Disabling browser access or taking control cancels queued and active browser calls.

## Panels

A panel is a web page the extension serves, shown in its own dock (the right one by default; drag its grip to move it). Declare it in `~/.gx/extensions/<id>/gx-extension.json`, where `<id>` is the extension's name in `mcp.json`:

```json
{ "name": "iOS Simulator", "icon": "icon.svg", "panel": { "command": "python3", "args": ["{dir}/server.py", "--panel", "{port}"] } }
```

- `icon` names an `.svg` or `.png` in the extension's folder. An extension needs one to be pinned to the top bar. Draw SVGs as black lines on a 24×24 `viewBox`, like gx's own icons: gx draws them in the top bar's colour, so they suit light and dark themes. PNGs show as they are, at 16 points.

- gx runs the command when you press **Open**, in the extension's folder, with `{dir}` and `{port}` filled in and the port also in `GX_PANEL_PORT`. Serve the page on `127.0.0.1` at that port; gx waits up to 20 seconds for it to listen.
- Ordinary extension pages run in a web view with a private, in-memory data store, so they never see the browser panel's sign-ins. The built-in Reels panel is the macOS-only exception described above. Clicks, scrolling and typing go to it directly, as in the browser panel.
- gx gives the page its look: a `<style id="gx-theme">` with CSS custom properties, kept current when you change theme or text size (a `gx-theme` event fires on `window` when it does), and `prefers-color-scheme` set to match. Style the page with them so it fits the app: `--gx-bg`, `--gx-surface`, `--gx-hover`, `--gx-border`, `--gx-text`, `--gx-body`, `--gx-muted`, `--gx-faint`, `--gx-accent`, `--gx-on-accent`, `--gx-danger`, `--gx-font`, `--gx-mono`, `--gx-font-size`, `--gx-small`, `--gx-radius` and `--gx-zoom`. It also sets `html, body` to gx's background, text colour, font and size, which your own CSS can build on. Give each property a fallback (`var(--gx-bg, #fff)`) so the page still looks right in a plain browser.
- Output goes to `panel.log` in the extension's folder. If the process stops, the panel shows the end of the log and a **Restart** button.
- Closing the panel with × stops the process, and so does quitting gx. Opening another tool in the same dock only hides it.
- The panel and the agent's MCP server are separate processes. Keep shared state somewhere both can see it (the simulator itself, a file, a local database).

In a catalog entry, `panel` has the same shape, and installing writes the manifest for you. A catalog entry's `icon` is a path in the repository, like `files`; installing copies it into the folder and names it in the manifest.

## Example: iOS Simulator

[`examples/ios-simulator/server.py`](../examples/ios-simulator/server.py) gives the agent the iOS Simulator. It's the template plus five tools on top of `xcrun simctl`:

| Tool | Does |
| --- | --- |
| `sim_list` | Lists simulators and which are running |
| `sim_boot` | Starts one and opens the Simulator app |
| `sim_screenshot` | Returns the screen as an image |
| `sim_open_url` | Opens a web page or deep link |
| `sim_launch` | Launches an app by bundle ID |

```json
{ "mcpServers": { "ios-simulator": { "command": "python3", "args": ["/path/to/gx/examples/ios-simulator/server.py"] } } }
```

Its panel (`server.py --panel PORT`) shows the simulator's screen, refreshed about twice a second, with a device picker and buttons to boot, shut down, open a URL and launch an app. What the agent does through the tools shows up there too, since both drive the same simulator. Clicking the screen, typing and the Home button need [idb](https://fbidb.io) (`brew install idb-companion && pipx install fb-idb`); without it the panel only watches. An Android version follows the same pattern with `adb`: `adb exec-out screencap -p` for screenshots, and `adb shell input tap X Y` and `adb shell input text …` for input.

## Using an agent to build extensions

[`skills/gx-extension/`](../skills/gx-extension/) is an agent skill: instructions plus the template, which a coding agent loads when you ask it to build a gx extension. It covers scaffolding the server, testing it over stdin and registering it with gx.

To install it for Claude Code, copy the folder into your skills directory:

```bash
cp -R skills/gx-extension ~/.claude/skills/
```

Other agents that support the Agent Skills format (a folder with a `SKILL.md`) can use it too. Check your agent's docs for where it loads skills from.

Then ask: *"Make a gx extension that converts currencies."*

## Reference

### Server entry

| Field | For | Meaning |
| --- | --- | --- |
| `command` | Local | Program to run (`python3`, `npx`, a full path) |
| `args` | Local | Its arguments |
| `env` | Local | Extra environment variables |
| `url` | Remote | The server's MCP endpoint |
| `type` | Remote | `"http"` (default for `url`) or `"sse"` |
| `headers` | Remote | Extra HTTP headers, for example `Authorization` |
| `disabled` | Both | `true` to skip it without deleting it |

### Files gx keeps

| Path | Holds |
| --- | --- |
| `~/.gx/mcp.json` | Your servers |
| `~/.gx/mcp-state.json` | Which servers you turned off, and which project servers you allowed |
| `~/.gx/pinned_extensions` | The extensions pinned to the top bar, one id a line |
