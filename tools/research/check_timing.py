#!/usr/bin/env python3
"""When should a solve check its accuracy? Record solves with a check every
few rounds, then play ways of timing the checks on the recordings.

    python tools/research/check_timing.py record --out DIR [--games six,ks7h2d]
    python tools/research/check_timing.py show DIR
    python tools/research/check_timing.py gaps DIR

`record` runs `crates/solver/examples/check_trace.rs`, one process per game
(it takes the card's turn for each solve). A check does not change a solve,
so one recording answers for every timing. Standard library only.
"""

import argparse
import glob
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from preflop_solve_timing import CASH, GAMES, game  # noqa: E402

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
    args = p.parse_args()
    {"record": record, "show": show, "gaps": gaps}[args.what](args)


if __name__ == "__main__":
    main()
