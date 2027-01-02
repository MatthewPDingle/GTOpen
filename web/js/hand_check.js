// My Hands: a played hand matched to the solve, and what its mistakes cost.
//
// Pure arithmetic and words, no page (`node tools/test_hand_check.mjs`). The
// page (`my_hands.js`) hands in what the server says:
//  - before the flop the hand is walked down the game open in the Preflop
//    Lab (`walkPreflop`, with `io.node(path)` and `io.evs(path)`);
//  - a hand that sees a flop with two players becomes a job for the server's
//    hands worker (`flopJob`): the two ranges that reach the flop, the real
//    pot and stacks, and the bet sizes really used put on the menus. One with
//    three players: `threeJob` (hand_three.js).
// A decision is `{ street, actions, freqs, mine, chosen, evs, loss, ... }`
// before and after the flop alike; `street` is 'pre' or 0 / 1 / 2.
//
// Only solved play is read. An action the range takes under 1 hand in 1,000
// (`RARE_STEP`, the Preflop Lab's own line) starts a line nobody was trained
// on: after another player's such action nothing is checked, and after the
// user's own the action is priced (roughly: `rough`) and the rest is left.

import { RARE_STEP, UNSOLVED_LINE } from './preflop_reach.js';
import { straddleSeats } from './preflop_straddle.js';
import { needToWin } from './icm.js';
import { PLAYED } from './why.js';

export const RANKS = '23456789TJQKA';
/** Under this many bb a loss is noise of the solve, not a mistake. */
export const NOISE_BB = 0.05;
/** The user's cards go into a flop range at this weight when the range has
 *  (almost) none of them, so the solve prices them without being moved. */
export const ADDED_WEIGHT = 0.05;

/** An ante or a small blind this far (in bb) from the game's makes the hand
 *  another game: it is not checked. A smaller gap is a note on the row. */
export const FAR_BB = 0.25;

/** A tournament hand is checked when its stacks are within this share of the
 *  game's. In a cash game most hands start near the same depth and the odd one
 *  gets a note; in a tournament every level is another depth. */
export const FAR_DEPTH = 0.25;

/** In a game with payouts the prizes have to weigh about the same too: how
 *  often an all-in must win to break even may be this far from the game's.
 *  Measured on solves of 3, 4 and 6 players: up to here the grades are as good
 *  as a chips game's a quarter off in depth, past it one right play in seven to
 *  ten was called a mistake. */
export const FAR_NEED = 0.05;

// A game's ante as it falls on each player of a hand: a hand keeps one ante
// for everybody, so a big blind ante (`bb_ante`) counts as each player's share.
const anteFor = (game, n) => (+game.ante || 0) + (n > 0 ? (+game.bb_ante || 0) / n : 0);
const r2 = x => Math.round(x * 100) / 100;
// The two antes in words, `[the hand's, the game's]` (null for none). Who pays
// is said only where the game's is the big blind's.
function anteWords(hand, game) {
  const each = +game.ante || 0, one = +game.bb_ante || 0;
  const words = [each ? `an ante of ${r2(each)} bb` : '', `a big blind ante of ${r2(one)} bb`].filter(Boolean).join(' and ');
  return [
    hand.ante > 0 ? `an ante of ${r2(hand.ante)} bb${one ? ' from each player' : ''}` : null,
    one ? words : each ? `${r2(each)} bb` : null,
  ];
}

/** The 169-class index of two cards, in the solver's order. */
export function classIndex(cards) {
  const [a, b] = cards.map(c => [RANKS.indexOf(c[0]), c[1]]);
  const hi = Math.max(a[0], b[0]), lo = Math.min(a[0], b[0]);
  if (hi === lo) return hi * 14;
  return a[1] === b[1] ? hi * 13 + lo : lo * 13 + hi;
}

/** Where a hand is in Browse's grid, [row, column]: pairs on the diagonal,
 *  suited hands above it, offsuit ones below. */
export function browseCell(cards) {
  const [a, b] = cards.map(c => [RANKS.indexOf(c[0]), c[1]]);
  const hi = 12 - Math.max(a[0], b[0]), lo = 12 - Math.min(a[0], b[0]);
  return hi === lo ? [hi, hi] : a[1] === b[1] ? [hi, lo] : [lo, hi];
}

/** "AQo", "T9s", "77". */
export function className(cards) {
  const [a, b] = [...cards].sort((x, y) => RANKS.indexOf(y[0]) - RANKS.indexOf(x[0]));
  if (a[0] === b[0]) return a[0] + b[0];
  return a[0] + b[0] + (a[1] === b[1] ? 's' : 'o');
}

// ----------------------------------------------------------- the game --

// The stack a game seat starts with, in bb.
const gameStack = (game, seat) => +(game?.stacks?.[seat] ?? game?.stack);

// A progressive knockout pays part of a bounty and puts the rest on the
// winner's head.
const progressive = bounties => bounties.paid > 0 && bounties.paid < 1;

/** Each game seat's bounty at a knockout hand's table, in the unit of the
 *  game's payouts: the hand's own where its file has them, counted from the
 *  same starting bounty, else the game's (and so for seats the hand did not
 *  have). */
function headsOf(hand, game, offset) {
  const { seats, start } = game.icm.bounties;
  return seats.map((b, i) => (hand.heads && start > 0 && i >= offset ? hand.heads[i - offset] * start : b));
}

// Why a hand's bounties are not the game's kind, or null. Every hand is asked,
// not only a tournament's file: one typed in or from a cash table has none,
// and a game with bounties calls far wider than it should.
function bountyMisfit(hand, game) {
  const b = game.icm?.bounties;
  if (!hand.ko) return b ? 'the game has bounties, the hand has none' : null;
  if (!b) return 'a knockout tournament, the game has no bounties';
  if (hand.ko === 'mystery' && progressive(b)) return 'a mystery bounty tournament, the game’s bounties are progressive';
  // bounties only come to differ where part of each goes on the winner's head
  const grown = hand.heads?.some(x => Math.abs(x - 1) > 0.01);
  return grown && !progressive(b) ? 'a progressive knockout, the game’s bounties are not' : null;
}

// Why a tournament hand is not one this game answers for, or null. What
// counts is what could be won or lost: the user's stack against the biggest
// other one, and against each player who put money in by choice; and, with
// payouts, what the prizes ask of an all-in, which every stack at the table has
// a say in (10 bb beside 100 and 12 is not 10 bb beside 56 and 56).
function tourMisfit(hand, game, offset) {
  if (+game.rake_pct > 0) return 'a tournament hand, the game takes rake';
  if (game.side_game) return 'a tournament hand, the game has a side game';
  const bb = x => `${x < 10 ? Math.round(x * 10) / 10 : Math.round(x)} bb`;
  // a site's stacks are before the ante, the Preflop Lab's after it
  const mine = i => hand.seats[i].stack - hand.ante, theirs = i => gameStack(game, i + offset);
  const far = (a, b) => b > 0 && Math.abs(a / b - 1) > FAR_DEPTH + 1e-9;
  const me = hand.hero, rest = hand.seats.map((_, i) => i).filter(i => i !== me);
  const deep = stack => Math.max(...rest.map(stack));
  const had = Math.min(mine(me), deep(mine)), has = Math.min(theirs(me), deep(theirs));
  if (far(had, has)) return `${mine(me) <= deep(mine) ? 'you had' : 'the others had at most'} ${bb(had)}, the game has ${bb(has)}`;
  const paid = new Set(hand.pre.filter(s => s.p !== me && (s.a === 'call' || s.a === 'raise')).map(s => s.p));
  for (const i of paid) {
    const a = Math.min(mine(me), mine(i)), b = Math.min(theirs(me), theirs(i));
    if (far(a, b)) return `${hand.seats[i].pos} had ${bb(mine(i))}, the game has ${bb(theirs(i))}`;
  }
  return game.icm ? prizeMisfit(hand, game, offset, mine, paid) : null;
}

// What an all-in against each other seat has to win in the game: the same for
// every hand of a session, so kept.
const gameNeeds = new WeakMap();
function gameNeed(game, me, them) {
  if (!gameNeeds.has(game)) gameNeeds.set(game, new Map());
  const kept = gameNeeds.get(game), stacks = game.positions.map((_, i) => gameStack(game, i));
  return them.map(v => {
    const key = `${me},${v}`;
    if (!kept.has(key)) kept.set(key, needToWin(stacks, me, [v], game.icm)[0]);
    return kept.get(key);
  });
}

// Payouts and bounties that weigh differently at the hand's table: against a
// player who put money in by choice (`paid`), or on average against everyone still in when the
// user first acts. One odd stack among five that may yet fold moves little, so
// the worst seat alone does not decide. Seats the hand did not have keep the
// game's stack, as they do after the flop (`handIcm`). With bounties the other
// player's side counts as well: a big bounty on the user's head changes nothing
// for the user's own price, and gets their all-ins called far wider.
function prizeMisfit(hand, game, offset, mine, paid) {
  const first = hand.pre.findIndex(s => s.p === hand.hero);
  if (first < 0) return null;
  const out = new Set(hand.pre.slice(0, first).filter(s => s.a === 'fold').map(s => s.p));
  const them = hand.seats.map((_, i) => i).filter(i => i !== hand.hero && !out.has(i));
  const stacks = [...Array.from({ length: offset }, (_, i) => gameStack(game, i)), ...hand.seats.map((_, i) => mine(i))];
  const seat = i => i + offset;
  const heads = game.icm.bounties && headsOf(hand, game, offset);
  const had = needToWin(stacks, seat(hand.hero), them.map(seat), game.icm, heads), has = gameNeed(game, seat(hand.hero), them.map(seat));
  const view = (i, had, has, theirs) => ({ i, had, has, theirs, by: had != null && has != null ? Math.abs(had - has) : -1 });
  const gaps = them.map((i, k) => {
    const mine = view(i, had[k], has[k], false);
    if (!heads) return mine;
    const me = seat(hand.hero), theirs = view(i, needToWin(stacks, seat(i), [me], game.icm, heads)[0], gameNeed(game, seat(i), [me])[0], true);
    return theirs.by > mine.by ? theirs : mine;
  }).filter(g => g.by >= 0).sort((a, b) => b.by - a.by);
  const far = by => by > FAR_NEED + 1e-6;
  const worst = gaps.find(g => paid.has(g.i) && far(g.by)) || (far(gaps.reduce((a, g) => a + g.by, 0) / gaps.length) ? gaps[0] : null);
  if (!worst) return null;
  const pct = x => `${Math.round(100 * x)}%`;
  const pos = hand.seats[worst.i].pos;
  return `with these stacks${hand.heads ? ' and bounties' : ''} ${worst.theirs ? `${pos}’s all-in against you` : `an all-in against ${pos}`} has to win ${pct(worst.had)} of the time, in the game ${pct(worst.has)}`;
}

/**
 * Can this hand be walked down this Preflop Lab game? `{ ok, offset }` or
 * `{ ok: false, why }`. A hand with fewer players than the game has seats is
 * played from the later seats, the earlier ones having folded. `game` is the
 * game's own config, never a summary of it: the blinds, who pays the ante and
 * a straddle are all compared.
 */
export function gameFit(hand, game) {
  const seats = game?.positions?.length || 0;
  if (hand.odd) return { ok: false, why: hand.odd };
  if (!seats) return { ok: false, why: 'no game is open in the Preflop Lab' };
  if (hand.n > seats) return { ok: false, why: `${hand.n} players, the game has ${seats} seats` };
  // another game altogether: an ante or a small blind far from the game's
  const bb = x => `${Math.round(x * 100) / 100} bb`;
  if (Math.abs(hand.ante - anteFor(game, hand.n)) > FAR_BB) {
    const [mine, theirs] = anteWords(hand, game);
    return { ok: false, why: `played with ${mine || 'no ante'}, the game has ${theirs || 'none'}` };
  }
  const small = hand.posts?.[hand.n - 2], theirs = game.posts?.[seats - 2];
  if (small >= 0 && theirs >= 0 && Math.abs(small - theirs) > FAR_BB) {
    return { ok: false, why: `the small blind was ${bb(small)}, the game’s is ${bb(theirs)}` };
  }
  // a straddle changes who acts first and what a raise costs: only a game
  // with the same one can answer for the hand
  const offset = seats - hand.n;
  const posted = straddleSeats(game), mine = hand.straddle;
  if (mine || posted.length) {
    const who = i => game.positions[i] || 'another seat';
    if (!mine) return { ok: false, why: `the game has a straddle (${posted.map(who).join(', ')}), the hand had none` };
    if (!posted.length) return { ok: false, why: `a straddle (${hand.seats[mine.seat].pos}), the game has none` };
    if (posted.length > 1 || posted[0] !== mine.seat + offset || game.straddle?.utg_first) {
      return { ok: false, why: `${hand.seats[mine.seat].pos} straddled, the game’s straddle is another one` };
    }
    const to = game.posts?.[posted[0]];
    if (Math.abs(mine.to - to) > FAR_BB) return { ok: false, why: `the straddle was ${bb(mine.to)}, the game’s is ${bb(to)}` };
  }
  const why = bountyMisfit(hand, game) || (hand.tour != null ? tourMisfit(hand, game, offset) : null);
  if (why) return { ok: false, why };
  return { ok: true, offset };
}

/** Notes on how far the hand's table is from the game it is checked in. */
export function gameNotes(hand, game, three = false) {
  const notes = [];
  if (!game) return notes;
  if (Math.abs(anteFor(game, hand.n) - hand.ante) > 0.02) {
    const [mine, theirs] = anteWords(hand, game);
    notes.push(`played ${mine ? `with ${mine}` : 'without an ante'}, the game has ${theirs || 'none'}`);
  }
  const stack = +game.stack || 0;
  const mine = hand.seats[hand.hero]?.stack;
  // (a tournament hand has been held against every seat's own stack)
  if (hand.tour == null && stack > 0 && mine > 0 && (mine < stack * 0.7 || mine > stack * 1.5)) {
    notes.push(`you had ${Math.round(mine)} bb, the game is solved at ${Math.round(stack)} bb`);
  }
  if (hand.ko && !hand.heads) notes.push('the file does not say what each player’s bounty was: the game’s bounties were used');
  if (hand.tour != null && game.payouts === false) notes.push('this tournament hand was checked for chips: the game has no tournament payouts');
  if (three && game.sevenDeuce) notes.push('with three players on the flop the solve leaves out the seven-deuce prize');
  return notes;
}

// The tree's action for what the player did, or -1.
function pickPre(actions, step) {
  const of = kind => actions.findIndex(a => a.kind === kind);
  if (step.a === 'fold' || step.a === 'check' || step.a === 'call') return of(step.a);
  const raises = actions.map((a, i) => [a, i]).filter(([a]) => a.kind === 'raise' || a.kind === 'jam');
  if (!raises.length) return -1;
  if (step.allin) {
    const jam = raises.find(([a]) => a.kind === 'jam');
    if (jam) return jam[1];
  }
  let best = raises[0];
  for (const r of raises) if (Math.abs(r[0].to - step.to) < Math.abs(best[0].to - step.to)) best = r;
  return best[1];
}

const WHY_NOT = {
  fold: 'a fold where the game has none',
  check: 'a check where the game has none',
  call: 'a call the game does not have (a limp or a cold call by a seat set to raise or fold)',
  bet: 'a raise the game has no room for',
  raise: 'a raise the game has no room for',
};

/** What an action gave up against the best solved one (0 when it is the best). */
export function lossOf(evs, freqs, chosen, played, actions = null) {
  const mine = evs?.[chosen];
  if (!Number.isFinite(mine)) return null;
  let best = mine;
  evs.forEach((v, a) => {
    if (Number.isFinite(v) && (a === chosen || actions?.[a]?.kind === 'fold' || freqs[a] >= played)) best = Math.max(best, v);
  });
  return Math.max(0, best - mine);
}

/**
 * Walk the hand's play before the flop down the game's tree.
 * `io.node(path)` answers like `/api/preflop/node`, `io.evs(path)` like
 * `/api/preflop/action-evs` (or null from a server too old to have it).
 * Returns `{ decisions, cut, path, end }`: `cut` says where the check had to
 * stop and why; `end` is the node the play before the flop ends on.
 */
export async function walkPreflop(hand, game, io) {
  const out = { decisions: [], cut: null, path: [], end: null };
  const fit = gameFit(hand, game);
  if (!fit.ok) { out.cut = { street: 'pre', who: 'game', why: fit.why }; return out; }
  const cls = classIndex(hand.cards);
  const path = [];
  const stop = cut => { out.cut = { street: 'pre', ...cut }; out.path = path; return out; };
  // the seats the hand did not have are folded
  for (let i = 0; i < fit.offset; i++) {
    const v = await io.node(path);
    const fold = v.kind === 'action' && v.actor === i ? v.actions.findIndex(a => a.kind === 'fold') : -1;
    if (fold < 0) return stop({ who: 'game', why: 'the game cannot be played with fewer seats' });
    path.push(fold);
  }
  for (const step of hand.pre) {
    const v = await io.node(path);
    if (v.kind !== 'action') return stop({ who: 'game', why: 'the game’s tree ends before the hand does' });
    if (v.actor !== step.p + fit.offset) return stop({ who: 'game', why: 'the order of play does not fit the game' });
    if (v.strategy_note || v.branch_probability < UNSOLVED_LINE) {
      return stop({ who: 'line', why: 'this line is not solved in the game' });
    }
    const idx = pickPre(v.actions, step);
    if (idx < 0) return stop({ who: step.p === hand.hero ? 'you' : 'other', pos: v.actor_pos, why: WHY_NOT[step.a] });
    const freq = v.actions[idx].freq;
    if (step.p !== hand.hero) {
      if (freq < RARE_STEP) return stop({ who: 'other', pos: v.actor_pos, action: v.actions[idx].label, freq });
      path.push(idx);
      continue;
    }
    const na = v.actions.length;
    const priced = await io.evs(path);
    const evs = priced?.evs ? v.actions.map((_, a) => priced.evs[a * 169 + cls]) : null;
    const freqs = v.actions.map(a => a.freq);
    const rough = v.actions[idx].kind !== 'fold' && freq < RARE_STEP;
    out.decisions.push({
      street: 'pre', pos: v.actor_pos, pot: v.pot,
      actions: v.actions.map(a => ({ label: a.label, kind: a.kind, to: a.to })),
      freqs,
      mine: v.strategy ? Array.from({ length: na }, (_, a) => v.strategy[a * 169 + cls]) : null,
      // how much of this hand the solve still brings here (1 = all of it)
      held: v.reach ? v.reach[cls] : 1,
      chosen: idx,
      evs,
      loss: evs ? lossOf(evs, freqs, idx, RARE_STEP, v.actions) : null,
      rough,
      path: [...path],
    });
    path.push(idx);
    // a fold ends the user's hand: what the others do next is not theirs to answer for
    if (step.a === 'fold') {
      out.path = path;
      out.end = { kind: 'folded', live: [], two: false, three: false, held: [] };
      return out;
    }
    // behind an action the solve never takes, the other seats' replies are
    // not solved and this game cannot be solved on from here
    if (rough) return stop({ who: 'you', pos: v.actor_pos, action: v.actions[idx].label, freq });
  }
  out.path = path;
  const end = await io.node(path);
  if (end.kind === 'action') return stop({ who: 'game', why: 'the hand ends where the game plays on' });
  out.end = {
    kind: end.kind,
    live: end.live,
    two: !!end.exportable,
    three: !!end.exportable3,
    // how much of the user's hand class each seat still holds at the flop
    held: (end.reaches_all || []).map(r => (r && r.length ? r[cls] : 0)),
  };
  return out;
}

// ----------------------------------------------------------- the flop --

/** The Setup page's own menus (`DEFAULT_SIZES` in app.js), flop / turn / river. */
export const DEFAULT_MENU = {
  oop: { bet: ['33', '75', '75'], raise: ['60', '60', '60'], donk: ['', '', ''] },
  ip: { bet: ['33 75', '75', '75'], raise: ['60', '60', '60'], donk: ['', '', ''] },
};
export const DEFAULT_ALLIN = 67;

// OPEN IN BROWSE builds a hand's flop with more to study than the check's
// own menus hold: a small bet, a big one and an overbet on every street, and
// leads into the player who bet last, beside the sizes the hand was played
// with. A tree that wide does not always fit (a single-raised pot 100 bb
// deep with every size is over 70 GB on a graphics card, a 3-bet pot 16 GB),
// so the menus are a ladder, widest first, and the page takes the first one
// the machine has room for (`roomFor`). Each step down drops what costs the
// most for what it shows: the flop overbet and the leads first, then turn
// sizes, then river sizes.
const rung = (flop, turn, river, lead = '') => ({
  oop: { bet: [flop, turn, river], raise: ['60', '60', '60'], donk: ['', lead, lead] },
  ip: { bet: [flop, turn, river], raise: ['60', '60', '60'], donk: ['', '', ''] },
});
export const BROWSE_MENUS = [
  rung('33 75 125', '33 75 125', '33 75 125', '33'),
  rung('33 75', '33 75', '33 75 125', '33'),
  rung('33 75', '33 75', '33 75 125'),
  rung('33 75', '33 75', '33 75'),
  rung('33 75', '75', '33 75 125'),
  rung('33 75', '75', '33 75'),
  rung('33 75', '75', '75'),
];
/** With no graphics card in use, the most decision points a wider menu may
 *  make (about twice a single-raised pot on the check's menus). */
export const CPU_ROOM = 1_000_000;
// A real bet this close to a menu size (as a share of that size) is the same
// bet for study: it takes the menu size's place instead of sitting beside it.
const SAME_BET = 0.15;

/** What everybody had put in when the flop came, and who was still in. */
export function atTheFlop(hand) {
  const put = [...hand.posts];
  const live = hand.seats.map(() => true);
  for (const s of hand.pre) {
    if (s.a === 'fold') live[s.p] = false;
    else if (s.to != null) put[s.p] = s.to;
  }
  // chips nobody called go back
  const sorted = [...put].sort((a, b) => b - a);
  const cap = sorted[1] ?? sorted[0];
  const paid = put.map(x => Math.min(x, cap));
  const pot = paid.reduce((a, b) => a + b, 0) + hand.ante * hand.n;
  const behind = hand.seats.map((s, i) => s.stack - hand.ante - paid[i]);
  return { pot, behind, live, players: live.map((l, i) => (l ? i : -1)).filter(i => i >= 0) };
}

/** The hand's seats in the order they act after the flop: the blinds first. */
export function flopOrder(hand) {
  const blinds = hand.n === 2 ? [1, 0] : [hand.n - 2, hand.n - 1];
  return [...blinds, ...hand.seats.map((_, i) => i).filter(i => !blinds.includes(i))];
}

/** A size list with the menu size nearest to `pct` swapped for it. */
export function withSize(list, pct) {
  const sizes = String(list || '').split(/[\s,;]+/).filter(Boolean);
  const want = String(Math.max(1, Math.round(pct)));
  const nums = sizes.map((s, i) => [parseFloat(s), i]).filter(([v, i]) => Number.isFinite(v) && !/x$/i.test(sizes[i]));
  if (!nums.length) return [...sizes, want].join(' ');
  let best = nums[0];
  for (const n of nums) if (Math.abs(n[0] - pct) < Math.abs(best[0] - pct)) best = n;
  sizes[best[1]] = want;
  return [...new Set(sizes)].join(' ');
}

// A size list with `pct` on it: in place of a menu size that is about the
// same bet, or else beside the others, smallest first.
function addSize(list, pct) {
  const sizes = String(list || '').split(/[\s,;]+/).filter(Boolean);
  const want = Math.max(1, Math.round(pct));
  const num = s => (/^[\d.]+%?$/.test(s) ? parseFloat(s) : NaN);
  let near = -1;
  sizes.forEach((s, i) => {
    const v = num(s);
    if (!(Math.abs(v - want) <= v * SAME_BET)) return;
    if (near < 0 || Math.abs(v - want) < Math.abs(num(sizes[near]) - want)) near = i;
  });
  if (near >= 0) sizes[near] = String(want);
  else sizes.push(String(want));
  const pcts = [...new Set(sizes.filter(s => Number.isFinite(num(s))))].sort((a, b) => num(a) - num(b));
  return [...pcts, ...sizes.filter(s => !Number.isFinite(num(s)))].join(' ');
}

// The hand after the flop as a tree to solve: who acts first, the menus with
// the real sizes on them, and the hand's steps. `wide` keeps the menu's own
// sizes beside the real ones (OPEN IN BROWSE); without it a real size takes
// the nearest menu size's place and real raises are the only raises (the
// check, which solves a whole session and wants small trees).
function handTree(hand, menu, wide) {
  if (hand.board.length < 3) return { skip: 'no flop' };
  const flop = atTheFlop(hand);
  if (flop.players.length !== 2) return { skip: `${flop.players.length} players saw the flop` };
  if (!flop.players.includes(hand.hero)) return { skip: 'you had folded' };
  const [first, last] = flopOrder(hand).filter(i => flop.live[i]);
  const seat = [first, last];
  const who = p => seat.indexOf(p);
  const stack = Math.min(flop.behind[first], flop.behind[last]);
  if (!(stack > 0.01)) return { skip: 'all-in before the flop' };
  const hero = who(hand.hero);

  // the real sizes go on the menus
  const place = wide ? addSize : withSize;
  const sides = ['oop', 'ip'];
  const sizes = sides.map(s => [0, 1, 2].map(st => ({ bet: menu[s].bet[st], raise: menu[s].raise[st], donk: s === 'oop' ? menu[s].donk[st] : '' })));
  const steps = [];
  let pot = flop.pot, aggressor = null, allin = DEFAULT_ALLIN, lastMine = -1;
  const streets = [hand.flop, hand.turn, hand.river];
  for (let st = 0; st < 3 && hand.board.length >= 3 + st; st++) {
    if (st > 0) steps.push({ kind: 'card', card: hand.board[2 + st] });
    const put = [0, 0];
    const raises = [[], []];
    let streetAgg = null;
    for (const s of streets[st]) {
      const w = who(s.p);
      if (w < 0) continue;
      const step = { kind: 'action', who: w, action: s.a };
      if (s.a === 'bet' || s.a === 'raise') {
        step.to = s.to;
        const facing = put[1 - w];
        if (facing > 0) raises[w].push(s.to / facing);
        else {
          const pct = s.to / pot * 100;
          // a lead into the player who bet last on the street before
          const donk = w === 0 && st > 0 && aggressor === 1;
          const key = donk ? 'donk' : 'bet';
          sizes[w][st][key] = place(sizes[w][st][key], pct);
        }
        // the tree turns a bet that commits most of the stack into all-in:
        // a real bet that did, and was not all-in, turns that rule off
        const committed = (stackSpent(flop, seat, w, hand, st) + s.to) / stack;
        if (!s.allin && committed >= DEFAULT_ALLIN / 100) allin = 100;
        streetAgg = w;
      }
      if (s.to != null) put[w] = s.to;
      if (w === hero) lastMine = steps.length;
      steps.push(step);
    }
    for (const w of [0, 1]) {
      if (!raises[w].length) continue;
      const real = raises[w].map(m => `${Math.max(1.01, m).toFixed(2)}x`);
      const kept = wide ? String(sizes[w][st].raise || '').split(/[\s,;]+/).filter(Boolean) : [];
      sizes[w][st].raise = [...new Set([...kept, ...real])].join(' ');
    }
    pot += put[0] + put[1];
    aggressor = streetAgg;
  }
  return { flop, first, last, stack, hero, sizes, steps, lastMine, allin };
}

/**
 * The Bet sizing OPEN IN BROWSE may fill in for a hand, widest first: each
 * of `BROWSE_MENUS` with every size the hand was really played with on it
 * (`{ oop, ip, allin_threshold }`, as a spot holds them). Empty when the
 * hand has no two-player flop.
 */
export function browseMenus(hand, menus = BROWSE_MENUS) {
  const out = [], seen = new Set();
  for (const menu of menus) {
    const t = handTree(hand, menu, true);
    if (t.skip) return [];
    const m = { oop: t.sizes[0], ip: t.sizes[1], allin_threshold: t.allin };
    const key = JSON.stringify(m);
    if (!seen.has(key)) { seen.add(key); out.push(m); }
  }
  return out;
}

/** Whether a built tree (`/api/spot`'s answer) solves whole on the graphics
 *  card as it is now, or, with no card in use, is small enough for the
 *  processor. */
export function roomFor(info) {
  if (!info) return false;
  if (info.gpu_available) return info.vram_mb > 0 && info.vram_mb <= info.gpu_cap_mb;
  return info.action_nodes <= CPU_ROOM;
}

/**
 * Where a hand's steps lead in the tree that is built now: Browse's path.
 * `steps` are a job's (`{ kind: 'card', card }` or `{ kind: 'action', who,
 * action, to }`), `node(path)` reads a decision point (`api.node`). An action
 * takes the tree's own of its kind, a bet or raise the nearest in size (as
 * the hands worker does, `pick_action`); the walk ends early where the tree
 * does, or where the hand does not fit it.
 */
export async function browsePath(steps, node) {
  const path = [];
  for (const s of steps) {
    let view;
    try { view = await node(path); } catch { break; }
    if (s.kind === 'card') {
      if (view.player != null || !(view.available_cards || []).includes(s.card)) break;
      path.push({ type: 'card', card: s.card });
      continue;
    }
    if (view.player !== s.who) break;
    const acts = view.actions || [];
    let pick = -1;
    if (s.action === 'bet' || s.action === 'raise') {
      acts.forEach((a, i) => {
        if (a.kind !== 'bet' && a.kind !== 'raise') return;
        if (pick < 0 || Math.abs(a.amount - s.to) < Math.abs(acts[pick].amount - s.to)) pick = i;
      });
    } else pick = acts.findIndex(a => a.kind === s.action);
    if (pick < 0) break;
    path.push({ type: 'action', index: pick });
  }
  return path;
}

/**
 * The job for the hands worker, or `{ skip }` with the reason in words.
 * `exp` is `/api/preflop/export` at the line's end; `held` how much of the
 * user's hand class each game seat holds there; `offset` from `gameFit`;
 * `game` the Preflop Lab game's config, for the players not in the hand.
 */
export function flopJob(hand, exp, { held = [], offset = 0, menu = DEFAULT_MENU, game = null } = {}) {
  const tree = handTree(hand, menu, false);
  if (tree.skip) return tree;
  const { flop, first, last, stack, hero, sizes, steps, lastMine, allin } = tree;
  if (lastMine < 0) return { skip: 'you had nothing to decide after the flop' };

  // the user's cards are in the range that reaches the flop, or are added
  const mine = hand.cards.join('');
  const range = [exp.range_oop, exp.range_ip];
  const added = !((held[hand.hero + offset] || 0) >= ADDED_WEIGHT);
  if (added) range[hero] = `${range[hero]},${mine}:${ADDED_WEIGHT}`;
  return {
    id: hand.id,
    hero,
    combo: mine,
    added,
    steps: steps.slice(0, lastMine + 1),
    spot: {
      board: hand.board.slice(0, 3).join(''),
      range_oop: range[0],
      range_ip: range[1],
      starting_pot: round(flop.pot),
      effective_stack: round(stack),
      rake_pct: exp.rake_pct || 0,
      rake_cap: exp.rake_cap || 0,
      allin_threshold: allin,
      add_allin: false,
      oop: sizes[0],
      ip: sizes[1],
      ...(exp.icm ? { icm: handIcm(exp.icm, hand, flop, [first, last], offset, game) } : {}),
      ...(exp.side_gains ? { side_gains: exp.side_gains } : {}),
      ...(exp.seven_deuce ? { seven_deuce: exp.seven_deuce } : {}),
      positions: [hand.seats[first].pos, hand.seats[last].pos],
    },
  };
}

/** The game's payouts with the hand's own stacks and bounties, for the players
 *  `seats` on the flop, first to act first. The export has the game's: they
 *  price another hand's prizes, and the server refuses a flop played deeper
 *  than they are. Seats the hand did not have keep the game's, as before the
 *  flop, and the other tables stay as the game has them. The stacks of two
 *  players (`behind`; three players' are the spot's own) are rounded as
 *  `effective_stack` is: the shorter one may not be under it, and must have
 *  nothing left after an all-in, or their bounty would not be paid. */
export function handIcm(icm, hand, flop, seats, offset, game) {
  const near = x => Math.round(x * 1e3) / 1e3;
  const folded = hand.seats.map((_, i) => i).filter(i => !seats.includes(i)).map(i => near(flop.behind[i]));
  const absent = Array.from({ length: offset }, (_, i) => gameStack(game, i));
  const out = {
    ...icm,
    behind: seats.map(i => round(flop.behind[i])),
    others: [...absent, ...folded, ...(game?.icm?.field || [])].filter(x => x > 1e-9),
  };
  if (seats.length > 2) {
    delete out.behind;
    // The hand history gives stacks before posts. A Lab game that fits the
    // hand can still have the two short stacks in the opposite order.
    if (icm.before_hand) out.before_hand = seats.map(i => hand.seats[i].stack);
  }
  if (icm.bounties && game?.icm?.bounties) {
    const heads = headsOf(hand, game, offset), theirs = seats.map(i => i + offset);
    out.bounties = {
      ...icm.bounties,
      seats: theirs.map(i => heads[i]),
      elsewhere: heads.reduce((a, b, i) => (theirs.includes(i) ? a : a + b), game.icm.bounties.elsewhere || 0),
    };
  }
  return out;
}

export const round = x => Math.round(x * 1e4) / 1e4;

/** What player `w` had put in after the flop before street `st`. */
export function stackSpent(flop, seat, w, hand, st) {
  let spent = 0;
  const streets = [hand.flop, hand.turn, hand.river];
  for (let s = 0; s < st; s++) {
    let to = 0;
    for (const a of streets[s]) if (a.p === seat[w] && a.to != null) to = a.to;
    spent += to;
  }
  return spent;
}

// --------------------------------------------------------- the scores --

const STREET_WORD = { pre: 'before the flop', 0: 'on the flop', 1: 'on the turn', 2: 'on the river' };
export const streetWord = street => STREET_WORD[street] || '';
export const STREET_NAME = { pre: 'Preflop', 0: 'Flop', 1: 'Turn', 2: 'River' };

/** The solve's own mix for the user's cards at a decision, or null when the
 *  solve does not bring those cards there (`held`: the share that arrives). */
export function mixOf(d) {
  if (!d?.mine || !((d.held ?? 1) >= 0.005)) return null;
  return d.mine.reduce((a, b) => a + (b || 0), 0) > 0.5 ? d.mine : null;
}
/** The solve takes the user's action with these very cards this often or
 *  more: then it is part of the solve's mix and not a mistake, whatever a
 *  solve of finite accuracy says the two actions are worth. */
export const MIXED = 0.05;
export const inTheMix = (d, a = d?.chosen) => (mixOf(d)?.[a] || 0) >= MIXED;

/** A decision's loss as the list counts it: noise is nothing, and so is an
 *  action the solve itself takes with these cards. */
export const counted = d => (Number.isFinite(d?.loss) && d.loss >= NOISE_BB && !inTheMix(d) ? d.loss : 0);

/**
 * A kept decision, graded as a check would grade it now. Until 1.72.4 a fold
 * the range hardly takes did not count as solved, so a call that was worse
 * than folding lost nothing, and such a fold before the flop had a rough
 * price. All it takes is kept with the decision; one that is right already
 * comes back as it is.
 */
export function regraded(d) {
  const fold = d?.actions?.findIndex(a => a.kind === 'fold') ?? -1;
  const played = d?.street === 'pre' ? RARE_STEP : PLAYED;
  if (fold < 0 || !d.evs || !(d.freqs?.[fold] < played)) return d;
  return { ...d, loss: lossOf(d.evs, d.freqs, d.chosen, played, d.actions), rough: !!d.rough && d.chosen !== fold };
}

/** The action the solve likes best for the user's cards among the solved ones. */
export function bestAction(d, played = 0) {
  let best = -1;
  (d.evs || []).forEach((v, a) => {
    if (!Number.isFinite(v) || (a !== d.chosen && d.actions?.[a]?.kind !== 'fold' && d.freqs[a] < played)) return;
    if (best < 0 || v > d.evs[best]) best = a;
  });
  return best;
}

/**
 * One hand's row: every decision checked (before the flop, then the flop
 * job's), what was lost in all, the costliest decision, and why any part
 * was left unchecked. `flop` is the worker's result for the hand, if any.
 */
export function handScore(hand, pre, flop, skip) {
  const decisions = [...(pre?.decisions || []), ...((flop?.ok && flop.decisions) || [])];
  let lost = 0, worst = null;
  for (const d of decisions) {
    const loss = counted(d);
    lost += loss;
    if (loss > 0 && (!worst || loss > counted(worst))) worst = d;
  }
  // what stopped the check, in a few words for the row's tag
  let tag = null, why = null;
  const cut = pre?.cut || (flop?.ok ? flop.cut : null);
  if (pre?.cut) {
    const c = pre.cut;
    if (c.who === 'game') { tag = 'not checked'; why = c.why; }
    else if (c.who === 'line') { tag = 'not solved'; why = c.why; }
    else if (c.who === 'other') {
      tag = 'off the solve';
      why = c.action ? `${c.pos}'s ${c.action.toLowerCase()} is a play the solve does not make here, so nothing after it is solved.` : `${c.pos}: ${c.why}.`;
    } else if (c.who === 'you') {
      tag = 'off the solve';
      why = c.action ? 'The solve never makes this play here, so what follows it is not solved. The loss shown is rough.' : `${c.why}.`;
    }
  } else if (flop && !flop.ok) { tag = 'flop not solved'; why = flop.error; }
  else if (flop?.ok && flop.cut) {
    const c = flop.cut;
    tag = `checked to the ${STREET_NAME[c.street].toLowerCase()}`;
    // (with three players on the flop the worker says which one it was)
    why = c.who === 'other'
      ? `${c.pos ? `${c.pos}'s` : "The other player's"} ${String(c.action || 'play').toLowerCase()} is one the solve hardly makes here (${Math.round((c.freq || 0) * 100)}% of the time), so nothing after it is solved.`
      : `The hand leaves the solved tree ${streetWord(c.street)}: ${c.why}.`;
  } else if (skip && hand.board.length >= 3) { tag = 'preflop only'; why = skip; }
  return { id: hand.id, lost, worst, decisions, tag, why, cut, waiting: false };
}

// "folding on the river where the solve calls"
const DID = { fold: 'folding', check: 'checking', call: 'calling', bet: 'betting', raise: 'raising', jam: 'going all-in' };
const DOES = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises', jam: 'goes all-in' };

/** What kind of mistake a decision is, as a key and in words; null for none. */
export function mistakeKind(d, played) {
  if (!(counted(d) > 0)) return null;
  const best = bestAction(d, played);
  if (best < 0 || best === d.chosen) return null;
  const did = d.actions[d.chosen].kind, does = d.actions[best].kind;
  const where = streetWord(d.street);
  const text = did === does || (DID[did] === DID[does])
    ? `${DID[did]} the wrong size ${where}`
    : `${DID[did]} ${where} where the solve ${DOES[does]}`;
  return { key: `${d.street}:${did}:${does}`, text };
}

/**
 * The session in numbers and in words, from its hand rows.
 * `{ hands, checked, partly, lost, per100, streets: { pre, 0, 1, 2 }, leak }`
 * where `leak` is the one kind of mistake that costs most, if one stands out.
 */
export function sessionSummary(rows, played = { pre: RARE_STEP, post: 0.05 }) {
  const streets = { pre: 0, 0: 0, 1: 0, 2: 0 };
  const kinds = new Map();
  let lost = 0, checked = 0, partly = 0, unchecked = 0;
  for (const row of rows) {
    if (!row.decisions.length && row.tag === 'not checked') { unchecked++; continue; }
    if (row.tag) partly++; else checked++;
    lost += row.lost;
    for (const d of row.decisions) {
      const loss = counted(d);
      if (!loss) continue;
      streets[d.street] += loss;
      const kind = mistakeKind(d, d.street === 'pre' ? played.pre : played.post);
      if (!kind) continue;
      const k = kinds.get(kind.key) || { text: kind.text, hands: 0, lost: 0 };
      k.hands++;
      k.lost += loss;
      kinds.set(kind.key, k);
    }
  }
  const n = checked + partly;
  let leak = null;
  for (const k of kinds.values()) if (!leak || k.lost > leak.lost) leak = k;
  // one place stands out when it is a habit (two hands or more) and a real
  // share of what was lost
  if (leak && !(leak.hands >= 2 && leak.lost >= 0.3 * lost)) leak = null;
  return { hands: rows.length, checked, partly, unchecked, lost, per100: n ? lost / n * 100 : 0, streets, leak };
}

/** bb with one decimal; under the noise line it reads 0.0. */
export const bbText = x => (Number.isFinite(x) ? (x < NOISE_BB ? '0.0' : x.toFixed(1)) : '');
