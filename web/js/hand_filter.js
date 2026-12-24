// The filters of the My Hands list: which hands the list shows.
//
// Pure: no page, no server (`node tools/test_hand_filter.mjs`). A filter is a
// plain object, one entry per kind of filter; an empty entry lets every hand
// through. Inside one kind the picks are alternatives (the CO or the BTN),
// the kinds narrow each other (the BTN, in 3-bet pots, in December).
//
//   { from, to,          days 'YYYY-MM-DD', '' for open
//     pots, parts, flops the kind of spot: sets of the keys below
//     seats,             set of seat names ('BTN')
//     streets,           set of 'pre' | '0' | '1' | '2': the worst decision's street
//     lost,              the least a hand must have lost, in bb (0 for any)
//     cards,             set of hand classes ('AKs', '77', 'T9o')
//     tags, notes }      the user's own tag (keys of TAGS) and 'with' a note

import { className, atTheFlop, NOISE_BB } from './hand_check.js';
import { TAGS, markOf } from './hand_mark.js';

export const POTS = [['unraised', 'Limped or unraised'], ['raised', 'Single-raised'], ['3bet', '3-bet'], ['4bet', '4-bet or more']];
export const PARTS = [['raiser', 'You made the last raise'], ['caller', 'You called or checked'], ['folded', 'You folded']];
export const FLOPS = [['two', 'Two players'], ['multi', 'Three or more'], ['none', 'You saw no flop']];
export const STREETS = [['pre', 'Preflop'], ['0', 'Flop'], ['1', 'Turn'], ['2', 'River']];
export const NOTES = [['with', 'With a note']];
export const LOSSES = [[0, 'Any'], [NOISE_BB, 'Any mistake'], [1, '1 bb or more'], [5, '5 bb or more'], [10, '10 bb or more']];
const SEAT_ORDER = ['UTG', 'UTG+1', 'UTG+2', 'MP', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const SETS = ['pots', 'parts', 'flops', 'seats', 'streets', 'cards', 'tags', 'notes'];

export const RANKS_HIGH = 'AKQJT98765432';
/** The hand class at a cell of the 13 x 13 grid: pairs on the diagonal,
 *  suited above it, offsuit below (row and column from 0, the ace first). */
export function gridClass(row, col) {
  const a = RANKS_HIGH[Math.min(row, col)], b = RANKS_HIGH[Math.max(row, col)];
  return row === col ? a + a : a + b + (row < col ? 's' : 'o');
}
const ALL = [];
for (let r = 0; r < 13; r++) for (let c = 0; c < 13; c++) ALL.push(gridClass(r, c));
const high = k => RANKS_HIGH.indexOf(k[0]), low = k => RANKS_HIGH.indexOf(k[1]);
/** Groups of hand classes a click picks together, with the button's words. */
export const SHAPES = {
  pairs: ['PAIRS', ALL.filter(k => k.length === 2)],
  suited: ['SUITED', ALL.filter(k => k[2] === 's')],
  offsuit: ['OFFSUIT', ALL.filter(k => k[2] === 'o')],
  broadway: ['BROADWAY', ALL.filter(k => high(k) <= 4 && low(k) <= 4)],
  aces: ['SUITED ACES', ALL.filter(k => k[0] === 'A' && k[2] === 's')],
  connectors: ['SUITED CONNECTORS', ALL.filter(k => k[2] === 's' && low(k) - high(k) === 1)],
};
/** A group clicked: all of it in, or all of it out when it was in already. */
export function toggleShape(f, name) {
  const list = SHAPES[name]?.[1] || [];
  const all = list.every(k => f.cards.has(k));
  for (const k of list) { if (all) f.cards.delete(k); else f.cards.add(k); }
}

export function emptyFilter() {
  return { from: '', to: '', pots: new Set(), parts: new Set(), flops: new Set(), seats: new Set(), streets: new Set(), lost: 0, cards: new Set(), tags: new Set(), notes: new Set() };
}

/** What a filter button stands for: is its kind narrowing the list? */
export function isOn(f, kind) {
  if (kind === 'date') return !!(f.from || f.to);
  if (kind === 'spot') return f.pots.size + f.parts.size + f.flops.size > 0;
  if (kind === 'lost') return f.lost > 0;
  if (kind === 'mark') return f.tags.size + f.notes.size > 0;
  return f[kind].size > 0;
}
export const KINDS = ['date', 'spot', 'seats', 'streets', 'cards', 'lost', 'mark'];
export const anyOn = f => KINDS.some(k => isOn(f, k));

const spots = new WeakMap();
/** The kind of spot a hand was for the user: `pot` by the number of raises
 *  before the flop, `part` the user's own (the last raise was theirs, they
 *  stayed in without it, they folded, or 'none' when they never acted), and
 *  `flop` by who saw it ('none' when the user did not). */
export function spotOf(hand) {
  if (spots.has(hand)) return spots.get(hand);
  let level = 0, raiser = -1, last = '';
  for (const s of hand.pre) {
    if (s.a === 'raise' || s.a === 'bet') { level++; raiser = s.p; }
    if (s.p === hand.hero) last = s.a;
  }
  const pot = level === 0 ? 'unraised' : level === 1 ? 'raised' : level === 2 ? '3bet' : '4bet';
  const part = !last ? 'none' : last === 'fold' ? 'folded' : raiser === hand.hero ? 'raiser' : 'caller';
  let flop = 'none';
  if (part !== 'folded' && hand.board.length >= 3 && hand.hero >= 0) {
    const live = atTheFlop(hand).players;
    if (live.includes(hand.hero) && live.length >= 2) flop = live.length === 2 ? 'two' : 'multi';
  }
  const kind = { pot, part, flop };
  spots.set(hand, kind);
  return kind;
}

const classes = new WeakMap();
/** 'AKs' for a hand's two cards, '' when they are not known. */
export function cardsOf(hand) {
  if (!classes.has(hand)) classes.set(hand, hand.cards?.length === 2 ? className(hand.cards) : '');
  return classes.get(hand);
}

/** Does the list keep this row (`{ hand, worst, lost }`)? */
export function keeps(f, row) {
  const h = row.hand;
  if (f.from || f.to) {
    const day = (h.date || '').slice(0, 10);
    if (!day || (f.from && day < f.from) || (f.to && day > f.to)) return false;
  }
  if (f.seats.size && !f.seats.has(h.seats[h.hero]?.pos || '')) return false;
  if (f.cards.size && !f.cards.has(cardsOf(h))) return false;
  if (f.lost > 0 && !(row.lost >= f.lost)) return false;
  if (f.streets.size && !(row.worst && f.streets.has(String(row.worst.street)))) return false;
  if (f.tags.size && !f.tags.has(markOf(h).tag)) return false;
  if (f.notes.size && !markOf(h).note) return false;
  if (f.pots.size || f.parts.size || f.flops.size) {
    const k = spotOf(h);
    if (f.pots.size && !f.pots.has(k.pot)) return false;
    if (f.parts.size && !f.parts.has(k.part)) return false;
    if (f.flops.size && !f.flops.has(k.flop)) return false;
  }
  return true;
}

/** The seats the session's hands were played from, in table order. */
export function seatsOf(rows) {
  const seen = new Set(rows.map(r => r.hand.seats[r.hand.hero]?.pos).filter(Boolean));
  const rank = p => (SEAT_ORDER.indexOf(p) + 1) || 99;
  return [...seen].sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
}

/** First and last day played ('YYYY-MM-DD'), '' without dated hands. */
export function daysOf(rows) {
  let first = '', last = '';
  for (const r of rows) {
    const d = (r.hand.date || '').slice(0, 10);
    if (!d) continue;
    if (!first || d < first) first = d;
    if (!last || d > last) last = d;
  }
  return { first, last };
}

/** The day `n` days before `day` ('YYYY-MM-DD'), as a calendar date. */
export function dayBefore(day, n) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day || '');
  if (!m) return '';
  const t = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3] - n));
  return t.toISOString().slice(0, 10);
}

/** The picked hole cards in a few words: 'pairs', 'AKs, AQs', '31 of 169'. */
export function cardsText(set) {
  if (!set.size) return 'all';
  // one group, or pairs / suited / offsuit together
  for (const [label, list] of Object.values(SHAPES)) if (set.size === list.length && list.every(k => set.has(k))) return label.toLowerCase();
  const whole = ['pairs', 'suited', 'offsuit'].filter(n => SHAPES[n][1].every(k => set.has(k)));
  if (whole.length > 1 && whole.reduce((n, w) => n + SHAPES[w][1].length, 0) === set.size) return whole.join(' and ');
  if (set.size <= 3) return ALL.filter(k => set.has(k)).join(', ');
  return `${set.size} of 169`;
}

/** How many of the rows each pick of a kind would keep on its own:
 *  { pots: { raised: 12 }, parts, flops, seats: { BTN: 40 }, streets, cards,
 *  tags, notes }. */
export function pickCounts(rows) {
  const n = { pots: {}, parts: {}, flops: {}, seats: {}, streets: {}, cards: {}, tags: {}, notes: {} };
  const add = (o, k) => { if (k !== '' && k != null) o[k] = (o[k] || 0) + 1; };
  for (const r of rows) {
    const k = spotOf(r.hand);
    add(n.pots, k.pot); add(n.parts, k.part); add(n.flops, k.flop);
    add(n.seats, r.hand.seats[r.hand.hero]?.pos);
    if (r.worst) add(n.streets, String(r.worst.street));
    add(n.cards, cardsOf(r.hand));
    const m = markOf(r.hand);
    add(n.tags, m.tag);
    if (m.note) add(n.notes, 'with');
  }
  return n;
}

const names = (pairs, set) => pairs.filter(([k]) => set.has(String(k))).map(([, label]) => label);
/** What a filter button says after its name ('all' when it lets everything through). */
export function kindText(f, kind, dayWords = (a, b) => [a, b].filter(Boolean).join(' to ')) {
  if (!isOn(f, kind)) return 'all';
  if (kind === 'date') return f.from && f.to ? dayWords(f.from, f.to) : f.from ? `from ${dayWords(f.from, '')}` : `to ${dayWords('', f.to)}`;
  if (kind === 'spot') {
    const all = [...names(POTS, f.pots).map(x => `${x} pot`), ...names(PARTS, f.parts), ...names(FLOPS, f.flops).map(x => (x.startsWith('You') ? x : `${x} on the flop`))];
    return all.length === 1 ? all[0].charAt(0).toLowerCase() + all[0].slice(1) : `${all.length} picked`;
  }
  if (kind === 'seats') return f.seats.size <= 3 ? SEAT_ORDER.filter(p => f.seats.has(p)).concat([...f.seats].filter(p => !SEAT_ORDER.includes(p))).join(', ') : `${f.seats.size} seats`;
  if (kind === 'streets') return names(STREETS, f.streets).join(', ').toLowerCase();
  if (kind === 'cards') return cardsText(f.cards);
  if (kind === 'mark') return [...names(TAGS, f.tags), ...names(NOTES, f.notes)].join(', ').toLowerCase();
  return (LOSSES.find(([v]) => v === f.lost)?.[1] || `${f.lost} bb or more`).toLowerCase();
}

/** A pick clicked: in or out of its set. */
export function toggle(f, name, key) {
  if (!SETS.includes(name)) return;
  if (f[name].has(key)) f[name].delete(key); else f[name].add(key);
}
