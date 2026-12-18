#!/usr/bin/env python3
"""Time a size comparison (the Best size report, "Find best size") on a
running GTOpen server, one flop after another, and print what each solve
took: rounds, seconds, what it started from.

    python tools/research/size_sweep_timing.py run --url http://127.0.0.1:3793 --out warm.json
    python tools/research/size_sweep_timing.py compare cold.json warm.json

To compare warm starts with solves from nothing, start the server once with
SOLVER_WARM=0 (every solve from nothing) and once without it, run this
against each, then `compare` the two files. The spot is a wide single-raised
pot 100 bb deep with the standard report menu; standard library only.
"""

import argparse
import json
import sys
import time
import urllib.request

RANGE_OOP = (
    "55-22,A8s-A2s,K9s-K6s,Q9s-Q6s,J9s-J7s,T8s-T7s,97s,98s,86s,87s,75s,76s,"
    "64s,65s,53s,54s,43s,AJo-A8o,KTo-K9o,QTo,QJo,JTo,T9o,98o"
)
RANGE_IP = "22+,A2s+,K6s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo"
STREETS = [
    {"bet": "33 75", "raise": "60", "donk": ""},
    {"bet": "75", "raise": "60", "donk": ""},
    {"bet": "75", "raise": "60", "donk": ""},
]
BOARDS = "Ks7h2d,AsQd4c,9h8h6d,7c7dAh,Td9d4s,5s4s3s,QcJc2h,8s5d2c"


def call(url, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        url + path, data=data, headers={"Content-Type": "application/json"}
    )
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(r.read().decode())


def run(args):
    boards = [b.strip() for b in args.boards.split(",") if b.strip()]
    spot = {
        "board": boards[0],
        "range_oop": RANGE_OOP,
        "range_ip": RANGE_IP,
        "starting_pot": args.pot,
        "effective_stack": args.stack,
        "allin_threshold": 67,
        "max_raises": 3,
        "oop": STREETS,
        "ip": STREETS,
    }
    name = args.name
    body = {
        "name": name,
        "spot": spot,
        "boards": boards,
        "sweep": {
            "player": args.player,
            "sizes": [float(s) for s in args.sizes.split(",")],
            "target": args.target,
            "refine": args.refine,
            "max_iterations": 2000,
            "keep_variants": False,
        },
    }
    t0 = time.time()
    call(args.url, "/api/reports/run", body)
    last = ""
    while True:
        time.sleep(1.0)
        st = call(args.url, "/api/reports/status")
        line = f"{st.get('done')}/{st.get('total')} {st.get('board')} {st.get('step')}"
        if line != last:
            print(f"[{time.time() - t0:6.0f} s] {line}", flush=True)
            last = line
        if not st.get("running"):
            if st.get("error"):
                sys.exit("the report failed: " + st["error"])
            break
    wall = time.time() - t0
    rep = call(args.url, "/api/reports/get", {"name": name})
    out = {"wall_seconds": wall, "request": body, "report": rep}
    with open(args.out, "w") as f:
        json.dump(out, f)
    show(out)
    call(args.url, "/api/reports/delete", {"name": name})


def rows(out):
    for flop in out["report"].get("flops", []):
        yield flop["board"], flop["points"], flop["verdict"]


def show(out):
    total_s, total_n, solves = 0.0, 0, 0
    for board, points, verdict in rows(out):
        print(f"{board}: best {verdict['best']}%, tie band {verdict['band']}")
        for p in points:
            start = p.get("warm_from")
            print(
                f"  {p['size']:>6}%{' *' if p.get('refined') else '  '} "
                f"{p['iterations']:>5} rounds {p['seconds']:>7.2f} s  "
                f"{p['exploit_pct']:.3f}%  EV {p['ev_pct']:.3f}%  "
                f"{'from ' + str(start) + '%' if start is not None else 'from nothing'}  "
                f"{p.get('engine')}"
            )
            total_s += p["seconds"]
            total_n += p["iterations"]
            solves += 1
    print(
        f"TOTAL: {solves} solves, {total_n} rounds, {total_s:.1f} s in solves, "
        f"{out['wall_seconds']:.1f} s on the clock"
    )


def compare(args):
    a, b = (json.load(open(p)) for p in (args.cold, args.warm))
    pa = {(board, p["size"]): (p, v) for board, pts, v in rows(a) for p in pts}
    pb = {(board, p["size"]): (p, v) for board, pts, v in rows(b) for p in pts}
    tot = [0.0, 0.0, 0, 0]
    worst_ev = float("-inf")
    slower = []
    for key in sorted(pa.keys() & pb.keys()):
        (x, _), (y, _) = pa[key], pb[key]
        if y.get("warm_from") is None:
            continue
        tot[0] += x["seconds"]
        tot[1] += y["seconds"]
        tot[2] += x["iterations"]
        tot[3] += y["iterations"]
        gap = abs(x["ev_pct"] - y["ev_pct"])
        worst_ev = max(worst_ev, gap - x["exploit_pct"] - y["exploit_pct"])
        if y["seconds"] > x["seconds"]:
            slower.append((key, x["seconds"], y["seconds"]))
        print(
            f"{key[0]} {key[1]:>6}%: {x['iterations']:>5} -> {y['iterations']:>5} rounds, "
            f"{x['seconds']:>7.2f} -> {y['seconds']:>7.2f} s, EV {x['ev_pct']:.3f} / {y['ev_pct']:.3f}"
        )
    only = sorted((pa.keys() ^ pb.keys()))
    print(f"solves in one file only (the fine search took another path): {len(only)}")
    print(
        f"WARM-STARTED SOLVES: {tot[2]} -> {tot[3]} rounds ({tot[2] / max(tot[3], 1):.2f}x), "
        f"{tot[0]:.1f} -> {tot[1]:.1f} s ({tot[0] / max(tot[1], 1e-9):.2f}x)"
    )
    print(f"WHOLE RUN on the clock: {a['wall_seconds']:.1f} -> {b['wall_seconds']:.1f} s")
    print(f"solves that took longer warm: {len(slower)} {slower}")
    print(
        "EV gap beyond the two solves' own accuracy, worst: "
        f"{worst_ev:.4f} (0 or less: every pair agrees)"
    )
    for board, _, v in rows(a):
        w = next((v2 for b2, _, v2 in rows(b) if b2 == board), None)
        print(f"{board}: best {v['best']} / {w and w['best']}, band {v['band']} / {w and w['band']}")


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--url", default="http://127.0.0.1:3793")
    r.add_argument("--out", required=True)
    r.add_argument("--name", default="size sweep timing")
    r.add_argument("--boards", default=BOARDS)
    r.add_argument("--player", type=int, default=1)
    r.add_argument("--sizes", default="25,33,50,75,125")
    r.add_argument("--target", type=float, default=0.15)
    r.add_argument("--refine", type=int, default=3)
    r.add_argument("--pot", type=float, default=60.0)
    r.add_argument("--stack", type=float, default=970.0)
    r.set_defaults(fn=run)
    c = sub.add_parser("compare")
    c.add_argument("cold")
    c.add_argument("warm")
    c.set_defaults(fn=compare)
    args = ap.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
