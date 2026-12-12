// node tools/test_preflop_straddle.mjs
import assert from 'node:assert/strict';
import {
  choiceOf, fitStraddle, preflopOrder, readStraddle, straddleChoices, straddleConfig,
  straddleFromConfig, straddleScenario, straddleSeats, straddleSetup, straddleSummary,
} from '../web/js/preflop_straddle.js';
import { blindPosts, unraisedWinner } from '../web/js/preflop_blinds.js';
import { positionsFor, straddleLabel } from '../web/js/seat_names.js';

const eight = positionsFor(8); // UTG UTG1 LJ HJ CO BTN SB BB
const blinds = { smallBlind: 0.4, bigBlind: 1 };
const game = (positions, scenario) =>
  ({ positions, posts: blindPosts(positions, { ...blinds, ...scenario }), ...straddleConfig(positions, scenario) });
const names = (positions, order) => order.map(i => positions[i]).join(' ');

// --- no straddle: nothing changes
assert.deepEqual(straddleConfig(eight, {}), {});
assert.deepEqual(blindPosts(eight, blinds), [0, 0, 0, 0, 0, 0, 0.4, 1]);
assert.equal(names(eight, preflopOrder(game(eight, {}))), 'UTG UTG1 LJ HJ CO BTN SB BB');
assert.equal(straddleSummary(eight, {}), '');
assert.deepEqual(straddleSeats({}), []);

// --- one straddle on the first seat: exactly what the page sent before
const classic = { straddle: 2 };
assert.deepEqual(straddleConfig(eight, classic), { utg_straddle: true });
assert.deepEqual(blindPosts(eight, { ...blinds, ...classic }), [2, 0, 0, 0, 0, 0, 0.4, 1]);
assert.equal(names(eight, preflopOrder(game(eight, classic))), 'UTG1 LJ HJ CO BTN SB BB UTG');
assert.equal(straddleSummary(eight, classic), 'UTG posts 2 bb · UTG1 acts first · minimum open 4 bb');
assert.deepEqual(readStraddle(classic), { type: 'utg', seat: '', first: '', amounts: [2] });
assert.deepEqual(straddleScenario(readStraddle(classic)),
  { straddle: 2, straddleType: '', straddleSeat: '', straddleFirst: '', straddleAmounts: '' });
// an old scenario has only the amount, and a scenario saved now reads the same
assert.deepEqual(readStraddle(straddleScenario(readStraddle(classic))), readStraddle(classic));
// three-handed the first seat is the button: still the same setting
assert.deepEqual(straddleConfig(positionsFor(3), { straddle: 3 }), { utg_straddle: true });
assert.deepEqual(straddleConfig(positionsFor(3), { straddle: 3, straddleType: 'btn', straddleFirst: 'utg' }), { utg_straddle: true });

// --- double and triple from the first seat
const double = { straddle: 2, straddleType: 'utg2' };
assert.deepEqual(straddleConfig(eight, double), { straddle: { seats: [0, 1] } });
assert.deepEqual(blindPosts(eight, { ...blinds, ...double }), [2, 4, 0, 0, 0, 0, 0.4, 1]);
assert.equal(names(eight, preflopOrder(game(eight, double))), 'LJ HJ CO BTN SB BB UTG UTG1');
assert.equal(straddleSummary(eight, double), 'UTG posts 2 bb, UTG1 posts 4 bb · LJ acts first · minimum open 8 bb');
const triple = { straddle: 3, straddleType: 'utg3' };
assert.deepEqual(blindPosts(eight, { ...blinds, ...triple }), [3, 6, 12, 0, 0, 0, 0.4, 1]);
assert.deepEqual(straddleConfig(eight, triple), { straddle: { seats: [0, 1, 2] } });
assert.equal(unraisedWinner(game(eight, triple), eight), 2);
// typed amounts that are not plain doubles
const uneven = { straddle: 2, straddleType: 'utg2', straddleAmounts: '2, 5' };
assert.deepEqual(blindPosts(eight, { ...blinds, ...uneven }), [2, 5, 0, 0, 0, 0, 0.4, 1]);
assert.equal(straddleScenario(readStraddle(uneven)).straddleAmounts, '2,5');
assert.match(straddleSummary(eight, uneven), /minimum open 10 bb$/);
// amounts that do not belong to this straddle are ignored
assert.deepEqual(readStraddle({ straddle: 3, straddleType: 'utg2', straddleAmounts: '2,5' }).amounts, [3, 6]);
assert.deepEqual(readStraddle({ straddle: 2, straddleType: 'utg2', straddleAmounts: '2,5,11' }).amounts, [2, 4]);
// a re-straddle under double the one before is refused, like a straddle under 2 bb
assert.throws(() => blindPosts(eight, { ...blinds, straddle: 2, straddleType: 'utg2', straddleAmounts: '2,3' }), /UTG1.*at least 4/);
assert.throws(() => blindPosts(eight, { ...blinds, straddle: 1.5, straddleType: 'btn' }), /BTN.*at least 2/);

// --- the button, either order of action
const button = { straddle: 2, straddleType: 'btn' };
assert.deepEqual(straddleConfig(eight, button), { straddle: { seats: [5] } });
assert.deepEqual(blindPosts(eight, { ...blinds, ...button }), [0, 0, 0, 0, 0, 2, 0.4, 1]);
assert.equal(names(eight, preflopOrder(game(eight, button))), 'SB BB UTG UTG1 LJ HJ CO BTN');
assert.equal(straddleSummary(eight, button), 'BTN posts 2 bb · SB acts first · BTN acts last · minimum open 4 bb');
assert.equal(unraisedWinner(game(eight, button), eight), 5);
const buttonUtg = { ...button, straddleFirst: 'utg' };
assert.deepEqual(straddleConfig(eight, buttonUtg), { straddle: { seats: [5], utg_first: true } });
assert.equal(names(eight, preflopOrder(game(eight, buttonUtg))), 'UTG UTG1 LJ HJ CO SB BB BTN');
assert.equal(straddleSummary(eight, buttonUtg), 'BTN posts 2 bb · UTG acts first · BTN acts last · minimum open 4 bb');
assert.equal(unraisedWinner(game(eight, buttonUtg), eight), 5);
assert.equal(choiceOf(readStraddle(button)), 'btn');
assert.equal(choiceOf(readStraddle(buttonUtg)), 'btn-utg');

// --- another seat
const cutoff = { straddle: 3, straddleType: 'seat', straddleSeat: 'CO' };
assert.deepEqual(straddleConfig(eight, cutoff), { straddle: { seats: [4] } });
assert.equal(names(eight, preflopOrder(game(eight, cutoff))), 'BTN SB BB UTG UTG1 LJ HJ CO');
assert.equal(straddleSummary(eight, cutoff), 'CO posts 3 bb · BTN acts first · CO acts last · minimum open 6 bb');
assert.equal(names(eight, preflopOrder(game(eight, { ...cutoff, straddleFirst: 'utg' }))), 'UTG UTG1 LJ HJ BTN SB BB CO');
// "another seat" on the first seat or the button is that entry of the list
assert.equal(fitStraddle(eight, { type: 'seat', seat: 'UTG', first: 'utg', amounts: [2] }).type, 'utg');
assert.equal(fitStraddle(eight, { type: 'seat', seat: 'UTG', first: 'utg', amounts: [2] }).first, '');
assert.deepEqual(fitStraddle(eight, { type: 'seat', seat: 'BTN', first: 'utg', amounts: [2] }),
  { type: 'btn', seat: '', first: 'utg', amounts: [2] });
// a seat this table does not have falls back to the first seat
assert.equal(fitStraddle(positionsFor(6), { type: 'seat', seat: 'LJ', first: '', amounts: [2] }).type, 'utg');

// --- what each table offers
const values = n => straddleChoices(positionsFor(n)).map(c => c.value);
assert.deepEqual(values(2), ['none']);
assert.deepEqual(values(3), ['none', 'utg']);
assert.deepEqual(values(4), ['none', 'utg', 'utg2', 'btn', 'btn-utg']);
assert.deepEqual(values(5), ['none', 'utg', 'utg2', 'utg3', 'btn', 'btn-utg', 'seat']);
assert.deepEqual(values(9), values(5));
assert.deepEqual(straddleChoices(eight).map(c => c.label), ['none', 'UTG', 'UTG + UTG1 (double)',
  'UTG + UTG1 + LJ (triple)', 'Button · SB acts first', 'Button · UTG acts first', 'another seat…']);
assert.equal(straddleChoices(positionsFor(3))[1].label, 'BTN');
// fewer seats: three straddles become two, then one; heads-up none
assert.equal(fitStraddle(positionsFor(4), readStraddle(triple)).type, 'utg2');
assert.deepEqual(fitStraddle(positionsFor(4), readStraddle(triple)).amounts, [3, 6]);
assert.equal(fitStraddle(positionsFor(3), readStraddle(triple)).type, 'utg');
assert.equal(fitStraddle(positionsFor(2), readStraddle(triple)).type, 'none');
assert.equal(straddleSetup(positionsFor(2), triple), null);
assert.throws(() => blindPosts(positionsFor(2), { ...blinds, straddle: 2 }));

// --- a loaded game shows what it was built with
for (const scenario of [classic, double, triple, uneven, button, buttonUtg, cutoff, { ...cutoff, straddleFirst: 'utg' }]) {
  const built = game(eight, scenario);
  const back = straddleFromConfig(built);
  assert.deepEqual(back, straddleScenario(fitStraddle(eight, readStraddle(scenario))), JSON.stringify(scenario));
  assert.deepEqual(game(eight, back), built);
}
assert.deepEqual(straddleFromConfig({ positions: eight, posts: blindPosts(eight, blinds) }),
  { straddle: 0, straddleType: '', straddleSeat: '', straddleFirst: '', straddleAmounts: '' });

// --- every straddler is marked where a seat's name is shown
const marked = straddleSeats(game(eight, double)).map(i => eight[i]);
assert.deepEqual(marked, ['UTG', 'UTG1']);
assert.equal(straddleLabel('UTG1', marked), 'UTG1 (str)');
assert.equal(straddleLabel('UTG', marked), 'UTG (str)');
assert.equal(straddleLabel('LJ', marked), 'LJ');
assert.equal(straddleLabel('UTG1', ['UTG']), 'UTG1', 'UTG1 is not UTG');
assert.equal(straddleLabel('BTN', []), 'BTN');
assert.equal(straddleLabel(null, marked), null);

console.log('straddle types: ok');
