#!/usr/bin/env python3
"""Checks what installer/build.py made, as a user would meet it: installs it,
opens GTOpen, solves and saves, quits, and removes it again.

    python installer/check.py                 the installer in installer/out
    python installer/check.py --app FOLDER    only the app in that folder

The first form installs GTOpen on this machine and removes it, so leave it to
GitHub's machines (.github/workflows/release.yml). Where the app keeps saves
can be moved with GTOPEN_DATA. Standard library only.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

OUT = Path(__file__).resolve().parent / "out"
WINDOWS = sys.platform == "win32"
SAVE = "installer check"

RIVER = {
    "board": "Ks7h2d9c4s", "range_oop": "22+,A2s+,KTs+,QTs+,AJo+,KQo", "range_ip": "22+,A2s+,K9s+,QTs+,ATo+,KJo+",
    "starting_pot": 10, "effective_stack": 45,
    "oop": [{"bet": "50", "raise": "60", "donk": ""}] * 3, "ip": [{"bet": "50", "raise": "60", "donk": ""}] * 3,
}
# as the Preflop Lab builds a game: with both nets that GTOpen brings
PREFLOP = {
    "positions": ["BTN", "SB", "BB"], "posts": [0, 0.5, 1], "stack": 25, "open_raises": [2.5], "raise_mults": [3],
    "max_raises": 3, "realization": "leafnet", "leaf_net": "v4", "leaf_net_3p": "v1",
}


def data_folder():
    if folder := os.environ.get("GTOPEN_DATA"):
        return Path(folder)
    if WINDOWS:
        return Path(os.environ["LOCALAPPDATA"], "GTOpen")
    return Path.home() / "Library/Application Support/GTOpen"


def install():
    if WINDOWS:
        subprocess.run([OUT / "GTOpen-Setup.exe", "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART",
                        f"/LOG={OUT / 'setup.log'}"], check=True)
        return Path(os.environ["LOCALAPPDATA"], "Programs", "GTOpen")
    disk, app = OUT / "disk", OUT / "installed" / "GTOpen.app"
    subprocess.run(["hdiutil", "attach", OUT / "GTOpen.dmg", "-nobrowse", "-mountpoint", disk], check=True)
    subprocess.run(["ditto", disk / "GTOpen.app", app], check=True)
    subprocess.run(["hdiutil", "detach", disk], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    return app


def remove(app):
    if WINDOWS:
        subprocess.run([app / "unins000.exe", "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"], check=True)
        wait_for("the app's folder to go", lambda: not app.exists())
    else:
        shutil.rmtree(app)


def wait_for(what, reached, seconds=120):
    end = time.time() + seconds
    while time.time() < end:
        if answer := reached():
            return answer
        time.sleep(0.2)
    raise SystemExit(f"FAILED: waited {seconds} s for {what}")


def ask(url, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(url, data, {"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=120) as answer:
            return answer.read().decode()
    except urllib.error.HTTPError as error:
        raise SystemExit(f"FAILED: {url}: {error.read().decode()}") from None


def answers(url):
    try:
        return bool(ask(url))
    except OSError:
        return False


def open_app(app):
    """Opens the app and returns it with the address of its page."""
    log = data_folder() / "logs" / "gtopen.log"
    log.unlink(missing_ok=True)
    program = subprocess.Popen([app / "GTOpen.exe" if WINDOWS else app / "Contents/MacOS/GTOpen"])

    def address():
        if program.poll() is not None:
            raise SystemExit(f"FAILED: GTOpen ended by itself with code {program.returncode}")
        found = re.search(r"http://\S+:\d+", log.read_text(encoding="utf-8")) if log.exists() else None
        return found and found[0]

    return program, wait_for("the server", address)


def solve(url, lab, spot, how):
    ask(f"{url}/api{lab}/spot", spot)
    ask(f"{url}/api{lab}/solve", how)

    def done():
        status = json.loads(ask(f"{url}/api{lab}/status"))
        return status if status["state"] in ("done", "stopped") else None

    status = wait_for("the solve", done, seconds=600)
    if status["state"] != "done" or status.get("error"):
        raise SystemExit(f"FAILED: the solve ended as {status}")
    where = "graphics card" if status.get("gpu") else "processor"
    print(f"  solved on the {where}, {status['iteration']} rounds. {status.get('gpu_note', '')}")


def check(app):
    program, url = open_app(app)
    try:
        print("open at", url)
        version = json.loads(ask(f"{url}/api/version"))
        newest = re.search(r"^## (\S+)", (OUT.parent.parent / "CHANGELOG.md").read_text(encoding="utf-8"), re.M)[1]
        wanted = (newest, {"win32": "windows", "darwin": "macos"}.get(sys.platform, sys.platform))
        if (version["version"], version["installed"]) != wanted:
            raise SystemExit(f"FAILED: expected {wanted}, the app says {version}")
        for page in ["/", "/js/app.js", "/css/app.css"]:
            ask(url + page)
        print("a river spot")
        solve(url, "", RIVER, {"max_iterations": 200, "target_exploit_pct": 0.5})
        ask(f"{url}/api/save", {"name": SAVE})
        print("a preflop game")
        solve(url, "/preflop", PREFLOP, {"iterations": 40, "target_gap": 0.05})
        ask(f"{url}/api/preflop/save", {"name": SAVE})
        if WINDOWS:  # a Mac brings the open app to the front by itself
            print("opening it a second time shows the page of the first")
            if subprocess.run([app / "GTOpen.exe"], timeout=30).returncode or program.poll() is not None:
                raise SystemExit("FAILED: the second copy did not hand over to the first")
        if picture := os.environ.get("CHECK_PICTURE"):
            photograph(Path(picture))
    finally:
        program.terminate()
        program.wait(30)
    print("the server ends with the app")
    wait_for("the server to end", lambda: not answers(url), seconds=20)
    saves = [str(file.relative_to(data_folder())) for file in (data_folder() / "saves").rglob("*") if file.is_file()]
    print("saves:", *saves)
    if sum(SAVE in name for name in saves) != 2:
        raise SystemExit("FAILED: expected two saves")
    return saves


def photograph(to):
    """What is on the screen, for a look afterwards."""
    time.sleep(15)  # a browser that starts for the first time takes its time
    if WINDOWS:
        subprocess.run(["powershell", "-NoProfile", "-Command", f"""
            Add-Type -AssemblyName System.Windows.Forms, System.Drawing
            $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
            $picture = New-Object System.Drawing.Bitmap $area.Width, $area.Height
            [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
            $picture.Save('{to}')"""])
    else:
        subprocess.run(["screencapture", "-x", to])


def main():
    sys.stdout.reconfigure(line_buffering=True)
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", type=Path, help="check the app in this folder, install nothing")
    given = parser.parse_args().app
    app = given or install()
    print("installed in", app)
    try:
        saves = check(app)
    except SystemExit:
        print("the app's own log:", (data_folder() / "logs" / "gtopen.log").read_text(encoding="utf-8"), sep="\n")
        raise
    if not given:
        remove(app)
        if not all((data_folder() / name).is_file() for name in saves):
            raise SystemExit("FAILED: removing the app took the saves with it")
        print("removed, the saves are still there")
    print("ALL GOOD")


if __name__ == "__main__":
    main()
