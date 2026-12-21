#!/usr/bin/env python3
"""The three-player leaf net's tools (no solver, no network).

    python -m pytest tools/leafnet3/test_leafnet3.py
"""

import itertools
import json
import os
import sys
import tempfile
import unittest

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "datagen"))
import leafnet_io  # noqa: E402
import pool3       # noqa: E402
import practice    # noqa: E402
import real        # noqa: E402
import teacher     # noqa: E402
import train       # noqa: E402
from pool3 import NC, NP  # noqa: E402

RANKS = pool3.RANKS


def class_of(name):
    for i in range(NC):
        hi, lo, suited = leafnet_io.class_parts(i)
        if RANKS[hi] + RANKS[lo] + ("" if hi == lo else "s" if suited else "o") == name:
            return i
    raise KeyError(name)


def record(r, solved=True, board="KcQd3c"):
    """A made-up flop in the pool's layout: random ranges, equities and (solved) values."""
    rng = np.round((r.random((NP, NC)) < 0.4) * r.random((NP, NC)), 3)
    rng[:, 0] = 1.0
    live = pool3.live_share(*pool3.cards_of([board]))[0] * pool3.COMBOS
    rec = {"job": int(r.integers(1, 50)), "index": int(r.integers(0, 10)), "board": board, "pot_type": "srp",
           "pot_bb": 6.5, "stack_bb": 97.0, "rake_pct": 0.05, "rake_cap_bb": 3.0, "range": rng.tolist(),
           "reach": (rng * live).tolist(),
           "eq": [[float(v) if live[c] > 0 else None for c, v in enumerate(seat)] for seat in r.random((NP, NC))]}
    if solved:
        rec["value"] = [[float(v) if rng[p, c] > 0 and live[c] > 0 else None for c, v in enumerate(seat)]
                        for p, seat in enumerate(r.random((NP, NC)))]
    return rec


class Pool(unittest.TestCase):
    def test_live_share_counts_the_combos_a_flop_leaves(self):
        deck = [r + s for r in RANKS for s in "cdhs"]
        for board in ("KcQd3c", "AsAd7h", "9h8h7h", "2c2d2h"):
            got = pool3.live_share(*pool3.cards_of([board]))[0]
            dead = {board[0:2], board[2:4], board[4:6]}
            for name in ("AA", "22", "AKs", "AKo", "KQo", "KQs", "98s", "72o", "K3o"):
                hi, lo = name[0], name[1]
                combos = [(a, b) for a, b in itertools.combinations(deck, 2)
                          if {a[0], b[0]} == {hi, lo} and (hi != lo or a[0] == b[0] == hi)
                          and (len(name) == 2 or (a[1] == b[1]) == (name[2] == "s"))]
                left = [c for c in combos if not dead & set(c)]
                self.assertAlmostEqual(got[class_of(name)], len(left) / len(combos), places=6, msg=f"{name} {board}")

    def test_all_flops(self):
        ranks, suits = pool3.all_flops()
        self.assertEqual(ranks.shape, (22100, 3))
        self.assertTrue((ranks[:, 0] >= ranks[:, 1]).all() and (ranks[:, 1] >= ranks[:, 2]).all())
        # A two-card hand misses a random flop with chance C(50,3) / C(52,3).
        np.testing.assert_allclose(pool3.live_share(ranks, suits).mean(axis=0), 19600 / 22100, rtol=1e-6)

    def test_target_is_value_less_the_check_down(self):
        r = np.random.default_rng(0)
        rec = record(r)
        d = pool3.arrays([rec])
        keep = 1 - pool3.rake_share(6.5, 0.05, 3.0)
        p, c = 1, int(np.flatnonzero(d["mask"][0, 1])[0])
        self.assertAlmostEqual(float(d["y"][0, p, c]), rec["value"][p][c] - rec["eq"][p][c] * keep, places=6)
        self.assertEqual(d["x"].shape, (1, pool3.N_INPUTS))
        self.assertEqual(list(d["board"][0]), [RANKS.index("K"), RANKS.index("Q"), RANKS.index("3")])
        self.assertEqual(int(d["suits"][0]), 2)

    def test_tokens_are_not_in_the_range(self):
        r = np.random.default_rng(1)
        line = pool3.with_tokens(record(r))
        self.assertTrue(all(w > 0 for seat in line["range"] for w in seat))
        line["reach"], line["eq"] = record(r)["reach"], record(r, solved=False)["eq"]
        d = pool3.arrays([line])
        self.assertTrue(((d["x"][0, :NP * NC] == 0) == (np.asarray(line["range"]).reshape(-1) <= pool3.TOKEN_MAX)).all())
        self.assertEqual(float(d["mask"].sum()), 0.0)

    def test_a_half_written_last_line_is_skipped(self):
        r = np.random.default_rng(2)
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "practice-0.jsonl")
            import json
            with open(path, "w", encoding="utf-8") as f:
                f.write(json.dumps(record(r, solved=False)) + "\n" + json.dumps(record(r, solved=False))[:200])
            self.assertEqual(len(pool3.read_practice([path])), 1)
            self.assertEqual(practice.whole_lines(path), 1)
            with open(path, "rb") as f:
                self.assertTrue(f.read().endswith(b"\n"))


class Teacher(unittest.TestCase):
    def test_flop_inputs(self):
        board = np.asarray([[RANKS.index(c) for c in b] for b in ("982", "543", "KK7", "QJT")])
        f = teacher.flop_features(board, np.asarray([3, 2, 3, 1]))
        straight = lambda name: [round(float(v), 1) for v in f[:, class_of(name), 12]]
        self.assertEqual(straight("JTs"), [0.8, 0.4, 0.6, 0.6])
        self.assertEqual(straight("76s"), [0.8, 1.0, 0.4, 0.6])
        self.assertEqual(straight("A2o"), [0.4, 1.0, 0.4, 0.8])   # the ace plays low
        self.assertEqual(straight("AKo"), [0.4, 0.8, 0.4, 1.0])
        self.assertEqual(float(f[2, class_of("K7o"), 11]), 1.0)    # trips with the pair on the flop
        self.assertEqual(float(f[2, class_of("22"), 11]), 0.0)
        self.assertEqual(list(f[2, 0, 3:7]), [1.0, 0.0, 0.0, 0.0])  # paired, three suits
        self.assertEqual(list(f[3, 0, 3:7]), [0.0, 0.0, 1.0, 0.0])  # one suit
        self.assertEqual(list(f[2, class_of("AKo"), 7:9]), [0.0, 1.0])  # the king pairs the flop

    def test_place_in_range_against_brute_force(self):
        r = np.random.default_rng(3)
        eq = r.random((2, NP, NC)).astype(np.float32)
        eq[0, 0, 5] = np.nan
        mass = ((r.random((2, NP, NC)) < 0.5) * r.random((2, NP, NC))).astype(np.float32)
        below, mean, spread, quant, width = teacher.flop_stats(eq, mass)
        for n, p in ((0, 0), (1, 2)):
            ok = np.isfinite(eq[n, p])
            m, e = np.where(ok, mass[n, p], 0).astype(np.float64), np.where(ok, eq[n, p], 0).astype(np.float64)
            self.assertAlmostEqual(float(mean[n, p]), float((m * e).sum() / m.sum()), places=5)
            for c in (1, 40, 100):
                want = (m[ok & (eq[n, p] < eq[n, p, c])].sum() + 0.5 * m[c]) / m.sum()
                self.assertAlmostEqual(float(below[n, p, c]), float(want), places=5)
        self.assertEqual(teacher.features(eq, mass, np.zeros((2, 10), np.float32), np.zeros((2, 3), np.int8),
                                          np.ones(2, np.int8)).shape, (2, NP, NC, teacher.N_FEATURES))


def random_net(r, sizes):
    weights = [r.standard_normal((a, b)).astype(np.float32) * 0.3 for a, b in zip(sizes, sizes[1:])]
    biases = [r.standard_normal(b).astype(np.float32) * 0.1 for b in sizes[1:]]
    return weights, biases, np.zeros(sizes[0], np.float32), np.ones(sizes[0], np.float32)


class Luck(unittest.TestCase):
    def test_taking_the_luck_out_keeps_the_average_and_removes_the_swing(self):
        """Labels that are nothing but flop luck come out as the table's value on every flop."""
        r = np.random.default_rng(4)
        members = [random_net(r, [teacher.N_LUCK, 8, 1])]
        ranks, suit_ids = pool3.all_flops()
        pick = r.choice(len(ranks), 300, replace=False)
        suits = np.asarray([len(set(row)) for row in suit_ids[pick].tolist()], np.int8)
        x = np.zeros((len(pick), pool3.N_INPUTS), np.float32)
        x[:, NP * NC + 6 + 2] = 1.0  # 3-bet pots
        lab = {"x": x, "board": ranks[pick].astype(np.int8), "suits": suits,
               "t": train.luck_values(members, ranks[pick], suits, np.full(len(pick), 2)) + 0.25}
        with tempfile.TemporaryDirectory() as tmp:
            table = train.luck_table(members)
            train.save_members(os.path.join(tmp, "luck.npz"), members, {}, table=table)
            out = train.without_luck(tmp, lab)
        np.testing.assert_allclose(out, np.broadcast_to(table[2] + 0.25, out.shape), atol=1e-5)
        # The table is the model's average over every flop, flops counted by the combos they leave.
        live = pool3.live_share(ranks, suit_ids)
        all_suits = np.asarray([len(set(row)) for row in suit_ids.tolist()], np.int8)
        u = train.luck_values(members, ranks, all_suits, np.full(len(ranks), 2))
        c = class_of("AKs")
        self.assertAlmostEqual(float(table[2, 1, c]), float((u[:, 1, c] * live[:, c]).sum() / live[:, c].sum()), places=5)


class Scores(unittest.TestCase):
    def test_distance_to_the_flop_average_is_unbiased(self):
        r = np.random.default_rng(5)
        g, k = 300, 8
        rng = ((r.random((g, NP, NC)) < 0.3) * r.random((g, NP, NC))).astype(np.float32)
        meta = np.zeros((g, 10), np.float32)
        meta[np.arange(g), 6 + r.integers(0, 4, g)] = 1
        x = np.concatenate([rng.reshape(g, -1), meta], axis=1)
        truth = 0.1 * r.standard_normal((g, NP * NC))
        off = 0.02 * r.standard_normal((g, NP * NC))
        v = {"x": np.repeat(x, k, axis=0),
             "t": (np.repeat(truth, k, axis=0) + 0.25 * r.standard_normal((g * k, NP * NC))).reshape(-1, NP, NC),
             "has": np.ones((g * k, NP, NC), bool), "live": np.ones((g * k, NC), np.float32),
             "job": np.repeat(np.arange(g) // 10, k), "index": np.repeat(np.arange(g) % 10, k)}
        order = r.permutation(g * k)
        v = {key: a[order] for key, a in v.items()}
        lookup = {x[i].tobytes(): i for i in range(g)}
        net = lambda x_: (truth + off)[[lookup[row.tobytes()] for row in x_]]
        rep = train.flop_average_scores(v, [("net", net)])
        self.assertEqual((rep["examples"], rep["flops"]), (g, g * k))
        self.assertAlmostEqual(rep["check-down"]["in range"], 0.10, delta=0.005)
        self.assertAlmostEqual(rep["net"]["in range"], 0.02, delta=0.005)
        self.assertAlmostEqual(rep["net"]["outside"], 0.02, delta=0.005)
        self.assertAlmostEqual(rep["flop to flop"], 0.25, delta=0.01)


    def test_distance_to_the_solved_flop_average_is_unbiased(self):
        # 400 spots with 3 solved flops each (one spot more with a single flop, which is left out): the
        # solved correction is a spot's own mean plus a large swing from flop to flop. A flop-blind model
        # 0.03 from the mean must read 0.03, the check-down (which predicts 0) the size of the mean, and a
        # model that follows every flop but is off by 0.03 in the mean must read 0.03 too.
        r = np.random.default_rng(11)
        g, k = 400, 3
        rng = ((r.random((g, NP, NC)) < 0.3) * r.random((g, NP, NC))).astype(np.float32)
        meta = np.zeros((g, 10), np.float32)
        meta[np.arange(g), 6 + r.integers(1, 4, g)] = 1
        x = np.concatenate([rng.reshape(g, -1), meta], axis=1)
        truth = 0.12 * r.standard_normal((g, NP, NC))
        off = 0.03 * r.standard_normal((g, NP, NC))
        swing = 0.25 * r.standard_normal((g * k, NP, NC))
        rep_ = lambda a: np.repeat(a, k, axis=0)
        held = rep_(rng > 0)
        d = {"x": rep_(x), "y": ((rep_(truth) + swing) * held).astype(np.float32), "mask": held.astype(np.float32),
             "live": np.ones((g * k, NC), np.float32), "job": np.repeat(np.arange(g), k)}
        flat = rep_(truth + off)
        aware = rep_(truth + off) + swing + 0.1 * r.standard_normal((g * k, NP, NC))
        one = {key: a[:1].copy() for key, a in d.items()}
        one["job"] = np.array([g + 7])
        d = {key: np.concatenate([a, one[key]]) for key, a in d.items()}
        order = r.permutation(g * k + 1)
        d = {key: a[order] for key, a in d.items()}
        pad = lambda a: np.concatenate([a, a[:1]])[order]
        rep = train.solved_flop_average(d, [("check-down", np.zeros_like(d["y"])), ("net", pad(flat)),
                                            ("teacher", pad(aware))], reps=200)
        self.assertEqual((rep["spots"], rep["flops"]), (g, g * k))
        self.assertAlmostEqual(rep["check-down"]["in range"], 0.12, delta=0.01)
        self.assertAlmostEqual(rep["net"]["in range"], 0.03, delta=0.01)
        self.assertAlmostEqual(rep["teacher"]["in range"], 0.03, delta=0.01)
        self.assertNotIn("limped", rep["net"])
        lo, hi = rep["95%"]["check-down"]["in range"]
        self.assertTrue(lo < 0.12 < hi)
        lo, hi = rep["minus check-down 95%"]["net"]["in range"]
        self.assertTrue(lo < -0.09 + 0.02 and hi < 0)


class RealPlan(unittest.TestCase):
    def plan(self, tmp, **change):
        plan = {"train": {"live": ["a.gtop", "b.gtop"], "online": ["c.gtop"]}, "test": {"tlive": "d.gtop"},
                "runs": [{"tag": "-nolive", "train": ["labels", "online"]}, {"tag": "-all", "train": ["live", "online"]}]}
        plan.update(change)
        path = os.path.join(tmp, "plan.json")
        with open(path, "w") as f:
            json.dump(plan, f)
        return path

    def test_a_plan_names_every_game_once(self):
        with tempfile.TemporaryDirectory() as tmp:
            plan = real.read_plan(self.plan(tmp, leaves=40))
        self.assertEqual((plan["leaves"], plan["flops"], plan["test_flops"]), (40, 4, 16))
        games = real.games_of(plan)
        self.assertEqual([g[0] for g in games], ["live_000", "live_001", "online_000", "tlive"])
        self.assertEqual([g[3] for g in games], [False, False, False, True])
        # leaf job numbers repeat from game to game, so each game draws its own flops
        self.assertEqual(len({real.seed_of(g[0]) for g in games}), len(games))

    def test_a_plan_that_cannot_work_is_refused(self):
        bad = [{"train": {"my-set": ["a.gtop"]}},                              # the name would split a file name
               {"train": {"labels": ["a.gtop"]}},                              # the pool-like set's name
               {"test": {"live": "d.gtop"}},                                   # one name, two sets
               {"runs": [{"tag": "all", "train": ["labels"]}]},                # a tag starts with -
               {"runs": [{"tag": "-a", "train": ["labels"]}, {"tag": "-a", "train": ["live"]}]},
               {"runs": [{"tag": "-a", "train": ["nowhere"]}]},
               {"runs": [{"tag": "-a", "train": []}]}]
        with tempfile.TemporaryDirectory() as tmp:
            for change in bad:
                with self.assertRaises(SystemExit, msg=str(change)):
                    real.read_plan(self.plan(tmp, **change))


class NetFile(unittest.TestCase):
    def test_a_net_file_has_a_short_name_for_a_table(self):
        self.assertEqual(train.net_name("run/leaf_net_3p.bin"), "net")
        self.assertEqual(train.net_name("run/leaf_net_3p-all.bin"), "net-all")
        self.assertEqual(train.net_name("other.bin"), "net-other")

    def test_the_net_file_reads_back(self):
        r = np.random.default_rng(6)
        members = [random_net(r, [pool3.N_INPUTS, 16, pool3.N_OUTPUTS]) + (3,) for _ in range(2)]
        x = r.random((5, pool3.N_INPUTS)).astype(np.float32)
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "leaf_net_3p.bin")
            train.write_net(path, members, {"practice_flops": 7})
            header, read = leafnet_io.read_members(path)
            got = leafnet_io.forward_members(read, x)
        self.assertEqual((header["format"], header["players"], header["practice_flops"]), ("gtopen-leaf-net-3p", 3, 7))
        np.testing.assert_allclose(got, train.forward(members, x), atol=1e-5)


if __name__ == "__main__":
    unittest.main()
