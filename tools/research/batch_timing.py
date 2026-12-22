#!/usr/bin/env python3
"""Time reports and a My Hands check on a running GTOpen server, keep every
answer, and compare two such runs (two builds, one after the other).

    python tools/research/batch_timing.py run --url http://127.0.0.1:3793 --dir <server's folder> --out before.json
    python tools/research/batch_timing.py compare before.json after.json

`run` does four things: a report, a report with WHY, a report against a
player model, and a My Hands check of made-up hands. `--dir` is the folder
the server was started in: a report's line files are read there. `compare`
gives the times and says whether all answers are the same to the last digit
(everything a report or a check keeps, but for its times). `--parts` picks
parts, `--small` narrows the spots for a machine without a graphics card.
Standard library only.
"""

import argparse
import hashlib
import json
import sys
import time
from pathlib import Path

from report_trust_timing import MODEL, RANGE_IP, RANGE_OOP, call

FLOPS = (
    "Ks7h2d AsQd4c 9h8h6d 7c7dAh Td9d4s 5s4s3s QcJc2h 8s5d2c KhKd5s Jh7h3h Ac8d3s "
    "6s6d2h QhTs9d Ad5d2c Kc9s4h Th8c7c"
).split()
TIMES = ("seconds", "lines_seconds", "why_seconds", "wall_seconds")


def street(bet):
    return {"bet": bet, "raise": "60", "donk": ""}


def spot(args, board, bets, pot=5.5, stack=97.5):
    small = args.small
    return {
        "board": board,
        "range_oop": "QQ,JJ,99,77,AhKh,AsKs,KQs,87s" if small else RANGE_OOP,
        "range_ip": "AA,TT,AQs,KJs,JTs,T9s,98s,22" if small else RANGE_IP,
        "starting_pot": pot,
        "effective_stack": min(stack, 1.5 * pot) if small else stack,
        "allin_threshold": 67,
        "max_raises": 1 if small else 3,
        "oop": [street(b) for b in bets],
        "ip": [street(b) for b in bets],
    }


def wait(args, path, what):
    t0 = time.time()
    while True:
        time.sleep(0.1)
        st = call(args.url, path)
        if not st.get("running"):
            if st.get("error"):
                sys.exit(f"{what} failed: {st['error']}")
            wall = time.time() - t0
            print(f"[{wall:6.1f} s] {what} done", flush=True)
            return wall


def no_times(x):
    return {k: v for k, v in x.items() if k not in TIMES}


def report(args, name, flops, **more):
    body = {
        "name": name,
        "spot": spot(args, flops[0], ["75" if args.small else "33 75", "75", "75"]),
        "boards": flops,
        "target": args.target,
        "max_iterations": 600,
        **more,
    }
    call(args.url, "/api/reports/run", body)
    wall = wait(args, "/api/reports/status", name)
    rows = call(args.url, "/api/reports/get", {"name": name})["flops"]
    lines = {}
    folder = Path(args.dir) / "saves" / "reports" / f"{name}.lines"
    for f in sorted(folder.glob("*.json")):
        lines[f.stem] = hashlib.sha256(f.read_bytes()).hexdigest()
    if len(lines) != len(flops):
        sys.exit(f"{len(lines)} line files in {folder}, {len(flops)} flops: is --dir right?")
    call(args.url, "/api/reports/delete", {"name": name})
    return {
        "wall": wall,
        "each": [[r["board"], r["engine"], r["iterations"], r["seconds"]] for r in rows],
        "answers": {r["board"]: [no_times(r), lines[r["board"]]] for r in rows},
    }


def hand(args, i):
    """Hand `i`: pots, sizes, seats and lines differ from hand to hand."""
    board = FLOPS[i % len(FLOPS)]
    pot, stack = [(5.5, 97.5), (20.0, 90.0), (7.5, 60.0), (45.0, 77.0)][i % 4]
    size = ["33", "50", "75"][i % 3]
    bet = round(pot * int(size) / 100, 2)
    free = [c for c in ("2h", "Jd", "8c", "4h", "Qs", "3d") if c not in board]
    act = lambda who, what, to=0.0: {"kind": "action", "who": who, "action": what, "to": to}
    card = lambda c: {"kind": "card", "card": c}
    steps = [
        [act(0, "check"), act(1, "bet", bet), act(0, "call"), card(free[0])]
        + [act(0, "check"), act(1, "check"), card(free[1]), act(0, "check"), act(1, "check")],
        [act(0, "check"), act(1, "check"), card(free[2]), act(0, "bet", round(pot * 0.75, 2))]
        + [act(1, "call"), card(free[3]), act(0, "check"), act(1, "check")],
        [act(0, "bet", bet), act(1, "call"), card(free[1]), act(0, "check"), act(1, "check")],
    ][i % 3]
    held = [c for c in ("QhQd", "JsJc", "9c9d") if c[:2] not in board and c[2:] not in board]
    return {
        "id": str(i),
        "hero": i % 2,
        "combo": held[0] if i % 2 == 0 and args.small else ("AcKc" if "Ac" not in board else "AhKh"),
        "steps": steps,
        "spot": spot(args, board, [size, "75", "75"], pot, stack),
    }


def hands(args, name):
    jobs = [hand(args, i) for i in range(args.hands)]
    call(args.url, "/api/hands/save", {"name": name, "doc": {}, "fresh": True})
    call(
        args.url,
        "/api/hands/run",
        {"name": name, "jobs": jobs, "order": "quickest", "gpu_only": args.gpu_only},
    )
    wall = wait(args, "/api/hands/status", name)
    out = call(args.url, "/api/hands/get", {"name": name})["results"]
    call(args.url, "/api/hands/delete", {"name": name})
    return {
        "wall": wall,
        "each": [
            [k, r.get("engine", r.get("error")), r.get("iterations", 0), r.get("seconds", 0.0)]
            for k, r in sorted(out.items(), key=lambda x: int(x[0]))
        ],
        "aside": sum(1 for r in out.values() if r.get("aside_rounds")),
        "answers": {k: no_times(r) for k, r in out.items()},
    }


def run(args):
    parts = args.parts.split(",")
    tag = f"batch-{int(time.time())}"
    out = {}
    villain = {"player": 1, "name": "Folder", "stats": MODEL}
    half = FLOPS[: max(2, args.flops // 2)]
    if "report" in parts:
        out["report"] = report(args, f"{tag}-plain", FLOPS[: args.flops])
    if "why" in parts:
        out["why"] = report(args, f"{tag}-why", half, why=True)
    if "model" in parts:
        out["model"] = report(args, f"{tag}-model", half, villain=villain)
    if "hands" in parts:
        out["hands"] = hands(args, f"{tag}-hands")
    Path(args.out).write_text(json.dumps(out))
    for part, r in out.items():
        n = len(r["each"])
        print(f"{part}: {n} flops, {r['wall']:.2f} s, {r['wall'] / n:.2f} s a flop")
        for name, engine, rounds, seconds in r["each"]:
            print(f"  {name}: {engine} {rounds} rounds {seconds:.2f} s")
        if "aside" in r:
            print(f"  {r['aside']} hands were solved on for an unsolved action")


def compare(args):
    a, b = (json.loads(Path(p).read_text()) for p in (args.before, args.after))
    different = 0
    for part in a:
        if part not in b:
            continue
        x, y = a[part], b[part]
        off = [k for k in x["answers"] if x["answers"][k] != y["answers"].get(k)]
        off += [k for k in y["answers"] if k not in x["answers"]]
        different += len(off)
        print(
            f"{part}: {x['wall']:.2f} s -> {y['wall']:.2f} s ({x['wall'] / y['wall']:.2f}x), "
            + (f"DIFFERENT answers on {', '.join(off)}" if off else "every answer the same")
        )
    sys.exit(1 if different else 0)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--url", default="http://127.0.0.1:3793")
    r.add_argument("--dir", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--parts", default="report,why,model,hands")
    r.add_argument("--flops", type=int, default=8)
    r.add_argument("--hands", type=int, default=24)
    r.add_argument("--target", type=float, default=0.35)
    r.add_argument("--gpu-only", action="store_true")
    r.add_argument("--small", action="store_true")
    r.set_defaults(fn=run)
    c = sub.add_parser("compare")
    c.add_argument("before")
    c.add_argument("after")
    c.set_defaults(fn=compare)
    args = ap.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
