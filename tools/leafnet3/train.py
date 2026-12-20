#!/usr/bin/env python3
"""Train and score the three-player leaf net.

    python tools/leafnet3/train.py teacher --solved FOLDER --out DIR
    python tools/leafnet3/train.py label   --out DIR PRACTICE.jsonl ...
    python tools/leafnet3/train.py student --out DIR [--solved FOLDER]

Three steps, each reading what the one before left in DIR. Needs numpy only; everything runs on the CPU.

teacher  Fits the flop-aware teacher (teacher.py) on the solved three-player flops under FOLDER: job3-<n>.jsonl
         as the generator writes them (datagen_out/<name>/) or the dataset's three/<login>/job-<n>.jsonl.gz.
         A fifth of the jobs (by a hash of the job number) is held out as the test flops and never trained
         on, unless --all is given (for the net that ships).
label    The teacher's value for every hand of every practice flop: lines of `solve-cli datagen eq3`, which
         adds the equities to flops and ranges without solving them (pool3.py says how to make the lines).
student  Fits the leaf net, which has no flop, on the labelled practice flops, and writes
         DIR/leaf_net_3p.bin. With --solved it is scored on the test flops.

How it scores. Preflop Lab has no board at a flop leaf, so the leaf net predicts the value averaged over
flops and is scored against single solved flops, as is the check-down pricing it corrects. The flop-to-flop
spread adds the same noise to both scores, so the gap between them is the signal. Two errors, both as a
share of the pot: per hand (classes weighted by their combo mass) and per range (each seat's range value).
The teacher's own score is printed beside them: it sees the flop, so it shows how much of the error is
flop-to-flop spread that no leaf net can remove.
"""

import argparse
import datetime
import json
import os
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "datagen"))
import leafnet_io  # noqa: E402
import pool3  # noqa: E402
import teacher as teacher_mod  # noqa: E402
from pool3 import NC, NP  # noqa: E402

POT_TYPES = leafnet_io.POT_TYPES
TEST_FOLDS = 5  # the test flops are the jobs of fold 0 of this many


def log(msg):
    print(f"[{datetime.datetime.now().strftime('%H:%M:%S')}] {msg}", flush=True)


# ------------------------------------------------------------------- net ----

class MLP:
    """Plain numpy MLP (Linear/ReLU) with Adam, the same as tools/datagen/gonogo.py."""

    def __init__(self, sizes, seed=0):
        r = np.random.default_rng(seed)
        self.W = [(r.standard_normal((a, b)) * np.sqrt(2.0 / a)).astype(np.float32) for a, b in zip(sizes, sizes[1:])]
        self.b = [np.zeros(b, np.float32) for b in sizes[1:]]
        self.W[-1] *= 0.1
        self.m = [np.zeros_like(p) for p in self.W + self.b]
        self.v = [np.zeros_like(p) for p in self.W + self.b]
        self.t = 0

    def forward(self, x):
        hs = [x]
        for i, (W, b) in enumerate(zip(self.W, self.b)):
            x = x @ W + b
            if i < len(self.W) - 1:
                x = np.maximum(x, 0)
            hs.append(x)
        return hs

    def step(self, x, target, w, lr, wd):
        hs = self.forward(x)
        g = 2 * w * (hs[-1] - target) / max(float(w.sum()), 1e-9)
        grads_W, grads_b = [], []
        for i in range(len(self.W) - 1, -1, -1):
            grads_W.append(hs[i].T @ g + wd * self.W[i])
            grads_b.append(g.sum(axis=0))
            if i:
                g = (g @ self.W[i].T) * (hs[i] > 0)
        self.t += 1
        b1, b2 = 0.9, 0.999
        for j, (p, gr) in enumerate(zip(self.W + self.b, grads_W[::-1] + grads_b[::-1])):
            self.m[j] = b1 * self.m[j] + (1 - b1) * gr
            self.v[j] = b2 * self.v[j] + (1 - b2) * gr * gr
            p -= (lr * (self.m[j] / (1 - b1 ** self.t)) / (np.sqrt(self.v[j] / (1 - b2 ** self.t)) + 1e-8)).astype(np.float32)

    def predict(self, x, batch=8192):
        return np.concatenate([self.forward(x[i:i + batch])[-1] for i in range(0, len(x), batch)])


def weighted_mse(pred, y, w):
    return float((w * (pred - y) ** 2).sum() / max(float(w.sum()), 1e-12))


def train_one(x, y, w, fit, stop, sizes, cfg, seed):
    """One net: fitted on rows `fit`, stopped early on rows `stop` (index arrays), the learning rate cut
    when the stop rows stall. Returns (weights, biases, mu, sd, epochs used)."""
    mu, sd = x[fit].mean(axis=0), x[fit].std(axis=0)
    sd = np.where(sd < 1e-3, 1.0, sd).astype(np.float32)  # inputs constant in training stay unscaled
    mu = mu.astype(np.float32)
    net = MLP([x.shape[1]] + list(sizes) + [y.shape[1]], seed=seed)
    r = np.random.default_rng(seed)
    xs, ys, ws = (x[stop] - mu) / sd, y[stop], w[stop]
    best, state, stale, lr, used = float("inf"), None, 0, cfg["lr"], 0
    for epoch in range(1, cfg["epochs"] + 1):
        order = fit[r.permutation(len(fit))]
        for i in range(0, len(order), cfg["batch"]):
            idx = np.sort(order[i:i + cfg["batch"]])
            net.step((x[idx] - mu) / sd, y[idx], w[idx], lr, cfg["weight_decay"])
        err = weighted_mse(net.predict(xs), ys, ws)
        if err < best * (1 - 1e-4):
            best, stale, used = err, 0, epoch
            state = ([W.copy() for W in net.W], [b.copy() for b in net.b])
        else:
            stale += 1
            if stale % max(cfg["patience"] // 2, 1) == 0:
                lr *= 0.3
            if stale >= cfg["patience"]:
                break
        if cfg.get("verbose"):
            log(f"  epoch {epoch:3}  stop-row error {err:.6f}  best {best:.6f}")
    return state[0], state[1], mu, sd, used


def train_members(x, y, w, groups, sizes, cfg, seed=0):
    """An ensemble on all rows: member i stops early on the rows whose group (a job number per row) falls
    in part i of ten, and is fitted on the rest."""
    part = np.array([pool3.fold_of(g, 7919) % 10 for g in np.unique(groups)])
    part = part[np.searchsorted(np.unique(groups), groups)]
    members = []
    for i in range(cfg["members"]):
        stop, fit = np.flatnonzero(part == i % 10), np.flatnonzero(part != i % 10)
        if len(stop) == 0 or len(fit) == 0:
            stop = fit = np.arange(len(x))
        members.append(train_one(x, y, w, fit, stop, sizes, cfg, seed * 1000 + i))
        log(f"  net {i + 1} of {cfg['members']}: {members[-1][4]} epochs")
    return members


def save_members(path, members, extra):
    arrays = {"extra": json.dumps(extra), "count": len(members)}
    for i, (weights, biases, mu, sd, _) in enumerate(members):
        arrays[f"m{i}_mu"], arrays[f"m{i}_sd"], arrays[f"m{i}_layers"] = mu, sd, len(weights)
        for j, (W, b) in enumerate(zip(weights, biases)):
            arrays[f"m{i}_W{j}"], arrays[f"m{i}_b{j}"] = W, b
    np.savez(path, **arrays)


def load_members(path):
    z = np.load(path)
    members = []
    for i in range(int(z["count"])):
        layers = int(z[f"m{i}_layers"])
        members.append(([z[f"m{i}_W{j}"] for j in range(layers)], [z[f"m{i}_b{j}"] for j in range(layers)],
                        z[f"m{i}_mu"], z[f"m{i}_sd"]))
    return members, json.loads(str(z["extra"]))


def forward(members, x, batch=8192):
    """The mean of the members' outputs for raw inputs x."""
    out = []
    for i in range(0, len(x), batch):
        xb = x[i:i + batch]
        acc = 0.0
        for weights, biases, mu, sd in (m[:4] for m in members):
            h = (xb - mu) / sd
            for j, (W, b) in enumerate(zip(weights, biases)):
                h = h @ W + b
                if j < len(weights) - 1:
                    h = np.maximum(h, 0)
            acc = acc + h
        out.append(acc / len(members))
    return np.concatenate(out) if out else np.zeros((0, len(members[0][1][-1])), np.float32)


# --------------------------------------------------------------- teacher ----

def teacher_values(members, d, batch=512):
    """The teacher's value for every class of every seat of the flops in d: [n, 3, 169] (0 where the
    class has no equity on its flop)."""
    n = len(d["x"])
    out = np.zeros((n, NP, NC), np.float32)
    for i in range(0, n, batch):
        s = slice(i, i + batch)
        f = teacher_mod.features(d["eq"][s], d["mass"][s], d["meta"][s])
        out[s] = forward(members, f.reshape(-1, teacher_mod.N_FEATURES)).reshape(f.shape[:3])
    return np.where(np.isfinite(d["eq"]), out, 0.0).astype(np.float32)


def is_test(jobs):
    return np.array([pool3.fold_of(j, TEST_FOLDS) == 0 for j in jobs])


def load_solved(folder):
    files = pool3.job_files(folder)
    if not files:
        sys.exit(f"no three-player job files under {folder}")
    records = pool3.read_examples(files)
    if not records:
        sys.exit(f"no solved three-player flops in the {len(files)} job files under {folder}")
    return pool3.arrays(records)


def cmd_teacher(args):
    d = load_solved(args.solved)
    test = is_test(d["job"]) & (not args.all)
    rows = np.flatnonzero(~test)
    log(f"{len(d['x'])} solved flops, {int(test.sum())} of them held out as test flops")
    f = teacher_mod.features(d["eq"][rows], d["mass"][rows], d["meta"][rows])
    pick = d["mask"][rows] > 0
    x, y, w = f[pick], d["y"][rows][pick][:, None], d["weight"][rows][pick][:, None]
    groups = np.broadcast_to(d["job"][rows][:, None, None], pick.shape)[pick]
    log(f"teacher: {len(x)} hands")
    cfg = {"lr": args.lr, "weight_decay": args.weight_decay, "batch": args.batch, "epochs": args.epochs,
           "patience": args.patience, "members": args.members}
    members = train_members(x, y, w, groups, [args.hidden] * args.layers, cfg, seed=args.seed)
    save_members(os.path.join(args.out, "teacher.npz"), members,
                 {"flops": int(len(rows)), "held_out": bool(test.any()), "config": cfg,
                  "sizes": [args.hidden] * args.layers})
    if test.any():
        t = np.flatnonzero(test)
        sub = {k: v[t] for k, v in d.items()}
        print_scores(sub, [("check-down", np.zeros_like(sub["y"])), ("teacher", teacher_values(members, sub))])


# ----------------------------------------------------------------- label ----

def cmd_label(args):
    members, _ = load_members(os.path.join(args.out, "teacher.npz"))
    records = pool3.read_practice(args.files)
    if not records:
        sys.exit("no practice flops in the files given")
    d = pool3.arrays(records)
    t = teacher_values(members, d)
    np.savez(os.path.join(args.out, args.name + ".npz"), x=d["x"], t=t.astype(np.float16),
             has=np.isfinite(d["eq"]), held=d["held"] > 0, job=d["job"])
    log(f"{len(records)} practice flops labelled -> {os.path.join(args.out, args.name + '.npz')}")


# --------------------------------------------------------------- student ----

def cmd_student(args):
    parts = [np.load(os.path.join(args.out, f)) for f in sorted(os.listdir(args.out))
             if f.startswith("labels") and f.endswith(".npz")]
    if not parts:
        sys.exit(f"no labels*.npz in {args.out}: run the label step first")
    x = np.concatenate([p["x"] for p in parts])
    t = np.concatenate([p["t"] for p in parts]).astype(np.float32).reshape(len(x), -1)
    w = np.concatenate([p["has"] for p in parts]).astype(np.float32).reshape(len(x), -1)
    job = np.concatenate([p["job"] for p in parts])
    if args.flops and args.flops < len(x):
        x, t, w, job = x[:args.flops], t[:args.flops], w[:args.flops], job[:args.flops]
    log(f"leaf net: {len(x)} practice flops")
    cfg = {"lr": args.lr, "weight_decay": args.weight_decay, "batch": args.batch, "epochs": args.epochs,
           "patience": args.patience, "members": args.members}
    members = train_members(x, t, w, job, [args.hidden] * args.layers, cfg, seed=args.seed)
    path = os.path.join(args.out, "leaf_net_3p.bin")
    _, t_extra = load_members(os.path.join(args.out, "teacher.npz"))
    write_net(path, members, {"practice_flops": int(len(x)), "solved_flops": t_extra.get("flops"), "config": cfg,
                              "trained": datetime.date.today().isoformat()})
    log(f"wrote {path}")
    if args.solved:
        d = load_solved(args.solved)
        t_members, extra = load_members(os.path.join(args.out, "teacher.npz"))
        keep = np.flatnonzero(is_test(d["job"])) if extra.get("held_out") else np.arange(len(d["x"]))
        if not extra.get("held_out"):
            log("the teacher was trained on every solved flop: the scores below are not held-out scores")
        sub = {k: v[keep] for k, v in d.items()}
        report = print_scores(sub, [("check-down", np.zeros_like(sub["y"])),
                                    ("leaf net", forward(members, sub["x"]).reshape(-1, NP, NC)),
                                    ("teacher", teacher_values(t_members, sub))])
        report["practice_flops"] = int(len(x))
        with open(os.path.join(args.out, "score.json"), "w") as f:
            json.dump(report, f, indent=1)


def write_net(path, members, extra=None):
    """The net file: the heads-up container (leafnet_io), marked as a three-player net."""
    sizes = [leafnet_io.layer_sizes(m[0]) for m in members]
    header = {"format": "gtopen-leaf-net-3p", "version": 1, "players": 3, "sizes": sizes[0], "activation": "relu",
              "features": pool3.FEATURES, "output": pool3.OUTPUT}
    if len(members) > 1:
        header["ensemble"] = sizes
    header.update(extra or {})
    leafnet_io._write(path, header, [m[:4] for m in members])


# ---------------------------------------------------------------- scoring ----

def per_job(d, pred):
    """Per job: [sum w err^2, sum w, sum |range err|, seats] by (pot type, seat)."""
    y, w, mass = d["y"], d["weight"] * d["mask"], d["mass"] * d["mask"]
    cls = w * (pred - y) ** 2
    seats = mass.sum(axis=2) > 0
    rerr = np.abs(pool3.range_values(pred - y, mass)) * seats
    kind = np.array([POT_TYPES.index(t) for t in d["pot_type"]])
    out = {}
    for n, j in enumerate(d["job"]):
        a = out.setdefault(int(j), np.zeros((len(POT_TYPES), NP, 4)))
        a[kind[n], :, 0] += cls[n].sum(axis=1)
        a[kind[n], :, 1] += w[n].sum(axis=1)
        a[kind[n], :, 2] += rerr[n]
        a[kind[n], :, 3] += seats[n]
    return out


def errors(s):
    """(per-hand error, per-range error) as a share of the pot from sums [..., 4]: the root of the weighted
    mean squared error per class, and the mean absolute error of a seat's range value."""
    return float(np.sqrt(s[..., 0].sum() / max(s[..., 1].sum(), 1e-12))), float(s[..., 2].sum() / max(s[..., 3].sum(), 1))


def summary(sums):
    total = np.sum(list(sums.values()), axis=0)
    out = {"all": errors(total)}
    for k, t in enumerate(POT_TYPES):
        if total[k, :, 3].sum() > 0:
            out[t] = errors(total[k])
    for p in range(NP):
        out[f"seat{p}"] = errors(total[:, p])
    return out


def interval(sums_a, sums_b, reps=2000, seed=0):
    """95% interval of (error of a) - (error of b), per hand and per range, resampling whole jobs."""
    keys = sorted(sums_a)
    A, B = np.array([sums_a[k] for k in keys]), np.array([sums_b[k] for k in keys])
    r = np.random.default_rng(seed)
    hand, rng_ = [], []
    for _ in range(reps):
        idx = r.integers(0, len(keys), len(keys))
        (ha, ra), (hb, rb) = errors(A[idx].sum(axis=0)), errors(B[idx].sum(axis=0))
        hand.append(ha - hb)
        rng_.append(ra - rb)
    q = lambda v: [float(np.percentile(v, 2.5)), float(np.percentile(v, 97.5))]
    return q(hand), q(rng_)


def print_scores(d, models):
    """Print and return the errors of `models` ([(name, pred [n, 3, 169])]) on the solved flops d."""
    pct = lambda v: f"{100 * v:.2f}"
    sums = {name: per_job(d, pred) for name, pred in models}
    rep = {name: summary(s) for name, s in sums.items()}
    names = [name for name, _ in models]
    print(f"\nError as a share of the pot on {len(d['x'])} solved flops (per hand / per range):")
    print("  " + " " * 10 + "".join(f"{n:>18}" for n in names))
    for key in rep[names[0]]:
        print(f"  {key:10}" + "".join(f"{pct(rep[n][key][0]):>9} / {pct(rep[n][key][1]):>6}" for n in names))
    out = {"flops": int(len(d["x"])), "errors": rep}
    for name in names[1:]:
        hand, rng_ = interval(sums[name], sums[names[0]])
        out[f"{name} minus {names[0]} 95%"] = {"hand": hand, "range": rng_}
        print(f"  {name} minus {names[0]}, 95%: per hand {pct(hand[0])} to {pct(hand[1])}, "
              f"per range {pct(rng_[0])} to {pct(rng_[1])}")
    return out


# ------------------------------------------------------------------- main ----

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)

    def common(p, hidden, layers, batch, weight_decay, epochs, patience, members):
        p.add_argument("--out", required=True, help="the working folder (made if missing)")
        p.add_argument("--seed", type=int, default=0)
        p.add_argument("--hidden", type=int, default=hidden)
        p.add_argument("--layers", type=int, default=layers)
        p.add_argument("--lr", type=float, default=1e-3)
        p.add_argument("--weight-decay", type=float, default=weight_decay)
        p.add_argument("--batch", type=int, default=batch)
        p.add_argument("--epochs", type=int, default=epochs)
        p.add_argument("--patience", type=int, default=patience)
        p.add_argument("--members", type=int, default=members)

    p = sub.add_parser("teacher")
    common(p, hidden=128, layers=2, batch=1024, weight_decay=1e-5, epochs=60, patience=8, members=3)
    p.add_argument("--solved", required=True, help="folder with three-player job files anywhere below it")
    p.add_argument("--all", action="store_true", help="train on every solved flop (no test flops)")
    p = sub.add_parser("label")
    p.add_argument("--out", required=True)
    p.add_argument("--name", default="labels", help="the labels file's name in DIR (labels*.npz are all used)")
    p.add_argument("files", nargs="+", help="practice flops: output files of `solve-cli datagen eq3`")
    p = sub.add_parser("student")
    common(p, hidden=512, layers=2, batch=256, weight_decay=1e-4, epochs=200, patience=16, members=3)
    p.add_argument("--solved", default="", help="solved flops to score the leaf net on")
    p.add_argument("--flops", type=int, default=0, help="use only the first N practice flops (a learning curve)")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    {"teacher": cmd_teacher, "label": cmd_label, "student": cmd_student}[args.command](args)


if __name__ == "__main__":
    main()
