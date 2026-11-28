#!/usr/bin/env python3
"""Provision Chrome for Testing for the isolated browser integration suite."""

import json
import os
from pathlib import Path
import platform
import subprocess
import urllib.request
import zipfile


def main():
    system = platform.system()
    arch = platform.machine().lower()
    target = {"Darwin": "mac-arm64" if arch in ("arm64", "aarch64") else "mac-x64", "Linux": "linux64", "Windows": "win64"}[system]
    if system == "Linux" and arch not in ("x86_64", "amd64"):
        raise SystemExit("Chrome for Testing does not provide Linux ARM64 builds")
    with urllib.request.urlopen("https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json", timeout=60) as response:
        versions = json.load(response)
    url = next(item["url"] for item in versions["channels"]["Stable"]["downloads"]["chrome"] if item["platform"] == target)
    if not url.startswith("https://storage.googleapis.com/"):
        raise SystemExit("Unexpected browser download host")
    root = Path("target/ci-browser").resolve()
    root.mkdir(parents=True, exist_ok=True)
    archive = root / "browser.zip"
    with urllib.request.urlopen(url, timeout=300) as response, archive.open("wb") as file:
        import shutil
        shutil.copyfileobj(response, file)
    browser_dir = root / f"chrome-{target}"
    # DevTools needs the full browser. Native extraction preserves the macOS
    # framework symlinks and the Unix executable bits for Chrome's helpers.
    if system == "Darwin":
        subprocess.run(["ditto", "-x", "-k", str(archive), str(root)], check=True)
        executable = browser_dir / "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
    elif system == "Linux":
        subprocess.run(["unzip", "-oq", str(archive), "-d", str(root)], check=True)
        executable = browser_dir / "chrome"
    else:
        with zipfile.ZipFile(archive) as file:
            file.extractall(root)
        executable = browser_dir / "chrome.exe"
    archive.unlink()
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise SystemExit(f"Chrome for Testing executable is missing or unusable: {executable}")
    if "GITHUB_ENV" in os.environ:
        with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as file:
            file.write(f"GX_CHROME={executable}\n")
    print(executable)


if __name__ == "__main__":
    main()
