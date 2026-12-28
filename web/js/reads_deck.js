// Read the player: a practice round that needs no solve. The user sees what
// one unknown opponent did over some hands at a live table and says which of
// the seven player types they are (docs/player_types.md).
//
// Pure, no page (`node tools/test_reads.mjs`; the page is reads.js):
//
//  - THE PLAYER. `typesOf(list)` reads the measured types from the server's
//    list; `tableFor(types)` is a table whose other seats play like the average
//    of the pool; `dealPlayer(table, …)` deals hands at it in which the watched
//    seat acts by its type's own numbers. What comes out, the SHEET, holds only
//    what can be seen at a table.
//  - THE EVIDENCE. `evidence(table, sheet)`: how likely each type is after
//    exactly that sheet, by the same numbers it was dealt with (`mix`), every
//    type as likely as the next before the first hand. The deal draws the type
//    the same way, so 70% means right 7 times in 10.
//  - THE ANSWER. `judge` grades a guess by the evidence and prices it,
//    `cuesFor` names what tells the types apart, `against` what to do about them,
//    `readsSum` and `readsRecord` what a round came to.
//
// What is measured and what is not: every frequency is the type's own from
// cache/archetypes.json. How the folds follow the size of a bet is the player
// models' rule (docs/bet_sizes.md). The sizes a player bets and raises are the
// table's usual ones and the same for every type, so they are no evidence. The
// order of the starting hands, and how closely a player keeps to it, are ours
// (`holds`).

import { classify, MADE_LABELS } from './classify.js';
import { positionsFor } from './seat_names.js';
import { RANKS, cardToString, rank, suit } from './cards.js';
import { answerTo, RAISE_COUNTS, ALL_IN_COUNTS } from './postflop_context.js';

// ---------------------------------------------------------------- the types --

/** The seven types, in the order of docs/player_types.md. */
export const TYPES = ['Nit', 'Tight-passive', 'TAG', 'Loose-passive fish', 'LAG', 'Whale', 'Maniac'];
/** What they are called: on a button, in a sentence (`be`: after "This player is",
 *  where that is different), and what each one is. */
export const SAY = {
  Nit: { button: 'NIT', a: 'a nit', is: 'Plays about one hand in ten, raises most of them and almost never limps.' },
  'Tight-passive': { button: 'TIGHT-PASSIVE', a: 'a tight-passive player', be: 'tight-passive', is: 'Plays about one hand in five, more by limping and calling than by raising.' },
  TAG: { button: 'TAG', a: 'a TAG', is: 'Tight and aggressive: plays about one hand in five, raises most of them and almost never limps.' },
  'Loose-passive fish': { button: 'FISH', a: 'a fish', is: 'Loose and passive: plays about one hand in three, mostly by limping and calling.' },
  LAG: { button: 'LAG', a: 'a LAG', is: 'Loose and aggressive: plays almost one hand in three and raises most of them.' },
  Whale: { button: 'WHALE', a: 'a whale', is: 'Plays more than every other hand, mostly by limping and calling.' },
  Maniac: { button: 'MANIAC', a: 'a maniac', is: 'Plays more than every other hand and raises most of them.' },
};
export const say = name => SAY[name].a;
const Say = name => say(name)[0].toUpperCase() + say(name).slice(1);

/** Players of each type in the pool they were measured in (docs/player_types.md, section 1). */
const PLAYERS = { Nit: 3287, 'Tight-passive': 4115, TAG: 4408, 'Loose-passive fish': 9861, LAG: 1566, Whale: 2284, Maniac: 743 };

/**
 * What the wrong read costs, in bb/100: `COST[said][is]`, playing the best
 * plan against the type that was named at a table of what they really are
 * (docs/player_types.md, section 4.2, the $2/$5 game: eight players, 200 bb
 * deep; docs/phh_reports/xev_results.json). The rows are the plan, the columns
 * the table.
 */
export const COST = {
  Nit: [0, 55, 87, 82, 116, 110, 184],
  'Tight-passive': [80, 0, 2, 3, 7, 13, 52],
  TAG: [82, 12, 0, 20, 7, 27, 65],
  'Loose-passive fish': [80, 2, 5, 0, 5, 5, 45],
  LAG: [83, 10, 5, 12, 0, 9, 32],
  Whale: [111, 34, 42, 10, 14, 0, 29],
  Maniac: [134, 61, 64, 39, 31, 28, 0],
};
export const costOf = (said, is) => COST[said][TYPES.indexOf(is)];
/** From here on a mix-up is a costly one: every mix-up with a nit or a maniac,
 *  and two of the five in the middle. */
export const COSTLY = 25;

/**
 * What the maniac does first in. The file has 33% raises and 55% limps: heads-up
 * hands had been read with the two blinds the wrong way round, so a big blind
 * who checked counted as a limper. At a table of eight that is a player who
 * raises two in five of the hands they play, a whale by the types' own rule
 * (`classify` in report_phh.py). The same hands read the right way round give 60
 * and 13%, and at this table about the VPIP and PFR the file has for the type.
 * Used only while the file has the maniac limp more than raise.
 */
const FIRST_IN = { Maniac: { raise: 0.596, limp: 0.134 } };

const NEEDS = {
  stats: {
    open_raise: 'how often they raise first in', open_limp: 'how often they limp first in',
    iso_raise: 'how often they raise over limpers', limp_behind: 'how often they limp behind',
    cont_vs_raise: 'how often they go on against a raise', threebet: 'how often they 3-bet',
    cont_vs_raise_limped: 'how often they go on when their limp is raised', fold_to_3bet: 'how often they fold to a 3-bet',
  },
  postflop: {
    cbet: 'how often they c-bet', fold_to_bet: 'how often they fold to a bet',
    raise_bet: 'how often they raise a bet', donk: 'how often they bet without the lead',
  },
};
const share = v => (typeof v === 'number' && v >= 0 && v <= 100 ? v / 100 : null);
const three = v => (Array.isArray(v) && v.length >= 3 && v.slice(0, 3).every(x => share(x) !== null) ? v.slice(0, 3).map(share) : null);

/**
 * The seven types out of the server's list (`/api/preflop/archetypes`), their
 * numbers as shares of 1: `{ types, why }`. `types` is null when they cannot
 * be dealt from, and `why` then says what is wrong, for the page.
 */
export function typesOf(list) {
  const none = why => ({ types: null, why });
  const rows = Array.isArray(list) ? list : [];
  const found = TYPES.map(name => rows.find(a => a?.name === `Data · ${name}`));
  const gone = TYPES.filter((_, i) => !found[i]);
  if (gone.length === TYPES.length) return none('The measured player types are not there. GTOpen reads them from its file cache/archetypes.json, which is missing or cannot be read.');
  if (gone.length) return none(`The measured player types are not complete: there is no ${gone.join(' and no ')} in cache/archetypes.json.`);
  const types = [];
  for (const [i, a] of found.entries()) {
    const s = a.stats || {}, f = a.postflop || {};
    const lacks = [
      ...Object.keys(NEEDS.stats).filter(k => share(s[k]) === null).map(k => NEEDS.stats[k]),
      ...Object.keys(NEEDS.postflop).filter(k => (Array.isArray(f[k]) || k === 'cbet' || k === 'fold_to_bet' ? three(f[k]) : share(f[k])) === null).map(k => NEEDS.postflop[k]),
    ];
    if (lacks.length) return none(`The numbers of ${say(TYPES[i])} are not complete in cache/archetypes.json. Missing: ${lacks.join(', ')}.`);
    const first = { raise: share(s.open_raise), limp: share(s.open_limp) };
    const fixed = FIRST_IN[TYPES[i]];
    const cont = share(s.cont_vs_raise), three3 = share(s.threebet), bands = Array.isArray(s.cont_vs_raise_bands) ? s.cont_vs_raise_bands : [];
    const band = k => (bands.length > 1 ? share(bands.at(k)?.[1]) : null) ?? cont;
    types.push({
      name: TYPES[i], open: fixed && first.limp > first.raise ? fixed : first,
      iso: share(s.iso_raise), behind: share(s.limp_behind),
      // a raise to 3.5 bb or less, to 5, to more: the two ends were measured
      cont: [band(0), cont, band(-1)], three: three3,
      // the raise was called too: one number for every size
      called: share(s.cont_squeeze) ?? cont, squeeze: share(s.squeeze) ?? three3,
      limped: share(s.cont_vs_raise_limped),
      fold3: share(s.fold_to_3bet), four: share(s.fourbet) ?? three3 * 0.4,
      flat: typeof s.flatten === 'number' ? Math.min(1, Math.max(0, s.flatten)) : 0.4,
      cbet: three(f.cbet), folds: three(f.fold_to_bet), raises: share(f.raise_bet), leads: share(f.donk),
    });
  }
  return { types, why: '' };
}

// The average of the pool: each type as often as it was met.
function average(types) {
  const all = types.reduce((a, t) => a + PLAYERS[t.name], 0);
  const mean = get => types.reduce((a, t) => a + PLAYERS[t.name] * get(t), 0) / all;
  const each = key => [0, 1, 2].map(k => mean(t => t[key][k]));
  const out = { name: 'pool', open: { raise: mean(t => t.open.raise), limp: mean(t => t.open.limp) }, cont: each('cont'), cbet: each('cbet'), folds: each('folds') };
  for (const key of ['iso', 'behind', 'three', 'called', 'squeeze', 'limped', 'fold3', 'four', 'flat', 'raises', 'leads']) out[key] = mean(t => t[key]);
  return out;
}

// ---------------------------------------------------------------- the table --

/** The table of the cost study: eight players, 200 bb deep, $2/$5 blinds. */
export const SEATS = 8;
const STACK = 200, SMALL = 0.4;
/** What a first raise goes to, in bb, and how often: the same for everybody. */
const OPENS = [[3, 0.4], [4, 0.4], [5, 0.2]];
const isoTo = limpers => 4 + limpers;
/** Bets after the flop as a share of the pot, and how often: the same for everybody. */
const BETS = [[1 / 3, 0.3, 'a third of the pot'], [1 / 2, 0.35, 'half the pot'], [2 / 3, 0.25, 'two thirds of the pot'], [1, 0.1, 'the pot']];
/** What a bet counts as for the player who faces it, in pots. A raise is always to three times the bet, so
 *  about the pot. An all-in is taken for one of the pot too: the page does not say how big it is. */
const countsAs = s => (s.f >= 0 && !s.all ? BETS[s.f][0] : 1) * (s.again ? RAISE_COUNTS : 1) * (s.all ? ALL_IN_COUNTS : 1);
/** Few limpers re-raise: the profile generator's number, the same for everybody. */
const LIMP_RAISE = 0.03;
/** How often somebody goes on when the raise they called is raised again, and
 *  when two raises come behind their limp: half of the pool's callers and one
 *  limper in six. The file has neither by type, so it is the same for everybody. */
const CALLED = 0.5, LIMPED = 0.17;
/** No seat plays more of its hands than this, so no fold is impossible. */
const MOST = 0.97;

// How much wider than the average seat each seat plays: the profile generator's
// fixed prior (`prior` in preflop/mod.rs), which has no value for the big blind.
function seatShape(n) {
  const wide = [11, 12.5, 14, 16, 19.5, 26, 42], raw = [...wide.slice(wide.length - (n - 2)), 35];
  const mean = raw.reduce((a, b) => a + b, 0) / raw.length;
  return raw.map(v => Math.min(3, Math.max(0.3, v / mean)));
}

/**
 * What a player does at a decision, the share of each action. `s.k`:
 *  - 'first' folded to them, 'over' only limpers in front (both by the seat `i`),
 *    'option' the big blind over limpers, 'cold' facing a raise to `to` with
 *    `c` callers, 'two' facing two raises: their first decision of the hand;
 *  - 'limped' their limp was raised, 'faced3' their raise was re-raised,
 *    'squeezed' the raise they called was re-raised (`limp`: they had only
 *    limped, and both raises came behind them);
 *  - after the flop on street `st`: 'cbet' they raised or bet last and nobody bet
 *    yet, 'lead' somebody else did, 'facing' a bet (its place `f` in BETS, -1 for
 *    a raise; `again`: a raise after they had put chips in; `all`: all-in).
 */
export function mix(t, s) {
  if (s.k === 'first' || s.k === 'over') { const m = t[s.k][s.i]; return { raise: m.raise, limp: m.limp, fold: 1 - m.raise - m.limp }; }
  if (s.k === 'option') return { raise: t.iso, check: 1 - t.iso };
  if (s.k === 'cold') {
    const cont = s.c ? t.called : t.cont[s.to <= 3.5 ? 0 : s.to <= 5 ? 1 : 2], raise = s.c ? t.squeeze : t.three, call = Math.max(0, cont - raise);
    return { raise, call, fold: 1 - raise - call };
  }
  if (s.k === 'two') return { fold: 1 };
  if (s.k === 'limped') { const raise = Math.min(LIMP_RAISE, t.limped); return { raise, call: t.limped - raise, fold: 1 - t.limped }; }
  if (s.k === 'faced3') return { raise: t.four, call: Math.max(0, 1 - t.four - t.fold3), fold: t.fold3 };
  if (s.k === 'squeezed') { const call = s.limp ? LIMPED : CALLED; return { call, fold: 1 - call }; }
  if (s.k === 'cbet') return { bet: t.cbet[s.st], check: 1 - t.cbet[s.st] };
  if (s.k === 'lead') return { bet: t.leads, check: 1 - t.leads };
  const { fold, raise } = answerTo(countsAs(s), s.st, t.folds[s.st], t.raises);
  return s.all ? { call: 1 - fold, fold } : { raise, call: Math.max(0, 1 - fold - raise), fold };
}

// What each seat finds when it is its turn for the first time, with the seats
// in front playing like `pool`: `[{ k, i, l, to, c, p }]` per seat, `p` how
// often. The big blind's walk is left out: such a hand is dealt again.
function spotsOf(pool, n) {
  const out = [];
  let now = [{ k: 'first', p: 1 }];
  for (let i = 0; i < n; i++) {
    const last = i === n - 1;
    out.push(now.filter(s => !last || s.k !== 'first').map(s => ({ ...s, i, k: last && s.k === 'over' ? 'option' : s.k })));
    if (last) break;
    const next = new Map();
    const add = (s, p) => {
      const key = [s.k, s.l, s.to, s.c].join();
      next.set(key, { ...s, p: p + (next.get(key)?.p || 0) });
    };
    for (const { p, ...s } of now) {
      const m = mix(pool, { ...s, i });
      add(s, p * m.fold);
      if (s.k === 'first') {
        add({ k: 'over', l: 1 }, p * m.limp);
        for (const [to, q] of OPENS) add({ k: 'cold', to, c: 0 }, p * m.raise * q);
      } else if (s.k === 'over') {
        add({ k: 'over', l: s.l + 1 }, p * m.limp);
        add({ k: 'cold', to: isoTo(s.l), c: 0 }, p * m.raise);
      } else if (s.k === 'cold') {
        add({ ...s, c: s.c + 1 }, p * m.call);
        add({ k: 'two' }, p * m.raise);
      }
    }
    now = [...next.values()];
  }
  return out;
}

// A type's raises and limps seat by seat. Everybody plays more hands late, a
// naive player less so (`flat`); over the chances a player gets in all the
// seats together they come to the type's own two numbers.
function bySeat(t, n, spots) {
  const shape = seatShape(n);
  const spread = (raise, limp, k, bend) => {
    const all = Math.min(MOST, raise + limp), part = raise + limp > 0 ? raise / (raise + limp) : 0;
    const wide = shape.map(x => (1 - t.flat) * x ** bend + t.flat);
    const chance = wide.map((_, i) => (spots ? spots[i].filter(s => s.k === k).reduce((a, s) => a + s.p, 0) : 1));
    const sum = chance.reduce((a, b) => a + b, 0);
    if (!(sum > 0)) return wide.map(() => ({ raise: raise * all, limp: limp * all }));
    const at = f => wide.map(w => Math.min(MOST, f * all * w));
    let low = 0, high = 1 / Math.min(...wide) / Math.max(all, 1e-6);
    for (let j = 0; j < 50; j++) {
      const f = (low + high) / 2;
      if (at(f).reduce((a, x, i) => a + x * chance[i], 0) / sum < all) low = f; else high = f;
    }
    return at(low).map(x => ({ raise: x * part, limp: x * (1 - part) }));
  };
  // the generator bends the shape less over limpers: a pot with several players flattens it
  return { ...t, first: spread(t.open.raise, t.open.limp, 'first', 1), over: spread(t.iso, t.behind, 'over', 0.5) };
}

/**
 * A table of `n` seats: `{ n, names, types, pool, rates, plays, raised }`.
 * `rates[t][k]`: how often type t does what at the first decision when it was
 * folded to them ('first'), over limpers ('over') and facing a raise ('cold'),
 * over all the seats: for the hands of which only the number is shown.
 * `plays[t]` and `raised[t]`: their VPIP and PFR at this table.
 */
export function tableFor(types, n = SEATS) {
  let pool = bySeat(average(types), n, null), spots = spotsOf(pool, n);
  // how often a hand is folded to a seat hangs on how wide the seats before it play, and the other way round
  for (let j = 0; j < 20; j++) { pool = bySeat(pool, n, spots); spots = spotsOf(pool, n); }
  const seated = types.map(t => bySeat(t, n, spots)), flat = spots.flat();
  const over = (list, get) => list.reduce((a, s) => a + s.p * get(s), 0) / list.reduce((a, s) => a + s.p, 0);
  const kinds = { first: ['raise', 'limp', 'fold'], over: ['raise', 'limp', 'fold'], cold: ['raise', 'call', 'fold'] };
  const met = k => flat.filter(s => (s.k === 'two' ? 'cold' : s.k) === k);
  return {
    n, names: positionsFor(n), types: seated, pool,
    rates: seated.map(t => Object.fromEntries(Object.entries(kinds).map(([k, acts]) =>
      [k, Object.fromEntries(acts.map(a => [a, over(met(k), s => mix(t, s)[a] || 0)]))]))),
    plays: seated.map(t => over(flat, s => (s.k === 'option' ? mix(t, s).raise : 1 - mix(t, s).fold))),
    raised: seated.map(t => over(flat, s => mix(t, s).raise || 0)),
  };
}

// ---------------------------------------------------------------- the cards --

// The starting hands, best first, as the profile generator orders them for a
// player halfway between a solver and a beginner: half the reference solve's
// opening order (preflop/reference.rs), half the equity against a random hand.
const ORDER = ('AA KK QQ JJ TT AKs AQs AKo 99 KQs AJs KJs 88 ATs 66 77 AQo QJs KTs A5s AJo A4s 55 QTs A9s JTs ATo KQo A3s A8s K9s A7s Q9s A2s KJo K8s A6s ' +
  '44 J9s A9o K7s T9s JTo 33 J8s KTo Q8s A8o K5s 22 K6s T8s QJo A5o A7o 87s K9o QTo 98s K4s Q5s Q6s K3s A4o A6o J7s 76s 97s A3o Q7s K2s T7s ' +
  'Q9o K8o A2o Q4s Q3s K6o Q8o 86s 96s K5o J9o J5s Q2s K7o 75s 95s 98o T8o 65s T9o T5s 85s 54s J3s T6s J4s J6s J8o K3o K4o J2s 64s T4s Q7o ' +
  'Q5o 87o 53s T3s Q6o 97o T2s Q3o K2o 94s J7o 92s J5o Q4o Q2o 74s T7o 93s 96o J6o 84s J3o 43s J2o J4o 83s T6o 82s 95o 52s 63s T5o 65o 85o ' +
  'T4o 42s 86o 73s T3o 54o 76o 32s T2o 94o 75o 93o 52o 84o 92o 74o 72s 64o 62s 83o 82o 73o 53o 63o 43o 72o 62o 42o 32o').split(' ');
const combosOf = name => (name.length === 2 ? 6 : name[2] === 's' ? 4 : 12);
/** Where each starting hand stands in the deck, 0 the best and 1 the worst. */
const WHERE = new Map();
ORDER.reduce((at, name) => {
  WHERE.set(name, (at + combosOf(name) / 2) / 1326);
  return at + combosOf(name);
}, 0);
/** "A5s" for two cards (numbers, as in cards.js). */
export function classOf(a, b) {
  const [hi, lo] = rank(a) >= rank(b) ? [a, b] : [b, a];
  return RANKS[rank(hi)] + RANKS[rank(lo)] + (rank(hi) === rank(lo) ? '' : suit(hi) === suit(lo) ? 's' : 'o');
}

// The part of the deck, best hands first, that a type plays the way this hand
// was played before the flop: from the best `lo` to the best `hi` of all hands.
function slice(t, pre) {
  let lo = 0, hi = 1;
  for (const s of pre) {
    const m = mix(t, s), raise = m.raise || 0, wide = hi - lo;
    if (s.a === 'raise') hi = lo + wide * raise;
    else if (s.a === 'check') lo += wide * raise;
    else { hi = lo + wide * (raise + (m.limp || 0) + (m.call || 0)); lo += wide * raise; }
  }
  return [lo, hi];
}

/**
 * How well a starting hand fits that part. Not measured, so kept soft: the
 * edges are blurred, some better hands are slow-played, and now and then a
 * player turns up with anything. A strange hand counts for something, never
 * for certainty.
 */
function holds(t, pre) {
  const [lo, hi] = slice(t, pre), wide = hi - lo, top = 0.015 + 0.12 * lo, end = 0.03 + 0.12 * wide;
  return x => 0.002 + 0.05 * wide + (0.06 + 0.94 / (1 + Math.exp((lo - x) / top))) / (1 + Math.exp((x - hi) / end));
}

const TIER = { sf: 4, quads: 4, boat: 4, flush: 4, straight: 4, set: 4, trips: 4, two_pair: 4, overpair: 3, top_pair: 3, second_pair: 2, underpair: 2, third_pair: 2, weak_pair: 2, ace_high: 1, king_high: 1, no_made: 0 };
const DRAW = { combo: 2, nut_fd: 2, fd: 2, oesd: 2, gutshot: 1 };
// How often a hand of each kind (nothing, high card, some pair, top pair or an
// overpair, two pair or better) is played this way, by street; then the least a
// gutshot and a real draw are. The same for every type.
const SENSE = {
  bet: [[0.35, 0.35, 0.4, 0.9, 1], [0.3, 0.25, 0.3, 0.8, 1], [0.25, 0.15, 0.15, 0.6, 1]],
  raise: [[0.06, 0.05, 0.08, 0.3, 1], [0.05, 0.03, 0.05, 0.2, 1], [0.06, 0.03, 0.03, 0.12, 1]],
  call: [[0.05, 0.2, 0.7, 1, 0.6], [0.02, 0.08, 0.55, 1, 0.6], [0.01, 0.06, 0.45, 1, 0.7]],
  check: [[1, 1, 0.9, 0.5, 0.35], [1, 1, 0.9, 0.5, 0.35], [1, 1, 0.9, 0.45, 0.3]],
};
const DRAWS = { bet: [0.4, 0.6], raise: [0.1, 0.3], call: [0.35, 0.9], check: [0, 0] };
function sense(st, a, made, draw) {
  const base = SENSE[a][st][TIER[made]], d = st < 2 ? DRAW[draw] || 0 : 0;
  return d ? Math.max(base, DRAWS[a][d - 1] * (st ? 0.8 : 1)) : base;
}

// Every two cards the player can have at this showdown, with how well they make
// sense of the play after the flop: `{ list: [[a, b, w]], by: Map(class -> sum) }`.
// Only the board and the player's line go in, both on the page, and no type.
const seen = new WeakMap();
function fitting(hand) {
  if (seen.has(hand)) return seen.get(hand);
  const { board, post } = hand, dead = new Set(board), list = [], by = new Map();
  const streets = [0, 1, 2].map(st => post.filter(s => s.st === st).map(s => s.a)).map((acts, st) => ({ st, acts, board: board.slice(0, st + 3) })).filter(x => x.acts.length);
  for (let a = 1; a < 52; a++) {
    if (dead.has(a)) continue;
    for (let b = 0; b < a; b++) {
      if (dead.has(b)) continue;
      let w = 1;
      for (const { st, acts, board: on } of streets) {
        const { made, draw } = classify(on, a, b);
        for (const act of acts) w *= sense(st, act, made, draw);
      }
      const name = classOf(a, b);
      list.push([a, b, w]);
      by.set(name, (by.get(name) || 0) + w);
    }
  }
  const out = { list, by };
  seen.set(hand, out);
  return out;
}

const pick = (list, weight, rnd) => {
  const w = list.map(weight), sum = w.reduce((a, b) => a + b, 0);
  let x = rnd() * sum;
  const i = w.findIndex(v => (x -= v) < 0);
  return list[i < 0 ? w.indexOf(Math.max(...w)) : i];
};

// -------------------------------------------------------------- the dealing --

/** A random row of numbers that is the same for the same start. */
export function seeded(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6D2B79F5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function act(m, rnd) {
  let x = rnd(), last = '';
  for (const a in m) if (m[a] > 0) { last = a; if ((x -= m[a]) < 0) return a; }
  return last;
}

/**
 * One hand with the watched player, type `t`, in seat `me`: null for a walk in
 * the big blind, `{ folded: 'first' | 'over' | 'cold' }` when they fold at once,
 * else what was seen of them: `{ seat, pre, post, won, board, cards }`. `pre` and
 * `post` are their decisions (`mix`) with what they did, `a`, and what for
 * (`mine`, a raise in bb; `f`, a bet's place in BETS). `won`: everybody else folded.
 */
function playHand({ n, pool }, t, me, rnd, cards) {
  const sb = n - 2, bb = n - 1, live = Array(n).fill(true), money = Array(n).fill(''), put = Array(n).fill(0);
  put[sb] = SMALL; put[bb] = 1;
  const hand = { seat: me, pre: [], post: [], won: false, board: null, cards: null };
  let to = 1, raises = 0, limps = 0, callers = 0, lead = -1, alive = n;
  for (let p = 0, left = n; left > 0 && alive > 1; p = (p + 1) % n, left--) {
    if (!live[p]) continue;
    const by = { to, by: lead };
    const s = raises === 0 ? (p === bb ? { k: 'option', l: limps } : limps ? { k: 'over', i: p, l: limps } : { k: 'first', i: p })
      : raises === 1 ? (money[p] ? { k: 'limped', ...by } : { k: 'cold', c: callers, ...by })
        // a limper with one bb in met both raises at once; with more they called the first
        : { k: money[p] === 'raise' ? 'faced3' : money[p] ? 'squeezed' : 'two', ...(money[p] === 'limp' && put[p] <= 1 ? { limp: true } : {}), ...by };
    let m = mix(p === me ? t : pool, s);
    // the others leave it at a 3-bet, and nobody re-raises their own
    if (p !== me && raises > 1 && m.raise) m = { call: m.call + m.raise, fold: m.fold };
    const a = act(m, rnd);
    if (p === me && a === 'fold' && !hand.pre.length) return { folded: s.k === 'two' ? 'cold' : s.k };
    if (a === 'raise') {
      const times = p >= sb ? 4 : 3;
      to = s.k === 'first' ? pick(OPENS, x => x[1], rnd)[0] : s.k === 'over' || s.k === 'option' ? isoTo(limps)
        : s.k === 'faced3' ? Math.round(to * 2.25) : to * times + callers * to;
      raises++; callers = 0; lead = p; left = n; put[p] = to; money[p] = 'raise';
    } else if (a === 'fold') { live[p] = false; alive--; } else if (a !== 'check') {
      if (a === 'limp') limps++; else callers++;
      put[p] = to; money[p] ||= a;
    }
    if (p === me) hand.pre.push({ ...s, a, ...(a === 'raise' ? { mine: to } : {}) });
    if (!live[me]) return hand;
  }
  // everybody else folded: a hand the player won, or a walk, in which they did nothing
  if (alive < 2) { hand.won = true; return hand.pre.length ? hand : null; }

  // after the flop: the blinds first, then round the table
  const order = put.map((_, j) => (sb + j) % n).filter(p => live[p]);
  let pot = put.reduce((a, b) => a + b, 0), stack = STACK - to;
  for (let st = 0; st < 3 && stack > 0; st++) {
    const on = Array(n).fill(0);
    let top = 0, raised = 0, f = -1;
    for (let j = 0, left = order.length; left > 0 && alive > 1; j = (j + 1) % order.length, left--) {
      const p = order[j];
      if (!live[p]) continue;
      const s = top > on[p] ? { k: 'facing', st, all: top >= stack, ...(on[p] ? { again: true } : { f }) } : { k: p === lead ? 'cbet' : 'lead', st };
      let m = mix(p === me ? t : pool, s);
      if (p !== me && raised && m.raise) m = { call: m.call + m.raise, fold: m.fold };
      const a = act(m, rnd), done = { ...s, a };
      if (a === 'bet') {
        f = BETS.indexOf(pick(BETS, x => x[1], rnd));
        top = Math.min(stack, pot * BETS[f][0]);
        done.f = f;
      } else if (a === 'raise') { top = Math.min(stack, top * 3); raised++; f = -1; }
      if (a === 'bet' || a === 'raise') { on[p] = top; lead = p; left = order.length; done.jam = top >= stack; } else if (a === 'call') on[p] = top;
      else if (a === 'fold') { live[p] = false; alive--; }
      if (p === me) hand.post.push(done);
      if (!live[me]) return hand;
    }
    pot += on.reduce((a, b) => a + b, 0);
    if (alive < 2) { hand.won = true; return hand; }
    stack -= top;
  }
  if (!cards) return hand;
  const deck = Array.from({ length: 52 }, (_, i) => i);
  for (let i = 0; i < 5; i++) { const j = i + Math.floor(rnd() * (52 - i)); [deck[i], deck[j]] = [deck[j], deck[i]]; }
  hand.board = deck.slice(0, 5);
  const fits = holds(t, hand.pre);
  hand.cards = pick(fitting(hand).list, ([a, b, w]) => w * fits(WHERE.get(classOf(a, b))), rnd).slice(0, 2).sort((a, b) => b - a);
  return hand;
}

/**
 * One player to read: `{ is, watched, folded: { first, over, cold }, hands }`,
 * `hands` the ones they did not fold at once, in the order they were dealt.
 * `type`: who they are, any of the seven when not given. `cards: false` leaves the
 * showdowns without cards (the tests count millions of hands).
 */
export function dealPlayer(table, { type = null, hands = 25, rnd = Math.random, cards = true } = {}) {
  const t = table.types.find(x => x.name === type) || table.types[Math.floor(rnd() * table.types.length)];
  const sheet = { is: t.name, watched: hands, folded: { first: 0, over: 0, cold: 0 }, hands: [] };
  for (let k = 0; k < hands;) {
    const hand = playHand(table, t, Math.floor(rnd() * table.n), rnd, cards);
    if (!hand) continue;
    k++;
    if (hand.folded) sheet.folded[hand.folded]++; else sheet.hands.push(hand);
  }
  return sheet;
}

// ------------------------------------------------------------- the evidence --

const log = p => Math.log(Math.max(p, 1e-9));
const softmax = ll => {
  const top = Math.max(...ll), w = ll.map(x => Math.exp(x - top)), sum = w.reduce((a, b) => a + b, 0);
  return w.map(x => x / sum);
};
/** How sure the evidence is of type `is`, as the log of its odds. Not from the
 *  chances: next to 1 they no longer say how far it stands above the others. */
const sureOf = (ll, is) => {
  const rest = ll.filter((_, i) => i !== is), top = Math.max(...rest);
  return ll[is] - top - Math.log(rest.reduce((a, x) => a + Math.exp(x - top), 0));
};
// how well the cards at a showdown go with each type
const cardLogs = (table, hand) => {
  const { by } = fitting(hand), at = WHERE.get(classOf(...hand.cards));
  return table.types.map(t => {
    const fits = holds(t, hand.pre);
    let all = 0;
    for (const [name, w] of by) all += w * fits(WHERE.get(name));
    return log(fits(at) / all);
  });
};

/** How likely each type is after this sheet, in the order of TYPES. */
export function evidence(table, sheet) {
  const ll = table.types.map((t, i) => {
    let sum = 0;
    for (const k in sheet.folded) sum += sheet.folded[k] * log(table.rates[i][k].fold);
    for (const h of sheet.hands) for (const s of [...h.pre, ...h.post]) sum += log(mix(t, s)[s.a]);
    return sum;
  });
  for (const h of sheet.hands) if (h.cards) cardLogs(table, h).forEach((x, i) => { ll[i] += x; });
  return { ll, chance: softmax(ll) };
}

// --------------------------------------------------------------- the answer --

/** A type the hands fit at least this well beside the true one was no mistake. */
const AS_WELL = 2 / 3, SOME = 0.1;

/**
 * A guess, by the cards on the table and not by luck: `{ said, is, right, fair,
 * lucky, beaten, best, cost, counted, grade }`. `fair`: not the right one, but the
 * hands fit it about as well, so it does not count. `lucky`: right, though they
 * fit another one better. `beaten`: they fit `best` clearly better than the
 * guess. `cost` in bb/100, `counted` what of it goes into the
 * round, `grade` as in the other rounds: ok, sm (small), bg (costly).
 */
export function judge(chance, said, is) {
  const at = name => chance[TYPES.indexOf(name)], best = TYPES[chance.indexOf(Math.max(...chance))];
  const right = said === is, fair = !right && at(said) >= AS_WELL * at(is) && at(said) >= SOME;
  const cost = costOf(said, is), counted = right || fair ? 0 : cost;
  return { said, is, right, fair, lucky: right && at(is) < AS_WELL * at(best), beaten: at(said) < AS_WELL * at(best), best, cost, counted, grade: counted >= COSTLY ? 'bg' : counted > 0 ? 'sm' : 'ok', at: { said: at(said), is: at(is) } };
}

/** The verdict: `{ label, text }`, the text a sentence or two. */
export function verdict(j) {
  const is = `This player is ${SAY[j.is].be || say(j.is)}`;
  if (j.right) return { label: 'RIGHT', text: `${is}.${j.lucky ? ` These hands fit ${say(j.best)} better, so there was luck in it.` : ''}` };
  const who = `${is}, you said ${say(j.said)}.`;
  // the best guess may have been a third type
  const third = j.beaten ? ` They fit ${say(j.best)} best.` : '';
  if (j.fair) return { label: 'AS GOOD AS RIGHT', text: `${who} These hands fit ${say(j.said)} ${j.at.said > 1.5 * j.at.is ? 'better' : 'about as well'}, so it is no mistake.${third}` };
  return { label: j.grade === 'bg' ? 'A COSTLY MISTAKE' : 'A SMALL MISTAKE', text: who };
}
/** What the guess costs, in a sentence: '' for a right one. */
export const costWords = j => (j.right ? '' : `The best plan against ${say(j.said)} ${j.fair ? 'would give' : 'gives'} up ${j.cost} bb/100 against this player.`);

const pct = x => (x > 0 && x < 0.005 ? 'under 1%' : `${Math.round(x * 100)}%`);
const times = n => (n === 1 ? 'once' : n === 2 ? 'twice' : `${n} times`);
const of = (k, n) => (n === 1 ? 'the one time they could' : `${k} of ${n} times`);
const part = (k, n) => (k === n ? (n === 2 ? 'both' : `all ${n}`) : `${k || (n === 2 ? 'neither' : 'none')} of the ${n}`);

// Everything that can be said of a sheet as "k of n", with how often each type
// does it: `{ key, k, n, rate: [7], words, does, ll: [7] }`. `words` says what they
// did, `does(rate)` how often a type does it. Of two with the same `key` a panel
// names one: they say much the same.
function statements(table, sheet) {
  const { types, rates } = table, out = [], by = {};
  const add = (key, k, n, rate, words, does) => { if (n > 0) out.push({ key, k, n, rate, words, does }); };
  for (const k in sheet.folded) by[k] = Array(sheet.folded[k]).fill({ k, a: 'fold' });
  for (const h of sheet.hands) for (const s of [...h.pre, ...h.post]) (by[s.k === 'two' ? 'cold' : s.k] ||= []).push(s);
  const all = k => by[k] || [], n = k => all(k).length, did = (k, a) => all(k).filter(s => s.a === a).length;

  const free = did('option', 'check'), played = sheet.hands.length - free, raised = sheet.hands.filter(h => h.pre.some(s => s.a === 'raise')).length;
  add('plays', played, sheet.watched, table.plays, `They played ${played || 'none'} of ${sheet.watched} hands${free ? `, not counting ${free === 1 ? 'one free look' : `${free} free looks`} from the big blind` : ''}.`, x => `plays ${x}`);
  const limps = did('first', 'limp'), along = did('over', 'limp'), again = did('cold', 'raise');
  add('style', limps, n('first'), types.map(t => t.open.limp), limps ? `They limped first in ${of(limps, n('first'))}.` : `It was folded to them ${times(n('first'))} and they ${n('first') === 1 ? 'did not limp' : 'never limped'}.`, x => `limps there ${x} of the time`);
  add('style', raised, played, types.map((_, i) => table.raised[i] / table.plays[i]), played === 1 ? `They played one hand and ${raised ? 'raised it' : 'did not raise it'}.` : `They raised ${part(raised, played)} hands they played.`, x => `raises ${x} of ${played === 1 ? 'the hands they play' : 'them'}`);
  // "they" would be the limpers here
  add('style', along, n('over'), types.map(t => t.behind), !along && n('over') === 1 ? 'Once there were limpers in front, and this player did not limp along.'
    : `With limpers in front this player ${along ? `limped along ${of(along, n('over'))}` : `never limped along, in ${n('over')} chances`}.`, x => `limps along ${x} of the time`);
  add('style', again, n('cold'), rates.map(r => r.cold.raise), n('cold') === 1 ? `They faced one raise and ${again ? 're-raised it' : 'did not re-raise it'}.` : `They re-raised ${part(again, n('cold'))} raises they faced.`, x => `re-raises ${x} of ${n('cold') === 1 ? 'the time' : 'them'}`);
  const folds = (k, one, many) => (n(k) === 1 ? `${one} once and they ${did(k, 'fold') ? 'folded' : 'did not fold'}.`
    : `${many} ${times(n(k))} and they ${did(k, 'fold') === n(k) ? `folded ${n(k) === 2 ? 'both times' : 'every time'}` : did(k, 'fold') ? `folded ${times(did(k, 'fold'))}` : 'never folded'}.`);
  add('limped', did('limped', 'fold'), n('limped'), types.map(t => 1 - t.limped), folds('limped', 'Their limp was raised', 'Their limps were raised'), x => `folds ${x} of the time`);
  add('faced3', did('faced3', 'fold'), n('faced3'), types.map(t => t.fold3), folds('faced3', 'Their raise was re-raised', 'Their raises were re-raised'), x => `folds ${x} of the time`);
  // after the flop the types' numbers go by street and size: the average over the ones they met.
  // How often they raise a bet is no cue: every type raises about one in ten
  const mean = (k, get) => types.map(t => all(k).reduce((a, s) => a + get(t, s), 0) / (n(k) || 1));
  const bets = n('facing'), gone = did('facing', 'fold');
  add('folds', gone, bets, mean('facing', (t, s) => mix(t, s).fold), bets === 1 ? `After the flop they faced one bet and ${gone ? 'folded' : 'did not fold'}.` : `After the flop they folded to ${part(gone, bets)} bets they faced.`, x => `folds ${bets === 1 ? `${x} of the time` : `to ${x} of them`}`);
  const on = did('cbet', 'bet'), lead = did('lead', 'bet'), last = n('cbet'), other = n('lead');
  add('cbet', on, last, mean('cbet', (t, s) => t.cbet[s.st]), last === 1 ? `The one time they were the last to raise or bet, they ${on ? 'bet' : 'did not bet'} again.`
    : `When they were the last to raise or bet, they ${on ? `bet again ${of(on, last)}` : `never bet again, in ${last} chances`}.`, x => `bets again ${x} of the time`);
  add('leads', lead, other, types.map(t => t.leads), other === 1 ? `After the flop they ${lead ? 'bet' : 'did not bet'} the one time they were not the last to raise or bet.`
    : lead ? `After the flop they bet ${of(lead, other)} when they were not the last to raise or bet.` : `When they were not the last to raise or bet, they never bet after the flop, in ${other} chances.`, x => `bets there ${x} of the time`);
  return out.map(x => ({ ...x, ll: x.rate.map(p => x.k * log(p) + (x.n - x.k) * log(1 - p)) }));
}

// The play before the flop, for the cards that were shown: what they did, what a type does.
const WAY = {
  first: { raise: ['raised first in', 'raises first in'], limp: ['limped first in', 'limps first in'] },
  over: { raise: ['raised over limpers', 'raises over limpers'], limp: ['limped along', 'limps along'] },
  option: { raise: ['raised from the big blind', 'raises from the big blind'], check: ['checked the big blind', 'checks the big blind'] },
  cold: { raise: ['3-bet', '3-bets'], call: ['called a raise', 'calls a raise'] },
  limped: { raise: ['re-raised', 're-raises'], call: ['called a raise', 'calls a raise'] },
  faced3: { raise: ['4-bet', '4-bets'], call: ['called a re-raise', 'calls a re-raise'] },
  squeezed: { call: ['called a re-raise', 'calls a re-raise'] },
};
// The same for the cards they showed: how much of what a type plays that way
// before the flop is as weak as that, or as strong.
function shownStatements(table, sheet) {
  return sheet.hands.filter(h => h.cards).map(h => {
    const at = WHERE.get(classOf(...h.cards)), ways = table.types.map(t => holds(t, h.pre)), way = i => h.pre.map(s => WAY[s.k][s.a][i]).join(' and ');
    const part = side => ways.map(fits => {
      let all = 0, on = 0;
      for (const [name, x] of WHERE) {
        const w = fits(x) * combosOf(name);
        all += w;
        if (side(x)) on += w;
      }
      return on / all;
    });
    return { key: 'cards', k: 1, n: 1, cards: h.cards.map(cardToString), did: way(0), does: way(1), weak: part(x => x >= at), strong: part(x => x <= at), ll: cardLogs(table, h) };
  });
}

/** What a cue has to say at least: it makes one type a third likelier beside
 *  another. A third cue also has to say a tenth of what the first one does. */
const TELLS = 0.3, THIRD = 0.1;
/** And its two shares have to show it. How often two types do something: three
 *  points apart. Shown cards: one share this large, and half as large again as
 *  the other. How rare a hand is that neither type plays that way is our own
 *  guess (`holds`), nothing to teach. */
const POINTS = 0.03, SEEN = 0.05, APART = 1.5;

/**
 * What tells the types apart in this sheet, the strongest first, three at most:
 * `[{ key, k, n, is, than, rates, words, cards, forIs }]`, `words` two sentences
 * (`{cards}` in them stands for the cards that were shown). After a wrong guess
 * they compare the true type with the one that was named; after a right one, each
 * with the type it ruled out most. Where the hands fit another type as well as
 * the true one, what speaks for that one is named too (`forIs` false).
 */
export function cuesFor(table, sheet, ev, j) {
  const is = TYPES.indexOf(j.is), split = j.fair || j.lucky, rival = j.right ? (j.lucky ? TYPES.indexOf(j.best) : -1) : TYPES.indexOf(j.said);
  // Cards speak for a type by being weak or by being strong. Where neither says it
  // (a hand from the middle of a narrow range), they are not named.
  const sideOf = x => {
    const [weak, strong] = [x.weak, x.strong].map(part =>
      (Math.max(part[is], part[x.than]) < SEEN ? 0 : (log(part[is]) - log(part[x.than])) * Math.sign(x.tells)));
    return Math.max(weak, strong) < Math.log(APART) ? '' : weak >= strong ? 'weak' : 'strong';
  };
  // the two shares a cue names, or null where they do not show it
  const ratesOf = x => {
    const list = x.key === 'cards' ? x[sideOf(x)] : Math.abs(x.rate[is] - x.rate[x.than]) < POINTS ? null : x.rate;
    return list ? [list[is], list[x.than]] : null;
  };
  const scored = [...statements(table, sheet), ...shownStatements(table, sheet)].map(x => {
    if (rival >= 0) return { ...x, than: rival, tells: x.ll[is] - x.ll[rival] };
    // without this one: how much less sure would it be, and who would it be instead?
    const left = ev.ll.map((l, i) => l - x.ll[i]), grown = softmax(left).map((p, i) => (i === is ? -1 : p - ev.chance[i]));
    const than = grown.indexOf(Math.max(...grown));
    return { ...x, than, tells: Math.min(sureOf(ev.ll, is) - sureOf(left, is), x.ll[is] - x.ll[than]) };
  }).filter(ratesOf);
  const best = (list, most) => {
    const out = [];
    for (const x of list) if (out.length < most && !out.some(y => y.key === x.key)) out.push(x);
    return out.filter((x, i) => i < 2 || Math.abs(x.tells) >= THIRD * Math.abs(out[0].tells));
  };
  const other = split ? scored.filter(x => x.tells <= -TELLS).sort((a, b) => a.tells - b.tells) : [];
  const own = best(scored.filter(x => x.tells >= TELLS).sort((a, b) => b.tells - a.tells), other.length ? 2 : 3);
  return [...own, ...best(other, own.length > 1 ? 1 : 2)].sort((a, b) => Math.abs(b.tells) - Math.abs(a.tells)).map(x => {
    const [a, b] = [TYPES[is], TYPES[x.than]], forIs = x.tells > 0, rates = ratesOf(x), cue = { key: x.key, k: x.k, n: x.n, is: a, than: b, forIs, tells: x.tells, rates };
    const last = split ? ` That is more like ${say(forIs ? a : b)}.` : '';
    if (x.key !== 'cards') return { ...cue, words: `${x.words} ${Say(a)} ${x.does(pct(rates[0]))}, ${say(b)} ${pct(rates[1])}.${last}` };
    return { ...cue, cards: x.cards, words: `They ${x.did} with {cards}. Of the hands ${say(a)} ${x.does} with, ${pct(rates[0])} are that ${sideOf(x)}; of ${say(b)}’s, ${pct(rates[1])}.${last}` };
  });
}

/**
 * What to do against them: two or three lines from docs/player_types.md
 * (sections 3 and 4), with the type's own numbers in them.
 */
export function against(types, name) {
  const t = types.find(x => x.name === name), fish = 'Loose-passive fish';
  // what the plans for the others give up against this type, and what its plan gives up against them
  const plans = skip => TYPES.filter(p => p !== name && p !== skip).map(p => costOf(p, name)), own = skip => TYPES.filter(q => q !== name && q !== skip && q !== 'Nit').map(q => costOf(name, q));
  const span = list => `${Math.min(...list)} to ${Math.max(...list)}`;
  // Section 3, point 5: who folds to under half of the flop bets is a station, to over two thirds a folder. By type, not
  // by the file's number: that one is for today's bets, which are smaller than the study's (docs/bet_sizes.md).
  const flop = pct(t.folds[0]), station = `They fold to only ${flop} of flop bets: bet thinner for value and bluff less.`, folder = `They fold to ${flop} of flop bets: c-bet everything, and bet again when the turn misses them.`;
  const same = `Not sure? The plan against a fish gives up only ${costOf(fish, name)} bb/100 against ${say(name)}.`, limp = pct(1 - t.limped);
  return {
    Nit: ['Do not pay off their raises, which only ever come from premium hands.', folder, `Do not overlook a nit: playing one like anybody else gives up ${span(plans())} bb/100.`],
    'Tight-passive': [`Raise their limps. They limp about as often as they raise, and fold to a raise ${limp} of the time.`, same],
    TAG: [`3-bet them. They fold to a 3-bet ${pct(t.fold3)} of the time, more than any other type.`, same],
    [fish]: [`Raise their limps. They limp about twice as often as they raise, and fold to a raise ${limp} of the time.`, `This is also the plan for a player you are not sure about: against the other types in the middle it gives up ${Math.max(...own('Maniac'))} bb/100 at most.`],
    LAG: [`They raise with far more hands than a nit. Do not fold to them as you would to a nit: that gives up ${costOf('Nit', name)} bb/100.`, same],
    Whale: [`Raise their limps. They fold to a raise only ${limp} of the time and pay to see the flop with the rest.`, station, same],
    Maniac: [station, `Do not overlook a maniac: the plans for the other types give up ${span(plans('Nit'))} bb/100 against one, and the plan for a nit ${costOf('Nit', name)}.`, `Be sure before you play this way: against another type the plan for a maniac gives up ${span(own())} bb/100, and ${costOf(name, 'Nit')} against a nit.`],
  }[name];
}

// -------------------------------------------------------------- in words --

const num = x => String(Math.round(x * 10) / 10);
const limpers = l => (l === 1 ? 'a limper' : `${l} limpers`);
const step = (a, before, does, after = '') => ({ a, before, does, after });

// Every verb is the watched player's: "limps first in, then folds to CO's raise to 6".
function preWords(s, names) {
  const who = names[s.by], up = `${who}’s raise to ${num(s.to)}`;
  if (s.k === 'first') return s.a === 'limp' ? step('call', '', 'limps', ' first in') : step('raise', '', 'raises', ` first in to ${num(s.mine)}`);
  if (s.k === 'over' && s.a === 'limp') return step('call', '', 'limps', ` behind ${limpers(s.l)}`);
  if (s.k === 'option' && s.a === 'check') return step('check', '', 'checks', ` the big blind after ${limpers(s.l)}`);
  if (s.k === 'over' || s.k === 'option') return step('raise', '', 'raises', ` to ${num(s.mine)} over ${limpers(s.l)}`);
  const others = s.c ? ` and ${s.c === 1 ? 'a caller' : `${s.c} callers`}` : '';
  if (s.k === 'cold') return s.a === 'call' ? step('call', '', 'calls', ` ${up}`) : step('raise', '', '3-bets', ` to ${num(s.mine)} over ${up}${others}`);
  const limped = s.k === 'limped', to = limped ? up : `${who}’s re-raise to ${num(s.to)}`;
  if (s.a === 'raise') return step('raise', 'then ', limped ? 're-raises' : '4-bets', ` to ${num(s.mine)} over ${to}`);
  return s.a === 'fold' ? step('fold', 'then ', 'folds', ` to ${to}`) : step('call', 'then ', 'calls', ` ${to}`);
}

// `last`: what they did just before on this street, if anything.
function postWords(s, last) {
  const size = s.f >= 0 ? BETS[s.f][2] : '', what = s.all ? 'an all-in' : 'a raise', pot = size === 'the pot' && 'a pot-size bet';
  if (s.k !== 'facing') return s.a === 'check' ? step('check', '', 'checks') : s.jam ? step('jam', '', 'bets all-in') : step('bet', '', 'bets', ` ${size}`);
  // their bet was raised, or they had called and somebody behind them raised
  const before = !s.again ? '' : last?.a === 'call' ? `faces ${what} and ` : `is raised${s.all ? ' all-in' : ''} and `;
  const to = s.again ? '' : s.all ? what : pot || size || what, over = pot || (size ? `a bet of ${size}` : 'a raise');
  if (s.a === 'fold') return step('fold', before, 'folds', to && ` to ${to}`);
  if (s.a === 'call') return step('call', before, 'calls', to && ` ${to}`);
  if (s.jam) return step('jam', before, 'goes all-in', s.again ? '' : ` over ${over}`);
  return s.again ? step('raise', before, 're-raises') : step('raise', '', 'raises', size ? ` ${over}` : ' over a raise');
}

export const STREET = ['FLOP', 'TURN', 'RIVER'];

/**
 * What was seen of them in one hand: `[{ street, steps }]`, `street` '' before
 * the flop. A step is `{ a, before, does, after }`: `does` is the word for what
 * they did, `a` its kind (fold, check, call, bet, raise, jam) for the colour.
 * Everything that counts as evidence is in these words.
 */
export function handWords(hand, names) {
  const out = [{ street: '', steps: hand.pre.map(s => preWords(s, names)) }];
  for (let st = 0; st < 3; st++) {
    const steps = hand.post.filter(s => s.st === st).map((s, i, all) => postWords(s, all[i - 1]));
    if (steps.length) out.push({ street: STREET[st], steps });
  }
  if (hand.won) out.at(-1).steps.push(step('', 'everybody folds', ''));
  return out;
}

/** What the cards that were shown made: "top pair". */
export const madeWords = hand => {
  const { made } = classify(hand.board, ...hand.cards);
  return made === 'no_made' ? 'nothing' : MADE_LABELS[made].toLowerCase();
};

/** The hands folded at once, in words: "9 first in, 3 behind a limper, 5 to a raise". */
export const foldedWords = ({ first, over, cold }) =>
  [[first, 'first in'], [over, 'behind a limper'], [cold, 'to a raise']].filter(x => x[0]).map(([n, w]) => `${n} ${w}`).join(', ');

// --------------------------------------------------------------- the round --

/** Players in a round, and how many hands of each can be watched. */
export const PLAYERS_A_ROUND = 10;
export const WATCH = [[12, 'FEW', 'about half an hour'], [25, 'SOME', 'about an hour'], [60, 'MANY', 'more than two hours']];
export const WATCH_USUAL = 25;

/**
 * A round in numbers: `answers` are `judge`'s. `{ done, right, fair, small,
 * big, lost, mixed }`: `lost` in bb/100 on average, `mixed` the pairs of types
 * that were taken for each other, most often first.
 */
export function readsSum(answers) {
  const done = answers.length, count = test => answers.filter(test).length, by = new Map();
  for (const j of answers) {
    if (!(j.counted > 0)) continue;
    const pair = [j.is, j.said].sort((a, b) => TYPES.indexOf(a) - TYPES.indexOf(b)), x = by.get(pair.join()) || { pair, n: 0, lost: 0 };
    x.n++; x.lost += j.counted;
    by.set(pair.join(), x);
  }
  return {
    done, right: count(j => j.right), fair: count(j => j.fair), small: count(j => j.grade === 'sm'), big: count(j => j.grade === 'bg'),
    lost: done ? answers.reduce((a, j) => a + j.counted, 0) / done : 0, mixed: [...by.values()].sort((a, b) => b.n - a.n || b.lost - a.lost),
  };
}

/** Which types were mixed up, in a sentence: '' when none were. */
export function mixedWords({ mixed }) {
  const list = mixed.slice(0, 3).map(x => `${say(x.pair[0])} with ${say(x.pair[1])}${x.n > 1 ? ` ${times(x.n)}` : ''}`);
  if (mixed.length > 3) list.push('others');
  return list.length ? `You mixed up ${list.length > 1 ? `${list.slice(0, -1).join(', ')} and ${list.at(-1)}` : list[0]}.` : '';
}

/**
 * The line a round leaves in LATELY, in the shape of the other rounds
 * (`roundRecord` in practice_deck.js), so a page that does not know this kind
 * shows it right: players for hands, and the loss in bb a hand (bb/100 over 100).
 */
export function readsRecord(round, sum) {
  return {
    id: round.id, at: round.at, kind: 'reads', title: 'Read the player', board: [], who: '', watch: round.watch,
    hands: sum.done, right: sum.right, fair: sum.fair, small: sum.small, big: sum.big, lost: Math.round(sum.lost * sum.done * 10) / 1000, was: null,
  };
}

/** What a player cost on average (`readsSum`'s `lost`) as the page says it: whole bb/100, "<1" for less than one. */
export const wholeCost = lost => (lost > 0 ? Math.round(lost) || '<1' : 0);
/** The same from the line in LATELY. */
export const recordCost = rec => wholeCost(Math.round(100 * rec.lost) / rec.hands);
