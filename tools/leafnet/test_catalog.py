"""Tests for catalog.py (looking through shared solves and picking kinds to train on).

    python tools/leafnet/test_catalog.py
"""
import contextlib
import gzip
import io
import json
import os
import shutil
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import catalog  # noqa: E402


def example(job, index, **over):
    e = {"type": "example", "job": job, "index": index, "board": "AsKd7c", "pot_type": "srp", "pot_bb": 5.5,
         "stack_bb": 97.5, "rake_pct": 0.05, "rake_cap_bb": 3.0, "range": [[1.0] * 169, [1.0] * 169], "attempt": 0,
         "reach": [[6.0] * 169, [6.0] * 169], "eq": [[0.5] * 169, [0.5] * 169], "value": [[0.5] * 169, [0.5] * 169],
         "iterations": 100, "exploit_pct_pot": 0.4, "seconds": 3.0, "source": "postflop", "seats": ["BB", "BTN"],
         "table": {"players": 6, "stack_bb": 100.0, "ante_bb": 0.0, "straddle": False}}
    e.update(over)
    return e


def table(players=6, stack=100.0, ante=0.0, straddle=False):
    return {"players": players, "stack_bb": stack, "ante_bb": ante, "straddle": straddle}


class Catalog(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.data = os.path.join(self.tmp, "dataset")
        a, b = 700_000_000_001, 700_000_000_002
        # 2026-12-01 and 2026-12-09 (UTC), by the files' names
        self.write("anon-0123456789abcdef", "b1796083200-0001", [
            example(a, 1), example(a, 2, source="report"),
            example(b, 1, pot_type="3bet", pot_bb=22.0, stack_bb=89.0, source="my-hands", seats=["SB", "BTN"])])
        self.write("River_Rat-fedcba9876543210", "b1796774400-0002", [
            example(a, 1),                                             # the same flop of the same situation again
            example(a, 3, exploit_pct_pot=0.9),
            example(700_000_000_003, 1, pot_type="4bet", table=table(players=8, stack=200.0, ante=1.0, straddle=True))])

    def write(self, sender, batch, examples):
        d = os.path.join(self.data, "user", sender)
        os.makedirs(d, exist_ok=True)
        head = {"type": "header", "format": "gtopen-user-solves", "format_version": 1, "menu": "lean-v2",
                "contributor": sender, "batch": batch, "examples": len(examples)}
        rows = [head] + examples + [{"type": "done", "examples": len(examples)}]
        with gzip.open(os.path.join(d, batch + ".jsonl.gz"), "wt", encoding="utf-8") as f:
            f.write("".join(json.dumps(r) + "\n" for r in rows))

    def run_cmd(self, *argv):
        with contextlib.redirect_stdout(io.StringIO()) as out:
            result = catalog.main(["--data", self.data, *argv])
        return result, out.getvalue()

    def kept(self, select):
        rows, _ = catalog.selected(self.data, catalog.parse_select(select), ["user"])
        return sorted((r["job"] % 10, r["index"]) for r, _ in rows)

    def test_every_solve_is_listed_once(self):
        _, text = self.run_cmd("list")
        self.assertIn("5 solves", text)
        self.assertIn("my-hands", text)
        out = os.path.join(self.tmp, "rows.jsonl")
        self.run_cmd("list", "--out", out)
        with open(out, encoding="utf-8") as f:
            rows = [json.loads(l) for l in f]
        self.assertEqual(len(rows), 5)
        first = rows[0]
        self.assertEqual((first["sender"], first["day"], first["seats"], first["players"]),
                         ("River_Rat-fedcba9876543210", "2026-12-09", "BB/BTN", 6))
        self.assertNotIn("range", first)                    # a catalog line is small: no ranges or values

    def test_filters_pick_kinds_of_solves(self):
        self.assertEqual(len(self.kept("")), 5)
        self.assertEqual(self.kept("source=my-hands"), [(2, 1)])
        self.assertEqual(self.kept("source=report,my-hands"), [(1, 2), (2, 1)])
        self.assertEqual(self.kept("pot_type=3bet,4bet"), [(2, 1), (3, 1)])
        self.assertEqual(self.kept("players=8"), [(3, 1)])
        self.assertEqual(self.kept("stack=150.."), [(3, 1)])
        self.assertEqual(self.kept("stack=..120 pot_type=srp accuracy=..0.5"), [(1, 1), (1, 2)])
        self.assertEqual(self.kept("straddle=yes"), [(3, 1)])
        self.assertEqual(self.kept("ante=0 pot=20.."), [(2, 1)])
        self.assertEqual(self.kept("seats=SB/BTN"), [(2, 1)])
        self.assertEqual(self.kept("spr=..5"), [(2, 1)])
        self.assertEqual(len(self.kept("sender=anon-*")), 3)
        self.assertEqual(self.kept("sender=River_Rat-*"), [(1, 1), (1, 3), (3, 1)])
        self.assertEqual(len(self.kept("until=2026-12-05")), 3)
        self.assertEqual(self.kept("since=2026-12-05 until=2026-12-31"), [(1, 1), (1, 3), (3, 1)])
        for bad in ("players", "colour=red", "stack=deep", "since=yesterday", "straddle=maybe", "players=6 players=8"):
            with self.assertRaises(catalog.BadFilter, msg=bad):
                catalog.parse_select(bad)

    def test_a_pick_is_training_job_files_with_a_note_of_what_chose_them(self):
        out = os.path.join(self.tmp, "pick")
        selection, text = self.run_cmd("pick", "--select", "pot_type=srp", "--out", out)
        self.assertEqual((selection["examples"], selection["situations"], selection["select"]), (3, 1, "pot_type=srp"))
        self.assertEqual(sorted(f["file"] for f in selection["files"]),
                         ["user/River_Rat-fedcba9876543210/b1796774400-0002.jsonl.gz",
                          "user/anon-0123456789abcdef/b1796083200-0001.jsonl.gz"])
        self.assertTrue(all(len(f["sha256"]) == 64 for f in selection["files"]))
        self.assertIn("prepare.py --files-from", text)
        with open(os.path.join(out, "selection.json"), encoding="utf-8") as f:
            self.assertEqual(json.load(f)["counts"]["pot_type"], {"srp": 3})
        files = sorted(os.listdir(os.path.join(out, "train")))
        self.assertEqual(len(files), 1)
        with gzip.open(os.path.join(out, "train", files[0]), "rt", encoding="utf-8") as f:
            rows = [json.loads(l) for l in f]
        head, examples = rows[0], rows[1:]
        job = head["job"]
        self.assertEqual(files[0], f"job-{job}.jsonl.gz")           # the name prepare.py --extra looks for
        self.assertEqual((head["generator_version"], head["shared_job"], head["examples"]), (100, 700_000_000_001, 3))
        self.assertEqual(catalog.split_of(job), "train")            # training rows only
        self.assertGreaterEqual(job, catalog.PICK_BASE)
        self.assertEqual([(e["job"], e["index"]) for e in examples], [(job, 1), (job, 2), (job, 3)])
        self.assertEqual(len(examples[0]["value"][0]), 169)         # the solve itself is untouched
        # a pick is written once, and an empty one not at all
        with self.assertRaises(SystemExit):
            self.run_cmd("pick", "--out", out)
        with self.assertRaises(SystemExit):
            self.run_cmd("pick", "--select", "players=3", "--out", os.path.join(self.tmp, "none"))
        self.assertFalse(os.path.exists(os.path.join(self.tmp, "none")))

    def test_own_bet_size_solves_are_labelled_and_picked_only_on_purpose(self):
        # a version 2 file: each example names its menu, an own solve carries its bet sizes
        tree = {"oop": [{"bet": [{"PotPct": 50.0}], "raise": ["AllIn"], "donk": []}] * 3,
                "ip": [{"bet": [{"PotPct": 50.0}], "raise": ["AllIn"], "donk": []}] * 3,
                "allin_threshold": 0.67, "add_allin": False, "max_raises": 3}
        d = os.path.join(self.data, "user", "anon-0123456789abcdef")
        head = {"type": "header", "format": "gtopen-user-solves", "format_version": 2,
                "contributor": "anon-0123456789abcdef", "batch": "b1796860800-0003", "examples": 3}
        rows = [head, example(700_000_000_007, 1, menu="own", tree=tree),
                example(700_000_000_007, 2, menu="own", tree=tree, source="my-hands"),
                example(700_000_000_008, 1, menu="lean-v2"), {"type": "done", "examples": 3}]
        with gzip.open(os.path.join(d, "b1796860800-0003.jsonl.gz"), "wt", encoding="utf-8") as f:
            f.write("".join(json.dumps(r) + "\n" for r in rows))
        _, text = self.run_cmd("list")
        self.assertIn("8 solves", text)
        self.assertIn("Bet sizes", text)
        self.assertEqual(self.kept("menu=own"), [(7, 1), (7, 2)])
        self.assertEqual(len(self.kept("menu=lean-v2")), 6)             # version 1 files are the pool's menu
        # a pick takes the pool's menu and says what it left out
        out = os.path.join(self.tmp, "plain")
        selection, text = self.run_cmd("pick", "--out", out)
        self.assertEqual((selection["examples"], selection["counts"]["menu"]), (6, {"lean-v2": 6}))
        self.assertIn("2 more are solves with the users' own bet sizes: add menu=own", text)
        # asked for, the own solves are picked with their bet sizes still on them
        out = os.path.join(self.tmp, "own")
        selection, text = self.run_cmd("pick", "--select", "menu=own", "--out", out)
        self.assertEqual((selection["examples"], selection["counts"]["menu"]), (2, {"own": 2}))
        self.assertNotIn("more are solves", text)
        name, = os.listdir(os.path.join(out, "train"))
        with gzip.open(os.path.join(out, "train", name), "rt", encoding="utf-8") as f:
            picked = [json.loads(l) for l in f][1:]
        self.assertEqual([e["menu"] for e in picked], ["own", "own"])
        self.assertEqual(picked[0]["tree"], tree)
        selection, _ = self.run_cmd("pick", "--select", "menu=*", "--out", os.path.join(self.tmp, "both"))
        self.assertEqual(selection["examples"], 8)

    def write_real(self, game, job, held_out, config):
        d = os.path.join(self.data, "real", "maintainer", "set-1")
        os.makedirs(d, exist_ok=True)
        head = {"type": "header", "format": "gtopen-real-range", "format_version": 1, "menu": "lean-v2",
                "contributor": "maintainer", "set": "set-1", "game": game, "examples": 1, "source": config["realization"],
                "held_out": held_out, "config": config}
        with gzip.open(os.path.join(d, game + ".jsonl.gz"), "wt", encoding="utf-8") as f:
            f.write("".join(json.dumps(r) + "\n" for r in (head, example(job, 1), {"type": "done", "examples": 1})))

    def test_held_out_games_are_never_picked(self):
        self.write_real("g1", 900_000_000_000, False, {"stack": 100.0, "realization": "leafnet", "leaf_net": "v3"})
        self.write_real("g2", 900_000_000_001, True, {"stack": 40.0, "realization": "leafnet", "leaf_net": "v3"})
        # held-out game g2 again, solved under another model and not marked itself
        self.write_real("g2-bal", 900_000_000_002, False, {"stack": 40.0, "realization": "balanced"})
        for i, (select, examples) in enumerate((("kind=real", 1), ("kind=user,real", 6), ("kind=real menu=*", 1))):
            out = os.path.join(self.tmp, f"real{i}")
            selection, text = self.run_cmd("pick", "--select", select, "--out", out)
            self.assertEqual(selection["examples"], examples, select)
            self.assertEqual(selection["held_out_left_out"],
                             ["real/maintainer/set-1/g2-bal.jsonl.gz", "real/maintainer/set-1/g2.jsonl.gz"])
            self.assertIn("2 real-range files were left out", text)
            shared = set()
            for name in os.listdir(os.path.join(out, "train")):
                with gzip.open(os.path.join(out, "train", name), "rt", encoding="utf-8") as f:
                    shared.add(json.loads(f.readline())["shared_job"])
            self.assertIn(900_000_000_000, shared)
            self.assertFalse(shared & {900_000_000_001, 900_000_000_002}, select)
        # the default pick never reads real-range files, and list still shows what is there
        selection, text = self.run_cmd("pick", "--out", os.path.join(self.tmp, "default"))
        self.assertEqual((selection["examples"], selection["held_out_left_out"]), (5, []))
        self.assertNotIn("left out", text)
        self.assertIn("3 solves", self.run_cmd("list", "--select", "kind=real")[1])

    def test_a_game_is_named_as_the_packer_names_it(self):
        try:
            import realrange
        except ImportError:
            self.skipTest("numpy is not installed")
        config = {"stack": 40.0, "realization": "leafnet", "leaf_net": "v3", "posts": [0.5, 1.0]}
        self.assertEqual(catalog.game_key(config), realrange.game_key(config))

    def test_the_same_pick_is_the_same_bytes(self):
        a, b = os.path.join(self.tmp, "a"), os.path.join(self.tmp, "b")
        self.run_cmd("pick", "--out", a)
        self.run_cmd("pick", "--out", b)
        names = sorted(os.listdir(os.path.join(a, "train")))
        self.assertEqual(names, sorted(os.listdir(os.path.join(b, "train"))))
        self.assertEqual(len(names), 3)
        for n in names:
            with open(os.path.join(a, "train", n), "rb") as fa, open(os.path.join(b, "train", n), "rb") as fb:
                self.assertEqual(fa.read(), fb.read())

    def test_a_situation_keeps_its_number_in_every_pick(self):
        a, b = 700_000_000_001, 712_345_678_901
        one = catalog.train_number(a, set())
        self.assertEqual(one, catalog.train_number(a, set()))       # the same in another pick
        taken = set()
        numbers = [catalog.train_number(j, taken) for j in (a, b, a + catalog.PICK_SPAN)]
        self.assertEqual(len(set(numbers)), 3)                      # never two situations on one number
        for j in numbers:
            self.assertEqual(catalog.split_of(j), "train")
            self.assertTrue(catalog.PICK_BASE <= j < catalog.PICK_BASE + catalog.PICK_SPAN)

    def test_split_of_is_the_harness_rule(self):
        sys.path.insert(0, os.path.join(os.path.dirname(HERE), "datagen"))
        try:
            import gonogo
        except ImportError:
            self.skipTest("numpy is not installed")
        for j in (1, 77, 600_000_000_123, 700_000_000_001):
            self.assertEqual(catalog.split_of(j), gonogo.split_of(j))


if __name__ == "__main__":
    unittest.main()
