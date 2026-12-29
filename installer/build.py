#!/usr/bin/env python3
"""Builds the installer for the system it runs on.

    python installer/build.py        Windows: installer/out/GTOpen-Setup.exe
                                     macOS:   installer/out/GTOpen.dmg

Needs Rust; on Windows also Inno Setup 6 and pip, on a Mac the Xcode command
line tools. GitHub runs it for every release (.github/workflows/release.yml).
How it all fits together: docs/agents/releases.md.
"""

import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
OUT = HERE / "out"
FILES = OUT / "files"  # what gets installed

# Every Intel Mac that runs this macOS has a processor with AVX2.
OLDEST_MACOS = "13.0"


def run(*command, **more):
    print("+", *command, flush=True)
    subprocess.run([str(part) for part in command], check=True, cwd=REPO, **more)


def version():
    """The newest entry of the change log, as the app reads it."""
    log = (REPO / "CHANGELOG.md").read_text(encoding="utf-8")
    return re.search(r"^## (\d+\.\d+\.\d+) - \d{4}-\d{2}-\d{2}$", log, re.M)[1]


def cargo(processor, *arguments, target, flags=()):
    """A release build for others: .cargo/config.toml builds for this machine's own processor."""
    environment = os.environ | {
        "RUSTFLAGS": " ".join(["-C", f"target-cpu={processor}", *flags]),
        "MACOSX_DEPLOYMENT_TARGET": OLDEST_MACOS,
    }
    folder = REPO / "target" / f"installer-{processor}"
    run("cargo", "build", "--release", "--locked", "--target", target, "--target-dir", folder, *arguments,
        env=environment)
    return folder / target / "release"


def copy_shipped_files(to):
    """The page, the nets and tables, the change log and the license. Only what is in Git: a
    working copy can hold more, such as charts that are not ours to give away."""
    listed = subprocess.run(["git", "ls-files", "web", "cache"], cwd=REPO, check=True, capture_output=True, text=True)
    for name in ["CHANGELOG.md", "LICENSE", *listed.stdout.splitlines()]:
        # web/research is a report on past experiments; what is in a folder of cache/ is compiled in
        if name.startswith("web/research/") or name.startswith("cache/") and name.count("/") > 1:
            continue
        (to / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO / name, to / name)


def windows():
    target = "x86_64-pc-windows-msvc"
    # without this flag Windows needs Microsoft's Visual C++ package installed
    alone = ["-C", "target-feature=+crt-static"]
    server = ["-p", "server", "--features", "gpu"]
    fast = cargo("x86-64-v3", *server, target=target, flags=alone)
    plain = cargo("x86-64", *server, "-p", "desktop", target=target, flags=alone)
    copy_shipped_files(FILES)
    # the names are in crates/desktop/src/places.rs
    shutil.copy2(fast / "gto-server.exe", FILES / "gto-server.exe")
    shutil.copy2(plain / "gto-server.exe", FILES / "gto-server-old-processors.exe")
    shutil.copy2(plain / "GTOpen.exe", FILES / "GTOpen.exe")

    run(sys.executable, "-m", "pip", "download", "--no-deps", "--only-binary=:all:", "--platform", "win_amd64",
        "--require-hashes", "-r", HERE / "nvrtc.txt", "-d", OUT / "nvrtc")
    with zipfile.ZipFile(next((OUT / "nvrtc").glob("*.whl"))) as wheel:
        for name in wheel.namelist():
            file = name.rsplit("/", 1)[-1]
            if file.endswith(".dll") and ".alt." not in file:
                (FILES / file).write_bytes(wheel.read(name))
            elif file == "License.txt":
                (FILES / "NVIDIA-license.txt").write_bytes(wheel.read(name))

    setup = shutil.which("iscc") or r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    run(setup, "/Qp", f"/DVersion={version()}", f"/DFiles={FILES}", f"/O{OUT}", HERE / "windows.iss")


def mac():
    app = FILES / "GTOpen.app" / "Contents"
    programs, resources = app / "MacOS", app / "Resources"
    programs.mkdir(parents=True)
    copy_shipped_files(resources)
    # one app for both kinds of Mac
    builds = [
        cargo("apple-m1", "-p", "server", "-p", "desktop", target="aarch64-apple-darwin"),
        cargo("x86-64-v3", "-p", "server", "-p", "desktop", target="x86_64-apple-darwin"),
    ]
    for program in ["gto-server", "GTOpen"]:
        run("lipo", "-create", *[build / program for build in builds], "-output", programs / program)

    icons = OUT / "GTOpen.iconset"
    icons.mkdir()
    for size in [16, 32, 128, 256, 512]:
        for scale, name in [(1, f"icon_{size}x{size}.png"), (2, f"icon_{size}x{size}@2x.png")]:
            run("sips", "-z", size * scale, size * scale, HERE / "mac-icon.png", "--out", icons / name,
                stdout=subprocess.DEVNULL)
    run("iconutil", "-c", "icns", icons, "-o", resources / "GTOpen.icns")
    facts = (HERE / "Info.plist").read_text()
    facts = facts.replace("@VERSION@", version()).replace("@OLDEST_MACOS@", OLDEST_MACOS)
    (app / "Info.plist").write_text(facts)

    # Apple silicon runs signed programs only. "-" signs without a certificate.
    run("codesign", "--force", "--sign", "-", programs / "gto-server")
    run("codesign", "--force", "--sign", "-", FILES / "GTOpen.app")
    # the app beside a link to Applications: drag one onto the other
    (FILES / "Applications").symlink_to("/Applications")
    run("hdiutil", "create", "-volname", "GTOpen", "-srcfolder", FILES, "-format", "ULFO", "-ov", OUT / "GTOpen.dmg")


if __name__ == "__main__":
    shutil.rmtree(OUT, ignore_errors=True)
    FILES.mkdir(parents=True)
    {"win32": windows, "darwin": mac}[sys.platform]()
