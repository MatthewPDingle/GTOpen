// Browse's WHY view: the reasons behind a bet or a raise.
//
// The server splits what the bet gains over the check, hand by hand, by what
// the other player holds and how they answer (POST /api/why,
// crates/solver/src/reasons.rs). The split is exact: the parts of a hand add
// up to the difference between its two EVs in Browse. This file turns those
// numbers into what the page shows: the reason colours of a grid cell, one
// line per kind of hand, and the words. No DOM here; tools/test_why.mjs.

import { rank, suit, RANKS, SUITS, SUIT_GLYPH } from './cards.js';

/** What a bet can gain, in the order the bars draw them (red is never next
 *  to orange: side by side those two are hard to tell apart for some eyes). */
export const GAINS = ['value', 'bluff', 'denial', 'draw'];
/** What a bet can cost. */
export const COSTS = ['lost', 'pays', 'bloat', 'raised'];

export const WHY_COLORS = { value: '#c24345', bluff: '#7a5cc9', denial: '#b8691f', draw: '#1e96a6' };
/** The part of a hand that does not bet, and a bet whose reasons are not in yet. */
export const WHY_REST = '#262d27';
export const WHY_PENDING = '#555555';
export const WHY_COST = '#5a5a5a';

/** The names of the parts. 'draw' is every gain from a better hand that stays
 *  in: a draw's bigger pot or a made hand's cheaper price, so its name goes
 *  by the hand (partLabel); this one is for where hands of both sorts are
 *  added up. */
export const PART_LABELS = {
  value: 'Value', bluff: 'Bluff', denial: 'Equity denial', draw: 'Draw / block',
  lost: 'Loses action', pays: 'Pays off', bloat: 'Bigger pot', raised: 'Gets raised',
};
/** The key under the grid. */
export const GAIN_NOTES = {
  value: 'worse hands put money in',
  bluff: 'better hands fold',
  denial: 'worse hands fold, no free card',
  draw: 'better hands call, and it still does better than checking',
};

/** Kinds of hand, in the order the story lists them: [key, row title, name
 *  inside a sentence]. The keys are classify.js's, with draws for hands that
 *  have nothing else. A hand's index here is the label sent to the server. */
export const GROUPS = [
  ['sf', 'Straight flushes', 'straight flushes'],
  ['quads', 'Quads', 'quads'],
  ['boat', 'Full houses', 'full houses'],
  ['flush', 'Flushes', 'flushes'],
  ['straight', 'Straights', 'straights'],
  ['set', 'Sets', 'sets'],
  ['trips', 'Trips', 'trips'],
  ['two_pair', 'Two pair', 'two pair'],
  ['overpair', 'Overpairs', 'overpairs'],
  ['top_pair', 'Top pair', 'top pair'],
  ['second_pair', 'Second pair', 'second pair'],
  ['third_pair', 'Third pair', 'third pair'],
  ['weak_pair', 'Weak pairs', 'weak pairs'],
  ['underpair', 'Underpairs', 'underpairs'],
  ['combo', 'Combo draws', 'combo draws'],
  ['fd', 'Flush draws', 'flush draws'],
  ['oesd', 'Open-enders', 'open-enders'],
  ['gutshot', 'Gutshots', 'gutshots'],
  ['ace_high', 'Ace high', 'ace high'],
  ['king_high', 'King high', 'king high'],
  ['no_made', 'No made hand', 'air'],
];
const GROUP_INDEX = new Map(GROUPS.map((g, i) => [g[0], i]));
const NOTHING = new Set(['ace_high', 'king_high', 'no_made']);
const REAL_DRAW = { combo: 'combo', nut_fd: 'fd', fd: 'fd', oesd: 'oesd', gutshot: 'gutshot' };
const DRAWS = new Set(Object.values(REAL_DRAW));

/** A GROUPS index as one of three sorts of hand: 'made' (a pair or better),
 *  'draw', or 'nothing'; null when the index is no group (hands of several
 *  groups taken together). */
export function sortOf(g) {
  const key = GROUPS[g]?.[0];
  if (!key) return null;
  return NOTHING.has(key) ? 'nothing' : DRAWS.has(key) ? 'draw' : 'made';
}

/** The sort of a hand whose combos fall in several groups (KQs with one
 *  flush draw among its king highs): theirs when they agree, 'nothing' when
 *  none of them is a made hand, null when made and unmade hands are mixed. */
export function sortOfGroups(groups) {
  const sorts = new Set([...groups].map(sortOf));
  if (sorts.size === 1) return [...sorts][0];
  return sorts.has('made') || sorts.has(null) ? null : 'nothing';
}

/** A part's name for a hand of group `own`. A better hand calls and the bet
 *  still does better than a check: for a made hand that is a block bet's
 *  cheaper price, for a hand that is still drawing a bigger pot for when it
 *  hits; on the river nothing is left to draw to. */
// PROTOTYPE (WHY for every action): which action is explained.
//   bet    a bet or raise, compared with the check or call (as shipped)
//   call   a call, compared with the fold
//   check  a check, compared with the bet (the bet's split, turned round)
//   fold   a fold, compared with the call (the call's split, turned round)
let MODE = 'bet';
export function setMode(m) { MODE = m || 'bet'; }
let NOUN = 'bet';
/** The loud action in the turned-round words: 'bet', 'raise', 'bigger bet'. */
export function setNoun(n) { NOUN = n || 'bet'; }
export function getMode() { return MODE; }
const MODE_LABELS = {
  call: { value: 'Ahead', draw: 'Catches up', pays: 'Loses', bloat: 'Loses later' },
  check: { value: 'Pot control', denial: 'Keeps them in', bluff: 'Avoids a raise', draw: 'Small pot',
    pays: 'Misses value', lost: 'Free card', raised: 'Misses a bluff', bloat: 'Smaller pot' },
  fold: { value: 'Behind', draw: 'Loses later', pays: 'Gives up', bloat: 'Gives up' },
};
const MODE_NOTES = {
  call: { value: 'beats hands that bet', draw: 'behind now, wins often enough later' },
  check: { value: 'a bet is called by better hands', denial: 'worse hands pay more after a check',
    bluff: 'a bet gets raised', draw: 'a bet builds a pot it loses later' },
  fold: { value: 'a call loses to better hands', draw: 'ahead now, a call loses later' },
};
/** The key under the grid for a gain, in the mode's words ('' : not used in this mode). */
export function gainNote(part, river) {
  if (MODE !== 'bet') return MODE_NOTES[MODE][part] || '';
  return river && part === 'denial' ? 'worse hands fold before they can bluff' : GAIN_NOTES[part];
}
/** A split turned round: what the quiet action gains is what the loud one costs. */
const TURN = { value: 'pays', denial: 'lost', bluff: 'raised', draw: 'bloat', pays: 'value', lost: 'denial', raised: 'bluff', bloat: 'draw' };
export function partLabel(part, { river = false, own = null, sort = sortOf(own) } = {}) {
  if (MODE !== 'bet') return MODE_LABELS[MODE][part] || PART_LABELS[part];
  if (part !== 'draw') return PART_LABELS[part];
  if (river) return 'Block';
  return sort === 'made' ? 'Block' : sort ? 'Draw' : PART_LABELS.draw;
}

/** The story group of a classified hand ({made, draw} from classify.js), as
 *  an index into GROUPS: its made hand, or its draw when it has nothing else. */
export function storyGroup(cat) {
  const draw = REAL_DRAW[cat?.draw];
  const key = NOTHING.has(cat?.made) && draw ? draw : cat?.made;
  return GROUP_INDEX.get(key) ?? GROUP_INDEX.get('no_made');
}

/** The same group as a filter key ('kind:set'): the WHY tab's rows filter
 *  the grid by it, beside the FILTERS tab's own keys. */
export function kindKey(cat) {
  return 'kind:' + GROUPS[storyGroup(cat)][0];
}

/** 'AKs', 'T9o', 'QQ' for two cards. */
export function classLabel(c1, c2) {
  const [hi, lo] = rank(c1) >= rank(c2) ? [c1, c2] : [c2, c1];
  const name = RANKS[rank(hi)] + RANKS[rank(lo)];
  return rank(hi) === rank(lo) ? name : name + (suit(hi) === suit(lo) ? 's' : 'o');
}

/** The server's reply, with every part under its name. Hands nothing can be
 *  said about (no holding of the other player goes with them) have no parts. */
export function readWhy(reply, turned = false) {
  const names = reply?.parts || [];
  const hands = (reply?.hands || []).map(h => {
    const out = {
      combo: h.combo, c1: h.c1, c2: h.c2, reach: h.reach || 0,
      bet: (turned ? h.base_freq : h.freq) || 0, base: (turned ? h.freq : h.base_freq) || 0,
      gain: h.gain == null ? null : turned ? -h.gain : h.gain, parts: null, who: null,
    };
    if (Array.isArray(h.parts)) {
      out.parts = {}; out.who = {};
      names.forEach((n, k) => {
        if (turned) {
          out.parts[TURN[n]] = -(h.parts[k] || 0);
          out.who[TURN[n]] = (h.who?.[k] || []).map(([g, x]) => [g, -x]);
          return;
        }
        out.parts[n] = h.parts[k] || 0;
        out.who[n] = h.who?.[k] || [];
      });
      for (const n of [...GAINS, ...COSTS]) { out.parts[n] ??= 0; out.who[n] ??= []; }
    }
    return out;
  });
  return {
    hands, river: !!reply?.river, target: reply?.target, base: reply?.base,
    actions: reply?.actions || [], pieces: reply?.pieces || 0,
    // how much of the range takes each of the two actions, and whether the
    // line after it is played enough to be solved (an older server does not
    // say: nothing is marked then)
    baseShare: (turned ? reply?.target_share : reply?.base_share) ?? null, targetShare: (turned ? reply?.base_share : reply?.target_share) ?? null,
    baseSolved: reply?.base_solved !== false, targetSolved: reply?.target_solved !== false,
    // the numbers were worked out on the side, with a hardly played action
    // played (the server's private copy); the frequencies are the solve's own
    aside: !!reply?.aside,
  };
}

/** How much each hand counts when several are read as one: by how often it
 *  bets, or as it comes when the hands hardly ever bet. */
function weighing(hands) {
  const live = hands.filter(h => h.parts && h.reach > 1e-9);
  let reach = 0, betting = 0;
  for (const h of live) { reach += h.reach; betting += h.reach * h.bet; }
  const bet = reach > 0 ? betting / reach : 0;
  const weight = bet > 0.005 ? h => h.reach * h.bet : h => h.reach;
  return { live, reach, bet, weight };
}

/** Several hands as one: how often they bet, and the average split of the
 *  hands that do (weighted by how often each bets). Hands that hardly ever
 *  bet are averaged as they come, so their costs can still be read. */
export function combine(hands) {
  const { live, reach, bet, weight } = weighing(hands);
  const total = live.reduce((s, h) => s + weight(h), 0);
  const parts = {}, who = {};
  for (const n of [...GAINS, ...COSTS]) { parts[n] = 0; who[n] = new Map(); }
  if (total > 0) {
    for (const h of live) {
      const w = weight(h) / total;
      for (const n of [...GAINS, ...COSTS]) {
        parts[n] += w * h.parts[n];
        for (const [g, x] of h.who[n]) who[n].set(g, (who[n].get(g) || 0) + w * x);
      }
    }
  }
  return { combos: reach, bet, parts, who, any: total > 0 };
}

/** Share of the gain each reason brings (they sum to 1, or all 0). */
export function sharesOf(parts) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, parts[n]), 0);
  const out = {};
  for (const n of GAINS) out[n] = pos > 1e-9 ? Math.max(0, parts[n]) / pos : 0;
  return out;
}

/** The reason that brings the most, or null when the bet gains nothing. */
export function mainOf(parts) {
  let best = null;
  for (const n of GAINS) if (parts[n] > 1e-9 && (best === null || parts[n] > parts[best])) best = n;
  return best;
}

/** The kinds of bet a hand can be making. */
export const BET_TYPES = ['value', 'denial', 'bluff', 'semi', 'block'];
/** Under this share of the gains a second reason is not named in the type. */
const SECOND = 0.3;

/** What kind of bet this is, read off where its gain comes from and what the
 *  hand is (`own`: its group): { main, second }, each one of BET_TYPES
 *  (`second` null unless a second reason brings at least 30% of the gain);
 *  null when the bet gains nothing.
 *    value      worse hands call
 *    denial     worse hands fold instead of seeing a free card
 *    bluff      better hands fold, and that is all there is
 *    semi       better hands fold, and when they do not the hand can still
 *               get there (a draw, or a hand with no pair that gets enough
 *               of its gain from calls)
 *    block      a made hand that better hands call, for less than a check
 *               would cost it */
export function betType(parts, { river = false, own = null, sort = sortOf(own) } = {}) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, parts[n]), 0);
  if (!(pos > 1e-9)) return null;
  const typeOf = n => {
    // a made hand that folds out better ones is a bluff; what it gains when
    // called is a block's cheaper price, not a draw getting there
    if (n === 'bluff') return !river && (sort === 'draw' || (sort !== 'made' && parts.draw >= 0.25 * pos)) ? 'semi' : 'bluff';
    if (n === 'draw') return river || sort === 'made' ? 'block' : 'semi';
    return n;
  };
  const order = GAINS.filter(n => parts[n] > 1e-9).sort((a, b) => parts[b] - parts[a]);
  if (MODE === 'call') {
    const lose = -Math.min(0, parts.pays);
    if (order[0] === 'value') return { main: lose >= 0.3 * pos ? 'catch' : 'valuecall', second: null };
    return { main: sort === 'draw' ? 'drawcall' : sort === 'made' ? 'improve' : 'float', second: null };
  }
  if (MODE === 'check') return { main: { value: 'control', denial: 'trap', bluff: 'noraise', draw: 'control' }[order[0]], second: null };
  if (MODE === 'fold') return null;
  const main = typeOf(order[0]);
  const next = order.slice(1).find(n => parts[n] >= SECOND * pos && typeOf(n) !== main);
  return { main, second: next ? typeOf(next) : null };
}

/** A bet type in words: "Value bet", "Semi-bluff", "Value bet and equity
 *  denial". `verbs`: verbsOf() of the two actions. */
export function typeLabel(type, verbs) {
  if (!type) return '';
  const act = verbs?.act || 'bet';
  if (MODE !== 'bet') {
    return { catch: 'Bluff-catcher', valuecall: 'Value call', drawcall: 'Draw', improve: 'Call to improve', float: 'Float',
      control: 'Pot control', trap: 'Trap', noraise: 'Avoids a raise' }[type.main] || '';
  }
  const first = { value: `Value ${act}`, denial: 'Equity denial', bluff: 'Bluff', semi: 'Semi-bluff', block: `Block ${act}` };
  const then = { value: 'value', denial: 'equity denial', bluff: 'bluff', semi: 'semi-bluff', block: 'block' };
  return type.second ? `${first[type.main]} and ${then[type.second]}` : first[type.main];
}

/** Whether the hands named in a part are better or weaker than the hero's
 *  own, for when they are the same kind ("top pair called by weaker top pair"). */
const SAME_KIND = {
  value: 'weaker', denial: 'weaker', lost: 'weaker', bloat: 'weaker',
  bluff: 'better', pays: 'better', draw: 'better',
};

/** The kinds of hand a part mostly comes from, biggest first: up to `n`,
 *  leaving out those under 15% of it. `own`: the hero's own group index. */
export function whoNames(who, part, { n = 2, own = null } = {}) {
  const rows = [...(who[part] || [])].filter(([, x]) => Math.abs(x) > 1e-9)
    .sort((a, b) => Math.abs(b[1]) - Math.abs(a[1]));
  if (!rows.length) return [];
  const total = rows.reduce((s, [, x]) => s + Math.abs(x), 0);
  const top = rows.slice(0, n).filter(([, x], k) => k === 0 || Math.abs(x) / total >= 0.15);
  return top.map(([g]) => {
    const name = GROUPS[g]?.[2] || 'other hands';
    const side = g === own ? SAME_KIND[MODE === 'check' || MODE === 'fold' ? TURN[part] : part] : null;
    return side ? `${side} ${name}` : name;
  });
}

export function listOf(words) {
  if (words.length <= 1) return words[0] || 'the range';
  return `${words.slice(0, -1).join(', ')} and ${words[words.length - 1]}`;
}

/** One part in words. `base`: 'check' or 'call', what the bet is compared
 *  with; `own`: the hand's own group, which names the 'draw' part (partLabel). */
export function partText(part, names, { base = 'check', river = false, own = null, sort = sortOf(own) } = {}) {
  const w = listOf(names);
  if (MODE === 'call') {
    switch (part) {
      case 'value': return `beats ${w}`;
      case 'draw': return `behind ${w} now, wins often enough later`;
      case 'pays': return `loses to ${w}`;
      case 'bloat': return `ahead of ${w} now, loses to them later`;
      default: return '';
    }
  }
  if (MODE === 'fold') {
    switch (part) {
      case 'value': return `a call loses to ${w}`;
      case 'draw': return `ahead of ${w} now, a call loses to them later`;
      case 'pays': return `a call beats ${w}`;
      case 'bloat': return `a call catches up against ${w}`;
      default: return '';
    }
  }
  if (MODE === 'check') {
    switch (part) {
      case 'value': return `a ${NOUN} is called by better: ${w}`;
      case 'denial': return `${w} fold to a ${NOUN} and pay more after a check`;
      case 'bluff': return `a ${NOUN} is raised by ${w}`;
      case 'draw': return `a ${NOUN} is called by ${w}, and the bigger pot costs it later`;
      case 'pays': return `a ${NOUN} is called by ${w}`;
      case 'lost': return river ? `a ${NOUN} folds out ${w} before they can bluff` : `a ${NOUN} folds out ${w} before a free card`;
      case 'raised': return `a ${NOUN} folds out ${w}`;
      case 'bloat': return `a ${NOUN} is called by ${w}, and still does better`;
      default: return '';
    }
  }
  switch (part) {
    case 'value': return `called by ${w}`;
    case 'bluff': return `folds out ${w}`;
    case 'denial': return river ? `folds out ${w} before they can bluff` : `folds out ${w} before a free card`;
    case 'draw': {
      const label = partLabel(part, { river, sort });
      if (label === 'Block') return `called by ${w}, and still loses less than after a ${base}`;
      if (label === 'Draw') return `called by ${w}, with a bigger pot for when it hits`;
      return `called by ${w}, and still does better than after a ${base}`;
    }
    case 'lost': return `folds out ${w}, which pay more after a ${base}`;
    case 'pays': return `called by better: ${w}`;
    case 'bloat': return `called by ${w}, and the bigger pot costs it later`;
    case 'raised': return `raised by ${w}`;
    default: return '';
  }
}

/** The line for a group of hands: its one or two main reasons and its biggest
 *  cost (null when the cost is small beside the gain). */
export function storyOf(agg, opts = {}) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, agg.parts[n]), 0);
  const gains = GAINS.filter(n => agg.parts[n] > 1e-9 && agg.parts[n] >= 0.3 * pos)
    .sort((a, b) => agg.parts[b] - agg.parts[a]).slice(0, 2)
    .map(part => ({ part, text: partText(part, whoNames(agg.who, part, opts), opts) }));
  let worst = null;
  for (const n of COSTS) if (agg.parts[n] < -1e-9 && (worst === null || agg.parts[n] < agg.parts[worst])) worst = n;
  const cost = worst && -agg.parts[worst] >= 0.1 * Math.max(pos, 1e-9)
    ? { part: worst, text: partText(worst, whoNames(agg.who, worst, opts), opts) } : null;
  return { gains, cost };
}

/** Under this many combos a kind of hand gets no line: too few to say much. */
export const MIN_COMBOS = 2;
/** Betting less often than this, a kind of hand "mostly checks". */
export const QUIET = 0.1;

/** One line per kind of hand. `groupOf(hand, index)`: the hand's own group. */
export function handTypeRows(hands, groupOf, opts = {}) {
  const by = new Map();
  hands.forEach((h, i) => {
    if (!h.parts || h.reach <= 1e-9) return;
    const g = groupOf(h, i);
    if (!by.has(g)) by.set(g, []);
    by.get(g).push(h);
  });
  const rows = [];
  GROUPS.forEach(([key, title], g) => {
    const hs = by.get(g);
    if (!hs) return;
    const agg = combine(hs);
    if (agg.combos < MIN_COMBOS) return;
    // the hand classes that make up most of the group
    const cls = new Map();
    for (const h of hs) { const c = classLabel(h.c1, h.c2); cls.set(c, (cls.get(c) || 0) + h.reach); }
    const examples = [...cls].sort((a, b) => b[1] - a[1]).slice(0, 3).map(c => c[0]);
    const quiet = agg.bet < QUIET;
    rows.push({
      key, title, examples, combos: agg.combos, bet: agg.bet, quiet, own: g,
      shares: sharesOf(agg.parts), main: mainOf(agg.parts), parts: agg.parts,
      // the kind of bet these hands make (none for hands that hardly make it)
      type: quiet ? null : betType(agg.parts, { ...opts, own: g }),
      ...storyOf(agg, { ...opts, own: g }),
    });
  });
  return rows;
}

/** All the bets of the range together: where the gain comes from. */
export function rangeStory(hands) {
  const agg = combine(hands);
  const shares = sharesOf(agg.parts);
  return { bet: agg.bet, shares, order: [...GAINS].sort((a, b) => shares[b] - shares[a]), any: agg.any && agg.bet > 0.005 };
}

/** A grid cell (the combos of one hand the grid shows): how much of it bets,
 *  the reasons' shares of that, and the main one. */
export function cellStory(hands) {
  const agg = combine(hands);
  return { ...agg, shares: sharesOf(agg.parts), main: mainOf(agg.parts) };
}

/** The rows of the one-hand popup: gains first, then costs, biggest first;
 *  parts too small to matter are left out. `opts.hands`: the combos `agg` was
 *  made of; a row that is true of only some of them then says which (`only`,
 *  see partCombos). */
export function popRows(agg, opts = {}) {
  const all = [...GAINS, ...COSTS];
  const max = Math.max(...all.map(n => Math.abs(agg.parts[n])), 0);
  if (!(max > 1e-6)) return [];
  return all.filter(n => Math.abs(agg.parts[n]) >= Math.max(0.005, 0.04 * max))
    .sort((a, b) => (agg.parts[b] > 0) - (agg.parts[a] > 0) || Math.abs(agg.parts[b]) - Math.abs(agg.parts[a]))
    .map(part => ({
      part, label: partLabel(part, opts), amount: agg.parts[part], width: Math.abs(agg.parts[part]) / max,
      text: partText(part, whoNames(agg.who, part, { ...opts, n: 3 }), opts),
      only: opts.hands ? partCombos(opts.hands, part) : null,
    }));
}

/** A combo has a reason when it brings at least this much of what the combo
 *  with the most of it brings. */
const HAS_PART = 0.25;
/** The other combos may bring this share of a reason at most, for it to be
 *  called the reason of some combos only. */
const STRAY = 0.1;

/** The combos of a hand that count in its popup, with their weights: a combo
 *  that hardly gets here, or hardly bets beside the others, is no part of
 *  what the popup says about the hand. */
function countedCombos(hands) {
  const { live, weight } = weighing(hands);
  const max = Math.max(...live.map(weight), 0);
  return { combos: live.filter(h => weight(h) > 0.02 * max), weight };
}

/** Some of a hand's combos (`some`, out of `all`) in the shortest way that
 *  names them: one or two by name, else by the suit or the card they all
 *  hold (or all lack) and no other combo does, else as a count.
 *  { kind: 'combos' | 'suit' | 'card' | 'count', n, of, ... }; null when
 *  `some` is none or all of them. Words: subsetWords. */
export function comboSubset(some, all) {
  const n = some.length, of = all.length;
  if (!n || n >= of) return null;
  if (n <= 2) return { kind: 'combos', hands: some, n, of };
  const inside = new Set(some);
  const exactly = test => all.every(h => test(h) === inside.has(h));
  const holdsSuit = s => h => suit(h.c1) === s || suit(h.c2) === s;
  const holdsCard = c => h => h.c1 === c || h.c2 === c;
  const suits = [...new Set(all.flatMap(h => [suit(h.c1), suit(h.c2)]))];
  const cards = [...new Set(all.flatMap(h => [h.c1, h.c2]))];
  for (const s of suits) if (exactly(holdsSuit(s))) return { kind: 'suit', suit: s, without: false, n, of };
  for (const c of cards) if (exactly(holdsCard(c))) return { kind: 'card', card: c, without: false, n, of };
  for (const s of suits) if (exactly(h => !holdsSuit(s)(h))) return { kind: 'suit', suit: s, without: true, n, of };
  for (const c of cards) if (exactly(h => !holdsCard(c)(h))) return { kind: 'card', card: c, without: true, n, of };
  return { kind: 'count', n, of };
}

/** A comboSubset in words: "Q♠8♠", "Q♠8♠ and Q♥8♥", "with a ♠", "without
 *  the A♠", "3 of 12 combos". `card(c)` and `suitMark(s)` write a card and a
 *  suit (the page passes its own, in the suit colours). */
export function subsetWords(sub, { card = c => RANKS[rank(c)] + SUIT_GLYPH[SUITS[suit(c)]], suitMark = s => SUIT_GLYPH[SUITS[s]] } = {}) {
  if (!sub) return '';
  switch (sub.kind) {
    case 'combos': return sub.hands.map(h => card(h.c1) + card(h.c2)).join(' and ');
    case 'suit': return `${sub.without ? 'without' : 'with'} a ${suitMark(sub.suit)}`;
    case 'card': return `${sub.without ? 'without' : 'with'} the ${card(sub.card)}`;
    default: return `${sub.n} of ${sub.of} combos`;
  }
}

/** The combos one part of a hand's split comes from, when that is half of
 *  the hand's combos or fewer (Q8s on a spade flop: only Q♠8♠, the flush, is
 *  called by worse). Without this the popup's words read as true of the whole
 *  hand. A comboSubset, or null when the part is most combos' or is spread
 *  over them. */
export function partCombos(hands, part) {
  const { combos, weight } = countedCombos(hands);
  if (combos.length < 2) return null;
  const sign = Math.sign(combos.reduce((s, h) => s + weight(h) * h.parts[part], 0));
  if (!sign) return null;
  const own = h => Math.max(0, sign * h.parts[part]);
  const max = Math.max(...combos.map(own));
  if (!(max > 1e-9)) return null;
  const some = combos.filter(h => own(h) >= HAS_PART * max);
  if (some.length * 2 > combos.length) return null;
  const sum = hs => hs.reduce((s, h) => s + weight(h) * own(h), 0);
  if (sum(some) < (1 - STRAY) * sum(combos)) return null;
  return comboSubset(some, combos);
}

/** The kinds of bet the combos of one hand make, when they do not all make
 *  the same: { main, others }, each { type, hands }, the kind most of the
 *  betting is first and the `others` also say which combos they are (`sub`,
 *  a comboSubset). Null when the combos agree (the hand's own type then says
 *  it all). Two combos that mix the same two reasons the other way round
 *  ("value and bluff", "bluff and value") count as agreeing.
 *  `opts.ownOf(hand)`: the combo's own group. */
export function comboKinds(hands, opts = {}) {
  const live = hands.filter(h => h.parts && h.reach > 1e-9);
  const most = Math.max(...live.map(h => h.reach), 0);
  const groupOf = h => (opts.ownOf ? opts.ownOf(h) : null);
  const bets = live.filter(h => h.bet > MIXES && h.reach >= 0.01 * most)
    .map(h => ({ hand: h, type: betType(h.parts, { river: opts.river, own: groupOf(h) }) })).filter(c => c.type);
  if (bets.length < 2) return null;
  const by = new Map();
  for (const c of bets) { if (!by.has(c.type.main)) by.set(c.type.main, []); by.get(c.type.main).push(c); }
  const size = cs => cs.reduce((s, c) => s + c.hand.reach * c.hand.bet, 0);
  const groups = [...by.values()].sort((a, b) => size(b) - size(a));
  const first = groups[0];
  const rest = groups.slice(1).filter(g => {
    const same = g.every(c => c.type.second === first[0].type.main) && first.every(c => c.type.second === g[0].type.main);
    if (same) first.push(...g);
    return !same;
  });
  if (!rest.length) return null;
  const all = bets.map(c => c.hand);
  const kind = cs => {
    const hs = cs.map(c => c.hand);
    const sort = opts.ownOf ? sortOfGroups(new Set(hs.map(groupOf))) : null;
    return { hands: hs, type: betType(combine(hs).parts, { river: opts.river, sort }), sub: comboSubset(hs, all) };
  };
  return { main: kind(first), others: rest.map(kind) };
}

/** How much of the range must take an action for the play after it to count
 *  as solved (PLAYED in crates/solver/src/reasons.rs: keep the two the same). */
export const PLAYED = 0.05;
/** Of the actions `which` (indexes into each hand's strategy), the ones the
 *  range takes less than PLAYED of the time: nobody was trained on the play
 *  after them, so the server works that play out on the side before it
 *  splits (crates/server/src/why.rs).
 *  `hands`: the acting player's hands of /api/node ({reach, strategy}). */
export function rareLines(hands, which) {
  const out = [];
  for (const action of [...new Set(which)]) {
    if (!(action >= 0)) continue;
    let all = 0, takes = 0;
    for (const h of hands || []) {
      if (!h?.strategy || !(h.reach > 0)) continue;
      all += h.reach;
      takes += h.reach * (h.strategy[action] || 0);
    }
    const share = all > 0 ? takes / all : 0;
    if (share < PLAYED) out.push({ action, share });
  }
  return out;
}

/** "only 0.3% of the time", "almost never". */
export function howRarely(share) {
  if (!(share >= 0.0005)) return 'almost never';
  return `only ${(share * 100).toFixed(share < 0.00995 ? 1 : 0)}% of the time`;
}

/** What WHY says while the server first works out a line the range hardly
 *  ever plays (`rare`: rareLines() of the base and the target, `base`: the
 *  base action's index). The solve never needed that line, so the server
 *  learns it on a private copy; nothing of the solve itself changes.
 *  `text`: what is going on; `tip`: why, for the "?" beside it. */
export function sideNote(rare, base, who, verbs) {
  if (!rare?.length) return null;
  const first = rare.find(r => r.action === base) || rare[0];
  const isBase = first.action === base;
  const does = isBase ? `${verbs.base}s` : `${verbs.does} this size`;
  const thing = isBase ? `a ${verbs.base}` : `this ${verbs.act}`;
  return {
    text: `${who} ${does} ${howRarely(first.share)} here, so first working out what ${thing} would earn`,
    tip: `The solve never had to learn the play after ${thing} here, because ${who} hardly ever makes it. ` +
      `Without that play the reasons would be guesses, so WHY works it out on the side first. ` +
      `Your solve and its strategy stay exactly as they are. This takes about as long as a short solve, ` +
      `once per decision.`,
  };
}

/** A split in three numbers: everything the bet gains, everything it costs
 *  (negative), and what is left, which is the bet's EV minus the check's. */
export function netOf(parts) {
  const gains = GAINS.reduce((s, n) => s + Math.max(0, parts[n] || 0), 0);
  const costs = COSTS.reduce((s, n) => s + Math.min(0, parts[n] || 0), 0);
  const net = [...GAINS, ...COSTS].reduce((s, n) => s + (parts[n] || 0), 0);
  return { gains, costs, net };
}

/** One entry per combo of a grid cell, each with its own split: nothing is
 *  averaged over the combos. `width` scales a combo's gains bar against the
 *  biggest gain or cost among them; `rows` are the combo's own popup rows
 *  (`opts.ownOf(hand)`: the combo's own group, for the words). Combos nothing
 *  can be said about are left out. */
export function comboStories(hands, opts = {}) {
  const live = hands.filter(h => h.parts);
  const all = live.map(h => ({ hand: h, bet: h.bet, ...netOf(h.parts) }));
  const max = Math.max(...all.map(c => Math.max(c.gains, -c.costs)), 0);
  return all.map(c => {
    const agg = cellStory([c.hand]);
    const own = opts.ownOf ? opts.ownOf(c.hand) : null;
    return {
      ...c, shares: agg.shares, main: agg.main,
      width: max > 1e-9 ? c.gains / max : 0,
      // the kind of bet the combo makes, when it makes it at all
      type: c.bet > MIXES ? betType(agg.parts, { ...opts, own }) : null,
      rows: popRows(agg, { ...opts, own }),
    };
  });
}

/** The words for the two actions compared. `target`, `base`: their action
 *  views ({label, kind}). */
export function verbsOf(target, base) {
  const raise = target?.kind === 'raise';
  const allIn = /^all-?in/i.test(target?.label || '');
  const amount = (/^(?:Bet|Raise)\s+([\d.,]+)/i.exec(target?.label || '') || [])[1];
  const call = base?.kind === 'call';
  if (MODE === 'call') {
    return { act: 'call', does: 'calls', doing: 'calling', head: 'calls', count: 'CALLS', base: 'fold', basing: 'folding',
      rest: 'folds', quiet: 'Mostly folds.', restKey: 'folds or raises' };
  }
  if (MODE === 'fold') {
    return { act: 'fold', does: 'folds', doing: 'folding', head: 'folds', count: 'FOLDS', base: 'call', basing: 'calling',
      rest: 'calls', quiet: 'Hardly ever folds.', restKey: 'calls or raises' };
  }
  if (MODE === 'check') {
    const amount = (/^(?:Bet|Raise)\s+([\d.,]+)/i.exec(target?.label || '') || [])[1];
    return { act: 'check', does: 'checks', doing: 'checking', head: 'checks', count: 'CHECKS', base: 'bet',
      basing: `betting${amount ? ` ${amount}` : ''}`, rest: 'bets', quiet: 'Hardly ever checks.', restKey: 'bets' };
  }
  return {
    act: raise ? 'raise' : 'bet',                    // "bet − check"
    does: raise ? 'raises' : 'bets',                 // "KK bets 63%"
    doing: raise ? 'raising' : 'betting',
    head: allIn ? 'goes all-in' : `${raise ? 'raises' : 'bets'}${amount ? ` ${amount}` : ''}`,
    count: raise ? 'RAISES' : 'BETS',
    base: call ? 'call' : 'check',
    basing: call ? 'calling' : 'checking',
    rest: call ? 'does not raise' : 'checks',
    quiet: call ? 'Rarely raises.' : 'Mostly checks.',
    restKey: call ? 'calls or folds' : 'checks',
  };
}

/** A hand that takes an action more often than this and less often than
 *  1 - this does both. */
export const MIXES = 0.03;

/** The last line of the one-hand popup: how the gains and costs net out.
 *  `verbs.other`: the other player's name. A hand that does both earns the
 *  same either way; how often it bets is what balance decides. */
export function popFoot(agg, hand, verbs) {
  const gain = GAINS.reduce((s, n) => s + Math.max(0, agg.parts[n]), 0);
  const net = [...GAINS, ...COSTS].reduce((s, n) => s + agg.parts[n], 0);
  if (Math.abs(net) <= Math.max(0.01, 0.06 * gain)) {
    return agg.bet > MIXES && agg.bet < 1 - MIXES
      ? `${verbs.doing[0].toUpperCase()}${verbs.doing.slice(1)} and ${verbs.basing} earn ${hand} the same, so it does both. ` +
        `Balance sets how often: it ${verbs.does} just often enough that ${verbs.other || 'the other player'} cannot gain by answering differently.`
      : `${verbs.doing[0].toUpperCase()}${verbs.doing.slice(1)} and ${verbs.basing} earn ${hand} about the same.`;
  }
  if (net > 0) {
    return agg.bet >= 1 - MIXES ? `The gains are bigger than the costs, so ${hand} always ${verbs.does}.`
      : `For the ${hand} combos that do it, the gains are bigger than the costs.`;
  }
  return `The costs are bigger than the gains, so ${hand} ${verbs.rest}.`;
}

/** At least this much of the range betting, with a check to compare with, is
 *  a range bet. */
export const RANGE_BET = 0.95;

/** A range bet in numbers: the range hardly ever checks (`baseShare`: how
 *  often it does), and of its hands (by weight) how many earn more by the
 *  bet than by the check, how many about the same (within `eps`, in EV
 *  units) and how many less. Null when the range checks often enough, or
 *  the bet is compared with a call. */
export function rangeBet(hands, baseShare, verbs, eps = 0.01) {
  if (verbs?.base !== 'check' || !(baseShare != null && baseShare <= 1 - RANGE_BET)) return null;
  let all = 0, more = 0, less = 0;
  for (const h of hands) {
    if (!h.parts || !(h.reach > 1e-9)) continue;
    const net = netOf(h.parts).net;
    all += h.reach;
    if (net > eps) more += h.reach;
    else if (net < -eps) less += h.reach;
  }
  if (!(all > 0)) return null;
  return { checks: baseShare, more: more / all, less: less / all, same: (all - more - less) / all };
}

/** The range-bet line of the WHY tab. */
export function rangeBetText(rb, who, verbs) {
  if (!rb) return '';
  const pct = x => `${Math.round(x * 100)}%`;
  const rest = rb.less > 0.02 ? `, about the same for ${pct(rb.same)} and a little less for ${pct(rb.less)}`
    : rb.same > 0.005 ? ` and about the same for the rest` : '';
  return `${who} ${verbs.base}s ${howRarely(rb.checks)} here. ${verbs.doing[0].toUpperCase()}${verbs.doing.slice(1)} earns ` +
    `${rb.more > 0.995 ? 'every hand' : `${pct(rb.more)} of its hands`} more than ${verbs.basing}${rest}, ` +
    `so the whole range ${verbs.does}. Each hand still has its own reason, below.`;
}
