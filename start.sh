#!/usr/bin/env bash
# GTOpen launcher — sets up the CUDA runtime path so the GPU solver engages
# (without it the server silently falls back to CPU), then starts the server.
# On an Apple silicon Mac it builds for the Mac's own GPU.
# On a computer with AMD's ROCm and no NVIDIA card it builds for the AMD card.
set -euo pipefail
cd "$(dirname "$0")"

named="${LD_LIBRARY_PATH:-}" # the user's own, without the folders added below

# nvrtc from the pip-installed nvidia-cuda-nvrtc package (see README), plus
# common system CUDA locations as fallbacks.
for d in \
  "$HOME/.local/cuda-nvrtc/nvidia/cuda_nvrtc/lib" \
  /usr/local/cuda/lib64 \
  /usr/lib/x86_64-linux-gnu; do
  [ -d "$d" ] && export LD_LIBRARY_PATH="$d${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
done

# Build with a GPU feature only when the runtime of a card is actually present:
# NVIDIA's CUDA (nvidia-smi, or a libcuda the loader can find — WSL puts it in
# /usr/lib/wsl/lib) or AMD's HIP. NVIDIA's can be left over from a card that is
# gone, so without a card on its list AMD's counts first. On a GPU-less machine
# this builds and runs CPU-only.
# (No pipe into `grep -q`: that ends at the first find, ldconfig is then cut
# off in the middle of its list, and pipefail takes that for "not found".)
# Cargo is incremental, so rebuilding is a fast no-op when nothing changed.
libraries="$(ldconfig -p 2>/dev/null || true)"

# AMD's HIP, in the places where the solver looks for it too (sdk_folders in
# crates/solver/src/hip/library.rs): what the loader knows, a ROCm that
# HIP_PATH, ROCM_PATH or LD_LIBRARY_PATH names, and where AMD installs it.
# HIP needs more libraries that lie beside it. AMD's own copies say so to the
# loader, those of a Linux distribution do not: so it is told the named folder.
hip_in() { [ -n "$1" ] && compgen -G "$1/libamdhip64.so*" >/dev/null; }
find_amd_hip() {
  [[ "$libraries" == *libamdhip64* ]] && return
  local folder IFS=:
  for folder in $named ${HIP_PATH:+"$HIP_PATH/lib"} ${ROCM_PATH:+"$ROCM_PATH/lib"}; do
    hip_in "$folder" && export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}$folder" && return
  done
  for folder in /opt/rocm*/lib /opt/rocm/core*/lib; do
    hip_in "$folder" && return
  done
  return 1
}

if [ "$(uname -s)-$(uname -m)" = Darwin-arm64 ]; then
  FEATURES="--features metal"
elif [[ "$(nvidia-smi -L 2>/dev/null)" == *"GPU "[0-9]* ]]; then
  FEATURES="--features gpu"
elif find_amd_hip; then
  FEATURES="--features rocm"
elif command -v nvidia-smi >/dev/null 2>&1 \
   || [[ "$libraries" == *libcuda* ]] \
   || [ -e /usr/lib/wsl/lib/libcuda.so.1 ]; then
  FEATURES="--features gpu"
else
  FEATURES=""
  echo "no graphics card to solve on (NVIDIA CUDA or AMD ROCm) — building CPU-only"
fi
cargo build --release -p server $FEATURES

exec ./target/release/gto-server "$@"
