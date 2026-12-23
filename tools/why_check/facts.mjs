// The numbers behind a why_check run: per comparison, the pieces of the other
// player's range with what the cards and the solve say about each.
import { readFileSync, existsSync } from 'node:fs';
import { cardFromString, rank, suit } from '../../web/js/cards.js';

export const ENDS = ['wins', 'takes', 'splits', 'folds', 'loses'];
const MADE = ['sf', 'quads', 'boat', 'flush', 'straight', 'set', 'trips', 'two_pair', 'overpair', 'top_pair', 'underpair', 'second_pair', 'third_pair', 'weak_pair', 'ace_high', 'king_high', 'no_made'];

function five(cs) {
  const r = cs.map(rank).sort((a, b) => b - a), flush = cs.every(c => suit(c) === suit(cs[0]));
  const cnt = new Map(); for (const x of r) cnt.set(x, (cnt.get(x) || 0) + 1);
  const g = [...cnt].sort((a, b) => b[1] - a[1] || b[0] - a[0]);
  let st = -1;
  if (cnt.size === 5) { if (r[0] - r[4] === 4) st = r[0]; else if (r[0] === 12 && r[1] === 3) st = 3; }
  const kind = st >= 0 && flush ? 8 : g[0][1] === 4 ? 7 : g[0][1] === 3 && g[1][1] === 2 ? 6 : flush ? 5 : st >= 0 ? 4
    : g[0][1] === 3 ? 3 : g[0][1] === 2 && g[1][1] === 2 ? 2 : g[0][1] === 2 ? 1 : 0;
  const order = st >= 0 ? [st] : g.flatMap(([x, n]) => Array(n).fill(x));
  return order.concat(Array(5 - order.length).fill(0)).reduce((s, x) => s * 13 + x, kind);
}
const seen = new Map();
/** How strong two cards are on the board as it lies (3 to 5 cards). */
export function strength(board, a, b) {
  const key = board.join() + '|' + (a < b ? `${a},${b}` : `${b},${a}`);
  let v = seen.get(key);
  if (v === undefined) {
    const cs = [...board, a, b];
    v = 0;
    const pick = (from, left, got) => {
      if (!left) { v = Math.max(v, five(got)); return; }
      for (let i = from; i <= cs.length - left; i++) pick(i + 1, left - 1, [...got, cs[i]]);
    };
    pick(0, 5, []);
    seen.set(key, v);
  }
  return v;
}

const ends = (row, at) => ENDS.map((_, e) => ({ often: row[at + 2 * e] / 1e6, bb: row[at + 2 * e + 1] / 1e5 }));

/** Per comparison key "hand.decision.base.target" of game `n`: { replies, pieces }. */
export function facts(dir, n, combos) {
  const file = `${dir}/raw-${n}.jsonl`;
  if (!existsSync(file)) return new Map();
  const out = new Map();
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    if (!line) continue;
    const r = JSON.parse(line);
    const { combo, board } = combos(r.hand, r.decision);
    const [h1, h2] = combo.match(/../g).map(cardFromString), b = board.match(/../g).map(cardFromString);
    const mine = strength(b, h1, h2);
    const by = new Map();
    for (const row of r.pieces) {
      const p = by.get(row[7]);
      if (p) { p.share += row[4] / 1e6; continue; }
      const now = Math.sign(mine - strength(b, row[0], row[1]));
      by.set(row[7], {
        c: [row[0], row[1]], made: MADE[row[2] >> 3], draw: row[2] & 7, kind: row[2],
        ahead: row[3] === 1, level: row[3] === 2, now,
        share: row[4] / 1e6, wins: row[5] / 1e4, ties: row[6] / 1e4,
        base: ends(row, 8), after: r.replies.map((_, k) => ends(row, 18 + 10 * k)),
      });
    }
    out.set(`${r.hand}.${r.decision}.${r.base}.${r.target}`, { replies: r.replies, pieces: [...by.values()] });
  }
  return out;
}
