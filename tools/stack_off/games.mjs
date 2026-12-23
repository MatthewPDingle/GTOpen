// Writes the preflop games that measure the stack-off rate (icm.stack_off)
// with bounties: eight seats, one file per game.
//
//   node tools/stack_off/games.mjs OUTDIR
//
// Solve each with `large_game_bench` (BENCH_SAVE=game.gtop), give it to
// `leafnet_icm_check`, and read the rows with fit.py. See "Bounties" in
// docs/technical_reference.md.
import fs from 'node:fs';
import path from 'node:path';
import { usualBounty } from '../../web/js/preflop_bounties.js';
import { icmConfig, standardPayouts } from '../../web/js/preflop_icm.js';

const out = process.argv[2];
if (!out) throw new Error('usage: games.mjs OUTDIR');
const positions = ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const pay = standardPayouts();
fs.mkdirSync(out, { recursive: true });
function game(name, { left, kind, stack, stacks, heads = {} }) {
  const avgStack = stacks ? stacks.reduce((a, b) => a + b) / 8 : stack;
  const icm = icmConfig({
    on: true, payouts: pay.slice(0, left).join(','), fieldCount: String(left - 8), fieldStack: String(avgStack),
    bounty: kind, startBounty: '0.1', avgBounty: String(usualBounty(kind, left)),
  }, avgStack, positions, heads);
  const cfg = {
    positions, posts: [0, 0, 0, 0, 0, 0, 0.5, 1], ante: 0.125, rake_pct: 0, rake_cap: 0,
    stack: stacks ? Math.max(...stacks) : stack, ...(stacks ? { stacks } : {}),
    open_raises: [2.0], raise_mults: [2.5], max_raises: 3, add_allin: true,
    realization: 'leafnet', leaf_net: 'v4', card_removal: true, icm,
  };
  fs.writeFileSync(path.join(out, `${name}.json`), JSON.stringify(cfg));
}
const uneven = [35, 20, 28, 50, 14, 22, 40, 18];
const heads = { UTG: '2', UTG1: '6', LJ: '3', HJ: '9', CO: '1', BTN: '4', SB: '7', BB: '2.5' };
// used to fit
game('start-pko-30', { left: 1000, kind: 'pko', stack: 30 });
game('p10-pko-20', { left: 100, kind: 'pko', stack: 20 });
game('ft-pko-20', { left: 8, kind: 'pko', stack: 20 });
game('p10-ko-25', { left: 100, kind: 'ko', stack: 25 });
// kept apart, to test the fit
game('p50-pko-25', { left: 500, kind: 'pko', stack: 25 });
game('p10-pko-uneven', { left: 100, kind: 'pko', stacks: uneven, heads });
game('ft-pko-uneven', { left: 8, kind: 'pko', stacks: uneven, heads });
game('p10-mystery-20', { left: 100, kind: 'mystery', stack: 20 });
