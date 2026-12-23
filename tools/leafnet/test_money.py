"""python -m unittest tools/leafnet/test_money.py (the training test needs torch)"""

import os
import sys
import unittest

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import money  # noqa: E402

NC = 169


def made_up(games, seed, truth):
    """Pots with made-up ranges and prices whose money value is the formula plus `truth`."""
    r = np.random.default_rng(seed)
    n = games * 8
    pot = np.repeat(r.uniform(4, 20, n), 2)
    spr = np.repeat(np.repeat(r.uniform(0.6, 5, n), 2)[:, None], 2, axis=1)
    m = np.repeat(np.stack([r.uniform(-0.2, 0, (n, 2)), r.uniform(0, 0.3, (n, 2)), r.uniform(0, 2, (n, 2))], -1), 2, axis=0)
    d = np.repeat(pot[:, None], 2, axis=1) * 0.98
    w0, l0 = d / 2, -d / 2
    before = w0 + (1 + m[..., 0]) * d * spr * 0.999
    prices = np.stack([w0, l0, before + (m[..., 2] + 0.001 * spr * (1 + m[..., 0])) * d, l0 - (1 + m[..., 1]) * d * spr, before], -1)
    got, unit = money.money_inputs(prices, spr)
    np.testing.assert_allclose(got, m, atol=1e-9)
    rng = np.repeat(r.random((n, 2, NC)), 2, axis=0).astype(np.float32)
    share = np.repeat(r.uniform(0.1, 0.9, (n, 2, NC)), 2, axis=0)
    solved = share + 0.1 * r.standard_normal(share.shape)
    out = dict(game=np.repeat([f"g{i}" for i in range(games)], 16), leaf=np.repeat([f"p{i}" for i in range(n)], 2), range=rng, share=share,
               solved=solved, w=rng.astype(np.float64), prices=prices, pot=pot, spr=spr, m=m, unit=unit,
               kind=np.eye(4, dtype=np.float32)[r.integers(0, 4, n)].repeat(2, axis=0))
    out["money"] = money.formula(solved, prices, spr) + (truth(m, share) + 0.02 * r.standard_normal(share.shape)) * d[..., None]
    return out


class Money(unittest.TestCase):
    def test_chips_are_left_alone(self):
        share = np.linspace(0, 1, NC)[None]
        spr = np.array([2.0])
        pot = 5.0
        prices = pot * np.array([[0.5, -0.5, 2.5, -2.5, 0.5 + 0.999 * 2]])
        np.testing.assert_allclose(money.formula(share, prices, spr), pot * (share - 0.5), atol=1e-12)
        np.testing.assert_allclose(money.money_inputs(prices, spr)[0], 0, atol=1e-12)

    def test_hardly_played_hands_count(self):
        d = made_up(4, 3, lambda m, s: 0.05 * m[..., 2:] * s)
        d["range"][:, :, 0], d["range"][:, :, 1] = 0.001, 0
        d["w"] = d["range"].astype(np.float64)
        count = money.counted(d, 0.2)
        np.testing.assert_allclose(count[:, :, 0], 0.2, rtol=1e-5)
        self.assertEqual(count[:, :, 1].max(), 0)
        np.testing.assert_allclose(count[d["range"] > 0.2], d["w"][d["range"] > 0.2])
        np.testing.assert_allclose(money.counted(d, 0), d["w"])
        # a value 3% of the pot too high shows as that in every row of the table
        d["money"] = money.formula(d["solved"], d["prices"], d["spr"])
        rows = money.by_play(d, np.repeat(0.03 * d["pot"], 2 * NC).reshape(d["share"].shape)).split("\n")[2:]
        self.assertEqual(len(rows), 4)
        for row in rows:
            cells = [c.strip() for c in row.split("|")[1:-1]]
            self.assertEqual(cells[2:], ["0.00", "3.00", "+0.00", "+3.00"], row)

    def test_it_learns_a_correction(self):
        try:
            import torch  # noqa: F401
        except ImportError:
            self.skipTest("needs torch")
        truth = lambda m, s: 0.05 * m[..., 2:] * s
        d = made_up(12, 1, truth)
        net = money.train_one(d, 0, 400, {"g0", "g1"}, log=lambda _: None)
        t = made_up(4, 2, truth)
        fix = money.correction([net], t) / t["unit"][..., None]
        want = truth(t["m"], t["share"])
        self.assertLess(np.abs(fix - want).mean(), 0.35 * np.abs(want).mean())
        # what it learned is worth nothing in a game for chips
        pot, spr = t["pot"][:, None], t["spr"]
        t["prices"] = np.stack([pot / 2 + 0 * spr, -pot / 2 + 0 * spr, pot / 2 + pot * spr, -pot / 2 - pot * spr, pot / 2 + 0.999 * pot * spr], -1)
        t["m"], t["unit"] = money.money_inputs(t["prices"], spr)
        self.assertLess(np.abs(money.correction([net], t)).max(), 1e-5)
        self.assertIn("corrected", money.report(d, money.correction([net], d)))


if __name__ == "__main__":
    unittest.main()
