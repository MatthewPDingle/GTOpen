#!/usr/bin/env python3
"""Learn what payouts and bounties change about a flop, on top of the Preflop Lab's formula (issue 302).

    node tools/leafnet/money_games.mjs GAMES 120                      # and tools/stack_off/games.mjs for the test
    python tools/leafnet/money_data.py GAMES TRAIN --bench ... --solve-cli ...   # every flop for chips and for the money
    python tools/leafnet/money.py train --train TRAIN/* --test TEST/* --out money.pt
    python tools/leafnet/money.py export --nets-file money.pt --out cache/leaf_net_icm_v1.bin   # for leaf_icm.rs

In a tournament game the Lab takes a hand's share of the pot in chips from the
leaf net and turns it into money with a formula: the pot goes all-in with a
chance that depends on the stacks alone (`icm.stack_off`, 0.4). This trains a
small net that corrects the formula. What it sees of the money, for the hand's
player and for the other one, is

    gain    what winning the stacks adds beyond their chips, before anyone is out
    risk    what losing them costs beyond their chips
    bounty  what knocking the other player out pays, in pots

(IcmPricer's prices, `PostflopIcm::flop_prices`), all zero in a game for chips.
It changes the formula's all-in chance hand by hand, and adds a value that is
multiplied by these six numbers. In a game for chips the formula gives the same
price whatever the all-in chance, so there the correction is exactly zero,
whatever the net learned.

One small net is shared by all 169 hands: a hand is its cards, its weight in
the range and its chip share, next to a summary of both ranges. The chip shares
it reads are the leaf net's, as in a preflop solve. What it learns is the money
solve minus the formula on the CHIP solve of the same flop, so neither the leaf
net's own error nor most of the flop's luck is in it.

The report gives the formula's error with and without the correction on games
never trained on (the test games, and each training game by the net that did
not see it, by kind of bounty), in % of the pot, with the flops' luck taken out as in
depths.py. "+ Leafnet" is the whole error in the Preflop Lab: the chip share
from the leaf net, too.

A preflop solve also asks what a hand would be worth that it hardly plays: that
decides whether the hand comes in. So every hand of a range counts in the
training as if at least `--floor` of it were played, and a second table gives
the error by how much of a hand is played.
"""

import argparse
import copy
import glob
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "tools", "datagen"))

import numpy as np  # noqa: E402
from depths import NC, draw, pair_products, root  # noqa: E402

K = 0.4
COMBOS = None


def branches(share, prices, spr):
    """A chip share's worth in bb when the pot is all that is played for, and when the stacks go in.
    share (..., 169), prices (..., 5), spr (...)."""
    w0, l0, w1, l1 = (prices[..., i, None] for i in range(4))
    s = spr[..., None]
    return l0 + share * (w0 - l0), l1 + (share + s) / (1 + 2 * s) * (w1 - l1)


def formula(share, prices, spr, k=K):
    """The Lab's price of a chip share, in bb."""
    pot, stacks = branches(share, prices, spr)
    w = k / (k + spr[..., None])
    return (1 - w) * pot + w * stacks


def money_inputs(prices, spr):
    """(..., 3) for one player: gain, risk and bounty as in the module text, and the bb one pot is worth."""
    w0, l0, w1, l1, before = (prices[..., i] for i in range(5))
    d = w0 - l0
    gain = (before - w0) / (d * spr * 0.999) - 1
    risk = (l0 - l1) / (d * spr) - 1
    return np.stack([gain, risk, (w1 - before) / d - 0.001 * spr * (1 + gain)], axis=-1), d


def class_inputs():
    from leafnet_io import class_parts
    out = []
    for i in range(NC):
        hi, lo, suited = class_parts(i)
        out.append([hi / 12, lo / 12, float(hi == lo), float(suited), (hi - lo) / 12, float(hi == 12)])
    return np.array(out, np.float32)


def load(dirs, cli, net):
    """One row per solved flop."""
    from gonogo import arrays
    from leafcheck import price
    recs = []
    for d in dirs:
        path = os.path.join(d, "solved.jsonl")
        if not os.path.exists(path):
            continue
        with open(path, encoding="utf-8") as f:
            for line in f:
                r = json.loads(line) if line.strip() else {}
                if r.get("type") == "example" and r.get("money"):
                    recs.append(dict(r, _game=os.path.basename(os.path.normpath(d))))
    if not recs:
        sys.exit("no flops solved for the money in " + ", ".join(dirs[:3]))
    share = price(cli, net, recs)["net"].astype(np.float64)
    rng, _, y, mask, _, w = arrays(recs)
    money = np.array([[[np.nan if v is None else v for v in p] for p in r["money"]["value"]] for r in recs], np.float64)
    ok = mask * np.isfinite(money)
    prices = np.array([r["money"]["prices"] for r in recs], np.float64)
    pot = np.array([r["pot_bb"] for r in recs], np.float64)
    spr = np.array([r["stack_bb"] for r in recs], np.float64) / pot
    two = np.repeat(spr[:, None], 2, axis=1)
    m, unit = money_inputs(prices, two)
    types = ["limped", "srp", "3bet", "4bet"]
    return dict(
        game=np.array([r["_game"] for r in recs]), leaf=np.array([f"{r['_game']}/{r['job']}" for r in recs]),
        range=(rng / np.maximum(rng.max(axis=2, keepdims=True), 1e-12)).astype(np.float32), share=share, solved=y.astype(np.float64),
        money=np.nan_to_num(money), w=w.astype(np.float64) * ok, prices=prices, pot=pot, spr=two, m=m, unit=unit,
        kind=np.eye(4, dtype=np.float32)[[types.index(r["pot_type"]) for r in recs]])


def limits_of(d):
    """Smallest and largest gain, risk, bounty and stack / pot of the training flops (0 always inside the first three)."""
    lo, hi = d["m"].min((0, 1)), d["m"].max((0, 1))
    return [[float(min(a, 0)), float(max(b, 0))] for a, b in zip(lo, hi)] + [[float(d["spr"].min()), float(d["spr"].max())]]


def counted(d, floor):
    """Each hand's weight in the loss: as if at least `floor` of every hand in a range were played."""
    return d["w"] * np.where(d["range"] > 0, np.maximum(1, floor / np.maximum(d["range"], 1e-9)), 1)


def tensors(d, limits=None, device="cpu", floor=0.0):
    """The net's inputs and its target, two rows per flop (one per player). What lies outside `limits` is read as
    the nearest of them, as in leaf_icm.rs."""
    import torch
    n = len(d["pot"])
    t = lambda a: torch.tensor(np.asarray(a, np.float32), device=device)
    other = lambda a: a[:, ::-1].copy()
    flat = lambda a: a.reshape((2 * n,) + a.shape[2:])
    seat = np.tile([0.0, 1.0], n)[:, None]
    spr = flat(d["spr"])[:, None]
    adds, seen = d["m"], spr
    if limits is not None:
        lo, hi = np.array(limits).T
        adds, seen = np.clip(adds, lo[:3], hi[:3]), np.clip(spr, lo[3], hi[3])
    m = np.concatenate([flat(adds), flat(other(adds))], axis=1)
    table = np.concatenate([np.log(seen), K / (K + seen), seat, np.repeat(d["kind"], 2, axis=0), np.tanh(m)], axis=1)
    target = (d["money"] - formula(d["solved"], d["prices"], d["spr"])) / d["unit"][..., None]
    pot, stacks = branches(d["share"], d["prices"], d["spr"])
    return dict(gap=t(flat((stacks - pot) / d["unit"][..., None])), allin=t(K / (K + spr)),
                own=t(np.stack([flat(d["range"]), flat(d["share"]) - 0.5], -1)), their=t(np.stack([flat(other(d["range"])), flat(other(d["share"])) - 0.5], -1)),
                table=t(table), m=t(m), target=t(flat(target) * (flat(d["w"]) > 0)), w=t(flat(d["w"])),
                count=t(flat(counted(d, floor))))


def make_net(width=64, pool=24, act="silu"):
    """A hand's correction, in pots of what the pot is worth (`unit`)."""
    import torch
    L, R, S = torch.nn.Linear, dict(silu=torch.nn.SiLU, relu=torch.nn.ReLU)[act], torch.nn.Sequential

    class MoneyNet(torch.nn.Module):
        def __init__(self):
            super().__init__()
            c = torch.tensor(class_inputs())
            pair, suited = c[:, 2], c[:, 3]
            self.register_buffer("cards", c)
            self.register_buffer("combos", (6 * pair + 4 * suited + 12 * (1 - pair) * (1 - suited)) / 12)
            self.hand = S(L(8, width), R(), L(width, pool))
            self.head = S(L(8 + 2 * pool + 13, width), R(), L(width, width), R(), L(width, 7))
            with torch.no_grad():
                self.head[-1].weight *= 0.1
                self.head[-1].bias.zero_()

        def pooled(self, r):
            x = torch.cat([r, self.cards.expand(len(r), -1, -1)], -1)
            w = r[..., :1] * self.combos[None, :, None]
            return x, (self.hand(x) * w).sum(1) / w.sum(1).clamp_min(1e-6)

        def forward(self, t):
            x, a = self.pooled(t["own"])
            _, b = self.pooled(t["their"])
            ctx = torch.cat([a, b, t["table"]], -1)[:, None].expand(-1, NC, -1)
            out = self.head(torch.cat([x, ctx], -1))
            w = t["allin"]
            more = torch.sigmoid(torch.logit(w) + out[..., 6]) - w
            return (out[..., :6] * t["m"][:, None]).sum(-1) + more * t["gap"]

    return MoneyNet()


def loss_of(pred, t):
    """Every hand by what it counts, and the average of the whole range next to it."""
    d = pred - t["target"]
    mass = t["w"].sum(1).clamp_min(1e-6)
    return ((t["count"] * d ** 2).sum(1) / t["count"].sum(1).clamp_min(1e-6)).mean() + 3 * (((t["w"] * d).sum(1) / mass) ** 2).mean()


def train_one(d, seed, steps, held, log=print, shape=(), floor=0.0):
    """One net; stops at its best on the held-out training games."""
    import torch
    torch.manual_seed(seed)
    t = tensors(d, floor=floor)
    row_held = np.repeat(np.isin(d["game"], list(held)), 2)
    tr, va = torch.tensor(np.nonzero(~row_held)[0]), torch.tensor(np.nonzero(row_held)[0])
    part = lambda i: {k: v[i] for k, v in t.items()}
    net = make_net(*shape)
    opt = torch.optim.AdamW(net.parameters(), lr=2e-3, weight_decay=1e-2)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, steps, 2e-5)
    best, state = float("inf"), None
    val = part(va)
    for step in range(steps + 1):
        if step % 100 == 0:
            with torch.no_grad():
                v = float(loss_of(net(val), val))
            if v < best:
                best, state = v, copy.deepcopy(net.state_dict())
        if step == steps:
            break
        b = part(tr[torch.randint(len(tr), (128,))])
        loss = loss_of(net(b), b)
        opt.zero_grad()
        loss.backward()
        opt.step()
        sched.step()
    net.load_state_dict(state)
    zero = float(loss_of(torch.zeros_like(val["target"]), val))
    log(f"net {seed}: left on {len(held)} held-out training games {best / zero:.2f} of the formula's squared error (noise included)")
    return net.eval()


def correction(nets, d, limits=None):
    """The nets' mean correction in bb, (flops, 2, 169). A hand stays between the worst and the best that can happen to it."""
    import torch
    t = tensors(d, limits)
    with torch.no_grad():
        out = sum(n(t) for n in nets) / len(nets)
    out = out.double().numpy().reshape(-1, 2, NC) * d["unit"][..., None]
    worth = formula(d["share"], d["prices"], d["spr"])
    lo = d["prices"][..., [1, 3]].min(-1)[..., None] - worth
    hi = d["prices"][..., [0, 2]].max(-1)[..., None] - worth
    return np.clip(out, np.minimum(lo, 0), np.maximum(hi, 0))


def export(saved, path, note):
    """The nets as leaf_icm.rs reads them: a JSON header, then every layer's weights (input by input) and biases."""
    import struct
    if saved["shape"][2] != "relu":
        sys.exit("leaf_icm.rs runs relu nets only")
    shapes, data = [], []
    for state in saved["nets"]:
        shape = {}
        for part in ("hand", "head"):
            ws = sorted((k for k in state if k.startswith(part + ".") and k.endswith(".weight")), key=lambda k: int(k.split(".")[1]))
            shape[part] = [state[ws[0]].shape[1]] + [state[k].shape[0] for k in ws]
            for k in ws:
                data += [state[k].numpy().T, state[k.replace("weight", "bias")].numpy()]
        shapes.append(shape)
    head = json.dumps({"payout_nets": shapes, "limits": saved["limits"], "note": note}).encode()
    with open(path, "wb") as f:
        f.write(b"GTOLEAF1" + struct.pack("<I", len(head)) + head)
        for a in data:
            f.write(np.ascontiguousarray(a, "<f4").tobytes())


def bounty_kind(game):
    return next((k for k in ("mystery", "pko", "ko") if k in game.split("-")), "none")


def held_out(nets, held, d):
    """Each game's correction from the nets that never saw it, and which flops have one."""
    fix, seen = np.zeros(d["share"].shape), np.zeros(len(d["pot"]))
    for n, games in zip(nets, held):
        i = np.isin(d["game"], list(games))
        if i.any():
            fix[i] += correction([n], {k: v[i] for k, v in d.items()})
            seen[i] += 1
    return fix / np.maximum(seen, 1)[:, None, None], seen > 0


def report(d, fix, by=None):
    """Formula and formula + correction, on the solved and on the leaf net's chip share."""
    by = d["game"] if by is None else by
    pot = d["pot"][:, None, None]
    fs, fn = formula(d["solved"], d["prices"], d["spr"]), formula(d["share"], d["prices"], d["spr"])
    models = {"formula": fs, "corrected": fs + fix, "formula + Leafnet": fn, "corrected + Leafnet": fn + fix}
    leaves = {}
    for i, l in enumerate(d["leaf"]):
        leaves.setdefault(l, []).append(i)
    leaves = {l: i for l, i in leaves.items() if len(i) > 1}
    if not leaves:
        return "every pot has one flop only: nothing to measure"
    group = {l: by[i[0]] for l, i in leaves.items()}
    rng = np.random.default_rng(1)
    lines = ["| | pots | " + " | ".join(f"{m}: range / hand" for m in models) + " |", "|---|---|" + "---|" * len(models)]
    err = {}
    for m, v in models.items():
        e = (v - d["money"]) / pot
        for l, i in leaves.items():
            a = (d["w"][i] * e[i]).sum(2) / np.maximum(d["w"][i].sum(2), 1e-9)
            u = pair_products(e[i], d["w"][i])
            W = np.where(np.isfinite(u), d["w"][i].sum(0), 0)
            err[m, l] = (pair_products(a, np.ones_like(a)).mean(), (W * np.nan_to_num(u)).sum() / max(W.sum(), 1e-9))
    names = [("all", list(leaves))] + [(g, [l for l in leaves if group[l] == g]) for g in sorted(set(group.values()))]
    for name, ls in names:
        cells = []
        for m in models:
            r, h = [err[m, l][0] for l in ls], [err[m, l][1] for l in ls]
            text = f"{root(np.mean(r)):.2f} / {root(np.mean(h)):.2f}"
            if name == "all":
                lo, hi = draw(r, rng)
                text = f"{root(np.mean(r)):.2f} ({root(lo):.2f} to {root(hi):.2f}) / {root(np.mean(h)):.2f}"
            cells.append(text)
        lines.append(f"| {name} | {len(ls)} | " + " | ".join(cells) + " |")
    return "\n".join(lines)


def by_play(d, fix):
    """The error of a hand by how much of it is in the range (its most played hand is 1), every combo alike, and
    how far too high (+) or too low the values are on average."""
    pot = d["pot"][:, None, None]
    base = (formula(d["solved"], d["prices"], d["spr"]) - d["money"]) / pot
    combos = np.where(d["range"] > 0, d["w"] / np.maximum(d["range"], 1e-9), 0)
    combos /= np.maximum(combos.max(2, keepdims=True), 1e-9)
    pots = {}
    for i, l in enumerate(d["leaf"]):
        pots.setdefault(l, []).append(i)
    lines = ["| in the range | hands | formula | corrected | formula, on average | corrected, on average |", "|---|---|---|---|---|---|"]
    for lo, hi in ((0, 0.01), (0.01, 0.1), (0.1, 0.5), (0.5, 1)):
        w = combos * ((d["range"] > lo) & (d["range"] <= hi))
        cells = []
        for e in (base, base + fix / pot):
            top = low = 0.0
            for i in (i for i in pots.values() if len(i) > 1):
                u = pair_products(e[i], w[i])
                W = np.where(np.isfinite(u), w[i].sum(0), 0)
                top, low = top + (W * np.nan_to_num(u)).sum(), low + W.sum()
            cells.append((root(top / max(low, 1e-9)), 100 * (w * e).sum() / max(w.sum(), 1e-9)))
        lines.append(f"| {lo:g} to {hi:g} | {int((w > 0).sum())} | {cells[0][0]:.2f} | {cells[1][0]:.2f} | {cells[0][1]:+.2f} | {cells[1][1]:+.2f} |")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=["train", "score", "export"])
    ap.add_argument("--train", nargs="*", default=[])
    ap.add_argument("--test", nargs="*", default=[])
    ap.add_argument("--net", default=os.path.join(ROOT, "cache", "leaf_net_v4.bin"))
    ap.add_argument("--solve-cli")
    ap.add_argument("--steps", type=int, default=4000)
    ap.add_argument("--nets", type=int, default=5, help="nets to average, each with other held-out games")
    ap.add_argument("--width", type=int, default=64)
    ap.add_argument("--act", choices=["silu", "relu"], default="relu", help="the solver reads relu nets only")
    ap.add_argument("--floor", type=float, default=0.2, help="how much of a hand counts at least, as in Leafnet v4")
    ap.add_argument("--games", type=int, help="train on the first N games only (is more data worth it?)")
    ap.add_argument("--out", default="money.pt")
    ap.add_argument("--nets-file", default="money.pt", help="what `score` and `export` read")
    ap.add_argument("--note", default="", help="kept in the exported file's header")
    args = ap.parse_args()
    import torch
    folders = lambda ds: sorted(x for d in ds for x in (glob.glob(d) or [d]) if os.path.isdir(x))
    if args.what == "export":
        return export(torch.load(args.nets_file), args.out, args.note)
    from validate import default_cli
    shape = (args.width, 24, args.act)
    cli = args.solve_cli or default_cli()
    if args.what == "train":
        dirs = folders(args.train)[:args.games]
        d = load(dirs, cli, args.net)
        games = sorted(set(d["game"]))
        print(f"{len(d['pot'])} flops of {len(set(d['leaf']))} pots in {len(games)} games")
        order = np.random.default_rng(0).permutation(games)
        held = [set(order[i::args.nets]) for i in range(args.nets)] if len(games) >= args.nets else [set(order[:1])] * args.nets
        nets = [train_one(d, s, args.steps, held[s], shape=shape, floor=args.floor) for s in range(args.nets)]
        limits = limits_of(d)
        torch.save(dict(nets=[n.state_dict() for n in nets], shape=shape, limits=limits), args.out)
        fix, seen = held_out(nets, held, d)
        part = {k: v[seen] for k, v in d.items()}
        print("\n% of the pot, each training game by the net that did not see it (a whole range / one hand)\n")
        print(report(part, fix[seen], np.array([bounty_kind(g) for g in part["game"]])))
        print("\nand one hand by how much of it is played\n")
        print(by_play(part, fix[seen]))
    else:
        saved = torch.load(args.nets_file)
        nets, limits = [], saved["limits"]
        for state in saved["nets"]:
            n = make_net(*saved["shape"])
            n.load_state_dict(state)
            nets.append(n.eval())
    if args.test:
        t = load(folders(args.test), cli, args.net)
        print("\n% of the pot, on games never trained on (a whole range / one hand)\n")
        print(report(t, correction(nets, t, limits)))
        print("\nand one hand by how much of it is played\n")
        print(by_play(t, correction(nets, t, limits)))
        print("\nand with one net instead of the mean of all\n")
        print(report(t, correction(nets[:1], t, limits)).split("\n| ft")[0])


if __name__ == "__main__":
    main()
