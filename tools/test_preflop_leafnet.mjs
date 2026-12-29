import assert from 'node:assert/strict';
import {
  DEFAULT_NET, DEFAULT_NET_3P, DEFAULT_NET_ICM, FIRST_NET, NET_3P_LEVEL, NET_3P_PRIZES_LEVEL, NET_ICM_LEVEL,
  NEW_GAME_MODEL,
  createLeafNet, net3Config, net3Of, netConfig, netIcmConfig, netIcmOf, netOf, valueTip,
} from '../web/js/preflop_leafnet.js';
import { readFileSync } from 'node:fs';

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

// the three-player net: a new game names it, except without learned values
assert.equal(DEFAULT_NET_3P, 'v1');
assert.deepEqual(net3Config(true, 'v1'), { leaf_net_3p: 'v1' });
assert.deepEqual(net3Config(false, 'v1'), {}, 'not without learned values');
assert.deepEqual(net3Config(true, null), {}, 'a game from before it shipped keeps its check-down');
assert.equal(net3Of(null), 'v1', 'no game: the default');
assert.equal(net3Of({ realization: 'leafnet', leaf_net: 'v4' }), null, 'an old save keeps its three-player check-down');
assert.equal(net3Of({ realization: 'leafnet', leaf_net: 'v4', leaf_net_3p: 'v1' }), 'v1');
assert.equal(net3Of({ realization: 'balanced' }), 'v1', 'BUILD GAME from a simple-values save makes a new game');
// the level must be the server's: version.rs says which level knows the field
const level = +/SERVER_LEVEL: u32 = (\d+);/.exec(readFileSync(new URL('../crates/server/src/version.rs', import.meta.url), 'utf8'))[1];
assert.ok(level >= NET_3P_LEVEL, `the server's level ${level} is below ${NET_3P_LEVEL}`);

// the form's nets: only to a server that knows the three-player net, since an older one would
// quietly build the game with three-player flops checked down
const nets = createLeafNet();
assert.deepEqual(nets.config(true), { leaf_net: 'v4' }, 'server not heard from yet');
nets.server({ server_level: NET_3P_LEVEL - 1 });
assert.deepEqual(nets.config(true), { leaf_net: 'v4' }, 'an older server');
nets.server(null);
assert.deepEqual(nets.config(true), { leaf_net: 'v4' }, 'no reply');
nets.server({ server_level: NET_3P_LEVEL });
assert.deepEqual(nets.config(true), { leaf_net: 'v4', leaf_net_3p: 'v1' }, 'a new game');
assert.deepEqual(nets.config(true, {}), { leaf_net: 'v4' }, 'a server of that level refuses it with tournament payouts');
assert.deepEqual(nets.config(false), {});
nets.load({ realization: 'leafnet', leaf_net: 'v4' });
assert.deepEqual(nets.config(true), { leaf_net: 'v4' }, 'BUILD GAME after loading an old save keeps its check-down');
nets.load(null);
assert.deepEqual(nets.config(true), { leaf_net: 'v4', leaf_net_3p: 'v1' }, 'a scenario goes back to the defaults');
// a loaded game that names the net was built by a server that knows it, even before the version reply
const adopted = createLeafNet();
adopted.load({ realization: 'leafnet', leaf_net: 'v4', leaf_net_3p: 'v1' });
assert.deepEqual(adopted.config(true), { leaf_net: 'v4', leaf_net_3p: 'v1' });

// the payout net: only with tournament payouts, and only to a server that knows it
assert.ok(level >= NET_ICM_LEVEL, `the server's level ${level} is below ${NET_ICM_LEVEL}`);
assert.equal(DEFAULT_NET_ICM, 'v1');
assert.deepEqual(netIcmConfig(true, 'v1', {}), { leaf_net_icm: 'v1' });
assert.deepEqual(netIcmConfig(true, 'v1', undefined), {}, 'not in a game for chips');
assert.deepEqual(netIcmConfig(false, 'v1', {}), {}, 'not without learned values');
assert.deepEqual(netIcmConfig(true, 'v1', { stack_off: 0.4 }), { leaf_net_icm: 'v1' });
assert.deepEqual(netIcmConfig(true, 'v1', { stack_off: 0.8 }), {}, 'another stack-off rate than it learned');
assert.equal(netIcmOf(null), 'v1', 'no game: the default');
assert.equal(netIcmOf({ realization: 'leafnet', icm: {} }), null, 'an old tournament save keeps its prices');
assert.equal(netIcmOf({ realization: 'leafnet', icm: {}, leaf_net_icm: 'v1' }), 'v1');
assert.equal(netIcmOf({ realization: 'leafnet' }), 'v1', 'payouts switched on after loading a game for chips');
nets.server({ server_level: NET_ICM_LEVEL });
assert.deepEqual(nets.config(true, {}), { leaf_net: 'v4', leaf_net_icm: 'v1' }, 'a new tournament game');
assert.ok(level >= NET_3P_PRIZES_LEVEL, `the server's level ${level} is below ${NET_3P_PRIZES_LEVEL}`);
nets.server({ server_level: NET_3P_PRIZES_LEVEL });
assert.deepEqual(nets.config(true, {}), { leaf_net: 'v4', leaf_net_3p: 'v1', leaf_net_icm: 'v1' }, 'with all three nets');
assert.deepEqual(nets.config(true), { leaf_net: 'v4', leaf_net_3p: 'v1' }, 'a new game for chips');
nets.load({ realization: 'leafnet', leaf_net: 'v4', icm: {} });
assert.deepEqual(nets.config(true, {}), { leaf_net: 'v4' }, 'an old tournament save stays as it is');
adopted.load({ realization: 'leafnet', leaf_net: 'v4', icm: {}, leaf_net_icm: 'v1' });
assert.deepEqual(adopted.config(true, {}), { leaf_net: 'v4', leaf_net_icm: 'v1' }, 'a tournament save without the three-player net keeps its prices');
adopted.load({ realization: 'leafnet', leaf_net: 'v4', icm: {}, leaf_net_icm: 'v1', leaf_net_3p: 'v1' });
assert.deepEqual(adopted.config(true, {}), { leaf_net: 'v4', leaf_net_3p: 'v1', leaf_net_icm: 'v1' });
assert.match(valueTip('leafnet', true, false, true), /prizes and bounties/);
assert.doesNotMatch(valueTip('leafnet', true), /prizes and bounties/);
assert.match(valueTip('leafnet', true, true, true), /a second net trained on solved three-player.*A third net, trained on two-player flops solved for prizes/, 'each net has its own number');
assert.match(valueTip('leafnet', true, true), /The nets learned from flops played for chips\. GTOpen turns their answers/, 'a typed stack-off rate: no payout net');

// the tag under MODEL says why a game has the values it has
assert.match(valueTip('leafnet', false), /leaf net: a neural net/);
assert.match(valueTip('leafnet', true), /prize money/);
assert.doesNotMatch(valueTip('leafnet', false), /prize money/);
// a game saved with the simpler estimate keeps its solve (tournament games had it until 1.44.0); a new build moves on
for (const icm of [false, true]) assert.match(valueTip('balanced', icm), /RE-SOLVE continues it as it is\. BUILD GAME starts a game with learned flop values/);
assert.match(valueTip('leafnet', false, true), /three-player flops covers flops with three\. Flops with four or more players/);
assert.doesNotMatch(valueTip('leafnet', false, false), /three/);
for (const tip of [valueTip('leafnet', false), valueTip('leafnet', true), valueTip('balanced', false), valueTip('leafnet', false, true)]) {
  assert.doesNotMatch(tip, /tick/i, 'there is no box to tick');
}
console.log('preflop leaf net defaults: ok');
