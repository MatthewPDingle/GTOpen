"""Three-player pool flops as arrays: the inputs, target and weights of the three-player leaf net.

A pooled three-player job (three/<login>/job-<n>.jsonl.gz in the dataset, job3-<n>.jsonl on the machine
that solved it) holds one solved flop per line: three ranges in flop action order (seat 0 acts first, seat
2 last), the pot, the stack behind, the rake, and per class and seat the solved value and the showdown
equity against the other two ranges on that flop (crates/solver/src/datagen3.rs).

Preflop Lab prices a three-player flop as a check-down: equity times the pot less the rake on it. The net
learns what that leaves out. Its target is, per class and seat,

    solved value - equity on the same flop x (1 - rake on the starting pot / pot)

as a fraction of the pot. Taking the equity of the same flop out of the target removes the luck of the
flop (a hand that hit is worth more on that flop under either pricing), so what is left is how much better
or worse the hand does by being played than by being checked down.

Two kinds of flops:
  solved    a pooled job's examples: ranges, flop, and per class the solved value and the equity
  practice  lines of `solve-cli datagen eq3`: ranges, flop and equities, nothing solved. Every hand a range
            does not hold is in it at the token weight TOKEN, so it has an equity too; a weight at or
            below TOKEN_MAX means "not in the range".

The leaf net's inputs (N_INPUTS = 517): range seat 0 169 (largest weight 1), range seat 1 169, range seat 2
169, then the ten leaf inputs of the heads-up net (leafnet_io.meta_features: ln pot, ln stack,
ln(stack / pot), 10 x rake fraction, rake cap / pot, raked 0/1, pot type one-hot).
Its output (N_OUTPUTS = 507): the target above, seat 0 169 classes, then seat 1, then seat 2.
"""

import gzip
import hashlib
import json
import os
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "datagen"))
import leafnet_io  # noqa: E402

NC = 169
NP = 3
N_INPUTS = NP * NC + 10
N_OUTPUTS = NP * NC
FORMAT3 = "gtopen-flop-values-3p"
# The weight `solve-cli datagen eq3` practice flops give a hand its range does not hold, and the largest
# weight that still counts as "not in the range". Pooled ranges have three decimals, so 0.001 is the least
# weight a held hand has.
TOKEN = 1e-4
TOKEN_MAX = 1.5e-4
FEATURES = ("range seat 0 169 (largest weight 1), range seat 1 169, range seat 2 169 (flop action order), "
            "ln pot_bb, ln stack_bb, ln(stack/pot), 10 x rake fraction, rake cap bb / pot, raked (0/1), "
            "pot type one-hot (limped, srp, 3bet, 4bet)")
OUTPUT = ("solved value minus check-down value (showdown equity x (1 - rake on the starting pot / pot)), "
          "seat 0 169 classes, seat 1 169, seat 2 169, fraction of pot")


def job_files(folder):
    """Every three-player job file under `folder`: job3-<n>.jsonl as the generator writes them, or
    job-<n>.jsonl(.gz) inside a three/ folder as the dataset stores them."""
    out = []
    for dirpath, _, files in os.walk(folder):
        in_three = "three" in os.path.normpath(dirpath).split(os.sep)
        for name in files:
            if not (name.endswith(".jsonl") or name.endswith(".jsonl.gz")):
                continue
            if name.startswith("job3-") or (in_three and name.startswith("job-")):
                out.append(os.path.join(dirpath, name))
    return sorted(out)


def read_examples(paths):
    """Every solved example of the files, as records. A job that is in two files counts once."""
    records, seen = [], set()
    for p in paths:
        opener = gzip.open if p.endswith(".gz") else open
        with opener(p, "rt", encoding="utf-8") as f:
            lines = f.readlines()
        if not lines:
            continue
        header = json.loads(lines[0])
        if header.get("type") != "header" or header.get("format") != FORMAT3:
            continue
        for line in lines[1:]:
            rec = json.loads(line)
            if rec.get("type") != "example":
                continue
            key = (int(rec["job"]), int(rec["index"]))
            if key in seen:
                continue
            seen.add(key)
            rec["contributor"] = header.get("contributor", "")
            records.append(rec)
    return records


def rake_share(pot_bb, rake_frac, rake_cap_bb):
    """The rake on a pot that grows no further, as a fraction of it (a cap of 0 means no cap)."""
    rake = rake_frac * pot_bb
    if rake_cap_bb > 0:
        rake = min(rake, rake_cap_bb)
    return rake / pot_bb


def scaled_ranges(rng):
    """Ranges [..., 3, 169] scaled so each seat's largest weight is 1 (an empty range stays empty)."""
    rng = np.asarray(rng, np.float32)
    top = rng.max(axis=-1, keepdims=True)
    return rng / np.where(top > 0, top, 1.0)


def inputs(rng, pot_bb, stack_bb, rake_frac, rake_cap_bb, pot_type):
    """The net's inputs (N_INPUTS) for one leaf: `rng` is [3][169] on any scale, seats in flop action order."""
    meta = leafnet_io.meta_features(float(pot_bb), float(stack_bb), float(rake_frac), float(rake_cap_bb), pot_type)
    return np.concatenate([scaled_ranges(rng).reshape(-1), np.asarray(meta, np.float32)]).astype(np.float32)


def with_tokens(record):
    """A copy of a record's inputs with every hand its ranges do not hold at the weight TOKEN: a line for
    `solve-cli datagen eq3`."""
    out = {k: v for k, v in record.items() if k not in ("reach", "eq", "value", "type")}
    out["range"] = [[w if w > 0 else TOKEN for w in seat] for seat in record["range"]]
    return out


def read_practice(paths):
    """Every practice flop of the files (lines of `solve-cli datagen eq3`); lines with an error are left out."""
    records = []
    for p in paths:
        opener = gzip.open if p.endswith(".gz") else open
        with opener(p, "rt", encoding="utf-8") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = json.loads(line)
                if "eq" in rec and "error" not in rec:
                    records.append(rec)
    return records


def arrays(records):
    """Solved or practice flops as arrays, all float32 unless noted:
      x       [n, 517]      the leaf net's inputs (token weights count as 0)
      eq      [n, 3, 169]   showdown equity on the flop (nan where the class has none)
      held    [n, 3, 169]   1 where the range holds the class and the flop leaves it a combo
      mass    [n, 3, 169]   combo mass of a held class on its flop (0 for a hand outside the range)
      weight  [n, 3, 169]   a held class's share of its seat's combo mass x 169
      y       [n, 3, 169]   target (0 where there is none)
      mask    [n, 3, 169]   1 where y is a solved target (all 0 for practice flops)
      meta    [n, 10]       the ten leaf inputs
      job     [n] int64, pot_type [n] str
    """
    n = len(records)
    rng = np.asarray([r["range"] for r in records], np.float32).reshape(n, NP, NC)
    rng = np.where(rng > TOKEN_MAX, rng, 0.0).astype(np.float32)
    reach = np.asarray([r["reach"] for r in records], np.float32).reshape(n, NP, NC)
    eq = np.asarray([r["eq"] for r in records], np.float64).reshape(n, NP, NC)  # None -> nan
    held = ((rng > 0) & (reach > 0) & np.isfinite(eq)).astype(np.float32)
    mass = reach * held
    weight = (mass / np.maximum(mass.sum(axis=2, keepdims=True), 1e-12) * NC).astype(np.float32)
    keep = np.asarray([1.0 - rake_share(float(r["pot_bb"]), float(r["rake_pct"]), float(r["rake_cap_bb"]))
                       for r in records])
    if n and all("value" in r for r in records):
        value = np.asarray([r["value"] for r in records], np.float64).reshape(n, NP, NC)
        mask = (np.isfinite(value) & (held > 0)).astype(np.float32)
        y = np.where(mask > 0, value - eq * keep[:, None, None], 0.0).astype(np.float32)
    else:
        mask, y = np.zeros((n, NP, NC), np.float32), np.zeros((n, NP, NC), np.float32)
    meta = np.asarray([leafnet_io.meta_features(float(r["pot_bb"]), float(r["stack_bb"]), float(r["rake_pct"]),
                                                float(r["rake_cap_bb"]), r["pot_type"]) for r in records],
                      np.float32).reshape(n, 10)
    x = np.concatenate([scaled_ranges(rng).reshape(n, -1), meta], axis=1).astype(np.float32)
    return {
        "x": x, "eq": eq.astype(np.float32), "held": held, "mass": mass, "weight": weight, "y": y, "mask": mask,
        "meta": meta, "job": np.asarray([int(r.get("job", 0)) for r in records], np.int64),
        "pot_type": np.asarray([r["pot_type"] for r in records]),
    }


def fold_of(job, folds):
    """The fold of a job: by a hash of its number, so every example of a job is in the same fold and a job
    keeps its fold as the pool grows."""
    return int(hashlib.sha1(str(int(job)).encode()).hexdigest(), 16) % folds


def range_values(v, mass):
    """Each seat's range value [n, 3]: the combo-mass average of per-class values v [n, 3, 169]."""
    return (mass * v).sum(axis=2) / np.maximum(mass.sum(axis=2), 1e-12)
