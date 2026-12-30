// Who may limp in the Preflop Lab (web/js/preflop_limps.js): what the engine is told, how a loaded game reads back,
// and the form's line. The line itself is shared with the cold calls: tools/test_preflop_cold_calls.mjs has more of it.
// node tools/test_preflop_limps.mjs
import assert from 'node:assert/strict';
import { El } from './mini_dom.mjs';
import { blindPosts } from '../web/js/preflop_blinds.js';
import { createLimps, limpConfig, limpsFromConfig, usesLimpSeats } from '../web/js/preflop_limps.js';
import { positionsFor } from '../web/js/seat_names.js';
import { unsupportedPreflopFeatures } from '../web/js/version.js';

const six = positionsFor(6); // UTG HJ CO BTN SB BB
const blinds = { smallBlind: 0.5, bigBlind: 1 };
const config = (scenario, players = 6) => limpConfig(positionsFor(players), { ...blinds, limp: true, ...scenario });
const barred = (scenario, players) => (config(scenario, players).no_limp_seats || []).map(i => positionsFor(players || 6)[i]).join(' ');

// ----- everyone or nobody: the game has no such key, so it is the one it always was -----
assert.deepEqual(config({}), { limp: true });
assert.deepEqual(config({ limpSeats: '', noLimp: ['CO'] }), { limp: true });
assert.deepEqual(config({ limpSeats: 'something newer' }), { limp: true });
assert.deepEqual(config({ limp: false }), { limp: false });
assert.deepEqual(config({ limp: false, limpSeats: 'sb' }), { limp: false });
assert.ok(!usesLimpSeats(config({})) && !usesLimpSeats(config({ limp: false })));

// ----- the small blind only -----
assert.deepEqual(config({ limpSeats: 'sb' }), { limp: true, no_limp_seats: [0, 1, 2, 3] });
assert.ok(usesLimpSeats(config({ limpSeats: 'sb' })));
assert.deepEqual(config({ limpSeats: 'sb' }, 2), { limp: true }, 'heads-up nobody else can limp');
assert.equal(barred({ limpSeats: 'sb' }, 9), 'UTG UTG1 MP LJ HJ CO BTN');
// a straddle is what they would call: the big blind owes it, the straddler does not
assert.equal(barred({ limpSeats: 'sb', straddle: 2 }), 'HJ CO BTN BB');
assert.equal(barred({ limpSeats: 'sb', straddle: 2, straddleType: 'btn' }), 'UTG HJ CO BB');
// a small blind as big as the big blind has nothing to call: no limps
assert.deepEqual(config({ limpSeats: 'sb', smallBlind: 1 }), { limp: false });

// ----- seats one by one -----
assert.equal(barred({ limpSeats: 'pick', noLimp: ['HJ', 'UTG', 'BB', 'UTG1'] }), 'UTG HJ');
assert.deepEqual(config({ limpSeats: 'pick', noLimp: [] }), { limp: true });
assert.deepEqual(config({ limpSeats: 'pick', noLimp: ['UTG', 'HJ', 'CO', 'BTN', 'SB'] }), { limp: false });

// ----- a loaded game shows the same choice -----
for (const scenario of [
  { limp: true, limpSeats: '', noLimp: [] }, { limp: false, limpSeats: '', noLimp: [] }, { limp: true, limpSeats: 'sb', noLimp: [] },
  { limp: true, limpSeats: 'pick', noLimp: ['HJ', 'CO'] },
]) {
  for (const straddle of [{}, { straddle: 2 }]) {
    const whole = { ...blinds, ...scenario, ...straddle };
    assert.deepEqual(limpsFromConfig({ positions: six, posts: blindPosts(six, whole), ...limpConfig(six, whole) }), scenario);
  }
}

// ----- the form -----
const all = new El('input'), box = new El(), players = new El('select');
let scenario = { ...blinds }, changes = 0;
players.value = '6';
const form = createLimps({ all, box, players },
  () => ({ positions: positionsFor(+players.value), scenario }), () => { changes++; });
const buttons = () => box.querySelectorAll('button');
const seat = name => buttons().find(b => b.textContent === name);
const names = () => buttons().map(b => b.textContent).join(' ');
const lit = () => buttons().filter(b => b.attrs['aria-pressed'] === 'true').map(b => b.textContent).join(' ');
const dashes = () => box.querySelectorAll('span').map(e => e.dataset.tip.split(' ')[0]).join(' ');
const ticked = () => (all.disabled ? 'nobody to choose' : all.indeterminate ? 'some' : all.checked ? 'all' : 'none');

// a scenario from before the seats: yes or no
form.restore({ limp: false });
assert.deepEqual([ticked(), names(), lit(), dashes()], ['none', 'UTG HJ CO BTN SB', '', 'BB']);
assert.deepEqual(form.scenario(), { limp: false, limpSeats: '', noLimp: [] });
form.restore({ limp: true });
assert.deepEqual([ticked(), lit()], ['all', 'UTG HJ CO BTN SB']);
assert.deepEqual(form.scenario(), { limp: true, limpSeats: '', noLimp: [] });

// one click from nobody: only the small blind, at a table of any size
form.restore({ limp: false });
await seat('SB').click();
assert.deepEqual([ticked(), lit()], ['some', 'SB']);
assert.deepEqual(form.scenario(), { limp: true, limpSeats: 'sb', noLimp: [] });
players.value = '9';
await players.fire('change');
assert.deepEqual([names(), lit()], ['UTG UTG1 MP LJ HJ CO BTN SB', 'SB']);
players.value = '6';
await players.fire('change');
await seat('BTN').click();
assert.deepEqual([ticked(), lit()], ['some', 'BTN SB']);
assert.deepEqual(form.scenario(), { limp: true, limpSeats: 'pick', noLimp: ['UTG', 'HJ', 'CO'] });
assert.match(seat('UTG').dataset.tip, /^UTG raises or folds/);
assert.match(seat('BTN').dataset.tip, /^BTN may limp/);
// the last one off is a game without limps
await seat('BTN').click();
await seat('SB').click();
assert.equal(ticked(), 'none');
assert.deepEqual(form.scenario(), { limp: false, limpSeats: '', noLimp: [] });
assert.equal(changes, 4);

// the blinds and a straddle say who can limp; half a number typed in changes nothing
await seat('SB').click();
scenario = { smallBlind: NaN, bigBlind: 1 };
form.render();
assert.equal(names(), 'UTG HJ CO BTN SB');
scenario = { smallBlind: 1, bigBlind: 1 };
form.render();
assert.deepEqual([names(), dashes(), ticked()], ['UTG HJ CO BTN', 'SB BB', 'none']);
scenario = { ...blinds, straddle: 2 };
form.render();
assert.deepEqual([names(), dashes(), lit()], ['HJ CO BTN SB BB', 'UTG', 'SB']);
scenario = { smallBlind: 1, bigBlind: 1 };
players.value = '2';
await players.fire('change');
assert.deepEqual([ticked(), names(), dashes()], ['nobody to choose', '', 'SB BB']);
players.value = '6';
scenario = { ...blinds };
form.load({ positions: six, posts: [0, 0, 0, 0, 0.5, 1], limp: true, no_limp_seats: [0, 1, 2, 3] });
assert.deepEqual([ticked(), lit()], ['some', 'SB']);

// ----- a GTOpen program from before the setting would build limps for everyone -----
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 81 }, { limpSeats: true }), ['limps for some seats only']);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 82 }, { limpSeats: true }), []);
