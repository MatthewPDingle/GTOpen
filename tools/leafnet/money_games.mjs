// Writes varied tournament games to learn from how payouts and bounties
// change what a flop is worth (issue 302): 5 to 50 bb, a final table to the
// start of a tournament, with and without bounties, even and uneven stacks.
//
//   node tools/leafnet/money_games.mjs OUTDIR COUNT [SEED] [early]
//
// `early` draws only bounty games from the first half of a tournament, 20 to
// 60 bb, mostly with even stacks: the most common spot, and a rare one in the
// other games. The same COUNT and SEED give the same games. The eight games of
// tools/stack_off/games.mjs are the test and are never drawn here.
import fs from 'node:fs';
import path from 'node:path';
import { usualBounty } from '../../web/js/preflop_bounties.js';
import { icmConfig, standardPayouts } from '../../web/js/preflop_icm.js';

const [out, count, seed] = [process.argv[2], Number(process.argv[3]), Number(process.argv[4] || 1)];
const early = process.argv[5] === 'early';
if (!out || !(count > 0) || (process.argv[5] && !early)) throw new Error('usage: money_games.mjs OUTDIR COUNT [SEED] [early]');
const NAMES = {
  4: ['CO', 'BTN', 'SB', 'BB'], 6: ['LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
  8: ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
};
const pay = standardPayouts();

function draws(n) {                                   // mulberry32
  let a = (seed * 1000003 + n) >>> 0;
  return () => {
    a = (a + 0x6D2B79F5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const half = x => Math.max(3, Math.round(2 * x) / 2);

fs.mkdirSync(out, { recursive: true });
for (let n = 0; n < count; n++) {
  const r = draws(n);
  for (let i = 0; i < 5; i++) r();
  const pick = (...pairs) => {
    let x = r() * pairs.reduce((s, p) => s + p[1], 0);
    return (pairs.find(p => (x -= p[1]) < 0) || pairs[pairs.length - 1])[0];
  };
  const normal = () => Math.sqrt(-2 * Math.log(1 - r())) * Math.cos(2 * Math.PI * r());
  const left = early ? pick([1000, 3], [500, 1]) : pick([1000, 2], [500, 2], [200, 1], [152, 1], [100, 2], [40, 1], [16, 2], ['ft', 3]);
  const seats = left === 'ft' ? pick([4, 1], [6, 1], [8, 1]) : pick([8, 3], [6, 2]);
  const players = left === 'ft' ? seats : left;
  // the test covers 14 to 50 bb; short stacks are where the money matters most
  const avg = half(early ? 20 * 3 ** r() : 8 * (50 / 8) ** r());
  const uneven = r() < (early ? 0.3 : 0.6);
  const stacks = Array.from({ length: seats }, () => (uneven ? half(Math.min(avg * Math.exp(0.5 * normal()), 100)) : avg));
  // a mystery tournament pays its bounties once everyone left is in the money
  const kind = early ? pick(['pko', 3], ['ko', 1]) : pick(['', 2], ['pko', 3], ['ko', 2], ...(players <= 150 ? [['mystery', 3]] : []));
  const positions = NAMES[seats];
  const usual = kind ? usualBounty(kind, players) : 0;
  const heads = kind === 'pko' && uneven
    ? Object.fromEntries(positions.map(p => [p, String(+(usual * Math.exp(0.6 * normal() - 0.18)).toFixed(2))])) : {};
  const icm = icmConfig({
    on: true, payouts: pay.slice(0, players).join(','), fieldCount: String(players - seats), fieldStack: String(avg),
    // half of every buy-in in bounties, or somewhat less or more
    bounty: kind, startBounty: String(pick([0.05, 1], [0.1, 3], [0.15, 1])), avgBounty: String(usual || 1),
  }, avg, positions, heads);
  const deepest = Math.max(...stacks);
  const cfg = {
    positions, posts: positions.map((_, i) => (i === seats - 2 ? 0.5 : i === seats - 1 ? 1 : 0)), ante: 0.125, rake_pct: 0, rake_cap: 0,
    // with limps an eight-handed game is too large for the card
    stack: deepest, ...(uneven ? { stacks } : {}), limp: r() < 0.6 && seats <= 6,
    open_raises: [pick([2, 2], [2.2, 1], [2.5, 1])], raise_mults: [pick([2.5, 1], [3, 1])], max_raises: 3, add_allin: true,
    realization: 'leafnet', leaf_net: 'v4', card_removal: true, icm,
  };
  const name = `${early ? 'e' : 'm'}${String(n).padStart(3, '0')}-${left === 'ft' ? `ft${seats}` : `left${left}`}-${kind || 'none'}-${avg}`;
  fs.writeFileSync(path.join(out, `${name}.json`), JSON.stringify(cfg));
}
