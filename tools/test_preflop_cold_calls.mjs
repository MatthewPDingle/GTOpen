// Who may cold call in the Preflop Lab (web/js/preflop_cold_calls.js): what the engine is told, how a loaded game reads
// back, and the form's list with its seat buttons.
// node tools/test_preflop_cold_calls.mjs
import assert from 'node:assert/strict';
import { El } from './mini_dom.mjs';
import { coldCallConfig, coldCallsFromConfig, createColdCalls, usesColdCalls } from '../web/js/preflop_cold_calls.js';
import { straddleConfig } from '../web/js/preflop_straddle.js';
import { positionsFor } from '../web/js/seat_names.js';
import { unsupportedPreflopFeatures } from '../web/js/version.js';

const six = positionsFor(6); // UTG HJ CO BTN SB BB
const seats = (scenario, positions = six) =>
  (coldCallConfig(positions, scenario).no_cold_call_seats || []).map(i => positions[i]).join(' ');

// ----- everyone: the game has no such key, so it is the one it always was -----
assert.deepEqual(coldCallConfig(six, {}), {});
assert.deepEqual(coldCallConfig(six, { coldCalls: '', noColdCall: ['CO'] }), {});
assert.deepEqual(coldCallConfig(six, { coldCalls: 'something newer' }), {});
assert.ok(!usesColdCalls(coldCallConfig(six, {})));

// ----- the first to act can never call cold, so it is not listed -----
assert.equal(seats({ coldCalls: 'none' }), 'HJ CO BTN SB BB');
assert.equal(seats({ coldCalls: 'bb' }), 'HJ CO BTN SB');
assert.equal(seats({ coldCalls: 'pick', noColdCall: ['SB', 'HJ', 'CO', 'UTG', 'UTG1'] }), 'HJ CO SB');
assert.equal(seats({ coldCalls: 'none' }, positionsFor(2)), 'BB');
assert.equal(seats({ coldCalls: 'bb' }, positionsFor(2)), '');
// with a straddle it is the seat after it, and the straddler can meet a raise
assert.equal(seats({ coldCalls: 'none', straddle: 2 }), 'UTG CO BTN SB BB');
assert.equal(seats({ coldCalls: 'none', straddle: 2, straddleType: 'btn' }), 'UTG HJ CO BTN BB');

// ----- a loaded game shows the same choice -----
for (const scenario of [
  { coldCalls: '', noColdCall: [] }, { coldCalls: 'bb', noColdCall: [] }, { coldCalls: 'none', noColdCall: [] },
  { coldCalls: 'pick', noColdCall: ['HJ', 'CO', 'SB'] },
]) {
  for (const straddle of [{}, { straddle: 2 }]) {
    const own = { ...scenario, noColdCall: scenario.noColdCall.filter(p => !(straddle.straddle && p === 'HJ')) };
    const cfg = { positions: six, ...straddleConfig(six, straddle), ...coldCallConfig(six, { ...own, ...straddle }) };
    assert.deepEqual(coldCallsFromConfig(cfg), own);
  }
}

// ----- the form -----
const select = new El('select'), box = new El(), players = new El('select');
let scenario = {}, changes = 0;
players.value = '6';
const form = createColdCalls({ select, box, players },
  () => ({ positions: positionsFor(+players.value), scenario }), () => { changes++; });
const buttons = () => box.querySelectorAll('button');
const lit = () => buttons().filter(b => b.attrs['aria-pressed'] === 'true').map(b => b.textContent).join(' ');
const choose = async value => { select.value = value; await select.fire('change'); };
form.restore({});
assert.deepEqual(form.scenario(), { coldCalls: '', noColdCall: [] });
assert.ok(box.hidden);

// picking starts with the seats of the choice before
await choose('bb');
assert.ok(box.hidden);
await choose('pick');
assert.ok(!box.hidden);
assert.equal(buttons().map(b => b.textContent).join(' '), 'HJ CO BTN SB BB');
assert.equal(lit(), 'BB');
await buttons()[2].click();
assert.equal(lit(), 'BTN BB');
assert.deepEqual(form.scenario(), { coldCalls: 'pick', noColdCall: ['HJ', 'CO', 'SB'] });
assert.match(buttons()[0].dataset.tip, /^HJ raises or folds/);
assert.match(buttons()[2].dataset.tip, /^BTN may cold call/);
assert.equal(changes, 3);
await choose('');
assert.ok(box.hidden);
await choose('pick');
assert.equal(lit(), 'HJ CO BTN SB BB');

// another number of players, or a straddle, changes the seats and keeps the choice of the others
form.restore({ coldCalls: 'pick', noColdCall: ['HJ', 'CO', 'SB'] });
assert.equal(lit(), 'BTN BB');
players.value = '3';
await players.fire('change');
assert.equal(buttons().map(b => b.textContent).join(' '), 'SB BB');
assert.deepEqual(form.scenario().noColdCall, ['SB']);
players.value = '6';
await players.fire('change');
scenario = { straddle: 2 };
form.render();
assert.equal(buttons().map(b => b.textContent).join(' '), 'UTG CO BTN SB BB');
assert.equal(lit(), 'UTG BTN BB');
form.load({ positions: six, no_cold_call_seats: [1, 2, 3, 4, 5] });
assert.equal(select.value, 'none');

// ----- a GTOpen program from before the setting would build the whole game -----
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 78 }, { coldCalls: true }), ['the cold call setting']);
assert.deepEqual(unsupportedPreflopFeatures({ server_level: 79 }, { coldCalls: true }), []);
