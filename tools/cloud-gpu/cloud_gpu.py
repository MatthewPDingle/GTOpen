#!/usr/bin/env python3
"""Run GTOpen's GPU tests on a rented Colab card instead of the desktop's.

    python3 tools/cloud-gpu/cloud_gpu.py run -- \
        cargo test --release --features gpu -p solver --test gpu -- --test-threads=1

Builds here, starts a Colab machine, sends the programs, runs them, brings back
the log and stops the machine. README.md in this folder has the rest.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import shlex
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
CACHE = Path(os.environ.get("GTOPEN_CLOUD_CACHE", Path.home() / ".cache" / "gtopen-cloud-gpu"))
COLAB_CLI = "google-colab-cli==0.8.1"
# Used when this machine's Rust is older than the solver needs.
FALLBACK_RUST = "1.100.1"
# Every Colab host has these instructions; `native` would tie the program to
# the machine that built it.
TARGET_CPU = "x86-64-v3"
# G4 is an RTX PRO 6000, the same chip family as an RTX 5090, with 96 GB.
DEFAULT_CARDS = "G4,A100,L4,T4"
NO_CARD = "NONE"
CARDS = ("G4", "A100", "H100", "L4", "T4", NO_CARD)
# A plain T4 machine has 2 processor threads, and many tests compare the card
# with the processor. The bigger one has 8.
ASK_FOR = {NO_CARD: [], "T4": ["--gpu", "T4", "--high-mem"]}
MAX_MACHINES = 3
# What the CLI says to HTTP 412, Colab's answer when the account has its card.
ONE_CARD = "precondition failed"
# Colab units left alone, for the data generator and the owner's own use.
KEEP_UNITS = 200.0
MAX_MINUTES = 360
# Colab takes a machine with a card back 20 to 22 minutes after its start, busy
# or not, when no browser is connected to it (four of four, 24 Dec 2026). This
# leaves time to start and to bring the results back.
CARD_MINUTES = 17
VM_JOB = "/content/gtopen-job"
PART_BYTES = 20_000_000
SCOPES = [
    "openid",
    "https://www.googleapis.com/auth/userinfo.email",
    "https://www.googleapis.com/auth/colaboratory",
]


class Trouble(Exception):
    """Something to tell the person who ran this, without a traceback."""


def note(text: str) -> None:
    print(f"[cloud-gpu] {text}", file=sys.stderr, flush=True)


# ---------------------------------------------------------------- Colab


class Colab:
    """Google's own Colab command line tool, signed in for this one purpose."""

    # The tool asks for every permission it could ever use. A sign-in made by
    # sign_in.py has Colab only, and Google refuses a request for more.
    LAUNCH = (
        "import sys; import colab_cli.auth as a; "
        "a.PUBLIC_SCOPES[:] = sys.argv.pop(1).split(','); "
        "from colab_cli.cli import main; sys.argv[0] = 'colab'; main()"
    )

    def __init__(self, state: Path):
        self.state = state
        self.python = self._install()
        self.env = self._sign_in()

    def _install(self) -> Path:
        venv = CACHE / COLAB_CLI.replace("==", "-")
        python = venv / "bin" / "python"
        if not (venv / "ready").exists():
            note(f"installing {COLAB_CLI} (once)")
            shutil.rmtree(venv, ignore_errors=True)
            subprocess.run([sys.executable, "-m", "venv", str(venv)], check=True)
            subprocess.run([str(python), "-m", "pip", "install", "-q",
                            "--disable-pip-version-check", COLAB_CLI], check=True)
            (venv / "ready").touch()
        return python

    def _sign_in(self) -> dict:
        """The refresh token sign_in.py made.

        Best is a network secret: the session's proxy puts the token into the
        one request that needs it, and nothing in here ever sees it. Without
        one, GTOPEN_COLAB_LOGIN holds it."""
        client = json.loads(subprocess.run(
            [str(self.python), "-c",
             "from importlib import resources as r; "
             "print(r.files('colab_cli').joinpath('oauth_config.json').read_text())"],
            check=True, capture_output=True, text=True).stdout)["installed"]
        login = {
            "type": "authorized_user",
            "client_id": client["client_id"],
            "client_secret": client["client_secret"],
            "refresh_token": os.environ.get("GTOPEN_COLAB_LOGIN", "").strip()
            or "filled-in-by-the-network-secret",
        }
        path = CACHE / "login.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
            json.dump(login, f)
        env = dict(os.environ, GOOGLE_APPLICATION_CREDENTIALS=str(path))
        # start_machine() asks again itself. The one repeat left here is the
        # CLI's check whether a request that failed made a machine after all.
        env.update(COLAB_CLI_ASSIGN_RETRIES="1", COLAB_CLI_RETRY_BACKOFF="5")
        env.pop("GTOPEN_COLAB_LOGIN", None)
        return env

    def argv(self, *args: str) -> list[str]:
        return [str(self.python), "-c", self.LAUNCH, ",".join(SCOPES),
                "--auth", "adc", "--config", str(self.state), *args]

    def run(self, *args: str, check: bool = True, timeout: float = 600) -> subprocess.CompletedProcess:
        p = subprocess.run(self.argv(*args), env=self.env, capture_output=True, text=True,
                           timeout=timeout, stdin=subprocess.DEVNULL)
        if check and p.returncode != 0:
            said = re.sub(r"(token=)[^&\s]+", r"\1...", (p.stderr or p.stdout).strip())
            raise Trouble(f"colab {args[0]} failed: {said[-1500:]}")
        return p

    def units(self) -> float:
        p = self.run("usage", check=False)
        m = re.search(r"Current balance: ([\d.]+)", p.stdout)
        if not m:
            raise Trouble(
                "Colab did not accept the sign-in. Run sign_in.py on the owner's own computer "
                f"and save what it copies (README.md, Setting up).\n{(p.stderr or p.stdout).strip()[-800:]}")
        rate = re.search(r"Usage rate: ([\d.]+)", p.stdout)
        self.rate = float(rate.group(1)) if rate else 0.0
        return float(m.group(1))

    def machines(self) -> set[str]:
        """Every machine of the account, the owner's own notebooks included."""
        out = self.run("sessions").stdout
        return set(re.findall(r"^\[[^\]]*\] (\S+) \|", out, re.M))

    def jupyter(self, name: str, method: str, path: str, body: dict | None = None) -> dict | None:
        """One call to the machine's notebook server; None if there is no such file."""
        machine = json.loads(self.state.read_text())[name]
        req = urllib.request.Request(
            f"{machine['url'].rstrip('/')}/api/{path}", method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"X-Colab-Runtime-Proxy-Token": machine["token"],
                     "X-Colab-Client-Agent": "colab-cli", "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=120) as answer:
                return json.loads(answer.read() or b"{}")
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return None
            raise Trouble(f"{method} {path.split('?')[0]} on the machine: "
                          f"{e.code} {e.read()[:300].decode('utf-8', 'replace')}") from None
        except OSError as e:
            raise Trouble(f"{method} {path.split('?')[0]} on the machine: {e}") from None

    def endpoint(self, name: str) -> str:
        return json.loads(self.state.read_text())[name]["endpoint"]

    def adopt(self, name: str, endpoint: str, card: str) -> None:
        """Take over a machine another session started: its address is enough,
        the tool asks Colab for a fresh key when the time on the old is unknown."""
        self.state.parent.mkdir(parents=True, exist_ok=True)
        self.state.write_text(json.dumps({name: {
            "name": name, "endpoint": endpoint, "token": "", "url": "",
            "variant": "GPU", "accelerator": card}}))


# ------------------------------------------------- what we have running


class Ledger:
    """One small file per machine we started, shared by every session.

    Colab lists machines without saying who started them, so this is how the
    owner's own notebooks are told from ours. Only ours are ever stopped."""

    def __init__(self, folder: Path):
        self.folder = folder
        folder.mkdir(parents=True, exist_ok=True)

    def path(self, name: str) -> Path:
        return self.folder / f"{name}.json"

    def write(self, entry: dict) -> None:
        tmp = self.path(entry["name"]).with_suffix(".tmp")
        tmp.write_text(json.dumps(entry, indent=1) + "\n")
        tmp.replace(self.path(entry["name"]))

    def read(self, name: str) -> dict:
        try:
            return json.loads(self.path(name).read_text())
        except FileNotFoundError:
            raise Trouble(f"no job called {name} in {self.folder}") from None

    def all(self) -> list[dict]:
        found = []
        for p in sorted(self.folder.glob("*.json")):
            try:
                found.append(json.loads(p.read_text()))
            except (OSError, ValueError):
                pass
        return found

    def running(self) -> list[dict]:
        return [e for e in self.all() if e.get("state") == "running"]


def default_ledger() -> Path:
    shared = Path("/mnt/project-files")
    base = shared / "cloud-gpu" if shared.is_dir() else CACHE
    return Path(os.environ.get("GTOPEN_CLOUD_LEDGER", base / "jobs"))


def sweep(colab: Colab, ledger: Ledger) -> list[dict]:
    """Close the books on machines that are gone and stop any of ours that
    should have ended by now. Returns those still at work."""
    ours = ledger.running()
    if not ours:
        return []
    there = colab.machines()
    left = []
    for e in ours:
        if e["endpoint"] not in there:
            ledger.write({**e, "state": "gone"})
        elif time.time() > e["deadline"] + (e["hold_minutes"] + 10) * 60:
            note(f"stopping {e['name']}, which should have ended by itself")
            stop_machine(colab, ledger, e, "overdue")
        else:
            left.append(e)
    return left


def stop_machine(colab: Colab, ledger: Ledger, entry: dict, state: str) -> None:
    for attempt in range(4):
        p = colab.run("stop", "-s", entry["endpoint"], check=False)
        if p.returncode == 0 or entry["endpoint"] not in colab.machines():
            ledger.write({**entry, "state": state, "ended": time.time()})
            return
        time.sleep(5 * (attempt + 1))
    raise Trouble(f"could not stop {entry['name']} ({entry['endpoint']}); it still costs units. "
                  f"It releases itself by {time.strftime('%H:%M UTC', time.gmtime(entry['deadline'] + entry['hold_minutes'] * 60))}")


# ------------------------------------------------------- building a job


def git(*args: str) -> str:
    return subprocess.run(["git", "-C", str(REPO), *args], check=True,
                          capture_output=True, text=True).stdout


def rust() -> list[str]:
    """`cargo`, with a newer Rust if this machine's is too old for the solver."""
    need = re.search(r'^rust-version = "([\d.]+)"',
                     (REPO / "crates/solver/Cargo.toml").read_text(), re.M).group(1)
    have = re.search(r"(\d+\.\d+)", subprocess.run(
        ["rustc", "--version"], capture_output=True, text=True, cwd=REPO).stdout)
    as_pair = lambda v: tuple(int(x) for x in v.split(".")[:2])
    if have and as_pair(have.group(1)) >= as_pair(need):
        return ["cargo"]
    if FALLBACK_RUST not in subprocess.run(["rustup", "toolchain", "list"],
                                           capture_output=True, text=True).stdout:
        note(f"installing Rust {FALLBACK_RUST} (once)")
        subprocess.run(["rustup", "toolchain", "install", FALLBACK_RUST, "--profile", "minimal"],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return ["cargo", f"+{FALLBACK_RUST}"]


# The options of `cargo test` that are followed by a value.
TAKES_VALUE = {"-p", "--package", "--exclude", "--test", "--bin", "--example", "--bench", "-F", "--features",
               "--target", "--profile", "--manifest-path", "-j", "--jobs", "--color", "--config", "-Z"}


def split_cargo(argv: list[str]) -> tuple[str, list[str], list[str]]:
    """`cargo test A NAME -- B` as ("test", A, [NAME, B]): cargo hands the
    name filter to the program, so it is not part of the build."""
    cut = argv.index("--") if "--" in argv else len(argv)
    head, tail = argv[1:cut], argv[cut + 1:]
    if not head or head[0] not in ("test", "run", "build"):
        raise Trouble("only cargo test, cargo run and cargo build are understood; "
                      "anything else goes after `sh`")
    args = head[1:]
    if head[0] == "test":
        for i, word in enumerate(args):
            if not word.startswith("-") and (i == 0 or args[i - 1] not in TAKES_VALUE):
                return "test", args[:i] + args[i + 1:], [word, *tail]
    return head[0], args, tail


def build(kind: str, args: list[str], tree: Path, cargo: list[str]) -> list[dict]:
    """Build without running; the programs cargo made, in its order."""
    # A folder for each version: in a shared one cargo takes the program it
    # just built from one checkout as up to date for the other.
    out = REPO / "target" / "cloud-gpu" / ("here" if tree == REPO else tree.name)
    cmd = [*cargo, "build" if kind == "run" else kind, *args, "--message-format=json-render-diagnostics",
           "--target-dir", str(out)]
    if kind == "test":
        cmd.append("--no-run")
    env = dict(os.environ, RUSTFLAGS=f"-C target-cpu={TARGET_CPU} -A warnings",
               CARGO_PROFILE_RELEASE_STRIP="symbols")
    note("building: cargo " + " ".join([kind, *args]))
    p = subprocess.run(cmd, cwd=tree, env=env, stdout=subprocess.PIPE, text=True)
    if p.returncode != 0:
        raise Trouble("the build failed; no machine was started")
    made = []
    for line in p.stdout.splitlines():
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if m.get("reason") != "compiler-artifact" or not m.get("executable"):
            continue
        made.append({"path": Path(m["executable"]), "name": m["target"]["name"],
                     "kind": m["target"]["kind"][0], "test": m["profile"]["test"],
                     "crate": Path(m["manifest_path"]).parent})
    if not made or (kind == "test" and not any(b["test"] for b in made)):
        raise Trouble("cargo built no program for: " + " ".join([kind, *args]))
    return made


class Job:
    """A folder laid out as the machine will unpack it."""

    def __init__(self, folder: Path, minutes: int, hold: int, get: list[str], needs_card: bool):
        self.folder = folder
        self.spec = {"minutes": minutes, "hold_minutes": hold, "get": get, "trees": [],
                     "programs": [], "steps": [], "part_bytes": PART_BYTES, "needs_card": needs_card}
        (folder / "bin").mkdir(parents=True)
        self.trees: dict[str, dict] = {}

    def tree(self, ref: str | None, need: list[str]) -> dict:
        """The checkout a step belongs to: this one, or another version of it."""
        key = ref or "."
        if key in self.trees:
            return self.trees[key]
        if ref is None:
            path, against = REPO, []
        else:
            sha = git("rev-parse", "--verify", f"{ref}^{{commit}}").strip()
            path, against = CACHE / "trees" / sha[:12], [sha]
            if not (path / "Cargo.toml").exists():
                git("worktree", "prune")
                git("worktree", "add", "--detach", str(path), sha)
        base = git("merge-base", *(against or ["HEAD"]), "origin/master").strip()
        tree = {"id": f"t{len(self.trees)}", "path": str(path), "base": base,
                "deleted": [], "need": need}
        changed = [l.split("\t") for l in
                   git("diff", "--no-renames", "--name-status", base, *against).splitlines()]
        new = [] if ref else git("ls-files", "--others", "--exclude-standard").splitlines()
        tree["deleted"] = [name for how, name in changed if how == "D"]
        for name in [name for how, name in changed if how != "D"] + new:
            self.add_file(tree, path / name, name)
        self.trees[key] = tree
        self.spec["trees"].append(tree)
        return tree

    def add_file(self, tree: dict, source: Path, name: str) -> None:
        if source.is_file():
            to = self.folder / "trees" / tree["id"] / name
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, to)

    def send(self, tree: dict, item: str) -> None:
        source, _, name = item.partition("=")
        root = Path(source).resolve()
        if not root.exists():
            raise Trouble(f"--send {source}: no such file or folder")
        if not name:
            try:
                name = str(root.relative_to(REPO))
            except ValueError:
                raise Trouble(f"--send {source} is outside the checkout; say where it goes: {source}=PLACE") from None
        for p in ([root] if root.is_file() else sorted(q for q in root.rglob("*") if q.is_file())):
            self.add_file(tree, p, name if root.is_file() else str(Path(name) / p.relative_to(root)))

    def program(self, built: dict, to: str) -> str:
        data = built["path"].read_bytes()
        file = f"{built['name']}-{hashlib.sha256(data).hexdigest()[:12]}"
        (self.folder / "bin" / file).write_bytes(data)
        self.spec["programs"].append({"file": file, "to": to})
        return to

    def add_step(self, words: list[str], need: list[str], cargo: list[str]) -> None:
        ref = None
        if words and words[0].startswith("@"):
            ref, words = words[0][1:], words[1:]
        env = {}
        while words and re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", words[0]):
            k, _, v = words[0].partition("=")
            env[k], words = v, words[1:]
        if not words:
            raise Trouble("an empty step")
        tree = self.tree(ref, need)
        label = f"@{ref} " if ref else ""
        if words[0] == "sh":
            self.spec["steps"].append({"name": label + " ".join(words[1:]), "cwd": tree["path"],
                                       "argv": ["bash", "-c", " ".join(words[1:])], "env": env})
            return
        if words[0] != "cargo":
            raise Trouble(f"a step starts with `cargo` or `sh`, not {words[0]!r}")
        kind, args, rest = split_cargo(words)
        for b in build(kind, args, Path(tree["path"]), cargo):
            if kind == "test" and not b["test"]:
                # solve-cli, which some tests call where cargo left it.
                self.program(b, str(b["path"]))
                continue
            if kind == "test":
                to = self.program(b, f"{VM_JOB}/programs/{tree['id']}/{b['name']}-{b['kind']}")
            else:
                sub = "examples/" if b["kind"] == "example" else ""
                to = self.program(b, f"{tree['path']}/target/release/{sub}{b['name']}")
            if kind == "build":
                continue
            # cargo runs a test in its crate's folder, a program where cargo was called.
            cwd = b["crate"] if kind == "test" else tree["path"]
            self.spec["steps"].append({
                "name": label + " ".join([b["name"], *rest]), "cwd": str(cwd), "argv": [to, *rest],
                "env": {"CARGO_MANIFEST_DIR": str(b["crate"]), **env}})

    def pack(self) -> list[Path]:
        if not self.spec["steps"]:
            raise Trouble("nothing to run: a `cargo build` step needs a step that uses what it built")
        (self.folder / "job.json").write_text(json.dumps(self.spec))
        shutil.copy2(HERE / "vm_runner.py", self.folder)
        whole = self.folder.with_suffix(".tar.xz")
        with tarfile.open(whole, "w:xz", preset=3) as tar:
            tar.add(self.folder, arcname=".")
        data = whole.read_bytes()
        whole.unlink()
        parts = []
        for i in range(0, len(data), PART_BYTES):
            p = self.folder.parent / f"part.{i // PART_BYTES:03d}"
            p.write_bytes(data[i:i + PART_BYTES])
            parts.append(p)
        self.sha = hashlib.sha256(data).hexdigest()
        note(f"{len(self.spec['steps'])} step(s), {len(data) / 1e6:.1f} MB to send")
        return parts


# ----------------------------------------------------------- one machine

# Runs as a startup file of the machine's notebook kernel: starting a kernel is
# plain HTTPS, while running a cell needs a websocket, which the proxy of a
# Claude session does not carry. The runner is a process of its own; the kernel
# stays with it.
BOOT = """
def gtopen():
    import glob, hashlib, json, os, subprocess, sys, tarfile, time
    job = {job!r}
    try:
        os.makedirs(job)
    except FileExistsError:
        return
    try:
        data = b"".join(open(p, "rb").read() for p in sorted(glob.glob("/content/gtopen-part.*")))
        assert hashlib.sha256(data).hexdigest() == {sha!r}, "the job arrived damaged"
        open(job + ".tar.xz", "wb").write(data)
        with tarfile.open(job + ".tar.xz") as t:
            t.extractall(job, filter="data")
        runner = subprocess.Popen([sys.executable, job + "/vm_runner.py"], start_new_session=True,
                                  stdout=open(job + "/runner.log", "w"), stderr=subprocess.STDOUT)
    except Exception as e:
        json.dump(dict(state="failed", steps=[], error=repr(e)), open(job + "/status.json", "w"))
        return
    while runner.poll() is None:
        time.sleep(5)
gtopen()
del gtopen
"""
STARTUP = "etc/ipython/startup"


def start_machine(colab: Colab, ledger: Ledger, name: str, cards: list[str], wait_minutes: float) -> str:
    """The first card Colab has of those asked for."""
    until = time.time() + wait_minutes * 60
    told = set()

    def tell(text: str) -> None:
        if text not in told:
            told.add(text)
            note(text)

    while True:
        for card in cards:
            p = colab.run("new", "-s", name, *ASK_FOR.get(card, ["--gpu", card]), check=False)
            if p.returncode == 0:
                note(f"machine ready: {card}")
                return card
            said = ((p.stderr or p.stdout).strip().splitlines()[-1:] or [""])[0]
            if ONE_CARD in said and card != NO_CARD:
                # Refused for the account, so another card gets the same answer.
                with_card = [e["name"] for e in sweep(colab, ledger) if e["card"] != NO_CARD]
                tell("Colab gives this account one card at a time; waiting for "
                     + (", ".join(with_card) or "a machine that is not ours"))
                break
            tell(f"no {card} free, asking again every minute" if "HTTP 503" in said
                 else f"no {card}: {said[:200]}")
        if time.time() > until:
            raise Trouble(f"no machine in {wait_minutes:.0f} minutes ({', '.join(cards)})")
        time.sleep(60 if len(cards) == 1 else 30)


def launch(colab: Colab, name: str, parts: list[Path], sha: str, work: Path) -> None:
    # A new machine answers with errors until its notebook server is up.
    until = time.time() + 180
    for p in parts:
        while True:
            try:
                colab.jupyter(name, "PUT", f"contents/content/gtopen-{p.name}", {
                    "type": "file", "format": "base64", "chunk": 1,
                    "content": base64.b64encode(p.read_bytes()).decode()})
                break
            except Trouble:
                if time.time() > until:
                    raise
                time.sleep(5)
    boot = BOOT.format(job=VM_JOB, sha=sha)
    for i in range(1, STARTUP.count("/") + 2):
        folder = "/".join(STARTUP.split("/")[:i])
        if colab.jupyter(name, "GET", f"contents/{folder}?content=0") is None:
            colab.jupyter(name, "PUT", f"contents/{folder}", {"type": "directory"})
    colab.jupyter(name, "PUT", f"contents/{STARTUP}/00-gtopen.py",
                  {"type": "file", "format": "text", "content": boot})
    colab.jupyter(name, "POST", "kernels", {"name": "python3"})
    until = time.time() + 120
    while not fetch(colab, name, "status.json", work / "status.json"):
        if time.time() > until:
            raise Trouble("the job did not start on the machine")
        time.sleep(3)


def fetch(colab: Colab, name: str, remote: str, local: Path) -> bool:
    local.unlink(missing_ok=True)
    p = colab.run("download", "-s", name, f"{VM_JOB}/{remote}", str(local), check=False, timeout=300)
    return p.returncode == 0 and local.exists()


def follow(colab: Colab, entry: dict, work: Path) -> dict:
    """Print the job's log as it grows, until the job ends."""
    shown, lost, last = 0, 0, ""
    while True:
        if not fetch(colab, entry["name"], "status.json", work / "status.json"):
            lost += 1
            if lost % 4 == 0 and entry["endpoint"] not in colab.machines():
                raise Trouble("Colab took the machine back before the job ended")
            if lost > 40:
                raise Trouble("no word from the machine for ten minutes")
            time.sleep(15)
            continue
        lost = 0
        st = json.loads((work / "status.json").read_text())
        if st["state"] != last:
            last = st["state"]
            m = st.get("machine") or {}
            note(f"{last}" + (f" on {m['card']} ({m['card_mb'] / 1000:.0f} GB, {m['threads']} threads)"
                              if last == "running" and m.get("card") else ""))
        fresh = st.get("log_bytes", 0) - shown
        if fresh > 0:
            tail = st["tail"].encode()
            sys.stdout.write(tail[-fresh:].decode("utf-8", "replace") if fresh <= len(tail)
                             else f"[... {fresh - len(tail)} bytes, in log.txt ...]\n" + st["tail"])
            sys.stdout.flush()
            shown = st["log_bytes"]
        if st["state"] in ("done", "failed"):
            return st
        time.sleep(15)


def bring_back(colab: Colab, entry: dict, st: dict, work: Path) -> Path:
    whole = work / "results.tar.xz"
    with whole.open("wb") as out:
        for i in range(st.get("result_parts", 0)):
            part = work / "part"
            for _ in range(3):
                if fetch(colab, entry["name"], f"results.{i:03d}", part):
                    break
            else:
                raise Trouble("the results did not arrive; the machine keeps them for "
                              f"{entry['hold_minutes']} minutes: cloud_gpu.py wait {entry['name']}")
            out.write(part.read_bytes())
    to = Path(entry["results"])
    to.mkdir(parents=True, exist_ok=True)
    with tarfile.open(whole) as tar:
        tar.extractall(to, filter="data")
    (to / "status.json").write_text(json.dumps(st, indent=1))
    return to


def finish(colab: Colab, ledger: Ledger, entry: dict, work: Path) -> int:
    """Follow a job to its end, fetch what it made, stop its machine."""
    st = follow(colab, entry, work)
    to = bring_back(colab, entry, st, work)
    stop_machine(colab, ledger, entry, st["state"])
    print(f"\n--- {entry['name']} on {(st.get('machine') or {}).get('card') or 'no card'}")
    for s in st["steps"]:
        how = "TIME UP" if s["timed_out"] else "ok" if s["code"] == 0 else f"FAILED (exit {s['code']})"
        busy = f", card {s['card_busy_pct']}% busy, {s['card_peak_mb'] / 1000:.1f} GB" \
            if s.get("card_busy_pct") is not None else ""
        print(f"{how:>8}  {s['seconds']:>7.1f} s{busy}  {s['name']}")
    if st.get("error"):
        print(f"the job could not run: {st['error']}")
    print(f"results: {to}")
    try:
        used = entry["units_before"] - colab.units()
        print(f"machine stopped; units used by the account meanwhile: {used:.2f}")
    except Trouble:
        print("machine stopped")
    ok = st["state"] == "done" and all(s["code"] == 0 for s in st["steps"])
    return 0 if ok else 1


# -------------------------------------------------------------- commands


def split_step(text: str) -> list[str]:
    """The words of a step; what follows `sh` stays as it was written."""
    m = re.match(r"((?:@\S+\s+)?(?:\w+=\S*\s+)*)sh\s+(.+)", text, re.S)
    return [*shlex.split(m[1]), "sh", m[2]] if m else shlex.split(text)


def cmd_run(a) -> int:
    steps = [split_step(s) for s in a.step] + ([a.command] if a.command else [])
    if not steps:
        raise Trouble("nothing to run: put the command after `--`, or use --step")
    cards = [c.strip().upper() for c in a.gpu.split(",") if c.strip()]
    if not cards or any(c not in CARDS for c in cards):
        raise Trouble(f"cards are {', '.join(CARDS)}")
    most = MAX_MINUTES if cards == [NO_CARD] else CARD_MINUTES
    if not 1 <= a.minutes <= most:
        raise Trouble(f"--minutes goes from 1 to {most} here; Colab takes a machine with a card back "
                      "after about 20, so share long work out over several runs")

    name = f"gtopen-{time.strftime('%m%d-%H%M', time.gmtime())}-{secrets.token_hex(2)}"
    work = CACHE / "work" / name
    job = Job(work / "job", a.minutes, a.hold, a.get, needs_card=NO_CARD not in cards)
    cargo = rust() if any("cargo" in s for s in steps) else []
    for s in steps:
        job.add_step(s, a.need, cargo)
    for item in a.send:
        for tree in job.spec["trees"]:
            job.send(tree, item)
    parts = job.pack()
    if a.build_only:
        print(work)
        return 0

    colab, ledger = Colab(work / "sessions.json"), Ledger(default_ledger())
    before = colab.units()
    if before < KEEP_UNITS:
        raise Trouble(f"{before:.0f} Colab units left; {KEEP_UNITS:.0f} are kept for other use")
    until = time.time() + a.wait_minutes * 60
    while len(busy := sweep(colab, ledger)) >= MAX_MACHINES:
        if time.time() > until:
            raise Trouble(f"{MAX_MACHINES} machines of ours are already at work: "
                          + ", ".join(e["name"] for e in busy))
        note(f"{len(busy)} machines of ours at work, waiting for one to end")
        time.sleep(30)

    card = start_machine(colab, ledger, name, cards, a.wait_minutes)
    # From here on the machine costs units, so whatever fails must stop it.
    entry = {"name": name, "label": a.label, "state": "running", "card": card,
             "endpoint": colab.endpoint(name), "started": time.time(),
             "deadline": time.time() + (a.minutes + 5) * 60, "hold_minutes": a.hold,
             "units_before": before, "results": str(Path(a.out or REPO / "output" / "cloud-gpu" / name).resolve()),
             "steps": [s["name"] for s in job.spec["steps"]]}
    ledger.write(entry)
    done = False
    try:
        launch(colab, name, parts, job.sha, work)
        if a.detach:
            done = True
            print(f"started {name} on {card}; collect it with: cloud_gpu.py wait {name}")
            print(f"it keeps its results for {a.hold} minutes after it ends")
            return 0
        code = finish(colab, ledger, entry, work)
        done = True
        return code
    finally:
        if not done and not a.keep:
            stop_machine(colab, ledger, entry, "stopped")
        shutil.rmtree(work / "job", ignore_errors=True)


def cmd_wait(a) -> int:
    ledger = Ledger(default_ledger())
    entry = ledger.read(a.name)
    if entry["state"] != "running":
        raise Trouble(f"{a.name} is over ({entry['state']})")
    work = CACHE / "work" / a.name
    work.mkdir(parents=True, exist_ok=True)
    colab = Colab(work / "sessions.json")
    colab.adopt(entry["name"], entry["endpoint"], entry["card"])
    if not Path(entry["results"]).parent.parent.exists():
        entry["results"] = str(REPO / "output" / "cloud-gpu" / a.name)
    return finish(colab, ledger, entry, work)


def cmd_status(a) -> int:
    colab, ledger = Colab(CACHE / "status-sessions.json"), Ledger(default_ledger())
    units = colab.units()
    ours = sweep(colab, ledger)
    others = colab.machines() - {e["endpoint"] for e in ours}
    print(f"{units:.0f} Colab units left ({KEEP_UNITS:.0f} of them kept for other use), "
          f"{colab.rate:.2f} an hour in use now")
    for e in ours:
        mins = (time.time() - e["started"]) / 60
        print(f"{e['name']}  {e['card']}  {mins:.0f} min  {e['label'] or e['steps'][0]}")
    if not ours:
        print("no machine of ours is running")
    if others:
        print(f"{len(others)} other machine(s) on the account, not ours: left alone")
    return 0


def cmd_stop(a) -> int:
    colab, ledger = Colab(CACHE / "status-sessions.json"), Ledger(default_ledger())
    entry = ledger.read(a.name)
    if entry["state"] != "running":
        print(f"{a.name} is over ({entry['state']})")
        return 0
    stop_machine(colab, ledger, entry, "stopped")
    print(f"{a.name} stopped")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="what", required=True)
    r = sub.add_parser("run", help="build, start a machine, run, bring back, stop")
    r.add_argument("--gpu", default=DEFAULT_CARDS,
                   help=f"cards to try in order (default {DEFAULT_CARDS}); `none` for a machine without one")
    r.add_argument("--minutes", type=int, default=CARD_MINUTES,
                   help=f"the job ends after this long (default {CARD_MINUTES}, the most with a card)")
    r.add_argument("--step", action="append", default=[], metavar="COMMAND",
                   help="one command as a single string; repeat for several on the same machine")
    r.add_argument("--send", action="append", default=[], metavar="PATH[=PLACE]",
                   help="also send a file or folder that git does not know")
    r.add_argument("--get", action="append", default=[], metavar="PATTERN",
                   help="bring back files the job wrote, as a pattern from the checkout's root")
    r.add_argument("--need", action="append", default=[], metavar="FOLDER",
                   help="also lay out this folder of research/, web/research/ or docs/")
    r.add_argument("--label", default="", help="who or what this is for, shown by `status`")
    r.add_argument("--out", help="where results go (default output/cloud-gpu/NAME)")
    r.add_argument("--wait-minutes", type=float, default=60, help="how long to wait for a free card (default 60)")
    r.add_argument("--hold", type=int, default=15, metavar="MINUTES",
                   help="how long the machine keeps uncollected results (default 15)")
    r.add_argument("--detach", action="store_true", help="do not wait for the end; collect with `wait`")
    r.add_argument("--keep", action="store_true", help="on a failure here, leave the machine to end by itself")
    r.add_argument("--build-only", action="store_true", help="stop before a machine is started")
    r.add_argument("command", nargs=argparse.REMAINDER, help="-- cargo test ... | cargo run ... | sh ...")
    w = sub.add_parser("wait", help="follow a job started with --detach, from any session")
    w.add_argument("name")
    sub.add_parser("status", help="units left and what is running")
    s = sub.add_parser("stop", help="stop one of our machines now")
    s.add_argument("name")
    a = p.parse_args()
    if a.what == "run" and a.command[:1] == ["--"]:
        a.command = a.command[1:]
    try:
        return {"run": cmd_run, "wait": cmd_wait, "status": cmd_status, "stop": cmd_stop}[a.what](a)
    except Trouble as e:
        note(str(e))
        return 2


if __name__ == "__main__":
    sys.exit(main())
