// Typing in a hand played at a real table: the rules of the game, no page
// (`node tools/test_live_hand.mjs`; the page is live_page.js).
//
// A hand being typed in (a DRAFT) is the game, the user's seat and cards, the
// stacks that are not the usual one, and a list of what happened, in order:
//   { game, hero, cards: ['Ah','Jh'], stacks: { seat: chips }, events, win, shown, id?, date? }
//   game   { seats, sb, bb, ante, straddle: '' | 'utg' | 'btn', straddleTo, stack }
//   events { k: 'act', p, a, to? }  a: fold / check / call / bet / raise
//          { k: 'cards', cards }    three for the flop, one for the turn, the river
// Amounts are CHIPS (dollars at the table), never bb; `to` is what the seat
// has in front of it once a bet or raise is made. A call has no amount: it is
// whatever there is to call, so a changed raise keeps the call behind it.
// Seats are counted in the order they act before the flop with no straddle,
// as everywhere in My Hands: the big blind is last.
//
// `play(draft, upto)` runs the events and says where the hand stands: whose
// move it is, what they may do, or which card is wanted. Everything else is
// built on it: `act`, `deal`, `skipTo`, `change` give a new draft and never
// touch the old one. `toHand(draft)` is the hand as `hand_history.js` would
// have read it from a file, which is all the rest of My Hands needs.

import { positionsFor } from './seat_names.js';

const r4 = x => Math.round(x * 1e4) / 1e4;
/** Chips to the cent. */
const cents = x => Math.round(x * 100) / 100;
const EPS = 1e-6;
const STREET_KEYS = ['pre', 0, 1, 2];
const LISTS = { pre: 'pre', 0: 'flop', 1: 'turn', 2: 'river' };
/** How many board cards each street needs, and what is asked for. */
const WANT = { 0: ['flop', 3], 1: ['turn', 1], 2: ['river', 1] };

/** The usual game of a new session. */
export const FIRST_GAME = { seats: 8, sb: 2, bb: 5, ante: 0, straddle: '', straddleTo: 10, stack: 1000 };

/** A game with everything in range, whatever was typed or kept. */
export function readGame(g) {
  const n = x => (Number.isFinite(+x) && +x > 0 ? cents(+x) : 0);
  const seats = Math.min(9, Math.max(2, Math.round(+g?.seats) || FIRST_GAME.seats));
  const bb = n(g?.bb) || FIRST_GAME.bb;
  const sb = Math.min(n(g?.sb) || cents(bb / 2), bb);
  const straddle = seats > 3 && (g?.straddle === 'utg' || g?.straddle === 'btn') ? g.straddle : '';
  return {
    seats, sb, bb, ante: Math.min(n(g?.ante), bb * 5), straddle,
    straddleTo: Math.max(n(g?.straddleTo) || 2 * bb, 2 * bb), stack: n(g?.stack) || bb * 100,
  };
}

/** The seat that straddles in this game, or -1. */
export const straddleSeat = game => (game.straddle === 'utg' ? 0 : game.straddle === 'btn' ? game.seats - 3 : -1);

export function newDraft(game, hero = null) {
  const g = readGame(game);
  return { game: g, hero: hero != null && hero < g.seats ? hero : null, cards: [], stacks: {}, events: [], win: [], shown: {} };
}

/** The next hand at the same table: the button has moved on by one seat. */
export function nextDraft(d) {
  return newDraft(d.game, d.hero == null ? null : (d.hero - 1 + d.game.seats) % d.game.seats);
}

/** What seat i had when the hand began. */
export const stackOf = (d, i) => (d.stacks[i] > 0 ? d.stacks[i] : d.game.stack);

function order(game, street) {
  const n = game.seats;
  const from = street === 'pre' ? (straddleSeat(game) + 1) % n : n === 2 ? 1 : n - 2;
  return Array.from({ length: n }, (_, i) => (from + i) % n);
}

/**
 * Where the hand stands after its first `upto` events:
 * `{ street, board, pot, put, stacks, live, step, turn, need, over, steps, high, raise, used, bad }`
 *  - `turn` the seat to act, or -1; `need` 'flop' / 'turn' / 'river' when a
 *    card is wanted, else null; `over` null, 'fold' (one player left) or
 *    'showdown';
 *  - `pot` the money in the middle, `put` what is in front of each seat (the
 *    middle has it all once a street is closed), `high` the most in front of
 *    a seat, `raise` the last raise's size;
 *  - `step` the last action as `replayFrames` has it, null after a card;
 *  - `steps` the actions street by street, `used` how many events fitted:
 *    `bad` is true when one did not (a stack or a raise before it changed).
 */
export function play(d, upto = d.events.length) {
  const g = d.game, n = g.seats;
  const live = Array(n).fill(true);
  const stacks = Array.from({ length: n }, (_, i) => Math.max(0, stackOf(d, i) - g.ante));
  let pot = Array.from({ length: n }, (_, i) => Math.min(g.ante, stackOf(d, i))).reduce((a, b) => a + b, 0);
  let put = Array(n).fill(0);
  const total = Array(n).fill(0);   // everything a seat paid, less what came back
  const pay = (i, to) => { const add = Math.min(stacks[i], to - put[i]); stacks[i] = cents(stacks[i] - add); put[i] = cents(put[i] + add); };
  pay(n - 2, g.sb); pay(n - 1, g.bb);
  const str = straddleSeat(g);
  if (str >= 0) pay(str, g.straddleTo);
  const posts = [...put];
  let high = Math.max(...put), raise = str >= 0 ? g.straddleTo : g.bb;
  let at = 0, acted = new Set(), step = null, board = [], need = null, over = null, turn = -1, used = 0;
  const steps = { pre: [], flop: [], turn: [], river: [] };
  const street = () => STREET_KEYS[at];
  const can = i => live[i] && stacks[i] > EPS;

  // the next seat with something to decide, clockwise from after seat `from`
  const next = from => {
    const ring = order(g, street()), k = from < 0 ? -1 : ring.indexOf(from);
    for (let j = 1; j <= n; j++) {
      const i = ring[(k + j) % n];
      if (!can(i)) continue;
      if (put[i] < high - EPS) return i;
      // nothing owed: they act once, unless nobody is left to act against
      if (!acted.has(i) && live.some((on, o) => on && o !== i && stacks[o] > EPS)) return i;
    }
    return -1;
  };
  const close = () => {
    // the part of a bet nobody called goes back, the rest goes to the middle
    const cap = [...put].sort((a, b) => b - a)[1] ?? 0;
    put.forEach((x, i) => {
      const back = Math.max(0, x - cap);
      stacks[i] = cents(stacks[i] + back); total[i] = cents(total[i] + x - back); pot = cents(pot + x - back);
    });
    put = Array(n).fill(0);
    high = 0; raise = g.bb; acted = new Set();
    if (live.filter(Boolean).length === 1) { over = 'fold'; return; }
    if (at === 3) { over = 'showdown'; return; }
    need = WANT[at][0];
  };
  turn = next(-1);
  if (turn < 0) close();

  for (const e of d.events.slice(0, upto)) {
    if (over) break;
    if (e.k === 'cards') {
      if (!need || e.cards.length !== WANT[at][1]) break;
      board = [...board, ...e.cards];
      need = null; step = null; at++;
      turn = next(-1);
      // everyone left is all-in: straight on to the next card
      if (turn < 0) close();
      used++;
      continue;
    }
    if (need || e.p !== turn) break;
    const p = e.p, owes = high - put[p] > EPS, before = put[p];
    const s = { p, a: e.a };
    if (e.a === 'fold') { if (!owes) break; live[p] = false; }
    else if (e.a === 'check') { if (owes) break; }
    else if (e.a === 'call') { if (!owes) break; pay(p, high); s.to = put[p]; }
    else {
      const to = Math.min(cents(e.to), cents(put[p] + stacks[p]));
      if (!(to > high + EPS)) break;
      s.a = high > EPS ? 'raise' : 'bet';
      raise = Math.max(raise, to - high);
      pay(p, to); high = put[p]; s.to = put[p];
      acted = new Set();
    }
    if (s.to != null && stacks[p] < EPS) s.allin = true;
    acted.add(p);
    steps[LISTS[street()]].push(s);
    step = { ...s, street: street(), added: cents(put[p] - before) };
    used++;
    turn = live.filter(Boolean).length === 1 ? -1 : next(p);
    if (turn < 0) close();
  }
  return {
    street: street(), board, pot, put, stacks, live, step, turn: over || need ? -1 : turn, need, over, steps, high, raise,
    posts, total, used, bad: used < Math.min(upto, d.events.length),
  };
}

/**
 * What the seat to act may do: `{ fold, check, call, allin, minTo, maxTo, pot, bet, sizes }`.
 * `call` is the chips it takes (0 when there is nothing to call), `maxTo`
 * everything they have; a raise is offered only when they have more than the
 * call. `sizes` are the bets people make there, `[{ to, tag }]`.
 */
export function choices(d, s = play(d)) {
  if (s.turn < 0) return null;
  const i = s.turn, have = cents(s.put[i] + s.stacks[i]);
  const owes = Math.max(0, cents(Math.min(s.high, have) - s.put[i]));
  const canRaise = have > s.high + EPS && s.live.some((on, o) => on && o !== i && (s.stacks[o] > EPS || s.put[o] > s.high + EPS));
  const pot = cents(s.pot + s.put.reduce((a, b) => a + b, 0));
  return {
    fold: owes > 0, check: owes === 0, call: owes, callAllin: owes > 0 && s.stacks[i] - owes < EPS,
    raise: canRaise, bet: s.high < EPS, minTo: Math.min(have, cents(s.high + s.raise)), maxTo: have, pot,
    sizes: canRaise ? sizesFor(d.game, s, have, pot) : [],
  };
}

// An amount people really put out: whole five-chips at 2/5, whole dollars in
// a small game, tenths of a big blind online.
function chips(x, bb) {
  const unit = bb >= 25 ? 25 : bb >= 5 ? 5 : bb >= 1 ? (x < 20 ? 1 : 5) : bb / 10;
  return cents(Math.max(unit, Math.round(x / unit) * unit));
}

function sizesFor(g, s, have, pot) {
  let want;
  if (s.street === 'pre') {
    const raised = s.steps.pre.some(x => x.a === 'raise');
    const base = straddleSeat(g) >= 0 ? g.straddleTo : g.bb;
    const limpers = s.steps.pre.filter(x => x.a === 'call').length;
    want = raised ? [3, 4, 5].map(k => [s.high * k, `${k}×`]) : [3, 4, 5].map(k => [base * (k + limpers), limpers ? '' : `${k}×`]);
  } else if (s.high > EPS) want = [2.5, 3, 4].map(k => [s.high * k, `${k}×`]);
  else want = [33, 50, 75, 100].map(k => [pot * k / 100, k === 100 ? 'pot' : `${k}%`]);
  const out = [], least = Math.min(have, s.high + s.raise);
  for (const [x, tag] of want) {
    const to = chips(x, g.bb);
    if (to < least - EPS || to >= have - EPS || out.some(o => o.to === to)) continue;
    out.push({ to, tag });
  }
  return out;
}

// ------------------------------------------------------------- changes --

const withEvents = (d, events) => ({ ...d, events });

/** Keeps the events that still fit, in order, and drops the rest. */
export function refit(d) {
  const { used } = play(d);
  return used < d.events.length ? withEvents(d, d.events.slice(0, used)) : d;
}

/** The seat to act does `a` (`to` for a bet or a raise). `at`: in place of event `at`. */
export function act(d, a, to, at = null) {
  const base = at == null ? d : withEvents(d, d.events.slice(0, at));
  const s = play(base);
  if (s.turn < 0) return d;
  const e = { k: 'act', p: s.turn, a };
  if (a === 'bet' || a === 'raise') e.to = cents(to);
  if (play(withEvents(base, [...base.events, e])).bad) return d;
  return at == null ? withEvents(d, [...d.events, e]) : put(d, at, e);
}

/** The cards that were wanted. `at`: in place of event `at`. */
export function deal(d, cards, at = null) {
  const base = at == null ? d : withEvents(d, d.events.slice(0, at));
  const e = { k: 'cards', cards: [...cards] };
  if (play(withEvents(base, [...base.events, e])).bad) return d;
  return at == null ? withEvents(d, [...d.events, e]) : put(d, at, e);
}

// Event `at` changed: what came after it stays as far as it still fits.
function put(d, at, e) {
  return refit(withEvents(d, [...d.events.slice(0, at), e, ...d.events.slice(at + 1)]));
}

/** The cards that cannot be picked now: the user's, the board's and the shown ones, less those of event `at`. */
export function usedCards(d, at = null) {
  const out = new Set(d.cards);
  d.events.forEach((e, i) => { if (e.k === 'cards' && i !== at) e.cards.forEach(c => out.add(c)); });
  Object.values(d.shown).forEach(list => list.forEach(c => out.add(c)));
  return out;
}

/**
 * On to seat `to`: everyone between folds, or checks when there is nothing
 * to call. It never acts for the user: it stops at their seat. Null when
 * that seat has no move coming on this street.
 */
export function skipTo(d, to) {
  let now = d;
  for (let k = 0; k < d.game.seats * 2; k++) {
    const s = play(now);
    if (s.turn < 0) return null;
    if (s.turn === to) return now === d ? null : now;
    if (s.turn === d.hero) return now === d ? null : now;
    now = act(now, choices(now, s).fold ? 'fold' : 'check');
  }
  return null;
}

/** Can the seats between be skipped to reach seat `to`? */
export const canSkipTo = (d, to) => to !== play(d).turn && skipTo(d, to) != null && play(skipTo(d, to)).turn === to;

/** Everyone still to act folds (or checks) round to the end of the street, or to the user. */
export function restFold(d) {
  let now = d;
  for (let k = 0; k < d.game.seats * 2; k++) {
    const s = play(now);
    if (s.turn < 0 || s.turn === d.hero || s.street !== play(d).street) break;
    now = act(now, choices(now, s).fold ? 'fold' : 'check');
  }
  return now === d ? null : now;
}

/** Another seat or another number of seats is another hand: what happened starts again. */
export function setGame(d, change) {
  const game = readGame({ ...d.game, ...change });
  if (game.seats !== d.game.seats) {
    // the user keeps their place counted from the button and blinds
    const hero = d.hero == null ? null : Math.max(0, d.hero + game.seats - d.game.seats);
    return { ...newDraft(game, hero), cards: d.cards, id: d.id, date: d.date };
  }
  return refit({ ...d, game });
}
export const setHero = (d, hero) => ({ ...d, hero });
export function setStack(d, i, chipsNow) {
  const stacks = { ...d.stacks };
  if (chipsNow > 0) stacks[i] = cents(chipsNow); else delete stacks[i];
  return refit({ ...d, stacks });
}

// --------------------------------------------------------- the finished hand --

/** Has the user acted, and is it not their move? Then there is something to check. */
export function ready(d, s = play(d)) {
  if (d.hero == null || d.cards.length !== 2) return false;
  if (s.turn === d.hero) return false;
  return d.events.some(e => e.k === 'act' && e.p === d.hero);
}

/** What is still missing, in a few words for the button that waits for it. */
export function missing(d, s = play(d)) {
  if (d.hero == null) return 'Pick your seat first.';
  if (d.cards.length !== 2) return 'Pick your two cards first.';
  if (s.turn === d.hero) return 'It is your move: say what you did.';
  return ready(d, s) ? '' : 'Say what you did in the hand first.';
}

/** Who can have won: the seats still in. */
export const contenders = s => s.live.map((on, i) => (on ? i : -1)).filter(i => i >= 0);

// The pot shared among the winners, side pots and all: a winner takes from
// each layer of the pot they paid into. Null when a layer has no winner in it
// and more than one player who could have it.
function share(d, s, win) {
  const n = d.game.seats;
  const ante = Array.from({ length: n }, (_, i) => Math.min(d.game.ante, stackOf(d, i)));
  const paid = s.total.map((x, i) => cents(x + s.put[i] + ante[i]));
  const won = {};
  let from = 0;
  for (const top of [...new Set(paid.filter((x, i) => s.live[i] && x > 0))].sort((a, b) => a - b)) {
    const layer = paid.reduce((sum, x) => sum + Math.max(0, Math.min(x, top) - from), 0);
    const inIt = contenders(s).filter(i => paid[i] >= top - EPS);
    const takers = inIt.length === 1 ? inIt : inIt.filter(i => win.includes(i));
    if (layer > EPS) {
      if (!takers.length) return null;
      for (const i of takers) won[i] = (won[i] || 0) + layer / takers.length;
    }
    from = top;
  }
  // what a folded player put in above every player still in (a big blind's
  // dead money under a short all-in) goes with the last layer
  const rest = paid.reduce((sum, x) => sum + Math.max(0, x - from), 0);
  if (rest > EPS) { const last = Object.keys(won); for (const i of last) won[i] += rest / last.length; }
  return won;
}

/** The draft as a hand of My Hands (`hand_history.js`), amounts in bb. */
export function toHand(d, { id = d.id, date = d.date } = {}) {
  const g = d.game, n = g.seats, s = play(d), bb = x => r4(x / g.bb);
  const pos = positionsFor(n);
  const steps = list => list.map(x => ({ p: x.p, a: x.a, ...(x.to != null ? { to: bb(x.to) } : {}), ...(x.allin ? { allin: true } : {}) }));
  const hand = {
    id, date, bb: g.bb, n,
    seats: pos.map((name, i) => ({ pos: name, stack: bb(stackOf(d, i)) })),
    hero: d.hero ?? -1, cards: [...d.cards], ante: bb(g.ante), posts: s.posts.map(bb),
    pre: steps(s.steps.pre), flop: steps(s.steps.flop), turn: steps(s.steps.turn), river: steps(s.steps.river),
    board: [...s.board], odd: null, typed: true,
  };
  const str = straddleSeat(g);
  if (str >= 0) hand.straddle = { seat: str, to: bb(g.straddleTo) };
  const win = s.over === 'fold' ? contenders(s) : d.win.filter(i => s.live[i]);
  const won = win.length ? share(d, s, win) : null;
  const shown = Object.fromEntries(Object.entries(d.shown).filter(([i, c]) => s.live[i] && +i !== d.hero && c.length === 2));
  if (won) {
    hand.end = { won: Object.fromEntries(Object.entries(won).map(([i, x]) => [i, bb(x)])) };
    if (s.over !== 'fold' && Object.keys(shown).length) {
      hand.end.shown = shown;
      if (s.live[d.hero]) hand.end.shown = { ...shown, [d.hero]: [...d.cards] };
    }
  } else if (d.hero != null && !s.live[d.hero]) {
    // the user folded and did not say who won: what the hand cost them is known
    hand.end = { won: {} };
  }
  return hand;
}

/** A typed hand back as a draft, to change it (`toHand` the other way). */
export function draftOf(hand, usual = 0) {
  const chipsOf = x => cents(x * hand.bb), n = hand.n;
  const stacks = hand.seats.map(s => chipsOf(s.stack));
  // the usual stack is the one most seats have
  const count = new Map();
  for (const x of stacks) count.set(x, (count.get(x) || 0) + 1);
  const stack = usual > 0 ? usual : [...count].sort((a, b) => b[1] - a[1])[0][0];
  const str = hand.straddle;
  const game = readGame({
    seats: n, sb: chipsOf(hand.posts[n - 2]), bb: hand.bb, ante: chipsOf(hand.ante || 0), stack,
    straddle: !str ? '' : str.seat === 0 ? 'utg' : 'btn', straddleTo: str ? chipsOf(str.to) : 2 * hand.bb,
  });
  const events = [];
  [hand.pre, hand.flop, hand.turn, hand.river].forEach((list, k) => {
    if (k > 0) {
      const cards = k === 1 ? hand.board.slice(0, 3) : hand.board.slice(1 + k, 2 + k);
      if (cards.length) events.push({ k: 'cards', cards });
    }
    for (const x of list) events.push({ k: 'act', p: x.p, a: x.a, ...(x.a === 'bet' || x.a === 'raise' ? { to: chipsOf(x.to) } : {}) });
  });
  const shown = { ...(hand.end?.shown || {}) };
  delete shown[hand.hero];
  return refit({
    ...newDraft(game, hand.hero), cards: [...hand.cards], events, id: hand.id, date: hand.date,
    stacks: Object.fromEntries(stacks.map((x, i) => [i, x]).filter(([, x]) => x !== game.stack)),
    win: Object.entries(hand.end?.won || {}).filter(([, x]) => x > 0).map(([i]) => +i), shown,
  });
}

/** A draft kept by the browser, or null when it cannot be one. */
export function readDraft(text) {
  try {
    const d = JSON.parse(text);
    if (!d?.game || !Array.isArray(d.events) || !Array.isArray(d.cards)) return null;
    const base = newDraft(d.game, Number.isInteger(d.hero) ? d.hero : null);
    return refit({
      ...base, cards: d.cards.filter(isCard).slice(0, 2), stacks: d.stacks || {}, win: Array.isArray(d.win) ? d.win : [], shown: d.shown || {},
      events: d.events.filter(e => (e?.k === 'cards' ? Array.isArray(e.cards) && e.cards.every(isCard) : e?.k === 'act')),
      ...(d.id ? { id: d.id, date: d.date } : {}),
    });
  } catch { return null; }
}
const isCard = c => /^[2-9TJQKA][shdc]$/.test(c);

/** The value of a typed amount: "$1,250", "65" (NaN when there is none). */
export function readAmount(text) {
  const m = String(text ?? '').replace(/[,\s$]/g, '').match(/^\d*\.?\d+/);
  return m ? parseFloat(m[0]) : NaN;
}

/** Chips as money, "$1,250" or "$2.50"; in bb, "12.5". */
export function moneyText(x, unit, bb) {
  if (!Number.isFinite(x)) return '';
  if (unit === 'bb') { const v = x / bb; return String(Math.abs(v) >= 100 ? Math.round(v) : Math.round(v * 10) / 10); }
  const whole = Math.abs(x - Math.round(x)) < 0.005;
  return `$${x.toLocaleString('en-US', whole ? { maximumFractionDigits: 0 } : { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

/**
 * The hand so far, street by street, for the list beside the table:
 * `[{ street, cards, at, pot, steps: [{ at, to, p, me, folds, a, chips, allin, names }] }]`.
 * `at` is the step's event (what a click on it changes). Other players who
 * fold one after another are one step, `folds` how many (`names` who).
 */
export function story(d) {
  const pos = positionsFor(d.game.seats), out = [];
  const s = play(d);
  let now = { street: 'pre', cards: [], at: -1, pot: null, steps: [] };
  out.push(now);
  d.events.slice(0, s.used).forEach((e, i) => {
    if (e.k === 'cards') {
      now = { street: STREET_KEYS[out.length], cards: e.cards, at: i, pot: play(d, i).pot, steps: [] };
      out.push(now);
      return;
    }
    const me = e.p === d.hero;
    const last = now.steps[now.steps.length - 1];
    if (e.a === 'fold' && !me && last?.folds) { last.folds++; last.names.push(pos[e.p]); return; }
    const done = play(d, i + 1).step;
    now.steps.push({
      at: i, p: e.p, me, a: done.a, names: [me ? 'you' : pos[e.p]], folds: e.a === 'fold' && !me ? 1 : 0, allin: !!done.allin,
      chips: done.a === 'call' ? done.added : done.to ?? null,
    });
  });
  if (s.need) out.push({ street: STREET_KEYS[out.length], cards: [], at: null, pot: s.pot, steps: [] });
  return out;
}

const VERB = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises to' };
const MINE = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise to' };
/** One step of `story` in words, with `money` to write its amount. */
export function storyWords(x, money) {
  if (x.folds) return x.folds === 1 ? `${x.names[0]} folds` : x.folds === 2 ? `${x.names.join(', ')} fold` : `${x.names[0]} to ${x.names[x.names.length - 1]} fold`;
  const amount = x.a === 'call' || x.a === 'bet' || x.a === 'raise' ? ` ${money(x.chips)}` : '';
  return `${x.names[0]} ${(x.me ? MINE : VERB)[x.a]}${amount}${x.allin ? ', all-in' : ''}`;
}
