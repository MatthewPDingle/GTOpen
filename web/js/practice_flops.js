// Practice on a new flop every hand: the lines it is offered for, a hand of
// such a line at its whole table, and the words around it.
//
// Pure, no page (`node tools/test_practice.mjs`). The server solves the flops
// (crates/server/src/practice_flops.rs); the round is practice.js.

import { counted, bbText } from './hand_check.js';
import { num } from './hand_words.js';
import { seatNames } from './seat_names.js';
import { texOf } from './textures.js';

/** The server level that solves a new flop for every hand. */
export const FLOPS_LEVEL = 67;

// ------------------------------------------------------------- the lines --

const RAISES = ['', 'opens', '3-bets', '4-bets', '5-bets'];

// Every step that is not a fold: `{ seat, verb, raise, to }`.
function said(steps, names) {
  let raises = 0, limps = 0;
  return steps.filter(s => s.kind !== 'fold').map(s => {
    const raise = s.kind === 'raise' || s.kind === 'jam';
    if (raise) raises++;
    const verb = s.kind === 'check' ? 'checks' : !raise ? (raises ? 'calls' : 'limps')
      : raises === 1 && limps ? 'raises' : RAISES[raises] || 'raises again';
    if (!raise && !raises) limps++;
    return { pos: names[s.seat], verb, raise, to: s.to };
  });
}

/**
 * The two-player lines of a game (`/api/practice/lines`) with a name each and
 * the two seats, first to act after the flop first. A line is named by its last
 * raise and the call of it, "BB 3-bets, BTN calls": the rest follows from the
 * seats. A second line of the same name says every step, and then its sizes.
 */
export function namedLines({ lines = [], config = {} } = {}) {
  const names = seatNames(config.positions || []), taken = new Set();
  return lines.map(line => {
    const steps = said(line.steps, names), last = steps.map(s => s.raise).lastIndexOf(true);
    const short = last < 0 ? steps.slice(-2) : [steps[last], steps.at(-1)];
    const words = (list, sizes) => list.map(s => `${s.pos} ${s.verb}${sizes && s.raise ? ` to ${num(s.to)}` : ''}`).join(', ');
    const name = [words(short), words(steps), words(steps, true)].find(w => !taken.has(w));
    if (!name) return null;
    taken.add(name);
    return { ...line, name, names: line.seats.map(s => names[s]), config };
  }).filter(Boolean);
}

/** What the server solves for a line: the Preflop Lab's export of it with the
 *  bet sizes of Setup (`sizes`). The board is the server's to choose. */
export function lineSpot(line, ex, sizes) {
  return {
    ...sizes, board: '', range_oop: ex.range_oop, range_ip: ex.range_ip,
    starting_pot: ex.pot_bb, effective_stack: ex.eff_stack_bb, rake_pct: ex.rake_pct || 0, rake_cap: ex.rake_cap || 0,
    ...(ex.icm ? { icm: ex.icm } : {}), ...(ex.side_gains ? { side_gains: ex.side_gains } : {}),
    ...(ex.seven_deuce ? { seven_deuce: ex.seven_deuce } : {}), positions: line.names,
  };
}

/** The seats, stacks and posts of a game in the Preflop Lab, as a hand nobody
 *  has acted in yet. `steps` (`{ seat, kind, to }`) is the play before the
 *  flop. */
export function gameHand(cfg, steps) {
  const names = seatNames(cfg.positions), n = names.length;
  // antes and money the house adds are paid on top of the stacks: one share a seat
  const dead = ((+cfg.ante || 0) * n + (+cfg.bb_ante || 0) + (+cfg.splash || 0)) / n;
  const stack = i => +(cfg.stacks?.[i] ?? cfg.stack);
  const put = cfg.posts.map(Number);
  const hand = {
    id: '', n, hero: 0, cards: [], bb: 1, seats: names.map((pos, i) => ({ pos, stack: stack(i) + dead })),
    ante: dead, posts: [...put], board: [], pre: [], flop: [], turn: [], river: [], end: null,
  };
  for (const { seat, kind, to } of steps) {
    const s = { p: seat, a: kind === 'jam' ? 'raise' : kind };
    if (s.a === 'call' || s.a === 'raise') {
      s.to = Math.min(s.a === 'call' ? Math.max(...put) : to, stack(seat));
      put[seat] = s.to;
      if (s.to >= stack(seat) - 0.005) s.allin = true;
    }
    hand.pre.push(s);
  }
  return hand;
}

/** A hand of two seats (`solveHand`, `endingOf`) at the whole table of the
 *  game its line is from, with the play before the flop. */
export function atTable(hand, line) {
  if (!line) return hand;
  // the first to act after the flop sits in seat 1 of a hand of two
  const seat = p => line.seats[1 - p], move = s => ({ ...s, p: seat(s.p) });
  const whole = gameHand(line.config, line.steps);
  const bySeat = (list, none) => whole.seats.map((_, i) => (line.seats.includes(i) ? list[1 - line.seats.indexOf(i)] : none));
  return {
    ...whole, id: hand.id, hero: seat(hand.hero), cards: hand.cards, board: hand.board,
    flop: hand.flop.map(move), turn: hand.turn.map(move), river: hand.river.map(move),
    end: hand.end && { ...hand.end, shown: bySeat(hand.end.shown, null), won: bySeat(hand.end.won, 0) },
  };
}

// --------------------------------------------------------------- the words --

/** "about 3 s", "about 2 min"; '' while nobody can say. */
export function leftWords(seconds) {
  if (!(seconds > 0)) return '';
  return seconds < 60 ? `about ${Math.max(1, Math.round(seconds))} s` : `about ${Math.round(seconds / 60)} min`;
}

/** Why a hand came on the flop of the hand before. `next`: how far the next
 *  flop was then, `since`: the seconds since. */
export function sameFlopWords(next, since) {
  if (next.held) return 'Same flop, the next one waits for another solve';
  if (next.error) return 'Same flop, the next one could not be solved';
  const left = next.left - since;
  return `Same flop, the next one is ready ${leftWords(left) ? `in ${leftWords(left)}` : 'soon'}`;
}

const KINDS = [
  ['paired flops', t => t.paired],
  ['flops of one suit', t => t.mono],
  ['ace-high flops', t => t.acehigh],
  ['flops with three cards close together', t => t.connected],
  ['low flops', t => t.low],
  ['flops with two cards of one suit', t => t.twotone],
];

/** The kind of flop most of a round's loss was on, in a sentence, or '' when
 *  there is none. `items` as in `roundSum`. */
export function flopWords(items) {
  const done = items.filter(x => x.answers?.length).map(x => ({
    flop: x.answers[0].hand.board.slice(0, 3).join(''), lost: x.answers.reduce((a, q) => a + counted(q.g), 0),
  }));
  const cost = list => list.reduce((a, x) => a + x.lost, 0), all = cost(done);
  if (done.length < 6 || all < 0.5) return '';
  for (const [words, is] of KINDS) {
    const some = done.filter(x => is(texOf(x.flop))), wrong = some.filter(x => x.lost > 0);
    // more than one flop, and no more than half of the hands: else it says nothing about the kind
    if (new Set(wrong.map(x => x.flop)).size < 2 || some.length > done.length / 2 || cost(some) <= 0.6 * all) continue;
    return `${cost(some) > 0.99 * all ? 'All' : `${bbText(cost(some))} bb`} of it went on ${words}, ${some.length} of your ${done.length} hands.`;
  }
  return '';
}
