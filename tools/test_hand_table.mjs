// The table of My Hands (web/js/hand_table.js): node tools/test_hand_table.mjs
import assert from 'node:assert/strict';
import { tableHtml, cardsHtml, EMPTY_CARD } from '../web/js/hand_table.js';

const count = (html, re) => (html.match(re) || []).length;
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const hand = { n: 6, hero: 2, cards: ['Jh', 'Jd'], seats: POS.map(pos => ({ pos })) };
const frame = {
  board: ['Ks', '8s', '4d'], pot: 18.5, put: [0, 0, 0, 0, 0, 6.1], stacks: [100, 100, 91, 100, 99.5, 84.9],
  live: [false, false, true, false, false, true], step: { p: 5, a: 'bet', to: 6.1, street: 0 },
};

// the replay: no buttons, the last action on its seat, the pot with the bet in it
let html = tableHtml({ hand, frame });
assert.equal(count(html, /class="mh-seat/g), 6);
assert.equal(count(html, /<button/g), 0);
assert.match(html, /POT <b>24\.6<\/b> bb/);
assert.match(html, /BET 6\.1/);
assert.equal(count(html, /class="mh-chip"/g), 1);
assert.equal(count(html, /class="bk"/g), 2, 'card backs only at a seat still in against the user');
assert.equal(count(html, /mh-seat[^"]*\bout\b/g), 4);
assert.ok(html.startsWith('<div class="mh-table">'));

// typing in a hand: a seat's name and its stack are two buttons, in dollars,
// and the seat to act wears its own badge
html = tableHtml({
  hand, frame, shape: 'tall', money: x => `$${x * 5}`, unit: '', turn: 2, turnBadge: 'YOUR MOVE',
  heroCards: cardsHtml(['Jh']) + EMPTY_CARD, act: i => (i === 2 ? 'data-l="sit"' : ''), chipsAct: () => 'data-l="stack"',
});
assert.ok(html.startsWith('<div class="mh-table tall">'));
assert.equal(count(html, /class="nm"/g), 6);
assert.equal(count(html, /class="nm" disabled/g), 5);
assert.equal(count(html, /class="stk" data-l="stack"/g), 6);
assert.match(html, /YOUR MOVE/);
assert.match(html, /POT <b>\$123<\/b>/);
assert.equal(count(html, /mh-cd empty/g), 1);

// nothing leaves the table's box, whatever the number of seats, in either shape
for (const shape of ['wide', 'tall']) for (let n = 2; n <= 9; n++) for (let hero = 0; hero < n; hero++) {
  const seats = Array.from({ length: n }, (_, i) => ({ pos: `S${i}` })), all = Array(n).fill(1);
  const out = tableHtml({ hand: { n, hero, cards: ['Ah', 'Ad'], seats }, shape, frame: { board: [], pot: 0, put: all, stacks: all, live: all.map(() => true), step: null } });
  const spots = [...out.matchAll(/left:([\d.-]+)%;top:([\d.-]+)%/g)].map(m => [+m[1], +m[2]]);
  assert.equal(spots.length, 2 * n + 1, 'every seat, its chips and the button');
  assert.ok(spots.every(([x, y]) => x > 0 && x < 100 && y > 0 && y < 100), `${shape} ${n} ${hero}`);
}
console.log('hand table: ok');
