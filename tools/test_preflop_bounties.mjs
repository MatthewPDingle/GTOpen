import assert from 'node:assert/strict';
import {
  usualBounty, bountiesConfig, bountiesFromConfig, knockoutText,
} from '../web/js/preflop_bounties.js';
import { ICM_STAGES, icmConfig, icmFromConfig, icmScenario, standardPayouts } from '../web/js/preflop_icm.js';
import { spotBounties, spotBountyFields } from '../web/js/postflop_icm.js';

const near = (a, b, eps = 1e-6) => assert.ok(Math.abs(a - b) <= eps, `${a} vs ${b}`);
const seats = ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'];

// ----- the usual average bounty -----
assert.equal(usualBounty('ko', 100), 1, 'a knockout bounty never grows');
near(usualBounty('pko', 1000), 1);
near(usualBounty('pko', 100), Math.sqrt(10));
near(usualBounty('mystery', 100), 1000 / 150, 1e-9); // one prize per player who made the money
near(usualBounty('mystery', 500), 2);
// A published example: 140 of 200 players left, $16,836 of $20,000 still in play
near(usualBounty('pko', 140, 200) * 140 * 100, 16836, 110);

// ----- every stage, through to the engine's numbers -----
const all = standardPayouts();
const form = (kind, left, over = {}) => ({
  on: true, payouts: all.slice(0, left).join(', '), fieldCount: String(left - 8), fieldStack: '', stackOff: '',
  bounty: kind, startBounty: '0.1', avgBounty: String(usualBounty(kind, left)), ...over,
});
assert.deepEqual(ICM_STAGES.at(-1), { id: 'start', label: 'Start of the tournament (1,000 left)', left: 1000 });
for (const { left } of ICM_STAGES) {
  assert.ok(!('bounties' in icmConfig(form('', left), 20, seats)), 'no bounties unless asked');
  const total = b => b.seats.reduce((x, y) => x + y, 0) + (b.elsewhere || 0);
  // at the start half the buy-ins are bounties, as much as all the prizes
  const ko = icmConfig(form('ko', left), 20, seats).bounties;
  assert.equal(ko.paid, 1);
  near(total(ko), left / 10, 1e-4);
  const pko = icmConfig(form('pko', left), 20, seats).bounties;
  assert.equal(pko.paid, 0.5);
  near(total(pko), 100 * Math.sqrt(left / 1000), 1e-4);
  const mystery = icmConfig(form('mystery', left), 20, seats).bounties;
  assert.equal(mystery.paid, left > 150 ? 0 : 1, 'mystery bounties start in the money');
  near(total(mystery), left > 150 ? 100 : 100 * left / 150, 1e-4);
}
assert.ok(!('elsewhere' in icmConfig(form('pko', 8), 20, seats).bounties), 'nobody elsewhere at the final table');

// ----- a player's own bounty -----
const typed = icmConfig(form('pko', 100), 20, seats, { BTN: '7.5', BB: ' ', XX: '9' }).bounties;
near(typed.seats[5], 0.75);
near(typed.seats[7], 0.1 * Math.sqrt(10), 1e-6);
near(typed.elsewhere, 92 * 0.1 * Math.sqrt(10), 1e-5);
assert.equal(new Set(icmConfig(form('mystery', 100), 20, seats, { BTN: '7.5' }).bounties.seats).size, 1,
  'a mystery bounty is the average prize for everyone');
assert.throws(() => icmConfig(form('pko', 100), 20, seats, { BTN: '-1' }), /BTN’s bounty must be 0 or more/);
assert.throws(() => icmConfig(form('pko', 100, { avgBounty: '' }), 20, seats), /average bounty/);
assert.throws(() => icmConfig(form('pko', 100, { startBounty: '0' }), 20, seats), /starting bounty/);
assert.equal(bountiesConfig({ bounty: '' }, seats, {}, 0, 8), null);

// ----- a saved game fills the form again -----
for (const [kind, left] of [['ko', 100], ['pko', 100], ['pko', 8], ['mystery', 100], ['mystery', 500]]) {
  const rows = kind === 'mystery' ? {} : { BTN: '7.5', BB: '0' };
  const icm = icmConfig(form(kind, left), 20, seats, rows);
  const cfg = { positions: seats, icm };
  const back = bountiesFromConfig(cfg);
  assert.equal(back.bounty, kind, `${kind} at ${left}`);
  assert.equal(back.startBounty, '0.1');
  near(+back.avgBounty, usualBounty(kind, left), 6e-4);
  assert.deepEqual(back.rows, rows);
  assert.equal(icmFromConfig(cfg).bounty, kind);
}
assert.deepEqual(bountiesFromConfig({ positions: seats, icm: { payouts: [1] } }).rows, {});
assert.equal(icmFromConfig({}).bounty, '');

// A zero on the last line pays nobody, in the Lab or in SETUP.
const table = ['BTN', 'SB', 'BB'];
const custom = { on: true, bounty: 'mystery', startBounty: '10', avgBounty: '5' };
for (const [payouts, paid] of [[[100, 50], 0], [[100, 50, 0], 0], [[100, 50, 1], 1]]) {
  const icm = icmConfig({ ...custom, payouts: payouts.join(', ') }, 10, table);
  assert.equal(icm.bounties.paid, paid);
  assert.deepEqual(spotBounties(custom, table, { payouts }), icm.bounties);
}

// In a saved game "paid in full" can mean either a KO or a mystery.
// Restoring the latter would erase the three different heads at the table.
for (const [bounty, rows] of [['ko', { BTN: 2, SB: 3, BB: 4 }], ['ko', {}],
  ['pko', { BTN: 0.0000001234, SB: 1.23456789012, BB: 1.23456789013 }]]) {
  const icm = icmConfig({ ...custom, bounty, avgBounty: '1', payouts: '100, 50' }, 10, table, rows);
  const cfg = { positions: table, icm };
  const state = icmFromConfig(cfg);
  assert.equal(state.bounty, bounty);
  if (bounty === 'ko' && rows.BTN) {
    assert.deepEqual(bountiesFromConfig(cfg).rows, { BTN: '2', SB: '3', BB: '4' });
  }
  assert.deepEqual(icmConfig(state, 10, table, bountiesFromConfig(cfg).rows), icm);
  assert.deepEqual(spotBounties(spotBountyFields(icm, table), table, icm), icm.bounties);
}

// The engine accepts imported progressive games with a different cash share.
for (const paid of [0, 0.41275, 0.5, 1]) {
  const bounties = { start: 5, seats: [0, 10.00123, 10.00124], paid, elsewhere: 20.01234 };
  const icm = { payouts: [100, 50], field_groups: [{ stack: 2.123456, count: 2 }], bounties };
  const cfg = { positions: table, icm };
  const state = icmFromConfig(cfg);
  const scenario = icmScenario(state, 0, 0).icm;
  assert.deepEqual(icmConfig(scenario, 10, table, bountiesFromConfig(cfg).rows), icm);
  assert.deepEqual(spotBounties(spotBountyFields(icm, table), table, icm), bounties);
}

// ----- scenarios keep the kind and the amounts, and stay as they were without bounties -----
const state = { ...form('pko', 100), stage: 'pct10', edited: false };
assert.deepEqual(
  (({ bounty, startBounty }) => ({ bounty, startBounty }))(icmScenario(state, 5, 2).icm),
  { bounty: 'pko', startBounty: '0.1' },
);
assert.ok(!('bounty' in icmScenario({ ...state, bounty: '' }, 5, 2).icm));

// ----- what a knockout pays -----
assert.equal(knockoutText({}, seats), '');
assert.equal(knockoutText({ knockout_bb: [1.52, 1.52] }, ['SB', 'BB']), 'Knocking a player out pays 1.5 bb.');
assert.equal(knockoutText({ knockout_bb: [1.5, 12.4] }, ['SB', 'BB']), 'Knocking a player out pays: SB 1.5 bb · BB 12 bb.');
assert.match(knockoutText({ knockout_bb: [0, 0] }, ['SB', 'BB']), /before the money/);

console.log('test_preflop_bounties: ok');
