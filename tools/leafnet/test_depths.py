"""python -m unittest tools/leafnet/test_depths.py (numpy only)"""

import os
import sys
import unittest

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import depths  # noqa: E402


class PairProducts(unittest.TestCase):
    def test_noise_does_not_count_as_error(self):
        r = np.random.default_rng(1)
        true = np.concatenate([np.zeros(500), np.full(500, 0.02)])
        got = np.mean([depths.pair_products(true + 0.05 * r.standard_normal((15, 1000)), np.ones((15, 1000)))
                       for _ in range(40)], axis=0)
        self.assertLess(abs(got[:500].mean()), 2e-5)
        self.assertLess(abs(got[500:].mean() - 0.0004), 2e-5)

    def test_it_is_the_pair_average_with_weights(self):
        r = np.random.default_rng(2)
        d, w = r.standard_normal((6, 3)), r.random((6, 3))
        w[:5, 2] = 0                                        # one flop only: nothing to pair
        got = depths.pair_products(d, w)
        for k in range(2):
            up = sum(w[f, k] * w[g, k] * d[f, k] * d[g, k] for f in range(6) for g in range(6) if f != g)
            lo = sum(w[f, k] * w[g, k] for f in range(6) for g in range(6) if f != g)
            self.assertAlmostEqual(got[k], up / lo)
        self.assertTrue(np.isnan(got[2]))

    def test_leaf_errors(self):
        d = np.zeros((4, 2, 169))
        d[:, 0] = 0.01
        d[:, 1, :13] = -0.03
        w = np.ones_like(d)
        hands, rng, mean = depths.leaf_errors(d, w)
        self.assertAlmostEqual(hands[0], 1e-4)
        self.assertAlmostEqual(hands[1], 13 * 9e-4 / 169)
        self.assertAlmostEqual(rng[0], 1e-4)
        self.assertAlmostEqual(mean[1], -0.03 * 13 / 169)

    def test_every_hand_is_of_one_kind(self):
        self.assertTrue((sum(k.astype(int) for k in depths.kinds_of_hand().values()) == 1).all())


if __name__ == "__main__":
    unittest.main()
