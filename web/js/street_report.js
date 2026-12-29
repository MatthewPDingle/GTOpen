// POSTFLOP REPORTS "turn report" / "river report": one decision of the hand
// read on EVERY card that can come next, from the solve open in Browse. The
// page reads the cards over /api/node (street_report_view.js); this file is
// the arithmetic and the words. No DOM here; tools/test_street_report.mjs.
//
// A LEVEL is one decision of the new street on every card:
//   { actor, actions: [{label, kind, amount}], pot, (three players: next, able,)
//     cards: { 'Kc': { p: [{w, ev, eq} per player], h: [[c1, c2, w, reach, ev, eq, s0, s1, ...]] } } }
// `h` holds the acting player's hands. `w` = reach x valid (the weight every
// range number of the app uses), `reach` alone sets how full a grid cell is.

import { rank, suit, cardFromString, comboIndex, weightsToText, RANKS } from './cards.js';
import { classify } from './classify.js';
import { GAINS, PLAYED } from './why.js';
import { SIDES, cleanName } from './positions.js';

export const H = { C1: 0, C2: 1, W: 2, REACH: 3, EV: 4, EQ: 5, S: 6 };

// ------------------------------------------------------------- cards ----

/** Kinds of card, in the order the page lists them: [key, title, inside a
 *  sentence ("on ..."), note]. Every card is exactly ONE kind (the first that
 *  fits of: pairs the board, flush, straight, overcard, high card), so the
 *  kinds split the deck and a grid per kind adds up to the whole. */
export const CARD_KINDS = [
  ['over', 'Overcard', 'an overcard', 'higher than every card on the board'],
  ['high', 'High card', 'a high card', 'a ten or higher that pairs nothing'],
  ['blank', 'Blank', 'a blank', 'a low card that changes little'],
  ['straight', 'Straight card', 'a straight card', 'a straight becomes possible'],
  ['flush', 'Flush card', 'a flush card', 'a flush becomes possible'],
  ['pair', 'Pairs the board', 'a card that pairs the board', ''],
];
const KIND_AT = new Map(CARD_KINDS.map((k, i) => [k[0], i]));
export const kindTitle = key => CARD_KINDS[KIND_AT.get(key)]?.[1] || key;
export const kindWords = key => CARD_KINDS[KIND_AT.get(key)]?.[2] || key;

const asCard = c => typeof c === 'number' ? c : cardFromString(c);
export const asCards = b => (Array.isArray(b) ? b : (b.match(/../g) || [])).map(asCard);

/** The kind of `card` on `board` (the cards before it, 3 or 4 of them). The
 *  pair, flush and straight rules are report_turns.js's (the flop reports'
 *  Turn cards view), which a test holds this to. */
export function cardKind(board, card) {
  const cs = asCards(board), c = asCard(card), r = rank(c);
  if (cs.some(x => rank(x) === r)) return 'pair';
  if (cs.filter(x => suit(x) === suit(c)).length >= 2) return 'flush';
  const ranks = new Set();
  for (const x of cs) { ranks.add(rank(x)); if (rank(x) === 12) ranks.add(-1); }
  const runs = at => {
    for (let lo = at - 4; lo <= at; lo++) {
      let n = 0;
      for (const x of ranks) if (x !== at && x >= lo && x <= lo + 4) n++;
      if (n >= 2) return true;
    }
    return false;
  };
  if (runs(r) || (r === 12 && runs(-1))) return 'straight';
  if (r > Math.max(...cs.map(rank))) return 'over';
  return r >= 8 ? 'high' : 'blank';
}

/** Cards high to low, spades first within a rank. */
export const sortCards = cards => cards.slice().sort((a, b) =>
  rank(asCard(b)) - rank(asCard(a)) || suit(asCard(b)) - suit(asCard(a)));

const SUIT_WORDS = { s: ['Spades', 'a spade'], h: ['Hearts', 'a heart'], d: ['Diamonds', 'a diamond'], c: ['Clubs', 'a club'] };

export const suitTitle = s => SUIT_WORDS[s][0];

/** The cards in groups: by kind of card (`by` = 'kind'), by rank ('rank') or
 *  by suit ('suit'). [{key, label, words, sub (its ranks, "K Q J T"), cards}],
 *  empty groups left out. A rank also has `kind` (what its cards are, the
 *  flush aside) and `flush` (its cards that bring a flush as well). */
export function cardGroups(board, cards, by = 'kind') {
  const ranksOf = cs => [...new Set(sortCards(cs).map(c => c[0]))].join(' ');
  if (by === 'suit') {
    const on = asCards(board);
    return ['s', 'h', 'd', 'c'].map(s => {
      const n = on.filter(x => suit(x) === suit(asCard('A' + s))).length;
      return { key: 's' + s, label: SUIT_WORDS[s][0], words: SUIT_WORDS[s][1],
        sub: n >= 2 ? 'flush card' : n === 1 ? 'one on the board' : 'none on the board',
        cards: sortCards(cards.filter(c => c[1] === s)) };
    }).filter(g => g.cards.length);
  }
  if (by === 'rank') {
    const out = [];
    for (let r = 12; r >= 0; r--) {
      const cs = sortCards(cards.filter(c => c[0] === RANKS[r]));
      if (!cs.length) continue;
      // Only the flush depends on the suit, so a rank is named for what its
      // other cards are, and the cards that also bring a flush are listed
      // apart (`flush`): on 2s2hTs an ace is an overcard, and As a flush card.
      const kinds = cs.map(c => cardKind(board, c));
      const kind = kinds.find(k => k !== 'flush') || 'flush';
      out.push({ key: 'r' + RANKS[r], label: RANKS[r], words: aRank(RANKS[r]), sub: kindTitle(kind), kind,
        flush: kind === 'flush' ? [] : cs.filter((c, i) => kinds[i] === 'flush'), cards: cs });
    }
    return out;
  }
  return CARD_KINDS.map(([key, label, words]) => {
    const cs = sortCards(cards.filter(c => cardKind(board, c) === key));
    return { key, label, words, sub: ranksOf(cs), cards: cs };
  }).filter(g => g.cards.length);
}

// ----------------------------------------------------------- reading ----

/** A failed read that is worth another try: no reply at all, a reply cut
 *  off part way (api.js calls that "invalid JSON response"), or a tunnel or
 *  proxy saying busy. A phone on a tunnel sees these now and then, and a
 *  river read is a thousand replies. */
export const passing = e => !!e && (e.status === 0 || [408, 429, 502, 503, 504].includes(e.status) || /invalid JSON/i.test(e.message || ''));

/** Run `job`; when it fails in passing, wait and run it again, up to `tries`
 *  runs in all, each wait three times the one before. */
export async function retry(job, { tries = 4, wait = 500, sleep = ms => new Promise(r => setTimeout(r, ms)) } = {}) {
  for (let n = 1; ; n++) {
    try { return await job(); } catch (e) {
      if (n >= tries || !passing(e)) throw e;
      await sleep(wait * 3 ** (n - 1));
    }
  }
}

/** An error in words for the page: a lost connection says so, not "200 — invalid JSON response". */
export const errorWords = e => passing(e)
  ? 'The connection to GTOpen was lost while this was being read. Try again.'
  : (e?.message || String(e));

/** "a K", "an A", "an 8". */
export const aRank = r => (r === 'A' || r === '8' ? 'an ' : 'a ') + r;

// ------------------------------------------------------------- hands ----

/** Kinds of hand for the filters beside the grids and the menus: [key,
 *  title, inside a sentence]. Every hand is ONE kind, so the rows add up to
 *  the range. Made hands of two pair and up and the draws carry Browse's own
 *  names (classify.js); the pairs under them are split finer than Browse's. */
export const HAND_GROUPS = [
  ['sf', 'Straight flush', 'straight flushes'],
  ['quads', 'Quads', 'quads'],
  ['boat', 'Full house', 'full houses'],
  ['flush', 'Flush', 'flushes'],
  ['straight', 'Straight', 'straights'],
  ['set', 'Set', 'sets'],
  ['trips', 'Trips', 'trips'],
  ['two_pair', 'Two pair', 'two pair'],
  ['overpair', 'Overpairs', 'overpairs'],
  ['top', 'Top pair', 'top pair'],
  ['mid', 'Pairs under top pair', 'pocket pairs under top pair'],
  ['second', 'Second pair', 'second pair'],
  ['lowpp', 'Low pairs', 'low pocket pairs'],
  ['low', 'Third pair or lower', 'third pair or lower'],
  ['combo', 'Combo draw', 'combo draws'],
  ['nut_fd', 'Flush draw nuts', 'nut flush draws'],
  ['fd', 'Flush draw', 'flush draws'],
  ['oesd', 'OESD', 'open-ended straight draws'],
  ['gutshot', 'Gutshot', 'gutshots'],
  ['ace', 'Ace high', 'ace high'],
  ['king', 'King high', 'king high'],
  ['air', 'Nothing', 'hands with nothing'],
];
const STRONG = new Set(['sf', 'quads', 'boat', 'flush', 'straight', 'set', 'trips', 'two_pair']);
const DRAWS = new Set(['combo', 'nut_fd', 'fd', 'oesd', 'gutshot']);

/** The group of a hand on `board` (card numbers). A pocket pair under the
 *  top card is 'mid' above the board's second rank and 'lowpp' below it:
 *  on A72 that is KK to 88 against 66 to 33, which play nothing alike. */
export function handGroup(board, c1, c2) {
  const k = classify(board, c1, c2, null);
  if (STRONG.has(k.made)) return k.made;
  if (k.made === 'overpair') return 'overpair';
  if (k.made === 'top_pair') return 'top';
  if (k.made === 'underpair') {
    const ranks = [...new Set(board.map(rank))].sort((a, b) => b - a);
    return ranks.length > 1 && rank(c1) > ranks[1] ? 'mid' : 'lowpp';
  }
  if (k.made === 'second_pair') return 'second';
  if (k.made === 'third_pair' || k.made === 'weak_pair') return 'low';
  if (DRAWS.has(k.draw)) return k.draw;       // a draw with no pair; a pair with a draw counts as its pair
  return k.made === 'ace_high' ? 'ace' : k.made === 'king_high' ? 'king' : 'air';
}

/** The groups a range holds, each with its share of the range and its name:
 *  the two pocket-pair groups are named by their pairs ("KK to 88", "Low
 *  pairs (66 to 33)"). `hands`: [[c1, c2, weight, card?]]; `groupOf(c1, c2,
 *  card)`. Groups under `min` of the range are left out. */
export function groupsHeld(hands, groupOf, min = 0.005) {
  const acc = new Map();
  let total = 0;
  for (const [c1, c2, w, card] of hands) {
    if (!(w > 0)) continue;
    const g = groupOf(c1, c2, card);
    const a = acc.get(g) || acc.set(g, { w: 0, hi: -1, lo: 99 }).get(g);
    a.w += w; total += w;
    if (rank(c1) === rank(c2)) { a.hi = Math.max(a.hi, rank(c1)); a.lo = Math.min(a.lo, rank(c1)); }
  }
  const pairs = a => a.hi < 0 ? '' : a.hi === a.lo ? RANKS[a.hi] + RANKS[a.hi]
    : `${RANKS[a.hi]}${RANKS[a.hi]} to ${RANKS[a.lo]}${RANKS[a.lo]}`;
  return HAND_GROUPS.filter(([key]) => acc.has(key) && acc.get(key).w / total >= min).map(([key, label, words]) => {
    const a = acc.get(key), pp = pairs(a);
    if (key === 'mid' && pp) return { key, label: pp, words: pp, share: a.w / total };
    if (key === 'lowpp' && pp) return { key, label: `Low pairs (${pp})`, words: `low pairs (${pp})`, share: a.w / total };
    return { key, label, words, share: a.w / total };
  });
}

// ------------------------------------------------------------- levels ----

const sig = (x, n = 5) => +(+x).toPrecision(n);
const dec = (x, n) => x == null || Number.isNaN(+x) ? 0 : +(+x).toFixed(n);

/** One /api/node reply as a level's card entry (see the top of the file). */
export function packNode(view) {
  const p = view.players.map((pl, k) => {
    let w = 0, ev = 0, eq = 0;
    if (view.live && !view.live[k]) return { w, ev, eq, out: true };   // folded on the way here
    for (const h of pl.hands) {
      const x = h.reach * (h.valid != null ? h.valid : 1);
      if (!(x > 0)) continue;
      w += x; ev += x * (h.ev || 0); eq += x * (h.eq || 0);
    }
    return { w: sig(w), ev: w ? dec(ev / w, 4) : 0, eq: w ? dec(eq / w, 4) : 0 };
  });
  const h = [];
  for (const x of view.players[view.player]?.hands || []) {
    if (!x.strategy || !(x.reach > 1e-4)) continue;
    const w = x.reach * (x.valid != null ? x.valid : 1);
    if (!(w > 0)) continue;
    h.push([x.c1, x.c2, sig(w), sig(x.reach, 4), dec(x.ev, 3), dec(x.eq, 4), ...x.strategy.map(s => dec(s, 4))]);
  }
  return { p, h };
}

/** The quiet action of a decision and the word for not taking it: a check
 *  ("bets" = everything else) or, facing a bet, a fold ("continues"). */
export function leadOf(actions) {
  const kinds = (actions || []).map(a => a.kind);
  const check = kinds.indexOf('check'), fold = kinds.indexOf('fold');
  if (check >= 0) return { quiet: check, verb: 'bets', verbs: 'bet', quietVerb: 'checks', noun: 'bet' };
  if (fold >= 0) return { quiet: fold, verb: 'continues', verbs: 'continue', quietVerb: 'folds', noun: 'continue' };
  return { quiet: -1, verb: 'bets', verbs: 'bet', quietVerb: 'checks', noun: 'bet' };
}
/** How often the range does more than the quiet action. */
export const leadShare = (f, lead) => lead.quiet < 0 ? 1 : 1 - (f[lead.quiet] || 0);

/** The acting range over `cards` (all hands, or those `pick(c1, c2, card)`
 *  keeps): { w, f: frequency per action, ev, eq }. */
export function pool(level, cards, pick = null) {
  const na = level.actions.length, f = new Array(na).fill(0);
  let w = 0, ev = 0, eq = 0;
  for (const card of cards) {
    for (const h of level.cards[card]?.h || []) {
      if (pick && !pick(h[H.C1], h[H.C2], card)) continue;
      const x = h[H.W];
      w += x; ev += x * h[H.EV]; eq += x * h[H.EQ];
      for (let a = 0; a < na; a++) f[a] += x * (h[H.S + a] || 0);
    }
  }
  return { w, f: w ? f.map(x => x / w) : f, ev: w ? ev / w : 0, eq: w ? eq / w : 0 };
}

/** The players at the decision over `cards`: [{w, ev, eq}, ...], `out` for
 *  one who has folded. */
export function poolPlayers(level, cards) {
  const some = Object.values(level.cards)[0]?.p || [0, 1];
  return some.map((x, p) => {
    if (x?.out) return { w: 0, ev: 0, eq: 0, out: true };
    let w = 0, ev = 0, eq = 0;
    for (const card of cards) {
      const x = level.cards[card]?.p?.[p];
      if (!x || !(x.w > 0)) continue;
      w += x.w; ev += x.w * x.ev; eq += x.w * x.eq;
    }
    return { w, ev: w ? ev / w : 0, eq: w ? eq / w : 0 };
  });
}

/** Equity realization: EV over (pot x equity). */
export const eqr = (ev, eq, pot) => eq > 1e-9 && pot > 0 ? ev / (eq * pot) : null;

/** EV over folding can be negative. Scale from the lowest value or zero to
 *  the highest or zero, keeping the signed numbers on the labels. */
export function evScale(values) {
  const lo = Math.min(0, ...values), hi = Math.max(0, ...values);
  return x => hi > lo ? (x - lo) / (hi - lo) : 0;
}

/** With three players: who can still put money in at a node, that is who has
 *  neither folded nor gone all-in. */
export function ableOf(view, spot) {
  const share = (spot?.starting_pot || 0) / view.players.length;
  // (the server keeps the money in as short numbers: nearer to all of it is not told)
  return view.players.map((_, p) => !!view.live?.[p] && view.put[p] < (share + spot.stacks[p]) * (1 - 1e-6));
}

/** With three players a bet can get to the next card in up to three ways:
 *  one of the others calls, or both do. [{key, steps: [{p, kind}]}], `steps`
 *  in the order they act. `able`: a level's (`ableOf`). */
export function callLines(able, bettor) {
  const others = able.map((_, k) => (bettor + 1 + k) % able.length).filter(p => p !== bettor && able[p]);
  const ways = others.length === 2 ? [[1, 0], [0, 1], [1, 1]] : others.length === 1 ? [[1]] : [];
  return ways.map(way => ({
    key: others.filter((_, i) => way[i]).join('+'),
    steps: others.map((p, i) => ({ p, kind: way[i] ? 'call' : 'fold' })),
  }));
}
/** "CO calls, BTN folds", "CO and BTN call". */
export function callWords(line, name) {
  if (line.steps.length > 1 && line.steps.every(s => s.kind === 'call')) return `${line.steps.map(s => name(s.p)).join(' and ')} call`;
  return line.steps.map(s => `${name(s.p)} ${s.kind}s`).join(', ');
}

/** Row and column of a hand on the 13 x 13 grid (pairs on the diagonal,
 *  suited above it). */
export function cellOf(c1, c2) {
  const hi = Math.max(rank(c1), rank(c2)), lo = Math.min(rank(c1), rank(c2));
  if (hi === lo) return [12 - hi, 12 - hi];
  return suit(c1) === suit(c2) ? [12 - hi, 12 - lo] : [12 - lo, 12 - hi];
}
export const cellName = (i, j) => {
  const a = RANKS[12 - i], b = RANKS[12 - j];
  return i === j ? a + a : i < j ? a + b + 's' : b + a + 'o';
};

/** The grid name of a combo: "AKs", "55", "A5o". */
export const handName = (c1, c2) => cellName(...cellOf(c1, c2));
/** A typed hand as the grid names it covers, or null when it is not a hand:
 *  "55" → ["55"], "a5s" → ["A5s"], "ka" or "AK" → ["AKs", "AKo"]. */
export function parseHand(text) {
  const m = /^\s*([2-9TJQKA])\s*([2-9TJQKA])\s*([so])?\s*$/i.exec(text || '');
  if (!m) return null;
  let a = m[1].toUpperCase(), b = m[2].toUpperCase();
  const sfx = (m[3] || '').toLowerCase();
  if (a === b) return sfx ? null : [a + a];
  if (RANKS.indexOf(a) < RANKS.indexOf(b)) [a, b] = [b, a];
  return sfx ? [a + b + sfx] : [a + b + 's', a + b + 'o'];
}
/** How `parseHand`'s names are written back: "55", "A5s", "AK". */
export const handText = names => names.length === 2 ? names[0].slice(0, 2) : names[0];

/** How many combos of a cell are left once `dead` cards (numbers) are out. */
function liveCombos(i, j, dead) {
  const hi = 12 - Math.min(i, j), lo = 12 - Math.max(i, j);
  let n = 0;
  for (let s1 = 0; s1 < 4; s1++) for (let s2 = 0; s2 < 4; s2++) {
    if (i === j ? s1 >= s2 : (i < j) !== (s1 === s2)) continue;
    if (!dead.has(hi * 4 + s1) && !dead.has(lo * 4 + s2)) n++;
  }
  return n;
}

/**
 * The 13 x 13 grid of the acting range over `cards`. Each cell:
 * { w, f, ev, fill, all } - `fill` is how much of the hand is still in the
 * range (0..1, the bar's height, as in Browse); with a `pick` the numbers are
 * of the picked combos only and `all` says the hand is in the range at all.
 * `board`: the cards before the new one (numbers).
 */
export function gridOf(level, cards, board, pick = null) {
  const na = level.actions.length;
  const g = Array.from({ length: 13 }, () => Array.from({ length: 13 }, () =>
    ({ w: 0, f: new Array(na).fill(0), ev: 0, reach: 0, live: 0, all: 0 })));
  for (const card of cards) {
    const dead = new Set([...board, asCard(card)]);
    for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) g[i][j].live += liveCombos(i, j, dead);
    for (const h of level.cards[card]?.h || []) {
      const [i, j] = cellOf(h[H.C1], h[H.C2]), o = g[i][j];
      o.all += h[H.REACH];
      if (pick && !pick(h[H.C1], h[H.C2], card)) continue;
      const x = h[H.W];
      o.w += x; o.ev += x * h[H.EV]; o.reach += h[H.REACH];
      for (let a = 0; a < na; a++) o.f[a] += x * (h[H.S + a] || 0);
    }
  }
  for (const row of g) for (const o of row) {
    if (o.w) { o.f = o.f.map(x => x / o.w); o.ev /= o.w; }
    o.fill = o.live ? Math.min(1, o.reach / o.live) : 0;
    o.all = o.live ? Math.min(1, o.all / o.live) : 0;
  }
  return g;
}

// ------------------------------------------------------------- sizes ----

/** Colours of a decision's actions for these pages: Browse's green and blue,
 *  and the bets as one ramp of reds, light for the smallest to dark for the
 *  biggest, so two sizes side by side can be told apart at a glance. */
const RAMPS = { 1: ['#c24345'], 2: ['#e8545a', '#96303a'], 3: ['#ee6a66', '#c0404a', '#7c2832'], 4: ['#f07a70', '#d64f52', '#a5363f', '#6f232c'] };
export function actionColors(actions) {
  const bets = actions.map((a, k) => k).filter(k => actions[k].kind === 'bet' || actions[k].kind === 'raise')
    .sort((x, y) => actions[x].amount - actions[y].amount);
  const ramp = RAMPS[Math.min(4, bets.length)] || [];
  return actions.map((a, k) => {
    if (a.kind === 'fold') return '#4a78c8';
    if (a.kind === 'check' || a.kind === 'call') return '#5ca75f';
    const at = bets.indexOf(k);
    return ramp[Math.min(ramp.length - 1, Math.round(at * (ramp.length - 1) / Math.max(1, bets.length - 1)))] || '#c24345';
  });
}

/** An all-in bet is named by its chips alone ("All-in 94.86"): add its size as
 *  a share of the pot, as the other bets have it ("All-in 94.86 (879%)").
 *  Changes the labels in place, once. */
export function nameAllIn(actions, pot) {
  if (!(pot > 0)) return actions;
  for (const a of actions || []) {
    if (a.kind === 'bet' && a.amount > 0 && /all-?in/i.test(a.label) && !a.label.includes('%')) a.label += ` (${Math.round(100 * a.amount / pot)}%)`;
  }
  return actions;
}

/** Rows in the order of a sort {col, dir}: 'nat' keeps the given order, 'lead'
 *  sorts by `leadOf(row)`, a number sorts by that action's share (`fOf(row)`). */
export function sortRows(rows, sort, fOf, leadOf) {
  if (!sort || sort.col === 'nat') return sort?.dir < 0 ? rows.slice().reverse() : rows;
  const val = sort.col === 'lead' ? leadOf : r => fOf(r)[+sort.col] || 0;
  return rows.map((r, i) => [r, i]).sort((x, y) => sort.dir * (val(x[0]) - val(y[0])) || x[1] - y[1]).map(x => x[0]);
}

/** "125%" out of "Bet 13.49 (125%)"; "All-in" for a shove; else the label. */
export function sizeLabel(action, pot) {
  if (!action) return '';
  if (/all-?in/i.test(action.label)) return 'All-in';
  const m = /\((\d+(?:\.\d+)?)%\)/.exec(action.label);
  if (m) return m[1] + '%';
  if ((action.kind === 'bet') && pot > 0) return Math.round(100 * action.amount / pot) + '%';
  return action.label;
}

/** Which size the range picks when it bets: { bet, sizes: [{a, label, pct,
 *  share}], mean (percent of the pot), word }. `share` is of the bets. */
export function sizeSplit(f, actions, pot) {
  const idx = actions.map((a, k) => k).filter(k => actions[k].kind === 'bet' || actions[k].kind === 'raise');
  const bet = idx.reduce((s, k) => s + (f[k] || 0), 0);
  const sizes = idx.map(k => ({ a: k, label: sizeLabel(actions[k], pot), pct: pot > 0 ? 100 * actions[k].amount / pot : 0,
    share: bet > 1e-9 ? (f[k] || 0) / bet : 0 }));
  const mean = sizes.reduce((s, x) => s + x.share * x.pct, 0);
  const top = sizes.slice().sort((a, b) => b.share - a.share)[0];
  const second = sizes.slice().sort((a, b) => b.share - a.share)[1];
  const word = bet < 0.1 || !top ? 'hardly bets'
    : top.share > 0.85 ? top.label
    : top.share > 0.6 ? `mostly ${top.label}`
    : second && top.share + second.share > 0.9 ? `${top.label} and ${second.label}` : 'a mix of sizes';
  return { bet, sizes, mean, word };
}

// ------------------------------------------------------------ in short ----

const pc = x => Math.round(100 * x) + '%';
const listOf = xs => xs.length <= 1 ? xs.join('') : xs.slice(0, -1).join(', ') + ' and ' + xs[xs.length - 1];

/** A hand group needs this share of the range, and a kind of card this many
 *  cards, to be named; two numbers this far apart to be worth a line. */
export const SHORT_MIN_SHARE = 0.02;
export const SHORT_MIN_SPREAD = 0.08;

/**
 * The main points of a level in words. Lines are lists of pieces: ['t',
 * text] or ['b', stressed text]; `view` names the tab that shows it.
 * `groupOf(c1, c2)` and `held` (groupsHeld's rows) are the hand kinds as held
 * before the card; with `groupNow(c1, c2, card)` a hand counts only on the
 * cards that did not change its kind.
 */
export function streetShort({ level, board, cards, who, street, groupOf, groupNow = null, held }) {
  const lead = leadOf(level.actions);
  if (!cards.length || lead.quiet < 0) return [];
  const all = pool(level, cards);
  if (!(all.w > 0)) return [];
  const lines = [];
  const first = [['t', `${who} ${lead.verb} `], ['b', pc(leadShare(all.f, lead))], ['t', ` of the time over all ${cards.length} ${street} cards`]];
  const split = sizeSplit(all.f, level.actions, level.pot);
  if (lead.verb === 'bets' && split.sizes.length > 1 && split.bet >= 0.05) {
    const top = split.sizes.slice().sort((a, b) => b.share - a.share)[0];
    first.push(['t', top.share >= 0.6 ? `, mostly the ${top.label} size` : `, with ${split.word}`]);
  }
  first.push(['t', '.']);
  lines.push({ key: 'all', parts: first });

  // by rank: where it happens most and least
  const ranks = cardGroups(board, cards, 'rank').map(g => ({ ...g, x: leadShare(pool(level, g.cards).f, lead) }));
  if (ranks.length >= 3) {
    const sorted = ranks.slice().sort((a, b) => b.x - a.x);
    const low = sorted[sorted.length - 1];
    if (sorted[0].x - low.x >= SHORT_MIN_SPREAD) {
      const cut = Math.max(sorted[0].x - 0.06, (sorted[0].x + low.x) / 2);
      const tops = sorted.filter(r => r.x >= cut).slice(0, 4);
      const parts = [['t', `${who} ${lead.verb} most on `]];
      tops.forEach((r, i) => {
        if (i) parts.push(['t', i === tops.length - 1 ? ' and ' : ', ']);
        parts.push(['t', i ? '' : aRank(r.label).replace(/ .*/, ' ')], ['b', r.label], ['t', ` (${pc(r.x)})`]);
      });
      const pairs = cardKind(board, low.cards[0]) === 'pair';
      parts.push(['t', ', and least '], ['t', pairs ? 'when the ' : 'on ' + aRank(low.label).replace(/ .*/, ' ')], ['b', pairs ? `${low.label} pairs` : low.label], ['t', ` (${pc(low.x)}).`]);
      lines.push({ key: 'ranks', parts, view: 'chart' });
    }
  }

  // the kinds of hand whose play turns most on the kind of card
  const kinds = cardGroups(board, cards, 'kind').filter(g => g.cards.length >= 2);
  if (kinds.length >= 2 && groupOf) {
    const found = [];
    for (const hg of held || []) {
      if (hg.share < SHORT_MIN_SHARE) continue;
      const xs = kinds.map(g => {
        // only where the card left the hand what it was: 55 on a 5 is a set now
        const a = pool(level, g.cards, (c1, c2, card) => groupOf(c1, c2) === hg.key && (!groupNow || groupNow(c1, c2, card) === hg.key));
        return { g, w: a.w, x: leadShare(a.f, lead) };
      }).filter(k => k.w > 0);
      if (xs.length < 2) continue;
      const hi = xs.reduce((a, b) => b.x > a.x ? b : a), lo = xs.reduce((a, b) => b.x < a.x ? b : a);
      if (hi.x - lo.x >= SHORT_MIN_SPREAD * 2) found.push({ hg, hi, lo, spread: hi.x - lo.x });
    }
    found.sort((a, b) => b.spread * Math.sqrt(b.hg.share) - a.spread * Math.sqrt(a.hg.share));
    for (const { hg, hi, lo } of found.slice(0, 2)) {
      lines.push({ key: 'hands:' + hg.key, view: 'grids', hand: hg.key, parts: [
        ['t', 'With '], ['b', hg.words], ['t', `, ${who} ${lead.verb} `], ['b', pc(hi.x)], ['t', ` on ${hi.g.words} and `],
        ['b', pc(lo.x)], ['t', ` on ${lo.g.words}.`]] });
    }
  }
  return lines;
}
export const shortText = line => line.parts.map(p => p[1]).join('');

// ----------------------------------------------------------------- why ----

/** A /api/why reply for one card, kept small: { parts: [names], h: [[c1, c2,
 *  freq, gain, ...parts]] } (hands nothing can be said about are left out). */
export function packWhy(reply) {
  const h = [];
  for (const x of reply?.hands || []) {
    if (!x.parts || !(x.reach > 0)) continue;
    h.push([x.c1, x.c2, dec(x.freq, 4), dec(x.gain, 4), ...x.parts.map(v => dec(v, 4))]);
  }
  return { parts: reply?.parts || [], h };
}

/** WHY can explain `target` against `base` on a card only where the range
 *  takes both at least PLAYED of the time (below that the server would have
 *  to solve the line on a private copy first: minutes a card). */
export function whyAsk(level, card, base, target) {
  const f = pool(level, [card]).f;
  return (f[base] || 0) >= PLAYED && (f[target] || 0) >= PLAYED;
}

const weightsOf = (level, card) => {
  const m = new Map();
  for (const h of level.cards[card]?.h || []) m.set(h[H.C1] * 64 + h[H.C2], h[H.W]);
  return m;
};

/** The WHY of the picked hands over `cards`: { w, bet, gain, P: {part: bb a
 *  hand}, cards: how many cards had an answer }. `why`: { card: packWhy }. */
export function poolWhy(why, level, cards, pick = null) {
  let w = 0, bet = 0, gain = 0, n = 0;
  const P = {};
  for (const card of cards) {
    const v = why[card];
    if (!v || !v.h) continue;
    n++;
    const ws = weightsOf(level, card);
    for (const h of v.h) {
      if (pick && !pick(h[0], h[1], card)) continue;
      const x = ws.get(h[0] * 64 + h[1]) || 0;
      if (!(x > 0)) continue;
      w += x; bet += x * h[2]; gain += x * h[3];
      v.parts.forEach((name, k) => { P[name] = (P[name] || 0) + x * h[4 + k]; });
    }
  }
  for (const k in P) P[k] /= w || 1;
  return { w, bet: w ? bet / w : 0, gain: w ? gain / w : 0, P, cards: n };
}

/** The grid coloured by the kind of bet: per cell { w, bet (how often the
 *  hand makes the bet), sh: { a share of that per one of GAINS } },
 *  and the same for the whole range in `tot`. */
export function whyGrid(why, level, cards, pick = null) {
  const blank = () => ({ w: 0, bet: 0, sh: Object.fromEntries(GAINS.map(n => [n, 0])) });
  const g = Array.from({ length: 13 }, () => Array.from({ length: 13 }, blank));
  const tot = blank();
  for (const card of cards) {
    const v = why[card];
    if (!v || !v.h) continue;
    const ws = weightsOf(level, card);
    const at = Object.fromEntries(v.parts.map((n, k) => [n, 4 + k]));
    for (const h of v.h) {
      if (pick && !pick(h[0], h[1], card)) continue;
      const x = ws.get(h[0] * 64 + h[1]) || 0;
      if (!(x > 0)) continue;
      const [i, j] = cellOf(h[0], h[1]);
      const pos = GAINS.reduce((s, n) => s + Math.max(0, h[at[n]] || 0), 0);
      for (const o of [g[i][j], tot]) {
        o.w += x; o.bet += x * h[2];
        if (pos > 1e-9) for (const n of GAINS) o.sh[n] += x * h[2] * Math.max(0, h[at[n]] || 0) / pos;
      }
    }
  }
  const done = o => {
    const sum = GAINS.reduce((s, n) => s + o.sh[n], 0);
    if (o.w) o.bet /= o.w;
    for (const n of GAINS) o.sh[n] = sum > 0 ? o.sh[n] / sum : 0;
  };
  for (const row of g) for (const o of row) done(o);
  done(tot);
  return { g, tot };
}

/** What a reason reads as when it helps the bet more here (first) or less
 *  (second). {opp} is the other player's name. Costs are negative numbers,
 *  so "more" of a part always means better for the bet. */
const MOVED = {
  value: ['More worse hands call', 'Fewer worse hands call'],
  bluff: ['More better hands fold', 'Fewer better hands fold'],
  denial: ['More equity denied', 'Less equity denied'],
  draw: ['Gains more when a better hand calls', 'Gains less when a better hand calls'],
  later: ['Better hands that call fold later more', 'Better hands that call fold later less'],
  block: ['Loses less when a better hand calls', 'Loses more when a better hand calls'],
  lost: ['Loses less action', 'Loses more action'],
  pays: ['Pays off better hands less', 'Pays off better hands more'],
  bloat: ['Loses less in a bigger pot', 'Loses more in a bigger pot'],
  raised: ['{opp} raises less', '{opp} raises more'],
};
export const MOVED_MIN = 0.02;

/** "Why here and not there": the reasons of the bet on A minus on B (two
 *  poolWhy results), biggest first: { rows: [{part, d, label}], total }. */
export function whatMoved(A, B, opp = 'the other player') {
  const rows = Object.keys(MOVED).map(part => ({ part, d: (A.P[part] || 0) - (B.P[part] || 0) }))
    .filter(r => Math.abs(r.d) >= MOVED_MIN)
    .map(r => {
      const raw = MOVED[r.part][r.d >= 0 ? 0 : 1];
      // `words`: the same inside a sentence (a seat name keeps its capitals)
      return { ...r, label: raw.replace('{opp}', opp), words: raw.startsWith('{opp}') ? raw.replace('{opp}', opp) : raw[0].toLowerCase() + raw.slice(1) };
    })
    .sort((a, b) => Math.abs(b.d) - Math.abs(a.d));
  return { rows, total: A.gain - B.gain };
}

/** One sentence for the rows of whatMoved. */
export function movedText(moved, { hand, a, b, bet = 'bet' }) {
  const up = moved.rows.filter(r => r.d > 0).slice(0, 2).map(r => r.words);
  const down = moved.rows.filter(r => r.d < 0).slice(0, 2).map(r => r.words);
  if (Math.abs(moved.total) < MOVED_MIN && !moved.rows.length) return `The ${bet} earns about the same with ${hand} on ${a} as on ${b}.`;
  const better = moved.total >= 0;
  const main = better ? up : down, other = better ? down.slice(0, 1) : up.slice(0, 1);
  if (!main.length) return `On ${a} the ${bet} with ${hand} does ${better ? 'better' : 'worse'} than on ${b}.`;
  return `On ${a} the ${bet} with ${hand} does ${better ? 'better' : 'worse'} than on ${b} mainly because ${listOf(main)}` +
    (other.length ? `, even though ${other[0]}.` : '.');
}

// --------------------------------------------------------- other sizes ----

/** Whose first bet of the street the decision is, for a size sweep: 0 (the
 *  first to act, nothing done yet) or 1 (after one check); else null. */
export function sweepPlayer(level, line, firstActions) {
  const kinds = level.actions.map(a => a.kind);
  if (!kinds.includes('check') || !kinds.includes('bet')) return null;
  if (level.actor === 0 && line.length === 0) return 0;
  if (level.actor === 1 && line.length === 1 && firstActions?.[line[0]]?.kind === 'check') return 1;
  return null;
}

/**
 * The street as a spot of its own, to try other bet sizes on one card: the
 * solve's spot with the new board, the pot and stack at the card, and each
 * player's range as it arrives there (`view`: /api/node at the street's
 * first decision on that card, whose `reach` is exactly that).
 */
export function streetSpot(spot, view) {
  const ranges = view.players.slice(0, 2).map(pl => {
    const weights = new Array(1326).fill(0);
    let max = 0;
    for (const h of pl.hands) max = Math.max(max, h.reach || 0);
    if (max > 0) for (const h of pl.hands) if (h.reach > 0) weights[comboIndex(h.c1, h.c2)] = h.reach / max;
    return weightsToText(weights);
  });
  const here = (view.history || []).filter(s => s.kind === 'action').pop();
  const paid = Math.max(...(view.put || [0, 0])) - (spot.starting_pot || 0) / 2;
  const stack = here && here.stack > 0 ? here.stack : (spot.effective_stack || 0) - paid;
  const eff = +(+stack).toFixed(4);
  const out = { ...spot, board: view.board.join(''), range_oop: ranges[0], range_ip: ranges[1],
    starting_pot: +(+view.pot).toFixed(4), effective_stack: eff };
  if (Array.isArray(spot.icm?.behind)) {
    const spent = Math.max(0, (spot.effective_stack || 0) - eff);
    out.icm = { ...spot.icm, behind: spot.icm.behind.map(b => Math.max(eff, +(b - spent).toFixed(4))) };
  }
  return out;
}

// --------------------------------------------------------------- names ----

export const STREET_NAMES = ['flop', 'turn', 'river'];

/** What the user settled in a solve instead of leaving it to be solved: the
 *  locked decisions, the players who play a player model, and how far that read
 *  is trusted. Null when there is nothing. `list`: the server's locks,
 *  `history`: its list of lock edits, which names the models. `seats`: with
 *  three players, what that list calls them (`historySeats`). */
export function settledOf(list, trust = null, history = null, seats = SIDES) {
  const locks = (list?.locks || []).map(l => ({ player: l.player, path: l.path, line: l.line || [], actions: l.actions || [], freqs: l.freqs }));
  const models = (list?.profile || []).flatMap((n, p) => (n > 0 ? [{ player: p, name: modelName(history, seats[p]) }] : []));
  // the dial is about the model only, and full trust is what an unset one means
  return locks.length || models.length ? { locks, models, trust: models.length && trust != null && trust < 1 ? trust : null } : null;
}

/** What the server's list of lock edits calls the players of a spot: OOP and
 *  IP, and with three players their seats, or P1 to P3 where a spot names none
 *  (`seat_name` in `multiway/profile.rs`). */
export function historySeats(spot) {
  if (!Array.isArray(spot?.ranges)) return SIDES;
  return spot.ranges.map((_, p) => cleanName(spot.seats?.[p]) || `P${p + 1}`);
}

/** The model a player was given last ("Profile locks · IP = Whale", newest
 *  first), null when the edits do not reach back that far. */
function modelName(history, seat) {
  if (!seat) return null;
  const start = `Profile locks · ${seat}`;
  const last = (history?.undo || []).find(l => l === start || l.startsWith(`${start} = `));
  return last?.slice(start.length + 3) || null;
}

const UNSOLVED = 'It was not solved again after that, so all other play is still from before.';

/** The tags of a report read from such a solve: [{ word, tip }]. `pos(p)`: a
 *  player's name. `settled.unsolved`: made before the solve that answers it.
 *  `removed`: nothing is settled any more, but the last solve may be from
 *  before that. */
export function settledTags(settled, pos, removed = false) {
  if (!settled && removed) return [{ word: 'locks removed', tip: 'You took off a lock or player model and did not solve again after that, so this can still be the answer to it, not GTO. To be sure, press RE-SOLVE and make the report again.' }];
  const tags = [];
  if (settled?.models.length) {
    const who = settled.models.map(m => `${pos(m.player)} plays ${m.name ? `the player model ${m.name}` : 'a player model'}`);
    tags.push({ word: 'player model', tip: `${who.join(' and ')} in this solve${settled.trust != null ? `, trusted ${Math.round(100 * settled.trust)}%` : ''}${settled.unsolved ? `. ${UNSOLVED}` : ', so the report shows play against that, not GTO.'}` });
  }
  if (settled?.locks.length) {
    const mix = l => l.actions.map((a, i) => `${a} ${Math.round(100 * l.freqs[i])}%`).join(', ');
    const at = settled.locks.map(l => `${pos(l.player)} ${l.line.length ? `after ${l.line.join(', ')}` : 'first to act'}${l.actions.length ? ` (${mix(l)})` : ''}`), more = at.length - 3;
    tags.push({ word: 'locked play', tip: `You locked play in this solve: ${at.slice(0, 3).join('; ')}${more > 0 ? `; and ${more} more` : ''}. ${settled.unsolved ? UNSOLVED : 'So the report shows the answer to that, not GTO.'}` });
  }
  return tags;
}

/** The part of a report's key that says what was settled. `plays`: how each
 *  hand plays at each locked decision (`playAt`). How often the range takes an
 *  action there (`freqs`) will not do: it follows how often each hand gets
 *  there, which moves while the solve runs on. `rates`: the labels of the
 *  model's own locks, for two models of one name. */
export const settledKey = (settled, plays = [], rates = []) => settled
  && [settled.locks.map((l, i) => [l.player, l.path, plays[i] ?? l.freqs]), settled.models, settled.trust, rates];

/** How each hand plays at the decision of `view`, in one short text. */
export const playAt = view => numberOf(JSON.stringify(view.players[view.player].hands.map(h => [h.combo, h.strategy])));

// a spot without the players' names, which are labels only
const spotOnly = spot => { if (!spot) return null; const { positions, seats, ...rest } = spot; void positions; void seats; return rest; };
// a short number for a text (FNV-1a)
const numberOf = text => {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36);
};

/** The key a report is kept under. It holds the line, the spot and what the
 *  user settled in the solve (`settledKey`): building the same again replaces
 *  the old report, and the same cards in another spot, or with play locked, are
 *  a new one. So is one made after the last lock went and before a new solve
 *  (`locksRemoved`): it must not take the place of the GTO report. */
export function reportName(board, path, street, spot = null, settled = null, locksRemoved = false) {
  const steps = path.map(s => s.type === 'card' ? 'c' + s.card : 'a' + s.index).join(',');
  const key = locksRemoved ? 'locks removed' : settled;
  return `${street} cards ${board.join('')} ${steps}`.trim() + (spot ? ` #${numberOf(JSON.stringify([spotOnly(spot), key]))}` : '');
}

// a spot as one text, whatever order its fields come in: a report the server kept has them sorted
const spotText = spot => JSON.stringify(spotOnly(spot), (_, x) => (x && typeof x === 'object' && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort()) : x));

/** The name a report of `spot` is kept under: `name`, where the one before of
 *  the same spot is replaced, or the next after it, "(2)", when a report of
 *  another spot has that. `read(name)`: a kept report. */
export async function freeName(name, spot, read) {
  for (let n = 1; ; n++) {
    const at = n > 1 ? `${name} (${n})` : name, old = await read(at).catch(() => null);
    if (!old || (old.spot && spotText(old.spot) === spotText(spot))) return at;
  }
}

/** The solve that is open is of the report's spot: a line of the one is a line
 *  of the other, however long each was solved. */
export const sameSpot = (report, status) => !!status?.spot_request && spotText(status.spot_request) === spotText(report.spot);

/** Two spots are the same solve for reading more of it later. `settled`: of
 *  the solve that is open now (an older report does not say). */
export function sameSolve(report, status, settled = null) {
  return sameSpot(report, status) && (status.iteration ?? 0) === (report.iteration ?? 0)
    && (report.settled === undefined || sameSettled(report.settled, settled));
}

// A saved solve comes back without the names of its models: only two known names can differ.
function sameSettled(a, b) {
  const known = (a?.models || []).every((m, i) => m.name && b?.models[i]?.name);
  const text = s => JSON.stringify(s && [s.locks.map(l => [l.player, l.path, l.freqs]), s.models.map(m => [m.player, known ? m.name : null]), s.trust]);
  return text(a) === text(b);
}
