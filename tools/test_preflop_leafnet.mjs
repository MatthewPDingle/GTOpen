import assert from 'node:assert/strict';
import { DEFAULT_NET, FIRST_NET, NEW_GAME_MODEL, createLeafNet, netConfig, netOf, valueTip } from '../web/js/preflop_leafnet.js';

// a new game: learned flop values with the default net
assert.equal(NEW_GAME_MODEL, 'leafnet', 'every new game, tournament payouts included');
assert.equal(netOf(null), DEFAULT_NET, 'no game: the default net');
assert.deepEqual(netConfig(true, DEFAULT_NET), { leaf_net: 'v4' }, 'the default net is named in the game');

// games from before a second net shipped name no net and mean v1
assert.equal(netOf({ realization: 'leafnet' }), FIRST_NET, 'an unnamed net is v1');
assert.deepEqual(netConfig(true, FIRST_NET), {}, 'v1 stays unnamed, as in older saves');
assert.equal(netOf({ realization: 'leafnet', leaf_net: 'snap/run' }), 'snap/run', 'a loaded game keeps its own net');
assert.equal(netOf({ realization: 'balanced', leaf_net: 'v1' }), DEFAULT_NET);

// no net is sent when the game does not use learned values
assert.deepEqual(netConfig(false, DEFAULT_NET), {});

// the form's net: default, a loaded game's own, back to the default for a fresh scenario
const net = createLeafNet();
assert.deepEqual(net.config(true), { leaf_net: 'v4' });
assert.deepEqual(net.config(false), {});
net.load({ realization: 'leafnet' });
assert.deepEqual(net.config(true), {}, 'a re-solve of an old save keeps v1');
net.load(null);
assert.deepEqual(net.config(true), { leaf_net: 'v4' });

// the tag under MODEL says why a game has the values it has
assert.match(valueTip('leafnet', false), /leaf net: a neural net/);
assert.match(valueTip('leafnet', true), /prize money/);
assert.doesNotMatch(valueTip('leafnet', false), /prize money/);
// a game saved with the simpler estimate keeps its solve (tournament games had it until 1.44.0); a new build moves on
for (const icm of [false, true]) assert.match(valueTip('balanced', icm), /RE-SOLVE continues it as it is\. BUILD GAME starts a game with learned flop values/);
for (const tip of [valueTip('leafnet', false), valueTip('leafnet', true), valueTip('balanced', false)]) {
  assert.doesNotMatch(tip, /tick/i, 'there is no box to tick');
}
console.log('preflop leaf net defaults: ok');
