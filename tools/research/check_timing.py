#!/usr/bin/env python3
"""When should a solve check its accuracy? Record solves with a check every
few rounds, then play ways of timing the checks on the recordings.

    python tools/research/check_timing.py record --out DIR [--games six,ks7h2d]
    python tools/research/check_timing.py show DIR
    python tools/research/check_timing.py gaps DIR
    python tools/research/check_timing.py app --before OLD-SERVER --after NEW-SERVER --out FILE

`record` runs `crates/solver/examples/check_trace.rs`, one process per game
(it takes the card's turn for each solve). A check does not change a solve,
so one recording answers for every timing (`check_trace replay` plays them).
`app` times whole solves on two builds of the server, one after the other, as
the page asks for them, and says whether they ended with the same strategies.
Standard library only.
"""

import argparse
import contextlib
import glob
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from preflop_solve_timing import CASH, GAMES, call, game  # noqa: E402
from report_trust_timing import RANGE_IP, RANGE_OOP, STREETS  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

PREFLOP = dict(GAMES)
PREFLOP["six"] = game(
    6, stack=100.0, limp=True, open_raises=[2.5], max_raises=4, add_allin=False,
    allin_threshold=0.85, rake_pct=5.0, rake_cap=3.0, **CASH
)


def spot(board, **tree):
    with open(os.path.join(ROOT, "bench_spot.json")) as f:
        s = json.load(f)
    s["board"] = board
    s["tree"].update(tree)
    return s


SPOTS = {
    "ks7h2d": spot("Ks7h2d"),
    "9h8h6d": spot("9h8h6d"),
    "threebet_ks7h2d": spot("Ks7h2d", starting_pot=200, effective_stack=900),
    "turn": spot("Ks7h2d5c"),
}

# name: (kind, config, every, most rounds, stop at, environment)
RUNS = {
    "six": ("preflop", PREFLOP["six"], 10, 2500, 0.0045, {}),
    "short_stacks": ("preflop", PREFLOP["short_stacks"], 10, 2500, 0.0045, {}),
    "final_table": ("preflop", PREFLOP["final_table"], 10, 2500, 0.0045, {}),
    "eight_plain": ("preflop", PREFLOP["eight_plain"], 10, 2500, 0.0045, {}),
    # costs only: a card too small for the game in one piece
    "eight_parts": ("preflop", PREFLOP["eight_plain"], 25, 50, 0.0, {"TRACE_BUDGET_MB": "700"}),
}
for name, cfg in SPOTS.items():
    RUNS[name] = ("postflop", cfg, 1, 800, 0.1, {})


def record(args):
    os.makedirs(args.out, exist_ok=True)
    exe = os.path.join(args.target or os.path.join(ROOT, "target"), "release", "examples", "check_trace")
    if os.name == "nt":
        exe += ".exe"
    for name in args.games.split(","):
        kind, cfg, every, rounds, stop, env = RUNS[name]
        config = os.path.join(args.out, name + ".config.json")
        with open(config, "w") as f:
            json.dump(cfg, f)
        cmd = [exe, kind, config, os.path.join(args.out, name + ".jsonl"), str(every), str(rounds), str(stop)]
        print("recording", name, flush=True)
        subprocess.run(cmd, check=True, env={**os.environ, **env})
        line(args.out, name)


def read(folder, name):
    with open(os.path.join(folder, name + ".jsonl")) as f:
        return [json.loads(x) for x in f]


def mean(xs):
    xs = list(xs)
    return sum(xs) / len(xs) if xs else 0.0


def line(folder, name):
    ev = read(folder, name)
    rounds = [e for e in ev if e["event"] == "round"]
    checks = [e for e in ev if e["event"] == "check"]
    down = [e["seconds"] for e in ev if e["event"] == "download"]
    refresh = [e["refresh_seconds"] for e in rounds if e.get("refresh_seconds")]
    ms = 1000
    by = {}
    for e in rounds:
        by.setdefault(e.get("samples", 0), []).append(e["seconds"])
    per = ", ".join(f"{ms * mean(v):.1f} ms ({len(v)} rounds{f' on {k} samples' if k else ''})" for k, v in by.items())
    print(f"{name}: a round {per}; a check {ms * mean(e['seconds'] for e in checks[1:]):.1f} ms; "
          f"a download {ms * mean(down):.1f} ms; a refresh {ms * mean(refresh):.1f} ms; "
          f"last gap {checks[-1]['gap']:.5f} at round {checks[-1]['round']}", flush=True)


def show(args):
    for path in sorted(glob.glob(os.path.join(args.folder, "*.jsonl"))):
        line(args.folder, os.path.basename(path)[: -len(".jsonl")])


def gaps(args):
    """The gaps alone, short enough to paste; each line ends with its sum."""
    for path in sorted(glob.glob(os.path.join(args.folder, "*.jsonl"))):
        name = os.path.basename(path)[: -len(".jsonl")]
        ev = read(args.folder, name)
        checks = [e for e in ev if e["event"] == "check"]
        scale = 1000 if "preflop" in str(ev[0].get("kind")) else 100
        leaf = mean(e.get("leaf_seconds", 0.0) for e in checks[1:])
        print(f"## {name}: every {checks[0]['round']}, gaps x {scale}, leaf part of a check {1000 * leaf:.0f} ms")
        xs = [round(e["gap"] * scale, 2 if e["gap"] * scale < 10 else 1) for e in checks]
        for i in range(0, len(xs), 25):
            row = xs[i : i + 25]
            print(" ".join(f"{x:g}" for x in row), f"= {sum(row):.2f}")


def heads_up(board, pot=60, stack=970, target=0.3):
    return ("", {"board": board, "range_oop": RANGE_OOP, "range_ip": RANGE_IP, "starting_pot": pot,
                 "effective_stack": stack, "allin_threshold": 67, "max_raises": 3, "oop": STREETS,
                 "ip": STREETS}, target)


THREE = ("/mw", {"board": "Ks9s4c", "ranges": [RANGE_OOP, RANGE_IP, RANGE_IP], "starting_pot": 90,
                 "stacks": [970, 970, 970], "sizes": [{"bet": "50", "raise": "60"}] * 3,
                 "allin_threshold": 67, "max_raises": 2}, 0.5)
APP = {
    "ks7h2d": heads_up("Ks7h2d"),
    "9h8h6d": heads_up("9h8h6d"),
    "ks7h2d to 0.1%": heads_up("Ks7h2d", target=0.1),
    "threebet_ks7h2d": heads_up("Ks7h2d", 200, 900),
    "turn": heads_up("Ks7h2d5c"),
    "three_players": THREE,
    **{name: ("/preflop", PREFLOP[name], 0.005) for name in ("six", "short_stacks", "final_table", "eight_plain")},
}


@contextlib.contextmanager
def card_turn():
    """The card's shared turn (`gpu_turn.rs`), for as long as the solve runs."""
    folder = os.environ.get("ProgramData") if os.name == "nt" else tempfile.gettempdir()
    with open(os.path.join(folder, "gtopen-gpu-0.lock"), "a+b") as f:
        f.seek(0)
        if os.name == "nt":
            import msvcrt

            while True:
                try:
                    msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except OSError:
                    time.sleep(0.1)
        else:
            import fcntl

            fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            if os.name == "nt":
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)


def solve_in_app(url, name, old):
    """One press of SOLVE on a fresh spot: seconds, rounds, checks, the end."""
    kind, spot, target = APP[name]
    # a spot like the one before would start from its answer
    call(url, "/api/spot", {**heads_up("2c2d2h2s3c")[1], "range_oop": "AA", "range_ip": "KK"})
    call(url, f"/api{kind}/spot", spot)
    if kind == "/preflop":
        body = {"iterations": 3000, "target_gap": target, "early_preview": True}
        every = 50
    else:
        body = {"max_iterations": 1000, "target_exploit_pct": target}
        every = 10
    if old:
        body["check_every"] = every
    with card_turn():
        start = time.monotonic()
        call(url, f"/api{kind}/solve", body)
        checks = set()
        while True:
            st = call(url, f"/api{kind}/status")
            checks.add(st.get("accuracy_iteration"))
            if st["state"] != "running":
                break
            time.sleep(0.05)
        seconds = time.monotonic() - start
    if st.get("error"):
        sys.exit(f"{name}: {st['error']}")
    root = call(url, f"/api{kind}/node", {"path": []})
    preflop = kind == "/preflop"
    return {
        "seconds": round(seconds, 2), "rounds": st["iteration"], "gpu": st["gpu"],
        "gap": st["gap_total"] if preflop else st["exploit_pct"],
        "checks": len(checks - {None}) if preflop else len(st["history"]),
        "evs": st.get("evs"),
        "end": hashlib.sha256(json.dumps(root, sort_keys=True).encode()).hexdigest()[:12],
    }


def app(args):
    sides = {"before": (args.before, 3796), "after": (args.after, 3797)}
    out, servers = {}, []
    try:
        for name, (exe, port) in sides.items():
            log = open(f"{args.out}.{name}.log", "w")
            servers.append(subprocess.Popen(
                [exe], cwd=ROOT, stdout=log, stderr=log, env={**os.environ, "PORT": str(port), "GTOPEN_HOST": "127.0.0.1"}))
            for _ in range(600):
                try:
                    urllib.request.urlopen(f"http://127.0.0.1:{port}/api/status", timeout=5).read()
                    break
                except OSError:
                    time.sleep(0.2)
        for name in args.games.split(",") if args.games else APP:
            rows = {side: [] for side in sides}
            for _ in range(args.repeat):
                for side, (_, port) in sides.items():
                    rows[side].append(solve_in_app(f"http://127.0.0.1:{port}", name, side == "before"))
            out[name] = rows
            with open(args.out, "w") as f:
                json.dump(out, f, indent=1)
            a, b = (min(rows[side], key=lambda r: r["seconds"]) for side in sides)
            print(f"{name}: {a['seconds']} s, {a['checks']} checks, round {a['rounds']}, gap {a['gap']:.5f} / "
                  f"{b['seconds']} s, {b['checks']} checks, round {b['rounds']}, gap {b['gap']:.5f}; "
                  f"{100 * (1 - b['seconds'] / a['seconds']):.0f}% less time, "
                  f"{'the same strategies' if a['end'] == b['end'] else 'other strategies'}, card {a['gpu']}/{b['gpu']}",
                  flush=True)
    finally:
        for server in servers:
            server.terminate()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="what", required=True)
    r = sub.add_parser("record")
    r.add_argument("--out", required=True)
    r.add_argument("--games", default=",".join(RUNS))
    r.add_argument("--target", default="", help="cargo's target folder")
    s = sub.add_parser("show")
    s.add_argument("folder")
    g = sub.add_parser("gaps")
    g.add_argument("folder")
    a = sub.add_parser("app")
    a.add_argument("--before", required=True, help="the server program without the change")
    a.add_argument("--after", required=True, help="the server program with it")
    a.add_argument("--games", default="")
    a.add_argument("--repeat", type=int, default=2, help="solves on each side; the fastest counts")
    a.add_argument("--out", required=True)
    args = p.parse_args()
    {"record": record, "show": show, "gaps": gaps, "app": app}[args.what](args)


if __name__ == "__main__":
    main()
