#!/usr/bin/env python3
"""iOS Simulator tools for gx: list, boot, screenshot, open URLs, launch apps.

An example gx extension built from skills/gx-extension/templates/server.py.
Needs Xcode (for `xcrun simctl`). Add it to ~/.gx/mcp.json:

    {"mcpServers": {"ios-simulator": {"command": "python3",
      "args": ["/path/to/examples/ios-simulator/server.py"]}}}

`server.py --panel PORT` serves gx's panel for it instead: the simulator's
screen, live, with buttons to boot, open URLs and launch apps. Clicks, typing
and the Home button work when Meta's `idb` is installed.
"""
import base64
import json
import os
import shutil
import threading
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


# ---------- panel (gx runs `server.py --panel PORT`) ----------

PAGE = r"""<!doctype html>
<html><head><meta charset="utf-8"><title>iOS Simulator</title>
<style>
  /* gx fills in --gx-* with its theme; the fallbacks are for a plain browser. */
  :root { --bg:var(--gx-bg,#fff); --surface:var(--gx-surface,#f5f5f7); --hover:var(--gx-hover,#f2f2f4); --border:var(--gx-border,#ebebef);
          --text:var(--gx-text,#1d1d1f); --body:var(--gx-body,#3a3a3c); --muted:var(--gx-muted,#8a8a8e); --faint:var(--gx-faint,#c7c7cc);
          --accent:var(--gx-accent,#4a6cf7); --on-accent:var(--gx-on-accent,#fff); --danger:var(--gx-danger,#c0392b);
          --size:var(--gx-font-size,13px); --small:var(--gx-small,11.5px); --radius:var(--gx-radius,8px); }
  * { box-sizing:border-box; }
  html, body { height:100%; margin:0; }
  body { font:var(--size)/1.4 var(--gx-font,-apple-system, system-ui, sans-serif); color:var(--body); background:var(--bg); display:flex; flex-direction:column; }
  header, footer { display:flex; gap:6px; align-items:center; padding:0 0 8px; flex-wrap:wrap; }
  footer { padding:8px 0 0; }
  .row { display:flex; gap:6px; flex:1 1 200px; min-width:0; }
  select, input { font:inherit; color:var(--text); border:1px solid var(--border); background:var(--surface); border-radius:var(--radius); padding:5px 9px; min-width:0; outline:none; }
  input:focus, select:focus { border-color:var(--accent); }
  input::placeholder { color:var(--faint); }
  input { flex:1; }
  select { flex:1 1 140px; }
  button { font:inherit; color:var(--body); border:0; background:transparent; border-radius:var(--radius); padding:5px 9px; cursor:pointer; white-space:nowrap; }
  button:hover { background:var(--hover); color:var(--text); }
  button.primary { background:var(--accent); color:var(--on-accent); }
  button:disabled { color:var(--faint); cursor:default; background:transparent; }
  main { flex:1; min-height:0; display:flex; align-items:center; justify-content:center; padding:12px; background:var(--surface); border-radius:calc(var(--radius) * 1.5); position:relative; }
  #screen { max-width:100%; max-height:100%; border-radius:calc(var(--radius) * 3); box-shadow:0 0 0 1px var(--border); background:#000; display:none; }
  #screen.taps { cursor:pointer; }
  #note { color:var(--muted); text-align:center; max-width:320px; }
  #status { color:var(--muted); font-size:var(--small); padding:6px 2px 0; min-height:calc(var(--small) * 1.4 + 6px); overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  #status.bad { color:var(--danger); }
  body { padding:0 2px 2px; }
</style></head><body>
<header>
  <select id="device"></select>
  <button id="boot" class="primary">Boot</button>
  <button id="shutdown">Shut down</button>
  <button id="home" title="Home (needs idb)">Home</button>
</header>
<main><img id="screen" alt=""><div id="note">Loading simulators…</div></main>
<div id="status"></div>
<footer>
  <div class="row"><input id="url" placeholder="URL or deep link"><button id="open">Open</button></div>
  <div class="row"><input id="bundle" placeholder="Bundle ID, e.g. com.apple.Preferences"><button id="launch">Launch</button></div>
</footer>
<script>
const $ = id => document.getElementById(id);
let devices = [], caps = {}, udid = localStorage.getItem("udid") || "", busy = false;
const status = (text, bad) => { $("status").textContent = text || ""; $("status").className = bad ? "bad" : ""; };
async function api(path, body) {
  const r = await fetch(path, body ? { method: "POST", body: JSON.stringify(body) } : {});
  const j = await r.json().catch(() => ({ error: r.statusText }));
  if (!r.ok || j.error) throw new Error(j.error || r.statusText);
  return j;
}
const current = () => devices.find(d => d.udid === udid);
async function loadDevices() {
  try {
    const j = await api("/api/devices");
    devices = j.devices; caps = j.caps;
    if (!current()) udid = (devices.find(d => d.state === "Booted") || devices[0] || {}).udid || "";
    const sel = $("device");
    sel.innerHTML = "";
    for (const d of devices) {
      const o = document.createElement("option");
      o.value = d.udid; o.textContent = `${d.state === "Booted" ? "● " : ""}${d.name} · ${d.os}`;
      sel.appendChild(o);
    }
    sel.value = udid;
    render();
  } catch (e) { $("note").textContent = e.message; }
}
function render() {
  const d = current(), on = d && d.state === "Booted";
  $("boot").disabled = !d || on || busy;
  $("shutdown").disabled = !on || busy;
  $("home").disabled = !on || !caps.idb;
  $("home").title = caps.idb ? "Home" : "Needs idb";
  for (const id of ["open", "launch", "url", "bundle"]) $(id).disabled = !on;
  $("screen").classList.toggle("taps", !!caps.idb);
  if (!devices.length) { $("note").textContent = "No simulators. Add one in Xcode (Window > Devices and Simulators)."; }
  else if (!on) { $("screen").style.display = "none"; $("note").style.display = ""; $("note").textContent = busy ? "Starting…" : `${d.name} isn't running. Press Boot.`; }
}
let frameTimer = null;
async function frame() {
  clearTimeout(frameTimer);
  const d = current();
  if (d && d.state === "Booted") {
    try {
      const r = await fetch(`/api/screen?udid=${encodeURIComponent(udid)}&t=${Date.now()}`);
      if (r.ok) {
        const url = URL.createObjectURL(await r.blob());
        const img = $("screen"), old = img.src;
        img.onload = () => { if (old) URL.revokeObjectURL(old); };
        img.src = url; img.style.display = "block"; $("note").style.display = "none";
      }
    } catch (e) {}
  }
  frameTimer = setTimeout(frame, 120);
}
async function act(label, fn) {
  status(label + "…");
  try { const j = await fn(); status(j.message || ""); } catch (e) { status(e.message, true); }
}
$("device").onchange = e => { udid = e.target.value; localStorage.setItem("udid", udid); render(); };
$("boot").onclick = async () => {
  busy = true; render();
  await act("Booting", () => api("/api/boot", { udid }));
  busy = false; await loadDevices();
};
$("shutdown").onclick = async () => { await act("Shutting down", () => api("/api/shutdown", { udid })); await loadDevices(); };
$("home").onclick = () => act("Home", () => api("/api/button", { udid, button: "HOME" }));
const openUrl = () => $("url").value && act("Opening", () => api("/api/open", { udid, url: $("url").value }));
const launch = () => $("bundle").value && act("Launching", () => api("/api/launch", { udid, bundle_id: $("bundle").value }));
$("open").onclick = openUrl; $("launch").onclick = launch;
$("url").onkeydown = e => e.key === "Enter" && openUrl();
$("bundle").onkeydown = e => e.key === "Enter" && launch();
$("screen").onclick = e => {
  if (!caps.idb) { status("Watching only. To click and type here, install idb: brew install idb-companion && pipx install fb-idb"); return; }
  const r = e.target.getBoundingClientRect();
  api("/api/tap", { udid, x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height }).catch(err => status(err.message, true));
};
// Typing goes to the simulator while the screen was clicked last.
let typing = false;
document.addEventListener("mousedown", e => { typing = e.target === $("screen"); });
document.addEventListener("keydown", e => {
  if (!typing || !caps.idb || e.metaKey || e.ctrlKey) return;
  const key = e.key === "Enter" ? "\n" : e.key.length === 1 ? e.key : null;
  if (e.key === "Backspace") { api("/api/key", { udid, key: 42 }); e.preventDefault(); return; }
  if (key) { api("/api/text", { udid, text: key }); e.preventDefault(); }
});
loadDevices().then(frame);
setInterval(loadDevices, 5000);
</script></body></html>
"""


def idb(*args, timeout=20):
    if not shutil.which("idb"):
        raise ToolError("This needs idb: brew install idb-companion && pipx install fb-idb")
    done = subprocess.run(["idb", *args], capture_output=True, timeout=timeout)
    if done.returncode != 0:
        raise ToolError(done.stderr.decode(errors="replace").strip() or f"idb {args[0]} failed")
    return done.stdout


_points = {}


def screen_points(udid):
    """The device's screen size in points, which idb taps in."""
    if udid not in _points:
        info = json.loads(idb("describe", "--udid", udid, "--json"))
        dims = info.get("screen_dimensions") or {}
        _points[udid] = (dims["width_points"], dims["height_points"])
    return _points[udid]


def serve_panel(port):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from urllib.parse import parse_qs, urlparse

    shot_lock = threading.Lock()

    def screenshot_jpeg(udid):
        fd, path = tempfile.mkstemp(suffix=".jpg")
        os.close(fd)
        try:
            with shot_lock:
                simctl("io", udid, "screenshot", "--type=jpeg", path, timeout=10)
            with open(path, "rb") as f:
                return f.read()
        finally:
            os.unlink(path)

    def post(path, body):
        udid = body.get("udid") or "booted"
        if path == "/api/boot":
            try:
                simctl("boot", udid, timeout=120)
            except ToolError as e:
                if "current state: Booted" not in str(e):
                    raise
            simctl("bootstatus", udid, "-b", timeout=180)
            return {"message": "Running"}
        if path == "/api/shutdown":
            simctl("shutdown", udid)
            return {"message": "Shut down"}
        if path == "/api/open":
            simctl("openurl", udid, body["url"])
            return {"message": f"Opened {body['url']}"}
        if path == "/api/launch":
            simctl("launch", udid, body["bundle_id"])
            return {"message": f"Launched {body['bundle_id']}"}
        if path == "/api/tap":
            w, h = screen_points(udid)
            idb("ui", "tap", str(round(body["x"] * w)), str(round(body["y"] * h)), "--udid", udid)
            return {}
        if path == "/api/text":
            idb("ui", "text", body["text"], "--udid", udid)
            return {}
        if path == "/api/key":
            idb("ui", "key", str(body["key"]), "--udid", udid)
            return {}
        if path == "/api/button":
            idb("ui", "button", body["button"], "--udid", udid)
            return {}
        raise LookupError(path)

    class Handler(BaseHTTPRequestHandler):
        def send(self, code, data, mime="application/json"):
            if not isinstance(data, bytes):
                data = json.dumps(data).encode()
            self.send_response(code)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)

        def run(self, fn):
            try:
                fn()
            except ToolError as e:
                self.send(400, {"error": str(e)})
            except LookupError:
                self.send(404, {"error": "Not found"})
            except Exception as e:
                traceback.print_exc(file=sys.stderr)
                self.send(500, {"error": f"{type(e).__name__}: {e}"})

        def do_GET(self):
            url = urlparse(self.path)
            q = parse_qs(url.query)

            def go():
                if url.path == "/":
                    self.send(200, PAGE.encode(), "text/html; charset=utf-8")
                elif url.path == "/api/devices":
                    rows = sorted(devices(), key=lambda d: (d["state"] != "Booted", d["os"], d["name"]))
                    self.send(200, {"devices": rows, "caps": {"idb": bool(shutil.which("idb"))}})
                elif url.path == "/api/screen":
                    self.send(200, screenshot_jpeg(q.get("udid", ["booted"])[0]), "image/jpeg")
                else:
                    raise LookupError(url.path)

            self.run(go)

        def do_POST(self):
            # Only this page's own requests: a site in another tab can't post here.
            if self.headers.get("Origin") not in (None, f"http://127.0.0.1:{port}"):
                self.send(403, {"error": "Forbidden"})
                return
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
            self.run(lambda: self.send(200, post(urlparse(self.path).path, body)))

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    print(f"iOS Simulator panel on http://127.0.0.1:{port}/", file=sys.stderr, flush=True)
    server.serve_forever()


def main():
    if "--panel" in sys.argv:
        at = sys.argv.index("--panel") + 1
        port = int(sys.argv[at]) if at < len(sys.argv) else int(os.environ["GX_PANEL_PORT"])
        serve_panel(port)
        return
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
