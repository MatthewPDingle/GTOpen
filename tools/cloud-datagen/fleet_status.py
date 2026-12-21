#!/usr/bin/env python3
"""Summarize GTOpen cloud datagen worker slots and Drive output stats.

Usage:
    python tools/cloud-datagen/fleet_status.py --drive-root /content/drive/MyDrive/GTOpen-Datagen --contributor MatthewPDingle
"""

from __future__ import annotations

import argparse
import datetime
import json
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence

from colab_worker import count_local_job_stats


def parse_utc(ts: str) -> Optional[datetime.datetime]:
    try:
        return datetime.datetime.strptime(ts, "%Y-%m-%dT%H:%M:%SZ").replace(
            tzinfo=datetime.timezone.utc
        )
    except (TypeError, ValueError):
        return None


def load_slot_statuses(drive_root: Path) -> List[Dict[str, Any]]:
    status_dir = drive_root / "status"
    if not status_dir.is_dir():
        return []
    rows: List[Dict[str, Any]] = []
    for p in sorted(status_dir.glob("slot-*.json")):
        try:
            rows.append(json.loads(p.read_text(encoding="utf-8")))
        except (OSError, json.JSONDecodeError):
            continue
    rows.sort(key=lambda r: int(r.get("worker_slot", 0)))
    return rows


def format_report(
    drive_root: Path,
    contributor: Optional[str] = None,
    now: Optional[datetime.datetime] = None,
) -> str:
    now = now or datetime.datetime.now(datetime.timezone.utc)
    rows = load_slot_statuses(drive_root)
    lines: List[str] = []
    lines.append(f"GTOpen Cloud Datagen Fleet  ({drive_root})")
    lines.append("=" * 72)

    if (drive_root / "STOP").exists():
        lines.append("NOTICE: Global STOP file is present in Drive root (workers paused).")

    if not rows:
        lines.append("No worker status files found yet.")
    else:
        lines.append(
            f"{'SLOT':<6} {'STATE':<11} {'GPU':<18} {'MIX':<6} {'ELAPSED':<8} "
            f"{'JOBS':<6} {'EST CCU':<8} {'HEARTBEAT'}"
        )
        lines.append("-" * 72)
        total_ccu = 0.0
        total_session_jobs = 0
        for r in rows:
            slot = r.get("worker_slot", "?")
            state = str(r.get("state", "unknown"))
            updated = parse_utc(str(r.get("updated_utc", "")))
            age_str = "unknown"
            if updated is not None:
                age_min = max(0.0, (now - updated).total_seconds() / 60.0)
                age_str = f"{age_min:.0f}m ago"
                if state == "running" and age_min > 15.0:
                    state = "stale?"
            gpu = r.get("gpu") or {}
            gpu_name = str(gpu.get("name", "CPU")).replace("NVIDIA ", "")[:18]
            mix = f"m{r.get('target_mix_id', '?')}"
            elapsed = f"{float(r.get('elapsed_hours', 0.0)):.1f}h"
            jobs = int(r.get("session_jobs_finished", 0))
            ccu = float(r.get("est_ccu_used", 0.0))
            total_ccu += ccu
            total_session_jobs += jobs
            lines.append(
                f"{str(slot):<6} {state:<11} {gpu_name:<18} {mix:<6} {elapsed:<8} "
                f"{jobs:<6} {ccu:<8.1f} {age_str}"
            )
            last_up = r.get("last_upload")
            if last_up:
                lines.append(f"       last upload: {last_up}")
            if contributor is None and r.get("contributor"):
                contributor = str(r["contributor"])
        lines.append("-" * 72)
        lines.append(
            f"Recorded sessions total: {total_session_jobs} jobs | ~{total_ccu:.1f} estimated CCUs"
        )

    if contributor:
        stats = {"finished_total": 0, "uploaded_total": 0, "pending_upload": 0, "partial": 0}
        for out_dir in sorted((drive_root / "datagen_out").glob("slot-*")):
            for key, n in count_local_job_stats(out_dir, contributor).items():
                stats[key] += n
        lines.append(
            f"Drive outputs ({contributor}): {stats['finished_total']} finished "
            f"({stats['uploaded_total']} uploaded, {stats['pending_upload']} pending upload, "
            f"{stats['partial']} in-progress .part)"
        )

    return "\n".join(lines)


def main(argv: Optional[Sequence[str]] = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--drive-root",
        default="/content/drive/MyDrive/GTOpen-Datagen",
        help="Persistent directory on Google Drive",
    )
    ap.add_argument("--contributor", default=None, help="GitHub login (inferred from status if omitted)")
    args = ap.parse_args(argv)
    print(format_report(Path(args.drive_root), args.contributor))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
