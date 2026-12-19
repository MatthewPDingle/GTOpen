#!/usr/bin/env python3
"""Time flop reports and a trust sweep on a running GTOpen server, and
compare two such runs (two builds, one after the other on the same port).

    python tools/research/report_trust_timing.py run --url http://127.0.0.1:3793 --out before.json
    python tools/research/report_trust_timing.py compare before.json after.json

`run` does four things on a wide single-raised pot 100 bb deep:
  1. an ordinary report over the flops (`--boards`),
  2. the same report against a player model (full trust),
  3. the same against the model at "trust the read" 50%,
  4. on the first flop: solve it, lock the model, then a trust sweep
     (`--levels`), reading the rounds and seconds of each level.
Parts can be left out with `--skip report,model,trust,sweep`. Standard
library only.
"""

import argparse
import json
import sys
import time
import urllib.error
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
# A player who folds too much and never raises.
MODEL = {
    "cbet": [60.0, 55.0, 50.0],
    "fold_to_bet": [70.0, 70.0, 75.0],
    "raise_bet": 0.0,
    "donk": 30.0,
    "bet_size": "min",
}


def call(url, path, body=None, method=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        url + path, data=data, headers={"Content-Type": "application/json"}, method=method
    )
    try:
        with urllib.request.urlopen(req, timeout=600) as r:
            return json.loads(r.read().decode())
    except urllib.error.HTTPError as err:
        sys.exit(f"{path}: {err.code} {err.read().decode()[:400]}")


def spot_of(args, board):
    return {
        "board": board,
        "range_oop": RANGE_OOP,
        "range_ip": RANGE_IP,
        "starting_pot": args.pot,
        "effective_stack": args.stack,
        "allin_threshold": 67,
        "max_raises": 3,
        "oop": STREETS,
        "ip": STREETS,
    }


def report(args, boards, name, villain):
    body = {
        "name": name,
        "spot": spot_of(args, boards[0]),
        "boards": boards,
        "target": args.target,
        "max_iterations": args.max_iterations,
    }
    if villain is not None:
        body["villain"] = villain
    t0 = time.time()
    call(args.url, "/api/reports/run", body)
    last = ""
    while True:
        time.sleep(0.25)
        st = call(args.url, "/api/reports/status")
        line = f"{st.get('done')}/{st.get('total')} {st.get('board')}"
        if line != last:
            print(f"[{time.time() - t0:6.1f} s] {name}: {line}", flush=True)
            last = line
        if not st.get("running"):
            if st.get("error"):
                sys.exit("the report failed: " + st["error"])
            break
    wall = time.time() - t0
    rep = call(args.url, "/api/reports/get", {"name": name})
    call(args.url, "/api/reports/delete", {"name": name})
    rows = [
        {
            "board": f["board"],
            "iterations": f["iterations"],
            "seconds": f["seconds"],
            "lines_seconds": f.get("lines_seconds", 0.0),
            "exploit_pct": f["exploit_pct"],
            "engine": f.get("engine"),
            "trust": (f.get("villain_lock") or {}).get("trust"),
            "oop_ev": (f.get("players") or [{}])[0].get("ev"),
        }
        for f in rep.get("flops", [])
    ]
    return {"wall_seconds": wall, "rows": rows}


def wait_solve(args, what):
    t0 = time.time()
    while True:
        time.sleep(0.25)
        st = call(args.url, "/api/status")
        if st.get("state") != "running":
            if st.get("error"):
                sys.exit(f"{what} failed: {st['error']}")
            print(
                f"[{time.time() - t0:6.1f} s] {what}: {st.get('state')}, round "
                f"{st.get('iteration')}, {st.get('exploit_pct'):.3f}%, gpu {st.get('gpu')}",
                flush=True,
            )
            return st, time.time() - t0


def sweep(args, board, levels):
    call(args.url, "/api/spot", spot_of(args, board))
    solve = {
        "max_iterations": args.max_iterations,
        "target_exploit_pct": args.target,
        "check_every": args.check_every,
    }
    call(args.url, "/api/solve", solve)
    st, base_wall = wait_solve(args, "first solve")
    base = {"iterations": st["iteration"], "seconds": base_wall, "gpu": st.get("gpu")}
    call(args.url, "/api/profile_locks", {"player": 1, "stats": MODEL, "name": "Folder"})
    call(args.url, "/api/solve", dict(solve, sweep=levels))
    st, wall = wait_solve(args, "trust sweep")
    points = [
        {
            "trust": p.get("trust"),
            "iterations": p["iterations"],
            "seconds": p["seconds"],
            "exploitability": p.get("exploitability"),
            "ev_vs_read": p.get("ev_hero_vs_read", p.get("ev_vs_read")),
            "all": p,
        }
        for p in (st.get("trust_sweep") or {}).get("points", [])
    ]
    return {"board": board, "first_solve": base, "wall_seconds": wall, "points": points}


def run(args):
    boards = [b.strip() for b in args.boards.split(",") if b.strip()]
    skip = {s.strip() for s in args.skip.split(",") if s.strip()}
    out = {"url": args.url, "target": args.target, "boards": boards}
    villain = {"player": 1, "name": "Folder", "stats": MODEL}
    tag = str(int(time.time()))
    if "report" not in skip:
        out["report"] = report(args, boards, f"timing-{tag}-plain", None)
    if "model" not in skip:
        out["model"] = report(args, boards, f"timing-{tag}-model", villain)
    if "trust" not in skip:
        out["trust"] = report(args, boards, f"timing-{tag}-trust", dict(villain, trust=0.5))
    if "sweep" not in skip:
        levels = [float(x) for x in args.levels.split(",")]
        out["sweep"] = sweep(args, boards[0], levels)
    with open(args.out, "w") as f:
        json.dump(out, f)
    show(out)


def show(out):
    for part in ("report", "model", "trust"):
        r = out.get(part)
        if not r:
            continue
        n = sum(x["iterations"] for x in r["rows"])
        s = sum(x["seconds"] for x in r["rows"])
        print(
            f"{part}: {len(r['rows'])} flops, {n} rounds, {s:.1f} s in boards, "
            f"{r['wall_seconds']:.1f} s on the clock"
        )
        for x in r["rows"]:
            print(
                f"  {x['board']}: {x['iterations']:>5} rounds {x['seconds']:>7.2f} s "
                f"{x['exploit_pct']:.3f}% {x['engine']}"
            )
    sw = out.get("sweep")
    if sw:
        print(
            f"sweep on {sw['board']}: first solve {sw['first_solve']['iterations']} rounds "
            f"{sw['first_solve']['seconds']:.1f} s; sweep {sw['wall_seconds']:.1f} s on the clock"
        )
        for p in sw["points"]:
            print(f"  trust {p['trust']}: {p['iterations']:>5} rounds {p['seconds']:>7.2f} s")


def compare(args):
    a, b = (json.load(open(p)) for p in (args.before, args.after))
    for part in ("report", "model", "trust"):
        x, y = a.get(part), b.get(part)
        if not x or not y:
            continue
        xs = sum(r["seconds"] for r in x["rows"])
        ys = sum(r["seconds"] for r in y["rows"])
        xn = sum(r["iterations"] for r in x["rows"])
        yn = sum(r["iterations"] for r in y["rows"])
        print(
            f"{part}: {x['wall_seconds']:.1f} s -> {y['wall_seconds']:.1f} s on the clock "
            f"({x['wall_seconds'] / max(y['wall_seconds'], 1e-9):.2f}x), boards {xs:.1f} -> {ys:.1f} s, "
            f"rounds {xn} -> {yn}"
        )
        for r, q in zip(x["rows"], y["rows"]):
            ev = ""
            if r.get("oop_ev") is not None and q.get("oop_ev") is not None:
                ev = f"  OOP EV {r['oop_ev']:.4f} -> {q['oop_ev']:.4f}"
            print(
                f"  {r['board']}: {r['seconds']:>7.2f} -> {q['seconds']:>7.2f} s, "
                f"{r['iterations']:>5} -> {q['iterations']:>5} rounds, "
                f"{r['exploit_pct']:.3f}% -> {q['exploit_pct']:.3f}%{ev}"
            )
    x, y = a.get("sweep"), b.get("sweep")
    if x and y:
        xn = sum(p["iterations"] for p in x["points"])
        yn = sum(p["iterations"] for p in y["points"])
        print(
            f"sweep: {x['wall_seconds']:.1f} s -> {y['wall_seconds']:.1f} s on the clock "
            f"({x['wall_seconds'] / max(y['wall_seconds'], 1e-9):.2f}x), rounds {xn} -> {yn}"
        )
        for p, q in zip(x["points"], y["points"]):
            print(
                f"  trust {p['trust']}: {p['iterations']:>5} -> {q['iterations']:>5} rounds, "
                f"{p['seconds']:>7.2f} -> {q['seconds']:>7.2f} s, "
                f"exploitability {p.get('exploitability')} -> {q.get('exploitability')}"
            )


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--url", default="http://127.0.0.1:3793")
    r.add_argument("--out", required=True)
    r.add_argument("--boards", default=BOARDS)
    r.add_argument("--pot", type=float, default=5.5)
    r.add_argument("--stack", type=float, default=97.5)
    r.add_argument("--target", type=float, default=0.3)
    r.add_argument("--max-iterations", type=int, default=600)
    r.add_argument("--check-every", type=int, default=10)
    r.add_argument("--levels", default="1,0.75,0.5,0.25,0")
    r.add_argument("--skip", default="")
    r.set_defaults(fn=run)
    c = sub.add_parser("compare")
    c.add_argument("before")
    c.add_argument("after")
    c.set_defaults(fn=compare)
    args = ap.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
