import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { ICM_BLOCKERS_LEVEL, blockersConfig, blockersOf } from '../web/js/preflop_blockers.js';

// every new game is built with blockers, whatever the server
assert.deepEqual(blockersConfig(false), { card_removal: true });
assert.deepEqual(blockersConfig(false, ICM_BLOCKERS_LEVEL), { card_removal: true });

// with tournament payouts too, but only on a server that takes the pair: an older one refuses the game
assert.deepEqual(blockersConfig(true, ICM_BLOCKERS_LEVEL), { card_removal: true }, 'tournament payouts');
assert.deepEqual(blockersConfig(true, ICM_BLOCKERS_LEVEL - 1), {}, 'an older server');
assert.deepEqual(blockersConfig(true), {}, 'server not heard from yet');
const level = +/SERVER_LEVEL: u32 = (\d+);/.exec(readFileSync(new URL('../crates/server/src/version.rs', import.meta.url), 'utf8'))[1];
assert.ok(level >= ICM_BLOCKERS_LEVEL, `the server's level ${level} is below ${ICM_BLOCKERS_LEVEL}`);

// a loaded game shows what it was solved with
assert.equal(blockersOf({ card_removal: true }), true);
assert.equal(blockersOf({ realization: 'leafnet' }), false, 'a save from before blockers has none');
assert.equal(blockersOf(null), false);
console.log('preflop blockers: ok');
