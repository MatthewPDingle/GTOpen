// My Hands: the leaks. Every checked decision of the user is put in a group
// (the spot it was made in, its street, the line that led to it, or what the
// user held), and a group's mistakes of one kind make one leak: "BB against a
// BTN open: you fold too often", with how often the user does it, how often
// the solve does with the very same cards, and what it cost.
//
// Pure, no page (`node tools/test_hand_leaks.mjs`). The rows are the list's
// own (`rowsOf` in my_hands.js: `{ hand, entries, any }`, each entry with its
// checked decision `d`).

import { counted, bestAction, mixOf, STREET_NAME } from './hand_check.js';
import { RARE_STEP } from './preflop_reach.js';
import { spotOf } from './hand_filter.js';
import { classify } from './classify.js';
import { cardFromString } from './cards.js';

/** After the flop an action counts as solved from this share of the range. */
const PLAYED = 0.05;
/** The user does it "too often" from this many points over the solve. */
export const OFTEN = 0.02;

/** The ways to group the decisions, with the button's words. */
export const GROUPS = [['spot', 'SPOT'], ['street', 'STREET'], ['line', 'LINE'], ['held', 'WHAT YOU HELD']];

const RANKS = '23456789TJQKA';
const STREET_KEY = { pre: 'pre', 0: 'flop', 1: 'turn', 2: 'river' };
const STREET_LOW = { 0: 'flop', 1: 'turn', 2: 'river' };

/** "a BTN open", "an HJ open": the article by how the seat's name is said. */
export const article = pos => (/^[AEFHILMNORSX]/i.test(pos || '') ? 'an' : 'a');

// The kind of an action as the leaks count it: a bet where nobody has bet
// yet after the flop, a raise everywhere else; an all-in is one of the two.
function kindOf(action, d) {
  const k = action?.kind;
  if (k === 'fold' || k === 'check' || k === 'call') return k;
  return d.street !== 'pre' && d.actions.some(a => a.kind === 'check') ? 'bet' : 'raise';
}

// ------------------------------------------------------------- the spot --

// The order of play after the flop: the blinds, then the seats in order.
function afterFlopOrder(hand) {
  const blinds = hand.n === 2 ? [1, 0] : [hand.n - 2, hand.n - 1];
  return [...blinds, ...hand.seats.map((_, i) => i).filter(i => !blinds.includes(i))];
}

// One past-tense word for what the user did on a street.
const PAST = { check: 'checked', bet: 'bet', call: 'called', raise: 'raised', fold: 'folded' };
const DONE = {
  'check,call': 'check-called', 'check,raise': 'check-raised', 'bet,call': 'bet and called a raise',
  'check,raise,call': 'check-raised and called', 'bet,raise': 'bet and raised again',
};
function didOn(acts) {
  return DONE[acts.join(',')] || acts.map(a => PAST[a] || a).join(', then ');
}

const HELD_PRE = cards => {
  const [a, b] = cards.map(c => RANKS.indexOf(c[0])).sort((x, y) => y - x);
  const suited = cards[0][1] === cards[1][1];
  if (a === b) return 'a pocket pair';
  if (a >= 8 && b >= 8) return suited ? 'suited high cards' : 'offsuit high cards';
  if (a === 12) return suited ? 'a suited ace' : 'an offsuit ace';
  if (suited) return a - b <= 2 ? 'suited connectors' : 'other suited cards';
  return 'other offsuit cards';
};
const MADE_WORDS = {
  sf: 'a straight or better', quads: 'a straight or better', boat: 'a straight or better', flush: 'a straight or better', straight: 'a straight or better',
  set: 'a set or trips', trips: 'a set or trips', two_pair: 'two pair', overpair: 'an overpair', top_pair: 'top pair',
  underpair: 'a pair below top pair', second_pair: 'a pair below top pair', third_pair: 'a pair below top pair', weak_pair: 'a pair below top pair',
};
const DRAW_WORDS = { combo: 'a flush draw', nut_fd: 'a flush draw', fd: 'a flush draw', oesd: 'a straight draw', gutshot: 'a gutshot' };
function heldAfter(cards, board) {
  let c;
  try { c = classify(board.map(cardFromString), cardFromString(cards[0]), cardFromString(cards[1])); } catch { return 'no pair'; }
  return MADE_WORDS[c.made] || DRAW_WORDS[c.draw] || 'no pair';
}

/**
 * Where each of the user's decisions was made, one per entry of the hand's
 * timeline and in its order: `{ street, spot, line, held }`, each a short
 * phrase that reads before a colon.
 */
export function contexts(hand) {
  const out = [];
  if (!(hand.hero >= 0)) return out;
  const pos = p => hand.seats[p]?.pos || 'a player';
  const me = pos(hand.hero);
  const order = afterFlopOrder(hand);
  const later = (a, b) => order.indexOf(a) > order.indexOf(b);
  const known = hand.cards?.length === 2;

  // before the flop
  let level = 0, raiser = -1, limpers = 0, callers = 0, mine = [];
  for (const s of hand.pre) {
    const raise = s.a === 'raise' || s.a === 'bet';
    if (s.p === hand.hero) {
      let what, line;
      if (level === 0) {
        what = limpers ? `${me}, behind ${limpers === 1 ? 'a limper' : 'limpers'}` : `${me}, folded to you`;
        line = limpers ? 'behind limpers' : 'folded to you';
      } else if (level === 1) {
        if (mine.includes('call') || mine.includes('check')) { what = `${me}, you limped and were raised`; line = 'you limped and were raised'; }
        else {
          what = `${me} against ${article(pos(raiser))} ${pos(raiser)} open${callers ? (callers === 1 ? ' and a caller' : ' and callers') : ''}`;
          line = 'against an open';
        }
      } else if (level === 2) {
        if (mine.includes('raise')) {
          what = `Your open was 3-bet, ${later(hand.hero, raiser) ? 'in position' : 'out of position'}`;
          line = 'your open was 3-bet';
        } else { what = 'Against an open and a 3-bet'; line = 'against an open and a 3-bet'; }
      } else {
        what = level === 3 ? 'Facing a 4-bet' : 'Facing a 5-bet or more';
        line = level === 3 ? 'facing a 4-bet' : 'facing a 5-bet or more';
      }
      out.push({ street: 'Preflop', spot: what, line: `Preflop, ${line}`, held: known ? `Preflop, with ${HELD_PRE(hand.cards)}` : 'Preflop' });
      mine.push(raise ? 'raise' : s.a);
    }
    if (raise) { level++; raiser = s.p; callers = 0; }
    else if (s.a === 'call') { if (level === 0) limpers++; else callers++; }
  }

  // after it: what the user had done on each street, and how the street ended
  const part = spotOf(hand);
  const before = part.pot === 'unraised' ? 'nobody raised before the flop'
    : `${part.part === 'raiser' ? 'you raised' : 'you called'} before the flop${part.pot === '3bet' ? ' (3-bet pot)' : part.pot === '4bet' ? ' (4-bet pot)' : ''}`;
  const beforeLine = part.pot === 'unraised' ? 'in an unraised pot' : `after you ${part.part === 'raiser' ? 'raised' : 'called'} before the flop`;
  const others = order.filter(p => p !== hand.hero);
  const done = [];   // the user's own actions, street by street
  let ended = '';    // how the last street ended, from the user's side
  // what a street's chips come to once the part nobody called has gone back
  const matched = put => {
    const sorted = [...put].sort((a, b) => b - a);
    const cap = sorted[1] ?? sorted[0] ?? 0;
    return put.reduce((sum, x) => sum + Math.min(x, cap), 0);
  };
  const putPre = [...hand.posts];
  for (const s of hand.pre) if (s.to != null) putPre[s.p] = s.to;
  let pot = hand.ante * hand.n + matched(putPre);   // the pot the street begins with
  [[0, hand.flop, 3], [1, hand.turn, 4], [2, hand.river, 5]].forEach(([street, steps, need]) => {
    if (hand.board.length < need) return;
    const name = STREET_NAME[street];
    // in position: the user acts after everybody still to act on this street
    const live = new Set(steps.map(s => s.p));
    const ip = others.filter(p => live.has(p)).every(p => later(hand.hero, p));
    const where = ip ? 'in position' : 'out of position';
    const put = hand.seats.map(() => 0);
    let aggressor = -1, mineHere = [], lastRaise = false;
    const heldHere = known ? `${name}, with ${heldAfter(hand.cards, hand.board.slice(0, need))}` : name;
    for (const s of steps) {
      const raise = s.a === 'raise' || s.a === 'bet';
      if (s.p === hand.hero) {
        const top = Math.max(...put), facing = Math.max(0, top - put[s.p]);
        let what;
        if (facing > 0) {
          if (mineHere.includes('bet') || mineHere.includes('raise')) what = 'your bet was raised';
          else {
            // the bet against the pot it was made into
            const potBefore = pot + put.reduce((a, b) => a + b, 0) - top;
            const share = potBefore > 0 ? top / potBefore : 1;
            what = `facing a bet of ${share <= 0.55 ? 'half the pot or less' : share <= 1.05 ? 'more than half the pot' : 'more than the pot'}`;
          }
        } else if (street === 0) what = before;
        else what = ended;
        const lineWords = street === 0 ? beforeLine
          : `after you ${done.map((acts, i) => `${didOn(acts)} the ${STREET_LOW[i]}`).join(' and ')}`;
        out.push({ street: name, spot: `${name}, ${where}, ${what}`, line: `${name}, ${lineWords}`, held: heldHere });
        mineHere.push(s.a);
      }
      if (raise) { aggressor = s.p; lastRaise = s.a === 'raise'; }
      if (s.to != null) put[s.p] = s.to;
    }
    done.push(mineHere);
    pot += matched(put);
    const low = STREET_LOW[street];
    ended = aggressor < 0 ? `after the ${low} was checked through`
      : aggressor === hand.hero ? `after your ${low} ${lastRaise ? 'raise' : 'bet'} was called`
      : `after you called a ${low} ${lastRaise ? 'raise' : 'bet'}`;
  });
  return out;
}

// ---------------------------------------------------------------- facts --

const kept = new WeakMap();
/**
 * What the leaks need of each checked decision of a row:
 * `{ id, k, day, street, where: { spot, street, line, held }, did, kinds,
 *    mix, loss, best }`: `k` the entry's place in the row, `did` the kind of
 * the user's action, `kinds` the kinds that could be taken, `mix` the solve's
 * share of each kind with the user's very cards (null when the solve does not
 * bring those cards there), `best` the kind the solve likes best when the
 * decision is a mistake.
 */
export function factsOf(row) {
  if (kept.has(row)) return kept.get(row);
  const out = [];
  const where = row.entries.some(e => e.d) ? contexts(row.hand) : [];
  row.entries.forEach((e, k) => {
    const d = e.d, at = where[k];
    if (!d || !at || !Number.isFinite(d.loss) || !d.actions?.[d.chosen]) return;
    const kinds = new Set(d.actions.map(a => kindOf(a, d)));
    const did = kindOf(d.actions[d.chosen], d);
    const m = mixOf(d);
    let mix = null;
    if (m) {
      mix = {};
      d.actions.forEach((a, i) => { const kind = kindOf(a, d); mix[kind] = (mix[kind] || 0) + (m[i] || 0); });
    }
    const loss = counted(d);
    let best = null;
    if (loss > 0) {
      const b = bestAction(d, d.street === 'pre' ? RARE_STEP : PLAYED);
      if (b >= 0 && b !== d.chosen) best = kindOf(d.actions[b], d);
    }
    out.push({ id: row.hand.id, k, day: (row.hand.date || '').slice(0, 10), street: STREET_KEY[d.street], where: at, did, kinds, mix, loss, best });
  });
  kept.set(row, out);
  return out;
}

// ---------------------------------------------------------------- leaks --

const DOES = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise' };

/** A leak's second half in words: "you fold too often". */
export function leakWords(kind, size, you, solve) {
  if (size) return `you ${DOES[kind]} the wrong size`;
  if (you == null || solve == null || you - solve >= OFTEN) return `you ${DOES[kind]} too often`;
  return `you ${DOES[kind]} the wrong hands`;
}

/**
 * The leaks of these rows, grouped `by` 'spot', 'street', 'line' or 'held'.
 * `{ leaks, lost, hands, decisions }`; a leak is
 * `{ key, where, kind, size, what, times, you, solve, mistakes, lost, per100,
 *    ids, at }`:
 * - `times` the decisions of the group where the action could be taken;
 * - `you` / `solve` how often it was taken there, by the user and by the
 *   solve with the same cards (null when the solve never held them);
 * - `mistakes` and `lost` the times it was a mistake and what those cost;
 * - `ids` the hands of those mistakes, `at[id]` the entry to open each at.
 * Costliest first.
 */
export function leaksOf(rows, by = 'spot') {
  const groups = new Map();   // where -> kind -> tally
  const made = new Map();     // where|kind|size -> leak
  let lost = 0, hands = 0, decisions = 0;
  for (const row of rows) {
    if (!row.any) continue;
    hands++;
    for (const f of factsOf(row)) {
      decisions++;
      const where = f.where[by] || f.where.spot;
      let g = groups.get(where);
      if (!g) groups.set(where, g = {});
      for (const kind of f.kinds) {
        const t = g[kind] || (g[kind] = { times: 0, n: 0, you: 0, solve: 0 });
        t.times++;
        if (f.mix) { t.n++; t.solve += f.mix[kind] || 0; if (f.did === kind) t.you++; }
      }
      if (!(f.loss > 0)) continue;
      lost += f.loss;
      const size = f.best === f.did;
      const key = `${where}|${f.did}|${size ? 'size' : ''}`;
      let leak = made.get(key);
      if (!leak) made.set(key, leak = { key, where, street: f.street, kind: f.did, size, mistakes: 0, lost: 0, ids: [], at: {} });
      leak.mistakes++;
      leak.lost += f.loss;
      if (!(f.id in leak.at)) { leak.ids.push(f.id); leak.at[f.id] = f.k; }
    }
  }
  const leaks = [...made.values()].map(leak => {
    const t = groups.get(leak.where)[leak.kind];
    const you = !leak.size && t.n ? t.you / t.n : null, solve = !leak.size && t.n ? t.solve / t.n : null;
    return { ...leak, times: t.times, you, solve, what: leakWords(leak.kind, leak.size, you, solve), per100: hands ? leak.lost / hands * 100 : 0 };
  }).sort((a, b) => b.lost - a.lost || b.mistakes - a.mistakes || a.key.localeCompare(b.key));
  return { leaks, lost, hands, decisions };
}

/** The columns the leaks can be sorted by. */
export const LEAK_SORTS = {
  lost: l => l.lost,
  mistakes: l => l.mistakes,
  times: l => l.times,
  gap: l => (l.you == null ? -1 : Math.abs(l.you - l.solve)),
};
export function sortLeaks(leaks, key = 'lost', dir = -1) {
  const f = LEAK_SORTS[key] || LEAK_SORTS.lost;
  return [...leaks].sort((a, b) => (f(a) - f(b)) * dir || b.lost - a.lost || a.key.localeCompare(b.key));
}
