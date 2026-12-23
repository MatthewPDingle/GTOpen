#!/usr/bin/env python3
"""How far off is a leaf net, by stack depth, with the luck of the flops taken out?

    node tools/leafnet/depth_games.mjs GAMES                  # the games; or any solved and saved games
    solve-cli datagen leaves GAME.gtop --leaves 8 --boards 15 --seed N --out DIR/GAME
    solve-cli datagen solve DIR/GAME                          # exact flop solves (GPU; resumes)
    python tools/leafnet/depths.py DIR/* --snapshot SNAP --teacher MODEL.pt [MODEL.pt ...]

A net knows no flop: it predicts a hand's value averaged over all flops. A
solve is on one flop, and one flop moves a hand by about a third of the pot,
so a plain average over a few flops measures mostly luck. Two things take it
out here:

- Every solved value loses the luck a flop-aware teacher sees in it (the
  teacher on this flop minus its average over all 1,755 flops, as in
  referee.py). That luck averages to zero over flops whatever the teacher
  gets wrong. Without --teacher the hand's all-in equity on the flop minus
  its equity before the flop does the same job, with more noise left.
- What noise is left is not squared into the error: the squared error of a
  hand is the average product of its errors on two different flops, whose
  noise is independent. It can come out below zero; that reads as "too small
  to see", shown as 0.

Each folder is one game. Its label is the folder's name; "KIND-STACK" (such as
chips-20) puts it in the tables by kind and by starting stack.

Errors are in % of the pot. "hands": the typical error of one hand (root mean
square over the range). "range": the same for a player's whole range. "both":
what the two players get together against the solve, plus = the net gives too
much. The interval draws whole leaves again.
"""

import argparse
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "tools", "datagen"))

import numpy as np  # noqa: E402

NC = 169


def pair_products(d, w):
    """The flop-pair average of w_f w_g d_f d_g over f != g along axis 0: an unbiased square of the
    weighted mean of d. Where fewer than two flops count, nan."""
    s, s2 = (w * d).sum(0), ((w * d) ** 2).sum(0)
    n, n2 = w.sum(0), (w ** 2).sum(0)
    with np.errstate(invalid="ignore", divide="ignore"):
        return np.where(n * n - n2 > 1e-9 * np.maximum(n * n, 1e-30), (s * s - s2) / (n * n - n2), np.nan)


def leaf_errors(d, w):
    """One leaf's errors from d (flops, 2, 169), predicted minus solved, and the scoring weights w:
    the squared hand error and range error of each player, and each player's mean range error."""
    u = pair_products(d, w)                                    # (2, 169)
    W = np.where(np.isfinite(u), w.sum(0), 0.0)
    hands = (W * np.nan_to_num(u)).sum(1) / np.maximum(W.sum(1), 1e-12)
    a = (w * d).sum(2) / np.maximum(w.sum(2), 1e-12)           # (flops, 2): the range's average on each flop
    return hands, pair_products(a, np.ones_like(a)), a.mean(0)


def kinds_of_hand():
    """Name -> which of the 169 classes."""
    from leafnet_io import class_parts
    parts = [class_parts(i) for i in range(NC)]
    of = lambda f: np.array([f(*p) for p in parts])
    return {
        "pairs": of(lambda h, l, s: h == l), "suited aces": of(lambda h, l, s: h == 12 and h != l and s),
        "other suited": of(lambda h, l, s: h != 12 and h != l and s), "offsuit aces": of(lambda h, l, s: h == 12 and h != l and not s),
        "other offsuit": of(lambda h, l, s: h != 12 and h != l and not s),
    }


# ---------------------------------------------------------------- luck ----

def equity_luck(records, prices):
    """The hand's equity on the flop minus its equity before the flop."""
    eq = np.asarray([r["eq"] for r in records], np.float64)
    return np.nan_to_num(eq - prices["raw"])


def input_scale(folder):
    """Mean and scale of a snapshot's training inputs, as harness.Data has them."""
    x = np.load(os.path.join(folder, "x.npy"), mmap_mode="r")
    rows = np.nonzero(np.load(os.path.join(folder, "split.npy")) == 0)[0]
    n, s, s2 = 0, 0.0, 0.0
    for i in range(0, len(rows), 16384):
        b = np.asarray(x[rows[i:i + 16384]], np.float64)
        n, s, s2 = n + len(b), s + b.sum(0), s2 + (b * b).sum(0)
    mu = s / n
    sd = np.sqrt(np.maximum(s2 / n - mu * mu, 0.0))
    return mu.astype(np.float32), np.where(sd < 1e-3, 1.0, sd).astype(np.float32)


def load_teacher(path, tabs, device):
    import torch
    import flops
    state = torch.load(path, map_location=device)
    n_in = state["trunk.0.weight"].shape[1]
    if "gB.2.weight" in state:
        import train
        R, gh = state["gB.2.weight"].shape
        model = train.PoolTeacher(n_in, tabs, R=R, K=state["Wk.weight"].shape[1], gh=gh)
    else:
        model = flops.Teacher(n_in, tabs)
    model.load_state_dict(state)
    return model.to(device).eval()


def teacher_luck(records, prices, scale, paths, device):
    """The teachers' value on each record's flop minus their average over all flops, (n, 2, 169)."""
    import torch
    import flops
    from gonogo import arrays
    tabs = flops.flop_tables()
    rng, meta, *_ = arrays(records)
    rng = rng / np.maximum(rng.max(axis=2, keepdims=True), 1e-12)
    x = np.concatenate([rng.reshape(len(rng), -1), prices["balanced"].reshape(len(rng), -1), meta], axis=1)
    xn = torch.from_numpy(((x - scale[0]) / scale[1]).astype(np.float32)).to(device)
    r = torch.from_numpy(rng.astype(np.float32)).to(device)
    ranks = "23456789TJQKA"
    fid = torch.tensor([tabs[0][flops.canon_key([(ranks.index(b["board"][j]), b["board"][j + 1]) for j in (0, 2, 4)])]
                        for b in records], device=device)
    # the flop average is the leaf's, whatever the flop: once per leaf
    leaf = np.array([hash((r["_game"], r["job"])) for r in records])
    _, first, back = np.unique(leaf, return_index=True, return_inverse=True)
    out = np.zeros((len(records), 2, NC))
    for path in paths:
        model = load_teacher(path, tabs, device)
        with torch.no_grad():
            own = torch.cat([model(xn[i:i + 512], r[i:i + 512], fid[i:i + 512])[0] for i in range(0, len(xn), 512)])
            avg = model.marginal(xn[first], r[first])[0]
        out += (own - avg[torch.from_numpy(back).to(device)]).double().cpu().numpy().reshape(-1, 2, NC) / len(paths)
    return out


# -------------------------------------------------------------- report ----

def draw(values, rng, times=2000):
    """95% interval of the mean of `values` over whole leaves."""
    v = np.asarray(values)
    m = v[rng.integers(0, len(v), (times, len(v)))].mean(axis=1)
    return np.percentile(m, 2.5), np.percentile(m, 97.5)


def root(x):
    return 100 * np.sqrt(max(float(x), 0.0))


def row(name, leaves, rng):
    h, r = [l["hands"].mean() for l in leaves], [l["range"].mean() for l in leaves]
    both = [l["mean"].sum() for l in leaves]
    ch, cr, cb = draw(h, rng), draw(r, rng), draw(both, rng)
    return (f"| {name} | {len(leaves)} | {sum(l['flops'] for l in leaves)} | {root(np.mean(h)):.1f} ({root(ch[0]):.1f} to {root(ch[1]):.1f}) "
            f"| {root(np.mean(r)):.1f} ({root(cr[0]):.1f} to {root(cr[1]):.1f}) | {100 * np.mean(both):+.1f} ({100 * cb[0]:+.1f} to {100 * cb[1]:+.1f}) |")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dirs", nargs="+", help="folders from solve-cli datagen leaves / solve, one per game")
    ap.add_argument("--net", default=os.path.join(ROOT, "cache", "leaf_net_v4.bin"))
    ap.add_argument("--solve-cli")
    ap.add_argument("--teacher", nargs="*", default=[], help="saved teacher models (teacher2-model-*.pt of train.py)")
    ap.add_argument("--snapshot", help="folder of the snapshot the teachers were trained on")
    ap.add_argument("--device", default="cpu")
    ap.add_argument("--out", help="also write the report here")
    args = ap.parse_args()
    if args.teacher and not args.snapshot:
        sys.exit("--teacher needs --snapshot, whose input scale the teachers use")
    from gonogo import arrays
    from leafcheck import price
    from validate import default_cli
    records, about = [], {}
    for d in args.dirs:
        name = os.path.basename(os.path.normpath(d))
        with open(os.path.join(d, "leaves.json"), encoding="utf-8") as f:
            about[name] = {l["job"]: l for l in json.load(f)["leaves"]}
        with open(os.path.join(d, "solved.jsonl"), encoding="utf-8") as f:
            got = [json.loads(x) for x in f if x.strip()]
        records += [dict(r, _game=name) for r in got if r.get("type") == "example"]
    prices = price(args.solve_cli or default_cli(), args.net, records)
    _, _, y, mask, _, w = arrays(records)
    w = w.astype(np.float64) * mask
    luck = {"equity": equity_luck(records, prices)}
    if args.teacher:
        luck["teacher"] = teacher_luck(records, prices, input_scale(args.snapshot), args.teacher, args.device)
    used = "teacher" if args.teacher else "equity"
    L = [f"# {os.path.basename(args.net)} by stack depth, % of the pot", ""]
    raw = (w * (y - prices["net"]) ** 2).sum() / w.sum()
    left = {k: (w * (y - v - prices["net"]) ** 2).sum() / w.sum() for k, v in luck.items()}
    L += [f"One hand on one flop is {root(raw):.1f} from the net; " + ", ".join(
        f"{root(v):.1f} with the luck out by {k}" for k, v in left.items()) + f". Below: {used}.", ""]
    where = {}
    for i, r in enumerate(records):
        where.setdefault((r["_game"], r["job"]), []).append(i)

    def leaves_of(pred):
        d = pred - (y - luck[used])
        out = []
        for (game, job), idx in where.items():
            if len(idx) < 2:
                continue
            h, rg, m = leaf_errors(d[idx], w[idx])
            leaf = about[game][job]
            mt = re.match(r"(.*)-(\d+)$", game)
            out.append(dict(game=game, kind=mt.group(1) if mt else game, depth=int(mt.group(2)) if mt else 0, job=job, hands=h, range=rg, mean=m,
                            flops=len(idx), spr=leaf["stack_bb"] / leaf["pot_bb"], raises=leaf["raises"], path=" / ".join(leaf["path"]),
                            positions=leaf["positions"], pot=leaf["pot_bb"], stack=leaf["stack_bb"], idx=idx))
        return out

    rng = np.random.default_rng(1)
    head = ["| | pots | flops | hands | range | both |", "|---|---|---|---|---|---|"]
    net = leaves_of(prices["net"])
    for title, model in (("Leafnet", net), ("The simple estimate it corrects (balanced)", leaves_of(prices["balanced"]))):
        L += [f"## {title}", ""] + head
        for kind in sorted({l["kind"] for l in model}):
            for depth in sorted({l["depth"] for l in model if l["kind"] == kind}):
                L.append(row(f"{kind}, {depth} bb", [l for l in model if l["kind"] == kind and l["depth"] == depth], rng))
        for name, pick in (("up to 25 bb", lambda l: 0 < l["depth"] <= 25), ("40 bb and more", lambda l: l["depth"] >= 40),
                           ("up to 25 bb, at most one raise", lambda l: 0 < l["depth"] <= 25 and l["raises"] < 2),
                           ("up to 25 bb, re-raised", lambda l: 0 < l["depth"] <= 25 and l["raises"] >= 2),
                           ("40 bb and more, at most one raise", lambda l: l["depth"] >= 40 and l["raises"] < 2),
                           ("40 bb and more, re-raised", lambda l: l["depth"] >= 40 and l["raises"] >= 2)):
            part = [l for l in model if pick(l)]
            if part:
                L.append(row(name, part, rng))
        L.append("")
    L += ["## Which hands Leafnet leans on (its value minus the solve's; plus = too high)", "",
          "| | " + " | ".join(kinds_of_hand()) + " |", "|---|" + "---|" * len(kinds_of_hand())]
    d = prices["net"] - (y - luck[used])
    for name, lo, hi in (("up to 15 bb", 1, 15), ("20 and 25 bb", 16, 25), ("40 bb and more", 40, 10 ** 6)):
        part = [l for l in net if lo <= l["depth"] <= hi]
        if not part:
            continue
        cells = []
        for which in kinds_of_hand().values():
            per = [float((w[l["idx"]] * d[l["idx"]])[:, :, which].sum() / w[l["idx"]][:, :, which].sum()) for l in part
                   if w[l["idx"]][:, :, which].sum() > 1e-6]
            lo95, hi95 = draw(per, rng)
            cells.append(f"{100 * np.mean(per):+.1f} ({100 * lo95:+.1f} to {100 * hi95:+.1f})")
        L.append(f"| {name} | " + " | ".join(cells) + " |")
    L += ["", "## Every pot", "", "| game | line | pot | behind | flops | hands | first to act | last to act |", "|---|---|---|---|---|---|---|---|"]
    for l in sorted(net, key=lambda l: (l["kind"], l["depth"], l["job"])):
        L.append(f"| {l['game']} | {l['path']} | {l['pot']:.1f} | {l['stack']:.1f} | {l['flops']} | {root(l['hands'].mean()):.1f} "
                 f"| {l['positions'][0]} {100 * l['mean'][0]:+.1f} | {l['positions'][1]} {100 * l['mean'][1]:+.1f} |")
    text = "\n".join(L) + "\n"
    print(text)
    if args.out:
        with open(args.out, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)


if __name__ == "__main__":
    main()
