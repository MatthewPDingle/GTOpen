#!/bin/sh
# Build the stand-ins on an Apple Silicon Mac: build.sh <folder>
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1/lib"
flags="-std=c++17 -O2 -dynamiclib -fvisibility=hidden"
clang++ $flags -o "$1/lib/libamdhip64.7.dylib" "$here/hip.cpp"
cp "$1/lib/libamdhip64.7.dylib" "$1/lib/libamd_comgr.3.dylib"
# the pair of older drivers
mkdir -p "$1/old/lib"
clang++ $flags -DCOMGR=2 -o "$1/old/lib/libamdhip64.6.dylib" "$here/hip.cpp"
cp "$1/old/lib/libamdhip64.6.dylib" "$1/old/lib/libamd_comgr.2.dylib"
# the same pair with a compiler from between the two versions
mkdir -p "$1/between/lib"
clang++ $flags -DCOMGR=2 -DNUMBERS=3 -o "$1/between/lib/libamdhip64.6.dylib" "$here/hip.cpp"
cp "$1/between/lib/libamdhip64.6.dylib" "$1/between/lib/libamd_comgr.2.dylib"
if [ -f "$here/cuda.cpp" ]; then
    mkdir -p "$1/cuda"
    clang++ $flags -o "$1/cuda/libcuda.dylib" "$here/cuda.cpp"
    cp "$1/cuda/libcuda.dylib" "$1/cuda/libnvrtc.dylib"
fi
echo "HIP_PATH=$1 STANDIN_HEADERS=$here"
