#!/usr/bin/env python3
"""Train and score the three-player leaf net.

    python tools/leafnet3/train.py teacher --solved FOLDER --out DIR
    python tools/leafnet3/train.py label   --out DIR PRACTICE.jsonl ...
    python tools/leafnet3/train.py luck    --out DIR
    python tools/leafnet3/train.py student --out DIR [--solved FOLDER]
    python tools/leafnet3/train.py curve   --out DIR [--solved FOLDER]
    python tools/leafnet3/train.py score   --out DIR [--val NAMES] NET.bin ...

Four steps, each reading what the ones before left in DIR. Needs numpy only; everything runs on the CPU.

teacher  Fits the flop-aware teacher (teacher.py) on the solved three-player flops under FOLDER: job3-<n>.jsonl
         as the generator writes them (datagen_out/<name>/) or the dataset's three/<login>/job-<n>.jsonl.gz.
         A fifth of the jobs (by a hash of the job number) is held out as the test flops and never trained
         on, unless --all is given (for the net that ships).
label    The teacher's value for every hand of every practice flop: lines of `solve-cli datagen eq3`, which
         adds the equities to flops and ranges without solving them (pool3.py says how to make the lines).
luck     Fits the flop-luck model on the labels: what a hand's value does on a flop going by the hand, the
         seat, the pot type and the flop alone, nothing about the ranges. That is most of the swing of a
         label from flop to flop (the hand hit or missed), and because it needs no ranges its average over
         every flop is a table worked out exactly. The leaf net then trains on label - luck(flop) + table:
         the same average over flops, several times less noise. Without this step it trains on the labels.
student  Fits the leaf net, which has no flop, on the labelled practice flops, and writes
         DIR/leaf_net_3p.bin. With --solved it is scored on the test flops; with a labelled set of
         examples that have several flops each (practice.py --flops K, label --name val) it is scored
         against the teacher's value averaged over flops, which is what the net is meant to learn.
curve    The student step on growing parts of the practice flops, one net each: does more data help?
score    Net files that exist against the teacher's flop average on labelled sets (--val), nothing trained.

How it scores. Preflop Lab has no board at a flop leaf, so the leaf net predicts the value averaged over
flops. Two measures, both as a share of the pot, per hand (classes weighted by their combo mass) and per
range (each seat's range value):
  - against the teacher's flop average, on examples with several flops each that no step trained on. The
    flops of an example are split into two halves, and a squared error is the mean of
    (prediction - half A) x (prediction - half B): the halves' noise is independent, so this is an unbiased
    estimate of the squared distance to the true flop average.
  - against single solved flops the teacher never saw (a fifth of the jobs, by a hash of the job number),
    as is the check-down pricing the net corrects, once as solved and once with the flop's luck taken out.
    The flop-to-flop swing adds the same noise to every column, so the gaps between columns are the signal;
    the teacher's own score beside them (it sees the flop) shows how much of an error is that swing.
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


def save_members(path, members, extra, **more):
    arrays = dict(more, extra=json.dumps(extra), count=len(members))
    for i, (weights, biases, mu, sd) in enumerate(m[:4] for m in members):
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
        f = teacher_mod.features(d["eq"][s], d["mass"][s], d["meta"][s], d["board"][s], d["suits"][s])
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
    f = teacher_mod.features(d["eq"][rows], d["mass"][rows], d["meta"][rows], d["board"][rows], d["suits"][rows])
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

LABEL_KEYS = ("x", "t", "has", "live", "board", "suits", "job", "index")


def label_file(job):
    """One practice file -> DIR/<name>-<file stem>.npz: the teacher's value for every hand of its flops."""
    out, name, path = job
    members, _ = load_members(os.path.join(out, "teacher.npz"))
    parts = {k: [] for k in LABEL_KEYS}
    for records in pool3.read_practice([path], chunk=2000):
        d = pool3.arrays(records)
        parts["x"].append(d["x"])
        parts["t"].append(teacher_values(members, d).astype(np.float16))
        parts["has"].append(np.isfinite(d["eq"]))
        parts["live"].append(d["live"].astype(np.float16))
        parts["board"].append(d["board"])
        parts["suits"].append(d["suits"])
        parts["job"].append(d["job"])
        parts["index"].append(d["index"])
    if not parts["x"]:
        return 0
    stem = os.path.basename(path).split(".")[0]
    np.savez(os.path.join(out, f"{name}-{stem}.npz"), **{k: np.concatenate(v) for k, v in parts.items()})
    return sum(len(v) for v in parts["x"])


def cmd_label(args):
    jobs = [(args.out, args.name, f) for f in args.files]
    if args.workers > 1 and len(jobs) > 1:
        import multiprocessing
        with multiprocessing.Pool(min(args.workers, len(jobs))) as pool:
            counts = pool.map(label_file, jobs)
    else:
        counts = [label_file(j) for j in jobs]
    if not sum(counts):
        sys.exit("no practice flops in the files given")
    log(f"{sum(counts)} practice flops labelled -> {os.path.join(args.out, args.name)}-*.npz")


def load_labels(out, name):
    """The labelled flops DIR/<name>-*.npz as one set of arrays, or None when there are none."""
    files = sorted(f for f in os.listdir(out) if f.startswith(name + "-") and f.endswith(".npz"))
    if not files:
        return None
    parts = [np.load(os.path.join(out, f)) for f in files]
    return {k: np.concatenate([p[k] for p in parts]) for k in LABEL_KEYS}


# ------------------------------------------------------------------ luck ----

def kinds_of(x):
    """The pot type (an index into POT_TYPES) of leaf inputs x [n, 517]."""
    return x[:, NP * NC + 6:NP * NC + 10].argmax(axis=1)


def label_weights(lab):
    """[n, 3, 169]: how much each labelled hand counts: the share of its combos the flop leaves."""
    return lab["has"].astype(np.float32) * lab["live"].astype(np.float32)[:, None, :]


def luck_values(members, board, suits, kind, batch=2000):
    """The flop-luck model's value for every class of every seat on the flops given: [n, 3, 169]."""
    n = len(board)
    out = np.zeros((n, NP, NC), np.float32)
    for i in range(0, n, batch):
        s = slice(i, i + batch)
        f = teacher_mod.luck_features(board[s], suits[s], kind[s])
        out[s] = forward(members, f.reshape(-1, teacher_mod.N_LUCK)).reshape(f.shape[:3])
    return out


def luck_table(members):
    """[pot types, 3, 169]: the flop-luck model's value averaged over every flop there is, each flop
    counted by the share of the class's combos it leaves."""
    ranks, suit_ids = pool3.all_flops()
    live = pool3.live_share(ranks, suit_ids).astype(np.float64)
    suits = np.asarray([len(set(row)) for row in suit_ids.tolist()], np.int8)
    table = np.zeros((len(POT_TYPES), NP, NC), np.float32)
    for k in range(len(POT_TYPES)):
        u = luck_values(members, ranks, suits, np.full(len(ranks), k))
        table[k] = (u * live[:, None, :]).sum(axis=0) / live.sum(axis=0)[None, :]
    return table


def without_luck(out, lab):
    """The labels of practice flops with the flop's luck taken out: t - luck(flop) + luck averaged over
    every flop. The average over flops is unchanged; the swing from flop to flop is several times smaller."""
    path = os.path.join(out, "luck.npz")
    members, _ = load_members(path)
    table = np.load(path)["table"]
    kind = kinds_of(lab["x"])
    t = lab["t"].astype(np.float32)
    return t - luck_values(members, lab["board"], lab["suits"], kind) + table[kind]


def swing(t, w):
    """How far labels t [n, 3, 169] are from their seat-and-class mean, weights w: the root mean square."""
    mean = (w * t).sum(axis=0) / np.maximum(w.sum(axis=0), 1e-12)
    return float(np.sqrt((w * (t - mean) ** 2).sum() / max(float(w.sum()), 1e-12)))


def cmd_luck(args):
    lab = load_labels(args.out, "labels")
    if lab is None:
        sys.exit(f"no labels-*.npz in {args.out}: run the label step first")
    pick = np.sort(np.random.default_rng(54321).permutation(len(lab["x"]))[:args.flops])
    sub = {k: v[pick] for k, v in lab.items()}
    del lab
    f = teacher_mod.luck_features(sub["board"], sub["suits"], kinds_of(sub["x"]))
    w = label_weights(sub)
    keep = w.reshape(-1) > 0
    x = f.reshape(-1, teacher_mod.N_LUCK)[keep]
    y = sub["t"].astype(np.float32).reshape(-1, 1)[keep]
    groups = np.broadcast_to(sub["job"][:, None, None], w.shape).reshape(-1)[keep]
    log(f"flop luck: {len(pick)} practice flops, {len(x)} hands")
    cfg = {"lr": args.lr, "weight_decay": args.weight_decay, "batch": args.batch, "epochs": args.epochs,
           "patience": args.patience, "members": args.members}
    members = train_members(x, y, w.reshape(-1, 1)[keep], groups, [args.hidden] * args.layers, cfg, seed=args.seed)
    del x, y, f
    table = luck_table(members)
    save_members(os.path.join(args.out, "luck.npz"), members,
                 {"flops": int(len(pick)), "config": cfg, "features": teacher_mod.LUCK_FEATURES}, table=table)
    before, after = swing(sub["t"].astype(np.float32), w), swing(without_luck(args.out, sub), w)
    log(f"a hand's value swings {100 * before:.1f}% of the pot around its average; with the flop's luck taken "
        f"out {100 * after:.1f}% (noise down {before ** 2 / max(after ** 2, 1e-12):.1f} times)")


# --------------------------------------------------------------- student ----

def flop_average_scores(v, models):
    """How far `models` ([(name, function of inputs [g, 517] -> values [g, 507])]) are from the teacher's
    value averaged over flops, on a set where every example has several flops (practice.py --flops K).

    The average over K flops is itself noisy, so the flops of an example are split into two halves with
    means A and B, and a model's squared error is taken as the mean of (model - A) x (model - B): the
    halves' noise is independent, so this is an unbiased estimate of the squared distance to the true
    flop average however few flops there are. Returns {name: {group: error as a share of the pot}}."""
    key = v["job"] * 1000 + v["index"]
    groups, first, inv = np.unique(key, return_index=True, return_inverse=True)
    g, n = len(groups), len(key)
    order = np.argsort(inv, kind="stable")
    rank = np.empty(n, np.int64)
    starts = np.searchsorted(inv[order], np.arange(g))
    rank[order] = np.arange(n) - starts[inv[order]]
    t = v["t"].astype(np.float32).reshape(n, -1)
    has = label_weights(v).reshape(n, -1)
    mean = []
    for half in (0, 1):
        rows = np.flatnonzero(rank % 2 == half)
        tot, cnt = np.zeros((g, t.shape[1]), np.float64), np.zeros((g, t.shape[1]), np.float64)
        np.add.at(tot, inv[rows], t[rows] * has[rows])
        np.add.at(cnt, inv[rows], has[rows])
        mean.append((tot / np.maximum(cnt, 1e-9), cnt > 0))
    (a, ok_a), (b, ok_b) = mean
    ok = (ok_a & ok_b).astype(np.float64)
    x = v["x"][first]
    rng = x[:, :NP * NC].reshape(g, NP, NC)
    inside = (rng * pool3.COMBOS).reshape(g, -1) * ok          # a held class counts by its combos
    outside = (rng == 0).reshape(g, -1) * ok                    # hands the range does not hold, each the same
    kind = x[:, NP * NC + 6:NP * NC + 10].argmax(axis=1)
    spread = np.sqrt(max(float((inside * (a - b) ** 2).sum() / max(inside.sum(), 1e-12)), 0.0) / 2.0)
    out = {}
    root = lambda num, den: float(np.sqrt(max(num, 0.0) / max(den, 1e-12)))
    for name, fn in [("check-down", lambda x_: np.zeros((len(x_), NP * NC), np.float32))] + list(models):
        s = fn(x).astype(np.float64)
        cross = (s - a) * (s - b)
        w3 = inside.reshape(g, NP, NC)
        seat_total = np.maximum(w3.sum(axis=2), 1e-12)
        ra, rb, rs = [(w3 * m.reshape(g, NP, NC)).sum(axis=2) / seat_total for m in (a, b, s)]
        seats = w3.sum(axis=2) > 0
        rep = {"in range": root((inside * cross).sum(), inside.sum()),
               "outside": root((outside * cross).sum(), outside.sum()),
               "range value": root(((rs - ra) * (rs - rb) * seats).sum(), seats.sum())}
        for k, pot_type in enumerate(POT_TYPES):
            rows = kind == k
            if rows.any():
                rep[pot_type] = root((inside[rows] * cross[rows]).sum(), inside[rows].sum())
        out[name] = rep
    out["examples"], out["flops"], out["flop to flop"] = int(g), int(n), float(spread * np.sqrt(n / g / 2.0))
    return out


def print_flop_average(rep, name="val"):
    names = [k for k in rep if isinstance(rep[k], dict)]
    print(f"\nDistance to the teacher's flop-averaged value on the {rep['examples']} examples of `{name}`, which "
          f"the net never saw ({rep['flops']} flops), as a share of the pot:")
    print("  " + " " * 12 + "".join(f"{n:>14}" for n in names))
    for key in rep[names[0]]:
        print(f"  {key:12}" + "".join(f"{100 * rep[n][key]:>14.2f}" for n in names))
    print(f"  (one flop alone is about {100 * rep['flop to flop']:.1f} from its example's average, per hand in range)")


def load_training(args):
    """The practice flops the leaf net trains on: (inputs, targets [n, 507], weights, job numbers), with the
    flop's luck taken out of the targets when DIR holds the flop-luck model."""
    names = [n for n in getattr(args, "train", "labels").split(",") if n]
    sets = [load_labels(args.out, n) for n in names]
    if any(s is None for s in sets):
        missing = [n for n, s in zip(names, sets) if s is None]
        sys.exit(f"no {missing[0]}-*.npz in {args.out}: run the label step first")
    for name, s in zip(names, sets):
        log(f"training set `{name}`: {len(s['x'])} practice flops")
    lab = {k: np.concatenate([s[k] for s in sets]) for k in LABEL_KEYS}
    n = len(lab["x"])
    if os.path.exists(os.path.join(args.out, "luck.npz")) and not args.keep_luck:
        t = without_luck(args.out, lab)
    else:
        log("training on the raw labels: the flop's luck is left in")
        t = lab["t"].astype(np.float32)
    return lab["x"], t.reshape(n, -1), label_weights(lab).reshape(n, -1), lab["job"]


def fit_student(args, data, flops=0, members=None, tag=""):
    """Fit the leaf net on the practice flops `data` (load_training; the first `flops` of a fixed shuffle,
    or all), write DIR/leaf_net_3p<tag>.bin and DIR/score<tag>.json, and return the scores."""
    order = np.random.default_rng(12345).permutation(len(data[0]))
    if flops and flops < len(order):
        order = order[:flops]
    order = np.sort(order)
    x, t, w, job = [a[order] for a in data]
    log(f"leaf net: {len(x)} practice flops")
    cfg = {"lr": args.lr, "weight_decay": args.weight_decay, "batch": args.batch, "epochs": args.epochs,
           "patience": args.patience, "members": members or args.members}
    nets = train_members(x, t, w, job, [args.hidden] * args.layers, cfg, seed=args.seed)
    t_members, t_extra = load_members(os.path.join(args.out, "teacher.npz"))
    path = os.path.join(args.out, f"leaf_net_3p{tag}.bin")
    write_net(path, nets, {"practice_flops": int(len(x)), "solved_flops": t_extra.get("flops"), "config": cfg,
                           "trained": datetime.date.today().isoformat()})
    log(f"wrote {path}")
    report = {"practice_flops": int(len(x))}
    table = (w * t).sum(axis=0) / np.maximum(w.sum(axis=0), 1e-9)  # the mean value per seat and class
    for k, name in enumerate(n for n in args.val.split(",") if n):
        val = load_labels(args.out, name)
        if val is None:
            continue
        key = "flop average" if k == 0 else f"flop average ({name})"
        report[key] = flop_average_scores(val, [
            ("fixed table", lambda x_: np.broadcast_to(table, (len(x_), len(table)))),
            ("leaf net", lambda x_: forward(nets, x_))])
        print_flop_average(report[key], name)
    if args.solved:
        d = load_solved(args.solved)
        keep = np.flatnonzero(is_test(d["job"])) if t_extra.get("held_out") else np.arange(len(d["x"]))
        if not t_extra.get("held_out"):
            log("the teacher was trained on every solved flop: the scores below are not held-out scores")
        sub = {k: v[keep] for k, v in d.items()}
        flat = [("check-down", np.zeros_like(sub["y"])),
                ("fixed table", np.broadcast_to(table.reshape(1, NP, NC), sub["y"].shape)),
                ("leaf net", forward(nets, sub["x"]).reshape(-1, NP, NC))]
        report.update(solved_report(args.out, sub, flat, teacher_values(t_members, sub)))
    with open(os.path.join(args.out, f"score{tag}.json"), "w") as f:
        json.dump(report, f, indent=1)
    return report


def solved_flop_average(d, models, reps=2000, seed=0):
    """How far `models` ([(name, pred [n, 3, 169])], check-down first) are from the SOLVED value averaged
    over flops, on solved flops where a spot (a job: one leaf's ranges, pot and stack) has several flops
    (`leaves3 --boards K`). The preflop solver only ever uses a flop leaf's value averaged over flops, and
    a flop-blind net cannot follow one flop, so against single flops its error is mostly the flop itself.

    With r = pred - solved on a flop, a spot's flops are split into two halves and the product of the
    halves' mean r is taken: the halves' flops are independent, so this is an unbiased estimate of the
    squared error of the flop average however few flops there are (it is noisy, and can come out below
    zero, which prints as 0). Spots with one solved flop are left out. Only hands in range are solved.

    Returns {name: {group: error}, "spots", "flops", "95%": {name: {"in range": [lo, hi], "range value":
    [lo, hi]}}, "minus <first> 95%": {name: {...}}}: the intervals resample whole spots."""
    jobs, first, inv = np.unique(d["job"], return_index=True, return_inverse=True)
    g, n = len(jobs), len(inv)
    order = np.argsort(inv, kind="stable")
    rank = np.empty(n, np.int64)
    starts = np.searchsorted(inv[order], np.arange(g))
    rank[order] = np.arange(n) - starts[inv[order]]
    w = (d["mask"] * d["live"][:, None, :]).reshape(n, -1).astype(np.float64)
    y = d["y"].reshape(n, -1).astype(np.float64)
    count = [np.zeros((g, w.shape[1])) for _ in (0, 1)]
    for half in (0, 1):
        rows = np.flatnonzero(rank % 2 == half)
        np.add.at(count[half], inv[rows], w[rows])
    ok = ((count[0] > 0) & (count[1] > 0)).astype(np.float64)
    x = d["x"][first]
    inside = (x[:, :NP * NC].reshape(g, -1) * np.tile(pool3.COMBOS, NP)) * ok
    w3 = inside.reshape(g, NP, NC)
    seat_total = np.maximum(w3.sum(axis=2), 1e-12)
    seats = (w3.sum(axis=2) > 0).astype(np.float64)
    kind = kinds_of(x)
    used = inside.sum(axis=1) > 0
    root = lambda num, den: float(np.sqrt(max(num, 0.0) / max(den, 1e-12)))
    sums, out = {}, {}
    for name, pred in models:
        r = pred.reshape(n, -1).astype(np.float64) - y
        mean = []
        for half in (0, 1):
            rows = np.flatnonzero(rank % 2 == half)
            tot = np.zeros((g, w.shape[1]))
            np.add.at(tot, inv[rows], r[rows] * w[rows])
            mean.append(tot / np.maximum(count[half], 1e-12))
        cross = mean[0] * mean[1]
        ra, rb = [(w3 * m.reshape(g, NP, NC)).sum(axis=2) / seat_total for m in mean]
        # per spot: [sum w x squared error, sum w, sum of squared range error, seats]
        per = np.stack([(inside * cross).sum(axis=1), inside.sum(axis=1), (ra * rb * seats).sum(axis=1),
                        seats.sum(axis=1)], axis=1)
        sums[name] = per
        rep = {"in range": root(per[:, 0].sum(), per[:, 1].sum()),
               "range value": root(per[:, 2].sum(), per[:, 3].sum())}
        for k, pot_type in enumerate(POT_TYPES):
            rows = (kind == k) & used
            if rows.any():
                rep[pot_type] = root(per[rows, 0].sum(), per[rows, 1].sum())
        out[name] = rep
    names = [name for name, _ in models]
    r_ = np.random.default_rng(seed)
    draws = [r_.integers(0, g, g) for _ in range(reps)]
    both = lambda per, idx: (root(per[idx, 0].sum(), per[idx, 1].sum()), root(per[idx, 2].sum(), per[idx, 3].sum()))
    q = lambda v: [float(np.percentile(v, 2.5)), float(np.percentile(v, 97.5))]
    boot = {name: np.array([both(sums[name], idx) for idx in draws]) for name in names}
    out["95%"] = {name: {"in range": q(boot[name][:, 0]), "range value": q(boot[name][:, 1])} for name in names}
    out[f"minus {names[0]} 95%"] = {
        name: {"in range": q(boot[name][:, 0] - boot[names[0]][:, 0]),
               "range value": q(boot[name][:, 1] - boot[names[0]][:, 1])} for name in names[1:]}
    out["spots"], out["flops"] = int(used.sum()), int(np.isin(inv, np.flatnonzero(used)).sum())
    return out


def print_solved_flop_average(rep):
    names = [k for k in rep if isinstance(rep[k], dict) and "in range" in rep[k]]
    pct = lambda v: f"{100 * v:.2f}"
    print(f"\nDistance to the SOLVED value averaged over a spot's flops, on the {rep['spots']} spots with two or "
          f"more solved flops ({rep['flops']} flops), as a share of the pot:")
    print("  " + " " * 12 + "".join(f"{n:>16}" for n in names))
    for key in rep[names[0]]:
        print(f"  {key:12}" + "".join(f"{pct(rep[n][key]) if key in rep[n] else '-':>16}" for n in names))
    for key in ("in range", "range value"):
        print(f"  {key}, 95%: " + "; ".join(
            f"{n} {pct(rep['95%'][n][key][0])} to {pct(rep['95%'][n][key][1])}" for n in names))
    less = rep[f"minus {names[0]} 95%"]
    for n in names[1:]:
        print(f"  {n} minus {names[0]}, 95%: in range {pct(less[n]['in range'][0])} to "
              f"{pct(less[n]['in range'][1])}, range value {pct(less[n]['range value'][0])} to "
              f"{pct(less[n]['range value'][1])}")


def solved_report(out, d, flat, teacher=None):
    """The errors of the flop-blind models `flat` ([(name, pred [n, 3, 169])], check-down first) and of the
    teacher's values on the solved flops d; and when OUT holds the flop-luck model, those of `flat` again
    with the flop's luck taken out of the solved values."""
    report = {"solved": print_scores(d, flat + ([("teacher", teacher)] if teacher is not None else []))}
    luck_path = os.path.join(out, "luck.npz")
    if os.path.exists(luck_path):
        # The same solved values with the flop's luck taken out (as the practice labels have it): the
        # average over flops is the same, and what is left of the swing no longer hides the difference.
        l_members, _ = load_members(luck_path)
        kind = kinds_of(d["x"])
        luck = luck_values(l_members, d["board"], d["suits"], kind) - np.load(luck_path)["table"][kind]
        report["solved, luck out"] = print_scores(
            dict(d, y=(d["y"] - luck * d["mask"]).astype(np.float32)), flat,
            title="The same with the flop's luck taken out of the solved values")
    # What the preflop solver uses is a leaf's value averaged over flops: where the folder has several
    # solved flops per spot (real ranges, `leaves3 --boards K`), measure the models against that.
    models = flat + ([("teacher", teacher)] if teacher is not None else [])
    average = solved_flop_average(d, models)
    if average["spots"] >= 2:
        print_solved_flop_average(average)
        report["solved flop average"] = average
    return report


def cmd_student(args):
    fit_student(args, load_training(args), flops=args.flops, tag=args.tag)


def cmd_curve(args):
    """The same net fitted on growing parts of the practice flops: does more data still help?"""
    rows, data = [], load_training(args)
    have = len(data[0])
    for size in [int(v) for v in args.sizes.split(",")]:
        # a size past what there is means all of it, named by what it holds
        rep = fit_student(args, data, flops=size, members=1, tag=f"-{min(size, have)}")
        rows.append(rep)
        if have <= size:
            break
    print("\nLearning curve (errors as a share of the pot):")
    print(f"  {'practice flops':>14}  {'flop average: in range':>24}{'outside':>10}{'range value':>13}"
          f"  {'solved test flops, luck out: per hand':>39}{'per range':>11}")
    nan = float("nan")
    for rep in rows:
        fa = rep.get("flop average", {}).get("leaf net", {})
        sv = rep.get("solved, luck out", rep.get("solved", {})).get("errors", {}).get("leaf net", {}).get("all", (nan, nan))
        num = lambda v: f"{100 * v:.2f}" if v == v else "-"
        print(f"  {rep['practice_flops']:>14}  {num(fa.get('in range', nan)):>24}"
              f"{num(fa.get('outside', nan)):>10}{num(fa.get('range value', nan)):>13}"
              f"  {num(sv[0]):>39}{num(sv[1]):>11}")
    with open(os.path.join(args.out, "curve.json"), "w") as f:
        json.dump(rows, f, indent=1)


def net_name(path):
    """A net file's short name for a table column: leaf_net_3p-all.bin is `net-all`."""
    stem = os.path.splitext(os.path.basename(path))[0]
    return "net" + (stem[len("leaf_net_3p"):] if stem.startswith("leaf_net_3p") else "-" + stem)


def cmd_score(args):
    """Net files that exist, scored against the teacher's flop average on labelled sets and, with
    --solved, against solved flops (with the teacher beside them, when OUT holds it): nothing is trained."""
    loaded = [(path,) + tuple(leafnet_io.read_members(path)) for path in args.nets]
    for path, header, nets in loaded:
        print(f"\n{path} ({header.get('practice_flops', '?')} practice flops, {len(nets)} "
              f"member{'s' if len(nets) != 1 else ''})")
        for name in [n for n in args.val.split(",") if n]:
            val = load_labels(args.out, name)
            if val is None:
                log(f"no {name}-*.npz in {args.out}")
                continue
            print_flop_average(flop_average_scores(val, [("leaf net", lambda x_: forward(nets, x_))]), name)
    if args.solved:
        # Every flop in the folder counts: these are flops no model here was trained on (solved real
        # ranges, `solve-cli datagen solve3`). Do not point this at the pool the teacher learned from.
        d = load_solved(args.solved)
        names = [net_name(path) for path, _, _ in loaded]
        if len(set(names)) != len(names):
            sys.exit("two net files have the same name: score them one at a time")
        flat = [("check-down", np.zeros_like(d["y"]))]
        flat += [(name, forward(nets, d["x"]).reshape(-1, NP, NC)) for name, (_, _, nets) in zip(names, loaded)]
        t_path = os.path.join(args.out, "teacher.npz")
        teacher = teacher_values(load_members(t_path)[0], d) if os.path.exists(t_path) else None
        report = solved_report(args.out, d, flat, teacher)
        if args.json:
            with open(args.json, "w") as f:
                json.dump(dict(report, folder=args.solved, nets=args.nets), f, indent=1)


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


def print_scores(d, models, title="Error as a share of the pot"):
    """Print and return the errors of `models` ([(name, pred [n, 3, 169])]) on the solved flops d."""
    pct = lambda v: f"{100 * v:.2f}"
    sums = {name: per_job(d, pred) for name, pred in models}
    rep = {name: summary(s) for name, s in sums.items()}
    names = [name for name, _ in models]
    print(f"\n{title} on {len(d['x'])} solved flops (per hand / per range):")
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
    p.add_argument("--name", default="labels",
                   help="the label files' name in DIR: `labels` (default) is what the leaf net trains on, any other "
                        "name is a set to score on with --val")
    p.add_argument("--workers", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    p.add_argument("files", nargs="+", help="practice flops: output files of practice.py (`solve-cli datagen eq3`)")
    p = sub.add_parser("luck")
    common(p, hidden=96, layers=2, batch=4096, weight_decay=1e-5, epochs=15, patience=4, members=1)
    p.add_argument("--flops", type=int, default=20000, help="practice flops to fit the flop-luck model on")
    for name in ("student", "curve"):
        p = sub.add_parser(name)
        common(p, hidden=512, layers=2, batch=512, weight_decay=1e-4, epochs=200, patience=16, members=3)
        p.add_argument("--solved", default="", help="solved flops to score the leaf net on")
        p.add_argument("--val", default="val", help="names (comma-separated) of the labelled several-flops-per-"
                                                    "example sets to score on, where DIR holds them (label --name val)")
        p.add_argument("--train", default="labels",
                       help="names (comma-separated) of the labelled sets to train on (label --name; default "
                            "`labels`), for example labels,realtrain to add practice flops of real ranges")
        p.add_argument("--keep-luck", action="store_true",
                       help="train on the raw labels even when DIR holds the flop-luck model (to compare)")
        if name == "student":
            p.add_argument("--flops", type=int, default=0, help="use only N of the practice flops")
            p.add_argument("--tag", default="", help="added to the names of the net and score files "
                                                     "(leaf_net_3p<tag>.bin), to keep several nets in DIR")
        else:
            p.add_argument("--sizes", default="12500,25000,50000,100000,200000,400000",
                           help="practice flops per point, one net each")
    p = sub.add_parser("score")
    p.add_argument("--out", required=True, help="the working folder with the labelled sets")
    p.add_argument("--val", default="val", help="names (comma-separated) of the labelled sets to score on")
    p.add_argument("--solved", default="", help="a folder of solved flops none of the models saw (real ranges "
                   "solved with `solve-cli datagen solve3`): every flop in it is scored")
    p.add_argument("--json", default="", help="with --solved: also write those scores to this file")
    p.add_argument("nets", nargs="+", help="leaf net files (leaf_net_3p*.bin)")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    {"teacher": cmd_teacher, "label": cmd_label, "luck": cmd_luck, "student": cmd_student, "curve": cmd_curve,
     "score": cmd_score}[args.command](args)


if __name__ == "__main__":
    main()
