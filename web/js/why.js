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
export const GAINS = ['value', 'bluff', 'later', 'denial', 'draw', 'block', 'split'];
/** What a bet can cost. */
export const COSTS = ['lost', 'pays', 'bloat', 'raised'];
/** Every part: what the sums and rows go over. */
const ALL_PARTS = [...GAINS, ...COSTS];

export const WHY_COLORS = { value: '#c24346', bluff: '#7a5cc9', later: '#9d80dc', denial: '#b8691f', draw: '#1e96a6', block: '#3a7046', split: '#8a8f3a' };
WHY_COLORS.pot = WHY_COLORS.bluff;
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
/** The costs in a chart that shows every line of a split at once (Browse's
 *  hand popup, `whoChart` in why_against.js): there the costs have to be told
 *  apart too. Four blues from dark to pale, a lightness step between any two,
 *  since blue is what a cost is in the tip above; none is the plain WHO_COST,
 *  which a reader who sees little red cannot tell from the lilac of 'later'. */
export const WHO_COSTS = { pays: '#1b3566', lost: '#3b78d8', bloat: '#8cc4f0', raised: '#e6ecf5' };

/** The names of the parts. A gain from a better hand that stays in is one of
 *  three, by how it comes about (the server tells them apart by how the pot
 *  ends): 'draw', the hand gets there and wins; 'later', the better hand
 *  folds to a later bet; 'block', the hand only loses less than it would
 *  have. A split kept from before they were told apart has all of it under
 *  'draw' (see `told`). 'split' is what the same hand brings: its fold leaves
 *  the whole pot, and a call against a fold wins half of it (CALL_LABELS). */
export const PART_LABELS = {
  value: 'Value', bluff: 'Bluff', later: 'Bluffs later', denial: 'Equity denial', draw: 'Improves', block: 'Loses less',
  lost: 'Loses action', pays: 'Pays off', bloat: 'Bigger pot', raised: 'Gets raised', split: 'Takes the chop',
};
/** The key under the grid. */
export const GAIN_NOTES = {
  value: 'worse hands put money in',
  bluff: 'better hands fold',
  denial: 'worse hands fold, no free card',
  draw: 'better hands call, and it catches up in a bigger pot',
  later: 'better hands call, and fold to a later bet',
  block: 'better hands call, for less than a check costs',
  split: 'the same hand folds and leaves the whole pot',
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
/** The names that read as one hand: "air folds", where flushes fold. */
const SINGLE = new Set(['top_pair', 'second_pair', 'third_pair', 'ace_high', 'king_high', 'no_made'].map(k => GROUP_INDEX.get(k)).concat(SAME_HAND));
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
const BOTH_WAYS = 'Wins later';
export const CALL_LABELS = { value: 'Ahead', draw: 'Catches up', later: 'Bluffs later', pays: 'Loses', bloat: 'Loses later', split: 'Chops' };

/** A part's name for a hand of group `own`: a draw that gets there is a
 *  "Draw", any other hand "Improves". `river`: there is no card to come, so a
 *  fold of worse hands denies them nothing but a bluff. `closes`: the parts
 *  of a call against a fold (CALL_LABELS). `how`: how the part comes about
 *  (HOW). `told`: the split tells the three gains from better hands that stay
 *  in apart (a server from before it put them all in 'draw'). */
export function partLabel(part, { own = null, sort = sortOf(own), river = false, closes = false, how = null, told = true } = {}) {
  if ((part === 'draw' || part === 'later') && bothWays(howOf(how))) return BOTH_WAYS;
  if (closes && CALL_LABELS[part]) return CALL_LABELS[part];
  // worse hands call, but the pot is not what costs: they pay less this way
  if (part === 'bloat' && costsBy(howOf(how)) === 'less') return 'Wins less';
  if (part === 'draw' && chops(howOf(how))) return CALL_LABELS.split;
  if (part === 'denial' && river) return 'Stops bluffs';
  if (part === 'pot') return 'Wins the pot';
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
  return GAINS.filter(n => (told ? !(river && n === 'draw') : !['later', 'block', 'split'].includes(n)))
    .map(n => ({ part: n, label: partLabel(n, { told, river }), note: note(n) }));
}

/** Where each of the key's `count` lines stands when the key is two halves
 *  side by side: it reads down the first half, then down the second, and the
 *  first half has the line more when the count is odd. */
export function keyPlaces(count) {
  const half = Math.ceil(count / 2);
  return Array.from({ length: count }, (_, k) => ({ second: k >= half, line: k % half + 1 }));
}

const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** The key of the colours as every WHY view shows it (`.why-keys` in
 *  app.css): a line per colour, with the colour, its name and what it means
 *  each in a column. `key`: gainsKey()'s lines, or three players' waysKey();
 *  `colors`: a colour per part; `rest`: the words for the part of a hand that
 *  does not make the bet, where the view draws it. */
export function keyHtml(key, { colors = WHY_COLORS, rest = '' } = {}) {
  const lines = key.map(k => `<i style="background:${colors[k.part]}"></i><b>${esc(k.label)}</b><span>${esc(k.note)}</span>`);
  if (rest) lines.push(`<i class="rest" style="background:${WHY_REST}"></i><span class="why-rest">${esc(rest)}</span>`);
  const place = keyPlaces(lines.length);
  return '<div class="why-keybox"><div class="why-keys">' + lines.map((body, k) =>
    `<span class="why-key${place[k].second ? ' why-key2' : ''}" style="--line:${place[k].line}">${body}</span>`).join('') + '</div></div>';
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
      bet: h.freq || 0, base: h.base_freq || 0, gain: h.gain ?? null, parts: null, who: null, how: null, kinds: h.kinds || [],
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
    // what the bars are made of, and its names (`own`: the hand's group)
    parts: GAINS,
    label(part, own) { return partLabel(part, { own, told: this.told, river: this.river }); },
  };
}

/** How a part comes about, as the server gives it (`how`): the part's amount
 *  by how the pot ends for the hand, each counted from folding now, and last
 *  how much of the amount the other player's raises bring. A part of the
 *  other player's folds goes by how the pot would have ended otherwise, each
 *  counted from winning it now: what the fold saves the hand from. `meets` is
 *  how often the part's hands are there with their reply, `givesUp` how often
 *  the hand then folds later (both shares of the other player's range). */
export const HOW = ['wins', 'takes', 'splits', 'folds', 'loses', 'raises', 'meets', 'givesUp'];
const NO_HOW = () => HOW.map(() => 0);
/** `how` of one part under its names, with `total`, the part's amount; null
 *  where the server did not say. */
function howOf(how) {
  if (!how?.slice(0, 5).some(x => x)) return null;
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
/** A gain from better hands that is as much the hand getting there as them
 *  folding later: neither alone is what it is. */
const bothWays = by => !!by && by.wins > 0 && by.takes > 0 && Math.min(by.wins, by.takes) >= 0.4 * (by.wins + by.takes);
/** What a bigger cost comes from: giving up later, losing the showdown, or
 *  winning less than the other line does. */
function costsBy(by) {
  if (!by) return null;
  const gets = by.wins + by.takes + by.splits;
  return gets < by.folds + by.loses ? 'less' : by.folds <= by.loses ? 'folds' : 'loses';
}

/** How much each hand counts when several are read as one: by how often it
 *  bets, or as it comes when the hands hardly ever bet. */
export function weighing(hands) {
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
  const parts = {}, who = {}, how = {}, kinds = new Map();
  for (const n of ALL_PARTS) { parts[n] = 0; who[n] = new Map(); how[n] = NO_HOW(); }
  if (total > 0) {
    for (const h of live) {
      const w = weight(h) / total;
      for (const n of ALL_PARTS) {
        parts[n] += w * (h.parts[n] || 0);
        for (const [g, x] of h.who[n] || []) who[n].set(g, (who[n].get(g) || 0) + w * x);
        (h.how?.[n] || []).forEach((x, k) => { how[n][k] += w * x; });
      }
      for (const [g, side, does] of h.kinds || []) {
        const key = `${g} ${side}`;
        if (!kinds.has(key)) kinds.set(key, [g, side, [0, 0, 0]]);
        does.forEach((x, k) => { kinds.get(key)[2][k] += w * x; });
      }
    }
  }
  return { combos: reach, bet, parts, who, how, kinds: [...kinds.values()], any: total > 0 };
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
export const BET_TYPES = ['value', 'denial', 'stops', 'bluff', 'semi', 'block', 'chop'];
/** A block bet is a small one: up to this much of the pot. */
const SMALL_BET = 0.4;
/** Under this share of the gains a second reason is not named in the type. */
const SECOND = 0.3;
const GUTSHOT = GROUP_INDEX.get('gutshot');

/** What kind of bet this is, read off where its gain comes from and what the
 *  hand is (`own`: its group): { main, second }, each one of BET_TYPES
 *  (`second` null unless a second reason brings at least 30% of the gain);
 *  null when the bet gains nothing.
 *    value      worse hands call
 *    denial     worse hands fold instead of seeing a free card
 *    stops      the same on the river: worse hands fold instead of bluffing
 *    bluff      better hands fold, now or to a later bet, and that is all
 *               there is
 *    semi       better hands fold, and when they do not the hand can still
 *               get there (a draw, or any hand that gets enough of its gain
 *               from getting there)
 *    block      better hands call, for less than a check would cost it; only
 *               a small bet is one (`size`: its share of the pot, null when
 *               not known), a bigger one that loses less is named by its next
 *               reason
 *    chop       the same hand folds its half of the pot
 *  A raise against a fold (`base`: 'fold') wins the pot from every hand that
 *  folds, better or worse, so there it goes by the hands that stay in: more
 *  from worse ones than lost to better ones is value, else it is a bluff
 *  (or equity denial, when it is mostly worse hands that fold). */
export function betType(parts, { river = false, own = null, sort = sortOf(own), closes = false, told = true, base = 'check', size = null, kinds = null } = {}) {
  const pos = GAINS.reduce((s, n) => s + Math.max(0, parts[n] || 0), 0);
  if (!(pos > 1e-9)) return null;
  if (closes) return { main: callType(parts, pos, { river, own, sort, kinds }), second: null };
  const gets = !river && (sort === 'draw' || ((told || sort !== 'made') && parts.draw >= 0.25 * pos));
  if (base === 'fold') {
    const denies = !river && parts.denial > (parts.bluff || 0) + (parts.split || 0);
    return { main: parts.value > -(parts.pays || 0) ? 'value' : gets ? 'semi' : denies ? 'denial' : 'bluff', second: null };
  }
  const typeOf = n => {
    // (an older server's `draw` holds a block's gain too, so there a made
    // hand that folds out better ones is a bluff)
    if (n === 'bluff' || n === 'later') return gets ? 'semi' : 'bluff';
    if (n === 'draw') return told ? 'semi' : river || sort === 'made' ? 'block' : 'semi';
    if (n === 'denial' && river) return 'stops';
    return n === 'split' ? 'chop' : n;
  };
  // folds now and folds later are one reason: making better hands fold
  const all = {};
  for (const n of GAINS) if (parts[n] > 1e-9) all[typeOf(n)] = (all[typeOf(n)] || 0) + parts[n];
  if (told && (base !== 'check' || size > SMALL_BET)) delete all.block;
  const order = Object.keys(all).sort((a, b) => all[b] - all[a]);
  if (!order.length) return null;
  const next = order.slice(1).find(t => all[t] >= SECOND * pos);
  return { main: order[0], second: next || null };
}

/** The kinds of call a hand can be making, read off a call's split against
 *  the fold:
 *    drawing    a draw before the river, whatever else it is ahead of (a
 *               gutshot only when getting there is a good part of the gain)
 *    valuecall  ahead of most of what bets
 *    catcher    ahead of half of it or less, and that is enough
 *    float      not a draw, behind now, that wins by making better hands
 *               fold later (or, with no pair, by pairing up)
 *    improve    a made hand that is behind now and catches up
 *  `kinds`: the hands that bet, by side (null for numbers from a server that
 *  did not say: then a call that pays off enough better hands is a catcher). */
export const CALL_TYPES = ['catcher', 'valuecall', 'drawing', 'float', 'improve'];
function callType(parts, pos, { river, own, sort, kinds }) {
  const draw = parts.draw || 0, later = parts.later || 0;
  if (!river && sort === 'draw' && (own !== GUTSHOT || draw + later >= SECOND * pos)) return 'drawing';
  if (!river && draw + later > parts.value) return sort === 'made' && draw >= later ? 'improve' : 'float';
  const ahead = sideShares(kinds, [0, 1, 2])?.ahead;
  return (ahead != null ? ahead <= 0.5 : -parts.pays >= SECOND * pos) ? 'catcher' : 'valuecall';
}

/** A bet type in words: "Value bet", "Semi-bluff", "Value bet and equity
 *  denial"; a call's: "Bluff-catcher". `verbs`: verbsOf() of the two actions. */
export function typeLabel(type, verbs) {
  if (!type) return '';
  const act = verbs?.act || 'bet';
  const first = {
    value: `Value ${act}`, denial: 'Equity denial', stops: 'Stops bluffs', bluff: 'Bluff', semi: 'Semi-bluff', block: `Block ${act}`, chop: 'Takes the chop',
    catcher: 'Bluff-catcher', valuecall: 'Value call', drawing: 'Drawing call', float: 'Float', improve: 'Call to improve',
  };
  const then = { value: 'value', denial: 'equity denial', bluff: 'bluff', semi: 'semi-bluff', block: 'block' };
  if (!type.second) return first[type.main];
  // two of the names say what the bet does, not what it is: they come last
  const [a, b] = then[type.main] || !then[type.second] ? [type.main, type.second] : [type.second, type.main];
  return then[b] ? `${first[a]} and ${then[b]}` : `${first[a]}, ${first[b].toLowerCase()}`;
}

/** Whether the hands of a part are better or weaker than the hero's own as
 *  the board lies, said where the name alone does not tell: the same kind of
 *  hand as the hero's ("top pair called by weaker top pair"), or a kind that
 *  other lines name on the other side (a king high draw is called by weaker
 *  flush draws and by better ones). A fold that costs and a raise can come
 *  from both sides: what the kinds do tells which (`kinds`), where the
 *  server said. Hands level with the hero's are neither: the server lists
 *  them apart (SAME_HAND) and they are named "the same hand". */
export const SAME_KIND = {
  value: 'weaker', denial: 'weaker', bloat: 'weaker',
  bluff: 'better', pays: 'better', draw: 'better', later: 'better', block: 'better',
};
const SIDE_WORD = { 1: 'weaker', [-1]: 'better' };
/** The parts that hands which fold make; the hands of any other stay in. */
const FOLDS = new Set(['denial', 'bluff', 'split', 'lost', 'pot']);

/** The kinds of hand a part mostly comes from, biggest first: up to `n`,
 *  leaving out those under 15% of it (under 7% while the ones named do not
 *  make up most of it yet). */
function mostly(who, part, n) {
  const rows = [...(who[part] || [])].filter(([, x]) => Math.abs(x) > 1e-9)
    .sort((a, b) => Math.abs(b[1]) - Math.abs(a[1]));
  const total = rows.reduce((s, [, x]) => s + Math.abs(x), 0);
  let named = 0;
  return rows.slice(0, n).filter(([, x], k) => {
    const share = Math.abs(x) / total, ok = k === 0 || share >= (named < 0.6 ? 0.07 : 0.15);
    if (ok) named += share;
    return ok;
  }).map(([g]) => g);
}

/** What the other player's hands do, summed over the `kinds` a test keeps:
 *  the share of the range that folds, calls and raises. */
const does = (kinds, test) => (kinds || []).filter(([g, side]) => test(g, side))
  .reduce((s, [, , x]) => s.map((y, k) => y + x[k]), [0, 0, 0]);
const total = (x, replies = [0, 1, 2]) => replies.reduce((s, k) => s + x[k], 0);

/** How many of the hands that give one of `replies` (0 fold, 1 call, 2
 *  raise) the hand is ahead of, level with and behind, as shares; null when
 *  hardly any do, or the server did not say. */
export function sideShares(kinds, replies) {
  const all = total(does(kinds, () => true), replies);
  if (!(all > 0.002)) return null;
  const of = side => total(does(kinds, (_, s) => s === side), replies) / all;
  return { all, ahead: of(1), level: of(0), behind: of(-1) };
}

/** The kinds of hand each of `parts` names, with what has to be said about
 *  them: { part: [{ g, side, some }] }. `side`: 1 weaker, -1 better, said
 *  for the hero's own kind (`own`) and for a kind the lines name on both
 *  sides, else null. `some`: "most", "half the" or "some", for a kind that
 *  one line says folds and another says stays in (the player's first
 *  question there is "which of them?"), and "some" for one that mostly does
 *  something else. `sure`: every named kind's side, said or not. */
function namesOf(agg, parts, { n = 2, own = null, closes = false } = {}) {
  const list = [];
  for (const part of parts) {
    const replies = FOLDS.has(part) ? [0] : part === 'pays' || part === 'bloat' ? [1] : part === 'raised' ? [2]
      : { called: [1], raised: [2], 'called or raised': [1, 2] }[stays(howOf(agg.how?.[part]))];
    for (const g of mostly(agg.who, part, n)) {
      const word = SAME_KIND[part];
      let side = g === SAME_HAND ? 0 : word === 'weaker' ? 1 : word === 'better' ? -1 : null;
      if (side === null && !closes) {
        const [up, down] = [1, -1].map(s => total(does(agg.kinds, (k, x) => k === g && x === s), replies));
        if (up + down > 0) side = up >= 0.8 * (up + down) ? 1 : down >= 0.8 * (up + down) ? -1 : null;
      }
      list.push({ part, g, side, replies, folds: FOLDS.has(part) });
    }
  }
  const out = Object.fromEntries(parts.map(p => [p, []]));
  for (const e of list) {
    const others = list.filter(o => o !== e && o.g === e.g);
    const say = e.side && (e.g === own || others.some(o => o.side && o.side !== e.side));
    let some = '';
    if (!closes && e.g !== SAME_HAND) {
      const x = does(agg.kinds, (g, s) => g === e.g && (e.side === null || s === e.side));
      const share = total(x) > 0 ? total(x, e.replies) / total(x) : 1;
      const both = others.some(o => o.folds !== e.folds && (o.side === e.side || !o.side || !e.side));
      some = share < 0.35 ? 'some' : !both || share >= 0.95 ? '' : share >= 0.65 ? 'most' : 'half the';
    }
    out[e.part].push({ g: e.g, side: say ? e.side : null, some, sure: e.side });
  }
  return out;
}

/** The kinds of a line in words. `plain`: the line has already said that
 *  they are better, or worse. A "some" that goes for all of them is said
 *  once ("some third pair, flush draws and open-enders"). */
export const nameWords = (names, plain = false) => names.map(({ g, side, some }, k) =>
  (g === SAME_HAND ? SAME_NAME : [k > 0 && names.every(e => e.some === 'some') ? '' : some, plain ? '' : SIDE_WORD[side],
    GROUPS[g]?.[2] || 'other hands'].filter(Boolean).join(' ')));

/** The kinds one part names, in words. */
export const whoNames = (who, part, opts = {}) => nameWords(namesOf({ who }, [part], opts)[part]);

/** "+0.86", "−0.64": an amount with its sign. */
export const signed = x => `${x > 0 ? '+' : x < 0 ? '−' : ''}${Math.abs(x).toFixed(2)}`;

export function listOf(words) {
  if (words.length <= 1) return words[0] || 'the range';
  return `${words.slice(0, -1).join(', ')} and ${words[words.length - 1]}`;
}

/** One part in words. `names`: the kinds of hand it names, as namesOf()
 *  gives them (or as words). `base`: 'check', 'call', 'fold' or 'smaller
 *  bet', what the bet is compared with; `own`: the hand's own group, which
 *  names a draw a draw; `closes`: a call compared with a fold; `how`: how the
 *  part comes about (HOW), which picks between the ways of costing or
 *  gaining the same; `told`: see partLabel. */
export function partText(part, names, { base = 'check', river = false, own = null, sort = sortOf(own), closes = false, how = null, told = true } = {}) {
  const kinds = names.length && typeof names[0] === 'object' ? names : null;
  const words = plain => listOf(kinds ? nameWords(kinds, plain) : names);
  const w = words(false), one = names.length === 1 && (kinds ? SINGLE.has(kinds[0].g) : w === SAME_NAME);
  const by = howOf(how), cost = costsBy(by), stay = stays(by);
  const wins = `${stay} by ${w}, and wins a bigger pot when it ${sort === 'draw' ? 'hits' : 'improves'} or ${one ? 'it folds' : 'they fold'} later`;
  if (closes) {
    switch (part) {
      case 'value': return `beats ${w}`;
      case 'draw': case 'later': {
        // the same hand among them is not ahead, only level
        const behind = w === SAME_NAME ? 'level with' : kinds?.some(k => k.g === SAME_HAND) ? 'behind or level with' : 'behind';
        if (!told) return `${behind} ${w} now, wins often enough later`;
        if (bothWays(by)) return `${behind} ${w} now, but catches up or makes ${one ? 'it' : 'them'} fold often enough`;
        return part === 'draw' ? `${behind} ${w} now, catches up often enough` : `${behind} ${w} now, but ${one ? 'it folds' : 'they fold'} to a later bet often enough`;
      }
      case 'pays': return `loses to ${w}`;
      case 'bloat': return cost === 'folds' ? `ahead of ${w} now, has to fold to ${one ? 'it' : 'them'} later` : `ahead of ${w} now, loses to ${one ? 'it' : 'them'} later`;
      case 'split': return `splits the pot with ${w}`;
      default:
    }
  }
  switch (part) {
    case 'value': return stay === 'raised' ? `raised by worse: ${words(true)}` : `${stay} by ${w}`;
    case 'bluff': case 'pot': return `folds out ${w}`;
    // before the river the same hand can also bet and make this one give up
    case 'split': return by && !river && by.folds > by.splits ? `folds out ${w} before it can bluff or split the pot` : `folds out ${w}, which would split the pot`;
    // what the folded hands would have done: caught up and won the
    // showdown, or made the hand fold later (a bluff, or a card that helped)
    case 'denial': return base === 'fold' ? `folds out ${w}` : `folds out ${w} before ${river ? `${one ? 'it' : 'they'} can bluff` : by && by.folds > 0.5 * by.loses ? `${one ? 'it' : 'they'} can bluff or catch up` : 'a free card'}`;
    case 'draw':
      if (!told) return `called by ${w}, and still ${base === 'fold' ? 'comes out ahead' : `does better than after a ${base}`}`;
      if (chops(by)) return `${stay} by ${w}, and splits ${base === 'fold' ? 'the pot' : 'a bigger pot'}`;
      if (bothWays(by)) return wins;
      return `${stay} by ${w}, with a bigger pot for when it ${sort === 'draw' ? 'hits' : 'improves'}`;
    case 'later': return bothWays(by) ? wins : river ? `raised by ${w}, ${one ? 'which folds' : 'which fold'} to a raise back`
      : `${stay} by ${w}, ${one ? 'which folds' : 'which fold'} ${stay === 'raised' ? 'to a raise back' : 'to a later bet'}`;
    case 'block':
      if (base === 'fold') return `${stay} by ${w}, and still comes out ahead`;
      return by ? `${stay} by ${w}, and loses less than after a ${base}` : `loses less to ${w} than after a ${base}`;
    case 'lost': return `folds out ${w}, which ${one ? 'pays' : 'pay'} more after a ${base}`;
    case 'pays': return `called by better: ${words(true)}`;
    case 'bloat':
      // on the river the same hand's call splits the pot: only the rake grows
      if (river && w === SAME_NAME) return `called by ${w}: the split pot pays more rake`;
      if (cost === 'less') return `called by ${w}, which ${one ? 'pays' : 'pay'} more after a ${base}`;
      if (cost === 'loses' && !river && !kinds?.some(k => k.g === SAME_HAND)) return `called by ${w}, and loses a bigger pot when ${one ? 'it gets' : 'they get'} there`;
      return cost === 'folds' ? `called by ${w}, and has to fold a bigger pot later` : `called by ${w}, and the bigger pot costs it later`;
    case 'raised': {
      // how often the hand gives up to the raise (a check from before that
      // was kept: whether giving up is most of the cost)
      const often = by?.meets > 0 ? by.givesUp / by.meets : cost === 'folds' ? 1 : 0;
      const worse = kinds?.length && kinds.every(k => k.sure === 1);
      return `raised by ${worse ? `worse: ${words(true)}` : w}${often >= 0.8 ? ', and has to fold' : often >= 0.2 ? ', and sometimes has to fold' : ''}`;
    }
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
  const names = namesOf(agg, worst ? [...main, worst] : main, { own: opts.own });
  const line = part => ({ part, text: partText(part, names[part], { ...opts, how: agg.how?.[part] }) });
  return { gains: main.map(line), cost: worst ? line(worst) : null };
}

/** Shares as whole percents that add up to 100. */
export function percents(shares) {
  const x = shares.map(v => (100 * v) / shares.reduce((s, y) => s + y, 0)), n = x.map(Math.floor);
  const left = 100 - n.reduce((s, y) => s + y, 0);
  for (const k of [...n.keys()].sort((a, b) => (x[b] - n[b]) - (x[a] - n[a])).slice(0, left)) n[k]++;
  return n;
}

/** What the other player does against the action and where that leaves the
 *  hand, in a sentence or two, or '' where the server did not say: "They fold
 *  47%, call 50% and raise 3%. You are ahead of 22% of the hands that stay
 *  in." `they`, `you`: who that is ("BB", "AKs"; by default the words of the
 *  opened hand, which speaks to the player). `closes`: a call against a
 *  fold, where the hands are the ones that bet. */
export function factsText(kinds, { closes = false, they = null, you = null } = {}) {
  const pct = x => (x < 0.005 ? 'none' : x >= 0.995 ? 'all' : `${Math.round(100 * x)}%`);
  const am = you ? `${you} is` : 'You are';
  const all = total(does(kinds, () => true));
  if (!(all > 0.5)) return '';
  if (closes) {
    const s = sideShares(kinds, [0, 1, 2]);
    return `${am} ahead of ${pct(s.ahead)} of ${they ? `${they}’s` : 'their'} range here${s.level >= 0.1 ? ` and level with ${pct(s.level)}` : ''}.`;
  }
  const n = percents(does(kinds, () => true));
  const verbs = they ? ['folds', 'calls', 'raises'] : ['fold', 'call', 'raise'];
  const said = [0, 1, 2].filter(k => n[k] > 0).map(k => `${verbs[k]} ${n[k]}%`);
  const first = said.length === 1 ? `${they || 'They'} always ${verbs[n.indexOf(100)]}.` : `${they || 'They'} ${listOf(said)}.`;
  const s = n[1] + n[2] >= 2 ? sideShares(kinds, [1, 2]) : null;
  return s ? `${first} ${am} ahead of ${pct(s.ahead)} of the hands that stay in${s.level >= 0.1 ? ` and level with ${pct(s.level)}` : ''}.` : first;
}

/** Under this many combos a kind of hand gets no line: too few to say much. */
export const MIN_COMBOS = 2;
/** Betting less often than this, a kind of hand "mostly checks". */
export const QUIET = 0.1;

/** The kinds of hand that get a line, in GROUPS' order, with their `hands`
 *  and the classes that make up most of them (`examples`).
 *  `groupOf(hand, index)`: the hand's own group. */
export function kindsOf(hands, groupOf) {
  const by = new Map();
  hands.forEach((h, i) => {
    if (!h.parts || h.reach <= 1e-9) return;
    const g = groupOf(h, i);
    if (!by.has(g)) by.set(g, []);
    by.get(g).push(h);
  });
  return GROUPS.flatMap(([key, title], g) => {
    const hs = by.get(g) || [];
    const combos = hs.reduce((s, h) => s + h.reach, 0);
    if (combos < MIN_COMBOS) return [];
    const cls = new Map();
    for (const h of hs) { const c = classLabel(h.c1, h.c2); cls.set(c, (cls.get(c) || 0) + h.reach); }
    const examples = [...cls].sort((a, b) => b[1] - a[1]).slice(0, 3).map(c => c[0]);
    return [{ key, title, examples, combos, own: g, hands: hs }];
  });
}

/** One line per kind of hand. `groupOf`: see kindsOf. */
export function handTypeRows(hands, groupOf, opts = {}) {
  return kindsOf(hands, groupOf).map(({ hands: hs, ...kind }) => {
    const agg = combine(hs), own = kind.own;
    const quiet = agg.bet < QUIET;
    return {
      ...kind, bet: agg.bet, quiet,
      shares: sharesOf(agg.parts), main: mainOf(agg.parts), parts: agg.parts,
      // the kind of bet these hands make (none for hands that hardly make it)
      type: quiet ? null : betType(agg.parts, { ...opts, own }),
      ...storyOf(agg, { ...opts, own }),
    };
  });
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

/** This many lines in one split, and this many when what is left out would
 *  weigh about as much as a line that is there. */
const ROWS = 5, MOST_ROWS = 6;
/** A line under this share of the biggest one, or of the pot, says little. */
const SMALL_ROW = 0.1, SMALL_POT = 0.01;

/** A raise against a fold wins the pot from every hand that folds, whichever
 *  is ahead: its folds are one line ('pot'). */
export const POT_PARTS = ['denial', 'bluff', 'split'];
function withPot(agg, { base, closes }) {
  if (base !== 'fold' || closes) return agg;
  const parts = { ...agg.parts, pot: 0 }, who = { ...agg.who }, how = { ...agg.how }, pot = new Map();
  for (const n of POT_PARTS) {
    parts.pot += parts[n] || 0;
    for (const [g, x] of who[n] || []) pot.set(g, (pot.get(g) || 0) + x);
    parts[n] = 0;
  }
  who.pot = pot;
  return { ...agg, parts, who, how };
}

/** The rows of the one-hand popup: gains first, then costs, biggest first; at
 *  most ROWS of them, and none that is small beside the biggest or the pot
 *  (`opts.pot`), unless the rows would not add up to the difference without
 *  it. What the others still bring together is one last row ('rest', its
 *  `parts` what is in it). `opts.hands`: the combos `agg` was
 *  made of; a row that is true of only some of them then says which (`only`,
 *  see partCombos). */
export function popRows(agg, opts = {}) {
  const a = withPot(agg, opts);
  const size = n => Math.abs(a.parts[n]);
  const all = ['pot', ...ALL_PARTS].filter(n => a.parts[n]).sort((x, y) => size(y) - size(x));
  const max = all.length ? size(all[0]) : 0;
  if (!(max > 1e-6)) return [];
  const small = Math.max(0.005, SMALL_ROW * max, SMALL_POT * (opts.pot || 0));
  const keep = all.filter((n, k) => k === 0 || (k < ROWS && size(n) >= small));
  const left = all.slice(keep.length);
  // enough to miss when the rows are added up
  const net = Math.abs(all.reduce((s, n) => s + a.parts[n], 0));
  const missed = Math.max(0.05, Math.min(0.04 * max, 0.2 * net));
  const sumOf = ns => ns.reduce((s, n) => s + a.parts[n], 0);
  while (left.length && Math.abs(sumOf(left)) >= missed && (keep.length < ROWS ||
    (keep.length < MOST_ROWS && Math.abs(sumOf(left)) > 0.75 * size(keep[keep.length - 1])))) keep.push(left.shift());
  const sum = sumOf(left);
  // a row for the rest is no shorter than the one line that is most of it
  const alone = Math.abs(sum) >= missed && Math.abs(sumOf(left.slice(1))) < Math.max(missed, 0.25 * Math.abs(sum));
  const shown = alone ? [...keep, left[0]] : keep;
  shown.sort((x, y) => (a.parts[y] > 0) - (a.parts[x] > 0) || size(y) - size(x));
  const names = namesOf(a, shown, { n: 3, own: opts.own, closes: opts.closes });
  const label = part => partLabel(part, { ...opts, how: a.how?.[part] });
  const rows = shown.map(part => ({
    part, label: label(part), amount: a.parts[part], width: size(part) / max,
    text: partText(part, names[part], { ...opts, how: a.how?.[part] }),
    only: opts.hands && part !== 'pot' ? partCombos(opts.hands, part) : null,
    // what a cost comes from, for the tip of the line (whoAbout)
    cost: a.parts[part] < 0 ? costsBy(howOf(a.how?.[part])) : null,
  }));
  if (!alone && Math.abs(sum) >= missed) {
    rows.push({ part: 'rest', label: 'The rest', amount: sum, width: Math.abs(sum) / max, text: 'smaller gains and costs', only: null, cost: null,
      parts: left.map(n => ({ label: label(n), amount: a.parts[n] })) });
  }
  return rows;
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
    .map(h => ({ hand: h, type: betType(h.parts, { ...opts, own: groupOf(h) }) })).filter(c => c.type);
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
    return { hands: hs, type: betType(combine(hs).parts, { ...opts, sort }), sub: comboSubset(hs, all) };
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
 *  smaller one. `size`: the bet as a share of the pot, null when its label
 *  does not say. */
export function verbsOf(target, base) {
  const share = (/\(([\d.]+)%\)/.exec(target?.label || '') || [])[1];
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
  return { ...act, ...rest, size: share ? share / 100 : null };
}

/** A hand that takes an action more often than this and less often than
 *  1 - this does both. */
export const MIXES = 0.03;

/** The last line of the one-hand popup: which of the two earns more, and what
 *  the other player does (factsText). */
export function popFoot(agg, hand, verbs) {
  const facts = factsText(agg.kinds, { they: verbs.other || null, you: hand });
  const text = balanceText(agg.bet, { ...netOf(agg.parts), fold: agg.fold }, hand, verbs);
  return facts ? `${text} ${facts}` : text;
}

/** Two actions that earn a hand the same, near enough: a small part of what
 *  the gains and costs come to, and never more than a hundredth of the pot
 *  (`pot`; a raise's gains run to many times that). */
export const evens = ({ gains, net }, pot = Infinity) => Math.abs(net) <= Math.max(0.01, Math.min(0.06 * gains, 0.01 * pot));

/** Which of the two earns more. `bet`: how often the hand bets; `verbs.other`:
 *  the other player's name, `verbs.pot`: the pot. A hand that does both earns
 *  the same either way; how often it bets is what balance decides.
 *  `sums.fold`: how often it folds. A hand that always does has no use for
 *  either, so neither is called better. */
export function balanceText(bet, sums, hand, verbs) {
  const upper = t => t[0].toUpperCase() + t.slice(1);
  if (sums.fold >= 1 - MIXES) {
    const [less, more] = sums.net > 0 ? [verbs.doing, verbs.basing] : [verbs.basing, verbs.doing];
    return `Folding is best, so ${hand} always folds. ${evens(sums, verbs.pot) ? `${upper(verbs.doing)} and ${verbs.basing} are about equally bad.`
      : `${upper(less)} is less bad than ${more}.`}`;
  }
  if (evens(sums, verbs.pot)) {
    return bet > MIXES && bet < 1 - MIXES
      ? `${upper(verbs.doing)} and ${verbs.basing} earn ${hand} the same, so it does both. ` +
        `Balance sets how often: it ${verbs.does} just often enough that ${verbs.other || 'the other player'} cannot gain by answering differently.`
      : `${upper(verbs.doing)} and ${verbs.basing} earn ${hand} about the same.`;
  }
  if (sums.net > 0) {
    return bet >= 1 - MIXES ? `${upper(verbs.doing)} is better, so ${hand} always ${verbs.does}.`
      : `${upper(verbs.doing)} is better for the ${hand} combos that do it.`;
  }
  return `${upper(verbs.basing)} is better, so ${hand} ${verbs.rest}.`;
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
