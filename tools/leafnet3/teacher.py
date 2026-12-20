"""The flop-aware teacher of the three-player leaf net.

What a hand gains or loses against a check-down on one flop follows almost entirely from how the three
ranges' equities sit on that flop: the hand's own showdown equity, where that puts it in its range, how
strong each range is on the flop and how spread out. A small net over those numbers (one row per hand)
prices flops it never saw to about 7% of the pot per hand, where check-down pricing is off by 28%.

The leaf net itself has no flop. But the teacher needs equities only, and `solve-cli datagen eq3` gives
those for any flop and ranges without solving anything. So the leaf net is trained on the teacher's values
for any number of flops (train.py), instead of on the few thousand solved ones directly, and hands outside
a range get a value too.

Rows are one hand class of one seat on one flop. Inputs (N_FEATURES):
    class: high rank / 12, low rank / 12, suited, pair, rank gap / 12                      5
    seat one-hot (flop action order)                                                        3
    the leaf's ten inputs (leafnet_io.meta_features)                                       10
    share of all combos each range holds on the flop: own, the earlier other seat, the later one   3
    the hand's showdown equity on the flop                                                  1
    the share of its own range (by combo mass) with less equity                             1
    mean equity of each range: own, earlier other, later other                              3
    spread (standard deviation) of equity within each range, same order                     3
    equity at the 10%, 50% and 90% points of each range, same order                         9
Output: solved value minus check-down value on that flop, as a fraction of the pot (pool3).
"""

import os
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "datagen"))
import leafnet_io  # noqa: E402
from pool3 import NC, NP  # noqa: E402

N_FEATURES = 38
QUANTILES = (0.1, 0.5, 0.9)
_PARTS = np.array([leafnet_io.class_parts(i) for i in range(NC)], np.float32)
CLASS_FEATURES = np.stack([_PARTS[:, 0] / 12, _PARTS[:, 1] / 12, _PARTS[:, 2],
                           (_PARTS[:, 0] == _PARTS[:, 1]).astype(np.float32),
                           (_PARTS[:, 0] - _PARTS[:, 1]) / 12], axis=1).astype(np.float32)
OTHERS = ((1, 2), (0, 2), (0, 1))


def flop_stats(eq, mass):
    """Per flop and seat, from equities eq [n, 3, 169] (nan where a class has none) and the combo mass of
    the hands each range holds, mass [n, 3, 169] (0 for a hand outside the range):
    below [n, 3, 169] the share of the seat's mass with less equity than each class (half of its own),
    mean, spread [n, 3], quantiles [n, 3, 3], width [n, 3] (mass / 1326)."""
    has = np.isfinite(eq)
    e = np.where(has, eq, 0.0).astype(np.float64)
    m = np.where(has, mass, 0.0).astype(np.float64)
    total = np.maximum(m.sum(axis=2, keepdims=True), 1e-12)
    mean = (m * e).sum(axis=2, keepdims=True) / total
    spread = np.sqrt((m * (e - mean) ** 2).sum(axis=2) / total[..., 0])
    key = np.where(has, e, np.inf)
    order = np.argsort(key, axis=2, kind="stable")
    ms = np.take_along_axis(m, order, axis=2)
    cum = np.cumsum(ms, axis=2)
    below_sorted = (cum - 0.5 * ms) / total
    below = np.empty_like(below_sorted)
    np.put_along_axis(below, order, below_sorted, axis=2)
    es = np.take_along_axis(e, order, axis=2)
    quant = np.empty(eq.shape[:2] + (len(QUANTILES),))
    share = cum / total
    for k, q in enumerate(QUANTILES):
        idx = np.minimum((share < q).sum(axis=2), NC - 1)
        quant[..., k] = np.take_along_axis(es, idx[..., None], axis=2)[..., 0]
    return (below.astype(np.float32), mean[..., 0].astype(np.float32), spread.astype(np.float32),
            quant.astype(np.float32), (total[..., 0] / 1326.0).astype(np.float32))


def features(eq, mass, meta):
    """The teacher's inputs for every class of every seat: [n, 3, 169, N_FEATURES]. `meta` is [n, 10].
    A class without an equity (blocked by the flop) gets a row all the same; mask it out."""
    n = len(eq)
    below, mean, spread, quant, width = flop_stats(eq, mass)
    out = np.zeros((n, NP, NC, N_FEATURES), np.float32)
    out[..., 0:5] = CLASS_FEATURES[None, None]
    out[..., 8:18] = meta[:, None, None, :]
    out[..., 21] = np.nan_to_num(eq)
    out[..., 22] = below
    for p in range(NP):
        seats = (p,) + OTHERS[p]
        out[:, p, :, 5 + p] = 1.0
        out[:, p, :, 18:21] = width[:, None, seats]
        out[:, p, :, 23:26] = mean[:, None, seats]
        out[:, p, :, 26:29] = spread[:, None, seats]
        out[:, p, :, 29:38] = quant[:, seats, :].reshape(n, 1, 9)
    return out
