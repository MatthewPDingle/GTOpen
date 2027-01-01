# Three-seat showdown data

The table gives the exact number of deals for each possible ordering of three Hold'em hands on a single shared board. There are no strategies, player histories, stack sizes or payouts in the file. The consumer supplies those game-specific inputs.

## Install the data

Run these commands from the GTOpen repository root. Adjust the script and ZIP paths if you keep the download elsewhere. Python 3.9 or newer works without third-party packages.

```sh
python order3.py --install GTOpen-order3-data.zip
python order3.py
```

The first command reads the ZIP directly, verifies its decoded bytes and creates `cache/preflop_order3.bin`. It will not overwrite an existing file. The second command checks the installed file. To use a different file location for either command, add `--file PATH`.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| GTOpen-order3-data.zip | 20,456,253 | `1a74fe39195c4c321e0f2d9701894cbce03fd53b182679d1c649e6165504f5b8` |
| cache/preflop_order3.bin | 42,577,868 | `923a07db66d146c3b0a173247e35facf92a20e2bb4ca136d72172b24e2ef2e97` |

## Reproduce from source

The optional standalone generator uses a C++20 compiler and standard library. Leave assertions on. To check a downloaded table on Linux or macOS, run

```sh
c++ -std=c++20 -O3 make_order3.cpp -o make_order3
./make_order3 --check cache/preflop_order3.bin
```

On Windows use `g++ -std=c++20 -O3 make_order3.cpp -o make_order3.exe` and `.\make_order3.exe`. The check recomputes 1,557 nonempty rows from cards, including repeated ranks and overlapping classes. It also checks the physical deal count of every row with an independent inclusion-exclusion calculation.

For a fresh build without the download, choose a new output file. The example uses a separate destination so it can also run alongside an existing installation. This enumerates all 129,766 rank families on one CPU thread and can take several minutes.

```sh
./make_order3 --build cache/rebuilt_order3.bin
python order3.py --file cache/rebuilt_order3.bin
```

Use `cache/preflop_order3.bin` instead for a fresh installation. The public generator contains the counting algorithm used for the supplied numbers. The packaged check was run on the supplied data. A full rebuild with this standalone wrapper has yet to be timed and verified end to end.

## How the counts are produced

1. Choose a multiset of three rank pairs from the 91 possibilities. Deal all compatible suits to the six hole cards, with a unique ordering inside each pocket pair.
2. Count the 6,175 possible board rank multisets with their physical multiplicities among the 46 remaining cards. Rank hands first by all categories except flushes and straight flushes.
3. Correct the ordering for flushes and straight flushes. At most one suit can occur three or more times on the five-card board. Treat each assignment of cards in that suit separately, then multiply by four for suit symmetry.
4. Sort by hand class and permute the ranks of the three players to match. Each compatible hole-card assignment contributes exactly `C(46, 5) = 1,370,754` boards.

## File layout

* The first eight bytes are ASCII `GTO3ORD1`. Then come 818,805 rows, each holding 13 little-endian unsigned 32-bit counts. There is no padding.
* Classes use a 13 × 13 grid in row-major order with ranks `AKQJT98765432`. The diagonal is pairs, above is suited and below is offsuit. Examples include AA at 0, AKs at 1, AKo at 13 and 22 at 168. GTOpen's reverse grid maps class `h` to `168 - h` for this file.
* For sorted classes `i <= j <= k`, the zero-based row is `i + j*(j+1)/2 + k*(k+1)*(k+2)/6`. The byte offset is `8 + 52*row`.
* The 13 columns are `000 001 010 011 012 021 100 101 102 110 120 201 210`. The three digits encode the rank of each of the three seats in sorted class order. Zero is best. Identical digits indicate a tie. For example, `021` gives the main pot to seat one and a side pot contested by the other two to seat three. Restore the original seat order before evaluating pots.
* Exactly 325 sorted rows have no legal assignments. These rows contain only zeros. The total over all ordered seats, including multiplicities of 1, 3 or 6, is `1326 * 1225 * 1128 * 1370754 = 2,511,587,045,167,200`. Use 64-bit totals.
* For class-constant strategies, multiply counts by action probabilities and normalize over compatible deals. If a player folded, retain the two blocked cards and exclude that player from the award. A pot can only go to eligible seats.

## Compact ZIP layout

The ZIP holds one entry named `order3.planes`. Its first 32-bit word per row is the number of ordered legal hole-card assignments, computed as the sum of all 13 counts divided by 1,370,754. The next 12 words hold the first 12 counts divided exactly by 4 when that number of assignments is 64 and by 12 otherwise. The last count follows from the row sum. For compression, all bytes at the same offset within the 52-byte rows are stored together, in offset order. The installer reverses the transformation and checks the SHA-256 above.

These counts describe three dealt hands. They do not model an additional known folded range, future betting or another tournament hand. The accuracy of a strategy also depends on the game tree, terminal payout model and convergence.
