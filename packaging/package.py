#!/usr/bin/env python3
"""Build native gx packages into target/packages without installing the app."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parent.parent
APP_ID = "dev.gx.app"


def run(*args):
    subprocess.run([str(arg) for arg in args], cwd=ROOT, check=True)


def copy(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, destination)


def macos(binary, output, version, arch):
    app = output / "gx.app"
    if app.exists():
        shutil.rmtree(app)
    contents = app / "Contents"
    copy(binary, contents / "MacOS/gx")
    resources = contents / "Resources"
    resources.mkdir(parents=True)
    with tempfile.TemporaryDirectory(suffix=".iconset", dir=output) as temp:
        iconset = Path(temp)
        for size in [16, 32, 128, 256, 512]:
            for scale in [1, 2]:
                suffix = "@2x" if scale == 2 else ""
                run("sips", "-z", size * scale, size * scale, ROOT / "packaging/icon-1024.png", "--out", iconset / f"icon_{size}x{size}{suffix}.png")
        run("iconutil", "-c", "icns", iconset, "-o", resources / "gx.icns")
    info = {
        "CFBundleName": "gx", "CFBundleDisplayName": "gx",
        "CFBundleIdentifier": APP_ID, "CFBundleExecutable": "gx",
        "CFBundleIconFile": "gx.icns", "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version, "CFBundleVersion": version,
        "LSMinimumSystemVersion": "13.0", "NSHighResolutionCapable": True,
        "NSPrincipalClass": "NSApplication",
    }
    with (contents / "Info.plist").open("wb") as file:
        plistlib.dump(info, file)
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--deep", "--strict", app)
    archive = output / f"gx-{version}-macos-{arch}.tar.gz"
    with tarfile.open(archive, "w:gz") as file:
        file.add(app, arcname="gx.app")
    dmg = output / f"gx-{version}-macos-{arch}.dmg"
    with tempfile.TemporaryDirectory(dir=output) as temp:
        stage = Path(temp)
        shutil.copytree(app, stage / "gx.app", symlinks=True)
        (stage / "Applications").symlink_to("/Applications")
        run("hdiutil", "create", "-ov", "-volname", "gx", "-srcfolder", stage, "-format", "UDZO", dmg)
    return [archive, dmg]


def linux(binary, output, version, arch):
    with tempfile.TemporaryDirectory(dir=output) as temp:
        stage = Path(temp)
        copy(binary, stage / "usr/bin/gx")
        copy(ROOT / "packaging/dev.gx.app.desktop", stage / "usr/share/applications/dev.gx.app.desktop")
        copy(ROOT / "packaging/icon-1024.png", stage / "usr/share/icons/hicolor/1024x1024/apps/dev.gx.app.png")
        archive = output / f"gx-{version}-linux-{arch}.tar.gz"
        with tarfile.open(archive, "w:gz") as file:
            file.add(stage / "usr", arcname="usr")
        # Generate an installable Debian/Ubuntu package when the native tool is available.
        packages = [archive]
        if shutil.which("dpkg-deb"):
            deb_arch = {"x64": "amd64", "arm64": "arm64"}[arch]
            control = stage / "DEBIAN/control"
            control.parent.mkdir()
            control.write_text(
                f"Package: gx\nVersion: {version}\nArchitecture: {deb_arch}\n"
                "Maintainer: gx contributors\nSection: devel\nPriority: optional\n"
                "Depends: libc6 (>= 2.35), libgcc-s1, libstdc++6, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libwayland-client0, libvulkan1, fonts-dejavu-core\n"
                "Recommends: git, xdg-utils, xdg-desktop-portal\n"
                "Description: Native workspace for coding agents\n",
                encoding="utf-8",
            )
            # Include exactly the dynamic dependencies of this build, rather than guessing an ABI.
            with tempfile.TemporaryDirectory(dir=output) as scan_temp:
                scan = Path(scan_temp)
                (scan / "debian").mkdir()
                (scan / "debian/control").write_text("Source: gx\n\nPackage: gx\nArchitecture: any\nDescription: Native workspace for coding agents\n", encoding="utf-8")
                dependencies = subprocess.check_output(
                    ["dpkg-shlibdeps", "-O", str(stage / "usr/bin/gx")],
                    cwd=scan, text=True,
                )
            dynamic = next(line.split("=", 1)[1] for line in dependencies.splitlines() if line.startswith("shlibs:Depends="))
            content = control.read_text(encoding="utf-8")
            content = re.sub(r"^Depends: .+$", f"Depends: {dynamic}, libvulkan1, libwayland-client0, libxkbcommon-x11-0, fonts-dejavu-core", content, flags=re.MULTILINE)
            control.write_text(content, encoding="utf-8")
            deb = output / f"gx-{version}-linux-{arch}.deb"
            run("dpkg-deb", "--root-owner-group", "--build", stage, deb)
            packages.append(deb)
        return packages


def windows(binary, output, version, arch):
    archive = output / f"gx-{version}-windows-{arch}.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as file:
        file.write(binary, "gx/gx.exe")
        file.write(ROOT / "docs/platforms.md", "gx/platforms.md")
    roots = [Path(os.environ.get(key, default)) for key, default in [("ProgramFiles(x86)", r"C:\Program Files (x86)"), ("ProgramFiles", r"C:\Program Files")]]
    compilers = sorted((path for root in roots for path in root.glob("Inno Setup */ISCC.exe")), reverse=True)
    compiler = shutil.which("ISCC.exe") or (str(compilers[0]) if compilers else None)
    if not compiler:
        raise SystemExit(f"Portable ZIP created at {archive}; install Inno Setup 6 to also build the installer")
    run(compiler, f"/DAppVersion={version}", f"/DAppArch={arch}", f"/DBinaryPath={binary}", f"/O{output}", ROOT / "packaging/windows.iss")
    return [archive, output / f"gx-{version}-windows-{arch}-setup.exe"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skip-build", action="store_true", help="package the existing native executable")
    parser.add_argument("--profile", choices=["release", "debug"], default="release")
    args = parser.parse_args()
    if not args.skip_build:
        command = ["cargo", "build", "--locked"]
        if args.profile == "release":
            command.append("--release")
        run(*command)
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version=1", "--locked"], cwd=ROOT))
    package = next(package for package in metadata["packages"] if package["name"] == "gx")
    target = Path(metadata["target_directory"])
    output = target / "packages"
    output.mkdir(parents=True, exist_ok=True)
    system = platform.system()
    binary = target / args.profile / ("gx.exe" if system == "Windows" else "gx")
    if not binary.is_file():
        raise SystemExit(f"Missing native binary: {binary}")
    machine = platform.machine().lower()
    arch = {"aarch64": "arm64", "arm64": "arm64", "amd64": "x64", "x86_64": "x64"}.get(machine)
    if not arch:
        raise SystemExit(f"Unsupported architecture: {machine}")
    build = {"Darwin": macos, "Linux": linux, "Windows": windows}.get(system)
    if not build:
        raise SystemExit(f"Unsupported operating system: {system}")
    packages = build(binary, output, package["version"], arch)
    checksums = output / f"SHA256SUMS-{system.lower()}-{arch}.txt"
    checksums.write_text("".join(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in packages), encoding="utf-8")
    print("\n".join(str(path) for path in [*packages, checksums]))


if __name__ == "__main__":
    main()
