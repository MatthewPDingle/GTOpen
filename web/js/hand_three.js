// My Hands: a flop that three players saw, as a job for the hands worker
// (`crates/server/src/hands_three.rs`). Pure: `node tools/test_hand_three.mjs`.
//
// It is `flopJob` (hand_check.js) for one player more: the three ranges that
// reach the flop, the real pot and stacks, and the sizes really used. The
// difference is the bet sizes beside those. Three players make the same menu
// into a game many times as big, so the job carries several menus, the widest
// first, and the worker takes the widest that the computer solves in a few
// minutes: a 3-bet pot gets them all, a wide single-raised pot 100 bb deep
// one size a street.

import { ADDED_WEIGHT, DEFAULT_ALLIN, atTheFlop, flopOrder, handIcm, round, stackSpent, withSize } from './hand_check.js';

/** The server level that checks a flop of three. */
export const THREE_LEVEL = 50;

const menu = (bet, raise, raises) => ({ bet, raise: Array.isArray(raise) ? raise : [raise, raise, raise], raises });
/** The bet sizes of a flop of three (flop, turn, river), widest first; what
 *  goes first is what costs the most for what it shows: the small river bet,
 *  the second flop size, the raise after a raise. `raises`: how many a street
 *  may have. */
export const THREE_MENUS = [
  menu(['33 75', '75', '33 75'], '60', 2),
  menu(['33 75', '75', '75'], '60', 2),
  menu(['50', '75', '75'], '60', 2),
  menu(['50', '75', '75'], '100', 2),
  menu(['50', '75', '75'], '100', 1),
  menu(['50', '75', '75'], '150', 1),
  menu(['50', '75', '75'], ['100', '', ''], 1),
];

/** The seats of a hand's three-way flop, first to act first, and the money
 *  there: `{ flop, seats }`. Null when it had none, or none that can be
 *  solved: the user had folded, or somebody was all-in before it. */
export function threeAt(hand) {
  if (hand.board.length < 3) return null;
  const flop = atTheFlop(hand);
  if (flop.players.length !== 3 || !flop.players.includes(hand.hero)) return null;
  const seats = flopOrder(hand).filter(i => flop.live[i]);
  return seats.every(i => flop.behind[i] > 0.01) ? { flop, seats } : null;
}

/** Whether a hand checked before the flop (`pre`: what the check kept) saw a
 *  flop of three that the worker can solve, with something for the user to
 *  decide on it. */
export function threeOnFlop(hand, pre) {
  if (!pre || pre.cut || !pre.end?.three || !threeAt(hand)) return false;
  return [hand.flop, hand.turn, hand.river].some(street => (street || []).some(s => s.p === hand.hero));
}

// The hand on its three-way flop: the steps up to the user's last decision,
// and every menu with the sizes really used on it. A real size takes the
// nearest menu size's place, a real raise the place of that player's raises.
function played(hand, { flop, seats }) {
  const hero = seats.indexOf(hand.hero);
  const sizes = THREE_MENUS.map(m => seats.map(() => [0, 1, 2].map(st => ({ bet: m.bet[st], raise: m.raise[st] }))));
  const steps = [];
  let pot = flop.pot, allin = DEFAULT_ALLIN, lastMine = -1, most = 0;
  const live = [true, true, true];
  const streets = [hand.flop, hand.turn, hand.river];
  for (let st = 0; st < 3 && hand.board.length >= 3 + st; st++) {
    if (st > 0) steps.push({ kind: 'card', card: hand.board[2 + st] });
    const put = [0, 0, 0], raises = [[], [], []];
    for (const s of streets[st] || []) {
      const w = seats.indexOf(s.p);
      if (w < 0) continue;
      const step = { kind: 'action', who: w, action: s.a };
      if (s.a === 'bet' || s.a === 'raise') {
        step.to = s.to;
        const facing = Math.max(...put);
        if (facing > 0) raises[w].push(s.to / facing);
        else for (const menu of sizes) menu[w][st].bet = withSize(menu[w][st].bet, s.to / pot * 100);
        // the tree makes a bet that commits most of what can be won all-in: a
        // real bet that did, and was not all-in, turns that rule off
        const others = seats.map((p, i) => (i !== w && live[i] ? flop.behind[p] : 0));
        const stack = Math.min(flop.behind[s.p], Math.max(...others));
        const committed = (stackSpent(flop, seats, w, hand, st) + s.to) / stack;
        if (!s.allin && committed >= DEFAULT_ALLIN / 100) allin = 100;
      }
      if (s.a === 'fold') live[w] = false;
      if (s.to != null) put[w] = s.to;
      if (w === hero) lastMine = steps.length;
      steps.push(step);
    }
    raises.forEach((list, w) => {
      if (!list.length) return;
      const real = [...new Set(list.map(m => `${Math.max(1.01, m).toFixed(2)}x`))].join(' ');
      for (const menu of sizes) menu[w][st].raise = real;
    });
    most = Math.max(most, raises.reduce((n, list) => n + list.length, 0));
    pot += put.reduce((a, b) => a + b, 0);
  }
  const menus = [], seen = new Set();
  sizes.forEach((m, i) => {
    const full = { sizes: m, max_raises: Math.max(THREE_MENUS[i].raises, most) };
    const key = JSON.stringify(full);
    if (!seen.has(key)) { seen.add(key); menus.push(full); }
  });
  return { hero, steps, lastMine, menus, allin };
}

/**
 * The job for the hands worker, or null when this hand has none (`threeAt`,
 * or no decision after the flop). `exp` is `/api/preflop/export3` at the
 * line's end; the rest as in `flopJob`.
 */
export function threeJob(hand, exp, { held = [], offset = 0, game = null } = {}) {
  const at = threeAt(hand);
  if (!at) return null;
  const { hero, steps, lastMine, menus, allin } = played(hand, at);
  if (lastMine < 0) return null;
  const { flop, seats } = at;
  // The worker checks contributions from before_hand against this pot.
  // Keep the same precision on both sides of that check.
  const chips = exp.icm?.before_hand ? x => x : round;
  const mine = hand.cards.join('');
  const ranges = [...exp.ranges];
  const added = !((held[hand.hero + offset] || 0) >= ADDED_WEIGHT);
  if (added) ranges[hero] = `${ranges[hero]},${mine}:${ADDED_WEIGHT}`;
  return {
    id: hand.id,
    hero,
    combo: mine,
    added,
    steps: steps.slice(0, lastMine + 1),
    three: {
      spot: {
        board: hand.board.slice(0, 3).join(''),
        ranges,
        starting_pot: chips(flop.pot),
        stacks: seats.map(i => chips(flop.behind[i])),
        sizes: [],
        rake_pct: exp.rake_pct || 0,
        rake_cap: exp.rake_cap || 0,
        allin_threshold: allin,
        ...(exp.icm ? { icm: handIcm(exp.icm, hand, flop, seats, offset, game) } : {}),
        ...(exp.side_gains ? { side_gains: exp.side_gains } : {}),
        seats: seats.map(i => hand.seats[i].pos),
      },
      menus,
    },
  };
}

/**
 * The sizes OPEN IN BROWSE may fill in for a job of three, widest first: its
 * menus from the `from`-th on (the one the check solved). Setup gets one list
 * a street for all three players, so each is theirs together.
 */
export function browseThree(job, from = 0) {
  const together = lists => {
    const all = [...new Set(lists.join(' ').split(/\s+/).filter(Boolean))];
    const pct = all.filter(x => /^[\d.]+$/.test(x)).sort((a, b) => a - b);
    return [...pct, ...all.filter(x => !pct.includes(x))].join(' ');
  };
  const { menus } = job.three;
  return menus.slice(Math.min(Math.max(0, from || 0), menus.length - 1)).map(m => ({
    sizes: [0, 1, 2].map(st => ({ bet: together(m.sizes.map(p => p[st].bet)), raise: together(m.sizes.map(p => p[st].raise)) })),
    max_raises: m.max_raises,
  }));
}

/** The spot a job's flop is solved on, with two players or three: what the
 *  odds of a decision read the rake, the payouts and the side game from. */
export const spotOf = job => job?.three?.spot || job?.spot;

/** What the page says beside the solve's play in a pot of three. */
export const THREE_TIP = 'Three players saw this flop. A three-way solve is less exact than one of two players, so trust the big mistakes and take small losses as close calls. WHY is worked out for flops of two players only.';
