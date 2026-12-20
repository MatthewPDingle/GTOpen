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
    the flop: its three ranks / 12 (highest first), paired, three of a kind, one suit, two suits   7
    the hand on the flop: high card pairs a flop card, low card does, share of the flop's
    cards above the high card, above the low card                                           4
    it makes three of a kind or better with a pair on the flop                              1
    most ranks of hand and flop together inside one straight (five ranks in a row, ace high
    or low) that uses a card of the hand, / 5: 1 is a made straight, 0.8 a draw             1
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

N_FEATURES = 51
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


def features(eq, mass, meta, board, suits):
    """The teacher's inputs for every class of every seat: [n, 3, 169, N_FEATURES]. `meta` is [n, 10],
    `board` [n, 3] the flop's ranks highest first, `suits` [n] how many suits it has (pool3.arrays).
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
    out[..., 38:51] = flop_features(board, suits)[:, None, :, :]
    return out


N_FLOP = 13       # flop_features
N_LUCK = 25       # luck_features
LUCK_FEATURES = ("class: high rank / 12, low rank / 12, suited, pair, rank gap / 12; seat one-hot; pot type "
                 "one-hot (limped, srp, 3bet, 4bet); the thirteen flop inputs of the teacher")


def flop_features(board, suits):
    """[n, 169, 13]: the seven inputs that describe the flop and the six that describe each class on it
    (the last 13 of the teacher's inputs). `board` [n, 3] ranks highest first, `suits` [n] suits on it."""
    b = np.asarray(board, np.float32)
    n = len(b)
    distinct = (b[:, 0] != b[:, 1]).astype(np.int8) + (b[:, 1] != b[:, 2]) + 1
    flop = np.concatenate([b / 12, (distinct == 2)[:, None], (distinct == 1)[:, None],
                           (np.asarray(suits) == 1)[:, None], (np.asarray(suits) == 2)[:, None]], axis=1)
    out = np.zeros((n, NC, N_FLOP), np.float32)
    out[..., 0:7] = flop.astype(np.float32)[:, None, :]
    hi, lo = _PARTS[None, :, 0], _PARTS[None, :, 1]  # [1, 169]
    out[..., 7] = (hi[:, :, None] == b[:, None, :]).any(axis=2)
    out[..., 8] = (lo[:, :, None] == b[:, None, :]).any(axis=2)
    out[..., 9] = (b[:, None, :] > hi[:, :, None]).mean(axis=2)
    out[..., 10] = (b[:, None, :] > lo[:, :, None]).mean(axis=2)
    pair_rank = np.where(b[:, 0] == b[:, 1], b[:, 0], np.where(b[:, 1] == b[:, 2], b[:, 1], -1.0))  # [n]
    out[..., 11] = (hi == pair_rank[:, None]) | (lo == pair_rank[:, None])
    out[..., 12] = straightness(np.asarray(board, np.int64))
    return out


def luck_features(board, suits, kind):
    """The inputs of the flop-luck model for every class of every seat: [n, 3, 169, N_LUCK]. They hold
    nothing about the ranges: the class, the seat, the pot type (`kind` [n], an index into the pot types)
    and the flop. What a hand's value does from flop to flop for these alone can be averaged over every
    flop exactly, so it can be taken out of a practice flop's value (train.py)."""
    n = len(board)
    out = np.zeros((n, NP, NC, N_LUCK), np.float32)
    out[..., 0:5] = CLASS_FEATURES[None, None]
    for p in range(NP):
        out[:, p, :, 5 + p] = 1.0
    out[np.arange(n), :, :, 8 + np.asarray(kind)] = 1.0
    out[..., 12:25] = flop_features(board, suits)[:, None, :, :]
    return out


# Rank bits with the ace also below the deuce: bit 0 = ace low, bit r + 1 = rank r (0 = deuce .. 12 = ace).
_BITS = np.asarray([(1 << (r + 1)) | (1 if r == 12 else 0) for r in range(13)], np.int64)
_HAND_BITS = np.asarray([_BITS[int(h)] | _BITS[int(l)] for h, l in _PARTS[:, :2]], np.int64)
_WINDOWS = np.asarray([0b11111 << k for k in range(10)], np.int64)  # A2345 .. TJQKA
_POPCOUNT = np.asarray([bin(v).count("1") for v in range(1 << 14)], np.float32)


def straightness(board):
    """[n, 169]: the most ranks of hand and flop together inside one five-rank straight window that holds
    a card of the hand, / 5. `board` is [n, 3] ranks."""
    flop = _BITS[board[:, 0]] | _BITS[board[:, 1]] | _BITS[board[:, 2]]             # [n]
    both = flop[:, None] | _HAND_BITS[None, :]                                        # [n, 169]
    inside = _POPCOUNT[both[:, :, None] & _WINDOWS[None, None, :]]                    # [n, 169, 10]
    uses = (_HAND_BITS[:, None] & _WINDOWS[None, :]) != 0                             # [169, 10]
    return (inside * uses[None]).max(axis=2) / 5.0
