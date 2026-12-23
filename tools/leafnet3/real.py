#!/usr/bin/env python3
"""Teach the three-player leaf net the ranges real preflop solves reach, and test it on games left out.

    python tools/leafnet3/real.py PLAN.json --out RUN [--cli PATH] [--workers N] [--parallel K] [--step STEP]

The pool's ranges are random, and a net that saw only those prices the narrow ranges of real 3-bet and
4-bet pots badly. This runs the whole way round for a list of solved Preflop Lab games: their three-player
flop leaves (`solve-cli datagen leaves3`), practice flops around those ranges (`practice.py lines
--jitter`), the teacher's values for them (`train.py label`), one leaf net per run of the plan
(`train.py student --train ... --tag ...`), and one table of every net on every test set. A run that
leaves a kind of game out of its training sets shows what the net does on a game it never saw.

RUN is a working folder that already holds the teacher, the flop-luck model and the pool-like practice
labels (`train.py teacher`, `label`, `luck`). PLAN.json:

    {"leaves": 250, "flops": 4, "jitter": 0.35, "test_leaves": 60, "test_flops": 16,
     "train": {"live": ["a.gtop", "b.gtop"], "online": ["c.gtop"]},
     "test":  {"tlive": "d.gtop", "tonline": "e.gtop"},
     "runs":  [{"tag": "-nolive", "train": ["labels", "online"], "members": 1},
               {"tag": "-all", "train": ["labels", "live", "online"], "solved": "DATA"}],
     "score": {"nets": ["leaf_net_3p-40750.bin"], "sets": ["val", "real"]}}

train   Named sets of solved games. From each game the `leaves` three-player flop leaves that carry the
        most chips (split evenly over the pot types) get `flops` practice flops each, every flop with
        its own copy of the ranges moved at random by up to `jitter`.
test    One game per name: its `test_leaves` biggest leaves on `test_flops` flops each, ranges as solved.
        A net is scored against the teacher's value averaged over those flops.
runs    One leaf net each (RUN/leaf_net_3p<tag>.bin), trained on the labelled sets named (`labels` is
        the pool-like set). `members` and `solved` are passed on to `train.py student`.
score   Other net files to put in the table (paths, or names in RUN), and labelled sets RUN already
        holds to score on beside the plan's test sets.

A set's name has letters, digits and `_` only. Everything is kept under RUN/real, and a step that was
done is not done again, so a run that was stopped carries on where it was. Games `leaves3` refuses (a
player model, a lock, tournament prizes) are left out and named in the table's notes.
"""

import argparse
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)

STEPS = ("export", "flops", "label", "train", "summary")
DEFAULTS = {"leaves": 250, "flops": 4, "jitter": 0.35, "test_leaves": 60, "test_flops": 16}


def read_plan(path):
    """The plan with its defaults filled in, or a SystemExit that says what is wrong with it."""
    with open(path, encoding="utf-8") as f:
        plan = json.load(f)
    plan = dict(DEFAULTS, **plan)
    plan.setdefault("train", {})
    plan.setdefault("test", {})
    plan.setdefault("runs", [])
    plan.setdefault("score", {})
    names = list(plan["train"]) + list(plan["test"])
    for name in names:
        if not re.fullmatch(r"[A-Za-z0-9_]+", name):
            sys.exit(f"set name {name!r}: letters, digits and _ only")
    twice = sorted({n for n in names if names.count(n) > 1} | ({"labels"} & set(names)))
    if twice:
        sys.exit(f"set name {twice[0]!r} is used twice (`labels` is the pool-like set)")
    tags = [r.get("tag", "") for r in plan["runs"]]
    if len(set(tags)) != len(tags) or not all(re.fullmatch(r"-[A-Za-z0-9_]+", t) for t in tags):
        sys.exit("every run needs its own tag, a `-` and then letters, digits or _ (\"-all\")")
    for run in plan["runs"]:
        unknown = [n for n in run.get("train", []) if n != "labels" and n not in plan["train"]]
        if unknown or not run.get("train"):
            sys.exit(f"run {run['tag']}: " + (f"no training set named {unknown[0]!r}" if unknown else "no training sets"))
    return plan


def games_of(plan):
    """Every game of the plan as (stem, set name, path, is a test game): the stem names its files."""
    out = []
    for name, paths in plan["train"].items():
        out += [(f"{name}_{k:03d}", name, p, False) for k, p in enumerate(paths)]
    out += [(name, name, p, True) for name, p in plan["test"].items()]
    return out


def seed_of(stem):
    """A game's own seed for its flops and jitter: leaf job numbers repeat from game to game."""
    return zlib.crc32(stem.encode()) & 0x7FFFFFFF


def run_logged(cmd, log, cwd=None, env=None):
    """Run a command with its output in a file; the return code."""
    os.makedirs(os.path.dirname(log), exist_ok=True)
    with open(log, "w", encoding="utf-8") as out:
        return subprocess.run(cmd, stdout=out, stderr=subprocess.STDOUT, cwd=cwd, env=env).returncode


def last_line(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = [line.strip() for line in f if line.strip()]
        return lines[-1] if lines else ""
    except OSError:
        return ""


def export_one(args, plan, game):
    stem, _, path, test = game
    folder = os.path.join(args.real, "leaves", stem)
    if os.path.exists(os.path.join(folder, "leaves3.json")):
        return stem, True, "kept"
    leaves = plan["test_leaves"] if test else plan["leaves"]
    cmd = [args.cli, "datagen", "leaves3", os.path.abspath(path), "--out", folder, "--leaves", str(leaves),
           "--boards", "1"]
    log = os.path.join(args.real, "logs", f"export-{stem}.log")
    code = run_logged(cmd, log, cwd=ROOT)  # leaves3 reads cache/preflop_eq169_exact.bin from the checkout
    ok = code == 0 and os.path.exists(os.path.join(folder, "leaves3.json"))
    return stem, ok, "exported" if ok else (last_line(log) or f"leaves3 ended with {code}")


def step_export(args, plan):
    games = games_of(plan)
    with concurrent.futures.ThreadPoolExecutor(max(1, args.parallel)) as pool:
        for stem, ok, note in pool.map(lambda g: export_one(args, plan, g), games):
            print(f"  {stem}: {note}", flush=True)
            if not ok:
                args.left[stem] = note


def exported(args, plan):
    """The plan's games that have their leaves, each with what leaves3 said about it."""
    out = []
    for game in games_of(plan):
        path = os.path.join(args.real, "leaves", game[0], "leaves3.json")
        if not os.path.exists(path):
            continue
        with open(path, encoding="utf-8") as f:
            info = json.load(f)
        if info.get("exported", 0) > 0:
            out.append((game, info))
        else:
            args.left[game[0]] = "no three-player flop leaves"
    return out


def step_flops(args, plan):
    folder = os.path.join(args.real, "flops")
    os.makedirs(folder, exist_ok=True)
    for (stem, _, _, test), _ in exported(args, plan):
        done = os.path.join(folder, f"{stem}.done")
        if os.path.exists(done):
            continue
        cmd = [sys.executable, os.path.join(HERE, "practice.py"), "lines",
               os.path.join(args.real, "leaves", stem, "inputs3.jsonl"), "--out", folder, "--name", stem,
               "--flops", str(plan["test_flops"] if test else plan["flops"]), "--cli", args.cli,
               "--workers", str(args.workers), "--seed", str(seed_of(stem))]
        if not test and plan["jitter"] > 0:
            cmd += ["--jitter", str(plan["jitter"])]
        log = os.path.join(args.real, "logs", f"flops-{stem}.log")
        if run_logged(cmd, log) != 0:
            sys.exit(f"practice flops for {stem} failed: see {log}")
        with open(done, "w") as f:
            f.write(str(args.workers))
        print(f"  {stem}: {last_line(log)}", flush=True)


def flop_files(args, stem):
    folder = os.path.join(args.real, "flops")
    return sorted(os.path.join(folder, f) for f in os.listdir(folder)
                  if re.fullmatch(re.escape(stem) + r"-\d+\.jsonl", f) and os.path.getsize(os.path.join(folder, f)))


def step_label(args, plan):
    for (stem, name, _, _), _ in exported(args, plan):
        if not os.path.exists(os.path.join(args.real, "flops", f"{stem}.done")):
            continue
        todo = []
        for path in flop_files(args, stem):
            npz = os.path.join(args.out, f"{name}-{os.path.basename(path).split('.')[0]}.npz")
            if not os.path.exists(npz) or os.path.getmtime(npz) < os.path.getmtime(path):
                todo.append(path)
        if not todo:
            continue
        cmd = [sys.executable, os.path.join(HERE, "train.py"), "label", "--out", args.out, "--name", name,
               "--workers", str(args.workers)] + todo
        log = os.path.join(args.real, "logs", f"label-{stem}.log")
        if run_logged(cmd, log) != 0:
            sys.exit(f"labelling {stem} failed: see {log}")
        print(f"  {stem}: {last_line(log)}", flush=True)


def labelled(args, name):
    return any(f.startswith(name + "-") and f.endswith(".npz") for f in os.listdir(args.out))


def score_sets(args, plan):
    """The labelled sets every net is scored on: the plan's test games, then the sets RUN already had."""
    names = list(plan["test"]) + [n for n in plan["score"].get("sets", []) if n not in plan["test"]]
    return [n for n in names if labelled(args, n)]


def train_one(args, plan, run, threads):
    tag = run["tag"]
    if os.path.exists(os.path.join(args.out, f"score{tag}.json")) and \
            os.path.exists(os.path.join(args.out, f"leaf_net_3p{tag}.bin")):
        return tag, True, "kept"
    sets = [n for n in run["train"] if labelled(args, n)]
    missing = [n for n in run["train"] if n not in sets]
    if missing:
        return tag, False, f"no labelled flops for {', '.join(missing)}"
    cmd = [sys.executable, os.path.join(HERE, "train.py"), "student", "--out", args.out, "--train", ",".join(sets),
           "--val", ",".join(score_sets(args, plan)), "--tag=" + tag, "--members", str(run.get("members", 3))]
    if run.get("solved"):
        cmd += ["--solved", run["solved"]]
    env = dict(os.environ)
    for key in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
        env[key] = str(threads)
    log = os.path.join(args.real, "logs", f"train{tag}.log")
    code = run_logged(cmd, log, env=env)
    return tag, code == 0, "trained" if code == 0 else f"failed: see {log}"


def step_train(args, plan):
    runs = plan["runs"]
    if not runs:
        return
    side = max(1, min(args.parallel, len(runs)))
    threads = max(1, (os.cpu_count() or 2) // side)
    with concurrent.futures.ThreadPoolExecutor(side) as pool:
        for tag, ok, note in pool.map(lambda r: train_one(args, plan, r, threads), runs):
            print(f"  leaf_net_3p{tag}.bin: {note}", flush=True)
            if not ok:
                args.left[f"run {tag}"] = note


def step_summary(args, plan):
    """Every net of the plan on every test set, as one table (RUN/real/summary.txt and .json)."""
    import leafnet_io
    import train

    sets = score_sets(args, plan)
    nets = [(os.path.basename(p), p if os.path.isabs(p) else os.path.join(args.out, p))
            for p in plan["score"].get("nets", [])]
    nets += [(f"leaf_net_3p{r['tag']}.bin", os.path.join(args.out, f"leaf_net_3p{r['tag']}.bin")) for r in plan["runs"]]
    rows, report = [], {"sets": {}, "nets": {}, "left_out": args.left, "games": {}}
    for (stem, name, path, test), info in exported(args, plan):
        report["games"][stem] = {
            "set": name, "test": test, "game": path, "seats": len(info.get("positions", [])),
            "stack": info.get("stack"), "rake_pct": info.get("rake_pct"), "rake_cap": info.get("rake_cap"),
            "rounds": info.get("iteration"), "three_player_flop_share": info.get("three_player_flop_share"),
            "leaves_in_game": info.get("leaves_in_game"), "exported": info.get("exported"),
            "chip_share_covered": info.get("chip_share_covered")}
    data = {name: train.load_labels(args.out, name) for name in sets}
    for name, val in data.items():
        rep = train.flop_average_scores(val, [])
        report["sets"][name] = {"examples": rep["examples"], "flops": rep["flops"], "check-down": rep["check-down"]}
        rows.append(("check-down (no net)", name, rep["check-down"]))
    for label, path in nets:
        if not os.path.exists(path):
            args.left[label] = "no such net file"
            continue
        header, members = leafnet_io.read_members(path)
        report["nets"][label] = {"practice_flops": header.get("practice_flops"), "members": len(members), "scores": {}}
        for name, val in data.items():
            rep = train.flop_average_scores(val, [("leaf net", lambda x_: train.forward(members, x_))])
            report["nets"][label]["scores"][name] = rep["leaf net"]
            rows.append((label, name, rep["leaf net"]))
    lines = ["Distance to the teacher's flop-averaged value, as a share of the pot (in range / outside / range value;",
             "then in range by pot type). A set a run trained on is not a test of that run.", ""]
    kinds = [k for k in train.POT_TYPES]
    lines.append(f"{'net':28}{'set':>10}{'in range':>10}{'outside':>9}{'range':>8}" + "".join(f"{k:>8}" for k in kinds))
    num = lambda v: f"{100 * v:.2f}" if v is not None else "-"
    for label, name, rep in rows:
        lines.append(f"{label:28}{name:>10}{num(rep['in range']):>10}{num(rep['outside']):>9}"
                     f"{num(rep['range value']):>8}" + "".join(f"{num(rep.get(k)):>8}" for k in kinds))
    lines.append("")
    for run in plan["runs"]:
        lines.append(f"leaf_net_3p{run['tag']}.bin trained on: {', '.join(run['train'])}")
    for name in sets:
        s = report["sets"][name]
        lines.append(f"set {name}: {s['examples']} examples, {s['flops']} flops")
    for what, why in sorted(args.left.items()):
        lines.append(f"left out: {what}: {why}")
    text = "\n".join(lines) + "\n"
    with open(os.path.join(args.real, "summary.txt"), "w", encoding="utf-8") as f:
        f.write(text)
    with open(os.path.join(args.real, "summary.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, indent=1)
    print("\n" + text, flush=True)


def main():
    import practice

    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("plan", help="the plan (JSON)")
    ap.add_argument("--out", required=True, help="the working folder with the teacher, luck model and labels")
    ap.add_argument("--cli", default=practice.default_cli(), help="solve-cli (default: this checkout's release build)")
    ap.add_argument("--workers", type=int, default=max(1, (os.cpu_count() or 2) - 2),
                    help="cores for the practice flops and the labels")
    ap.add_argument("--parallel", type=int, default=4, help="games exported, and nets trained, side by side")
    ap.add_argument("--step", choices=STEPS + ("all",), default="all", help="one step only (default: all, in order)")
    args = ap.parse_args()
    plan = read_plan(args.plan)
    if not os.path.exists(args.cli):
        sys.exit(f"{args.cli} is not there: build it (cargo build --release -p solver --bin solve-cli) or give --cli")
    if not os.path.exists(os.path.join(args.out, "teacher.npz")):
        sys.exit(f"{args.out} has no teacher.npz: run train.py teacher, label and luck first")
    args.out = os.path.abspath(args.out)
    args.cli = os.path.abspath(args.cli)
    args.real = os.path.join(args.out, "real")
    os.makedirs(os.path.join(args.real, "logs"), exist_ok=True)
    args.left = {}
    steps = {"export": step_export, "flops": step_flops, "label": step_label, "train": step_train,
             "summary": step_summary}
    for name in STEPS if args.step == "all" else (args.step,):
        print(f"[{name}]", flush=True)
        steps[name](args, plan)


if __name__ == "__main__":
    main()
