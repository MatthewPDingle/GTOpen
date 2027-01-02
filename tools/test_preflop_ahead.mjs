// When a new tournament game in the Preflop Lab counts the next hands, and
// what its tag says. node tools/test_preflop_ahead.mjs
import assert from 'node:assert/strict';
import { AHEAD_LEVEL, SHORT_STACK, nextHandsTag, withNextHands } from '../web/js/preflop_ahead.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const game = {
  positions: ['CO', 'BTN', 'SB', 'BB'], posts: [0, 0, 0.5, 1], stack: 30, stacks: [30, SHORT_STACK, 18, 25],
  icm: { payouts: [50, 30, 20], stack_off: 0.4 },
};
const hands = (cfg, level = AHEAD_LEVEL) => withNextHands(cfg, level).icm?.hands_ahead;

assert.equal(hands(game), 3);
assert.deepEqual(withNextHands(game, AHEAD_LEVEL), { ...game, icm: { ...game.icm, hands_ahead: 3 } }, 'nothing else changes');
assert.equal(hands({ ...game, stacks: undefined, stack: 10 }), 3, 'one stack for all');
for (const [why, other] of Object.entries({
  'nobody is short': { stacks: [30, SHORT_STACK + 1, 18, 25] },
  'a cash game': { icm: undefined },
  bounties: { icm: { ...game.icm, bounties: { seats: [1, 1, 1, 1] } } },
  'a straddle': { utg_straddle: true },
  'another straddle': { straddle: { posts: [] } },
  'no blinds': { posts: [0, 0, 0, 0], ante: 1 },
  'two players': { positions: ['SB', 'BB'], posts: [0.5, 1], stacks: [10, 10] },
})) {
  const cfg = { ...game, ...other };
  assert.equal(withNextHands(cfg, AHEAD_LEVEL), cfg, why);
}
assert.equal(withNextHands(game, AHEAD_LEVEL - 1), game, 'a server that cannot');
assert.ok(NEEDS_SERVER_LEVEL >= AHEAD_LEVEL);

assert.equal(nextHandsTag(game), null);
assert.equal(nextHandsTag(undefined), null);
const [words, tip] = nextHandsTag(withNextHands(game, AHEAD_LEVEL));
assert.equal(words, 'next 3 hands counted');
assert.match(tip, /plays the next 3 hands/);
console.log('ok');
