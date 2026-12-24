# Machines and research storage

Older notes about the owner's computers and drives, kept as written. The current workspace is in [AGENTS.md](../../AGENTS.md); where the two differ, that one holds.

## Computers

- Home desktop (2026-09): Windows 11, Ryzen 5950X (16 solver threads), 128 GB,
  RTX 3090 (24 GB). Repo at `T:\Dev\GTOpen`; nvrtc DLLs in `.cuda-nvrtc/`
  (pip wheel, gitignored). Everything runs on the GPU: postflop solves,
  reports, the Preflop Lab with calibrated realization, profiles/locks/hero.
  Current performance: `research/autoresearch/gpu-pass.md`. On the measured
  RTX 3090 cases, preflop 6/8 uses 503/1309 MB and compressed postflop
  rainbow/two-tone uses 5906/3624 MB. These are workload-specific device
  allocations; UI VRAM is a conservative estimate and the final plan may be
  smaller. Actual fit is checked at solve time; oversized or unavailable
  CUDA falls back to CPU and reports retain the chosen engine.
- Laptop notes (kept for the road): WSL server reachable at
  `http://localhost:3737` via `wsl -d Ubuntu-22.04 -- bash -lc "cd ~/dev/gtopen && ./target/release/gto-server"`;
  8 threads, ~0.4–1.5 it/s on 0.5–1.5M-node preflop trees; set
  `PREFLOP_MAX_ARENA_MB=2600` for batch studies (the dynamic cap never
  rebounds after a big session is freed; known issue).
- The laptop had a cron autosyncing this repo to GitHub every 30 min; the
  desktop pushes by hand (SSH remote). If both machines are live, make sure
  the cron is off or it will fight the desktop's pushes.

## Research storage

- Research storage (user, 2026-10-03): keep at least 50 GiB
  (53,687,091,200 bytes) free on T:. Prefer `S:\GTOpen-research` for new
  bulk research output. Check actual free space and conservative peak output
  reservations before admitting work; defer writes that would breach the T:
  reserve. Keep useful research and verify full copies before retiring the T:
  copies. Preserve frozen scientific inputs and record any relocation explicitly.


- Research relocation (user, 2026-10-05): all remaining T:\GTOpen-research
  data was checksum verified and relocated to S:\GTOpen-research. T:\GTOpen-research
  is now a compatibility junction; keep bulk research physically on S. Inventory
  S once, avoiding double counting through the T alias. Relocation identities
  are recorded in S:\GTOpen-research\T-TO-S-RELOCATION-20261005.json; strict
  frozen identity checks must handle them explicitly before future admission.
  This storage-only request does not authorize resuming stopped research.
