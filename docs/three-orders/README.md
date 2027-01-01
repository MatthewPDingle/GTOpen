# Three-handed ICM shove/fold

This optional CPU prototype evaluates all 13 finish orders of three dealt hands, including ties. It uses GTOpen's existing tree, training algorithm, range locks and ICM payout logic. Each pot goes to its best eligible hand in the same order. A folded player's two cards stay out of the deck on both actions. This matters when comparing a call with a fold after two opponents have already entered.

`PreflopSolver::new_order3(cfg, eq, bytes)` uses the joint distribution to price leaves and to condition each hand on reaching a decision. It accepts a three-seat final-table shove/fold game with both card corrections enabled and no bounties, rake, other tables or postflop betting. It rejects unsupported setups. The desktop app and normal constructor keep the default model. Saving the experimental game is disabled.

## Run the two regression cases

Run from the repository root with a C++20 compiler and keep assertions enabled. To generate the counts locally without downloading any data, use

```sh
c++ -std=c++20 -O3 docs/three-orders/make_order3.cpp -o make_order3
./make_order3 --build cache/preflop_order3.bin
python docs/three-orders/order3.py
```

For a quicker start, the [attachment on issue #680](https://github.com/user-attachments/files/37087956/GTOpen-three-orders-iseeulie.zip) contains precomputed counts. Extract the inner file `GTOpen-order3-data.zip` from the attachment and pass its path to the installer. The installer verifies the complete decoded table against its SHA-256 digest. The repository only contains source and two synthetic test inputs.

```sh
python docs/three-orders/order3.py --install GTOpen-order3-data.zip
```

With the table installed by either method, run

```sh
cargo test --locked --release -p solver --test three_orders -- --include-ignored --test-threads=1
cargo run --locked --release -p solver --example check_orders -- orders-out
```

Use a new output directory. The example captures six decisions per game at 200, 500 and 2,000 iterations. It also locks all six strategies from the default 2,000-iteration profile and reprices every class with the new model. The step on this locked copy identifies the original profile. It does not imply further training.

## Check the results

The checker requires Python 3.10+ and a C++17 compiler such as g++. It shares the integer counts with the solver and calculates path weights, pot splits, payouts and best responses separately. Run it from the repository root. It writes the summary CSVs alongside the script.

```sh
python -B docs/three-orders/review.py --self-test
python -B docs/three-orders/review.py orders-out/base.json orders-out/fixed.json orders-out/exact.json --rounds 2000
```

Stacks in the input config exclude dead antes and include live blinds. In both tests the button shoves, the small blind calls and the big blind chooses between calling and folding. With the original ranges held fixed on GTOpen 1.134.0, T005 with T9o changed from −1.0362 to +5.1272 prize units and T008 with Q4s changed from −3.5317 to +2.1788. Re-solving gave +4.8212 and +2.2230. These cases are targeted tests, not estimates of accuracy on other tables.

See [the table format](ORDER3.md) and [the comparison on GitHub](https://github.com/MatthewPDingle/GTOpen/issues/680) for detailed results. This prototype trades speed and memory for a reference calculation. The game-specific arrays and joint weights use about 239 MiB per game on these two trees.
