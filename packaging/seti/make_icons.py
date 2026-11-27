#!/usr/bin/env python3
"""Build gx's file icons from VS Code's Seti icon theme (MIT, Jesse Weed).

usage: python3 packaging/seti/make_icons.py <path to theme-seti extension>
  e.g. /Applications/Cursor.app/Contents/Resources/app/extensions/theme-seti

Writes assets/seti.ttf (the icon font, converted from WOFF) and
src/file_icons_table.rs (file name / extension -> glyph and colour).
"""
import json, struct, sys, zlib, os

src = sys.argv[1]
root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

# ---- WOFF 1.0 -> TTF ----
data = open(os.path.join(src, "icons", "seti.woff"), "rb").read()
sig, flavor, length, num_tables = struct.unpack(">4sIIH", data[:14])
assert sig == b"wOFF", "not a WOFF 1.0 file"
tables = []
for i in range(num_tables):
    tag, off, clen, olen, csum = struct.unpack(">4sIIII", data[44 + i * 20: 64 + i * 20])
    raw = data[off:off + clen]
    if clen < olen:
        raw = zlib.decompress(raw)
    tables.append((tag, csum, raw))

# gpui only loads fonts that have a glyph for "m" (it measures text with it),
# and an icon font has none, so map "m" to the default file icon's glyph.
def u16(b, o): return struct.unpack(">H", b[o:o + 2])[0]

def read_cmap(raw):
    count = u16(raw, 2)
    mapping = {}
    for i in range(count):
        pid, eid, off = struct.unpack(">HHI", raw[4 + i * 8: 12 + i * 8])
        if u16(raw, off) != 4:
            continue
        seg2 = u16(raw, off + 6)
        ends = off + 14
        starts = ends + seg2 + 2
        deltas = starts + seg2
        ranges = deltas + seg2
        for s in range(seg2 // 2):
            end, start = u16(raw, ends + s * 2), u16(raw, starts + s * 2)
            delta, rng = u16(raw, deltas + s * 2), u16(raw, ranges + s * 2)
            for c in range(start, end + 1):
                if c == 0xFFFF:
                    continue
                if rng == 0:
                    g = (c + delta) & 0xFFFF
                else:
                    g = u16(raw, ranges + s * 2 + rng + (c - start) * 2)
                    g = (g + delta) & 0xFFFF if g else 0
                if g:
                    mapping[c] = g
    return mapping

def write_cmap(mapping):
    chars = sorted(mapping) + [0xFFFF]
    seg = len(chars)
    ends = b"".join(struct.pack(">H", c) for c in chars)
    starts = ends
    deltas = b"".join(struct.pack(">H", ((mapping.get(c, 1) - c) & 0xFFFF) if c != 0xFFFF else 1) for c in chars)
    ranges = b"\0\0" * seg
    sel = max(0, seg.bit_length() - 1)
    body = struct.pack(">HHHH", seg * 2, 2 * (1 << sel), sel, seg * 2 - 2 * (1 << sel)) + ends + b"\0\0" + starts + deltas + ranges
    sub = struct.pack(">HHH", 4, 6 + len(body), 0) + body
    header = struct.pack(">HH", 0, 2) + struct.pack(">HHI", 0, 3, 20) + struct.pack(">HHI", 3, 1, 20)
    return header + sub

tables = [(tag, csum, raw) for tag, csum, raw in tables]
for i, (tag, csum, raw) in enumerate(tables):
    if tag == b"cmap":
        m = read_cmap(raw)
        default_glyph = m.get(int(json.load(open(os.path.join(src, "icons", "vs-seti-icon-theme.json")))["iconDefinitions"]["_default"]["fontCharacter"].lstrip("\\"), 16), 1)
        m.setdefault(ord("m"), default_glyph)
        tables[i] = (tag, 0, write_cmap(m))
tables.sort(key=lambda t: t[0])
entry_sel = max(0, (num_tables).bit_length() - 1)
search = (1 << entry_sel) * 16
out = bytearray(struct.pack(">IHHHH", flavor, num_tables, search, entry_sel, num_tables * 16 - search))
offset = 12 + num_tables * 16
body = bytearray()
for tag, csum, raw in tables:
    out += struct.pack(">4sIII", tag, csum, offset + len(body), len(raw))
    body += raw + b"\0" * ((4 - len(raw) % 4) % 4)
os.makedirs(os.path.join(root, "assets"), exist_ok=True)
open(os.path.join(root, "assets", "seti.ttf"), "wb").write(out + body)

# ---- mapping table ----
theme = json.load(open(os.path.join(src, "icons", "vs-seti-icon-theme.json")))
defs = theme["iconDefinitions"]

def glyph(name):
    d = defs[name]
    ch = int(d["fontCharacter"].lstrip("\\"), 16)
    color = int(d.get("fontColor", "#d4d7d6").lstrip("#"), 16)
    return ch, color

# Language ids VS Code would infer from these extensions.
LANG_EXT = {
    "rust": ["rs"], "typescript": ["ts", "mts", "cts"], "typescriptreact": ["tsx"],
    "javascript": ["js", "mjs", "cjs"], "javascriptreact": ["jsx"], "python": ["py", "pyi"],
    "go": ["go"], "java": ["java"], "c": ["c", "h"], "cpp": ["cpp", "cc", "cxx", "hpp", "hh"],
    "csharp": ["cs"], "swift": ["swift"], "kotlin": ["kt", "kts"], "ruby": ["rb"], "php": ["php"],
    "html": ["html", "htm"], "css": ["css"], "scss": ["scss"], "less": ["less"], "json": ["json"],
    "jsonc": ["jsonc"], "markdown": ["md", "markdown"], "yaml": ["yml", "yaml"], "xml": ["xml", "plist"],
    "shellscript": ["sh", "bash", "zsh"], "sql": ["sql"], "lua": ["lua"], "dart": ["dart"],
    "dockerfile": ["dockerfile"], "makefile": ["mk"], "perl": ["pl"], "r": ["r"], "scala": ["scala"],
    "elixir": ["ex", "exs"], "haskell": ["hs"], "clojure": ["clj"], "vue": ["vue"], "svelte": ["svelte"],
    "toml": ["toml"], "ini": ["ini"], "bat": ["bat", "cmd"], "powershell": ["ps1"], "groovy": ["groovy"],
    "fsharp": ["fs"], "julia": ["jl"], "zig": ["zig"], "nim": ["nim"], "ocaml": ["ml"], "erlang": ["erl"],
    "objective-c": ["m"], "graphql": ["graphql", "gql"], "terraform": ["tf"], "properties": ["properties"],
}
ext = {}
for lang, exts in LANG_EXT.items():
    if lang in theme.get("languageIds", {}):
        for e in exts:
            ext[e] = theme["languageIds"][lang]
ext.update(theme.get("fileExtensions", {}))
names = dict(theme.get("fileNames", {}))
names.setdefault("dockerfile", theme["languageIds"].get("dockerfile", "_docker"))
names.setdefault("makefile", theme["languageIds"].get("makefile", "_makefile"))

def rows(m):
    return "\n".join(
        '    ("{}", (0x{:04x}, 0x{:06x})),'.format(k.lower().replace("\\", "\\\\").replace('"', '\\"'), *glyph(v))
        for k, v in sorted(m.items()) if v in defs
    )

default = glyph(theme["file"])
rs = f"""// Generated by packaging/seti/make_icons.py from VS Code's Seti icon theme.
// Seti UI icons: Copyright (c) 2014 Jesse Weed, MIT licence (see assets/SETI-LICENSE).
// (glyph in the "seti" font, colour)

pub const DEFAULT: (u32, u32) = (0x{default[0]:04x}, 0x{default[1]:06x});

pub const NAMES: &[(&str, (u32, u32))] = &[
{rows(names)}
];

pub const EXTENSIONS: &[(&str, (u32, u32))] = &[
{rows(ext)}
];
"""
open(os.path.join(root, "src", "file_icons_table.rs"), "w").write(rs)
lic = open(os.path.join(src, "ThirdPartyNotices.txt")).read()
start = lic.index("Copyright (c) 2014 Jesse Weed")
open(os.path.join(root, "assets", "SETI-LICENSE"), "w").write("Seti UI (https://github.com/jesseweed/seti-ui)\n\n" + lic[start:].strip() + "\n")
print("ok", len(names), "names", len(ext), "extensions")
