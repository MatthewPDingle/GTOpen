#!/usr/bin/env python3
"""The turn net's tools (needs torch; no solver, no network, no card).

    python tools/turnnet/test_turnnet.py
"""

import base64
import json
import os
import sys
import tempfile
import unittest

import numpy as np
import torch

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import net  # noqa: E402
import spots  # noqa: E402
import train  # noqa: E402
from spots import FULL, HANDS, HIGH, INFO, LOW, STRENGTHS  # noqa: E402


def hand(text):
    a, b = sorted((spots.card(text[:2]), spots.card(text[2:])), reverse=True)
    return a * (a - 1) // 2 + b


def cards(text):
    return [spots.card(text[i:i + 2]) for i in range(0, len(text), 2)]


def made_up(boards, seed=0):
    """Spots with random numbers in the arrays' layout."""
    r = np.random.default_rng(seed)
    n = len(boards)
    board = np.array([cards(b) for b in boards], np.uint8)
    dead = (board[:, :, None] == HIGH).any(1) | (board[:, :, None] == LOW).any(1)
    dead = np.repeat(dead[:, None], 2, 1)
    weight = np.where(dead, 0, r.integers(1, FULL + 1, (n, 2, HANDS))).astype(np.uint16)
    value = np.where(dead, np.nan, r.random((n, 2, HANDS))).astype(np.float16)
    strength = np.where(dead[..., None], 0, r.integers(0, 65536, (n, 2, HANDS, STRENGTHS))).astype(np.uint16)
    info = np.zeros(n, INFO)
    info["job"], info["index"] = np.arange(n) // 2, np.arange(n) % 2
    info["pot"], info["stack"], info["rake"], info["cap"] = 10, 40, 0.05, 1
    info["lead"] = np.arange(n) % 2 == 0
    return {"board": board, "range": weight, "value": value, "strength": strength, "info": info}


class Tables(unittest.TestCase):
    def row(self, board, text):
        return net.hand_table(torch.tensor([cards(board)], dtype=torch.uint8))[0, hand(text)].numpy()

    def test_hands_are_in_the_solvers_order(self):
        self.assertEqual((HIGH[hand("AsKd")], LOW[hand("AsKd")]), (spots.card("As"), spots.card("Kd")))
        self.assertEqual(len(HIGH), HANDS)
        self.assertEqual(hand("2d2c"), 0)

    def test_a_hand_on_a_board(self):
        set_ = self.row("Kh7d2cTs", "KsKd")
        self.assertEqual(set_[2], 1)                         # a pair
        self.assertAlmostEqual(set_[4], 1 / 3, places=5)     # one king on the board
        self.assertEqual(self.row("9h8d2c3s", "JcTc")[12], np.float32(0.8))     # open-ended: four of a run
        self.assertEqual(self.row("9h8d2c3s", "JcTc")[13], 0.5)                 # both ways
        self.assertEqual(self.row("9h8d7cKs", "JcTc")[14], 1)                   # made
        self.assertEqual(self.row("Ah3d4c5s", "2c2d")[14], 1)                   # the wheel
        self.assertEqual(self.row("9h8h2hKs", "AhTc")[31], 1)                   # the nut flush draw's blocker
        self.assertEqual(self.row("9h8h2hKs", "QhTc")[31], 0)
        self.assertEqual(self.row("9h8hAhKs", "KhTc")[31], 1)                   # the ace is on the board

    def test_suits_have_no_names(self):
        for board, text, board2, text2 in (("Kh7h2cTs", "AhQd", "Ks7s2hTd", "AsQc"), ("5c5dJcJh", "TcTs", "5d5hJdJs", "TdTc")):
            np.testing.assert_array_equal(self.row(board, text), self.row(board2, text2))


class Net(unittest.TestCase):
    def test_swapping_suits_swaps_the_values(self):
        torch.manual_seed(1)
        model = net.TurnNet(32, 2, 4).eval()
        data = made_up(["Kh7h2cTs", "9c9d4h3s"])
        swap = np.array([2, 0, 3, 1])                        # the new suit of each suit
        new = lambda c: c // 4 * 4 + swap[c % 4]
        a, b = np.maximum(new(HIGH), new(LOW)), np.minimum(new(HIGH), new(LOW))
        to = a * (a - 1) // 2 + b
        other = {k: v.copy() for k, v in data.items()}
        other["board"] = new(data["board"].astype(int)).astype(np.uint8)
        for k in ("range", "value", "strength"):
            other[k][:, :, to] = data[k]
        with torch.no_grad():
            x, y = (model(net.Spots(d, "cpu").batch(slice(None))) for d in (data, other))
        fits = torch.from_numpy(data["range"].astype(int) > 0)
        self.assertLess((x - y[:, :, torch.from_numpy(to)])[fits].abs().max(), 1e-4)

    def test_untouched_by_its_neighbours_in_the_batch(self):
        torch.manual_seed(1)
        model = net.TurnNet(32, 1, 4).eval()
        all_ = net.Spots(made_up(["Kh7h2cTs", "9c9d4h3s", "AsKsQsJs"]), "cpu")
        with torch.no_grad():
            whole, one = model(all_.batch(slice(None))), model(all_.batch(slice(1, 2)))
        self.assertLess((whole[1] - one[0]).abs().max(), 1e-4)


    def test_the_pot_is_shared_out(self):
        torch.manual_seed(1)
        model = net.TurnNet(32, 1, 4, adds_up=True).eval()
        data = made_up(["Kh7h2cTs", "9c9d4h3s", "AsKsQsJs"])
        data["info"]["rake"][0] = 0
        x = net.Spots(data, "cpu").batch(slice(None))
        with torch.no_grad():
            value = model(x).double()
        # pair by pair: hands that share a card never meet
        a, b = torch.as_tensor(HIGH), torch.as_tensor(LOW)
        clash = (a[:, None] == a) | (a[:, None] == b) | (b[:, None] == a) | (b[:, None] == b)
        for i, (most, least) in enumerate(((1, 1), (0.95, 0.9), (0.95, 0.9))):   # 5% of a pot of 10, 1 at most
            both = x.weight[i, 0].double()[:, None] * x.weight[i, 1].double() * ~clash
            total = (both * (value[i, 0][:, None] + value[i, 1])).sum() / both.sum()
            self.assertLessEqual(total, most + 1e-5)
            self.assertGreaterEqual(total, least - 1e-5)

    def test_the_rake_to_come_cannot_get_stuck(self):
        torch.manual_seed(1)
        model = net.TurnNet(32, 1, 4, adds_up=True).train()
        x = net.Spots(made_up(["Kh7h2cTs", "9c9d4h3s"]), "cpu").batch(slice(None))
        for far in (-50.0, 50.0):
            torch.nn.init.constant_(model.more_rake[1].bias, far)
            model.zero_grad()
            train.loss_of(model(x), x, 0.25).backward()
            self.assertGreater(model.more_rake[1].bias.grad.abs().item(), 1e-7)   # a plain sigmoid: 1e-24


class Files(unittest.TestCase):
    def test_reads_what_the_generator_writes(self):
        data = made_up(["Kh7h2cTs", "9c9d4h3s"])
        text = lambda a, kind: base64.b64encode(np.asarray(a).astype(kind).tobytes()).decode()
        lines = [{"type": "header", "format": "gtopen-turn-values"}]
        for i, board in enumerate(("Kh7h2cTs", "9c9d4h3s")):
            value = np.nan_to_num(data["value"][i].astype(float) * 32767 / 2, nan=-32768).round()
            lines.append({"type": "example", "job": 7, "index": i, "board": board, "source": "reached", "pot_type": "3bet",
                          "pot_bb": 20.0, "stack_bb": 90.0, "rake_pct": 0.05, "rake_cap_bb": 3.0, "lead": False,
                          "range": [text(r, "<u2") for r in data["range"][i]],
                          "value": [text(v, "<i2") for v in value], "scale": [2.0, 2.0]})
        lines.append({"type": "done"})
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "turn", "someone"))
            path = os.path.join(d, "turn", "someone", "job-7.jsonl")
            with open(path, "w") as f:
                f.write("\n".join(json.dumps(x) for x in lines))
            self.assertEqual(spots.job_files(d), [path])
            solver = os.path.join(d, "solver")               # stands in for `datagen turn-strength`
            with open(solver, "w") as f:
                f.write(f"#!{sys.executable}\nimport sys\nn = sum(b'\"example\"' in l for l in sys.stdin.buffer)\n"
                        f"sys.stdout.buffer.write(b'\\1\\0' * (n * {2 * HANDS * STRENGTHS}))\n")
            os.chmod(solver, 0o755)
            self.assertEqual(spots.prepare([path], os.path.join(d, "out"), solver), 2)
            got = spots.load(os.path.join(d, "out"))
            np.testing.assert_array_equal(got["board"], data["board"])
            np.testing.assert_array_equal(got["range"], data["range"])
            np.testing.assert_allclose(got["value"], data["value"], atol=2e-3)
            self.assertEqual(got["strength"].shape, (2, 2, HANDS, STRENGTHS))
            self.assertTrue(got["info"]["reached"].all() and (got["info"]["pot_type"] == 2).all())


class Training(unittest.TestCase):
    def test_a_growing_dataset_keeps_its_held_out_jobs(self):
        info = np.zeros(120, INFO)
        info["job"] = np.arange(120) // 2 + 100
        jobs = lambda at: sorted(set(info["job"][at]))
        train_at, choose_at, final_at = train.split(info)
        self.assertEqual((jobs(choose_at), jobs(final_at)), ([109, 129, 149], [119, 139, 159]))
        self.assertEqual(sorted([*train_at, *choose_at, *final_at]), list(range(120)))
        self.assertEqual(jobs(train.split(info[:44])[1]), [109])

    def test_scores(self):
        spots_ = net.Spots(made_up(["Kh7h2cTs", "9c9d4h3s"]), "cpu")

        class Off:
            def eval(self):
                pass

            def __call__(self, x):
                return x.value + 0.03
        r = train.summary(train.measure(Off(), spots_, torch.device("cpu")), spots_.info)["all"]
        for key in ("hand", "mean", "range", "any"):
            self.assertAlmostEqual(r[key], 3.0, places=2)

    def test_a_stopped_run_carries_on(self):
        data = made_up(["Kh7h2cTs", "9c9d4h3s", "AsKsQsJs", "2c2d2hAs"])
        all_ = net.Spots(data, "cpu")
        argv = dict(seed=0, width=16, blocks=1, looks=2, rate=1e-3, decay=0.0, batch=2, any=0.25, range=1.0, adds_up=1, every=2)
        with tempfile.TemporaryDirectory() as d:
            o = type("O", (), dict(argv, out=d, steps=3, minutes=1e-9))
            for turns in range(1, 9):
                rows, done = train.fit(data, all_, all_, o, torch.device("cpu"))
                if done:
                    break
            self.assertEqual(turns, 3)
            model, saved = train.open_net(os.path.join(d, "net.pt"), torch.device("cpu"))
            self.assertEqual(saved["steps"], 3)
            self.assertFalse(os.path.exists(os.path.join(d, "last.pt")))
            again = train.summary(train.measure(model, all_, torch.device("cpu")), all_.info)
            self.assertAlmostEqual(again["all"]["hand"], rows["all"]["hand"], places=4)


if __name__ == "__main__":
    unittest.main()
