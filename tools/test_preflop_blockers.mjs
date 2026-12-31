import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { FOLDED_CARDS_LEVEL, ICM_BLOCKERS_LEVEL, blockersConfig, blockersTag } from '../web/js/preflop_blockers.js';

// every new game is built with blockers, whatever the server
assert.deepEqual(blockersConfig(false), { card_removal: true });
assert.deepEqual(blockersConfig(false, ICM_BLOCKERS_LEVEL), { card_removal: true });

// with tournament payouts too, but only on a server that takes the pair: an older one refuses the game
assert.deepEqual(blockersConfig(true, ICM_BLOCKERS_LEVEL), { card_removal: true }, 'tournament payouts');
assert.deepEqual(blockersConfig(true, ICM_BLOCKERS_LEVEL - 1), {}, 'an older server');
assert.deepEqual(blockersConfig(true), {}, 'server not heard from yet');
const level = +/SERVER_LEVEL: u32 = (\d+);/.exec(readFileSync(new URL('../crates/server/src/version.rs', import.meta.url), 'utf8'))[1];
assert.ok(level >= FOLDED_CARDS_LEVEL, `the server's level ${level} is below ${FOLDED_CARDS_LEVEL}`);

// the cards of players who folded too, where there is one to fold and the server knows them
const both = { card_removal: true, folded_cards: true };
assert.deepEqual(blockersConfig(false, FOLDED_CARDS_LEVEL, 6), both);
assert.deepEqual(blockersConfig(true, FOLDED_CARDS_LEVEL, 3), both, 'tournament payouts');
assert.deepEqual(blockersConfig(false, FOLDED_CARDS_LEVEL, 2), { card_removal: true }, 'two players');
assert.deepEqual(blockersConfig(false, FOLDED_CARDS_LEVEL - 1, 6), { card_removal: true }, 'an older server');

// a loaded game shows what it was solved with
const six = { positions: Array(6), card_removal: true };
const [words, tip] = blockersTag({ ...six, folded_cards: true });
assert.equal(words, 'blockers + folded cards');
assert.match(tip, /players who folded/);
assert.match(tip, /estimate.*postflop solver do not count folded cards/, 'says what it leaves out');
assert.equal(blockersTag(six)[0], 'blockers');
assert.match(blockersTag(six)[1], /does not count the cards of players who folded/, 'an older save, or a game built without');
assert.doesNotMatch(blockersTag({ positions: Array(2), card_removal: true })[1], /folded/, 'two players: nobody else to fold');
assert.equal(blockersTag({ realization: 'leafnet' })[0], 'no blockers', 'a save from before blockers has none');
assert.match(blockersTag({ icm: {} })[1], /tournament payouts/);
assert.equal(blockersTag(null)[0], 'no blockers');
console.log('preflop blockers: ok');
