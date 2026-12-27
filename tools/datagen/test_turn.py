#!/usr/bin/env python3
"""Jobs of turn spots in the uploader, the validator and the graphs (no network, no solver).

    python -m pytest tools/datagen/test_turn.py
"""

import json
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import progress_chart  # noqa: E402
import upload          # noqa: E402
import validate        # noqa: E402


def job_file(folder, name, records):
    path = os.path.join(folder, name)
    with open(path, "w", encoding="utf-8") as f:
        for r in records:
            f.write(json.dumps(r) + "\n")
    return path


RANDOM = {"type": "example", "job": 5, "index": 0, "board": "AcTd3h5s", "source": "random", "pot_type": "srp",
          "range": ["AAA=", "AAA="], "value": ["AAA=", "AAA="], "scale": [1, 1]}
REACHED = dict(RANDOM, index=1, source="reached", pot_type="3bet", situation="outside-hands-1/g01-7",
               flop={"pot_bb": 20, "stack_bb": 90, "tree_bytes": 3_000_000_000, "line": "xbc", "rounds": 80})


class TurnTests(unittest.TestCase):
    def test_a_turn_job_has_its_own_folder(self):
        with tempfile.TemporaryDirectory() as out:
            d = os.path.join(out, "alice")
            os.makedirs(d)
            turn = job_file(d, "jobt-34.jsonl", [{"type": "header", "contributor": "alice", "examples": 1}])
            job_file(d, "jobt-56.jsonl.part", [])
            self.assertEqual(upload.finished_jobs(out, "alice"), [turn])
            self.assertEqual(upload.repo_path(turn, "alice"), "turn/alice/job-34.jsonl.gz")
        self.assertEqual(validate.job_match("turn/alice/job-34.jsonl.gz").groups(), ("alice", "34"))
        self.assertIsNone(validate.job_match("turn/alice/jobt-34.jsonl.gz"))

    def test_turn_spots_are_counted_by_source_and_never_as_the_list_their_ranges_come_from(self):
        with tempfile.TemporaryDirectory() as d:
            path = job_file(d, "jobt-34.jsonl", [{"type": "header"}, RANDOM, REACHED, dict(REACHED, index=2), {"type": "done"}])
            self.assertEqual(validate.kinds_in(path), {
                "spots": {"turn-random": 1, "turn-reached": 2},
                "spot_types": {"turn-random": {"srp": 1}, "turn-reached": {"3bet": 2}},
                "sizes": {}})   # the flop's tree is not the example's

    def test_a_job_in_the_wrong_folder_is_refused(self):
        base = {"contributor": "alice", "job": 7, "examples": 1, "errors": []}
        turn, flop, three = validate.TURN_JOB, validate.FLOP_JOB, validate.THREE_JOB
        with mock.patch.object(validate, "block_base", return_value=0):
            for said, what, ok in [({"street": "turn"}, turn, True), ({"street": "turn"}, flop, False), ({}, turn, False),
                                   ({"players": 3}, turn, False), ({"street": "turn"}, three, False)]:
                with mock.patch.object(validate, "verify_file", return_value=dict(base, **said)):
                    errors, _ = validate.check_job("solve-cli", "alice", 7, "f.jsonl", 1, what=what)
                self.assertEqual(not errors, ok, (said, what, errors))

    def test_a_folder_of_local_jobs_is_checked_by_kind(self):
        seen = {}

        def check(cli, login, job, path, sample, what=None):
            seen[os.path.basename(path)] = (login, job, what)
            return [], {"examples": 1}

        with tempfile.TemporaryDirectory() as out:
            d = os.path.join(out, "alice")
            os.makedirs(d)
            for name in ("job-1.jsonl", "job3-2.jsonl", "jobt-3.jsonl", "jobx-4.jsonl"):
                job_file(d, name, [{"type": "header"}])
            args = mock.Mock(local=out, solve_cli="solve-cli", sample=1, real_max_vram=None)
            with mock.patch.object(validate, "check_job", side_effect=check), mock.patch("builtins.print"):
                try:
                    validate.run_local(args)
                except SystemExit as e:
                    self.assertFalse(e.code)
        self.assertEqual(seen, {"job-1.jsonl": ("alice", 1, validate.FLOP_JOB), "job3-2.jsonl": ("alice", 2, validate.THREE_JOB),
                                "jobt-3.jsonl": ("alice", 3, validate.TURN_JOB)})

    def test_the_graphs_count_what_the_validator_counts(self):
        cfg = progress_chart.load_config()
        names = [name for t in cfg["types"] for name in t.get("lists", [])]
        for name in list(validate.TURN.values()) + [validate.THREE]:
            self.assertIn(name, names)
        event = {"date": "2026-12-28", "time": "2026-12-28T10:00:00+00:00", "contributor": "alice", "jobs": 1, "examples": 30,
                 "pr": 1, "spots": {"turn-random": 20, "turn-reached": 10}, "spot_types": {}}
        rows = dict((t["name"], n) for t, n in progress_chart.type_rows({"events": [event]}, cfg["types"]))
        self.assertEqual(sorted(n for n in rows.values() if n), [10, 20])
        self.assertIn(">30</tspan> of", progress_chart.render_svg({"events": [event]}, cfg))


if __name__ == "__main__":
    unittest.main()
