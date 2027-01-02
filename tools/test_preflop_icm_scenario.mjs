import assert from 'node:assert/strict';
import { STACK_OFF, STACK_OFF_3P, icmConfig, icmFromConfig, icmScenario, typedStacks } from '../web/js/preflop_icm.js';

const state = {
  on: true, payouts: '60, 25, 15', fieldCount: '144', fieldStack: '25',
  stage: 'mid', stackOff: '0.4', edited: true, rakePct: '5', rakeCap: '2',
};
const saved = icmScenario(state, state.rakePct, state.rakeCap);
assert.equal(saved.icm.stage, 'mid', 'the selected preset round-trips');
assert.equal(saved.icm.edited, true, 'a customized preset stays marked edited');
assert.equal(saved.icm.payouts, '60, 25, 15', 'custom payouts round-trip');
assert.deepEqual([saved.rakePct, saved.rakeCap], [5, 2], 'entered rake rides along separately');

// An untouched preset is not marked edited, so the player-count listener may
// refresh it from the stage defaults.
const preset = icmScenario({ ...state, edited: false }, '0', '0');
assert.equal(preset.icm.edited, false);
assert.deepEqual([preset.rakePct, preset.rakeCap], [0, 0]);

// Legacy scenarios have no `edited` key: they must load as "not edited" so a
// player-count change still refreshes an untouched preset.
const legacy = icmFromConfig({ icm: { payouts: [50, 30, 20], field_groups: [{ count: 144, stack: 25 }] } });
assert.equal(legacy.edited, false);
assert.equal(legacy.stage, '', 'config shapes carry no stage');
assert.equal(legacy.fieldCount, '144');
assert.equal(icmFromConfig({}).edited, false, 'the no-ICM shape is uniform');

// The players at other tables: so many at one stack, or a stack for each.
const elsewhere = (fieldCount, fieldStack) => {
  const { field, field_groups } = icmConfig({ ...state, fieldCount, fieldStack }, 30);
  return { field, field_groups };
};
assert.deepEqual(elsewhere('144', '25'), { field: undefined, field_groups: [{ stack: 25, count: 144 }] });
assert.deepEqual(elsewhere('144', '25,'), { field: undefined, field_groups: [{ stack: 25, count: 144 }] }, 'a comma alone makes no list');
assert.throws(() => elsewhere('6', 'abc'), /positive average stack/);
assert.deepEqual(elsewhere('6', ''), { field: undefined, field_groups: [{ stack: 30, count: 6 }] }, 'none typed: the stack of this table');
assert.deepEqual(elsewhere('', ''), { field: undefined, field_groups: undefined });
assert.deepEqual(elsewhere('5', '35, 22 3x18'), { field: [35, 22], field_groups: [{ count: 3, stack: 18 }] });
assert.throws(() => elsewhere('6', '35, 22, 3x18'), /says 6, but there are 5 stacks/);
assert.throws(() => elsewhere('2', '35, abc'), /positive numbers/);
// Twelve and a half with a decimal comma is one stack, and the count next to it stays as it is.
assert.equal(typedStacks('12,5'), null);
assert.deepEqual(elsewhere('144', '12,5'), { field: undefined, field_groups: [{ stack: 12.5, count: 144 }] });
assert.deepEqual(elsewhere('5', '12,5, 30 3x18,5'), { field: [12.5, 30], field_groups: [{ count: 3, stack: 18.5 }] });
for (const [typed, field] of [['12, 5', [12, 5]], ['35,22', [35, 22]], ['9,8,7', [9, 8, 7]], ['12.5,8', [12.5, 8]], ['12.5 8', [12.5, 8]]]) {
  assert.deepEqual(elsewhere(String(field.length), typed), { field, field_groups: undefined }, typed);
}
assert.deepEqual(elsewhere('4', '35,3x18'), { field: [35], field_groups: [{ count: 3, stack: 18 }] });
// A saved game's stacks come back as they were, not as their average.
const back = icm => icmFromConfig({ icm: { payouts: [50, 30, 20], ...icm } });
const mixed = { field: [35, 22.125], field_groups: [{ count: 3, stack: 18 }] };
assert.deepEqual([back(mixed).fieldCount, back(mixed).fieldStack], ['5', '35, 22.125, 3x18']);
assert.deepEqual(elsewhere(back(mixed).fieldCount, back(mixed).fieldStack), mixed);
assert.equal(back({ field: [25, 25] }).fieldStack, '25', 'all with one stack read as so many at one stack');
assert.deepEqual([back({}).fieldCount, back({}).fieldStack], ['', '']);

// Flops three or more players see have their own stack-off rate, on a server
// that knows it. It moves with a rate typed for two players.
const rates = (more, three = true) => {
  const icm = icmConfig({ ...state, stackOff: '', ...more }, 25, [], {}, three);
  return [icm.stack_off, icm.stack_off_3p];
};
assert.ok(STACK_OFF_3P < STACK_OFF);
assert.deepEqual(rates({}), [undefined, STACK_OFF_3P], 'a new game takes the usual rates');
assert.deepEqual(rates({}, false), [undefined, undefined], 'an older server refuses the field');
assert.deepEqual(rates({ stackOff: '0.4' }), [0.4, STACK_OFF_3P]);
assert.deepEqual(rates({ stackOff: '0.8' }), [0.8, +(2 * STACK_OFF_3P).toFixed(4)]);
assert.deepEqual(rates({ stackOff: '0' }), [0, 0], 'only the pot is at risk');
// A loaded game keeps what it was built with: its own rate, or none.
const loaded = (icm, realization = 'leafnet') =>
  icmConfig(icmFromConfig({ realization, icm: { payouts: [50, 30, 20], stack_off: 0.4, ...icm } }), 25, [], {}, true);
assert.equal(loaded({ stack_off_3p: 0.3 }).stack_off_3p, 0.3);
assert.equal(icmConfig(icmFromConfig({ icm: { payouts: [50, 30, 20], stack_off_3p: 0.3 } }), 25).stack_off_3p, 0.3, 'whatever a new game would get');
assert.ok(!('stack_off_3p' in loaded({})), 'a game from before it is built again as it was');
assert.equal(loaded({}, 'balanced').stack_off_3p, STACK_OFF_3P, 'one from before the nets is built as a new game, with both');
assert.equal(icmConfig({ ...icmFromConfig({}), on: true, payouts: '50, 30' }, 25, [], {}, true).stack_off_3p, STACK_OFF_3P,
  'tournament payouts turned on in a loaded cash game are new');

console.log('test_preflop_icm_scenario: ok');
