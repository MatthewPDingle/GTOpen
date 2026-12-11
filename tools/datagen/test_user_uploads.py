"""Tests for files of shared solves in validate.py (the app's SHARE SOLVES switch).

    python tools/datagen/test_user_uploads.py

The Hugging Face hub is the small fake of test_real_uploads.py, so nothing is
sent anywhere, and solve-cli is replaced by its answer for a good file.
"""
import gzip
import io
import json
import os
import sys
import unittest
import unittest.mock
import contextlib
import types

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import validate  # noqa: E402
from test_real_uploads import Base  # noqa: E402

ANON = "anon-0123456789abcdef"
NAMED = "River_Rat-fedcba9876543210"
BATCH = "b1796944463-85cc"


def user_file(sender, batch, examples=3, **header):
    """A file of shared solves as the app writes it (made-up examples: these tests never solve them)."""
    head = dict({"type": "header", "format": "gtopen-user-solves", "format_version": 1, "menu": "lean-v2",
                 "contributor": sender, "batch": batch, "examples": examples, "target_pct": 0.5,
                 "max_iterations": 1000, "engine": "gpu", "gtopen_version": "1.33.0", "tokens": 0.0001}, **header)
    rows = [head] + [{"type": "example", "job": 700_000_000_000 + k, "index": 0} for k in range(examples)]
    rows.append({"type": "done", "examples": examples})
    return "".join(json.dumps(r) + "\n" for r in rows).encode()


class SharedSolves(Base):
    def test_a_file_of_shared_solves_is_merged_and_counted_apart(self):
        self.open_pr({f"user/{ANON}/{BATCH}.jsonl.gz": gzip.compress(user_file(ANON, BATCH, 4))},
                     title=f"{ANON}: 1 shared file, 4 examples")
        self.open_pr({f"user/{NAMED}/{BATCH}.jsonl.gz": gzip.compress(user_file(NAMED, BATCH, 2))})
        text = self.validate()
        self.assertIn("OK, 1 jobs, 4 examples", text)
        self.assertEqual([self.hub.prs[n]["status"] for n in (1, 2)], ["merged", "merged"])
        p = self.progress()
        self.assertEqual((p["total_examples"], p["user_examples"], p["real_examples"]), (6, 6, 0))
        # a sender without a name is counted with every other one; a named one under their folder
        self.assertEqual(sorted((e["contributor"], e.get("kind"), e["jobs"], e["examples"]) for e in p["events"]),
                         [(NAMED, "user", 1, 2), ("anonymous", "user", 1, 4)])

    def test_the_file_must_be_what_its_path_says(self):
        cases = {
            # another sender's folder than the header's
            f"user/{NAMED}/{BATCH}.jsonl.gz": user_file(ANON, BATCH),
            # another file name than the header's
            f"user/{ANON}/b1796944464-0001.jsonl.gz": user_file(ANON, BATCH),
        }
        for path, data in cases.items():
            self.open_pr({path: gzip.compress(data)})
        self.validate()
        for n in (1, 2):
            self.assertEqual(self.hub.prs[n]["status"], "closed")
            self.assertIn("does not match the path", self.hub.prs[n]["comments"][0][1])
            self.assertIn("SHARE SOLVES", self.hub.prs[n]["comments"][0][1])
        self.assertNotIn("progress.json", self.hub.main)

    def test_only_the_relays_paths_are_taken(self):
        good = gzip.compress(user_file(ANON, BATCH))
        for path in (f"user/{ANON}/notes.txt",                       # not a file of solves
                     f"user/anon/{BATCH}.jsonl.gz",                  # a folder without a sender's id
                     f"user/{ANON}/sub/{BATCH}.jsonl.gz",            # a folder deeper
                     f"user/{ANON}/../../data/x/{BATCH}.jsonl.gz",   # a path that climbs out
                     f"user/{ANON}/{BATCH}.jsonl",                   # not gzipped
                     "README.md"):
            self.open_pr({path: good})
        self.validate()
        for n, pr in self.hub.prs.items():
            self.assertEqual(pr["status"], "closed", n)
            self.assertIn("unexpected file", pr["comments"][0][1])
        self.assertEqual([p for p in self.hub.main if p != "progress.json"], [])

    def test_what_the_solver_refuses_is_closed_with_its_reason(self):
        data = user_file(ANON, BATCH, plant_errors=["example 1: re-solve differs (mean 0.2100, max 0.9000 pot)"])
        self.open_pr({f"user/{ANON}/{BATCH}.jsonl.gz": gzip.compress(data)})
        self.validate()
        self.assertEqual(self.hub.prs[1]["status"], "closed")
        self.assertIn("re-solve differs", self.hub.prs[1]["comments"][0][1])

    def test_a_file_sent_twice_is_not_counted_twice(self):
        files = {f"user/{ANON}/{BATCH}.jsonl.gz": gzip.compress(user_file(ANON, BATCH, 4))}
        self.open_pr(dict(files))
        self.open_pr(dict(files))
        self.validate()
        self.assertEqual(sorted(pr["status"] for pr in self.hub.prs.values()), ["closed", "merged"])
        self.assertEqual(self.progress()["total_examples"], 4)

    def test_a_large_file_is_turned_away_before_it_is_downloaded(self):
        path = f"user/{ANON}/{BATCH}.jsonl.gz"
        self.open_pr({path: gzip.compress(user_file(ANON, BATCH))})
        self.hub.sizes[path] = validate.MAX_USER_BYTES[0] + 1
        fetched = []
        real = self.hub.download
        self.hub.download = lambda *a, **k: (fetched.append(a), real(*a, **k))[1]
        with unittest.mock.patch.dict(sys.modules, {"huggingface_hub": self.hub.module()}):
            self.validate()
        self.assertEqual(self.hub.prs[1]["status"], "closed")
        self.assertIn("MB at most", self.hub.prs[1]["comments"][0][1])
        self.assertEqual([a for a in fetched if a[1] == path], [])

    def test_a_small_file_that_unpacks_to_a_huge_one_is_turned_away(self):
        path = f"user/{ANON}/{BATCH}.jsonl.gz"
        bomb = gzip.compress(b"\0" * (validate.MAX_USER_BYTES[1] + 4096))  # a few kilobytes of gzip
        self.assertLess(len(bomb), 64 * 1024)
        self.open_pr({path: bomb})
        self.validate()
        self.assertEqual(self.hub.prs[1]["status"], "closed")
        self.assertIn("unpacks to more than", self.hub.prs[1]["comments"][0][1])
        # and bytes that are no gzip at all
        self.open_pr({f"user/{ANON}/b1796944999-0001.jsonl.gz": b"not gzip"})
        self.validate()
        self.assertEqual(self.hub.prs[2]["status"], "closed")
        self.assertIn("not a gzip file", self.hub.prs[2]["comments"][0][1])

    def test_a_pooled_job_that_unpacks_past_the_limit_is_turned_away_too(self):
        with unittest.mock.patch.object(validate, "MAX_FILE_BYTES", (1 << 20, 1 << 20)):
            self.open_pr({"data/Anyone/job-1001.jsonl.gz": gzip.compress(b" " * (2 << 20))})
            self.validate()
        self.assertEqual(self.hub.prs[1]["status"], "closed")
        self.assertIn("unpacks to more than 1 MB", self.hub.prs[1]["comments"][0][1])

    def test_unpack_capped_stops_at_the_limit(self):
        src, dst = os.path.join(self.tmp, "a.gz"), os.path.join(self.tmp, "a")
        with gzip.open(src, "wb") as f:
            f.write(b"x" * 5000)
        self.assertEqual(validate.unpack_capped(src, dst, 5000), 5000)
        with self.assertRaises(validate.TooBig):
            validate.unpack_capped(src, dst, 4999)

    def test_a_merged_file_that_was_never_counted_is_added_later(self):
        path = f"user/{ANON}/{BATCH}.jsonl.gz"
        data = gzip.compress(user_file(ANON, BATCH, 5))
        num = self.open_pr({path: data}, title=f"{ANON}: 1 shared file, 5 examples")
        self.hub.main[path] = data
        self.hub.prs[num]["status"] = "merged"
        self.hub.prs[num]["comments"].append(("maintainer", "Validated 1 jobs (5 examples). Thank you!"))
        self.validate()
        p = self.progress()
        self.assertEqual([(e["contributor"], e.get("kind"), e["examples"]) for e in p["events"]],
                         [("anonymous", "user", 5)])
        self.assertEqual(p["user_examples"], 5)

    def test_local_files_are_checked_by_their_header(self):
        d = os.path.join(self.tmp, "user", ANON)
        os.makedirs(d)
        with open(os.path.join(d, BATCH + ".jsonl"), "wb") as f:
            f.write(user_file(ANON, BATCH, 2))
        with open(os.path.join(d, "b1796944999-0001.jsonl"), "wb") as f:
            f.write(user_file(ANON, BATCH, 2))                    # says another name than its own
        args = types.SimpleNamespace(local=self.tmp, solve_cli="solve-cli", sample=3, real_max_vram=0)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            ok = validate.run_local(args)
        self.assertFalse(ok)
        self.assertIn(f"ok  shared {ANON}/{BATCH}.jsonl: 2 examples", out.getvalue())
        self.assertIn("2 job files, 1 failed", out.getvalue())


if __name__ == "__main__":
    import unittest.mock  # noqa: F401
    unittest.main()
