// My Hands: SIZES, what each bet size would have earned on the river.
//
// The check prices the sizes on its menu, usually one a street, so it cannot
// say that another size would have done better. For a river decision with a
// bet to make the hands worker solves the river again from the ranges both
// players bring there, once per size (crates/server/src/river_sizes.rs), and
// keeps on the decision
//   d.sizes = { pot, stack, you, check, rows, kinds, cells, own }
//     you     0 when the user checked, else 1 + their size's place in `rows`
//             (-1 only in Practice: an answer that has no row)
//     check   what a check is worth to their cards, bb
//     rows    smallest first: { to (bb), allin, rare, ev, range, does: [fold,
//             call, raise] }: the bet, what it is worth to their cards, what
//             their whole range makes when it is its one size, how much of
//             the other player's range does what; `rare`: a size the range
//             hardly makes, even as its only one
//     kinds   [kind, share, fold and call per size, ...] of the other player
//     cells   [chart cell, share, check then per size, ...] of the user, from
//             a solve with every size in it; `own` the same per kind of hand
// (kinds, cells and shares as in hand_who.js; the rest in thousandths), or
// { none: 'one' | 'failed' } where there is nothing to compare, or null where
// there was no bet to make or three players were still in. This file turns that
// into what the block shows.
// Pure: `node tools/test_hand_sizes.mjs`.

import { GROUPS, SAME_HAND, storyGroup } from './why.js';
import { classify } from './classify.js';
import { cardFromString } from './cards.js';
import { readKind, whoCell, cellLabel, pairs } from './hand_who.js';
import { NOISE_BB } from './hand_check.js';

/** The server level whose check compares the river's bet sizes. */
export const SIZES_LEVEL = 49;
/** The same on a flop that three players saw, once two are left. */
export const THREE_SIZES_LEVEL = 99;
/** The level that compares the sizes a decision lacks (`lacksSizes`). */
export const sizesLevel = d => (d.players ? THREE_SIZES_LEVEL : SIZES_LEVEL);

/** Two sizes this close, as a share of the pot, are equally good for a hand:
 *  the river is solved to a small fraction of that, but the ranges come from
 *  a flop solve that stops at 0.3% of its own pot. */
const SAME = 0.0075;
/** The same for the whole range, whose sum moves far less than one hand's. */
const SAME_RANGE = 0.0015;
/** At most this many kinds of the other player's hands get a row. */
export const KIND_ROWS = 8;
/** A kind under this share of their range, and of what stays in, gets none. */
const THIN = 0.01;
/** What is left of their range gets a row of its own from this share on. */
const REST = 0.01;
/** A kind of the user's own hands under this share of the range is not worth
 *  a line beside the chart, nor a cell a colour. */
const THIN_KIND = 0.01, THIN_CELL = 0.0005;

/** A river decision with a bet to make that was checked before its
 *  `sizesLevel`. On a flop of three (`players`: how many are still in) such a
 *  check kept null for it, and with all three in there is nothing to compare. */
export const lacksSizes = d => d?.street === 2 && (d.players ? d.players === 2 && !d.sizes : d.sizes === undefined) && !!d.actions?.some(a => a.kind === 'check');

/** Where another action than the one played stands among the sizes: 0 for a
 *  check, else 1 + the row of that bet, or -1 when no row is within 5% of it
 *  (Practice, where the answer may differ from what was done at the table). */
export function placeOf(sizes, action) {
  if (action.kind === 'check') return 0;
  const off = r => Math.abs(Math.log(r.to / action.amount));
  const near = sizes.rows.reduce((a, b) => (off(b) < off(a) ? b : a));
  return off(near) < 0.05 ? 1 + sizes.rows.indexOf(near) : -1;
}

const share = x => x / 1e4;
const part = x => x / 1e3;

/** "75%", or "All-in". */
const sizeName = (r, pot) => (r.allin ? 'All-in' : `${Math.round(100 * r.to / pot)}%`);

/** The sizes `list` (places in `labels`) as words: "75%", "50 to 100%", "75%
 *  to all-in"; the last one alone when they are not side by side. */
function span(list, labels) {
  const low = t => (t === 'All-in' ? 'all-in' : t);
  const a = list[0], b = list.at(-1);
  if (a === b || b - a !== list.length - 1) return low(labels[b]);
  return labels[b] === 'All-in' ? `${labels[a]} to all-in` : `${labels[a].replace('%', '')} to ${labels[b]}`;
}

/**
 * The block of a decision, or null when it has none.
 *   cols    [{ label, to, you, over (bb more than a check), gives (bb less
 *           than the best), best, rare }], a check first
 *   head    what it comes to, for the heading
 *   sums    the same as pairs of a name and a number, for the folded block
 *   all     the other player's whole range per size: [fold, call, raise]
 *   kinds   [{ name, share, does: [[fold, call, raise] per size] }], the ones
 *           that fold most first
 *   range   per size { gives, best } for the user's whole range, or null
 *   chart   who bets which size (chartOf)
 */
export function sizesOf(d, cards) {
  const s = d?.sizes;
  if (!s || !Array.isArray(s.rows) || s.rows.length < 2 || !Number.isFinite(s.check)) return null;
  const evs = [s.check, ...s.rows.map(r => r.ev)];
  if (!evs.every(Number.isFinite)) return null;
  const labels = ['Check', ...s.rows.map(r => sizeName(r, s.pot))];
  const top = Math.max(...evs), near = Math.max(NOISE_BB, SAME * s.pot);
  const cols = evs.map((ev, i) => ({
    label: labels[i], to: i ? s.rows[i - 1].to : 0, you: i === s.you, over: ev - s.check,
    gives: top - ev, best: top - ev < near, rare: i > 0 && !!s.rows[i - 1].rare,
  }));
  const made = s.rows.map(r => r.range);
  const most = Math.max(...made), close = Math.max(0.01, SAME_RANGE * s.pot);
  const n = s.rows.length;
  return {
    cols, ...headOf(cols), all: s.rows.map(r => r.does.map(part)), kinds: kindsOf(s.kinds, n),
    range: made.every(Number.isFinite) ? made.map(x => ({ gives: most - x, best: most - x < close })) : null,
    chart: chartOf(s, labels, d.board, cards),
  };
}

/** What the numbers come to, in a few words. */
function headOf(cols) {
  const labels = cols.map(c => c.label), you = cols.findIndex(c => c.you), mine = cols[you];
  const best = cols.map((c, i) => i).filter(i => cols[i].best), bets = best.filter(i => i > 0);
  const every = bets.length === cols.length - 1;
  if (!mine) {
    const does = !bets.length ? 'check' : span(bets, labels);
    const words = every ? 'the size barely matters here' : bets.length ? `best here: ${does}` : 'a check is best: every size earns less';
    return { head: words, sums: [['best', does]] };
  }
  const lost = mine.gives, yours = you ? `your ${labels[you] === 'All-in' ? 'all-in' : labels[you]}` : 'your check';
  // sizes that differ by little beside what betting itself brings
  const spread = Math.max(...cols.slice(1).map(c => c.gives)) - Math.min(...cols.slice(1).map(c => c.gives));
  const sums = [['best', best[0] === 0 && !bets.length ? 'check' : best[0] === 0 ? `check or ${span(bets, labels)}` : span(bets, labels)],
    [yours, mine.best ? 'as good' : `−${lost.toFixed(1)}`]];
  let head;
  if (mine.best) {
    if (best.length === cols.length) head = 'a check and every size earn about the same';
    else if (!you) head = bets.length ? `a check is as good as the best bet` : 'a check is best: every size earns less';
    else if (every) head = 'the size barely matters here';
    else head = best.length === 1 ? `${yours} is the best size` : `${yours} is as good as any size`;
  } else if (!bets.length) {
    head = `a check earns ${lost.toFixed(1)} bb more than ${yours}`;
  } else if (!you) {
    head = every || spread < 0.1 * lost ? `just bet: the size barely matters here`
      : `bet ${span(bets, labels)}: ${lost.toFixed(1)} bb more than your check`;
  } else {
    const way = bets.every(i => i > you) ? 'go bigger: ' : bets.every(i => i < you) ? 'go smaller: ' : '';
    head = `${way}${span(bets, labels)} earns ${lost.toFixed(1)} bb more than ${yours}`;
  }
  return { head, sums };
}

/** The other player's kinds of hand and what they do against each size. */
function kindsOf(flat, n) {
  const kinds = new Map();
  for (const [kind, sh, ...x] of pairs(flat, 2 + 2 * n)) {
    const { story } = readKind(kind);
    if (!kinds.has(story)) kinds.set(story, { story, share: 0, w: Array.from({ length: n }, () => [0, 0, 0]) });
    const k = kinds.get(story);
    k.share += share(sh);
    for (let i = 0; i < n; i++) {
      const fold = part(x[2 * i]), call = part(x[2 * i + 1]);
      [fold, call, Math.max(0, 1 - fold - call)].forEach((v, r) => { k.w[i][r] += v * share(sh); });
    }
  }
  const all = [...kinds.values()];
  const stay = k => k.w.reduce((s, x) => s + x[1] + x[2], 0), stays = all.reduce((s, k) => s + stay(k), 0) || 1;
  // the kinds that are most of the range, and those that are most of what
  // stays in: a small kind that always calls says more than its share does
  const weight = k => Math.max(k.share, stay(k) / stays);
  const big = all.filter(k => weight(k) >= THIN).sort((a, b) => weight(b) - weight(a));
  const shown = big.slice(0, big.length <= KIND_ROWS + 1 ? big.length : KIND_ROWS);
  const row = (name, list) => {
    const held = list.reduce((s, k) => s + k.share, 0);
    return { name, share: held, does: Array.from({ length: n }, (_, i) => [0, 1, 2].map(r => (held > 0 ? list.reduce((s, k) => s + k.w[i][r], 0) / held : 0))) };
  };
  const folds = r => r.does.reduce((s, x) => s + x[0], 0) / n;
  const rows = shown.map(k => row(k.story === SAME_HAND ? 'The same hand' : GROUPS[k.story]?.[1] || 'Other hands', [k]))
    .sort((a, b) => (Math.abs(folds(b) - folds(a)) > 0.01 ? folds(b) - folds(a) : b.share - a.share));
  const rest = all.filter(k => !shown.includes(k));
  if (rest.reduce((s, k) => s + k.share, 0) >= REST) rows.push(row(`${rest.length} more kinds`, rest));
  return rows;
}

/** What a kind of the user's hands does, in words: "check", "bet 50 to 100%",
 *  "check or all-in". `mix`: how often it checks, then per size. */
export function sizeWords(mix, labels) {
  const bet = 1 - mix[0];
  if (bet < 0.2) return 'check';
  const by = mix.slice(1).map(x => x / bet), big = by.indexOf(Math.max(...by));
  // one size when most of the bets are that one, else from where the middle
  // three quarters of them start to where they end
  let lo = big, hi = big;
  if (by[big] <= 0.6) {
    let sum = 0;
    lo = -1;
    by.some((x, i) => { sum += x; if (lo < 0 && sum > 0.12) lo = i; hi = i; return sum >= 0.88; });
  }
  const list = [];
  for (let i = lo; i <= hi; i++) list.push(i + 1);
  const words = span(list, labels), does = words === 'all-in' ? 'all-in' : `bet ${words}`;
  return bet > 0.8 ? does : `check or ${does}`;
}

/** Which of the user's hands like which size: the 169 cells ({ label, mix:
 *  how often it checks, then per size, or null, me: the user's hand }) and
 *  their kinds of hand ({ name, words, me }), strongest first. */
function chartOf(s, labels, board, cards) {
  const n = labels.length, mixes = flat => pairs(flat, 2 + n).map(([key, sh, ...x]) => ({ key, share: share(sh), mix: x.map(part) }));
  const held = new Map(mixes(s.cells).filter(c => c.share >= THIN_CELL).map(c => [c.key, c.mix]));
  const two = (cards || []).map(cardFromString), me = two.length === 2 ? cellOf(cards) : '';
  const cells = [];
  for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) {
    const label = cellLabel(i, j);
    cells.push({ label, mix: held.get(whoCell(i, j)) || null, me: label === me });
  }
  const kinds = new Map();
  for (const { key, share: sh, mix } of mixes(s.own)) {
    const { story } = readKind(key);
    if (!kinds.has(story)) kinds.set(story, { story, share: 0, sums: mix.map(() => 0) });
    const k = kinds.get(story);
    k.share += sh;
    mix.forEach((x, i) => { k.sums[i] += x * sh; });
  }
  const own = two.length === 2 ? storyGroup(classify((board || []).map(cardFromString), two[0], two[1])) : null;
  const rows = [...kinds.values()].filter(k => k.share >= THIN_KIND || k.story === own).sort((a, b) => a.story - b.story)
    .map(k => ({ name: GROUPS[k.story]?.[1] || 'Other hands', me: k.story === own, words: k.share > 0 ? sizeWords(k.sums.map(x => x / k.share), labels) : '—' }));
  return { labels, cells, rows };
}

/** ['Qh', 'Jh'] as its chart cell's name, 'QJs'. */
function cellOf(cards) {
  const order = '23456789TJQKA';
  const [a, b] = [...cards].sort((x, y) => order.indexOf(y[0]) - order.indexOf(x[0]));
  return a[0] === b[0] ? a[0] + b[0] : `${a[0]}${b[0]}${a[1] === b[1] ? 's' : 'o'}`;
}
