#!/usr/bin/env python3
"""Make practice flops for the three-player leaf net: flops and ranges with their equities, nothing solved.

    python tools/leafnet3/practice.py draw --jobs 2000 --out DIR [--workers 16] [--flops 1] [--name NAME]
    python tools/leafnet3/practice.py solved FOLDER --out DIR [--workers 16]
    python tools/leafnet3/practice.py lines INPUTS.jsonl --out DIR [--flops 1] [--name NAME]

draw    Examples drawn like the pool's (`solve-cli datagen draw3`, ten a job), every hand a range does not
        hold added at the token weight, and their equities (`solve-cli datagen eq3`). With --flops K each
        example is repeated on K flops of its own (the first is the drawn one): a set that shows how much
        a value moves from flop to flop for the same ranges.
solved  The solved flops under FOLDER again, with the token hands added, so hands outside their ranges
        get equities too.
lines   Examples given as lines of inputs, for instance the three-player flop leaves of a solved Preflop
        Lab game (`solve-cli datagen leaves3 GAME.bin --out DIR` writes DIR/inputs3.jsonl): the ranges a
        real preflop solution brings to the flop. --flops works as for draw. With --jitter S every flop
        gets its own copy of the example with the ranges moved at random (each weight times e^(s x a
        standard normal), s up to S per range) and the pot and stack moved a little: practice flops
        around the real ranges, for training, not for a set that is scored by its flop average.

Writes DIR/<name>-<worker>.jsonl, one line per flop, the input of `train.py label`. About two seconds of
one processor core a flop; each worker uses one core. A run that is started again carries on: lines a
worker's file already holds are not made twice.
"""

import argparse
import json
import math
import os
import random
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import pool3  # noqa: E402

RANKS, SUITS = "23456789TJQKA", "cdhs"


def default_cli():
    exe = "solve-cli.exe" if os.name == "nt" else "solve-cli"
    return os.path.join(ROOT, "target", "release", exe)


def random_flop(r):
    cards = r.sample([a + b for a in RANKS for b in SUITS], 3)
    return "".join(cards)


def jittered(rec, r, most):
    """A copy of an example with its ranges moved at random, and its pot and stack a little."""
    ranges = []
    for seat in rec["range"]:
        s = r.uniform(0.0, most)
        w = [x * math.exp(s * r.gauss(0.0, 1.0)) if x > 0 else 0.0 for x in seat]
        top = max(w)
        ranges.append([round(x / top, 3) for x in w] if top > 0 else list(seat))
    return dict(rec, range=ranges, pot_bb=round(rec["pot_bb"] * math.exp(r.uniform(-0.1, 0.1)), 2),
                stack_bb=round(rec["stack_bb"] * math.exp(r.uniform(-0.2, 0.2)), 2))


def lines_of(source, flops, seed, jitter=0.0):
    """The eq3 input lines of a stream of example lines: tokens added, and `flops` flops per example."""
    for line in source:
        if not line.strip():
            continue
        raw = json.loads(line)
        r = random.Random(f"{seed}:{raw.get('job')}:{raw.get('index')}")
        for k in range(flops):
            rec = pool3.with_tokens(jittered(raw, r, jitter) if jitter > 0 else raw)
            if k:
                rec = dict(rec, board=random_flop(r), flop=k)
            yield json.dumps(rec, separators=(",", ":")) + "\n"


def whole_lines(path):
    """How many whole lines `path` holds. A last line without its end (the run was stopped while writing
    it) is cut off, so the run that carries on writes it again."""
    if not os.path.exists(path):
        return 0
    count, end = 0, 0
    with open(path, "rb+") as f:
        while True:
            block = f.read(1 << 24)
            if not block:
                break
            count += block.count(b"\n")
            last = block.rfind(b"\n")
            if last >= 0:
                end = f.tell() - len(block) + last + 1
        f.truncate(end)
    return count


def worker(cli, env, source_cmd, source_lines, path, flops, seed, done, jitter=0.0):
    """Feed one stream of examples through eq3 into `path`, skipping the lines it already holds."""
    have = whole_lines(path)
    src = subprocess.Popen(source_cmd, stdout=subprocess.PIPE, env=env, text=True) if source_cmd else None
    source = src.stdout if src else source_lines
    with open(path, "a", encoding="utf-8") as out:
        eq = subprocess.Popen([cli, "datagen", "eq3"], stdin=subprocess.PIPE, stdout=out, env=env, text=True)
        n = 0
        for line in lines_of(source, flops, seed, jitter):
            n += 1
            if n > have:
                eq.stdin.write(line)
        eq.stdin.close()
        eq.wait()
    if src:
        src.wait()
    done.append((path, n, eq.returncode))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["draw", "solved", "lines"])
    ap.add_argument("folder", nargs="?", help="solved: the folder with three-player job files; lines: the file")
    ap.add_argument("--out", required=True)
    ap.add_argument("--cli", default=default_cli(), help="solve-cli (default: this checkout's release build)")
    ap.add_argument("--workers", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    ap.add_argument("--jobs", type=int, default=100, help="draw: jobs of ten examples, over all workers")
    ap.add_argument("--flops", type=int, default=1, help="draw, lines: flops per example")
    ap.add_argument("--name", default="", help="file name stem (default: the command's name; practice for draw)")
    ap.add_argument("--max-vram", default="27", help="draw: the card cap the examples are drawn for")
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--jitter", type=float, default=0.0,
                    help="lines: move each flop's ranges at random by up to this much (0.5 is a fair amount)")
    args = ap.parse_args()
    if not os.path.exists(args.cli):
        sys.exit(f"{args.cli} is not there: build it (cargo build --release -p solver --bin solve-cli) or give --cli")
    os.makedirs(args.out, exist_ok=True)
    env = dict(os.environ, RAYON_NUM_THREADS="1")
    env.setdefault("GTOPEN_MIX_DIR", os.path.join(args.out, ".mix"))
    name = args.name or ("practice" if args.command == "draw" else args.command)
    threads, done = [], []
    if args.command == "draw":
        os.makedirs(env["GTOPEN_MIX_DIR"], exist_ok=True)
        per = -(-args.jobs // args.workers)
        for i in range(args.workers):
            cmd = [args.cli, "datagen", "draw3", "--contributor", f"leafnet3-{name}-{i}", "--jobs", str(per),
                   "--max-vram", args.max_vram]
            path = os.path.join(args.out, f"{name}-{i}.jsonl")
            threads.append(threading.Thread(target=worker, args=(args.cli, env, cmd, None, path, args.flops,
                                                                 args.seed, done)))
    else:
        keep = ("job", "index", "board", "pot_type", "pot_bb", "stack_bb", "rake_pct", "rake_cap_bb", "range")
        if not args.folder:
            ap.error(f"{args.command} needs the " + ("folder with the job files" if args.command == "solved" else "file"))
        if args.command == "solved":
            records = pool3.read_examples(pool3.job_files(args.folder))
            if not records:
                sys.exit(f"no solved three-player flops under {args.folder}")
            flops = 1
        else:
            with open(args.folder, encoding="utf-8") as f:
                records = [json.loads(line) for line in f if line.strip()]
            flops = args.flops
        lines = [json.dumps({k: r[k] for k in keep}) for r in records]
        workers = max(1, min(args.workers, len(lines)))
        for i in range(workers):
            path = os.path.join(args.out, f"{name}-{i}.jsonl")
            threads.append(threading.Thread(target=worker, args=(args.cli, env, None, lines[i::workers], path, flops,
                                                                 args.seed, done, args.jitter)))
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    bad = [d for d in done if d[2] != 0]
    print(f"{sum(d[1] for d in done)} flops in {len(done)} files under {args.out}" + (f"; {len(bad)} workers failed" if bad else ""))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
