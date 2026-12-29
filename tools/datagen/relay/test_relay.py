"""Tests for the solve relay (check.py and relay.py).

    python tools/datagen/relay/test_relay.py

The relay runs on a local port and writes the files it would have opened
pull requests for into a folder, so nothing is sent anywhere.
"""
import gzip
import hashlib
import json
import os
import sys
import threading
import unittest
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "space"))
sys.path.insert(0, HERE)
import check  # noqa: E402
import relay  # noqa: E402

KEY = "00112233445566778899aabbccddeeff"
BATCH = "b1796944463-85cc"


def example(k=0, **over):
    e = {"type": "example", "job": check.JOB_BASE + 5, "index": 1000 + k, "board": "AsKd7c",
         "pot_type": "srp", "pot_bb": 5.5, "stack_bb": 97.5, "rake_pct": 0.05, "rake_cap_bb": 3.0,
         "range": [[1.0] + [0.0001] * 168, [0.5] * 169], "attempt": 0,
         "reach": [[6.0] * 169, [12.0] * 169], "eq": [[0.5] * 168 + [None], [0.5] * 169],
         "value": [[0.4] * 168 + [None], [0.55] * 169], "iterations": 120, "exploit_pct_pot": 0.41,
         "seconds": 3.2, "tree_bytes": 123456789, "source": "postflop", "seats": ["BB", "BTN"],
         "table": {"players": 6, "stack_bb": 100.0, "ante_bb": 0.0, "straddle": False}}
    e.update(over)
    return e


def make(name="anon", key=KEY, batch=BATCH, examples=None, header=None, done=None):
    examples = [example(0), example(1)] if examples is None else examples
    head = {"type": "header", "format": "gtopen-user-solves", "format_version": 1, "menu": "lean-v2",
            "contributor": check.sender_of(name, key), "batch": batch, "examples": len(examples),
            "target_pct": 0.5, "max_iterations": 1000, "engine": "gpu", "gtopen_version": "1.33.0",
            "tokens": 0.0001}
    head.update(header or {})
    rows = [head] + examples + [done or {"type": "done", "examples": len(examples)}]
    return "".join(json.dumps(r) + "\n" for r in rows).encode()


class Check(unittest.TestCase):
    def refused(self, data, status=422, **kw):
        args = dict(name="anon", key=KEY, batch=BATCH)
        args.update(kw)
        with self.assertRaises(check.Refused) as err:
            check.check_file(data, **args)
        self.assertEqual(err.exception.status, status, str(err.exception))
        return str(err.exception)

    def test_a_good_file_passes_and_the_sender_is_the_name_and_a_short_id_of_the_key(self):
        sender, n = check.check_file(make(), "anon", KEY, BATCH)
        self.assertEqual(n, 2)
        self.assertEqual(sender, "anon-" + hashlib.sha256(KEY.encode()).hexdigest()[:16])
        self.assertNotIn(KEY[:8], sender)
        self.assertEqual(check.check_file(make(name="River_Rat-7"), "River_Rat-7", KEY, BATCH)[0],
                         "River_Rat-7-" + sender[5:])

    def test_who_and_what_it_claims_to_be_must_fit(self):
        other = "f" * 32
        self.assertIn("another sender", self.refused(make(key=other)))             # written for another key
        self.assertIn("another sender", self.refused(make(name="Someone")))        # or another name
        self.assertIn("not the one it was sent under", self.refused(make(batch="b1796944463-0000")))
        for bad in ("", "two words", "a/b", "..", "x" * 33, "<b>"):
            self.refused(make(), 400, name=bad)
        for bad in ("", "short", KEY.upper(), KEY + "0", "g" * 32):
            self.refused(make(), 400, key=bad)
        for bad in ("", "../../x", "b1-85cc", "job-1", BATCH + ".jsonl"):
            self.refused(make(), 400, batch=bad)

    def test_only_the_exact_fields_and_sane_numbers(self):
        bad = [
            example(extra="x"),                                        # a field the app does not write
            example(hand="AhKh"), example(actions=["bet 3"]), example(player="someone"),
            {k: v for k, v in example().items() if k != "value"},      # a field missing
            example(job=5), example(job=check.JOB_BASE + check.JOB_SPAN), example(job=7e11), example(job=True),
            example(board="AsKd"), example(board="AsKd7c2h"), example(board="AsAsKd"), example(board="XxKd7c"),
            example(pot_type="5bet"), example(pot_bb=0), example(pot_bb=-1), example(stack_bb=1e9),
            example(rake_pct=5), example(rake_cap_bb=-1),
            example(range=[[1.0] * 169]), example(range=[[1.0] * 168, [1.0] * 169]),
            example(range=[[2.0] * 169, [1.0] * 169]), example(range=[["1"] * 169, [1.0] * 169]),
            example(range=[[None] * 169, [1.0] * 169]),
            example(value=[[99.0] * 169, [0.5] * 169]), example(eq=[[1.5] * 169, [0.5] * 169]),
            example(iterations=0), example(iterations=5000), example(exploit_pct_pot=-1),
            example(source="typed"), example(source=["postflop"]),
            example(seats=["BB"]), example(seats=["BB", "<script>"]), example(seats=["BB", "x" * 13]),
            example(table={"players": 6, "stack_bb": 100.0, "ante_bb": 0.0}),
            example(table={"players": 40, "stack_bb": 100.0, "ante_bb": 0.0, "straddle": False}),
            example(table={"players": 6, "stack_bb": 100.0, "ante_bb": 0.0, "straddle": "no"}),
            example(attempt=3),
            ["not", "a", "record"], "text", 7,
        ]
        for e in bad:
            why = self.refused(make(examples=[example(0), e]))
            self.assertTrue(why.startswith("line 3"), why)

    def test_the_file_as_a_whole(self):
        self.refused(b"\xff\xfe not text\n" * 3)
        self.refused(b"{}\n")                                              # too short
        self.refused(make(examples=[]))
        self.refused(make(examples=[example(0), example(0)]))              # the same flop twice
        self.refused(make(examples=[example(k) for k in range(check.MAX_EXAMPLES + 1)]))
        self.refused(make(done={"type": "done", "examples": 3}))
        self.refused(make(done={"type": "example"}))
        self.refused(make(header={"examples": 9}))
        self.refused(make(header={"menu": "other"}))
        self.refused(make(header={"format_version": 2}))
        self.refused(make(header={"target_pct": 5.0}))
        self.refused(make(header={"gtopen_version": "1.33.0; rm -rf"}))
        self.refused(make(header={"note": "hello"}))
        self.refused(make() + b"x" * check.MAX_BYTES, 413)
        # numbers that are not numbers, and a field given twice
        self.refused(make().replace(b'"pot_bb": 5.5', b'"pot_bb": NaN', 1))
        self.refused(make().replace(b'"pot_bb": 5.5', b'"pot_bb": Infinity', 1))
        self.refused(make().replace(b'"pot_bb": 5.5', b'"pot_bb": 5.5, "pot_bb": 6.5', 1))
        # deep nesting is answered, not crashed on
        deep = b"[" * 100000 + b"]" * 100000
        self.refused(make().split(b"\n")[0] + b"\n" + deep + b"\n" + b'{"type":"done","examples":1}\n')

    def test_a_full_file_fits_the_size_limit(self):
        data = make(examples=[example(k) for k in range(check.MAX_EXAMPLES)])
        self.assertLess(len(data), check.MAX_BYTES)
        self.assertEqual(check.check_file(data, "anon", KEY, BATCH)[1], check.MAX_EXAMPLES)


def tree(**over):
    street = {"bet": [{"PotPct": 33.0}, {"PotPct": 75.0}], "raise": [{"PrevMult": 3.0}, "AllIn"], "donk": []}
    t = {"oop": [dict(street) for _ in range(3)], "ip": [dict(street) for _ in range(3)],
         "allin_threshold": 0.67, "add_allin": False, "max_raises": 3}
    t.update(over)
    return t


def own(k=0, **over):
    """An example of a user's own solve: its menu is "own" and its bet sizes come with it."""
    e = example(k, menu="own", tree=tree(), iterations=2400, exploit_pct_pot=0.29,
                range=[[1.0] + [0.0] * 168, [0.5] * 169])
    e.update(over)
    return e


def make2(examples=None, header=None, **kw):
    """A version 2 file: the header names no menu, each example names its own."""
    examples = [own(0), example(1, menu="lean-v2")] if examples is None else examples
    data = make(examples=examples, **kw)
    head, rest = data.split(b"\n", 1)
    h = json.loads(head)
    for k in ("menu", "target_pct", "max_iterations", "tokens"):
        del h[k]
    h["format_version"] = 2
    h.update(header or {})
    return json.dumps(h).encode() + b"\n" + rest


class Version2(Check):
    def test_an_own_solve_passes_with_its_bet_sizes_beside_one_of_the_pools_menu(self):
        self.assertEqual(check.check_file(make2(), "anon", KEY, BATCH)[1], 2)
        # a full file of own solves fits the size limit
        data = make2(examples=[own(k) for k in range(check.MAX_EXAMPLES)])
        self.assertLess(len(data), check.MAX_BYTES)
        self.assertEqual(check.check_file(data, "anon", KEY, BATCH)[1], check.MAX_EXAMPLES)
        # version 1 files are still taken as they were
        self.assertEqual(check.check_file(make(), "anon", KEY, BATCH)[1], 2)

    def test_the_header_names_no_menu_and_each_example_names_one(self):
        self.refused(make2(header={"menu": "lean-v2"}))
        self.refused(make2(header={"format_version": 3}))
        self.refused(make2(header={"format_version": True}))
        for e in (example(1), example(1, menu="other"), example(1, menu=None), example(1, menu=["own"]),
                  example(1, menu="lean-v2", tree=tree()),      # bet sizes on the pool's menu
                  {k: v for k, v in own(1).items() if k != "tree"},   # an own solve without them
                  example(1, menu="lean-v2", iterations=5000),  # the pool's round limit still holds there
                  own(1, exploit_pct_pot=1.5), own(1, hand="AhKh"), own(1, actions=["bet 3"])):
            why = self.refused(make2(examples=[own(0), e]))
            self.assertTrue(why.startswith("line 3"), why)
        # a version 1 file has no such fields
        self.refused(make(examples=[example(0), own(1)]))
        self.refused(make(examples=[example(0), example(1, menu="lean-v2")]))

    def test_bet_sizes_are_short_lists_of_sane_sizes_and_nothing_else(self):
        street = tree()["oop"][0]

        def with_street(**over):
            t = tree()
            t["ip"][1] = dict(street, **over)
            return t
        bad = [
            "33 75", [], {}, tree(note="x"), {k: v for k, v in tree().items() if k != "ip"},
            tree(allin_threshold=67), tree(allin_threshold="0.67"), tree(add_allin="no"),
            tree(max_raises=40), tree(max_raises=2.5), tree(oop=tree()["oop"][:2]), tree(ip="x"),
            with_street(bet=[{"PotPct": 33.0}] * 9), with_street(bet="33"), with_street(bet=[33]),
            with_street(bet=[{"PotPct": 0}]), with_street(bet=[{"PotPct": -5}]), with_street(bet=[{"PotPct": 1e9}]),
            with_street(bet=[{"PotPct": "33"}]), with_street(bet=[{"PotPct": 33.0, "x": 1}]),
            with_street(bet=[{"PrevMult": 3.0}]),                # a multiple is a raise size only
            with_street(**{"raise": [{"PrevMult": 1.0}]}), with_street(**{"raise": [{"PrevMult": 1e6}]}),
            with_street(bet=["allin"]), with_street(bet=[{"Exec": "rm"}]), with_street(extra=[]),
            with_street(bet=[{"Geometric": [0, None]}]),         # the app never sends its size "e"
            {k: v for k, v in street.items() if k != "donk"},
        ]
        for t in bad:
            why = self.refused(make2(examples=[own(0), own(1, tree=t)]))
            self.assertTrue(why.startswith("line 3"), (why, t))


class Relay(unittest.TestCase):
    def setUp(self):
        self.clock = [1_000_000.0]
        self.limits = relay.Limits(now=lambda: self.clock[0])
        self.published = []
        self.fail = False

        def publish(sender, batch, examples, gz):
            if self.fail:
                raise RuntimeError("hub down")
            self.published.append((sender, batch, examples, gz))
            return "https://hub.invalid/pr/1"

        self.server = relay.serve(0, self.limits, publish, host="127.0.0.1")
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def post(self, data, name="anon", key=KEY, batch=BATCH, path="/upload", headers=None):
        h = {"Content-Type": "application/x-ndjson", "X-GTOpen-Name": name, "X-GTOpen-Key": key,
             "X-GTOpen-Batch": batch}
        h.update(headers or {})
        req = urllib.request.Request(self.url + path, data=data, headers=h, method="POST")
        try:
            with urllib.request.urlopen(req, timeout=20) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"{}")

    def test_health_says_which_file_versions_it_reads(self):
        # the app asks before it sends a version 2 file (relay_reads in crates/server/src/share.rs)
        with urllib.request.urlopen(self.url + "/health") as r:
            said = json.loads(r.read())
        self.assertEqual((said["ok"], said["formats"]), (True, [1, 2]))

    def test_a_good_file_becomes_one_gzipped_file_in_the_senders_folder(self):
        data = make()
        status, body = self.post(data)
        self.assertEqual((status, body["ok"], body["examples"]), (200, True, 2))
        (sender, batch, examples, gz), = self.published
        self.assertEqual((sender, batch, examples), (check.sender_of("anon", KEY), BATCH, 2))
        self.assertEqual(gzip.decompress(gz), data)
        # the same file again (the app lost the answer): taken as done, not published twice
        self.assertEqual(self.post(data)[0], 200)
        self.assertEqual(len(self.published), 1)

    def test_a_bad_file_is_refused_and_nothing_is_published(self):
        self.assertEqual(self.post(make(examples=[example(pot_bb=-1)]))[0], 422)
        self.assertEqual(self.post(make(), name="two words")[0], 400)
        self.assertEqual(self.post(make(), key="nope")[0], 400)
        self.assertEqual(self.post(b"x" * 10, headers={"Content-Length": str(check.MAX_BYTES + 1)})[0], 413)
        self.assertEqual(self.post(make(), path="/other")[0], 404)
        self.assertEqual(self.published, [])
        with urllib.request.urlopen(self.url + "/health", timeout=10) as r:
            self.assertTrue(json.loads(r.read())["ok"])

    def test_one_sender_and_one_address_can_only_send_so_much(self):
        for k in range(relay.PER_SENDER_HOUR):
            self.assertEqual(self.post(make(batch=f"b179694{k:04d}-0000"), batch=f"b179694{k:04d}-0000")[0], 200)
        status, body = self.post(make(batch="b1796949999-0000"), batch="b1796949999-0000")
        self.assertEqual(status, 429)
        self.assertIn("tried again later", body["error"])
        # another sender from the same address still gets through, up to the address's own limit
        other = "ab" * 16
        left = relay.PER_ADDRESS_HOUR - relay.PER_SENDER_HOUR
        for k in range(left):
            b = f"b179695{k:04d}-0000"
            self.assertEqual(self.post(make(key=other, batch=b), key=other, batch=b)[0], 200)
        third = "cd" * 16
        self.assertEqual(self.post(make(key=third), key=third)[0], 429)
        # an hour later there is room again
        self.clock[0] += relay.HOUR + 1
        self.assertEqual(self.post(make(key=third), key=third)[0], 200)
        # a refused file does not use up a sender's room
        fourth = "ef" * 16
        for _ in range(relay.PER_SENDER_HOUR + 3):
            self.assertEqual(self.post(make(key=fourth, examples=[example(pot_bb=-1)]), key=fourth,
                                       headers={"X-Forwarded-For": "203.0.113.9"})[0], 422)
        self.assertEqual(self.post(make(key=fourth), key=fourth, headers={"X-Forwarded-For": "203.0.113.9"})[0], 200)

    def test_when_the_dataset_cannot_be_reached_the_app_is_told_to_try_again(self):
        self.fail = True
        status, body = self.post(make())
        self.assertEqual(status, 503)
        self.assertNotIn("hub down", json.dumps(body))
        self.fail = False
        self.assertEqual(self.post(make())[0], 200)

    def test_nothing_about_who_sent_is_kept_as_it_came(self):
        self.post(make(), headers={"X-Forwarded-For": "203.0.113.77, 10.0.0.1"})
        kept = json.dumps([list(self.limits.times), [list(k) for k in self.limits.taken]])
        self.assertNotIn("203.0.113.77", kept)
        self.assertNotIn(KEY, kept)


class Deploy(unittest.TestCase):
    """deploy.py reads what a token may do before it is installed."""

    def report(self, answer):
        import deploy

        class Api:
            def __init__(self, token=None):
                pass

            def whoami(self):
                if isinstance(answer, Exception):
                    raise answer
                return answer

        return deploy.token_report(Api, "hf_x")

    def fine(self, scoped, global_=()):
        return {"auth": {"accessToken": {"role": "fineGrained",
                                         "fineGrained": {"global": list(global_), "scoped": scoped}}}}

    def scope(self, name, perms, kind="dataset"):
        return {"entity": {"type": kind, "name": name}, "permissions": perms}

    def test_the_narrow_token_passes_without_a_word(self):
        import deploy
        ok = self.fine([self.scope(deploy.DATASET, ["repo.content.read", "discussion.write"])])
        self.assertEqual(self.report(ok), ([], []))

    def test_a_token_that_can_do_more_or_less_is_said(self):
        import deploy
        problems, _ = self.report({"auth": {"accessToken": {"role": "write"}}})
        self.assertIn("far more than the relay needs", problems[0])
        problems, _ = self.report(RuntimeError("401"))
        self.assertIn("does not accept", problems[0])
        problems, _ = self.report(self.fine([self.scope(deploy.DATASET, ["repo.content.read"])]))
        self.assertIn("cannot open pull requests", problems[0])
        problems, warnings = self.report(self.fine(
            [self.scope(deploy.DATASET, ["discussion.write", "repo.write"]), self.scope("me/other", ["repo.write"], "model")],
            ["inference.serverless.write"]))
        self.assertEqual(problems, [])
        self.assertEqual(len(warnings), 3)
        # a shape this script does not know is never a silent pass
        _, warnings = self.report(self.fine([]))
        self.assertIn("could not be read", warnings[0])


if __name__ == "__main__":
    unittest.main()
