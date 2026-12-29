// The table of My Hands: seats round the felt, the user at the bottom, the
// cards, the chips and the pot.
//
// Pure: it makes HTML from a hand and a frame, no page (`node
// tools/test_hand_table.mjs`). The replay of a checked hand, a live hand being
// typed in (live_page.js) and practice draw the same table with it; what
// differs is passed in.
//
// A frame is what `replayFrames` (hand_replay.js) and `play` (live_hand.js)
// give: `{ board, pot, put, stacks, live, step, end?, shown?, won?, out? }`.
// Amounts are written by `money`, so a table can be in bb or in dollars.

import { SUIT_GLYPH } from './cards.js';
import { num } from './hand_words.js';
import { seatSpots, buttonSeat, stepBadge } from './hand_replay.js';

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
/** One card in its suit's colour. */
export const cardHtml = c => `<span class="mh-cd suit-${c[1]}">${c[0]}${SUIT_GLYPH[c[1]]}</span>`;
export const cardsHtml = list => list.map(cardHtml).join('');
/** The place of a card still to be picked. */
export const EMPTY_CARD = '<span class="mh-cd empty" aria-hidden="true">A♠</span>';

// Where the seats and their chips go, in percent of the table's box.
//  - `wide`: the replay's table, 300 px tall (app.css). A seat's chips sit
//    toward the middle, in the free row over the board or under the pot line
//    (35% and 64.5% of the height); a seat beside the middle keeps them beside it.
//  - `tall`: a phone held upright. The seats stand on an upright oval, so the
//    ones at the sides keep their chips beside the board and pot.
const SHAPES = {
  wide: {
    at: (n, hero) => seatSpots(n, hero, { rx: 42, ry: 32.3 }),
    chip: p => ({ x: p.x + (50 - p.x) * 0.42, y: Math.abs(p.y - 50) <= 12 ? p.y + (50 - p.y) * 0.42 : p.y < 50 ? 35 : 64.5 }),
    // the button sits beside the seat's box, on the side of the middle
    button: (p, me) => ({ x: p.x + (p.x < 49 ? 9.5 : -9.5), y: p.y + (me ? 6 : 4) }),
  },
  tall: {
    // (of three, the two others stand higher: beside the board their boxes would cover its first and last card)
    at: (n, hero) => seatSpots(n, hero, { rx: 39.5, ry: 39 }).map(p => ({ x: p.x, y: p.y - (n === 3 && p.y < 50 ? 8 : 1) })),
    chip: p => (Math.abs(p.x - 50) < 8
      ? { x: 50, y: p.y < 50 ? p.y + 13 : p.y - 16.5 }
      : { x: p.x + (50 - p.x) * 0.44, y: p.y + (50 - p.y) * (Math.abs(p.y - 50) < 14 ? 0.05 : 0.3) + (Math.abs(p.y - 50) < 5 ? 11 : 0) }),
    // beside the seat's box, and clear of its chips, which lie lower at the top seats
    button: (p, me) => ({ x: p.x + (p.x > 51 ? -12.3 : 12.3), y: p.y + (me ? 3 : p.y <= 36 && Math.abs(p.x - 50) >= 8 ? 0 : 5.5) }),
  },
};

// A knockout hand's bounty on a seat, counted in starting bounties; nothing
// where the file does not say it.
const headHtml = (x, me) => (x >= 0
  ? `<small data-tip="The bounty on ${me ? 'your' : 'this player’s'} head: ${num(x)} times what every player started with.">KO ${num(x)}x</small>` : '');

/**
 * The table as HTML.
 *  - `hand`: `{ n, hero, cards, seats: [{ pos }] }`; `frame` as above;
 *  - `shape` 'wide' or 'tall'; `money(x)` writes an amount, `unit` follows the pot;
 *  - `verdict`: 'ok' / 'sm' / 'bg' on the seat of the user's own action;
 *  - `gone`: `{ back, who }`, the part of a bet nobody can call (`uncalled`);
 *  - `turn`: the seat whose move it is, lit, with `turnBadge` on it;
 *  - `heroCards`, `board`: HTML in place of the user's cards and the board;
 *  - `act(i)`: attributes for seat i's box and `chipsAct(i)` for its stack,
 *    which then are buttons (typing in a live hand).
 */
export function tableHtml({
  hand, frame: f, shape = 'wide', money = num, unit = ' bb', verdict = '', gone = { back: 0, who: -1 },
  turn = -1, turnBadge = '', heroCards = null, board = null, act = null, chipsAct = null, badge = stepBadge(f),
}) {
  const place = SHAPES[shape] || SHAPES.wide;
  const spots = place.at(hand.n, hand.hero);
  // a hand of a two-player spot names the seat with the button itself (-1: neither)
  const btn = hand.button ?? buttonSeat(hand.n);
  const seats = hand.seats.map((seat, i) => {
    const me = i === hand.hero, acted = f.step?.p === i && !!badge, now = i === turn;
    const cls = ['mh-seat', me ? 'me' : f.live[i] ? 'vs' : '', spots[i].y > 50 ? 'low' : '', f.live[i] ? '' : 'out',
      acted ? 'act' : '', acted && me ? verdict : '', now ? 'turn' : ''].filter(Boolean).join(' ');
    const shown = f.end && !me ? f.shown[i] : null;
    const held = me ? heroCards ?? cardsHtml(hand.cards) : shown ? cardsHtml(shown) : f.live[i] ? '<i class="bk"></i><i class="bk"></i>' : '';
    // the last step: who took the pot, and what a cash-out paid
    const took = !f.end ? '' : f.won[i] > 0 ? `WINS ${money(f.won[i])}` : f.out[i] > 0 ? `CASHED OUT ${money(f.out[i])}` : '';
    const label = now ? turnBadge : acted ? badge : took;
    const chip = f.put[i] > 0 ? place.chip(spots[i]) : null;
    const dealer = i === btn ? place.button(spots[i], me) : null;
    const name = act?.(i), stack = chipsAct?.(i);
    const box = act || chipsAct
      ? `<span class="bx"><button type="button" class="nm" ${name || 'disabled'}><b>${esc(seat.pos)}</b></button><button type="button" class="stk" ${stack || 'disabled'}>${money(f.stacks[i])}</button></span>`
      : `<span class="bx"><b>${esc(seat.pos)}</b><span>${money(f.stacks[i])}</span>${headHtml(hand.heads?.[i], me)}</span>`;
    return `<div class="${cls}${shown ? ' shown' : ''}${took ? ' took' : ''}" style="left:${spots[i].x}%;top:${spots[i].y}%">` +
      (label ? `<span class="bdg">${esc(label)}</span>` : '') +
      `<span class="cds">${held}</span>${box}</div>` +
      (chip ? `<span class="mh-chip" style="left:${chip.x.toFixed(1)}%;top:${chip.y.toFixed(1)}%">${money(f.put[i])}</span>` : '') +
      (dealer ? `<span class="mh-dealer" style="left:${dealer.x.toFixed(1)}%;top:${dealer.y.toFixed(1)}%" data-tip="The button">D</span>` : '');
  }).join('');
  // the pot the players play for: a shove for more than anyone can call
  // has the rest going back, and the line says so
  const total = f.pot + f.put.reduce((a, b) => a + b, 0) - gone.back;
  const whose = gone.who === hand.hero ? 'You have' : `${hand.seats[gone.who]?.pos || 'This player'} has`;
  const back = gone.back > 0 ? ` <span class="gb" data-tip="${esc(`${whose} ${money(f.put[gone.who])}${unit} in, ${money(gone.back)}${unit} more than anyone can call. That part goes back whatever happens, so it is not in the pot.`)}">· ${money(gone.back)} goes back</span>` : '';
  return `<div class="mh-table${shape === 'tall' ? ' tall' : ''}"><div class="felt"></div>` +
    `<div class="mid"><span class="bd">${board ?? (f.board.length ? cardsHtml(f.board) : '')}</span><span class="pot">POT <b>${money(total)}</b>${unit}${back}</span></div>${seats}</div>`;
}
