#!/usr/bin/env python3
"""Unattended Google Colab / Linux GPU worker for GTOpen pooled datagen.

Designed to run inside Google Colab (including Ultra 24h background execution)
or on any headless Linux NVIDIA GPU host, with persistent state on Google Drive:

  - Caches the compiled CUDA `solve-cli` binary in Drive keyed by git commit SHA
    and portable `x86-64-v3` CPU target (avoiding SIGILL across Colab VM hosts).
  - Runs in a disjoint cloud job lane (default offset 1,000,000 inside your
    16.7M contributor block) so it never collides with a home desktop running
    from k = 0, and supports multiple concurrent Colab runtimes via
    `--worker-slot` / `--total-workers`.
  - Pre-scans both Drive and the Hugging Face dataset (`GTOpen/gtopen-leaf-values`)
    so jobs already merged or finished are skipped automatically while any
    in-progress 3-player `.part` job resumes cleanly from its last example.
  - Supports `auto` (tracks master `mixes.json`, currently Mix 6 turn spots),
    `mix6` (turn spots), `mix4` (3-player), or `mix3` (HU big-card) via an
    isolated mix-pin file that leaves the pinned mix byte-for-byte identical
    for validator parity.
  - Runs periodic Hugging Face uploads (`tools/datagen/upload.py`), a stall
    watchdog, Drive `STOP` file handling, and graceful shutdown before Colab's
    24h runtime cutoff so finished jobs are always uploaded.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Sequence, Set, Tuple

BLOCK = 1 << 24
MIX_SHIFT = 44
DEFAULT_CLOUD_OFFSET = 1_000_000
DEFAULT_TOTAL_WORKERS = 8
DEFAULT_TARGET_CPU = "x86-64-v3"
DEFAULT_HF_REPO = "GTOpen/gtopen-leaf-values"
KEEP_CACHED_BINARIES = 3

JOB_FILE_RE = re.compile(r"^(?:job|job3|jobt)-(\d+)\.jsonl(?:\.gz)?$")
PART_FILE_RE = re.compile(r"^(?:job|job3|jobt)-(\d+)\.jsonl\.part$")

# Approximate Google Colab Compute Unit burn rates per hour (for telemetry only).
ESTIMATED_CCU_PER_HOUR = (
    ("H100", 20.0),
    ("A100", 12.5),
    ("L4", 3.8),
    ("V100", 5.5),
    ("T4", 1.4),
)


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def local_ts() -> str:
    return datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S")


def repo_root_from_script() -> Path:
    return Path(__file__).resolve().parent.parent.parent


def validate_login(login: str) -> str:
    login = login.strip()
    if not login or not re.fullmatch(r"[A-Za-z0-9_-]+", login):
        raise ValueError(
            f"invalid contributor login {login!r}: use letters, digits, '-' or '_' only"
        )
    return login


def normalize_mix_mode(mode: str) -> str:
    raw = mode.strip().lower()
    aliases = {
        "auto": "auto",
        "latest": "auto",
        "mix6": "6",
        "turn": "6",
        "mix4": "4",
        "3way": "4",
        "3p": "4",
        "three": "4",
        "mix3": "3",
        "hu": "3",
        "2way": "3",
    }
    if raw in aliases:
        return aliases[raw]
    if raw.startswith("mix") and raw[3:].isdigit() and int(raw[3:]) >= 1:
        return str(int(raw[3:]))
    if raw.isdigit() and int(raw) >= 1:
        return str(int(raw))
    raise ValueError(
        f"unsupported mix mode {mode!r}: expected 'auto', 'mix6'/'turn', 'mix4'/'3way', 'mix3'/'hu', or a positive mix id"
    )


def estimate_ccu_rate(gpu_name: str) -> Optional[float]:
    upper = (gpu_name or "").upper()
    for token, rate in ESTIMATED_CCU_PER_HOUR:
        if token in upper:
            return rate
    return None


def detect_gpu() -> Dict[str, object]:
    """Return GPU info from nvidia-smi, or CPU fallback metadata."""
    try:
        proc = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=name,memory.total,memory.free,driver_version",
                "--format=csv,noheader,nounits",
            ],
            capture_output=True,
            text=True,
            timeout=15,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            first = proc.stdout.strip().splitlines()[0]
            parts = [p.strip() for p in first.split(",")]
            if len(parts) >= 4:
                name = parts[0]
                total_mb = int(float(parts[1]))
                free_mb = int(float(parts[2]))
                driver = parts[3]
                return {
                    "has_gpu": True,
                    "name": name,
                    "total_mb": total_mb,
                    "free_mb": free_mb,
                    "total_gb": round(total_mb / 1024.0, 1),
                    "driver": driver,
                    "est_ccu_per_hr": estimate_ccu_rate(name),
                }
    except (FileNotFoundError, subprocess.SubprocessError, ValueError):
        pass
    return {
        "has_gpu": False,
        "name": "CPU",
        "total_mb": 0,
        "free_mb": 0,
        "total_gb": 0.0,
        "driver": "",
        "est_ccu_per_hr": 0.0,
    }


def find_cuda_lib_dirs(extra_dirs: Sequence[Path] = ()) -> List[str]:
    """Locate directories holding CUDA / NVRTC shared libraries on Linux."""
    candidates: List[Path] = [
        *extra_dirs,
        Path.home() / ".local" / "cuda-nvrtc" / "nvidia" / "cuda_nvrtc" / "lib",
        Path("/usr/local/cuda/lib64"),
        Path("/usr/local/cuda/targets/x86_64-linux/lib"),
        Path("/usr/lib64-nvidia"),
    ]
    for p in sorted(Path("/usr/local").glob("cuda-12*/lib64"), reverse=True):
        candidates.append(p)
    candidates.append(Path("/usr/lib/x86_64-linux-gnu"))

    found: List[str] = []
    seen: Set[str] = set()
    for d in candidates:
        s = str(d)
        if s not in seen and d.is_dir():
            seen.add(s)
            found.append(s)
    return found


def has_nvrtc_library(lib_dirs: Sequence[str]) -> bool:
    for d in lib_dirs:
        p = Path(d)
        if any(p.glob("libnvrtc.so.12*")) or (p / "libnvrtc.so").exists():
            return True
    return False


def ensure_nvrtc(logger) -> List[str]:
    """Ensure libnvrtc.so.12 is discoverable, installing via pip if missing."""
    lib_dirs = find_cuda_lib_dirs()
    if has_nvrtc_library(lib_dirs):
        return lib_dirs
    target = Path.home() / ".local" / "cuda-nvrtc"
    logger(f"libnvrtc.so.12 not found in standard CUDA dirs; installing nvidia-cuda-nvrtc-cu12 into {target}")
    run_logged(
        [
            sys.executable,
            "-m",
            "pip",
            "install",
            "--quiet",
            "--target",
            str(target),
            "nvidia-cuda-nvrtc-cu12",
        ],
        logger,
    )
    return find_cuda_lib_dirs([target / "nvidia" / "cuda_nvrtc" / "lib"])


def build_cuda_env(
    base_env: Optional[Dict[str, str]] = None,
    lib_dirs: Sequence[str] = (),
    mix_url: Optional[str] = None,
    mix_dir: Optional[Path] = None,
    hf_token: Optional[str] = None,
) -> Dict[str, str]:
    env = dict(base_env if base_env is not None else os.environ)
    if lib_dirs:
        existing = env.get("LD_LIBRARY_PATH", "")
        parts = [d for d in lib_dirs if d]
        if existing:
            parts.extend(p for p in existing.split(":") if p and p not in parts)
        env["LD_LIBRARY_PATH"] = ":".join(parts)
    if mix_url:
        env["GTOPEN_MIX_URL"] = mix_url
    if mix_dir is not None:
        env["GTOPEN_MIX_DIR"] = str(mix_dir)
    if hf_token:
        env["HF_TOKEN"] = hf_token
        env["HUGGING_FACE_HUB_TOKEN"] = hf_token
    return env


def git_head_sha(repo_dir: Path) -> str:
    try:
        out = subprocess.run(
            ["git", "-C", str(repo_dir), "rev-parse", "--short=12", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
            timeout=15,
        )
        return out.stdout.strip()
    except (FileNotFoundError, subprocess.SubprocessError):
        return "unknown"


def verify_binary(binary: Path, env: Dict[str, str]) -> bool:
    """Confirm cached binary runs cleanly on this host CPU (catches SIGILL)."""
    if not binary.is_file():
        return False
    try:
        proc = subprocess.run(
            [str(binary), "datagen", "block", "smoke_check"],
            capture_output=True,
            text=True,
            env=env,
            timeout=20,
        )
        return proc.returncode == 0 and proc.stdout.strip().isdigit()
    except (OSError, subprocess.SubprocessError):
        return False


def run_logged(
    cmd,
    logger,
    *,
    cwd: Optional[Path] = None,
    env: Optional[Dict[str, str]] = None,
    shell: bool = False,
) -> int:
    """Run a subprocess and stream combined stdout+stderr to both console and Drive log."""
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd) if cwd is not None else None,
        env=env,
        shell=shell,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    assert proc.stdout is not None
    for raw_line in proc.stdout:
        text = raw_line.rstrip("\r\n")
        if text:
            logger(text)
    rc = proc.wait()
    if rc != 0:
        raise subprocess.CalledProcessError(rc, cmd)
    return rc


def ensure_rust_toolchain(
    logger,
    min_minor: int = 98,
    base_env: Optional[Dict[str, str]] = None,
) -> Dict[str, str]:
    """Ensure cargo/rustc are on PATH and at least 1.<min_minor>."""
    env = dict(base_env if base_env is not None else os.environ)
    cargo_bin = str(Path.home() / ".cargo" / "bin")
    path_parts = [p for p in env.get("PATH", "").split(os.pathsep) if p]
    if cargo_bin not in path_parts:
        env["PATH"] = os.pathsep.join([cargo_bin, *path_parts])

    def rustc_version() -> Optional[Tuple[int, int]]:
        rustc_exe = shutil.which("rustc", path=env.get("PATH", ""))
        if not rustc_exe:
            return None
        try:
            out = subprocess.run(
                [rustc_exe, "--version"], capture_output=True, text=True, env=env, timeout=15
            )
            m = re.search(r"rustc\s+(\d+)\.(\d+)\.", out.stdout)
            if out.returncode == 0 and m:
                return int(m.group(1)), int(m.group(2))
        except (FileNotFoundError, subprocess.SubprocessError):
            pass
        return None

    ver = rustc_version()
    if ver is None:
        logger("Installing Rust stable toolchain via rustup...")
        run_logged(
            "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | "
            "sh -s -- -y --profile minimal --default-toolchain stable",
            logger,
            env=env,
            shell=True,
        )
        ver = rustc_version()
    elif ver[0] == 1 and ver[1] < min_minor:
        logger(f"Updating Rust toolchain ({ver[0]}.{ver[1]} -> stable)...")
        run_logged(["rustup", "update", "stable"], logger, env=env)
        run_logged(["rustup", "default", "stable"], logger, env=env)
        ver = rustc_version()

    if ver is None:
        raise RuntimeError(f"rustc still not found on PATH after rustup install (PATH={env.get('PATH', '')})")
    logger(f"Using rustc {ver[0]}.{ver[1]} (cargo in {shutil.which('cargo', path=env['PATH']) or cargo_bin})")
    return env


def prune_old_cached_binaries(cache_dir: Path, keep: int = KEEP_CACHED_BINARIES) -> None:
    bins = sorted(
        cache_dir.glob("solve-cli-*"),
        key=lambda p: p.stat().st_mtime if p.exists() else 0.0,
        reverse=True,
    )
    for stale in bins[keep:]:
        try:
            stale.unlink()
        except OSError:
            pass


def ensure_binary(
    repo_dir: Path,
    cache_dir: Path,
    has_gpu: bool,
    cuda_env: Dict[str, str],
    target_cpu: str,
    logger,
) -> Path:
    """Return a working local path to solve-cli, loading from Drive cache when valid."""
    sha = git_head_sha(repo_dir)
    arch_tag = re.sub(r"[^A-Za-z0-9_.-]+", "_", target_cpu)
    mode_tag = "gpu" if has_gpu else "cpu"
    cache_dir.mkdir(parents=True, exist_ok=True)
    cached_path = cache_dir / f"solve-cli-{sha}-{mode_tag}-{arch_tag}"
    local_bin = repo_dir / "target" / "release" / "solve-cli"

    # 1. Try cached Drive binary (copy to fast local SSD before executing).
    if cached_path.is_file():
        local_bin.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(cached_path, local_bin)
        os.chmod(local_bin, 0o755)
        if verify_binary(local_bin, cuda_env):
            logger(f"Loaded cached solve-cli ({cached_path.name})")
            return local_bin
        logger(f"Cached binary {cached_path.name} failed self-check on this host; rebuilding")

    # 2. Try existing local binary if already built.
    if verify_binary(local_bin, cuda_env):
        logger("Using existing local solve-cli binary")
        return local_bin

    # 3. Compile from source with portable target-cpu so cache works across Colab VMs.
    # Start from cuda_env so ~/.cargo/bin added by ensure_rust_toolchain is never overwritten.
    build_env = ensure_rust_toolchain(logger, base_env=cuda_env)
    build_env["RUSTFLAGS"] = f"-C target-cpu={target_cpu}"
    cargo_exe = shutil.which("cargo", path=build_env.get("PATH", "")) or "cargo"
    cmd = [cargo_exe, "build", "--release", "-p", "solver", "--bin", "solve-cli"]
    if has_gpu:
        cmd.extend(["--features", "gpu"])
    logger(f"Building solve-cli ({mode_tag}, target-cpu={target_cpu}, commit={sha})...")
    t0 = time.monotonic()
    run_logged(cmd, logger, cwd=repo_dir, env=build_env)
    elapsed = time.monotonic() - t0
    logger(f"Build finished in {elapsed / 60.0:.1f} min")

    if not verify_binary(local_bin, cuda_env):
        raise RuntimeError(f"built binary failed self-check: {local_bin}")

    tmp = cache_dir / f".{cached_path.name}.tmp.{os.getpid()}"
    shutil.copy2(local_bin, tmp)
    os.chmod(tmp, 0o755)
    os.replace(tmp, cached_path)
    prune_old_cached_binaries(cache_dir)
    logger(f"Cached solve-cli to {cached_path}")
    return local_bin


def build_pinned_mixes_file(source_mixes_path: Path, target_mix_id: int, out_path: Path) -> Path:
    """Create a mixes.json copy where mixes with id > target_mix_id are marked withdrawn.

    The target mix itself is never modified, so its `mix.key()` fingerprint and
    every generated job's inputs match the published `tools/datagen/mixes.json`
    byte-for-byte when checked by `tools/datagen/validate.py`.
    """
    data = json.loads(source_mixes_path.read_text(encoding="utf-8"))
    mixes = data.get("mixes")
    if not isinstance(mixes, list):
        raise ValueError(f"{source_mixes_path}: missing 'mixes' list")

    found_target = False
    pinned_mixes = []
    for m in mixes:
        entry = dict(m)
        mid = int(entry["id"])
        if mid == target_mix_id:
            if entry.get("withdrawn"):
                raise ValueError(f"mix {target_mix_id} is already withdrawn in {source_mixes_path}")
            found_target = True
        elif mid > target_mix_id:
            entry["withdrawn"] = True
        pinned_mixes.append(entry)

    if not found_target:
        raise ValueError(f"mix {target_mix_id} not found in {source_mixes_path}")

    out_data = dict(data)
    out_data["mixes"] = pinned_mixes
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(out_data, indent=2) + "\n", encoding="utf-8")
    return out_path


def resolve_target_mix_id(mixes_path: Path, mix_mode: str, has_gpu: bool, total_gb: float) -> int:
    """Determine which mix id `solve-cli` will solve under `mix_mode`."""
    if mix_mode != "auto":
        return int(mix_mode)
    data = json.loads(mixes_path.read_text(encoding="utf-8"))
    card_cap_gb = int(total_gb * 0.8) if has_gpu else 0
    open_mixes = [m for m in data.get("mixes", []) if not m.get("withdrawn")]
    open_mixes.sort(key=lambda m: int(m["id"]), reverse=True)
    for m in open_mixes:
        min_gb = float(m.get("min_card_gb", 0.0))
        if card_cap_gb >= min_gb:
            return int(m["id"])
    raise ValueError(f"no runnable mix found in {mixes_path} for card_cap_gb={card_cap_gb}")


def mix_job_id(contributor_base: int, mix_id: int, k: int) -> int:
    """Exact mirror of Rust `datagen::mix_job(login, mix, k)`."""
    return (int(mix_id) << MIX_SHIFT) | (int(contributor_base) + (int(k) % BLOCK))


def job_id_to_mix_and_k(job_id: int, contributor_base: int) -> Optional[Tuple[int, int]]:
    """Decode `(mix_id, k)` for a job belonging to `contributor_base`, else None."""
    mix_id = job_id >> MIX_SHIFT
    if mix_id == 0:
        return None
    low = job_id & ((1 << MIX_SHIFT) - 1)
    if not (contributor_base <= low < contributor_base + BLOCK):
        return None
    return mix_id, low - contributor_base


def get_contributor_base(binary: Path, login: str, env: Dict[str, str]) -> int:
    proc = subprocess.run(
        [str(binary), "datagen", "block", login],
        capture_output=True,
        text=True,
        env=env,
        check=True,
        timeout=20,
    )
    return int(proc.stdout.strip())


def scan_local_jobs(out_dir: Path, login: str) -> Tuple[Set[int], Set[int]]:
    """Return `(finished_job_ids, partial_job_ids)` found under `<out>/<login>/`."""
    finished: Set[int] = set()
    partial: Set[int] = set()
    user_dir = out_dir / login
    if not user_dir.is_dir():
        return finished, partial
    for name in os.listdir(user_dir):
        m = JOB_FILE_RE.match(name)
        if m:
            finished.add(int(m.group(1)))
            continue
        pm = PART_FILE_RE.match(name)
        if pm:
            partial.add(int(pm.group(1)))
    return finished, partial


def scan_remote_hf_jobs(hf_repo: str, login: str, hf_token: Optional[str], logger) -> Set[int]:
    """Return job IDs already merged on Hugging Face for `login` (data/, three/ and turn/)."""
    job_ids: Set[int] = set()
    try:
        from huggingface_hub import HfApi
    except ImportError:
        logger("huggingface_hub not installed yet; skipping remote HF pre-scan")
        return job_ids

    api = HfApi(token=hf_token or None)
    prefixes = (f"data/{login}/", f"three/{login}/", f"turn/{login}/")
    try:
        files = api.list_repo_files(repo_id=hf_repo, repo_type="dataset")
    except Exception as exc:
        logger(f"Remote HF pre-scan skipped ({type(exc).__name__}: {exc})")
        return job_ids

    for rel in files:
        if not rel.startswith(prefixes):
            continue
        m = JOB_FILE_RE.match(os.path.basename(rel))
        if m:
            job_ids.add(int(m.group(1)))
    return job_ids


def compute_start_k(
    contributor_base: int,
    mix_id: int,
    cloud_offset: int,
    worker_slot: int,
    total_workers: int,
    finished_job_ids: Iterable[int],
    partial_job_ids: Iterable[int] = (),
) -> int:
    """Choose the first unfinished cloud-lane `k` in this worker's stride.

    - Preserves any unfinished `.part` job in this worker's lane so interrupted
      3-player jobs resume cleanly from their last written example.
    - Advances strictly past any job already finished locally or merged on HF
      in this worker's stride (`k = cloud_offset + worker_slot + n * total_workers`).
    - Stays inside `[0, BLOCK)` so every job passes `validate.py`'s block check.
    """
    if total_workers < 1:
        raise ValueError("total_workers must be >= 1")
    if not (0 <= worker_slot < total_workers):
        raise ValueError(f"worker_slot {worker_slot} must be in 0..{total_workers - 1}")
    if cloud_offset < 0 or cloud_offset + worker_slot >= BLOCK:
        raise ValueError(f"cloud_offset {cloud_offset} + slot {worker_slot} exceeds block size {BLOCK}")

    lane_start = cloud_offset + worker_slot

    def in_my_lane(job_id: int) -> Optional[int]:
        decoded = job_id_to_mix_and_k(job_id, contributor_base)
        if decoded is None:
            return None
        m_id, k = decoded
        if m_id != mix_id or k < lane_start:
            return None
        if (k - lane_start) % total_workers != 0:
            return None
        return k

    done_ks: Set[int] = set()
    for jid in finished_job_ids:
        k = in_my_lane(jid)
        if k is not None:
            done_ks.add(k)

    # If a partial job exists in this worker's lane and isn't already finished, resume it first.
    resumable: List[int] = []
    for jid in partial_job_ids:
        k = in_my_lane(jid)
        if k is not None and k not in done_ks:
            resumable.append(k)
    if resumable:
        return min(resumable)

    # Otherwise start at the smallest unfinished k in our lane (or past the highest done k).
    k = lane_start
    while k in done_ks:
        k += total_workers
        if k >= BLOCK:
            raise RuntimeError("exhausted contributor job block in cloud lane")
    return k


def slot_out_dir(drive_root: Path, worker_slot: int) -> Path:
    """Where one worker slot keeps its jobs: `<drive_root>/datagen_out/slot-<n>`.

    Each slot has a folder of its own because upload.py sends every finished
    job of its folder that has no `.uploaded` mark, and Drive can take minutes
    to show one runtime the marks another has written. With a shared folder two
    runtimes could send the same job; the validator closes the second pull
    request whole, and the new jobs in it, marked as uploaded, never go up again.
    """
    return drive_root / "datagen_out" / f"slot-{worker_slot}"


def stop_file_present(drive_root: Path, worker_slot: int) -> Optional[Path]:
    for candidate in (
        drive_root / "STOP",
        drive_root / f"STOP-slot-{worker_slot}",
        drive_root / "datagen_out" / "STOP",
    ):
        if candidate.exists():
            return candidate
    return None


def latest_output_mtime(out_dir: Path, login: str) -> Optional[float]:
    user_dir = out_dir / login
    if not user_dir.is_dir():
        return None
    newest: Optional[float] = None
    for entry in user_dir.iterdir():
        if not entry.is_file() or entry.name.endswith(".uploaded"):
            continue
        try:
            mt = entry.stat().st_mtime
        except OSError:
            continue
        if newest is None or mt > newest:
            newest = mt
    return newest


def count_local_job_stats(out_dir: Path, login: str) -> Dict[str, int]:
    user_dir = out_dir / login
    stats = {"finished_total": 0, "uploaded_total": 0, "pending_upload": 0, "partial": 0}
    if not user_dir.is_dir():
        return stats
    for entry in user_dir.iterdir():
        if not entry.is_file():
            continue
        name = entry.name
        if JOB_FILE_RE.match(name) and name.endswith(".jsonl"):
            stats["finished_total"] += 1
            if (user_dir / (name + ".uploaded")).exists():
                stats["uploaded_total"] += 1
            else:
                stats["pending_upload"] += 1
        elif PART_FILE_RE.match(name):
            stats["partial"] += 1
    return stats


def run_upload_once(
    repo_dir: Path,
    out_dir: Path,
    login: str,
    hf_repo: str,
    env: Dict[str, str],
    logger,
) -> Tuple[bool, str]:
    """Run tools/datagen/upload.py once; returns (ok, last_output_line)."""
    if not env.get("HF_TOKEN") and not env.get("HUGGING_FACE_HUB_TOKEN"):
        # Still allow cached hf auth login if present.
        pass
    upload_script = repo_dir / "tools" / "datagen" / "upload.py"
    cmd = [
        sys.executable,
        str(upload_script),
        "--contributor",
        login,
        "--out",
        str(out_dir),
        "--repo",
        hf_repo,
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=300)
        lines = [l.strip() for l in (proc.stdout + "\n" + proc.stderr).splitlines() if l.strip()]
        summary = lines[-1] if lines else f"exit {proc.returncode}"
        if proc.returncode == 0:
            if "nothing new to upload" not in summary.lower():
                logger(f"Upload: {summary}")
            return True, summary
        logger(f"Upload failed (exit {proc.returncode}): {summary}")
        return False, summary
    except subprocess.SubprocessError as exc:
        msg = f"{type(exc).__name__}: {exc}"
        logger(f"Upload error: {msg}")
        return False, msg


def write_status_atomic(status_path: Path, payload: Dict[str, object]) -> None:
    status_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = status_path.with_suffix(f".tmp.{os.getpid()}")
    tmp.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, status_path)


def build_solve_command(
    binary: Path,
    login: str,
    out_dir: Path,
    start_k: int,
    total_workers: int,
    remaining_hours: float,
    jobs: Optional[int],
    max_vram: Optional[float],
    reserve_gb: float,
    max_minutes: float,
) -> List[str]:
    cmd = [
        str(binary),
        "datagen",
        "run",
        "--contributor",
        login,
        "--out",
        str(out_dir),
        "--worker",
        str(start_k),
        "--workers",
        str(total_workers),
        "--hours",
        f"{max(0.05, remaining_hours):.3f}",
        "--max-minutes",
        f"{max_minutes:g}",
        "--reserve-gb",
        f"{reserve_gb:g}",
    ]
    if jobs is not None:
        cmd.extend(["--jobs", str(jobs)])
    if max_vram is not None and max_vram > 0:
        cmd.extend(["--max-vram", f"{max_vram:g}"])
    return cmd


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--contributor", required=True, help="GitHub login for credit & job block")
    ap.add_argument(
        "--drive-root",
        default="/content/drive/MyDrive/GTOpen-Datagen",
        help="Persistent directory on Google Drive (caches binary, outputs, logs, status)",
    )
    ap.add_argument(
        "--repo-dir",
        default=str(repo_root_from_script()),
        help="Path to the GTOpen git checkout",
    )
    ap.add_argument(
        "--mix",
        default="auto",
        help="Mix mode: 'auto' (tracks master, currently Mix 6 turn spots), 'mix6'/'turn', 'mix4'/'3way', 'mix3'/'hu', or mix id",
    )
    ap.add_argument(
        "--worker-slot",
        type=int,
        default=0,
        help="Worker index in 0..total-workers-1 (use distinct slots for parallel Colab tabs)",
    )
    ap.add_argument(
        "--total-workers",
        type=int,
        default=DEFAULT_TOTAL_WORKERS,
        help="Stride across parallel cloud workers (default 8)",
    )
    ap.add_argument(
        "--cloud-offset",
        type=int,
        default=DEFAULT_CLOUD_OFFSET,
        help="Job index offset inside your contributor block so cloud never overlaps desktop (default 1000000)",
    )
    ap.add_argument(
        "--hours",
        type=float,
        default=22.5,
        help="Session budget in hours (default 22.5 to exit & upload cleanly before Colab's 24h cap)",
    )
    ap.add_argument("--jobs", type=int, default=None, help="Optional cap on jobs for this session (e.g. 1 for smoke test)")
    ap.add_argument("--max-vram", type=float, default=None, help="Optional --max-vram GB cap (omit to auto-size to GPU)")
    ap.add_argument(
        "--reserve-gb",
        type=float,
        default=0.5,
        help="VRAM GB reserved on headless cloud GPU for 3-way solves (default 0.5)",
    )
    ap.add_argument(
        "--max-minutes",
        type=float,
        default=45.0,
        help="Max minutes per single 3-player solve before moving on (default 45)",
    )
    ap.add_argument(
        "--upload-minutes",
        type=float,
        default=20.0,
        help="Upload finished jobs to Hugging Face every N minutes (0 to disable periodic uploads)",
    )
    ap.add_argument(
        "--stall-minutes",
        type=float,
        default=90.0,
        help="Restart solve-cli if no file is written for N minutes (0 to disable)",
    )
    ap.add_argument(
        "--target-cpu",
        default=DEFAULT_TARGET_CPU,
        help=f"Rust -C target-cpu for portable Drive-cached binary (default {DEFAULT_TARGET_CPU})",
    )
    ap.add_argument("--hf-repo", default=DEFAULT_HF_REPO, help="Hugging Face dataset repo id")
    ap.add_argument("--no-upload", action="store_true", help="Keep outputs on Drive without uploading to Hugging Face")
    ap.add_argument("--skip-remote-scan", action="store_true", help="Skip querying Hugging Face for already-merged jobs")
    ap.add_argument("--dry-run", action="store_true", help="Resolve config, binary, and start_k, then print command and exit")
    return ap.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    login = validate_login(args.contributor)
    mix_mode = normalize_mix_mode(args.mix)
    repo_dir = Path(args.repo_dir).resolve()
    drive_root = Path(args.drive_root).resolve()
    out_dir = slot_out_dir(drive_root, args.worker_slot)
    cache_dir = drive_root / "bin"
    log_path = drive_root / "logs" / f"slot-{args.worker_slot}.log"
    status_path = drive_root / "status" / f"slot-{args.worker_slot}.json"

    for d in (out_dir / login, cache_dir, log_path.parent, status_path.parent):
        d.mkdir(parents=True, exist_ok=True)

    log_lock = threading.Lock()

    def logger(msg: str) -> None:
        line = f"[{local_ts()}] [slot {args.worker_slot}] {msg}"
        with log_lock:
            print(line, flush=True)
            try:
                with open(log_path, "a", encoding="utf-8") as f:
                    f.write(line + "\n")
            except OSError:
                pass

    try:
        return _run_worker(args, login, mix_mode, repo_dir, drive_root, out_dir, cache_dir, status_path, logger)
    except Exception as exc:
        tb = traceback.format_exc()
        for line in tb.splitlines():
            logger(line)
        try:
            write_status_atomic(
                status_path,
                {
                    "updated_utc": utc_now(),
                    "state": "failed",
                    "contributor": login,
                    "worker_slot": args.worker_slot,
                    "error": f"{type(exc).__name__}: {exc}",
                },
            )
        except OSError:
            pass
        return 1


def _run_worker(
    args: argparse.Namespace,
    login: str,
    mix_mode: str,
    repo_dir: Path,
    drive_root: Path,
    out_dir: Path,
    cache_dir: Path,
    status_path: Path,
    logger,
) -> int:
    gpu = detect_gpu()
    logger(
        f"Starting GTOpen cloud datagen for {login} | GPU: {gpu['name']} ({gpu['total_gb']} GB) | "
        f"mix={mix_mode} | slot={args.worker_slot}/{args.total_workers} | offset={args.cloud_offset}"
    )

    if stop_file_present(drive_root, args.worker_slot):
        logger(f"STOP file present ({stop_file_present(drive_root, args.worker_slot)}); exiting cleanly.")
        return 0

    lib_dirs = ensure_nvrtc(logger) if gpu["has_gpu"] else []
    hf_token = os.environ.get("HF_TOKEN") or os.environ.get("HUGGING_FACE_HUB_TOKEN")

    mixes_src = repo_dir / "tools" / "datagen" / "mixes.json"
    target_mix_id = resolve_target_mix_id(mixes_src, mix_mode, bool(gpu["has_gpu"]), float(gpu["total_gb"]))

    mix_url: Optional[str] = None
    mix_dir: Optional[Path] = out_dir / ".mix"
    if mix_mode != "auto":
        pin_dir = out_dir / f".mix-pin-{target_mix_id}"
        pinned_file = build_pinned_mixes_file(mixes_src, target_mix_id, pin_dir / "pinned-mixes.json")
        mix_url = str(pinned_file)
        mix_dir = pin_dir
        logger(f"Pinned to mix {target_mix_id} via {pinned_file} (isolated GTOPEN_MIX_DIR={pin_dir})")
    else:
        logger(f"Auto mix mode active (currently resolves to mix {target_mix_id})")

    run_env = build_cuda_env(
        lib_dirs=lib_dirs,
        mix_url=mix_url,
        mix_dir=mix_dir,
        hf_token=hf_token,
    )

    binary = ensure_binary(
        repo_dir=repo_dir,
        cache_dir=cache_dir,
        has_gpu=bool(gpu["has_gpu"]),
        cuda_env=run_env,
        target_cpu=args.target_cpu,
        logger=logger,
    )
    contrib_base = get_contributor_base(binary, login, run_env)

    local_done, local_part = scan_local_jobs(out_dir, login)
    remote_done = (
        set()
        if args.skip_remote_scan
        else scan_remote_hf_jobs(args.hf_repo, login, hf_token, logger)
    )
    all_done = local_done | remote_done

    start_k = compute_start_k(
        contributor_base=contrib_base,
        mix_id=target_mix_id,
        cloud_offset=args.cloud_offset,
        worker_slot=args.worker_slot,
        total_workers=args.total_workers,
        finished_job_ids=all_done,
        partial_job_ids=local_part,
    )
    first_job_id = mix_job_id(contrib_base, target_mix_id, start_k)
    logger(
        f"Job lane ready: local_done={len(local_done)}, remote_hf_done={len(remote_done)}, "
        f"local_partial={len(local_part)} -> starting at k={start_k} (job {first_job_id})"
    )

    if args.dry_run:
        cmd = build_solve_command(
            binary=binary,
            login=login,
            out_dir=out_dir,
            start_k=start_k,
            total_workers=args.total_workers,
            remaining_hours=args.hours,
            jobs=args.jobs,
            max_vram=args.max_vram,
            reserve_gb=args.reserve_gb,
            max_minutes=args.max_minutes,
        )
        logger("DRY RUN command: " + " ".join(cmd))
        return 0

    session_start = time.monotonic()
    deadline = session_start + max(0.05, args.hours) * 3600.0
    baseline_stats = count_local_job_stats(out_dir, login)
    stop_event = threading.Event()
    last_upload_summary = "not run yet"
    restarts = 0

    def handle_signal(signum, _frame):
        logger(f"Received signal {signum}; stopping gracefully...")
        stop_event.set()

    signal.signal(signal.SIGINT, handle_signal)
    signal.signal(signal.SIGTERM, handle_signal)

    def publish_status(state: str, current_k: int) -> None:
        now_stats = count_local_job_stats(out_dir, login)
        elapsed_hr = (time.monotonic() - session_start) / 3600.0
        session_finished = max(0, now_stats["finished_total"] - baseline_stats["finished_total"])
        est_rate = gpu.get("est_ccu_per_hr")
        est_ccu = round(elapsed_hr * float(est_rate), 2) if est_rate else 0.0
        write_status_atomic(
            status_path,
            {
                "updated_utc": utc_now(),
                "state": state,
                "contributor": login,
                "worker_slot": args.worker_slot,
                "total_workers": args.total_workers,
                "cloud_offset": args.cloud_offset,
                "mix_mode": mix_mode,
                "target_mix_id": target_mix_id,
                "start_k": current_k,
                "gpu": gpu,
                "elapsed_hours": round(elapsed_hr, 3),
                "budget_hours": args.hours,
                "est_ccu_used": est_ccu,
                "session_jobs_finished": session_finished,
                "restarts": restarts,
                "last_upload": last_upload_summary,
                "local_stats": now_stats,
            },
        )

    def upload_loop() -> None:
        nonlocal last_upload_summary
        interval_s = max(60.0, args.upload_minutes * 60.0)
        while not stop_event.wait(interval_s):
            ok, summary = run_upload_once(repo_dir, out_dir, login, args.hf_repo, run_env, logger)
            last_upload_summary = f"{utc_now()} ({'ok' if ok else 'err'}): {summary}"

    uploader_thread: Optional[threading.Thread] = None
    if not args.no_upload and args.upload_minutes > 0:
        # Flush anything left over from an earlier interrupted session first.
        ok, summary = run_upload_once(repo_dir, out_dir, login, args.hf_repo, run_env, logger)
        last_upload_summary = f"{utc_now()} ({'ok' if ok else 'err'}): {summary}"
        uploader_thread = threading.Thread(target=upload_loop, daemon=True)
        uploader_thread.start()

    try:
        while not stop_event.is_set():
            remaining_hours = (deadline - time.monotonic()) / 3600.0
            if remaining_hours <= 0.02:
                logger("Session time budget reached; stopping cleanly.")
                break

            sf = stop_file_present(drive_root, args.worker_slot)
            if sf is not None:
                logger(f"STOP file detected ({sf}); stopping cleanly.")
                break

            local_done, local_part = scan_local_jobs(out_dir, login)
            session_done = max(0, len(local_done) - baseline_stats["finished_total"])
            remaining_jobs: Optional[int] = None
            if args.jobs is not None:
                remaining_jobs = args.jobs - session_done
                if remaining_jobs <= 0:
                    logger(f"Completed requested --jobs {args.jobs}; stopping cleanly.")
                    break

            current_k = compute_start_k(
                contributor_base=contrib_base,
                mix_id=target_mix_id,
                cloud_offset=args.cloud_offset,
                worker_slot=args.worker_slot,
                total_workers=args.total_workers,
                finished_job_ids=local_done | remote_done,
                partial_job_ids=local_part,
            )
            cmd = build_solve_command(
                binary=binary,
                login=login,
                out_dir=out_dir,
                start_k=current_k,
                total_workers=args.total_workers,
                remaining_hours=remaining_hours,
                jobs=remaining_jobs,
                max_vram=args.max_vram,
                reserve_gb=args.reserve_gb,
                max_minutes=args.max_minutes,
            )
            logger("Launching: " + " ".join(cmd))
            publish_status("running", current_k)

            proc = subprocess.Popen(
                cmd,
                cwd=str(repo_dir),
                env=run_env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                bufsize=1,
            )

            def stream_output() -> None:
                assert proc.stdout is not None
                for raw_line in proc.stdout:
                    text = raw_line.rstrip("\r\n")
                    if text:
                        logger(text)

            reader = threading.Thread(target=stream_output, daemon=True)
            reader.start()

            launch_wall = time.time()
            stalled = False
            while proc.poll() is None:
                if stop_event.wait(30.0):
                    proc.terminate()
                    break
                publish_status("running", current_k)
                if stop_file_present(drive_root, args.worker_slot) is not None:
                    logger("STOP file appeared; terminating solve-cli...")
                    proc.terminate()
                    break
                if args.stall_minutes > 0:
                    last_write = latest_output_mtime(out_dir, login) or launch_wall
                    quiet_min = (time.time() - max(last_write, launch_wall)) / 60.0
                    if quiet_min >= args.stall_minutes:
                        logger(f"No solve written for {quiet_min:.1f} min; restarting solve-cli...")
                        stalled = True
                        proc.terminate()
                        break

            try:
                rc = proc.wait(timeout=45)
            except subprocess.TimeoutExpired:
                logger("solve-cli did not exit on SIGTERM; killing")
                proc.kill()
                rc = proc.wait(timeout=15)
            reader.join(timeout=5)

            if stop_event.is_set() or stop_file_present(drive_root, args.worker_slot) is not None:
                break

            if rc == 0 and not stalled:
                # Normal completion (--jobs or --hours reached).
                break

            restarts += 1
            logger(f"solve-cli exited (rc={rc}, stalled={stalled}); restart #{restarts} in 15s")
            publish_status("restarting", current_k)
            if stop_event.wait(15.0):
                break
    finally:
        stop_event.set()
        if uploader_thread is not None:
            uploader_thread.join(timeout=5)
        if not args.no_upload:
            logger("Running final Hugging Face upload pass...")
            ok, summary = run_upload_once(repo_dir, out_dir, login, args.hf_repo, run_env, logger)
            last_upload_summary = f"{utc_now()} ({'ok' if ok else 'err'}): {summary}"
        publish_status("stopped", start_k)
        logger("Cloud datagen session finished cleanly.")

    return 0


if __name__ == "__main__":
    sys.exit(main())
