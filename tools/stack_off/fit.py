"""Fits the stack-off rate k (icm.stack_off) to rows of leafnet_icm_check.

    python tools/stack_off/fit.py ROWS.jsonl...

For each solved flop pot: the model's value with a given k against the value
of the flops solved with the payouts (and bounties), both from the CHIP share
of the same flops, so the leaf net's own error is not in it."""
import json, sys, math
from collections import defaultdict

def model(prices, chips, pot, stack, k):
    w0, l0, w1, l1 = prices
    b = 0.5 + chips / pot
    w = k / (k + stack / pot) if k > 0 else 0.0
    q = (b * pot + stack) / (pot + 2 * stack)
    return (1 - w) * (l0 + b * (w0 - l0)) + w * (l1 + q * (w1 - l1))

# (the card's solver prints lines of its own between the rows)
rows = [json.loads(x) for f in sys.argv[1:] for x in open(f) if x.startswith("{")]
def sides(kind):
    """(game, row, seat, pairs of weight, chips, solved, prices)"""
    for r in rows:
        for s in r["sides"]:
            solved, prices = (s["icm"], s["prices"]) if kind == "with" else (s["plain"], s["plain_prices"])
            if solved is None: continue
            got = [(w, c, v) for w, c, v in zip(s["weight"], s["chips"], solved) if w > 0 and c is not None and v is not None]
            yield r, s, got, prices
def errors(kind, k, pick=lambda r: True):
    tot = n = cls = m = bias = 0.0
    for r, s, got, prices in sides(kind):
        if not pick(r): continue
        kk = k(r, s) if callable(k) else k
        W = sum(w for w, _, _ in got)
        d = [(w / W, model(prices, c, r["pot"], r["stack"], kk) - v) for w, c, v in got]
        mean = sum(w * x for w, x in d) / r["pot"]
        tot += mean ** 2; bias += mean; n += 1
        cls += sum(w * abs(x) for w, x in d) / r["pot"]
    return 100 * math.sqrt(tot / n), 100 * bias / n, 100 * cls / n
def best(kind, pick=lambda r: True):
    ks = [0.05 * i for i in range(0, 41)] + [2.5, 3, 4, 6, 10]
    return min(ks, key=lambda k: errors(kind, k, pick)[0]), min(ks, key=lambda k: errors(kind, k, pick)[2])
name = lambda r: r["game"].replace("\\", "/").split("/")[-1].replace(".gtop", "")
games = sorted({name(r) for r in rows})
print("errors in % of the pot: root mean square of a range's average | mean of it (+ = model too high) | by hand class")
for kind in ("plain", "with"):
    print(f"\n== {'payouts alone' if kind == 'plain' else 'payouts and bounties'}")
    for g in games + ["ALL"]:
        pick = (lambda r: True) if g == "ALL" else (lambda r, g=g: name(r) == g)
        cells = "  ".join(f"k={k}: {a:4.2f} {b:+5.2f} {c:4.2f}" for k in (0, 0.2, 0.4, 0.8, 1.6) for a, b, c in [errors(kind, k, pick)])
        print(f"{g:16s} {cells}  best k {best(kind, pick)[0]:.2f} / {best(kind, pick)[1]:.2f}")
print("\nper pot, with bounties: solved, model at 0.4 (range average, % of pot), best k of the pot")
for r in rows:
    line = []
    for s in r["sides"]:
        got = [(w, c, v) for w, c, v in zip(s["weight"], s["chips"], s["icm"]) if w > 0 and c is not None and v is not None]
        W = sum(w for w, _, _ in got)
        v = 100 * sum(w * x for w, _, x in got) / W / r["pot"]
        m = 100 * sum(w * model(s["prices"], c, r["pot"], r["stack"], 0.4) for w, c, _ in got) / W / r["pot"]
        c = 100 * sum(w * x for w, x, _ in got) / W / r["pot"]
        line.append(f"{s['seat']:>4} chips {c:+6.1f} solved {v:+6.1f} model {m:+6.1f}")
    print(f"{name(r):16s} {' '.join(r['line'])[:44]:44s} spr {r['stack']/r['pot']:4.1f} {' | '.join(line)}  k {best('with', lambda x, r=r: x is r)[0]:.2f}")
