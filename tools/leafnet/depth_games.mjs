// Writes the preflop games that measure Leafnet at tournament stacks: the
// same eight-handed game for chips at 10 to 100 bb, and with progressive
// bounties at 100 players left at 10 to 25 bb.
//
//   node tools/leafnet/depth_games.mjs OUTDIR
//
// Solve each with `large_game_bench` (BENCH_SAVE=game.gtop), export and solve
// its flops with `solve-cli datagen leaves` and `datagen solve`, and read the
// folders with depths.py.
import fs from 'node:fs';
import path from 'node:path';
import { usualBounty } from '../../web/js/preflop_bounties.js';
import { icmConfig, standardPayouts } from '../../web/js/preflop_icm.js';

const out = process.argv[2];
if (!out) throw new Error('usage: depth_games.mjs OUTDIR');
const positions = ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
fs.mkdirSync(out, { recursive: true });
function game(kind, stack) {
  const cfg = {
    positions, posts: [0, 0, 0, 0, 0, 0, 0.5, 1], ante: 0.125, rake_pct: 0, rake_cap: 0, stack,
    open_raises: [2.0], raise_mults: [2.5], max_raises: 3, add_allin: true,
    realization: 'leafnet', leaf_net: 'v4', card_removal: true,
  };
  if (kind === 'pko') {
    cfg.icm = icmConfig({
      on: true, payouts: standardPayouts().slice(0, 100).join(','), fieldCount: '92', fieldStack: String(stack),
      bounty: 'pko', startBounty: '0.1', avgBounty: String(usualBounty('pko', 100)),
    }, stack, positions, {});
  }
  fs.writeFileSync(path.join(out, `${kind}-${stack}.json`), JSON.stringify(cfg));
}
for (const stack of [10, 15, 20, 25, 40, 100]) game('chips', stack);
for (const stack of [10, 15, 20, 25]) game('pko', stack);
