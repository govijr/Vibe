#!/usr/bin/env python3
"""A gx extension: an MCP server that gives the agent new tools.

No dependencies; runs on the Python that ships with macOS (3.9+).
gx starts it through the agent and talks to it over stdin/stdout, one JSON
message per line. Print logs to stderr only: stdout is the protocol.

Add a tool by writing a function and decorating it with @tool. Return a
string for text, `image(png_bytes)` for a picture, or raise ToolError to
report a failure the agent should see.
"""
import base64
import json
import sys
import traceback

NAME = "my-extension"
VERSION = "0.1.0"
INSTRUCTIONS = "Describe here, for the agent, when to use these tools."

TOOLS = {}


class ToolError(Exception):
    """A failure to report back to the agent as the tool's result."""


def image(data, mime="image/png"):
    return {"type": "image", "data": base64.b64encode(data).decode(), "mimeType": mime}


def tool(description, params=None, required=()):
    """Register a function as a tool.

    params maps each argument name to (JSON type, description), e.g.
    {"text": ("string", "Text to count")}. Names in `required` must be given.
    """

    def register(fn):
        props = {k: {"type": t, "description": d} for k, (t, d) in (params or {}).items()}
        TOOLS[fn.__name__] = (
            fn,
            {
                "name": fn.__name__,
                "description": description,
                "inputSchema": {"type": "object", "properties": props, "required": list(required)},
            },
        )
        return fn

    return register


# ---------- your tools ----------


@tool("Count the words in a piece of text.", {"text": ("string", "Text to count")}, required=["text"])
def word_count(text):
    return f"{len(text.split())} words"


# ---------- protocol (no need to edit below) ----------


def content(value):
    if isinstance(value, dict) and value.get("type") == "image":
        return [value]
    if isinstance(value, list):
        return [v if isinstance(v, dict) else {"type": "text", "text": str(v)} for v in value]
    return [{"type": "text", "text": "" if value is None else str(value)}]


def answer(msg):
    method = msg.get("method")
    params = msg.get("params") or {}
    if method == "initialize":
        return {
            "protocolVersion": params.get("protocolVersion", "2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "version": VERSION},
            "instructions": INSTRUCTIONS,
        }
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": [schema for _, schema in TOOLS.values()]}
    if method == "tools/call":
        name = params.get("name")
        if name not in TOOLS:
            raise LookupError(f"Unknown tool: {name}")
        fn, _ = TOOLS[name]
        try:
            return {"content": content(fn(**(params.get("arguments") or {})))}
        except ToolError as e:
            return {"content": [{"type": "text", "text": str(e)}], "isError": True}
        except Exception as e:  # a bug in a tool shouldn't stop the server
            traceback.print_exc(file=sys.stderr)
            return {"content": [{"type": "text", "text": f"{type(e).__name__}: {e}"}], "isError": True}
    raise LookupError(f"Method not found: {method}")


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if "id" not in msg:
            continue  # a notification; nothing to send back
        try:
            reply = {"jsonrpc": "2.0", "id": msg["id"], "result": answer(msg)}
        except LookupError as e:
            reply = {"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": str(e)}}
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
