#!/bin/sh
# Does GTOpen still compile for Windows? For a Mac or a Linux computer, where
# the code that only Windows uses is never compiled otherwise:
#   tools/check-windows.sh [options for cargo check]
# It needs the Windows target of this Rust,
#   rustup target add x86_64-pc-windows-gnullvm
# and a C compiler for Windows: llvm-mingw, with its bin folder in PATH
# (https://github.com/mstorsjo/llvm-mingw/releases). CARGO names another cargo.
# Nothing is linked or run, so it says nothing about the setup or the tests.
set -eu
cd "$(dirname "$0")/.."
if ! command -v x86_64-w64-mingw32-clang >/dev/null; then
  echo "No C compiler for Windows: put the bin folder of llvm-mingw in PATH." >&2
  exit 1
fi
target=x86_64-pc-windows-gnullvm
export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang
export AR_x86_64_pc_windows_gnullvm=llvm-ar
# (in place of .cargo/config.toml's "the processor of this computer")
export RUSTFLAGS="-C target-cpu=x86-64-v3"
for features in "" server/gpu,solver/gpu server/rocm,solver/rocm server/gpu,server/rocm,solver/gpu,solver/rocm; do
  echo "== Windows${features:+, with $features}"
  ${CARGO:-cargo} check --workspace --all-targets --target $target ${features:+--features "$features"} "$@"
done
