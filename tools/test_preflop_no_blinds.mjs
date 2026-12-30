// A Preflop Lab game where nobody posts a blind and everyone antes: its seats, what the engine is told, and how a
// loaded game reads back. The form itself is tested in tools/test_preflop_saved.mjs.
// node tools/test_preflop_no_blinds.mjs
import assert from 'node:assert/strict';
import { blindPosts, gameWithoutBlinds, noBlinds } from '../web/js/preflop_blinds.js';
import { scenarioConfig, scenarioGame } from '../web/js/preflop_scenarios.js';
import { straddleChoices } from '../web/js/preflop_straddle.js';
import { hasOldSeatName, positionsFor, readSeatScenario } from '../web/js/seat_names.js';

// ----- the seats: the button is the last to act, and nobody is a blind -----
assert.deepEqual(positionsFor(3, false), ['HJ', 'CO', 'BTN']);
assert.deepEqual(positionsFor(6, false), ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN']);
assert.deepEqual(positionsFor(9, false), ['UTG', 'UTG1', 'UTG2', 'UTG3', 'MP', 'LJ', 'HJ', 'CO', 'BTN']);
for (let n = 3; n <= 9; n++) {
  const seats = positionsFor(n, false);
  assert.equal(new Set(seats).size, n, 'every seat has its own name');
  assert.equal(seats.at(-1), 'BTN');
  assert.ok(!seats.includes('SB') && !seats.includes('BB') && !hasOldSeatName(seats));
  assert.deepEqual(blindPosts(seats, { blinds: 'none', smallBlind: 0.5, bigBlind: 1 }), seats.map(() => 0));
  assert.deepEqual(straddleChoices(seats).map(c => c.value), ['none'], 'no blind to raise');
}
assert.throws(() => blindPosts(['SB', 'BB'], { blinds: 'none' }), /3 or more players/);

// ----- the game -----
const boot = {
  players: 6, stack: 99, blinds: 'none', smallBlind: 0.5, bigBlind: 1, ante: 1, opens: '3,6', mult: '3', maxRaises: 3,
  limp: true, limperExtra: '1', allin: false, rakePct: 0, rakeCap: 0,
};
const cfg = scenarioConfig(boot);
assert.deepEqual([cfg.posts, cfg.ante, cfg.limp], [[0, 0, 0, 0, 0, 0], 1, false]);
assert.ok(!cfg.limper_extra && !cfg.utg_straddle && !cfg.straddle, 'nobody limps or straddles');
assert.ok(noBlinds(boot) && gameWithoutBlinds(cfg));
// what the greyed boxes hold makes no other game of it; the blinds do
assert.equal(scenarioGame({ ...boot, limp: false, smallBlind: 0.4, straddle: 2 }), scenarioGame(boot));
assert.notEqual(scenarioGame({ ...boot, blinds: '' }), scenarioGame(boot));

// ----- a scenario from before the choice, and a game with blinds, are what they were -----
const { blinds, ...before } = boot;
assert.ok(!noBlinds(before) && !noBlinds({}) && !noBlinds(undefined));
assert.deepEqual(scenarioConfig(before).posts, [0, 0, 0, 0, 0.5, 1]);
assert.ok(!gameWithoutBlinds(scenarioConfig(before)) && !gameWithoutBlinds({}) && !gameWithoutBlinds({ posts: [0, 0] }));

// ----- MP is a seat of its own at seven players without blinds, not an older name of LJ -----
const rows = { ...boot, players: 7, seatStacks: { MP: '80' } };
assert.deepEqual(readSeatScenario(rows).seatStacks, { MP: '80' });
assert.deepEqual(readSeatScenario({ ...rows, blinds: undefined }).seatStacks, { LJ: '80' });

console.log('no blinds: ok');
