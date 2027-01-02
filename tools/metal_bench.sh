#!/bin/zsh
# Metal against the CPU engine with every core, in pairs whose order changes.
# Run it on a quiet Mac, from anywhere:
#   tools/metal_bench.sh [pairs, default 4] [players, default 2] | tee metal-bench.log
# It waits until 85% of the processor is idle before each spot and gives up
# after 10 minutes, since the CPU engine's times mean nothing on a busy Mac.
set -euo pipefail
cd "${0:A:h}/.."
unset RAYON_NUM_THREADS
bench=metal_bench
spots=(river river-wide river-big turn-small turn-mid turn flop-small bench)
if [[ ${2:-2} == 3 ]]; then
  bench=metal_three_bench
  spots=(river turn-tiny turn-small turn-side turn-prizes turn turn-big flop-small flop-prizes flop)
fi
cargo build --release -p solver --features metal --example $bench >&2
idle() { top -l 2 -n 0 -s 2 | awk '/CPU usage/ {v = $7} END {print int(v)}' }
for pair in {1..${1:-4}}; do
  for spot in $spots; do
    for try in {1..41}; do
      free=$(idle)
      (( free >= 85 )) && break
      (( try == 41 )) && { echo "the Mac is busy ($free% idle): stopped" >&2; exit 1 }
      sleep 13
    done
    echo "# pair $pair, $free% idle before"
    order=()
    (( pair % 2 )) || order=(--reversed)
    ./target/release/examples/$bench $spot --pairs 1 $order
  done
done
