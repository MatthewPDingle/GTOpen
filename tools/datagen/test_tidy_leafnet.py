"""python tools/datagen/test_tidy_leafnet.py (numpy only)."""
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import leafnet_io
from tidy_leafnet import tidy


class Tidy(unittest.TestCase):
    def test_payout_parts_have_no_normalizers_and_share_one_gpu_width(self):
        src = Path(__file__).resolve().parents[2] / "cache/leaf_net_icm_v1.bin"
        with tempfile.TemporaryDirectory() as folder:
            compact, unequal = Path(folder) / "compact", Path(folder) / "unequal"
            tidy(src, compact)
            self.assertEqual(compact.read_bytes(), src.read_bytes())
            header, parts = leafnet_io.read_members(src, payout_parts=True)
            self.assertEqual(len(parts), 2 * len(header["payout_nets"]))
            # Make one hidden unit of the first hand unread.
            weights = parts[0][0]
            weights[1] = weights[1].copy()
            weights[1][0, :] = 0
            leafnet_io._write(unequal, header, parts)
            with self.assertRaisesRegex(ValueError, "unequal hidden widths"):
                tidy(unequal, compact)
            self.assertEqual(compact.read_bytes(), src.read_bytes())

    def test_constant_net_keeps_nonempty_layers(self):
        with tempfile.TemporaryDirectory() as folder:
            src, dst = Path(folder) / "raw", Path(folder) / "compact"
            b = [np.zeros(3), np.zeros(4), np.array([0.75])]
            for cut in (0, 1, 2):
                w = [np.ones((2, 3)), np.ones((3, 4)), np.ones((4, 1))]
                w[cut].fill(0)
                leafnet_io.write(src, w, b, np.zeros(2), np.ones(2))
                tidy(src, dst)
                header, *net = leafnet_io.read(dst)
                self.assertEqual(header["sizes"], [2, 1, 1, 1])
                np.testing.assert_array_equal(leafnet_io.forward(*net, [[3, 4]]), [[0.75]])

    def test_dead_units_in_both_directions_and_a_constant(self):
        # Unit 1 of layer one is always zero. Only on the second pass does
        # its reader disappear. Unit 2 has no reader after the first pass.
        tiny = np.finfo(np.float32).tiny
        w = [np.array([[2, tiny / 2, 1, 0], [tiny, 0, 0, 0]]),
             np.diag([1, 1, 1, 1]), np.array([[1], [1], [-tiny / 2], [1]])]
        b = [np.array([0, -tiny / 2, 0, 3]), np.zeros(4), np.array([0.5])]
        mu, sd = np.array([0, 1]), np.array([1, 2])
        with tempfile.TemporaryDirectory() as folder:
            src, dst = Path(folder) / "raw", Path(folder) / "compact"
            leafnet_io.write(src, w, b, mu, sd, {"note": "kept"})
            tidy(src, dst)
            header, weights, biases, mean, scale = leafnet_io.read(dst)
            self.assertEqual(header["sizes"], [2, 2, 2, 1])
            self.assertNotIn("ensemble", header)
            self.assertEqual(header["note"], "kept")
            np.testing.assert_array_equal(weights[0], [[2, 0], [tiny, 0]])
            np.testing.assert_array_equal(biases[0], [0, 3])
            np.testing.assert_array_equal(mean, mu)
            np.testing.assert_array_equal(scale, sd)
            x = np.array([[1, 2], [-3, 0]], np.float32)
            for path in (src, dst):
                np.testing.assert_array_equal(leafnet_io.forward(*leafnet_io.read(path)[1:], x), [[5.5], [3.5]])

    def test_each_member_has_its_own_sizes(self):
        tiny = np.finfo(np.float32).tiny

        def member(row, mu_val):
            return (
                [np.array([row]), np.ones((2, 1))],
                [np.zeros(2), np.ones(1)],
                np.array([mu_val], dtype=np.float32),
                np.ones(1, dtype=np.float32),
            )

        with tempfile.TemporaryDirectory() as folder:
            src, dst, again = [Path(folder) / name for name in ("raw", "compact", "again")]
            leafnet_io.write_ensemble(
                src, [member([0, 1], -tiny / 2), member([2, 1], tiny)], {"players": 3}
            )
            tidy(src, dst)
            header, members = leafnet_io.read_members(dst)
            self.assertEqual(header["players"], 3)
            self.assertEqual(header["sizes"], [1, 1, 1])
            self.assertEqual(header["ensemble"], [[1, 1, 1], [1, 2, 1]])
            self.assertEqual(members[0][2][0].tobytes(), np.float32(0).tobytes())
            self.assertEqual(members[1][2][0], tiny)
            np.testing.assert_array_equal(leafnet_io.forward_members(members, [[2]]), [[5]])
            tidy(dst, again)
            self.assertEqual(again.read_bytes(), dst.read_bytes())


if __name__ == "__main__":
    unittest.main()
