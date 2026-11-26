---
name: gx-extension
description: Build an extension for the gx desktop app, meaning an MCP server that gives gx's coding agents new tools (a simulator, a device, an API, a local service). Use when the user asks to make, add or fix a gx extension, gx tool, or an MCP server for gx.
---

# Building a gx extension

A gx extension is an **MCP server**. gx passes the servers listed in its config to whichever agent it runs (fx, OpenCode, …), so the tools work with every agent. Panels and an install manifest are planned but don't exist yet. Don't promise them.

Full docs: `docs/extensions.md` in the gx repository.

## Steps

1. **Pin down the tools.** Agree with the user on 2–6 small tools: what each does, its arguments, what it returns. Prefer narrow tools ("take a screenshot", "open a URL") over one tool with a `mode` argument.

2. **Start from the template.** Copy `templates/server.py` (next to this file) to the extension's folder, for example `~/gx-extensions/<name>/server.py`. It is a complete MCP server for stdio with no dependencies, and runs on macOS's system Python 3.9. Set `NAME`, `VERSION` and `INSTRUCTIONS`, delete the example `word_count` tool, and add the real ones:

   ```python
   @tool("What it does and when to use it.", {"arg": ("string", "What it is")}, required=["arg"])
   def my_tool(arg):
       return "short text result"          # or image(png_bytes), or raise ToolError("what to do next")
   ```

   - Keep stdout for the protocol; log with `print(..., file=sys.stderr)`.
   - Write the template to support Python 3.9: no `match`, no `X | None` hints.
   - Shell out with `subprocess.run([...], capture_output=True, timeout=...)` and turn failures into `ToolError` with a message that says how to fix it.
   - Return short text. Cut long output and say how to get the rest.
   - If the user prefers Node or wants the official SDKs (`mcp` for Python, `@modelcontextprotocol/sdk` for Node), use them instead. The registration step stays the same.

3. **Test it over stdin before registering it:**

   ```bash
   printf '%s\n' \
     '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
     '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
     '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"TOOL","arguments":{}}}' \
     | python3 server.py
   ```

   Every line out must be valid JSON. Call each tool at least once, including a failing case.

4. **Register it with gx.** Servers live in `~/.gx/mcp.json` (the user's, on by default) or a project's `.mcp.json` (off until the user clicks Allow in gx settings). Read the file first and **add** an entry. Don't overwrite other servers. Confirm with the user before editing their config.

   ```json
   { "mcpServers": { "<name>": { "command": "python3", "args": ["/absolute/path/server.py"] } } }
   ```

   `~/` and `${VAR}` are expanded in values. Use absolute paths for anything else.

5. **Tell the user how to try it.** Open a new conversation in gx (⌘N): agents only pick up tools when a conversation starts. The server is listed in Settings (⌘,) → Tools, where it can be switched off. With OpenCode, MCP tool calls show as an "Execute" step.

## Built-in tools to reuse

gx ships `gx-browser`: `browser_open`, `browser_read`, `browser_find`, `browser_click`, `browser_type`, `browser_navigate` and `browser_eval` drive the browser panel. If an extension needs a web page (a local dev server, a dashboard), tell the agent to use those tools rather than building a browser into the extension.

## Example

`examples/ios-simulator/server.py` in the gx repository is a finished extension built from the template: `sim_list`, `sim_boot`, `sim_screenshot` (which returns an image), `sim_open_url` and `sim_launch` over `xcrun simctl`. Use it as a model for tools that wrap a command-line program.
