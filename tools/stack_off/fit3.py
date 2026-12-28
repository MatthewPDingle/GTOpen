"""Fits the stack-off rate k of flops three players see to rows of
leafnet_icm_check3.

    python tools/stack_off/fit3.py ROWS.jsonl...

As fit.py does for two players: the model's value with a given k against the
value of the flops solved with the payouts, both from the CHIP share of the
same flops, so no other error is in it. Below that: what the check-down share
or the three-player net's gives in place of the solved share."""
import json, math, sys

rows = [json.loads(x) for f in sys.argv[1:] for x in open(f) if x.startswith("{")]


def average(weights, values):
    got = [(w, v) for w, v in zip(weights, values) if w > 0 and v is not None]
    total = sum(w for w, _ in got)
    return sum(w * v for w, v in got) / total if total else 0.0


def shares(r, s, source):
    """Each class's share of the pot by `source`, None where unknown."""
    pot, third = r["pot"], 1 / 3
    if source == "solved":
        return [None if c is None else c / pot + third for c in s["chips"]]
    down = [None if c is None else c / pot + third for c in s["check_down"]]
    if source == "check-down":
        return down
    return [None if d is None else d + n for d, n in zip(down, s["net"])]


def sides(source):
    for r in rows:
        ranges = [average(s["weight"], shares(r, s, source)) for s in r["sides"]]
        for p, s in enumerate(r["sides"]):
            a, b = (max(ranges[q], 1e-6) for q in s["others"])
            # who takes the pot when this seat does not
            first = a / (a + b)
            prices = [(w, first * x + (1 - first) * y) for w, x, y in s["prices"]]
            got = [(w, b, v) for w, b, v in zip(s["weight"], shares(r, s, source), s["icm"])
                   if w > 0 and b is not None and v is not None]
            yield r, p, got, prices


def model(prices, b, pot, stack, k):
    (w0, l0), (w1, l1) = prices
    w = k / (k + stack / pot) if k > 0 else 0.0
    q = (b * pot + stack) / (pot + 3 * stack)
    return (1 - w) * (l0 + b * (w0 - l0)) + w * (l1 + q * (w1 - l1))


def errors(source, k, pick=lambda r, p: True):
    square = bias = by_class = n = 0.0
    for r, p, got, prices in sides(source):
        if not pick(r, p):
            continue
        total = sum(w for w, _, _ in got)
        off = [(w / total, (model(prices, b, r["pot"], r["stack"], k) - v) / r["pot"]) for w, b, v in got]
        mean = sum(w * x for w, x in off)
        square, bias, n = square + mean * mean, bias + mean, n + 1
        by_class += sum(w * abs(x) for w, x in off)
    return (100 * math.sqrt(square / n), 100 * bias / n, 100 * by_class / n) if n else (0, 0, 0)


RATES = [0.02 * i for i in range(0, 51)]
name = lambda r: r["game"].split("/")[-1].replace(".json", "")
games = sorted({name(r) for r in rows})
print(f"{len(rows)} pots, {sum(r['flops'] for r in rows)} flops. Errors in % of the pot: root mean square of a")
print("range's average | mean of it (+ = the model is too high) | by hand class")
for source in ("solved", "check-down", "net"):
    print(f"\n== share of the pot: {source}")
    for g in games + ["ALL"] + ["first seat", "second", "last"]:
        seat = {"first seat": 0, "second": 1, "last": 2}.get(g)
        pick = lambda r, p, g=g, seat=seat: (seat == p) if seat is not None else g in ("ALL", name(r))
        cells = "  ".join("k={}: {:4.1f} {:+5.1f} {:4.1f}".format(k, *errors(source, k, pick)) for k in (0, 0.1, 0.2, 0.4))
        best = [min(RATES, key=lambda k: errors(source, k, pick)[i]) for i in (0, 2)]
        print(f"{g:14s} {cells}  best k {best[0]:.2f} / {best[1]:.2f}")
