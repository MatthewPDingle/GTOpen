#!/usr/bin/env python3
"""Runs one job on a Colab machine, then gives the machine back.

cloud_gpu.py sends this file with job.json and starts it. It needs nothing but
Python's standard library, and nothing from it reaches back to whoever sent it:
the client reads `status.json` and fetches `results.tar.xz`.

The machine is billed for as long as it exists, so it never depends on the
client to end it. When the job is done, or its time is up, the runner waits a
few minutes for the results to be fetched and then releases the machine itself.
"""

from __future__ import annotations

import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tarfile
import threading
import time
import urllib.request
from pathlib import Path

JOB = Path(__file__).resolve().parent
OUT = JOB / "out"
STATUS = JOB / "status.json"
REPO_URL = "https://github.com/MatthewPDingle/GTOpen.git"
# Same compiler library as a Windows install of GTOpen uses (README). Colab's
# own is a newer major version, and the solver would find that one first.
NVRTC = "nvidia-cuda-nvrtc-cu12==12.9.86"
TAIL_BYTES = 12_000

status = {"state": "starting", "steps": [], "started": time.time(), "finished": None}
lock = threading.Lock()


def save_status(**changes) -> None:
    with lock:
        status.update(changes)
        status["now"] = time.time()
        log = OUT / "log.txt"
        if log.exists():
            with log.open("rb") as f:
                f.seek(max(0, log.stat().st_size - TAIL_BYTES))
                status["tail"] = f.read().decode("utf-8", "replace")
            status["log_bytes"] = log.stat().st_size
        tmp = STATUS.with_suffix(".tmp")
        tmp.write_text(json.dumps(status))
        tmp.replace(STATUS)


def smi(fields: str) -> list[str]:
    try:
        out = subprocess.run(
            ["nvidia-smi", f"--query-gpu={fields}", "--format=csv,noheader,nounits"],
            capture_output=True, text=True, timeout=20,
        ).stdout.strip()
        return [x.strip() for x in out.splitlines()[0].split(",")] if out else []
    except (OSError, subprocess.SubprocessError, IndexError):
        return []


def machine() -> dict:
    card = smi("name,memory.total,driver_version")
    mem_kb = 0
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemTotal:"):
            mem_kb = int(line.split()[1])
    return {
        "card": card[0] if card else None,
        "card_mb": int(float(card[1])) if card else 0,
        "driver": card[2] if card else None,
        "threads": os.cpu_count(),
        "ram_gb": round(mem_kb / 1e6),
    }


class CardWatch(threading.Thread):
    """How busy the card was, so a job that hardly uses it shows."""

    def __init__(self):
        super().__init__(daemon=True)
        self.busy: list[int] = []
        self.peak_mb = 0
        self.stop = threading.Event()

    def run(self):
        while not self.stop.wait(2):
            v = smi("utilization.gpu,memory.used")
            if len(v) == 2:
                try:
                    self.busy.append(int(v[0]))
                    self.peak_mb = max(self.peak_mb, int(v[1]))
                except ValueError:
                    pass

    def result(self) -> dict:
        self.stop.set()
        busy = round(sum(self.busy) / len(self.busy)) if self.busy else None
        return {"card_busy_pct": busy, "card_peak_mb": self.peak_mb}


def say(text: str) -> None:
    with (OUT / "log.txt").open("a") as f:
        f.write(text.rstrip("\n") + "\n")


def sh(argv: list[str], cwd: str | None = None) -> None:
    with (OUT / "log.txt").open("a") as f:
        subprocess.run(argv, cwd=cwd, check=True, stdout=f, stderr=subprocess.STDOUT)


def lay_out_tree(tree: dict) -> None:
    """The files a step reads, at the path its program was compiled at.

    A test looks for its data under CARGO_MANIFEST_DIR, a path fixed when it
    was built. Unchanged files come from GitHub, the changed ones from the
    client."""
    path = Path(tree["path"])
    path.mkdir(parents=True, exist_ok=True)
    git = ["git", "-C", str(path)]
    sh([*git, "init", "-q"])
    sh([*git, "remote", "add", "origin", tree.get("url", REPO_URL)])
    sh([*git, "config", "core.sparseCheckout", "true"])
    info = path / ".git" / "info"
    info.mkdir(exist_ok=True)
    keep = ["/*", "!/research/", "!/web/research/", "!/docs/"]
    keep += [f"/{p.strip('/')}" for p in tree.get("need", [])]
    (info / "sparse-checkout").write_text("\n".join(keep) + "\n")
    sh([*git, "fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", tree["base"]])
    sh([*git, "checkout", "-q", "FETCH_HEAD"])
    for name in tree.get("deleted", []):
        (path / name).unlink(missing_ok=True)
    changed = JOB / "trees" / tree["id"]
    if changed.is_dir():
        shutil.copytree(changed, path, dirs_exist_ok=True)


def cuda_env() -> dict:
    env = dict(os.environ)
    env.pop("RUSTFLAGS", None)
    lib = Path("/opt/gtopen-nvrtc")
    sh([sys.executable, "-m", "pip", "install", "-q", "--no-deps", "--target", str(lib), NVRTC])
    libs = lib / "nvidia" / "cuda_nvrtc" / "lib"
    # The solver asks for `libnvrtc.so` before `libnvrtc.so.12`.
    (libs / "libnvrtc.so").symlink_to("libnvrtc.so.12")
    dirs = [str(libs), "/usr/lib64-nvidia", env.get("LD_LIBRARY_PATH", "")]
    env["LD_LIBRARY_PATH"] = ":".join(d for d in dirs if d)
    env["RUST_BACKTRACE"] = "1"
    return env


def run_step(step: dict, env: dict, deadline: float) -> dict:
    say(f"\n=== {step['name']}")
    left = deadline - time.time()
    if left <= 0:
        say("=== not started: the time for this job is up")
        return {"name": step["name"], "code": None, "seconds": 0, "timed_out": True}
    watch = CardWatch()
    watch.start()
    t0 = time.time()
    timed_out = False
    with (OUT / "log.txt").open("a") as log:
        p = subprocess.Popen(
            step["argv"], cwd=step["cwd"], env={**env, **step.get("env", {})},
            stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
        )
        while True:
            try:
                p.wait(timeout=5)
                break
            except subprocess.TimeoutExpired:
                save_status()
                if time.time() > deadline:
                    timed_out = True
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()
                    break
    done = {
        "name": step["name"], "code": p.returncode,
        "seconds": round(time.time() - t0, 1), "timed_out": timed_out, **watch.result(),
    }
    say(f"=== {'stopped, time is up' if timed_out else f'exit {p.returncode}'} after {done['seconds']} s")
    return done


def collect(job: dict) -> None:
    for tree in job["trees"]:
        root = Path(tree["path"])
        for pattern in job.get("get", []):
            for hit in glob.glob(str(root / pattern), recursive=True):
                hit = Path(hit)
                if hit.is_file():
                    to = OUT / "files" / (tree["id"] if len(job["trees"]) > 1 else "") / hit.relative_to(root)
                    to.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(hit, to)
    done = JOB / "results.tmp"
    with tarfile.open(done, "w:xz", preset=1) as tar:
        tar.add(OUT, arcname=".")
    size, parts = job["part_bytes"], 0
    with done.open("rb") as f:
        while chunk := f.read(size):
            (JOB / f"results.{parts:03d}").write_bytes(chunk)
            parts += 1
    done.unlink()
    save_status(result_parts=parts)


def release_machine() -> None:
    """What google.colab.runtime.unassign() asks of Colab, without the page."""
    addr = os.environ.get("TBE_RUNTIME_ADDR")
    if not addr:
        return
    for _ in range(5):
        try:
            req = urllib.request.Request(f"http://{addr}/unassign", data=b"", method="POST")
            urllib.request.urlopen(req, timeout=30).close()
            return
        except OSError:
            time.sleep(20)


def main() -> None:
    job = json.loads((JOB / "job.json").read_text())
    OUT.mkdir(exist_ok=True)
    deadline = status["started"] + job["minutes"] * 60
    failed = None
    try:
        save_status(state="preparing", machine=machine(), deadline=deadline)
        if job["needs_card"] and not status["machine"]["card"]:
            raise RuntimeError("this machine has no graphics card")
        for tree in job["trees"]:
            lay_out_tree(tree)
        for built in job["programs"]:
            to = Path(built["to"])
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(JOB / "bin" / built["file"], to)
            to.chmod(0o755)
        env = cuda_env() if job["needs_card"] else dict(os.environ)
        save_status(state="running", prepared_seconds=round(time.time() - status["started"], 1))
        for step in job["steps"]:
            save_status(step=step["name"])
            status["steps"].append(run_step(step, env, deadline))
            save_status()
    except Exception as e:  # noqa: BLE001 - whatever it is, the client must hear of it
        failed = f"{type(e).__name__}: {e}"
        say(f"=== could not run the job: {failed}")
    try:
        collect(job)
    except Exception as e:  # noqa: BLE001
        failed = failed or f"results not packed: {type(e).__name__}: {e}"
    save_status(state="failed" if failed else "done", error=failed, finished=time.time())
    # The client stops the machine as soon as it has the results. This is for
    # when it cannot.
    time.sleep(job["hold_minutes"] * 60)
    release_machine()


if __name__ == "__main__":
    main()
