#!/usr/bin/env python3
"""Unit tests for tools/cloud-datagen (no GPU or network required)."""

from __future__ import annotations

import ast
import datetime
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))

import colab_worker as cw  # noqa: E402
import fleet_status as fs  # noqa: E402


class TestColabWorker(unittest.TestCase):
    def test_validate_login(self):
        self.assertEqual(cw.validate_login("MatthewPDingle"), "MatthewPDingle")
        self.assertEqual(cw.validate_login(" user_01-x "), "user_01-x")
        for bad in ("", "   ", "bad name", "a/b", "name@host"):
            with self.assertRaises(ValueError):
                cw.validate_login(bad)

    def test_normalize_mix_mode(self):
        self.assertEqual(cw.normalize_mix_mode("auto"), "auto")
        self.assertEqual(cw.normalize_mix_mode("latest"), "auto")
        self.assertEqual(cw.normalize_mix_mode("mix4"), "4")
        self.assertEqual(cw.normalize_mix_mode("3way"), "4")
        self.assertEqual(cw.normalize_mix_mode("mix3"), "3")
        self.assertEqual(cw.normalize_mix_mode("HU"), "3")
        self.assertEqual(cw.normalize_mix_mode("5"), "5")
        with self.assertRaises(ValueError):
            cw.normalize_mix_mode("mix0")
        with self.assertRaises(ValueError):
            cw.normalize_mix_mode("invalid")

    def test_job_id_round_trip_and_block_bounds(self):
        base = 12345 << 24
        for mix_id in (3, 4):
            for k in (0, 1, cw.DEFAULT_CLOUD_OFFSET, cw.DEFAULT_CLOUD_OFFSET + 7):
                jid = cw.mix_job_id(base, mix_id, k)
                # Must stay inside [base, base + BLOCK) below MIX_SHIFT (validate.py invariant).
                low = jid % (1 << cw.MIX_SHIFT)
                self.assertGreaterEqual(low, base)
                self.assertLess(low, base + cw.BLOCK)
                self.assertEqual(cw.job_id_to_mix_and_k(jid, base), (mix_id, k))
        # Different contributor block returns None
        other_jid = cw.mix_job_id((12346 << 24), 4, 1_000_000)
        self.assertIsNone(cw.job_id_to_mix_and_k(other_jid, base))

    def test_compute_start_k_skips_done_and_isolates_slots(self):
        base = 777 << 24
        mix_id = 4
        # Desktop jobs k=0..500 must not affect cloud lane.
        desktop_done = {cw.mix_job_id(base, mix_id, k) for k in range(500)}
        # Cloud slot 0 already finished first two jobs (1_000_000 and 1_000_008),
        # while slot 1 finished 1_000_001.
        cloud_done = {
            cw.mix_job_id(base, mix_id, 1_000_000),
            cw.mix_job_id(base, mix_id, 1_000_008),
            cw.mix_job_id(base, mix_id, 1_000_001),
        }
        # Also include a Mix 3 job in slot 0 to verify mixes stay independent.
        mix3_done = {cw.mix_job_id(base, 3, 1_000_016)}
        all_done = desktop_done | cloud_done | mix3_done

        self.assertEqual(
            cw.compute_start_k(base, mix_id, 1_000_000, 0, 8, all_done),
            1_000_016,
        )
        self.assertEqual(
            cw.compute_start_k(base, mix_id, 1_000_000, 1, 8, all_done),
            1_000_009,
        )
        self.assertEqual(
            cw.compute_start_k(base, mix_id, 1_000_000, 2, 8, all_done),
            1_000_002,
        )

    def test_compute_start_k_resumes_partial_3way_job(self):
        base = 777 << 24
        mix_id = 4
        done = {cw.mix_job_id(base, mix_id, 1_000_000)}
        # Slot 0 has an interrupted .part at 1_000_008; slot 1 has one at 1_000_001.
        partial = {
            cw.mix_job_id(base, mix_id, 1_000_008),
            cw.mix_job_id(base, mix_id, 1_000_001),
            # Already-finished job with leftover .part should be ignored.
            cw.mix_job_id(base, mix_id, 1_000_000),
        }
        self.assertEqual(
            cw.compute_start_k(base, mix_id, 1_000_000, 0, 8, done, partial),
            1_000_008,
        )
        self.assertEqual(
            cw.compute_start_k(base, mix_id, 1_000_000, 1, 8, done, partial),
            1_000_001,
        )

    def test_build_pinned_mixes_preserves_mix3_verbatim(self):
        src = REPO_ROOT / "tools" / "datagen" / "mixes.json"
        orig = json.loads(src.read_text(encoding="utf-8"))
        orig_by_id = {int(m["id"]): m for m in orig["mixes"]}

        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "pinned.json"
            cw.build_pinned_mixes_file(src, 3, out)
            pinned = json.loads(out.read_text(encoding="utf-8"))
            by_id = {int(m["id"]): m for m in pinned["mixes"]}

            # Mix 3 must remain byte-for-byte equal to the published mix.
            self.assertEqual(by_id[3], orig_by_id[3])
            self.assertFalse(by_id[3].get("withdrawn", False))
            # Mix 4 must be marked withdrawn so solve-cli chooses Mix 3.
            self.assertTrue(by_id[4].get("withdrawn"))

            with self.assertRaises(ValueError):
                cw.build_pinned_mixes_file(src, 999, out)

    def test_resolve_target_mix_id(self):
        src = REPO_ROOT / "tools" / "datagen" / "mixes.json"
        # GPU with 24 GB (L4) or 40 GB (A100) picks Mix 4 under auto.
        self.assertEqual(cw.resolve_target_mix_id(src, "auto", True, 24.0), 4)
        self.assertEqual(cw.resolve_target_mix_id(src, "auto", True, 40.0), 4)
        # CPU (0 GB card) passes Mix 4 (min_card_gb=6) and picks Mix 3.
        self.assertEqual(cw.resolve_target_mix_id(src, "auto", False, 0.0), 3)
        # Explicit pins always return requested id.
        self.assertEqual(cw.resolve_target_mix_id(src, "3", True, 80.0), 3)
        self.assertEqual(cw.resolve_target_mix_id(src, "4", True, 80.0), 4)

    def test_stop_files_and_local_job_stats(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertIsNone(cw.stop_file_present(root, 0))
            (root / "STOP-slot-1").write_text("", encoding="utf-8")
            self.assertIsNone(cw.stop_file_present(root, 0))
            self.assertIsNotNone(cw.stop_file_present(root, 1))
            (root / "STOP").write_text("", encoding="utf-8")
            self.assertIsNotNone(cw.stop_file_present(root, 0))

            out_dir = root / "datagen_out"
            udir = out_dir / "tester"
            udir.mkdir(parents=True)
            (udir / "job3-100.jsonl").write_text("{}\n", encoding="utf-8")
            (udir / "job3-100.jsonl.uploaded").write_text("pr\n", encoding="utf-8")
            (udir / "job-200.jsonl").write_text("{}\n", encoding="utf-8")
            (udir / "job3-101.jsonl.part").write_text("{}\n", encoding="utf-8")

            done, part = cw.scan_local_jobs(out_dir, "tester")
            self.assertEqual(done, {100, 200})
            self.assertEqual(part, {101})

            stats = cw.count_local_job_stats(out_dir, "tester")
            self.assertEqual(
                stats,
                {"finished_total": 2, "uploaded_total": 1, "pending_upload": 1, "partial": 1},
            )

    def test_slots_keep_their_jobs_apart(self):
        # upload.py sends every unmarked job of its folder, so no two slots may share one.
        sys.path.insert(0, str(REPO_ROOT / "tools" / "datagen"))
        import upload

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for slot in (0, 1):
                udir = cw.slot_out_dir(root, slot) / "tester"
                udir.mkdir(parents=True)
                (udir / f"job3-{slot}.jsonl").write_text("{}\n", encoding="utf-8")
            for slot in (0, 1):
                found = upload.finished_jobs(str(cw.slot_out_dir(root, slot)), "tester")
                self.assertEqual([os.path.basename(p) for p in found], [f"job3-{slot}.jsonl"])
            (cw.slot_out_dir(root, 1) / "tester" / "job3-1.jsonl.uploaded").write_text("pr\n", encoding="utf-8")
            self.assertIn("2 finished (1 uploaded, 1 pending upload", fs.format_report(root, "tester"))

    def test_build_cuda_env_and_command(self):
        env = cw.build_cuda_env(
            base_env={"LD_LIBRARY_PATH": "/existing/lib"},
            lib_dirs=["/usr/local/cuda/lib64", "/usr/lib64-nvidia"],
            mix_url="/tmp/pinned.json",
            mix_dir=Path("/tmp/pin-dir"),
            hf_token="hf_test_token",
        )
        self.assertEqual(
            env["LD_LIBRARY_PATH"],
            "/usr/local/cuda/lib64:/usr/lib64-nvidia:/existing/lib",
        )
        self.assertEqual(env["GTOPEN_MIX_URL"], "/tmp/pinned.json")
        self.assertEqual(env["GTOPEN_MIX_DIR"], str(Path("/tmp/pin-dir")))
        self.assertEqual(env["HF_TOKEN"], "hf_test_token")
        self.assertEqual(env["HUGGING_FACE_HUB_TOKEN"], "hf_test_token")

        cmd = cw.build_solve_command(
            binary=Path("/content/GTOpen/target/release/solve-cli"),
            login="MatthewPDingle",
            out_dir=Path("/drive/datagen_out"),
            start_k=1_000_001,
            total_workers=8,
            remaining_hours=22.5,
            jobs=2,
            max_vram=22.0,
            reserve_gb=0.5,
            max_minutes=45.0,
        )
        self.assertIn("--worker", cmd)
        self.assertEqual(cmd[cmd.index("--worker") + 1], "1000001")
        self.assertEqual(cmd[cmd.index("--workers") + 1], "8")
        self.assertEqual(cmd[cmd.index("--jobs") + 1], "2")
        self.assertEqual(cmd[cmd.index("--max-vram") + 1], "22")
        self.assertEqual(cmd[cmd.index("--reserve-gb") + 1], "0.5")
        self.assertEqual(cmd[cmd.index("--max-minutes") + 1], "45")

    def test_fleet_status_report(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sdir = root / "status"
            sdir.mkdir()
            now = datetime.datetime(2026, 12, 22, 12, 0, 0, tzinfo=datetime.timezone.utc)
            (sdir / "slot-0.json").write_text(
                json.dumps(
                    {
                        "updated_utc": "2026-12-22T11:58:00Z",
                        "state": "running",
                        "contributor": "MatthewPDingle",
                        "worker_slot": 0,
                        "target_mix_id": 4,
                        "gpu": {"name": "NVIDIA A100-SXM4-40GB"},
                        "elapsed_hours": 3.5,
                        "est_ccu_used": 43.75,
                        "session_jobs_finished": 2,
                        "last_upload": "2026-12-22T11:50:00Z (ok): opened pr/99",
                    }
                ),
                encoding="utf-8",
            )
            report = fs.format_report(root, now=now)
            self.assertIn("A100-SXM4-40GB", report)
            self.assertIn("m4", report)
            self.assertIn("running", report)
            self.assertIn("43.8", report)
            self.assertIn("opened pr/99", report)

    def test_ensure_binary_keeps_cargo_path_with_cuda_env(self):
        # Regression test for fresh Colab VMs where cuda_env["PATH"] does not contain ~/.cargo/bin.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo_dir = root / "repo"
            cache_dir = root / "cache"
            (repo_dir / "target" / "release").mkdir(parents=True)
            local_bin = repo_dir / "target" / "release" / "solve-cli"
            cargo_bin = str(Path.home() / ".cargo" / "bin")
            cuda_env = {
                "PATH": "/usr/local/bin:/usr/bin:/bin",
                "LD_LIBRARY_PATH": "/usr/local/cuda/lib64:/usr/lib64-nvidia",
            }
            captured = {}

            def fake_run_logged(cmd, logger, *, cwd=None, env=None, shell=False):
                captured["cmd"] = cmd
                captured["env"] = dict(env or {})
                local_bin.write_text("#!/bin/sh\necho 0\n", encoding="utf-8")
                return 0

            def fake_verify(binary, env):
                return binary.is_file()

            with (
                mock.patch.object(cw, "git_head_sha", return_value="abc123456789"),
                mock.patch.object(cw, "verify_binary", side_effect=fake_verify),
                mock.patch.object(cw, "run_logged", side_effect=fake_run_logged),
                mock.patch.object(
                    cw,
                    "ensure_rust_toolchain",
                    side_effect=lambda logger, min_minor=98, base_env=None: {
                        **(base_env or {}),
                        "PATH": os.pathsep.join([cargo_bin, (base_env or {}).get("PATH", "")]),
                    },
                ),
            ):
                built = cw.ensure_binary(
                    repo_dir=repo_dir,
                    cache_dir=cache_dir,
                    has_gpu=True,
                    cuda_env=cuda_env,
                    target_cpu="x86-64-v3",
                    logger=lambda _msg: None,
                )

            self.assertEqual(built, local_bin)
            self.assertTrue(captured["env"]["PATH"].startswith(cargo_bin))
            self.assertEqual(captured["env"]["LD_LIBRARY_PATH"], cuda_env["LD_LIBRARY_PATH"])
            self.assertEqual(captured["env"]["RUSTFLAGS"], "-C target-cpu=x86-64-v3")
            self.assertIn("--features", captured["cmd"])
            self.assertIn("gpu", captured["cmd"])

    def test_colab_notebook_valid_json_and_python_syntax(self):
        nb_path = HERE / "GTOpen_Colab_Datagen.ipynb"
        nb = json.loads(nb_path.read_text(encoding="utf-8"))
        self.assertEqual(nb["nbformat"], 4)
        self.assertGreaterEqual(len(nb["cells"]), 5)
        code_cells = [c for c in nb["cells"] if c["cell_type"] == "code"]
        self.assertGreaterEqual(len(code_cells), 4)
        for cell in code_cells:
            src = "".join(cell["source"])
            ast.parse(src)


if __name__ == "__main__":
    unittest.main()
