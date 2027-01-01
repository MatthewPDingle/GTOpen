// My Hands: which of the other player's hands a line of WHY means.
//
// A line of WHY in the opened hand names kinds of hand ("called by second
// pair, third pair and weaker top pair"). The hands worker also keeps, for
// every part of a split, the hands it comes from (`from_of` and `opp_of` in
// crates/server/src/hands.rs), as flat lists of whole numbers:
//   d.opp = { kinds: [kind, ahead, behind, ...], cells: [cell, share, ...] }
//     what the other player holds at the decision, as the user's cards meet
//     it: per kind of hand the share of the range the user is ahead of and
//     the share they are behind, and the share of each chart cell
//   w.from = [ per part: [] | [[kind, amount, share, ...], [cell, share, ...], raises] ]
//     per kind of hand what it adds to the part and how much of the range is
//     hands of that kind giving the reply the part is about (a hand that
//     calls 60% of the time counts 60% of itself in "called by"), and the
//     same share per chart cell; `raises`: how much of a call line's share
//     is hands that RAISE (a weaker hand's raise is value too), so the line
//     says "call or raise"
// with kind = 8 * made + draw (classify.js's MADE_ORDER and DRAW_ORDER), or
// SAME_HAND for the hands level with the user's (the same hand in other
// suits: neither ahead nor behind, all of its share comes first), cell
// a place in the 13 x 13 chart (whoCell), amounts in thousandths of a bb and
// shares in hundredths of a percent of the other player's range.
//
// This file turns that into what the tip of a line shows: the kinds of hand
// with how much each brings, how much of the range they are and how many of
// them give the reply, the kinds with a draw apart from those without, and
// the chart. Pure: `node tools/test_hand_who.mjs`.

import { GROUPS, SAME_KIND, SAME_HAND, storyGroup, sortOf } from './why.js';
import { MADE_ORDER, DRAW_ORDER } from './classify.js';
import { RANKS } from './cards.js';

/** The server level whose check keeps the hands each part comes from. */
export const WHO_LEVEL = 32;

/** Which of the other player's hands can be in a part: the ones the user's
 *  cards are ahead of, the ones they are behind, or either. */
const SIDE = {
  value: 'ahead', denial: 'ahead', bloat: 'ahead',
  bluff: 'behind', draw: 'behind', later: 'behind', block: 'behind', pays: 'behind',
  lost: 'both', raised: 'both', split: 'both', pot: 'both',
};
/** The reply a part is about. */
const REPLY = {
  value: 'calls', draw: 'calls', later: 'calls', block: 'calls', pays: 'calls', bloat: 'calls',
  denial: 'folds', bluff: 'folds', lost: 'folds', raised: 'raises', split: 'folds', pot: 'folds',
};

/** What a kind of hand has beside what it is, in the order the tip lists
 *  them: [key, words]. A made hand's draw; for a hand with nothing, a
 *  backdoor flush draw or not. */
const EXTRAS = [
  ['combo', 'with a combo draw'],
  ['fd', 'with a flush draw'],
  ['oesd', 'with an open-ender'],
  ['gutshot', 'with a gutshot'],
  ['bd', 'with a backdoor flush draw'],
  ['none', 'no draw'],
];
const EXTRA_OF = { combo: 'combo', nut_fd: 'fd', fd: 'fd', oesd: 'oesd', gutshot: 'gutshot', bdfd2: 'bd', bdfd1: 'bd', no_draw: 'none' };

/** At most this many kinds of hand get a row; the rest go in one last row. */
export const WHO_ROWS = 6;
/** A kind under this share of the line's amount goes in the last row. */
const SMALL = 0.03;
/** A call line says "call or raise" when this much of its hands raise. */
const RAISES = 0.02;
/** A draw (or no draw) under this share of the range is not worth a row. */
const THIN = 0.0003;

export const pairs = (flat, n) => {
  const out = [];
  for (let i = 0; i + n <= (flat?.length || 0); i += n) out.push(flat.slice(i, i + n));
  return out;
};

/** A kind's number as its story group (an index into why.js GROUPS) and
 *  what it has beside (a key of EXTRAS; null for a draw, which is its own
 *  kind of hand). */
export function readKind(kind) {
  if (kind === SAME_HAND) return { story: SAME_HAND, extra: null };
  const cat = { made: MADE_ORDER[kind >> 3], draw: DRAW_ORDER[kind & 7] };
  const story = storyGroup(cat);
  return { story, extra: sortOf(story) === 'draw' ? null : EXTRA_OF[cat.draw] ?? 'none' };
}

/** A chart cell's number for the cell in row `i`, column `j` of the chart
 *  as it is drawn (aces first, suited hands above the pairs): `chart_cell`
 *  in hands.rs. */
export const whoCell = (i, j) => 13 * (12 - i) + (12 - j);
/** 'AKs', 'T9o', 'QQ' for that cell. */
export function cellLabel(i, j) {
  const a = RANKS[12 - i], b = RANKS[12 - j];
  return i === j ? a + b : i < j ? `${a}${b}s` : `${b}${a}o`;
}
/** How many combos a cell is: 6 for a pair, 4 suited, 12 offsuit. */
export const cellCombos = (i, j) => (i === j ? 6 : i < j ? 4 : 12);

/** A range as the 169 cells of its chart, from a flat list [cell, share, ...]:
 *  { cell, label, held: the share of the range it is, tall: its weight beside
 *  the fullest cell's (0 to 1) }. */
export function chartOf(flat) {
  const held = new Map(pairs(flat, 2).map(([c, s]) => [c, s / 1e4]));
  const cells = [];
  for (let i = 0; i < 13; i++) {
    for (let j = 0; j < 13; j++) {
      const cell = whoCell(i, j), h = held.get(cell) || 0;
      cells.push({ cell, label: cellLabel(i, j), held: h, tall: h / cellCombos(i, j) });
    }
  }
  const fullest = Math.max(...cells.map(c => c.tall));
  for (const c of cells) c.tall = fullest > 0 ? c.tall / fullest : 0;
  return cells;
}

/** A decision after the flop whose WHY was kept without the hands behind
 *  its lines (checked before WHO_LEVEL): the hand's flop has to be solved
 *  again to get them. */
export function lacksWho(d) {
  const whys = (d?.whys || []).filter(w => Array.isArray(w?.parts));
  return whys.length > 0 && !whys.some(w => Array.isArray(w.from));
}

/**
 * The hands behind one line of a split. `d`: the decision, `w`: the split,
 * `k`: the part's index in the split's lists (or several, for a line made of
 * more than one part), `part`: its name. `own`: the
 * story group of the user's own hand (names "weaker top pair"); `closes`:
 * the split is of a call against a fold, which has no reply to count.
 * Null when the check did not keep them.
 *   share   how much of the other player's range is in the line (0 to 1)
 *   reply   'calls' | 'folds' | 'raises' | 'calls or raises': what `often`
 *           counts, null for a call against a fold
 *   rows    the kinds of hand, the one that brings most first:
 *           { name, amount (bb), share (of the range), often (how many of
 *           the hands of that kind give the reply, 0 to 1 or null),
 *           subs: the same per draw the kind can have, when it has several }
 *   rest    the kinds too small for a row, as one: { amount, share } or null
 *   cells   169 of { held, part, tall }: how much of the range the cell is,
 *           how much of the range is the cell in this line, and the cell's
 *           weight in the range beside the fullest cell's (0 to 1)
 */
export function whoOf(d, w, k, part, { own = null, closes = false } = {}) {
  const from = [k].flat().map(n => w?.from?.[n]).filter(x => Array.isArray(x) && x.length >= 2);
  if (!from.length || !d?.opp) return null;
  const f = [from.flatMap(x => x[0]), from.flatMap(x => x[1]), from.reduce((s, x) => s + (x[2] || 0), 0)];
  const side = SIDE[part] || 'both';
  const kinds = new Map();
  const kindOf = story => {
    if (!kinds.has(story)) kinds.set(story, { story, held: 0, amount: 0, share: 0, extras: new Map() });
    return kinds.get(story);
  };
  const extraOf = (row, extra) => {
    if (!row.extras.has(extra)) row.extras.set(extra, { held: 0, amount: 0, share: 0 });
    return row.extras.get(extra);
  };
  for (const [kind, ahead, behind] of pairs(d.opp.kinds, 3)) {
    const { story, extra } = readKind(kind);
    // the same hand is on no side: it counts whole in every line
    const held = (story === SAME_HAND || side === 'both' ? ahead + behind : side === 'ahead' ? ahead : behind) / 1e4;
    const row = kindOf(story);
    row.held += held;
    if (extra) extraOf(row, extra).held += held;
  }
  let share = 0, total = 0;
  for (const [kind, amount, sh] of pairs(f[0], 3)) {
    const { story, extra } = readKind(kind);
    const row = kindOf(story);
    row.amount += amount / 1e3;
    row.share += sh / 1e4;
    if (extra) { const e = extraOf(row, extra); e.amount += amount / 1e3; e.share += sh / 1e4; }
    share += sh / 1e4;
    total += Math.abs(amount / 1e3);
  }
  const often = x => (closes || !(x.held > 0) ? null : Math.max(0, Math.min(1, x.share / x.held)));
  const all = [...kinds.values()].filter(r => Math.abs(r.amount) >= 0.0005 || r.share >= 0.00005)
    .sort((a, b) => Math.abs(b.amount) - Math.abs(a.amount) || b.share - a.share);
  const shown = all.filter((r, n) => n < WHO_ROWS && (n === 0 || Math.abs(r.amount) >= SMALL * total));
  const others = all.filter(r => !shown.includes(r));
  const rows = shown.map(r => {
    const title = r.story === SAME_HAND ? 'The same hand' : GROUPS[r.story]?.[1] || 'Other hands';
    const sideWord = r.story !== SAME_HAND && r.story === own ? SAME_KIND[part] : null;
    const extras = EXTRAS.filter(([key]) => (r.extras.get(key)?.held || 0) >= Math.max(THIN, 0.05 * r.held));
    return {
      name: sideWord ? `${sideWord[0].toUpperCase()}${sideWord.slice(1)} ${GROUPS[r.story][2]}` : title,
      amount: r.amount, share: r.share, often: often(r),
      subs: extras.length < 2 ? [] : extras.map(([key, words]) => {
        const e = r.extras.get(key);
        return { name: words, amount: e.amount, share: e.share, often: often(e) };
      }),
    };
  });
  const rest = others.length
    ? { amount: others.reduce((s, r) => s + r.amount, 0), share: others.reduce((s, r) => s + r.share, 0), kinds: others.length }
    : null;
  // the chart: each cell's weight in the range, and how much of it is in the line
  const inPart = new Map();
  for (const [c, s] of pairs(f[1], 2)) inPart.set(c, (inPart.get(c) || 0) + s / 1e4);
  const cells = chartOf(d.opp.cells).map(({ cell, ...c }) => ({ ...c, part: Math.min(c.held, inPart.get(cell) || 0) }));
  // a line about calls that raises feed too says so
  const reply = closes ? null : REPLY[part] || null;
  const raised = reply === 'calls' && (f[2] || 0) / 1e4 >= Math.max(0.0005, RAISES * share);
  return { share, reply: raised ? 'calls or raises' : reply, rows, rest, cells };
}

/** What a line's hands are, in a sentence part: "what BB calls with that
 *  you are ahead of". `who`: the other player's seat name; `base`: what the
 *  action is compared with ('check', 'call', ...); `closes`: a call against
 *  a fold, where the other player is the one who bet; `reply`: the line's
 *  reply as whoOf gives it ('calls or raises' where raises feed it too);
 *  `cost`: what a cost comes from (popRows). */
export function whoAbout(part, { who = 'the other player', base = 'check', closes = false, reply = null, told = true, cost = null } = {}) {
  const calls = reply === 'calls or raises' ? reply : 'calls';
  if (closes) {
    switch (part) {
      case 'value': return `what ${who} bets that you are ahead of`;
      case 'draw': return `what ${who} bets that is ahead of you now, and that you catch up with often enough`;
      case 'later': return `what ${who} bets that is ahead of you now, and that folds to a later bet often enough`;
      case 'pays': return `what ${who} bets that is ahead of you`;
      case 'bloat': return `what ${who} bets that you are ahead of now and lose to later`;
      case 'split': return `what ${who} bets that you split the pot with`;
      default: return `what ${who} bets`;
    }
  }
  switch (part) {
    case 'value': return `what ${who} ${calls} with that you are ahead of`;
    case 'denial': return `what ${who} folds that you are ahead of`;
    case 'bluff': return `what ${who} folds that is ahead of you`;
    case 'pot': return `what ${who} folds, which wins you the pot`;
    case 'split': return `what ${who} folds that would split the pot with you`;
    case 'draw': return told ? `what ${who} ${calls} with that is ahead of you now, and that you catch up with in a bigger pot`
      : `what ${who} ${calls} with that is ahead of you, where you still do better than after a ${base}`;
    case 'later': return `what ${who} ${calls} with that is ahead of you now, and folds to a later bet`;
    case 'block': return `what ${who} ${calls} with that is ahead of you, where you lose less than after a ${base}`;
    case 'lost': return `what ${who} folds that would have paid you more after a ${base}`;
    case 'pays': return `what ${who} calls with that is ahead of you`;
    case 'bloat': return `what ${who} calls with that you are ahead of, ${cost === 'less' ? `that would have paid you more after a ${base}` : 'where the bigger pot costs you later'}`;
    case 'raised': return `what ${who} raises with`;
    default: return `what ${who} holds`;
  }
}

/** A share of the range as a percent: "21%", "3.4%", "0.2%", "<0.1%". */
export function sharePct(x) {
  const p = x * 100;
  if (!(p >= 0.05)) return p > 0 ? '<0.1%' : '0%';
  return `${p >= 9.95 ? p.toFixed(0) : p.toFixed(1)}%`;
}
/** How many of a kind give the reply: "93%", "all", "none". */
export function oftenPct(x) {
  if (x == null) return '';
  return x >= 0.995 ? 'all' : x < 0.005 ? 'none' : `${Math.round(x * 100)}%`;
}
/** An amount in bb with its sign: "+0.52", "−0.10", and "0.00" for one
 *  that rounds to nothing. */
export function bbSigned(x) {
  const t = Math.abs(x).toFixed(2);
  return t === '0.00' ? t : `${x > 0 ? '+' : '−'}${t}`;
}

/** A reply as the verb after "of them": 'calls or raises' is "call or raise". */
export const replyVerb = reply => String(reply || '').split(' ').map(w => w.replace(/s$/, '')).join(' ');
