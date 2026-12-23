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
export const GAINS = ['value', 'bluff', 'later', 'denial', 'draw', 'block'];
/** What a bet can cost. */
export const COSTS = ['lost', 'pays', 'bloat', 'raised'];
/** What a call gains against the same hand, compared with a fold: its share
 *  of a split pot. Only a call's split has it, so Browse's bars and key of a
 *  bet's reasons (GAINS) do without. */
export const SPLIT = 'split';
/** Every gain there is, and every part: what the sums and rows go over. */
const ALL_GAINS = [...GAINS, SPLIT];
const ALL_PARTS = [...ALL_GAINS, ...COSTS];

export const WHY_COLORS = { value: '#c24345', bluff: '#7a5cc9', later: '#9d80dc', denial: '#b8691f', draw: '#1e96a6', block: '#3a7046', split: '#8a8f3a' };
/** The part of a hand that does not bet, and a bet whose reasons are not in yet. */
export const WHY_REST = '#262d27';
export const WHY_PENDING = '#555555';
export const WHY_COST = '#5a5a5a';
/** The hands of a cost line in the chart of its tip (My Hands, `whoTip`). Not
 *  WHY_COST: the chart draws the range itself in grey, and a lighter grey on
 *  it could not be told apart (Matt, 2026-12-23). One colour for every cost,
 *  since a chart shows one line; a blue that is no gain's colour and carries
 *  the chart's white letters. */
export const WHO_COST = '#4f86d9';

/** The names of the parts. A gain from a better hand that stays in is one of
 *  three, by how it comes about (the server tells them apart by how the pot
 *  ends): 'draw', the hand gets there and wins; 'later', the better hand
 *  folds to a later bet; 'block', the hand only loses less than it would
 *  have. A split kept from before they were told apart has all of it under
 *  'draw' (see `told`). */
export const PART_LABELS = {
  value: 'Value', bluff: 'Bluff', later: 'Bluffs later', denial: 'Equity denial', draw: 'Improves', block: 'Block',
  lost: 'Loses action', pays: 'Pays off', bloat: 'Bigger pot', raised: 'Gets raised', split: 'Chops',
};
/** The key under the grid. */
export const GAIN_NOTES = {
  value: 'worse hands put money in',
  bluff: 'better hands fold',
  denial: 'worse hands fold, no free card',
  draw: 'better hands call, and it catches up in a bigger pot',
  later: 'better hands call, and fold to a later bet',
  block: 'better hands call, for less than a check costs',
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
/** The group, in a part's `who`, of the other player's hands that are level
 *  with the hand: the same hand in other suits (AK against AK), which splits
 *  the pot and is no better or weaker hand of its kind (SAME_HAND in
 *  crates/solver/src/reasons.rs). */
export const SAME_HAND = 255;
const SAME_NAME = 'the same hand';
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

/** The parts of a call compared with a fold (`closes`: the call ends the
 *  betting, so the other player has no reply to name). The six that can
 *  happen: ahead and it gains, behind now and it gains by getting there or by
 *  making them fold later, behind and it loses, ahead now and it still
 *  loses, and level with the same hand, whose pot it shares. */
export const CALL_LABELS = { value: 'Ahead', draw: 'Catches up', later: 'Bluffs later', pays: 'Loses', bloat: 'Loses later', split: 'Chops' };

/** A part's name for a hand of group `own`: a draw that gets there is a
 *  "Draw", any other hand "Improves". `closes`: the parts of a call against a
 *  fold (CALL_LABELS). `how`: how the part comes about (HOW). `told`: the split tells the three gains from better
 *  hands that stay in apart (a server from before it put them all in 'draw'). */
export function partLabel(part, { own = null, sort = sortOf(own), closes = false, how = null, told = true } = {}) {
  if (closes && CALL_LABELS[part]) return CALL_LABELS[part];
  // worse hands call, but the pot is not what costs: they pay less this way
  if (part === 'bloat' && costsBy(howOf(how)) === 'less') return 'Wins less';
  if (part === 'draw' && chops(howOf(how))) return CALL_LABELS.split;
  if (part !== 'draw') return PART_LABELS[part];
  return !told ? 'Draw / block' : sort === 'draw' ? 'Draw' : PART_LABELS.draw;
}

/** The key of the gains' colours: [{ part, label, note }] in the order the bars
 *  draw them, only the ones that can be there. `base`: what the bet is
 *  compared with ('check', 'call'); `told`: see partLabel. */
export function gainsKey({ told = true, river = false, base = 'check' } = {}) {
  const note = n => (river && n === 'denial' ? 'worse hands fold before they can bluff'
    : river && n === 'later' ? 'better hands raise, and fold to a raise back'
    : n === 'block' ? `better hands call, for less than a ${base} costs`
    : !told && n === 'draw' ? `better hands call, and it still does better than after a ${base}`
    : GAIN_NOTES[n]);
  return GAINS.filter(n => (told ? !(river && n === 'draw') : n !== 'later' && n !== 'block'))
    .map(n => ({ part: n, label: partLabel(n, { told }), note: note(n) }));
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
export function readWhy(reply) {
  const names = reply?.parts || [];
  const hands = (reply?.hands || []).map(h => {
    const out = {
      combo: h.combo, c1: h.c1, c2: h.c2, reach: h.reach || 0,
      bet: h.freq || 0, base: h.base_freq || 0, gain: h.gain ?? null, parts: null, who: null, how: null,
    };
    if (Array.isArray(h.parts)) {
      out.parts = {}; out.who = {}; out.how = {};
      names.forEach((n, k) => {
        out.parts[n] = h.parts[k] || 0;
        out.who[n] = h.who?.[k] || [];
        out.how[n] = h.how?.[k] || [];
      });
      for (const n of ALL_PARTS) { out.parts[n] ??= 0; out.who[n] ??= []; out.how[n] ??= []; }
    }
    return out;
  });
  return {
    hands, river: !!reply?.river, target: reply?.target, base: reply?.base,
    actions: reply?.actions || [], pieces: reply?.pieces || 0,
    // how much of the range takes each of the two actions, and whether the
    // line after it is played enough to be solved (an older server does not
    // say: nothing is marked then)
    baseShare: reply?.base_share ?? null, targetShare: reply?.target_share ?? null,
    baseSolved: reply?.base_solved !== false, targetSolved: reply?.target_solved !== false,
    // the numbers were worked out on the side, with a hardly played action
    // played (the server's private copy); the frequencies are the solve's own
    aside: !!reply?.aside,
    // the gains from better hands that stay in are told apart (partLabel)
    told: names.includes('block'),
  };
}

/** How a part comes about, as the server gives it (`how`): the part's amount
 *  by how the pot ends for the hand, each counted from folding now, and last
 *  how much of the amount the other player's raises bring. A part of the
 *  other player's folds goes by how the pot would have ended otherwise, each
 *  counted from winning it now: what the fold saves the hand from. */
export const HOW = ['wins', 'takes', 'splits', 'folds', 'loses', 'raises'];
const NO_HOW = () => HOW.map(() => 0);
/** `how` of one part under its names, with `total`, the part's amount; null
 *  where the server did not say. */
function howOf(how) {
  if (!how?.some(x => x)) return null;
  const by = Object.fromEntries(HOW.map((n, k) => [n, how[k] || 0]));
  return { ...by, total: by.wins + by.takes + by.splits + by.folds + by.loses };
}
/** What the hands of a line that stay in do: mostly call, mostly raise (a
 *  worse hand's raise is value too), or some of both. */
function stays(by) {
  const raises = by ? by.raises / by.total : 0;
  return raises > 0.8 ? 'raised' : raises > 0.2 ? 'called or raised' : 'called';
}
/** A gain against the same hand that comes from splitting the pot with it. */
const chops = by => !!by && by.splits > by.wins && by.splits > by.takes;
/** What a bigger cost comes from: giving up later, losing the showdown, or
 *  winning less than the other line does. */
function costsBy(by) {
  if (!by) return null;
  const gets = by.wins + by.takes + by.splits;
  return gets < by.folds + by.loses ? 'less' : by.folds <= by.loses ? 'folds' : 'loses';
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
  const parts = {}, who = {}, how = {};
  for (const n of ALL_PARTS) { parts[n] = 0; who[n] = new Map(); how[n] = NO_HOW(); }
  if (total > 0) {
    for (const h of live) {
      const w = weight(h) / total;
      for (const n of ALL_PARTS) {
        parts[n] += w * (h.parts[n] || 0);
        for (const [g, x] of h.who[n] || []) who[n].set(g, (who[n].get(g) || 0) + w * x);
        (h.how?.[n] || []).forEach((x, k) => { how[n][k] += w * x; });
      }
    }
  }
  return { combos: reach, bet, parts, who, how, any: total > 0 };
}

/** Share of the gain each reason brings (they sum to 1, or all 0). */
export function sharesOf(parts) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, parts[n] || 0), 0);
  const out = {};
  for (const n of GAINS) out[n] = pos > 1e-9 ? Math.max(0, parts[n] || 0) / pos : 0;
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
 *    bluff      better hands fold, now or to a later bet, and that is all
 *               there is
 *    semi       better hands fold, and when they do not the hand can still
 *               get there (a draw, or any hand that gets enough of its gain
 *               from getting there)
 *    block      better hands call, for less than a check would cost it */
export function betType(parts, { river = false, own = null, sort = sortOf(own), closes = false, told = true } = {}) {
  const pos = ALL_GAINS.reduce((s, n) => s + Math.max(0, parts[n] || 0), 0);
  if (!(pos > 1e-9)) return null;
  if (closes) return { main: callType(parts, pos, { river, sort }), second: null };
  const typeOf = n => {
    // (an older server's `draw` holds a block's gain too, so there a made
    // hand that folds out better ones is a bluff)
    if (n === 'bluff' || n === 'later') return !river && (sort === 'draw' || ((told || sort !== 'made') && parts.draw >= 0.25 * pos)) ? 'semi' : 'bluff';
    if (n === 'draw') return told ? 'semi' : river || sort === 'made' ? 'block' : 'semi';
    return n;
  };
  // folds now and folds later are one reason: making better hands fold
  const all = {};
  for (const n of GAINS) if (parts[n] > 1e-9) all[typeOf(n)] = (all[typeOf(n)] || 0) + parts[n];
  const order = Object.keys(all).sort((a, b) => all[b] - all[a]);
  const next = order.slice(1).find(t => all[t] >= SECOND * pos);
  return { main: order[0], second: next || null };
}

/** The kinds of call a hand can be making, read off a call's split against
 *  the fold:
 *    catcher    ahead of enough of what bets, and loses a real share to the
 *               better hands in it
 *    valuecall  ahead of nearly everything that bets
 *    drawing    a draw, behind now, that gets there often enough
 *    float      not a draw, behind now, that wins by making better hands
 *               fold later (or, with no pair, by pairing up)
 *    improve    a made hand that is behind now and catches up */
export const CALL_TYPES = ['catcher', 'valuecall', 'drawing', 'float', 'improve'];
function callType(parts, pos, { river, sort }) {
  const draw = parts.draw || 0, later = parts.later || 0;
  if (!river && draw + later > parts.value) return sort === 'draw' ? 'drawing' : sort === 'made' && draw >= later ? 'improve' : 'float';
  return -parts.pays >= SECOND * pos ? 'catcher' : 'valuecall';
}

/** A bet type in words: "Value bet", "Semi-bluff", "Value bet and equity
 *  denial"; a call's: "Bluff-catcher". `verbs`: verbsOf() of the two actions. */
export function typeLabel(type, verbs) {
  if (!type) return '';
  const act = verbs?.act || 'bet';
  const first = {
    value: `Value ${act}`, denial: 'Equity denial', bluff: 'Bluff', semi: 'Semi-bluff', block: `Block ${act}`,
    catcher: 'Bluff-catcher', valuecall: 'Value call', drawing: 'Drawing call', float: 'Float', improve: 'Call to improve',
  };
  const then = { value: 'value', denial: 'equity denial', bluff: 'bluff', semi: 'semi-bluff', block: 'block' };
  return type.second ? `${first[type.main]} and ${then[type.second]}` : first[type.main];
}

/** Whether the hands of a part are better or weaker than the hero's own as
 *  the board lies, said where the name alone does not tell: the same kind of
 *  hand as the hero's ("top pair called by weaker top pair"), or a kind that
 *  other lines name on the other side (a king high draw is called by weaker
 *  flush draws and by better ones). A fold that costs and a raise can come
 *  from both sides, so they say nothing. Hands level with the hero's are
 *  neither: the server lists them apart (SAME_HAND) and they are named "the
 *  same hand". */
export const SAME_KIND = {
  value: 'weaker', denial: 'weaker', bloat: 'weaker',
  bluff: 'better', pays: 'better', draw: 'better', later: 'better', block: 'better',
};

/** The kinds of hand a part mostly comes from, biggest first: up to `n`,
 *  leaving out those under 15% of it. */
function mostly(who, part, n) {
  const rows = [...(who[part] || [])].filter(([, x]) => Math.abs(x) > 1e-9)
    .sort((a, b) => Math.abs(b[1]) - Math.abs(a[1]));
  const total = rows.reduce((s, [, x]) => s + Math.abs(x), 0);
  return rows.slice(0, n).filter(([, x], k) => k === 0 || Math.abs(x) / total >= 0.15).map(([g]) => g);
}

/** The kinds that `parts` name both as better and as weaker hands. */
function bothSides(who, parts, n) {
  const seen = { better: new Set(), weaker: new Set() };
  for (const part of parts) for (const g of SAME_KIND[part] ? mostly(who, part, n) : []) seen[SAME_KIND[part]].add(g);
  return new Set([...seen.better].filter(g => g !== SAME_HAND && seen.weaker.has(g)));
}

/** `mostly` in words. `own`: the hero's own group index; `both`: the kinds
 *  that need their side said (`bothSides`). */
export function whoNames(who, part, { n = 2, own = null, both = null } = {}) {
  return mostly(who, part, n).map(g => {
    if (g === SAME_HAND) return SAME_NAME;
    const name = GROUPS[g]?.[2] || 'other hands';
    const side = g === own || both?.has(g) ? SAME_KIND[part] : null;
    return side ? `${side} ${name}` : name;
  });
}

export function listOf(words) {
  if (words.length <= 1) return words[0] || 'the range';
  return `${words.slice(0, -1).join(', ')} and ${words[words.length - 1]}`;
}

/** One part in words. `base`: 'check', 'call', 'fold' or 'smaller bet', what
 *  the bet is compared with; `own`: the hand's own group, which names a draw
 *  a draw; `closes`: a call compared with a fold; `how`: how the part comes
 *  about (HOW), which picks between the ways of costing or gaining the
 *  same; `told`: see partLabel. */
export function partText(part, names, { base = 'check', river = false, own = null, sort = sortOf(own), closes = false, how = null, told = true } = {}) {
  const w = listOf(names), one = names.length === 1 && w === SAME_NAME;
  const by = howOf(how), cost = costsBy(by), stay = stays(by);
  if (closes) {
    switch (part) {
      case 'value': return `beats ${w}`;
      case 'draw': return told ? `behind ${w} now, catches up often enough` : `behind ${w} now, wins often enough later`;
      case 'later': return `behind ${w} now, but ${one ? 'it folds' : 'they fold'} to a later bet often enough`;
      case 'pays': return `loses to ${w}`;
      case 'bloat': return cost === 'folds' ? `ahead of ${w} now, has to fold to them later` : `ahead of ${w} now, loses to them later`;
      case 'split': return `splits the pot with ${w}`;
      default:
    }
  }
  switch (part) {
    case 'value': return stay === 'raised' ? `raised by worse: ${w}` : `${stay} by ${w}`;
    case 'bluff': return `folds out ${w}`;
    // what the folded hands would have done: caught up and won the
    // showdown, or made the hand fold later (a bluff, or a card that helped)
    case 'denial': return base === 'fold' ? `folds out ${w}` : `folds out ${w} before ${river ? 'they can bluff' : by && by.folds > 0.5 * by.loses ? 'they can bluff or catch up' : 'a free card'}`;
    case 'draw':
      if (!told) return `called by ${w}, and still ${base === 'fold' ? 'comes out ahead' : `does better than after a ${base}`}`;
      if (chops(by)) return `${stay} by ${w}, and splits ${base === 'fold' ? 'the pot' : 'a bigger pot'}`;
      return `${stay} by ${w}, with a bigger pot for when it ${sort === 'draw' ? 'hits' : 'improves'}`;
    case 'later': return river ? `raised by ${w}, ${one ? 'which folds' : 'which fold'} to a raise back`
      : `${stay} by ${w}, ${one ? 'which folds' : 'which fold'} ${stay === 'raised' ? 'to a raise back' : 'to a later bet'}`;
    case 'block':
      if (base === 'fold') return `${stay} by ${w}, and still comes out ahead`;
      return by ? `${stay} by ${w}, and loses less than after a ${base}` : `loses less to ${w} than after a ${base}`;
    case 'lost': return `folds out ${w}, which ${one ? 'pays' : 'pay'} more after a ${base}`;
    case 'pays': return `called by better: ${w}`;
    case 'bloat':
      // on the river the same hand's call splits the pot: only the rake grows
      if (river && w === SAME_NAME) return `called by ${w}: the split pot pays more rake`;
      if (cost === 'less') return `called by ${w}, which ${one ? 'pays' : 'pay'} more after a ${base}`;
      return cost === 'folds' ? `called by ${w}, and has to fold a bigger pot later` : `called by ${w}, and the bigger pot costs it later`;
    case 'raised': return cost === 'folds' ? `raised by ${w}, and has to fold` : `raised by ${w}`;
    default: return '';
  }
}

/** The line for a group of hands: its one or two main reasons and its biggest
 *  cost (null when the cost is small beside the gain). */
export function storyOf(agg, opts = {}) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, agg.parts[n] || 0), 0);
  const main = GAINS.filter(n => agg.parts[n] > 1e-9 && agg.parts[n] >= 0.3 * pos)
    .sort((a, b) => agg.parts[b] - agg.parts[a]).slice(0, 2);
  let worst = null;
  for (const n of COSTS) if (agg.parts[n] < -1e-9 && (worst === null || agg.parts[n] < agg.parts[worst])) worst = n;
  if (worst && -agg.parts[worst] < 0.1 * Math.max(pos, 1e-9)) worst = null;
  const both = bothSides(agg.who, worst ? [...main, worst] : main, 2);
  const line = part => ({ part, text: partText(part, whoNames(agg.who, part, { ...opts, both }), { ...opts, how: agg.how?.[part] }) });
  return { gains: main.map(line), cost: worst ? line(worst) : null };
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
  const all = ALL_PARTS.filter(n => agg.parts[n]);
  const max = Math.max(...all.map(n => Math.abs(agg.parts[n])), 0);
  if (!(max > 1e-6)) return [];
  const shown = all.filter(n => Math.abs(agg.parts[n]) >= Math.max(0.005, 0.04 * max))
    .sort((a, b) => (agg.parts[b] > 0) - (agg.parts[a] > 0) || Math.abs(agg.parts[b]) - Math.abs(agg.parts[a]));
  const both = bothSides(agg.who, shown, 3);
  return shown.map(part => ({
    part, label: partLabel(part, { ...opts, how: agg.how?.[part] }), amount: agg.parts[part], width: Math.abs(agg.parts[part]) / max,
    text: partText(part, whoNames(agg.who, part, { ...opts, n: 3, both }), { ...opts, how: agg.how?.[part] }),
    only: opts.hands ? partCombos(opts.hands, part) : null,
    // what a cost comes from, for the tip of the line (whoAbout)
    cost: agg.parts[part] < 0 ? costsBy(howOf(agg.how?.[part])) : null,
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
    .map(h => ({ hand: h, type: betType(h.parts, { river: opts.river, told: opts.told, own: groupOf(h) }) })).filter(c => c.type);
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
    return { hands: hs, type: betType(combine(hs).parts, { river: opts.river, told: opts.told, sort }), sub: comboSubset(hs, all) };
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
  const gains = ALL_GAINS.reduce((s, n) => s + Math.max(0, parts[n] || 0), 0);
  const costs = COSTS.reduce((s, n) => s + Math.min(0, parts[n] || 0), 0);
  const net = ALL_PARTS.reduce((s, n) => s + (parts[n] || 0), 0);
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
 *  views ({label, kind}). The action explained is a bet or a raise against a
 *  check or a call (Browse's WHY), and in the opened hand of My Hands also a
 *  call against a fold, a raise against a fold and a bigger bet against a
 *  smaller one. */
export function verbsOf(target, base) {
  const raise = target?.kind === 'raise';
  const allIn = /^all-?in/i.test(target?.label || '');
  const amount = (/^(?:Bet|Raise)\s+([\d.,]+)/i.exec(target?.label || '') || [])[1];
  const act = target?.kind === 'call' ? {
    act: 'call', does: 'calls', doing: 'calling', head: 'calls', count: 'CALLS',
  } : {
    act: raise ? 'raise' : 'bet',                    // "bet − check"
    does: raise ? 'raises' : 'bets',                 // "KK bets 63%"
    doing: raise ? 'raising' : 'betting',
    head: allIn ? 'goes all-in' : `${raise ? 'raises' : 'bets'}${amount ? ` ${amount}` : ''}`,
    count: raise ? 'RAISES' : 'BETS',
  };
  const kind = base?.kind;
  const rest = kind === 'fold' ? {
    base: 'fold', basing: 'folding', rest: 'folds', quiet: 'Mostly folds.', restKey: 'folds',
  } : kind === 'bet' || kind === 'raise' ? {
    // a bigger bet against a smaller one
    base: `smaller ${kind}`, basing: kind === 'bet' ? 'betting less' : 'raising less',
    rest: kind === 'bet' ? 'bets less' : 'raises less',
    quiet: kind === 'bet' ? 'Mostly bets less.' : 'Mostly raises less.', restKey: kind === 'bet' ? 'bets less' : 'raises less',
  } : kind === 'call' ? {
    base: 'call', basing: 'calling', rest: 'does not raise', quiet: 'Rarely raises.', restKey: 'calls or folds',
  } : {
    base: 'check', basing: 'checking', rest: 'checks', quiet: 'Mostly checks.', restKey: 'checks',
  };
  return { ...act, ...rest };
}

/** A hand that takes an action more often than this and less often than
 *  1 - this does both. */
export const MIXES = 0.03;

/** The last line of the one-hand popup: how the gains and costs net out.
 *  `verbs.other`: the other player's name. A hand that does both earns the
 *  same either way; how often it bets is what balance decides. */
export function popFoot(agg, hand, verbs) {
  const gain = ALL_GAINS.reduce((s, n) => s + Math.max(0, agg.parts[n] || 0), 0);
  const net = ALL_PARTS.reduce((s, n) => s + (agg.parts[n] || 0), 0);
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
