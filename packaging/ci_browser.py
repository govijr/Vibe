#!/usr/bin/env python3
"""Provision Chrome for Testing for the isolated browser integration suite."""

import json
import os
from pathlib import Path
import platform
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
    url = next(item["url"] for item in versions["channels"]["Stable"]["downloads"]["chrome-headless-shell"] if item["platform"] == target)
    if not url.startswith("https://storage.googleapis.com/"):
        raise SystemExit("Unexpected browser download host")
    root = Path("target/ci-browser").resolve()
    root.mkdir(parents=True, exist_ok=True)
    archive = root / "browser.zip"
    with urllib.request.urlopen(url, timeout=300) as response, archive.open("wb") as file:
        import shutil
        shutil.copyfileobj(response, file)
    with zipfile.ZipFile(archive) as file:
        file.extractall(root)
    archive.unlink()
    executable = root / f"chrome-headless-shell-{target}" / ("chrome-headless-shell.exe" if system == "Windows" else "chrome-headless-shell")
    executable.chmod(0o755)
    if "GITHUB_ENV" in os.environ:
        with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as file:
            file.write(f"GX_CHROME={executable}\n")
    print(executable)


if __name__ == "__main__":
    main()
