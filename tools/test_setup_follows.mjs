// SETUP after a page load: it shows the spot the server holds, whoever built it, and reads what a program may write
// differently (the last lines of web/js/app.js, and spotFingerprint).
// node tools/test_setup_follows.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fourDeadCards, enableFourEngine } from '../web/js/four_players.js';
import { spotPlayerCount, isMultiway } from '../web/js/api.js';
import { allinThresholdPercent } from '../web/js/threshold.js';
import { seatMenus } from '../web/js/seat_sizes.js';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const part = (from, to) => { const at = app.indexOf(from), end = app.indexOf(to, at) + to.length; assert.ok(at > 0 && end > at, from); return app.slice(at, end); };
const cards = part('const boardCards = ', ';\n'), start = part('// On refresh the loaded spot wins', '\n})();');

const rows = (bet, donk = '') => [0, 1, 2].map(() => ({ bet, raise: 'a', donk }));
const two = (more = {}) => ({
  board: 'Ks7h2d', range_oop: 'AA', range_ip: 'KK', starting_pot: 14, effective_stack: 55, rake_pct: 5, rake_cap: 3,
  allin_threshold: 67, add_allin: false, max_raises: 10, oop: rows('50'), ip: rows('50'), ...more,
});
const three = (more = {}) => ({
  board: 'Ks7h2d', ranges: ['AA', 'KK', 'QQ'], starting_pot: 14, stacks: [55, 55, 55], sizes: rows('50'), rake_pct: 5, rake_cap: 3,
  allin_threshold: 67, add_allin: false, max_raises: 4, ...more,
});

/** The page's last lines, with the server holding `open` and this browser having built `last` (one per player count). */
async function load({ open = null, last = {}, broken = false, named = true }) {
  const did = [], n = spotPlayerCount(open);
  const page = {
    $: () => ({ classList: { toggle() {} }, closest: () => ({ classList: { toggle() {} } }) }), serverLevel: 54, hasFourPlayers: () => true, hasFourGpu: () => false, enableFourEngine, serverKeepsPositions: named,
    api: { detectSpot: async () => (open ? n : 2), status: async () => (open ? { tree: {}, spot_request: open } : { state: 'idle' }) },
    lastPlayers: 2, setupPlayers: 2, setSetupPlayers: count => { page.setupPlayers = count; },
    lastSpot: last[2] || null, lastSpot3: last[3] || null, lastSpot4: last[4] || null, spotPlayerCount, isMultiway, fourDeadCards, allinThresholdPercent, seatMenus,
    rangesReady: new Promise(done => setTimeout(done, 5)).then(() => did.push('starting ranges')), positionsReady: null,
    applySpotToSetup: async (spot, how) => { if (broken) throw new Error('no answer'); did.push(['SETUP', spot, how?.ranges !== false]); },
    fillMultiwayForm: async (spot, how) => { did.push(['SETUP', spot, how?.ranges !== false]); }, fillFourRanges: async () => {},
    setPositionFields: names => did.push(['names', names]), refreshSession: () => did.push('compared'), startPolling: () => did.push('status'),
    reportError: (e, retry, what) => did.push(`${what}: ${e.message}`), cleanSeats: seats => seats, icmFingerprint: () => null, sideFingerprint: () => null,
  };
  await new Function('page', `with (page) { ${cards} ${part('function spotFingerprint(', '\n}\n')} return ${start.replace(/^(\/\/.*\n)+/, '')} }`)(page);
  return did;
}

// ----- two players: a spot this browser never built, or not as the last one -----
const open = two({ positions: ['BB', 'BTN'] });
for (const last of [{}, { 2: two({ starting_pot: 60 }) }]) {
  assert.deepEqual(await load({ open, last }), ['starting ranges', ['SETUP', open, true], 'compared', 'status'],
    'the spot that is open, over the ranges the page starts on');
}
// the spot this browser built last is in SETUP already; its names may be newer on the server
assert.deepEqual((await load({ open, last: { 2: two() } })).slice(0, 3), [['names', ['BB', 'BTN']], 'compared', 'status']);
assert.deepEqual((await load({ open, last: { 2: two() }, named: false })).slice(0, 2), ['compared', 'status'], 'a server that keeps no names');
// nothing is open: what this browser built last stays
assert.deepEqual((await load({ last: { 2: two() } })).slice(0, 2), ['compared', 'status']);
assert.deepEqual(await load({ open, broken: true }), ['starting ranges', 'SETUP not updated: no answer', 'compared', 'status']);
// ----- three and four players as before -----
for (const spot of [three(), three({ ranges: ['AA', 'KK', 'QQ', 'JJ'] })]) {
  assert.deepEqual(await load({ open: spot }), ['starting ranges', ['SETUP', spot, true], 'compared', 'status']);
}

// ----- the same spot in other words is not a changed one -----
const key = new Function('page', `with (page) { ${cards} ${part('function spotFingerprint(', '\n}\n')} return spotFingerprint; }`)({
  isMultiway, fourDeadCards, allinThresholdPercent, seatMenus, cleanSeats: seats => seats, icmFingerprint: () => null, sideFingerprint: () => null,
});
for (const board of ['Ks 7h 2d', 'Ks, 7H, 2d', 'ks7H2D']) {
  assert.equal(key(two({ board })), key(two()), board);
  assert.equal(key(three({ board })), key(three()), board);
}
assert.notEqual(key(two({ board: 'Ks7h2c' })), key(two()));
// a lead of IP and one on the flop: the tree has none, SETUP no field
assert.equal(key(two({ ip: rows('50', '33') })), key(two()));
assert.equal(key(two({ oop: rows('50', '33') })), key(two({ oop: [rows('50')[0], ...rows('50', '33').slice(1)] })));
assert.notEqual(key(two({ oop: rows('50', '33') })), key(two()), 'a lead on the turn is in SETUP');

console.log('SETUP follows the spot that is open: ok');
