#!/bin/sh
# Compile the AMD kernels without a card and without anything of AMD's: any
# clang that has the amdgcn target (Homebrew's llvm does, Apple's does not). A
# check for people who change the kernels (gpu, multiway, preflop) or
# hip/prelude.h; GTOpen itself has the compiler in AMD's driver do it.
#
#   CLANG=/opt/homebrew/opt/llvm/bin/clang tools/hip/compile_kernels.sh [arch]
#
# Some kernels are put together by the program, so a test of the solver writes
# down every text it would compile. TEXTS=<folder> takes them from there.
set -eu
arch=${1:-gfx1201}
clang=${CLANG:-clang}
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${OUT:-$(mktemp -d)}
mkdir -p "$out"
texts=${TEXTS:-$out/texts}
if [ -z "${TEXTS:-}" ]; then
    mkdir -p "$texts"
    (cd "$root" && KERNELS_TO="$texts" cargo test --quiet --release -p solver --features rocm --lib \
        every_kernel_text_has_kernels)
fi
for file in "$texts"/*.cu; do
    name=$(basename "$file" .cu)
    { cat "$root/crates/solver/src/hip/prelude.h"; echo "#line 1 \"$name.cu\""; cat "$file"; } > "$out/$name.hip"
    # --target: AMD's compiler on Windows compiles for the MSVC ABI (32-bit long)
    for host in x86_64-pc-windows-msvc x86_64-unknown-linux-gnu; do
        "$clang" -x hip --target=$host -nogpulib -nogpuinc --cuda-device-only --offload-arch="$arch" \
            -O3 ${EXTRA:-} -S -o "$out/$name.$host.s" "$out/$name.hip"
        echo "$name $arch $host: $(grep -c "\.amdhsa_kernel " "$out/$name.$host.s") kernels," \
            "wave width $(grep '\.wavefront_size:' "$out/$name.$host.s" | sort -u | tr -s ' ')"
    done
done
echo "assembly in $out"
