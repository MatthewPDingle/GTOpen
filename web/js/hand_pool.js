// My Hands: the opponents. What everybody else at the table did in the user's
// hands, counted the way a HUD counts it, beside the user's own numbers, and
// the player model those numbers make for the Preflop Lab.
//
// Pure, no page (`node tools/test_hand_pool.mjs`). A session keeps nobody's
// name, so this is all opponents together, never one of them. No solve is
// needed: a hand counts as soon as it is read.

import { ALL_IN_COUNTS, RAISE_COUNTS, SIZE_SENSE, THREE_LEFT, USUAL_BET, usualFoldToPot } from './postflop_context.js';

const RAISE = new Set(['raise', 'bet']);
const STREETS = ['flop', 'turn', 'river'];

/** A raise to more than this many bb counts as a big one before the flop. */
export const BIG_RAISE = 3.5;
/** A 4-bet counts with this many bb in play and less than a quarter of them in it: the
 *  rule of `tools/coinpoker/analyze.py`, since the models answer a bigger one by themselves. */
const DEEP = 80;
/** The sizes after the flop, by the share of the pot: up to `to`. */
export const SIZES = [
  { key: 'small', to: 0.4, name: 'A bet of up to 40% of the pot' },
  { key: 'half', to: 0.8, name: 'A bet of 40 to 80% of the pot' },
  { key: 'big', to: Infinity, name: 'A bet of more than 80% of the pot' },
];

const PRE = 'BEFORE THE FLOP';
const ANY = 'AFTER THE FLOP, ANY STREET';

/**
 * The numbers, in the order of the page. `n` and `did` name the counters of
 * `countPlay`: the chances and the times it was done.
 */
export const NUMBERS = [
  { key: 'vpip', group: PRE, name: 'Put money in (VPIP)', tip: 'They call or raise before the flop. A hand where everybody folded to the big blind is no choice and is not counted.' },
  { key: 'pfr', group: PRE, name: 'Raise (PFR)', tip: 'They raise at least once before the flop.' },
  { key: 'open', group: PRE, name: 'Raise first in', tip: 'Everybody before them folded: they raise.' },
  { key: 'limp', group: PRE, name: 'Limp first in', tip: 'Everybody before them folded: they only call the big blind.' },
  { key: 'iso', group: PRE, name: 'Raise behind limpers', tip: 'One or more players limped before them: they raise. The big blind, who may check, is left out.' },
  { key: 'behind', group: PRE, name: 'Limp behind limpers', tip: 'One or more players limped before them: they limp too. The big blind, who may check, is left out.' },
  { key: 'threebet', group: PRE, name: '3-bet', tip: 'One player raised, nobody called, and they have no money in but a blind: they raise again.' },
  { key: 'foldOpen', group: PRE, name: 'Fold to a raise', tip: 'One player raised, nobody called, and they have no money in but a blind: they fold.' },
  { key: 'foldSmall', group: PRE, name: `… to ${BIG_RAISE} bb or less`, tip: 'The same, where the raise was small.', part: true },
  { key: 'foldBig', group: PRE, name: `… to more than ${BIG_RAISE} bb`, tip: 'The same, where the raise was big.', part: true },
  { key: 'squeeze', group: PRE, name: 'Raise after a raise and a call', tip: 'One player raised and at least one called: they raise again (a squeeze).' },
  { key: 'foldSqueeze', group: PRE, name: 'Fold to a raise and a call', tip: 'One player raised and at least one called: they fold.' },
  { key: 'foldLimped', group: PRE, name: 'Limp, then fold to a raise', tip: 'They limped and somebody raised: they fold.' },
  { key: 'foldThree', group: PRE, name: 'Raise, then fold to a 3-bet', tip: 'They raised and were raised: they fold.' },
  { key: 'fourbet', group: PRE, name: 'Raise, then 4-bet', tip: 'They raised and were raised: they raise again.' },
  { key: 'foldFour', group: PRE, name: '3-bet, then fold to a 4-bet', tip: `They 3-bet or squeezed and were raised again: they fold. Counted only with ${DEEP} bb or more in play and a 4-bet of less than a quarter of that. A bigger one is close to an all-in, which gets far more folds.` },
  { key: 'cbet0', group: 'FLOP', name: 'Bet after raising before the flop (c-bet)', tip: 'They made the last raise before the flop and nobody has bet on it yet: they bet.' },
  { key: 'fold0', group: 'FLOP', name: 'Fold to a bet', tip: 'They face a bet on the flop and have not bet it themselves: they fold.' },
  { key: 'cbet1', group: 'TURN', name: 'Bet as the last raiser', tip: 'They made the last bet or raise and nobody has bet the turn yet: they bet. A flop everybody checked counts too.' },
  { key: 'fold1', group: 'TURN', name: 'Fold to a bet', tip: 'They face a bet on the turn and have not bet it themselves: they fold.' },
  { key: 'cbet2', group: 'RIVER', name: 'Bet as the last raiser', tip: 'They made the last bet or raise and nobody has bet the river yet: they bet. A turn everybody checked counts too.' },
  { key: 'fold2', group: 'RIVER', name: 'Fold to a bet', tip: 'They face a bet on the river and have not bet it themselves: they fold.' },
  { key: 'foldRaise', group: ANY, name: 'Bet, then fold to a raise', tip: 'They bet or raised and were raised: they fold.' },
  { key: 'raiseBet', group: ANY, name: 'Raise a bet', tip: 'They face a bet or a raise that is not for all their chips: they raise.' },
  { key: 'lead', group: ANY, name: 'Bet into the raiser', tip: 'Another player made the last bet or raise and has not checked yet: they bet first.' },
  { key: 'stab', group: ANY, name: 'Bet once the raiser has checked', tip: 'The player who made the last bet or raise has checked, or nobody raised at all: they bet.' },
  ...SIZES.map(s => ({ key: `size_${s.key}`, group: 'FOLD AFTER THE FLOP, BY SIZE', name: s.name, tip: 'They face a first bet of this size: they fold. All streets together.' })),
];

const tally = () => ({ n: 0, did: 0 });
/** Counters with nothing in them. */
export function emptyCounts() {
  return {
    hands: 0, seats: 0, ...Object.fromEntries(NUMBERS.map(x => [x.key, tally()])),
    // after the flop: one `[street, size, folded]` per bet or raise faced, the
    // size as the player models count it (a raise of their own bet and an
    // all-in smaller, a bet with three or more players in bigger: docs/bet_sizes.md),
    // and the size of each first bet made
    faced: [], bets: [],
  };
}

const add = (t, did) => { t.n++; if (did) t.did++; };

/** Count what the seats `who(p)` did in one hand into `c`. */
export function countHand(hand, who, c) {
  const n = hand.n, bbSeat = n - 1;
  const mine = hand.seats.map((_, p) => who(p));
  c.hands++;
  c.seats += mine.filter(Boolean).length;

  // before the flop
  const put = [...hand.posts], inn = hand.seats.map(() => false), raised = hand.seats.map(() => false);
  const chose = hand.seats.map(() => false);
  let level = 0, raiser = -1, threeBettor = -1, limpers = 0, callers = 0, to = 1;
  for (const s of hand.pre) {
    const up = RAISE.has(s.a), fold = s.a === 'fold';
    if (mine[s.p]) {
      const cold = !inn[s.p];
      if (level === 0) {
        if (s.p !== bbSeat) {
          if (limpers === 0) { add(c.open, up); add(c.limp, s.a === 'call'); }
          else if (cold) { add(c.iso, up); add(c.behind, s.a === 'call'); }
        }
      } else if (level === 1 && s.p !== raiser) {
        if (!cold) add(c.foldLimped, fold);
        else if (callers) { add(c.squeeze, up); add(c.foldSqueeze, fold); }
        else {
          add(c.threebet, up);
          add(c.foldOpen, fold);
          add(to <= BIG_RAISE + 1e-9 ? c.foldSmall : c.foldBig, fold);
        }
      } else if (level === 2 && raised[s.p]) { add(c.foldThree, fold); add(c.fourbet, up); }
      else if (level === 3 && s.p === threeBettor) {
        const inPlay = Math.min(hand.seats[s.p].stack, hand.seats[raiser].stack);
        if (inPlay >= DEEP && 4 * to < inPlay) add(c.foldFour, fold);
      }
    }
    chose[s.p] = true;
    if (up) { level++; raiser = s.p; if (level === 2) threeBettor = s.p; callers = 0; raised[s.p] = true; if (s.to != null) to = s.to; }
    else if (s.a === 'call') { if (level === 0) limpers++; else callers++; }
    if (up || s.a === 'call') inn[s.p] = true;
    if (s.to != null) put[s.p] = s.to;
  }
  mine.forEach((yes, p) => { if (yes && chose[p]) { add(c.vpip, inn[p]); add(c.pfr, raised[p]); } });

  // after it
  const gone = new Set(hand.pre.filter(s => s.a === 'fold').map(s => s.p));
  const top = v => Math.max(...v);
  // the part of a street's money nobody called goes back
  const matched = v => { const cap = [...v].sort((a, b) => b - a)[1] ?? 0; return v.reduce((x, y) => x + Math.min(y, cap), 0); };
  let pot = hand.ante * n + matched(put), had = level ? raiser : -1, idle = false;
  const most = [...put].sort((a, b) => b - a)[1] ?? 0;
  const behind = hand.seats.map((s, p) => s.stack - hand.ante - Math.min(put[p], most));
  STREETS.forEach((street, k) => {
    if (hand.board.length < k + 3) return;
    const here = hand.seats.map(() => 0), checked = new Set(), own = new Set();
    // the last bet or raise: what it went up to and from, and the pot before it
    let raises = 0, last = null;
    for (const s of hand[street]) {
      const up = RAISE.has(s.a), fold = s.a === 'fold', before = pot + here.reduce((x, y) => x + y, 0);
      if (mine[s.p]) {
        if (last && last.to - here[s.p] > 1e-9) {
          // no more of it counts than the player has
          const allIn = last.to >= behind[s.p] - 1e-6, risk = Math.min(last.to, behind[s.p]) - last.from;
          const size = last.pot > 0 && risk > 0 ? risk / last.pot : 0, mineUp = own.has(s.p);
          add(mineUp ? c.foldRaise : c[`fold${k}`], fold);
          if (!allIn) add(c.raiseBet, up);
          const as = size * (mineUp ? RAISE_COUNTS : 1) * (allIn ? ALL_IN_COUNTS : 1) * (n - gone.size > 2 ? THREE_LEFT[k] : 1);
          if (size) c.faced.push([k, as, fold ? 1 : 0]);
          if (size && raises === 1) add(c[`size_${SIZES.find(z => size <= z.to + 1e-9).key}`], fold);
        } else if (s.a === 'check' || up) {
          if (had === s.p) add(c[`cbet${k}`], up);
          else if (had >= 0 && !gone.has(had) && !checked.has(had) && !idle) add(c.lead, up);
          else add(c.stab, up);
          if (up && s.to > 0 && before > 0) c.bets.push(s.to / before);
        }
      }
      if (up && s.to != null) {
        last = { to: s.to, from: here[s.p], pot: before };
        raises++;
        had = s.p;
        own.add(s.p);
      }
      if (s.a === 'check') checked.add(s.p);
      if (fold) gone.add(s.p);
      if (s.to != null) here[s.p] = s.to;
    }
    // checked through: whoever had made the last raise let it go
    idle = !raises;
    pot += matched(here);
    const paid = [...here].sort((a, b) => b - a)[1] ?? 0;
    here.forEach((x, p) => { behind[p] -= Math.min(x, paid); });
  });
  return c;
}

/** Why a hand is not counted, '' for one that is. One with a straddle or an
 *  extra blind is another game; the words are the reader's own (`odd`). So is a
 *  tournament hand among cash games, and the other way round (`tour`: which of
 *  the two is counted). */
export function leftOut(hand, tour = hand.tour != null) {
  if ((hand.tour != null) !== tour) return tour ? 'a cash game' : 'a tournament';
  if (hand.odd) return String(hand.odd);
  if (hand.straddle) return 'a straddle';
  if (!(hand.n >= 2) || !Array.isArray(hand.pre) || !hand.pre.length) return 'no play before the flop';
  return hand.hero >= 0 ? '' : 'your cards are not in the hand';
}

/** The opponents' counters over these hands, of cash games or of tournaments
 *  (`tour`), and the user's own: `{ them, you, left, why }`. `left` hands are not counted, `why` says for what, each with
 *  how many. */
export function poolOf(hands, tour) {
  const them = emptyCounts(), you = emptyCounts(), why = {};
  let left = 0;
  for (const hand of hands) {
    const w = leftOut(hand, tour);
    if (w) { left++; why[w] = (why[w] || 0) + 1; continue; }
    countHand(hand, p => p !== hand.hero, them);
    countHand(hand, p => p === hand.hero, you);
  }
  return { them, you, left, why };
}

/** The usual one of these numbers, null with none. */
export function median(list) {
  if (!list.length) return null;
  const v = [...list].sort((a, b) => a - b), m = v.length >> 1;
  return v.length % 2 ? v[m] : (v[m - 1] + v[m]) / 2;
}

// ---------------------------------------------------------------- model --

/**
 * An average player at low stakes online: the pool of `cache/archetypes.json`
 * at NL25, in percent, by the keys of `NUMBERS`. A number leans on it while
 * few chances were counted: it weighs as much as `LEAN` chances.
 */
export const USUAL = {
  vpip: 25, pfr: 17, open: 26, limp: 3, iso: 20, behind: 9, threebet: 9, foldOpen: 77, foldSmall: 76, foldBig: 83,
  squeeze: 7, foldSqueeze: 73, foldLimped: 25, foldThree: 46, fourbet: 14, foldFour: 45,
  cbet0: 59, cbet1: 51, cbet2: 47, fold0: 44, fold1: 48, fold2: 55, raiseBet: 9, lead: 4, stab: 40,
};
export const LEAN = 40;
/** Fewer chances than this and the page says that the number is a guess. */
export const FEW = 50;
// So many bets faced and the model says how much the size of one matters.
const SEEN = 200;

/** A number in percent, leaning on the average player's while it was rarely counted. */
export function leaned(counts, key) {
  const t = counts[key];
  return (t.did + LEAN * USUAL[key] / 100) / (t.n + LEAN) * 100;
}

/**
 * How these players answer a bet after the flop, from the ones they faced: a
 * fold to the usual bet of each street, in percent, and `sense`, how far the
 * folds follow the size (`SIZE_SENSE` is most players'). The fit of a line to
 * the log odds of a fold, one pace for the three streets. It leans on the
 * average player: `LEAN` chances a street, and a pace that seldom moves far.
 */
export function foldsOf(faced) {
  // [street, how much bigger than the usual bet (ln), folds, chances]
  const cells = [0, 1, 2].map(k => [k, 0, LEAN * USUAL[`fold${k}`] / 100, LEAN]);
  for (const [k, size, folded] of faced) cells.push([k, Math.log(size / USUAL_BET[k]), folded, 1]);
  // the seven types of docs/bet_sizes.md stand 0.86 to 1.20
  const firm = 1 / 0.2 ** 2;
  const at = [0, 1, 2].map(k => { const p = USUAL[`fold${k}`] / 100; return Math.log(p / (1 - p)); });
  let sense = SIZE_SENSE;
  // how well a line fits
  const fit = (at, sense) => cells.reduce((v, [k, x, folds, n]) => {
    const z = at[k] + sense * x;
    return v + folds * z - n * (Math.max(z, 0) + Math.log1p(Math.exp(-Math.abs(z))));
  }, -firm * (sense - SIZE_SENSE) ** 2 / 2);
  for (let round = 0; round < 50; round++) {
    // Newton: the streets only meet in the pace, so it is solved first
    const g = [0, 0, 0], h = [0, 0, 0], cross = [0, 0, 0];
    let gs = -firm * (sense - SIZE_SENSE), hs = firm;
    for (const [k, x, folds, n] of cells) {
      const p = 1 / (1 + Math.exp(-(at[k] + sense * x))), w = n * p * (1 - p);
      g[k] += folds - n * p; h[k] += w; cross[k] += w * x;
      gs += (folds - n * p) * x; hs += w * x * x;
    }
    let step = gs, rest = hs;
    for (const k of [0, 1, 2]) { step -= g[k] * cross[k] / h[k]; rest -= cross[k] ** 2 / h[k]; }
    step /= rest;
    const move = at.map((_, k) => (g[k] - cross[k] * step) / h[k]);
    // among bets far over the pot a whole step jumps past the best line, and further
    // each time: a long one is cut until the line fits no worse than before it
    const long = Math.max(...[step, ...move].map(Math.abs)), was = long > 0.01 ? fit(at, sense) : 0;
    let part = Math.min(1, 1 / long);
    while (long > 0.01 && part > 1e-9 && !(fit(at.map((z, k) => z + part * move[k]), sense + part * step) >= was)) part /= 2;
    for (const k of [0, 1, 2]) at[k] += part * move[k];
    sense += part * step;
    if (Math.abs(step) < 1e-9 && g.every((v, k) => Math.abs(v / h[k]) < 1e-9)) break;
  }
  return { folds: at.map(z => 100 / (1 + Math.exp(-z))), sense: Math.max(0, sense) };
}

// Which hands a player picks can not be counted: the value each of the seven
// types of docs/player_types.md has.
function naivete(vpip, pfr) {
  const hot = vpip > 0 ? pfr / vpip : 0;
  if (vpip >= 48) return hot >= 0.5 ? 0.6 : 0.75;
  if (vpip < 14) return 0.3;
  return vpip < 24 ? (hot >= 0.6 ? 0.15 : 0.35) : hot >= 0.6 ? 0.2 : 0.55;
}

const r1 = x => Math.round(x * 10) / 10;

/**
 * The player model of these counters: `{ stats, postflop }`, the two halves
 * the model editor of the Preflop Lab holds, and `few`, the names of the
 * numbers that are mostly the average player's.
 */
export function modelOf(c) {
  const v = key => leaned(c, key);
  const vpip = v('vpip'), pfr = Math.min(vpip, v('pfr')), threebet = v('threebet'), squeeze = v('squeeze');
  // the engine wants the hands that go on to hold the ones that raise
  const goesOn = (fold, raises) => r1(Math.min(100, Math.max(raises, 100 - fold)));
  const stats = {
    vpip: r1(vpip), pfr: r1(pfr), threebet: r1(threebet), fold_to_3bet: r1(v('foldThree')), fold_to_4bet: r1(v('foldFour')), squeeze: r1(squeeze),
    fourbet: r1(v('fourbet')), flatten: naivete(vpip, pfr), raise_size: 'min',
    cont_vs_raise: goesOn(v('foldOpen'), r1(threebet)),
    cont_vs_raise_bands: [[BIG_RAISE, goesOn(v('foldSmall'), r1(threebet))], [999, goesOn(v('foldBig'), r1(threebet))]],
    cont_squeeze: goesOn(v('foldSqueeze'), r1(squeeze)),
    cont_vs_raise_limped: r1(100 - v('foldLimped')),
    open_raise: r1(v('open')), open_limp: r1(v('limp')), iso_raise: r1(v('iso')), limp_behind: r1(v('behind')),
  };
  const lead = v('lead'), stab = v('stab'), bet = median(c.bets), answer = foldsOf(c.faced);
  const postflop = {
    cbet: [0, 1, 2].map(k => r1(v(`cbet${k}`))), fold_to_bet: answer.folds.map(r1),
    // how much they mind the size, once enough bets were met to say so
    ...(c.faced.length >= SEEN ? { fold_to_pot: r1(usualFoldToPot(answer.folds, answer.sense)) } : {}),
    raise_bet: r1(v('raiseBet')), donk: r1((lead + stab) / 2), lead: r1(lead), stab: r1(stab),
    bet_size: 'min', bet_pct: bet == null || c.bets.length < 10 ? 50 : Math.round(bet * 100),
  };
  const few = NUMBERS.filter(x => x.key in USUAL && c[x.key].n < FEW).map(x => x.key);
  return { stats, postflop, few };
}
