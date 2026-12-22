#!/usr/bin/env python3
"""Time Preflop Lab solves on a running GTOpen server the way a user sees
them (the page's own requests, wall clock, accuracy checks included), and
compare two such runs.

    python tools/research/preflop_solve_timing.py run --url http://127.0.0.1:3793 --games final_table --out new.json
    python tools/research/preflop_solve_timing.py compare full.json new.json

Start the server for the "before" side with GTOPEN_FULL_SAMPLES=1 to learn on
every multiway sample, and with SOLVER_GPU_MEM_MB=<MB> to give a solve less
of the card than it has (a game that no longer fits is then solved in
large-game mode). `--turn` waits for the machine's shared turn on the card
(crates/solver/src/gpu_turn.rs) and holds it only while a solve runs.
`--save PREFIX` keeps every solved game as PREFIX-<game>, and
`--reference ROUNDS` a longer solve of it, both for `cargo run --release -p
solver --example preflop_compare`. Standard library only.
"""

import argparse
import contextlib
import json
import os
import sys
import tempfile
import time
import urllib.error
import urllib.request

LEVELS = [0.1, 0.05, 0.02, 0.01, 0.005]


def standard_payouts(entrants=1000, paid_share=0.15):
    """The page's approximate tournament payouts (standardPayouts in preflop_icm.js)."""
    paid = round(entrants * paid_share)
    raw = [1 / (k + 1) for k in range(paid)]
    raw = [max(x / sum(raw), 1.5 / entrants) for x in raw]
    return [round(100 * x / sum(raw), 4) for x in raw]


def payouts(left, table, stack):
    icm = {"payouts": standard_payouts()[:left], "stack_off": 0.4}
    if left > table:
        icm["field_groups"] = [{"stack": stack, "count": left - table}]
    return icm


SEATS = {
    6: ["UTG", "HJ", "CO", "BTN", "SB", "BB"],
    7: ["UTG", "LJ", "HJ", "CO", "BTN", "SB", "BB"],
    8: ["UTG", "UTG1", "LJ", "HJ", "CO", "BTN", "SB", "BB"],
    9: ["UTG", "UTG1", "UTG2", "LJ", "HJ", "CO", "BTN", "SB", "BB"],
}


def game(seats, **more):
    g = {
        "positions": SEATS[seats],
        "posts": [0.0] * (seats - 2) + [0.5, 1.0],
        "limp": False,
        "raise_mults": [3.0],
        "no_flop_no_drop": True,
        "allin_threshold": 0.300000001,
        "realization": "leafnet",
        "leaf_net": "v4",
        "call_only_seats": [],
    }
    g.update(more)
    return g


CASH = {"leaf_net_3p": "v1", "card_removal": True}

GAMES = {
    # 8 seats 150 bb deep with limps, two opens and all-ins (11.5M decisions):
    # more than a 32 GB card holds in one piece
    "eight_deep": game(
        8, stack=150.0, limp=True, open_raises=[3.0, 5.0], max_raises=3, add_allin=True,
        allin_threshold=0.85, rake_pct=10.0, rake_cap=4.0, **CASH
    ),
    # the same table without limps and with one open
    "eight_plain": game(
        8, stack=150.0, open_raises=[3.0], max_raises=3, add_allin=False,
        rake_pct=10.0, rake_cap=4.0, **CASH
    ),
    # six seats, two of them short
    "short_stacks": game(
        6, stack=100.0, stacks=[100.0, 40.0, 100.0, 100.0, 25.0, 100.0], limp=False,
        open_raises=[2.5], max_raises=3, add_allin=True, rake_pct=5.0, rake_cap=3.0, **CASH
    ),
    "final_table": game(
        8, stack=30.0, ante=0.125, open_raises=[2.0], max_raises=3, add_allin=True,
        rake_pct=0.0, rake_cap=0.0, card_removal=True, icm=payouts(8, 8, 30.0)
    ),
    # stacks of a real final table: side pots and payouts together
    "final_table_stacks": game(
        6, stack=40.0, stacks=[40.0, 11.0, 28.0, 35.0, 18.0, 24.0], ante=0.125, open_raises=[2.0],
        max_raises=3, add_allin=True, rake_pct=0.0, rake_cap=0.0, card_removal=True, icm=payouts(6, 6, 26.0)
    ),
    "bubble": game(
        8, stack=25.0, ante=0.125, open_raises=[2.0], max_raises=3, add_allin=True,
        rake_pct=0.0, rake_cap=0.0, card_removal=True, icm=payouts(152, 8, 25.0)
    ),
}

EIGHT = dict(stack=150.0, open_raises=[3.0], max_raises=3, add_allin=False, rake_pct=10.0, rake_cap=4.0, **CASH)
SMALLER = dict(stack=150.0, open_raises=[3.0], max_raises=3, add_allin=False, rake_pct=5.0, rake_cap=3.0, **CASH)

# Cash games from 0.2 to 5.8 million nodes, all of which fit a 32 GB card in
# one piece: which GPU layout is faster at which size.
LADDER = {
    "n0205k": game(8, **EIGHT),
    "n0410k": game(8, **{**EIGHT, "open_raises": [3.0, 5.0]}),
    "n0502k": game(7, **SMALLER, limp=True),
    "n0716k": game(6, **{**SMALLER, "stack": 100.0, "open_raises": [2.5, 4.0], "max_raises": 4, "add_allin": True}, limp=True),
    "n0876k": game(9, **SMALLER),
    "n1001k": game(7, **{**SMALLER, "add_allin": True}, limp=True),
    "n1751k": game(9, **{**SMALLER, "open_raises": [3.0, 5.0]}),
    "n2003k": game(7, **{**SMALLER, "open_raises": [3.0, 5.0], "add_allin": True}, limp=True),
    "n2890k": game(8, **EIGHT, limp=True),
    "n5780k": game(8, **{**EIGHT, "add_allin": True}, limp=True),
}


def call(url, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url + path, data=data, headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=1800) as r:
            return json.loads(r.read().decode())
    except urllib.error.HTTPError as err:
        sys.exit(f"{path}: {err.code} {err.read().decode()[:400]}")


@contextlib.contextmanager
def card_turn():
    """This process's turn on the first card, on the lock file of gpu_turn.rs."""
    folder = os.environ.get("ProgramData") if os.name == "nt" else None
    with open(os.path.join(folder or tempfile.gettempdir(), "gtopen-gpu-0.lock"), "ab") as f:
        if os.name == "nt":
            import msvcrt

            f.seek(0)
            while True:
                try:
                    msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except OSError:
                    time.sleep(0.2)
        else:
            import fcntl

            fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            if os.name == "nt":
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)


def go(args, name, iterations, target):
    with card_turn() if args.turn else contextlib.nullcontext():
        return follow(args, name, iterations, target)


def follow(args, name, iterations, target):
    """One press of Solve on the game the server holds, followed to its end."""
    body = {"iterations": iterations, "check_every": args.check_every, "target_gap": target}
    start = time.monotonic()
    call(args.url, "/api/preflop/solve", body)
    checks, seen, asked = [], None, False
    while True:
        st = call(args.url, "/api/preflop/status")
        elapsed = time.monotonic() - start
        if st.get("accuracy_iteration") not in (None, seen):
            seen = st["accuracy_iteration"]
            checks.append({"round": seen, "seconds": round(elapsed, 2), "gap": st["gap_total"]})
            print(f"  {name}: round {seen}, {elapsed:.1f} s, gap {st['gap_total']:.5f}", flush=True)
        if st["state"] != "running":
            break
        if args.max_seconds and elapsed > args.max_seconds and not asked:
            asked = True
            call(args.url, "/api/preflop/stop", {})
        time.sleep(0.1)
    return {
        "engine": st["gpu_note"], "gpu": st["gpu"], "reason": st["stop_reason"], "error": st["error"],
        "rounds": st["iteration"], "seconds": round(elapsed, 2), "gap": st["gap_total"],
        "gaps": st["gaps"], "evs": st["evs"], "checks": checks,
    }


def solve(args, name):
    config = {**GAMES, **LADDER}[name]
    if args.no_blockers:
        config = {k: v for k, v in config.items() if k != "card_removal"}
    built = call(args.url, "/api/preflop/spot", config)
    row = go(args, name, args.iterations, args.target)
    row["nodes"] = built.get("nodes")
    if args.save:
        call(args.url, "/api/preflop/save", {"name": f"{args.save}-{name}"})
    if args.reference:
        row["reference"] = go(args, name + ", on to the reference", args.reference, args.target / 5)
        call(args.url, "/api/preflop/save", {"name": f"{args.save}-{name}-reference"})
    return row


def run(args):
    out = {}
    for name in args.games.split(","):
        out[name] = solve(args, name)
        row = out[name]
        print(f"{name}: {row['rounds']} rounds in {row['seconds']} s, gap {row['gap']:.5f}, {row['engine']}", flush=True)
        with open(args.out, "w") as f:
            json.dump(out, f, indent=1)


def reached(row, level):
    """The first check at or under `level` that no later check went back over."""
    hit = None
    for c in row["checks"]:
        if c["gap"] > level:
            hit = None
        elif hit is None:
            hit = c
    return hit


def compare(args):
    with open(args.before) as f:
        before = json.load(f)
    with open(args.after) as f:
        after = json.load(f)
    for name in before:
        if name not in after:
            continue
        a, b = before[name], after[name]
        print(f"{name}: {a['nodes']} nodes, {a['engine']} / {b['engine']}")
        for level in LEVELS:
            x, y = reached(a, level), reached(b, level)
            if x and y:
                print(f"  gap {level}: {x['seconds']} s (round {x['round']}) / {y['seconds']} s (round {y['round']}), "
                      f"{x['seconds'] / y['seconds']:.2f} times")
            elif x or y:
                print(f"  gap {level}: {x and x['seconds']} / {y and y['seconds']}")
        ev = max(abs(p - q) for p, q in zip(a["evs"], b["evs"]))
        print(f"  end: {a['seconds']} s, gap {a['gap']:.5f} ({a['reason']}) / {b['seconds']} s, gap {b['gap']:.5f} "
              f"({b['reason']}); a seat's EV moved at most {ev:.4f} bb")


def write(args):
    os.makedirs(args.folder, exist_ok=True)
    for name, config in {**GAMES, **LADDER}.items():
        with open(os.path.join(args.folder, name + ".json"), "w") as f:
            json.dump(config, f)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="what", required=True)
    r = sub.add_parser("run")
    r.add_argument("--url", default="http://127.0.0.1:3793")
    r.add_argument("--games", default=",".join(GAMES))
    r.add_argument("--iterations", type=int, default=3000)
    r.add_argument("--target", type=float, default=0.005)
    r.add_argument("--max-seconds", type=float, default=0, help="stop a solve after this long (0: never)")
    r.add_argument("--check-every", type=int, default=50, help="rounds between accuracy checks (50, as the page asks)")
    r.add_argument("--turn", action="store_true", help="hold the machine's shared turn on the card while a solve runs")
    r.add_argument("--no-blockers", action="store_true", help="leave blockers out of every game")
    r.add_argument("--save", default="", help="save each solved game under this prefix")
    r.add_argument("--reference", type=int, default=0, metavar="ROUNDS",
                   help="then solve on for up to this many rounds to a fifth of the target, saved as PREFIX-GAME-reference")
    r.add_argument("--out", required=True)
    c = sub.add_parser("compare")
    c.add_argument("before")
    c.add_argument("after")
    w = sub.add_parser("write", help="save every game as FOLDER/NAME.json, for the solver's examples")
    w.add_argument("folder")
    args = p.parse_args()
    if args.what == "run" and args.reference and not args.save:
        p.error("--reference needs --save")
    {"run": run, "compare": compare, "write": write}[args.what](args)


if __name__ == "__main__":
    main()
