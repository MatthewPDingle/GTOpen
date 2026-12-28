import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  sameSideGame, sideGameConfig, sideGameFromConfig, sideGameName, sideGameOf, sideWorth, sideWorthText, usesSevenDeuce,
  usesSideGame,
} from '../web/js/preflop_side_game.js';
import { sideFingerprint } from '../web/js/postflop_side_game.js';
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
assert.equal(sideFingerprint(undefined), null);
assert.equal(sideFingerprint([[1.2, -1.2], [-0.30000000000000004, 0.3]]), sideFingerprint([[1.2, -1.2], [-0.3, 0.3]]));
assert.notEqual(sideFingerprint([[1, -1], [-1, 1]]), sideFingerprint([[2, -2], [-1, 1]]));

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
assert.equal(app.split('postflopSide.set(ex.side_gains, ex.side_note)').length, 3, 'both exports pass their note on');
assert.ok(read('js/hand_check.js').includes('side_gains: exp.side_gains'));
console.log('Side games on the form, saved scenarios, loaded games, their worth and flops sent on passed.');
