# GTOpen Cloud Datagen (Google Colab)

Turnkey runner for generating verified GTOpen pooled training data (**Mix 6 turn spots**, **Mix 4 three-player flops** and **Mix 3 heads-up big-card flops**) on **Google Colab** NVIDIA GPUs (L4, A100, H100, T4) with Google Drive binary/output persistence and automatic Hugging Face uploads.

## Quick start (3 steps)

1. **Open the notebook in Colab**
   - Once pushed to GitHub, open:
     `https://colab.research.google.com/github/MatthewPDingle/GTOpen/blob/master/tools/cloud-datagen/GTOpen_Colab_Datagen.ipynb`
   - Or upload `tools/cloud-datagen/GTOpen_Colab_Datagen.ipynb` directly to Google Colab.

2. **Add your Hugging Face write token once**
   - In Colab's left sidebar, click **Secrets** (key icon) → **Add new secret**:
     - Name: `HF_TOKEN`
     - Value: your Hugging Face token with **write** access (from [huggingface.co/settings/tokens](https://huggingface.co/settings/tokens))
     - Toggle **Notebook access** ON.

3. **Pick a GPU and run**
   - Go to **Runtime → Change runtime type → Hardware accelerator → GPU** (A100, L4, or H100).
   - Set `CONTRIBUTOR`, `MIX_MODE`, and `WORKER_SLOT` in **Step 1**.
   - Click **Runtime → Run all**.
   - For a first smoke test, set `MAX_JOBS = 1` (takes a few minutes, uploads one PR, and exits). For unattended overnight runs, set `MAX_JOBS = 0` and `HOURS = 22.5` — with **Google AI Ultra**, you can close the browser tab and Colab's background execution will keep running for up to 24 hours.

## Recommended GPU allocation for Google AI Ultra CCUs

| Colab GPU | VRAM | Approx. Burn | Best Track | Why |
| --- | --- | --- | --- | --- |
| **A100** | 40–80 GB | ~12.5 CCU/hr | `mix4` (3-player) | Solves deep 3-way SRP/limped trees that 24–32 GB desktop GPUs skip |
| **H100** | 80 GB | ~20 CCU/hr | `mix4` (3-player) | Fastest per-solve speed + 80 GB VRAM for the largest 3-way spots |
| **L4** | 24 GB | ~3.8 CCU/hr | `auto` (turn spots) or `mix3` (HU big-card) | Crosses Mix 3's `cap_from_gb: 19` big-card threshold at the best solves/CCU |
| **T4** | 16 GB | ~1.4 CCU/hr | `auto` (turn spots) | About 500 turn spots in 5 to 10 minutes; lowest hourly CCU burn |

## How it works

### Zero-collision cloud lane (safe alongside your desktop)
Every contributor login has a block of `2^24` (**16,777,216**) job numbers per mix in `solve-cli` and `tools/datagen/validate.py`.

- A home desktop running `contribute.cmd` starts at `k = 0, 1, 2, ...`.
- Cloud workers default to `CLOUD_OFFSET = 1,000,000` and stride by `TOTAL_WORKERS = 8`:
  - Slot 0: `1,000,000`, `1,000,008`, `1,000,016`, ...
  - Slot 1: `1,000,001`, `1,000,009`, `1,000,017`, ...
  - ...
- Before launching `solve-cli`, `colab_worker.py` scans both **Google Drive** (`<DRIVE_ROOT>/datagen_out/slot-<n>/<login>/`) and the **Hugging Face dataset** (`GTOpen/gtopen-leaf-values`) so it automatically skips any already-uploaded jobs while resuming any interrupted 3-player `.part` job from its last completed example.
- Every uploaded job stays inside your real GitHub login's block, passes `tools/datagen/validate.py` unchanged, and is credited to your login.

### Running multiple Colab runtimes at once
Open a second Colab tab (for example, an **A100** running `MIX_MODE = "mix4"` on `WORKER_SLOT = 0`, and an **L4** running `MIX_MODE = "auto"` on `WORKER_SLOT = 1`). Both can share the same `DRIVE_ROOT`: each slot keeps its jobs in its own folder (`datagen_out/slot-<n>`) and uploads only those. Never run two tabs on the same `WORKER_SLOT`.

### Drive-cached portable binary
The first run compiles `solve-cli --features gpu` with `RUSTFLAGS="-C target-cpu=x86-64-v3"` (AVX2/FMA/BMI2, avoiding `SIGILL` across varying Colab Xeon/EPYC hosts) and caches it in `<DRIVE_ROOT>/bin/solve-cli-<git_sha>-gpu-x86-64-v3`. Subsequent 24-hour sessions load the cached binary in seconds and rebuild automatically only when a new commit is pulled.

### Mix modes (`auto`, `mix6`, `mix4`, `mix3`)
- **`auto`** *(default)*: uses the live `tools/datagen/mixes.json` on `master` (currently Mix 6 turn spots on all Colab GPUs, and automatically follows newer mixes when published).
- **`mix6`**: pins explicitly to Mix 6 (two-player turn spots, the data for the net that lets flop solves stop at the turn).
- **`mix4`**: pins explicitly to Mix 4 (three-player flops).
- **`mix3`**: pins to Mix 3 (heads-up big-card flops with `outside-hands-1` real-range spots) using an isolated `GTOPEN_MIX_DIR` and pinned mixes file that leaves Mix 3 byte-for-byte identical so every job passes `validate.py`.

### Pausing or checking progress remotely
- **Check fleet status:** Run **Step 4** in Colab, or locally if Drive is synced:
  ```sh
  python tools/cloud-datagen/fleet_status.py --drive-root /path/to/GTOpen-Datagen
  ```
- **Pause gracefully from Drive:** Create an empty file named `STOP` in `<DRIVE_ROOT>` (pauses all slots) or `STOP-slot-0` (pauses only slot 0). The running worker stops cleanly and runs a final Hugging Face upload pass before exiting. Delete the file to resume.

## Running unit tests

```sh
python -m unittest tools/cloud-datagen/test_colab_worker.py
```
