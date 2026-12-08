#!/usr/bin/env python3
"""Write the third-party license notices that ship inside every gx package.

usage: packaging/notices.py OUTPUT_DIR

Covers the crates gx links on this machine's platform (including the C code some
of them bundle), the file icons, Velopack's updater and Rust's standard library.
Fails when a crate's license isn't in ALLOWED or has no text to include, so a new
dependency can't ship unnoticed.
"""

import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
TEXTS = ROOT / "packaging/licenses"
NOTICES = "THIRD-PARTY-NOTICES.txt"
RUST_NOTICES = "RUST-STANDARD-LIBRARY-NOTICES.html"

# Licenses allowed for bundled dependencies. Where a crate offers a
# choice, one allowed option is enough.
ALLOWED = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0",
    "CC0-1.0", "CDLA-Permissive-2.0", "ISC", "MIT", "MIT-0", "MPL-2.0", "NCSA", "Unicode-3.0", "Unlicense", "Zlib",
}
# Used, in this order, when a crate ships no license text of its own.
FALLBACKS = ["MIT", "Apache-2.0", "MPL-2.0", "CC0-1.0"]

LICENSE_FILE = re.compile(r"^(un)?(licen[cs]e|copying|copyright|notice)([-_.].*)?$", re.IGNORECASE)
CODE = {".rs", ".toml", ".json", ".html", ".py", ".sh", ".js", ".c", ".h", ".cpp", ".hpp", ".yml", ".yaml", ".hbs", ".tmpl"}
SKIP_DIRS = {"tests", "test", "examples", "benches", "target", ".git", ".github"}


def output_of(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True, encoding="utf-8")


def options(expression):
    """The ways to satisfy an SPDX expression, each a set of licenses to follow."""
    # Older crates write "MIT/Apache-2.0" for a choice.
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))

    def either():
        found = both()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            found = found + both()
        return found

    def both():
        found = term()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            right = term()
            found = [a | b for a in found for b in right]
        return found

    def term():
        if not tokens:
            raise ValueError(expression)
        token = tokens.pop(0)
        if token == "(":
            found = either()
            if not tokens or tokens.pop(0) != ")":
                raise ValueError(expression)
            return found
        if token in {")", "AND", "OR", "WITH"}:
            raise ValueError(expression)
        if tokens and tokens[0] == "WITH":
            tokens.pop(0)
            if not tokens:
                raise ValueError(expression)
            token += f" WITH {tokens.pop(0)}"
        return [frozenset([token])]

    found = either()
    if tokens:
        raise ValueError(expression)
    return found


def linked_crates():
    """Every crate gx links on this platform, without build and dev dependencies."""
    host = next(line.split()[1] for line in output_of("rustc", "-vV").splitlines() if line.startswith("host:"))
    metadata = json.loads(output_of("cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", host))
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    seen, queue = {root}, [root]
    for current in queue:
        for dep in nodes[current]["deps"]:
            if dep["pkg"] not in seen and any(kind["kind"] is None for kind in dep["dep_kinds"]):
                seen.add(dep["pkg"])
                queue.append(dep["pkg"])
    seen.remove(root)
    return host, sorted((packages[crate] for crate in seen), key=lambda p: (p["name"], p["version"]))


def license_files(package):
    """A crate's license texts, including those of C libraries it bundles."""
    folder = Path(package["manifest_path"]).parent
    found = set()
    if package["license_file"]:
        declared = folder / package["license_file"]
        if declared.is_file():
            found.add(declared)
    for path in folder.rglob("*"):
        inside = path.relative_to(folder).parts[:-1]
        if SKIP_DIRS.intersection(inside) or path.suffix.lower() in CODE or not path.is_file():
            continue
        if LICENSE_FILE.match(path.name) or any(part.lower() == "licenses" for part in inside):
            found.add(path)
    # Crates taken from a repository subfolder sometimes link to a file that isn't
    # there, or ship an empty one.
    texts = [(path.relative_to(folder).as_posix(), path.read_text(encoding="utf-8", errors="replace").strip()) for path in sorted(found)]
    return [(name, text) for name, text in texts if text]


class Texts:
    """Numbers each license text, so one that many crates share ships once."""

    def __init__(self):
        self.numbers, self.texts = {}, []

    def add(self, text):
        key = " ".join(text.split())
        if key not in self.numbers:
            self.texts.append(text)
            self.numbers[key] = len(self.texts)
        return f"[text {self.numbers[key]}]"


def crate_section(package, problems, shared):
    name, version, expression = package["name"], package["version"], package["license"]
    label = f"{name} {version}"
    try:
        # With no SPDX expression there is nothing to check automatically.
        choices = [choice for choice in options(expression) if choice <= ALLOWED] if expression else []
    except ValueError:
        choices = []
    if not choices:
        problems.append(f"{label}: license {expression!r} isn't allowed; review it before shipping")
        return ""
    lines = [label, f"License: {expression}"]
    if package["authors"]:
        lines.append("Authors: " + ", ".join(package["authors"]))
    if package["repository"]:
        lines.append(f"Project: {package['repository']}")
    if package["source"]:
        lines.append(f"Source code: https://crates.io/api/v1/crates/{name}/{version}/download")
    else:
        lines.append("Modified by gx.")
    if any("MPL-2.0" in choice for choice in choices) and not any("MPL-2.0" not in choice for choice in choices):
        lines.append("Used unmodified. This crate's source code is available under the Mozilla Public License 2.0 at the address above.")
        if not package["source"]:
            problems.append(f"{label}: a modified MPL-2.0 crate's source must be published")
    texts = license_files(package)
    if not texts:
        # One license has to cover the crate on its own for a standard text to do.
        fallback = next((item for item in FALLBACKS if frozenset([item]) in choices), None)
        if not fallback:
            problems.append(f"{label}: no license text found for {expression!r}; add one to packaging/licenses")
            return ""
        text = (TEXTS / f"{fallback}.txt").read_text(encoding="utf-8").strip()
        if fallback == "MIT":
            holders = ", ".join(re.sub(r"\s*<[^>]*>", "", author) for author in package["authors"])
            text = f"Copyright (c) {holders or f'the {name} authors'}\n\n{text}"
        texts = [(f"{fallback} (standard text; the crate ships none)", text)]
    lines += [f"{title}: {shared.add(text)}" for title, text in texts]
    return "\n".join(lines)


def write_notices(output):
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    host, crates = linked_crates()
    problems, shared = [], Texts()
    mit = (TEXTS / "MIT.txt").read_text(encoding="utf-8").strip()
    sections = [
        "Seti UI file icons\n\n" + (ROOT / "assets/SETI-LICENSE").read_text(encoding="utf-8").strip(),
        "Velopack (installer and updater)\nProject: https://github.com/velopack/velopack\n\n"
        f"Copyright (c) Velopack Ltd, Caelan Sayler\n\n{mit}",
    ]
    sections += [crate_section(package, problems, shared) for package in crates]

    # Rust's own notices; where they live depends on how Rust was installed.
    docs = Path(output_of("rustc", "--print", "sysroot").strip()) / "share/doc"
    rust = next(iter(sorted(docs.glob("*/COPYRIGHT-library.html"))), None)
    if rust is None:
        problems.append(f"Rust standard library: no COPYRIGHT-library.html under {docs}")
    if problems:
        raise SystemExit("Third-party notices are incomplete:\n  " + "\n  ".join(problems))
    shutil.copyfile(rust, output / RUST_NOTICES)
    # That page names these licenses and expects their texts next to it.
    sections.append(
        f"Rust standard library\nLicense: MIT OR Apache-2.0, with parts under other licenses. See {RUST_NOTICES}.\n\n"
        f"Copyright (c) The Rust Project Contributors\n\n{mit}\n\n"
        + (TEXTS / "Apache-2.0.txt").read_text(encoding="utf-8").strip()
    )
    sections += [f"[text {number}]\n\n{text}" for number, text in enumerate(shared.texts, 1)]

    rule = "\n\n" + "=" * 78 + "\n\n"
    intro = (
        f"Third-party software in gx ({host})\n\n"
        "gx is licensed under the GNU General Public License v3.0 or later. It includes the\n"
        "software below, whose licenses apply to those components only. Where a component offers a choice that\n"
        "includes MIT or Apache-2.0, gx uses it under that license. \"[text N]\" refers\n"
        "to the numbered license texts at the end."
    )
    (output / NOTICES).write_text(intro + rule + rule.join(sections) + "\n", encoding="utf-8")
    return [output / NOTICES, output / RUST_NOTICES], len(crates)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    files, count = write_notices(sys.argv[1])
    print(f"{count} crates")
    print("\n".join(str(path) for path in files))
