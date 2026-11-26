#!/usr/bin/env python3
"""iOS Simulator tools for gx: list, boot, screenshot, open URLs, launch apps.

An example gx extension built from skills/gx-extension/templates/server.py.
Needs Xcode (for `xcrun simctl`). Add it to ~/.gx/mcp.json:

    {"mcpServers": {"ios-simulator": {"command": "python3",
      "args": ["/path/to/examples/ios-simulator/server.py"]}}}
"""
import base64
import json
import os
import subprocess
import sys
import tempfile
import traceback

NAME = "ios-simulator"
VERSION = "0.1.0"
INSTRUCTIONS = (
    "Tools for the iOS Simulator on this Mac. Call sim_list to see devices, sim_boot to start one, "
    "sim_screenshot to see the screen, and sim_open_url / sim_launch to drive it. `device` can be a "
    "name, a UDID, or 'booted' for the running one."
)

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


# ---------- tools ----------


def simctl(*args, timeout=60):
    try:
        done = subprocess.run(["xcrun", "simctl", *args], capture_output=True, timeout=timeout)
    except FileNotFoundError:
        raise ToolError("xcrun isn't available. Install Xcode and its command line tools.")
    except subprocess.TimeoutExpired:
        raise ToolError(f"simctl {args[0]} took too long")
    if done.returncode != 0:
        raise ToolError(done.stderr.decode(errors="replace").strip() or f"simctl {args[0]} failed")
    return done.stdout


def devices():
    data = json.loads(simctl("list", "devices", "available", "-j"))
    for runtime, items in data["devices"].items():
        os_name = runtime.rsplit(".", 1)[-1].replace("-", " ", 1).replace("-", ".")
        for d in items:
            yield {"name": d["name"], "udid": d["udid"], "state": d["state"], "os": os_name}


def resolve(device):
    """A name, UDID or 'booted' → something simctl accepts."""
    if not device or device == "booted":
        return "booted"
    for d in devices():
        if device in (d["udid"], d["name"]):
            return d["udid"]
    raise ToolError(f"No simulator called {device!r}. Call sim_list to see them.")


DEVICE = {"device": ("string", "Device name, UDID, or 'booted' (the default)")}


@tool("List available simulators and whether they're running.")
def sim_list():
    rows = sorted(devices(), key=lambda d: (d["state"] != "Booted", d["os"], d["name"]))
    return "\n".join(f"{d['name']} ({d['os']}) - {d['state']} - {d['udid']}" for d in rows) or "No simulators"


@tool("Start a simulator and show the Simulator app.", {"device": ("string", "Device name or UDID")}, required=["device"])
def sim_boot(device):
    udid = resolve(device)
    try:
        simctl("boot", udid, timeout=120)
    except ToolError as e:
        if "current state: Booted" not in str(e):
            raise
    subprocess.run(["open", "-a", "Simulator"], capture_output=True)
    simctl("bootstatus", udid, "-b", timeout=180)
    return f"{device} is running"


@tool("Take a screenshot of a running simulator.", DEVICE)
def sim_screenshot(device="booted"):
    fd, path = tempfile.mkstemp(suffix=".png")
    os.close(fd)
    try:
        simctl("io", resolve(device), "screenshot", "--type=png", path)
        with open(path, "rb") as f:
            return image(f.read())
    finally:
        os.unlink(path)


@tool("Open a URL (a web page or an app's deep link) in a running simulator.",
      dict(DEVICE, url=("string", "URL to open")), required=["url"])
def sim_open_url(url, device="booted"):
    simctl("openurl", resolve(device), url)
    return f"Opened {url}"


@tool("Launch an installed app by bundle ID, e.g. com.apple.Preferences.",
      dict(DEVICE, bundle_id=("string", "The app's bundle identifier")), required=["bundle_id"])
def sim_launch(bundle_id, device="booted"):
    out = simctl("launch", resolve(device), bundle_id).decode().strip()
    return f"Launched {bundle_id} ({out})"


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
