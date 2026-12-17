#!/usr/bin/env python3
"""Look through the solves of the dataset and pick kinds of them to train on.

Shared solves (user/<sender>/<batch>.jsonl.gz, from the app's SHARE SOLVES
switch) are kept apart from the pool: prepare.py only freezes data/. This
tool is how they get into a snapshot, and only the kinds somebody picked.

    python tools/leafnet/catalog.py fetch                 # download user/ and real/ into WORK/dataset
    python tools/leafnet/catalog.py list                  # what is there: counts by kind of solve
    python tools/leafnet/catalog.py list --select "source=my-hands players=6" --out rows.jsonl
    python tools/leafnet/catalog.py pick --select "pot_type=3bet,4bet stack=80..120" --out DIR
    python tools/leafnet/prepare.py --files-from SNAP --extra DIR/train --side --name with-shared

list prints counts (by where in the app, kind of pot, seats at the table,
stack depth, sender) and, with --out, one line per solve. pick writes the
solves a filter keeps as training job files in the form prepare.py --extra
takes, with DIR/selection.json saying which filter chose them, from which
files (hashes) and how many: a snapshot made with them names that folder in
its manifest (extra_sources), so a net can always say what it was trained on.

A filter is words of the form key=value. A value is a list (a,b), a range of
numbers (lo..hi, either end may be left out) or a pattern with * for names:

    source     postflop, report, my-hands (where in the app it was studied)
    menu       lean-v2 (solved on the pool's bet sizes) or own (the user's own solve, with its
               own bet sizes in each example's "tree"); pick takes lean-v2 unless you say
               menu=own or menu=* : values solved on other bet sizes are a different kind of
               label, so they go into a snapshot only on purpose
    pot_type   limped, srp, 3bet, 4bet
    players    seats at the table the ranges come from (2..10)
    stack      that table's stack in bb          pot, spr   the flop's pot (bb), stack to pot
    rake       fraction of the pot (0.05 = 5%)   ante       all antes in the pot, bb
    straddle   yes or no                         seats      the two seats, "BB/BTN" (first to act first)
    sender     the sender's folder, e.g. anon-* or River_Rat-*
    since, until   the day the file was made (2026-12-01)
    accuracy   exploitability of the solve, % of the pot (e.g. ..0.5)
    kind       user (the default for pick) or real (the maintainers' real-range game files)

Picked solves are training rows only, like every real-range row: their job
numbers are rewritten to ones of the training split, so the validation and
test examples of a snapshot stay the pool's. One situation on one flop is
kept once, whoever sent it. A real-range game that is held out as a check set
(`held_out` in its file), and the same game solved under another model, are
never picked, whatever the filter says; list still counts them.
"""

import argparse
import datetime
import fnmatch
import gzip
import hashlib
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "tools", "datagen"))

USER_FORMAT = "gtopen-user-solves"
REAL_FORMAT = "gtopen-real-range"
REAL_GENERATOR = 100             # prepare.REAL_GENERATOR: how train.py finds real-range rows
PICK_BASE = 600_000_000_000      # job numbers of picked solves: below shared (700e9) and real-range (900e9) numbers
PICK_SPAN = 90_000_000_000
TEXT_KEYS = ("source", "pot_type", "sender", "seats", "kind", "menu")
POOL_MENU = "lean-v2"            # datagen::MENU: the pool's one set of bet sizes
OWN_MENU = "own"                 # solver::share::MENU_OWN: a user's own solve
NUMBER_KEYS = {"players": "players", "stack": "table_stack_bb", "pot": "pot_bb", "spr": "spr",
               "rake": "rake_pct", "ante": "ante_bb", "accuracy": "exploit_pct_pot"}
STACK_BANDS = ((0, 40), (40, 80), (80, 120), (120, 200), (200, 10_001))


def work_dir():
    return os.environ.get("LEAFNET_WORK") or os.path.join(ROOT, "leafnet_work")


def split_of(job):
    """gonogo.split_of, without numpy: the split a job number falls in."""
    h = int(hashlib.sha1(str(job).encode()).hexdigest(), 16) % 10
    return "test" if h == 0 else "val" if h == 1 else "train"


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# ------------------------------------------------------------- the filter --

class BadFilter(ValueError):
    pass


def parse_select(text):
    """{key: test} for a filter text; a test is ("in", [words]), ("glob", [patterns]),
    ("range", lo, hi), ("flag", bool) or ("days", since, until)."""
    tests = {}
    for word in (text or "").split():
        key, eq, value = word.partition("=")
        if not eq or not value:
            raise BadFilter(f"{word!r}: a filter word is key=value")
        if key in tests:
            raise BadFilter(f"{key} is given twice (list values with a comma)")
        if key in ("since", "until"):
            try:
                day = datetime.date.fromisoformat(value)
            except ValueError:
                raise BadFilter(f"{word!r}: a day is written 2026-12-01")
            lo, hi = tests.get("day", ("days", None, None))[1:]
            tests["day"] = ("days", day if key == "since" else lo, day if key == "until" else hi)
        elif key == "straddle":
            if value not in ("yes", "no"):
                raise BadFilter("straddle is yes or no")
            tests[key] = ("flag", value == "yes")
        elif key in NUMBER_KEYS:
            lo, dots, hi = value.partition("..")
            try:
                if dots:
                    tests[key] = ("range", float(lo) if lo else None, float(hi) if hi else None)
                else:
                    nums = [float(v) for v in value.split(",")]
                    tests[key] = ("nums", nums)
            except ValueError:
                raise BadFilter(f"{word!r}: a number, a list of numbers or lo..hi")
        elif key in TEXT_KEYS:
            tests[key] = ("glob", [v for v in value.split(",") if v])
        else:
            raise BadFilter(f"unknown filter key {key!r} (see --help)")
    return tests


def keeps(tests, row):
    for key, test in tests.items():
        if key == "day":
            day = row.get("day")
            if day is None or (test[1] and day < test[1].isoformat()) or (test[2] and day > test[2].isoformat()):
                return False
            continue
        value = row.get(NUMBER_KEYS.get(key, key))
        if value is None:
            return False
        if test[0] == "glob":
            if not any(fnmatch.fnmatchcase(str(value), p) for p in test[1]):
                return False
        elif test[0] == "flag":
            if bool(value) != test[1]:
                return False
        elif test[0] == "nums":
            if not any(abs(float(value) - n) < 1e-9 for n in test[1]):
                return False
        elif (test[1] is not None and value < test[1]) or (test[2] is not None and value > test[2]):
            return False
    return True


# ---------------------------------------------------------------- reading --

def solve_files(folder, kinds):
    """[(kind, path)] of the shared and real-range files under a download of the dataset."""
    out = []
    for kind in kinds:
        top = os.path.join(folder, kind)
        for dirpath, _, files in os.walk(top):
            for name in sorted(files):
                if name.endswith(".jsonl.gz") or name.endswith(".jsonl"):
                    out.append((kind, os.path.join(dirpath, name)))
    return sorted(out)


def read_rows(kind, path):
    """(header, [(row, record)]) of one file: `row` is the catalog line of a solve."""
    opener = gzip.open if path.endswith(".gz") else open
    header, out = {}, []
    with opener(path, "rt", encoding="utf-8") as f:
        for line in f:
            if not line.strip():
                continue
            rec = json.loads(line)
            if rec.get("type") == "header":
                header = rec
                continue
            if rec.get("type") != "example":
                continue
            out.append((row_of(kind, path, header, rec), rec))
    return header, out


def day_of_batch(batch):
    """The day a file of shared solves was made, from its name (b<unix seconds>-xxxx)."""
    try:
        secs = int(str(batch)[1:].split("-")[0])
        return datetime.datetime.fromtimestamp(secs, datetime.timezone.utc).date().isoformat()
    except (ValueError, OverflowError, OSError):
        return None


def row_of(kind, path, header, rec):
    table = rec.get("table") or {}
    seats = rec.get("seats") or []
    pot, stack = float(rec["pot_bb"]), float(rec["stack_bb"])
    return {
        "kind": kind,
        "sender": header.get("contributor"),
        "file": os.path.basename(path),
        "day": day_of_batch(header.get("batch")) if kind == "user" else None,
        "job": int(rec["job"]), "index": int(rec["index"]), "board": rec["board"],
        "source": rec.get("source") or header.get("source"),
        # version 2 names the menu on each example, version 1 once in the header; real-range game
        # files are solved on the pool's menu
        "menu": rec.get("menu") or header.get("menu") or POOL_MENU,
        "pot_type": rec["pot_type"], "pot_bb": pot, "stack_bb": stack, "spr": round(stack / pot, 3),
        "rake_pct": float(rec["rake_pct"]), "rake_cap_bb": float(rec.get("rake_cap_bb", 0.0)),
        "seats": "/".join(seats) if seats else None,
        "players": table.get("players"), "table_stack_bb": table.get("stack_bb"),
        "ante_bb": table.get("ante_bb"), "straddle": table.get("straddle"),
        "iterations": rec.get("iterations"), "exploit_pct_pot": rec.get("exploit_pct_pot"),
    }


def read_header(path):
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt", encoding="utf-8") as f:
        for line in f:
            if line.strip():
                rec = json.loads(line)
                return rec if rec.get("type") == "header" else {}
    return {}


def game_key(config):
    """The same as realrange.game_key: a game whatever it was solved under (this file does without numpy)."""
    return json.dumps({k: v for k, v in (config or {}).items() if k not in ("realization", "leaf_net")}, sort_keys=True)


def held_out_files(folder):
    """The real-range files that must never be trained on: the games marked as held out, and any file of the
    same game solved under another model (realrange.py pack refuses those two as well)."""
    heads = {path: read_header(path) for _, path in solve_files(folder, ["real"])}
    held = {game_key(h["config"]) for h in heads.values() if h.get("held_out") and h.get("config")}
    return {path for path, h in heads.items()
            if h.get("held_out") or (h.get("config") and game_key(h["config"]) in held)}


def selected(folder, tests, kinds, skip=()):
    """Every kept solve once: [(row, record)], and the files they came from. `skip`: files left out whole."""
    seen, out, files = set(), [], []
    for kind, path in solve_files(folder, kinds):
        if path in skip:
            continue
        _, rows = read_rows(kind, path)
        kept = 0
        for row, rec in rows:
            number = (row["job"], row["index"])
            if number in seen or not keeps(tests, row):
                continue
            seen.add(number)
            out.append((row, rec))
            kept += 1
        if kept:
            files.append({"file": os.path.relpath(path, folder).replace(os.sep, "/"), "kept": kept})
    return out, files


# ----------------------------------------------------------------- counts --

def band(stack):
    if stack is None:
        return "?"
    for lo, hi in STACK_BANDS:
        if lo <= stack < hi:
            return f"{lo}-{hi} bb" if hi < 10_000 else f"{lo}+ bb"
    return "?"


def counts(rows):
    by = {"kind": {}, "menu": {}, "source": {}, "pot_type": {}, "players": {}, "stack": {}, "sender": {}}
    for r in rows:
        for key, value in (("kind", r["kind"]), ("menu", r["menu"]), ("source", r["source"]),
                           ("pot_type", r["pot_type"]),
                           ("players", r["players"]), ("stack", band(r["table_stack_bb"])), ("sender", r["sender"])):
            name = "?" if value is None else str(value)
            by[key][name] = by[key].get(name, 0) + 1
    return {k: dict(sorted(v.items(), key=lambda kv: (-kv[1], kv[0]))) for k, v in by.items()}


def print_counts(by, total, top=12):
    titles = {"kind": "Kind", "menu": "Bet sizes", "source": "Where in the app", "pot_type": "Kind of pot",
              "players": "Seats at the table",
              "stack": "Stack at the table", "sender": "Sender"}
    print(f"{total:,} solves")
    for key, title in titles.items():
        if not by[key] or (key == "kind" and len(by[key]) == 1):
            continue
        print(f"\n{title}")
        items = list(by[key].items())
        for name, n in items[:top]:
            print(f"  {name:<28} {n:>8,}  {100 * n / max(total, 1):5.1f}%")
        if len(items) > top:
            print(f"  ... and {len(items) - top} more")


# --------------------------------------------------------------- commands --

def dataset_dir(args):
    return args.data or os.path.join(args.work, "dataset")


def kinds_of(tests, default):
    test = tests.pop("kind", None)
    if test is None:
        return default
    kinds = [k for k in ("user", "real") if any(fnmatch.fnmatchcase(k, p) for p in test[1])]
    if not kinds:
        raise BadFilter("kind is user or real")
    return kinds


def cmd_fetch(args):
    from huggingface_hub import snapshot_download
    from validate import load_config
    dest = dataset_dir(args)
    repo = args.repo or load_config()["hf_repo"]
    snapshot_download(repo, repo_type="dataset", local_dir=dest,
                      allow_patterns=["user/*/*.jsonl.gz", "real/*/*/*.jsonl.gz"])
    print(f"{repo}: user/ and real/ are in {dest}")


def cmd_list(args):
    tests = parse_select(args.select)
    kinds = kinds_of(tests, ["user", "real"])
    rows, _ = selected(dataset_dir(args), tests, kinds)
    print_counts(counts([r for r, _ in rows]), len(rows))
    if args.out:
        with open(args.out, "w", encoding="utf-8", newline="\n") as f:
            for r, _ in rows:
                f.write(json.dumps(r, separators=(",", ":")) + "\n")
        print(f"\none line per solve: {args.out}")


def train_number(old, taken):
    """The training-split number a situation's picked file gets. It follows
    from the situation's own number, so one situation has one number in every
    pick and two picks added to one snapshot never give two situations the
    same number."""
    j = PICK_BASE + old % PICK_SPAN
    while split_of(j) != "train" or j in taken:
        j = PICK_BASE + (j + 1 - PICK_BASE) % PICK_SPAN
    taken.add(j)
    return j


def cmd_pick(args):
    tests = parse_select(args.select)
    kinds = kinds_of(tests, ["user"])
    # solves on other bet sizes than the pool's are picked on purpose only
    left_out = "menu" not in tests
    if left_out:
        tests["menu"] = ("glob", [POOL_MENU])
    folder = dataset_dir(args)
    if os.path.exists(args.out) and os.listdir(args.out):
        sys.exit(f"{args.out} exists and is not empty: a pick is written once (snapshots point at its files)")
    held = held_out_files(folder) if "real" in kinds else set()
    rows, files = selected(folder, tests, kinds, held)
    own = 0
    if left_out:
        own = len(selected(folder, dict(tests, menu=("glob", [OWN_MENU])), kinds, held)[0])
    note = (f"{own:,} more are solves with the users' own bet sizes: add menu=own to pick those, "
            f"or menu=* for both") if own else ""
    if held:
        note += ("\n" if note else "") + (f"{len(held):,} real-range files were left out: games held out as a check set, "
                                          "or the same game under another model")
    if not rows:
        sys.exit("the filter keeps no solve: nothing was written" + (f" ({note})" if note else ""))
    # one job file per situation (its solves on every flop), numbered into the training split;
    # sorted, so the same pick of the same files is the same bytes
    groups = {}
    for row, rec in rows:
        groups.setdefault(row["job"], []).append((row, rec))
    taken = set()
    for old in sorted(groups):
        job = train_number(old, taken)
        part = sorted(groups[old], key=lambda rr: rr[0]["index"])
        first = part[0][0]
        header = {"type": "header", "format": REAL_FORMAT, "generator_version": REAL_GENERATOR, "job": job,
                  "source": "shared" if first["kind"] == "user" else "real", "shared_job": old, "examples": len(part)}
        path = os.path.join(args.out, "train", f"job-{job}.jsonl.gz")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
            for rec in [header] + [dict(rec, job=job) for _, rec in part]:
                gz.write((json.dumps(rec, separators=(",", ":")) + "\n").encode())
    for f in files:
        f["sha256"] = sha256(os.path.join(folder, f["file"]))
    selection = {"created": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
                 "select": args.select or "", "kinds": kinds, "dataset": os.path.abspath(folder),
                 "examples": len(rows), "situations": len(groups), "generator_version": REAL_GENERATOR,
                 "held_out_left_out": sorted(os.path.relpath(p, folder).replace(os.sep, "/") for p in held),
                 "counts": counts([r for r, _ in rows]), "files": files}
    with open(os.path.join(args.out, "selection.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(selection, f, indent=1)
    print_counts(selection["counts"], len(rows))
    if note:
        print(f"\n{note}")
    print(f"\n{len(rows):,} solves of {len(groups):,} situations -> {os.path.join(args.out, 'train')}\n"
          f"freeze them with:  python tools/leafnet/prepare.py --files-from SNAPSHOT --extra "
          f"{os.path.join(args.out, 'train')} --side --name NAME")
    return selection


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--work", default=work_dir())
    ap.add_argument("--data", help="a download of the dataset (the folder holding user/ and real/); default WORK/dataset")
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch", help="download user/ and real/ of the dataset")
    f.add_argument("--repo")
    f.set_defaults(run=cmd_fetch)
    l = sub.add_parser("list", help="count the solves a filter keeps")
    l.add_argument("--select", default="")
    l.add_argument("--out", help="also write one line per solve to this file")
    l.set_defaults(run=cmd_list)
    p = sub.add_parser("pick", help="write the solves a filter keeps as training job files")
    p.add_argument("--select", default="")
    p.add_argument("--out", required=True)
    p.set_defaults(run=cmd_pick)
    args = ap.parse_args(argv)
    try:
        return args.run(args)
    except BadFilter as err:
        sys.exit(f"filter: {err}")


if __name__ == "__main__":
    main()
