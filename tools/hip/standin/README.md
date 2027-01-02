# A card that is not there

Libraries with the names and calls of AMD's (`hip.cpp`) and NVIDIA's
(`cuda.cpp`) that run the real kernels on the CPU of an Apple Silicon Mac. The
kernel text is compiled with clang against `threads.h`, which plays the threads
of a block, shared memory, barriers, shuffles and votes. So the host code of the
card engines runs from end to end without a card.

It shows that the calls fit together, that sizes, arguments and copies are
right (a bad pointer or a copy past the end of a buffer is an error) and that
the results match the CPU's. It says nothing about speed, about AMD's compiler,
or about what a real card or driver does differently. Only `solve-cli
hip-check` on a card shows that (docs/amd-cards.md).

```sh
tools/hip/standin/build.sh /some/folder
export HIP_PATH=/some/folder STANDIN_HEADERS=$PWD/tools/hip/standin
cargo test --release -p solver --features rocm --test hip -- --test-threads=1 --nocapture
```

`HIP_PATH=/some/folder/old` has the pair of libraries of drivers from before May
2026, which GTOpen takes too: runtime 6 and compiler 2, with other numbers for
what it is asked. `HIP_PATH=/some/folder/between` has the compiler of a driver
whose version is 2.9: there the numbers are those of version 3 already.

For the NVIDIA side set `DYLD_LIBRARY_PATH=/some/folder/cuda` instead of
`HIP_PATH`, build with `--features gpu` and start the test program itself:
`cargo` does not pass that variable on.

- `STANDIN_LOG=<file>` writes down every call. Two versions of the host code
  that ask a card for the same things leave the same file.
- `STANDIN_FAIL=<call>:<code>` makes a HIP call fail. `STANDIN_FAIL=*:719:5000`
  is a driver that Windows restarts in the middle of a solve: every call fails
  once 5000 kernels have run. With code 0 every call says it succeeded and does
  nothing, which is what AMD's runtime on Windows really did until late in 2026.
- `STANDIN_O1=1` is a compiler that fails unless it may optimize little, as
  AMD's does with one kernel text for RX 5000 and 6000 cards.
- `STANDIN_WAVE=64` makes a card with wide waves, `STANDIN_MB=<n>` one of
  another size, `STANDIN_SHARED=<KB>` one with more or less shared memory for a
  block (64 on the AMD side, 96 on the NVIDIA side).
- Memory by the piece (`hipMemCreate`, `hipMemMap`) is there too. The program's
  own `SOLVER_PIECES=2048` makes every buffer of it. A buffer with a piece
  missing is an error.
- `STANDIN_DRY=1` starts no kernel. With the log it shows how much work a large
  game sends to a card (`--example preflop_layouts`), and a card like this must
  fail every engine in `hip-check`.
- `STANDIN_THREADS=<n>` is the number of cores it uses (3).
- A wide three-player flop takes minutes a round here.
  `gpu_flop_grouped_compressed` and the three-player test of `first_pass` did
  not end within 100 minutes, and `gpu_isomorphism_matches_full_tree` and
  `gpu_small_numbers_only_to_fit` play such flops too. Run a copy with fewer
  rounds, and hold it to a CPU solve of the same rounds in the same storage: 16
  bits are behind full precision at the start.
- Four players: 26 of the 39 tests in `--lib multiway4::gpu` end within two and a
  half minutes each. The others, with wide ranges or whole solves, were not waited
  for. Three of the server's count on a card's speed and need longer limits here,
  up to ten minutes: `auto_uses_a_warm_card_for_a_turn`,
  `stop_leaves_a_long_round` and
  `gpu_stop_during_a_flop_keeps_completed_rounds_without_waiting_for_a_full_check`.
  As an AMD card it does not get four players past the first check of a server: the
  seven small spots take longer than the five minutes a server waits.
- The Preflop Lab's tests `preflop_gpu` and `preflop_gpu_rnr` play up to 300
  rounds, hours with three players and more. A copy with 10 to 25 ends within an
  hour and passes. With all its rounds `gpu_matches_cpu` misses its limit here
  (18 of 7,601 spots, 15 allowed), and so it does with the code from before AMD.
- Of the 79 tests in the Lab's engine (`--lib preflop::gpu`) 46 end as they are.
  26 play games of hundreds or thousands of spots: a copy with smaller ones (one
  raise, mostly three players, and fewer rounds in two tests) ends and passes, in
  up to 20 minutes for a test. Four need their large game and do not end:
  `coupled_minimal_metadata_retains_former_union_budget_fit`,
  `coupled_minimum_budget_direct_and_normalized_paths_match`,
  `a_game_too_big_for_the_normal_plan_solves_in_large_game_mode` and
  `a_small_game_that_only_just_fits_keeps_whole_packed_batches`.
- The NVIDIA side does nothing until somebody waits for it, and then no more
  than that, so what the host code forgot to wait for is missing. With
  `STANDIN_ORDER=early` the streams that only copy run ahead instead, as far as
  their events allow, so what overwrites something too soon shows too. Run a
  test of copies that go on beside the work (paging) both ways.
