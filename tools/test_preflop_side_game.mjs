import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  sameSideGame, sideGameConfig, sideGameFromConfig, sideGameName, sideGameOf, sideWorth, sideWorthText, usesSevenDeuce,
  usesSideGame,
} from '../web/js/preflop_side_game.js';
import { createPostflopSideGame, prizeLabel, sevenDeuceText, sideFingerprint } from '../web/js/postflop_side_game.js';
import { unsupportedPreflopFeatures } from '../web/js/version.js';

const SIX = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);

// No side game builds the config it always did: no new key at all.
for (const none of [null, undefined, {}, { kind: '' }, { kind: 'ocean', amount: 3 }]) {
  assert.deepEqual(sideGameConfig(none, SIX), {});
}
assert.equal(usesSideGame({}), false);
assert.equal(sideGameName({}), '');

// Stand-up: one flag a seat, true while the player stands.
const standUp = { kind: 'stand_up', amount: '2', seated: ['HJ', 'BB'] };
assert.deepEqual(sideGameConfig(standUp, SIX), {
  side_game: { kind: 'stand_up', amount: 2, standing: [true, false, true, true, true, false] },
});
// Squid: the squids each seat holds; the extra rules only when they are used.
assert.deepEqual(sideGameConfig({ kind: 'squid', amount: 1, held: { CO: '2', UTG: '' } }, SIX), {
  side_game: { kind: 'squid', amount: 1, held: [0, 0, 2, 0, 0, 0] },
});
const fullSquid = { kind: 'squid', amount: 1, held: { SB: 1 }, raisedFrom: '3', raisedAmount: '2', potsLeft: '4' };
assert.deepEqual(sideGameConfig(fullSquid, SIX), {
  side_game: { kind: 'squid', amount: 1, held: [0, 0, 0, 0, 1, 0], raised_from: 3, raised_amount: 2, pots_left: 4 },
});
// A higher price without a number of squids is no rule.
assert.deepEqual(sideGameOf({ kind: 'squid', amount: 1, raisedAmount: 5 }, SIX).raisedAmount, 0);
// A prize for one seat, by the seat's place at the table.
assert.deepEqual(sideGameConfig({ kind: 'seat_prize', amount: 5, seat: 'BTN' }, SIX), {
  side_game: { kind: 'seat_prize', amount: 5, seat: 3 },
});
// Seven-deuce: the usual rules (suited counts, everyone dealt in pays) are left out.
const sevenDeuce = { kind: 'seven_deuce', amount: '5' };
assert.deepEqual(sideGameConfig(sevenDeuce, SIX), { side_game: { kind: 'seven_deuce', amount: 5 } });
const strict = { kind: 'seven_deuce', amount: 2, suited: false, everyone: false };
assert.deepEqual(sideGameConfig(strict, SIX), {
  side_game: { kind: 'seven_deuce', amount: 2, suited: false, everyone: false },
});
assert.equal(sideGameName({ side_game: { kind: 'seven_deuce' } }), 'seven-deuce game');
assert.equal(usesSevenDeuce(sideGameConfig(strict, SIX)), true);
assert.equal(usesSevenDeuce(sideGameConfig(standUp, SIX)), false);
assert.equal(usesSevenDeuce({}), false);

// A built or loaded game fills the form with what built it.
for (const g of [standUp, fullSquid, { kind: 'seat_prize', amount: 5, seat: 'SB' }, sevenDeuce, strict]) {
  const cfg = { positions: SIX, ...sideGameConfig(g, SIX) };
  assert.equal(usesSideGame(cfg), true);
  assert.deepEqual(sideGameConfig(sideGameFromConfig(cfg), SIX), sideGameConfig(g, SIX));
}
assert.equal(sideGameFromConfig({ positions: SIX }), null);

// Fewer players: a seat that is gone does not count, and a prize for it goes to the small blind.
const four = ['CO', 'BTN', 'SB', 'BB'];
assert.deepEqual(sideGameConfig(standUp, four).side_game.standing, [true, true, true, false]);
assert.equal(sideGameConfig({ kind: 'seat_prize', amount: 5, seat: 'UTG' }, four).side_game.seat, 2);

// Scenarios saved before the list existed have no side game.
assert.equal(sameSideGame({}, { sideGame: null }, SIX), true);
assert.equal(sameSideGame({}, { sideGame: standUp }, SIX), false);
assert.equal(sameSideGame({ sideGame: sevenDeuce }, { sideGame: { ...sevenDeuce, suited: true, everyone: true } }, SIX), true);
assert.equal(sameSideGame({ sideGame: sevenDeuce }, { sideGame: { ...sevenDeuce, suited: false } }, SIX), false);
assert.equal(sameSideGame({ sideGame: { ...standUp, amount: 2, seated: ['BB', 'HJ'] } }, { sideGame: standUp }, SIX), true);

// What winning is worth: over the average of another player winning.
const all = n => Array.from({ length: n }, (_, w) => Array.from({ length: n }, (_, p) => (w === p ? 1 : -1 / (n - 1))));
sideWorth(all(6)).forEach(x => near(x, 1.2));
assert.equal(sideWorthText(all(6), SIX), 'Winning the pot is worth 1.2 bb extra to everyone.');
// three stand, three sit (stand-up, 1 bb each)
const half = [0, 1, 2, 3, 4, 5].map(w => [0, 1, 2, 3, 4, 5].map(p => (w > 2 || p > 2 ? 0 : w === p ? 2 : -1)));
assert.equal(sideWorthText(half, SIX), 'Winning the pot is worth nothing extra to BTN, SB and BB and 2.4 bb extra to everyone else.');
assert.equal(sideWorthText([[1.5, -1.5], [-1, 1]], ['BB', 'BTN']), 'Winning the pot is worth 2.5 bb extra to both players.');
assert.equal(sideWorthText([[2, -1, 0], [-1, 2, 0], [0, 0, 0]], ['SB', 'BB', 'BTN']),
  'Winning the pot is worth 2.5 bb extra to SB and BB and nothing extra to BTN.');
assert.equal(sideWorthText(null, SIX), '');
assert.equal(sideWorthText(all(3), SIX), '');

// The page's own request and the server's echo of it compare equal.
const gainsPrint = side_gains => sideFingerprint({ side_gains });
assert.equal(sideFingerprint({}), null);
assert.equal(gainsPrint([[1.2, -1.2], [-0.30000000000000004, 0.3]]), gainsPrint([[1.2, -1.2], [-0.3, 0.3]]));
assert.notEqual(gainsPrint([[1, -1], [-1, 1]]), gainsPrint([[2, -2], [-1, 1]]));
const prizePrint = seven_deuce => sideFingerprint({ seven_deuce });
assert.equal(prizePrint({ gain: 25, pay: 5 }), prizePrint({ gain: 25.000000000001, pay: 5, suited: true }));
for (const other of [{ gain: 20, pay: 5 }, { gain: 25, pay: 4 }, { gain: 25, pay: 5, suited: false }, null]) {
  assert.notEqual(prizePrint(other), prizePrint({ gain: 25, pay: 5 }));
}

// A flop's seven-deuce prize in words, on the form and in the line that describes the spot.
assert.equal(sevenDeuceText({ gain: 25, pay: 5 }), 'Winning the pot with 7-2 pays 25 bb extra, 5 bb of it from the other player.');
assert.equal(sevenDeuceText({ gain: 2.5, pay: 2.5, suited: false }), 'Winning the pot with offsuit 7-2 pays 2.5 bb extra, paid by the other player.');
assert.equal(prizeLabel({ seven_deuce: { gain: 25, pay: 5 } }), '7-2 prize 25');
assert.equal(prizeLabel({}), '');

// An older GTOpen program would ignore the side game: the page asks for a restart.
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 41 }, { sideGame: true }), ['a side game']);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 42 }, { sideGame: true }), []);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 41 }, { sideGame: true, sevenDeuce: true }), ['a side game']);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 42 }, { sideGame: true, sevenDeuce: true }), ['the seven-deuce game']);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 45 }, { sideGame: true, sevenDeuce: true }), []);

// The form has the list, the lab reads it, and a flop takes it along.
const read = file => readFileSync(new URL(`../web/${file}`, import.meta.url), 'utf8');
assert.match(read('index.html'), /<select id="pfl-side-game">/);
assert.ok(read('index.html').includes('<option value="seven_deuce">Seven-deuce</option>'));
const lab = read('js/preflop_lab.js');
for (const text of ['...sideGame.config()', '...sideGame.scenario()', 'sideGame.restore(p)', 'sideGame.load(cfg)', 'sideGame.hold(payouts)']) {
  assert.ok(lab.includes(text), text);
}
const app = read('js/app.js');
assert.equal(app.split('postflopSide.set(').length, app.split('postflopIcm.set(').length, 'every spot that fills the form sets both');
assert.equal(app.split('postflopSide.set(ex)').length, 3, 'both exports pass their side game and note on');
assert.equal(app.split('...sideGame,').length, 3, 'two and three players ask for it');

// The row on Setup/Solve Postflop: what it asks the server for, with the box on and off.
const { El } = await import('./mini_dom.mjs');
const holder = new El('div'), anchor = new El('div');
holder.append(anchor);
let players = ['BB', 'BTN'], paid = false;
const side = createPostflopSideGame(anchor, { names: () => players, payouts: () => paid });
const row = holder.children[1], box = row.querySelector('input'), words = row.querySelector('p');
const seven = { gain: 25, pay: 5 };
assert.equal(row.hidden, true);
side.set({ seven_deuce: seven });
assert.equal(row.hidden, false);
assert.equal(words.textContent, sevenDeuceText(seven));
assert.deepEqual(side.request(), { seven_deuce: seven });
box.checked = false;
assert.deepEqual(side.request(), {}, 'the box leaves the prize out');
box.checked = true;
paid = true; side.refresh();
assert.deepEqual([side.request(), row.hidden], [{}, true], 'not with tournament payouts');
paid = false; players = ['SB', 'BB', 'BTN']; side.refresh();
assert.deepEqual([side.request(), row.hidden], [{}, true], 'not with three players');
players = ['BB', 'BTN'];
side.set({ side_gains: [[1, -1], [-1, 1]] });
assert.deepEqual(side.request(), { side_gains: [[1, -1], [-1, 1]] });
side.set({ side_note: 'Solved without the prize.' });
assert.deepEqual([side.request(), row.hidden, words.textContent], [{}, false, 'Solved without the prize.']);
side.set({});
assert.deepEqual([side.request(), row.hidden], [{}, true]);
assert.ok(read('js/hand_check.js').includes('side_gains: exp.side_gains'));
console.log('Side games on the form, saved scenarios, loaded games, their worth and flops sent on passed.');
