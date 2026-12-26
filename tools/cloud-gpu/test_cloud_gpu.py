"""python -m unittest tools/cloud-gpu/test_cloud_gpu.py (no card, no network)"""

import json
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cloud_gpu as g
import vm_runner as vm


class FakeColab:
    def __init__(self, *there):
        self.there, self.stopped = set(there), []

    def machines(self):
        return set(self.there)

    def run(self, *args, check=True):
        assert args[:2] == ("stop", "-s")
        self.stopped.append(args[2])
        self.there.discard(args[2])
        return subprocess.CompletedProcess(args, 0, "", "")


def entry(name, minutes_over):
    now = time.time()
    return {"name": name, "endpoint": f"at-{name}", "state": "running", "started": now - 3600,
            "deadline": now - minutes_over * 60, "hold_minutes": 15, "label": "", "steps": ["x"]}


class Machines(unittest.TestCase):
    def test_only_our_own_overdue_machine_is_stopped(self):
        with tempfile.TemporaryDirectory() as d:
            ledger = g.Ledger(Path(d))
            for e in (entry("late", 40), entry("holding", 5), entry("working", -10), entry("ended", -10)):
                ledger.write(e)
            colab = FakeColab("at-late", "at-holding", "at-working", "the-owners-notebook")
            left = g.sweep(colab, ledger)
            self.assertEqual(colab.stopped, ["at-late"])
            self.assertEqual([e["name"] for e in left], ["holding", "working"])
            self.assertEqual(ledger.read("late")["state"], "overdue")
            self.assertEqual(ledger.read("ended")["state"], "gone")
            self.assertIn("the-owners-notebook", colab.there)


class Steps(unittest.TestCase):
    def test_cargo_words(self):
        self.assertEqual(
            g.split_cargo("cargo test --release --test gpu -- --ignored a::b".split()),
            ("test", ["--release", "--test", "gpu"], ["--ignored", "a::b"]))
        self.assertEqual(
            g.split_cargo("cargo test --features gpu -p solver --lib multiway -- --ignored".split()),
            ("test", ["--features", "gpu", "-p", "solver", "--lib"], ["multiway", "--ignored"]))
        with self.assertRaises(g.Trouble):
            g.split_cargo(["cargo", "bench"])

    def test_a_shell_step_keeps_its_quotes(self):
        line = """python3 -c "print('a  b')" | tail -1"""
        self.assertEqual(g.split_step("sh " + line), ["sh", line])
        self.assertEqual(g.split_step("@HEAD~1 N=2 sh " + line), ["@HEAD~1", "N=2", "sh", line])
        self.assertEqual(g.split_step("cargo test 'x y'"), ["cargo", "test", "x y"])

    def test_two_versions_are_never_built_in_one_folder(self):
        made = json.dumps({"reason": "compiler-artifact", "executable": "/x/gto-server", "manifest_path": "/x/Cargo.toml",
                           "target": {"name": "gto-server", "kind": ["bin"]}, "profile": {"test": False}})
        with mock.patch.object(g.subprocess, "run") as run:
            run.return_value = subprocess.CompletedProcess([], 0, made, "")
            for tree in (g.REPO, g.CACHE / "trees" / "0123456789ab"):
                g.build("build", [], tree, ["cargo"])
        here, other = [Path(c.args[0][c.args[0].index("--target-dir") + 1]) for c in run.call_args_list]
        self.assertNotEqual(here, other)
        self.assertFalse(here in other.parents or other in here.parents)

    def test_changed_new_and_deleted_files_travel(self):
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d) / "repo"
            repo.mkdir()
            git = lambda *a: subprocess.run(
                ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *a],
                check=True, capture_output=True, text=True).stdout.strip()
            git("init", "-q")
            for n in ("same", "edited", "removed"):
                (repo / n).write_text(n)
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            git("update-ref", "refs/remotes/origin/master", base)
            (repo / "committed").write_text("c")
            git("add", ".")
            git("commit", "-qm", "ours")
            (repo / "edited").write_text("now")
            (repo / "removed").unlink()
            (repo / "new").write_text("n")
            with mock.patch.object(g, "REPO", repo):
                job = g.Job(Path(d) / "job", 5, 5, [], needs_card=False)
                job.add_step(["A=1", "sh", "true"], [], [])
            tree = job.spec["trees"][0]
            sent = {p.name for p in (Path(d) / "job" / "trees" / "t0").iterdir()}
            self.assertEqual((tree["base"], tree["deleted"]), (base, ["removed"]))
            self.assertEqual(sent, {"committed", "edited", "new"})
            self.assertEqual(job.spec["steps"][0]["env"], {"A": "1"})


class Runner(unittest.TestCase):
    def test_exit_codes_and_time(self):
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(vm, "OUT", Path(d)), mock.patch.object(vm, "STATUS", Path(d) / "s.json"):
            step = lambda text: {"name": text, "cwd": d, "argv": ["bash", "-c", text]}
            soon = time.time() + 1
            self.assertEqual(vm.run_step(step("echo hi; exit 3"), {}, time.time() + 60)["code"], 3)
            self.assertTrue(vm.run_step(step("sleep 60"), {}, soon)["timed_out"])
            late = vm.run_step(step("true"), {}, soon)
            self.assertTrue(late["timed_out"] and late["code"] is None)
            self.assertIn("hi", (Path(d) / "log.txt").read_text())
            self.assertIn("hi", json.loads((Path(d) / "s.json").read_text())["tail"])


if __name__ == "__main__":
    unittest.main()
