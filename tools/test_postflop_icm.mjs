import assert from 'node:assert/strict';
import { El } from './mini_dom.mjs';
import { createPostflopIcm, icmFingerprint, parseStacks, payoutsText, spotBounties, spotBountyFields } from '../web/js/postflop_icm.js';
import { extraLabel, moneyText } from '../web/js/postflop_ev.js';

// What the page sends for a tournament spot, and what the server echoes back
// for the same spot: empty lists dropped, fields in its own order.
const sent = { payouts: [50, 30, 20], ...parseStacks('35, 22') };
const echoed = { payouts: [50.0, 30.0, 20.0], others: [35.0, 22.0] };
assert.equal(icmFingerprint(sent), icmFingerprint(echoed), 'the same payouts must not read as a changed SETUP');

const bare = { payouts: [60, 40], ...parseStacks('') };
assert.deepEqual(bare.others, []);
assert.equal(icmFingerprint(bare), icmFingerprint({ payouts: [60, 40] }), 'empty lists equal missing lists');

const grouped = { payouts: [50, 30, 20], ...parseStacks('35, 144x25'), behind: [26, 40] };
const groupedEcho = { field_groups: [{ stack: 25, count: 144 }], others: [35], behind: [26.0, 40.0], payouts: [50, 30, 20] };
assert.equal(icmFingerprint(grouped), icmFingerprint(groupedEcho), 'field order does not matter');

// Real changes still read as changes.
assert.notEqual(icmFingerprint(sent), icmFingerprint({ ...sent, payouts: [50, 30, 21] }));
assert.notEqual(icmFingerprint(sent), icmFingerprint({ ...sent, others: [35, 23] }));
assert.notEqual(icmFingerprint(sent), icmFingerprint({ ...sent, behind: [26, 40] }));
assert.notEqual(icmFingerprint(grouped), icmFingerprint({ ...grouped, field_groups: [{ count: 143, stack: 25 }] }));
assert.equal(icmFingerprint(null), null);
assert.equal(icmFingerprint(undefined), null);
assert.notEqual(icmFingerprint(bare), null, 'payouts on is not the same as payouts off');

// Identical pots and chips behind can come from different forced bets.
// Preserve the actual order for a rebuild, including after a saved spot loads.
{
  const field = new El('div');
  document.body.append(field);
  let key = '7/8.5/8/18';
  const panel = createPostflopIcm(field, { seats: 3, stackKey: () => key });
  const fromLab = { payouts: [100, 60, 20], before_hand: [10.5, 11, 20] };
  panel.set(fromLab);
  const request = panel.request();
  assert.equal(icmFingerprint(request), icmFingerprint(fromLab));
  assert.deepEqual(request.before_hand, fromLab.before_hand);
  assert.notEqual(icmFingerprint(request), icmFingerprint({ ...request, before_hand: [10.5, 10.9999, 20] }));
  panel.set(JSON.parse(JSON.stringify(request)));
  assert.deepEqual(panel.request().before_hand, fromLab.before_hand);
  panel.setSeats(2);
  assert.equal(panel.request().before_hand, undefined);
  panel.setSeats(3);
  key = '7/8.5/9/18';
  assert.equal(panel.request().before_hand, undefined);
  key = '7/8.5/8/18';
  assert.deepEqual(panel.request().before_hand, fromLab.before_hand);
  panel.set({ payouts: fromLab.payouts });
  assert.equal(panel.request().before_hand, undefined);
}

// ----- bounties -----
{
  const field = new El('div');
  document.body.append(field);
  const panel = createPostflopIcm(field, { seats: 3 });
  const payouts = document.querySelectorAll('.postflop-icm').at(-1).querySelector('textarea');
  const b = { start: 5, paid: 0.41275, seats: [0, 7.50001, 7.50002], elsewhere: 10 };
  const game = { payouts: [100, 50], others: [0.000125], field_groups: [{ stack: 1e-7, count: 2 }], bounties: b };
  panel.set(game);
  assert.deepEqual(panel.request(), game, 'the stack of a folded player must not round to zero');
  assert.notEqual(icmFingerprint(game), icmFingerprint({ ...game, others: [0.00025] }));
  payouts.value = '120, 60';
  await payouts.fire('input');
  assert.deepEqual(panel.request().bounties, b, 'editing payouts retains the imported cash share and heads');
  panel.set({ payouts: [100, 50], bounties: { start: 5, paid: 0, seats: [10, 10, 10] } });
  payouts.value = '100, 50, 0';
  await payouts.fire('input');
  assert.equal(panel.request().bounties.paid, 0);
  payouts.value = '100, 50, 1';
  await payouts.fire('input');
  assert.equal(panel.request().bounties.paid, 1);
}

// 100 players left of 1,000 in a progressive tournament, 2 in the hand
const rest = { payouts: [50, 30, 20], ...parseStacks('35, 22, 96x25') };
const form = { bounty: 'pko', startBounty: '0.1', avgBounty: '3', rows: { OOP: '7.5', IP: '' } };
const bounties = spotBounties(form, ['OOP', 'IP'], rest);
assert.deepEqual(bounties, { start: 0.1, seats: [0.75, 0.3], elsewhere: 29.4, paid: 0.5 });
assert.equal(spotBounties({ ...form, bounty: '' }, ['OOP', 'IP'], rest), null);
assert.equal(spotBounties({ ...form, bounty: 'mystery' }, ['OOP', 'IP'], rest).paid, 0, '100 left and 3 paid: not yet');
const back = spotBountyFields({ ...rest, bounties }, ['OOP', 'IP']);
assert.deepEqual(back, { bounty: 'pko', startBounty: '0.1', avgBounty: '3', rows: { OOP: '7.5' } });
assert.deepEqual(spotBountyFields(rest, ['OOP', 'IP']), { bounty: '', startBounty: '', avgBounty: '', rows: {} });
assert.equal(spotBountyFields(null, []).bounty, '');
const counted = { ...rest, bounties };
assert.equal(icmFingerprint(counted), icmFingerprint({ ...counted, bounties: { paid: 0.5, seats: [0.75, 0.3], elsewhere: 29.4 } }));
assert.notEqual(icmFingerprint(counted), icmFingerprint(rest));
assert.notEqual(icmFingerprint(counted), icmFingerprint({ ...counted, bounties: { ...bounties, seats: [0.75, 0.31] } }));

// a spot says what it pays beside its pot where its pot and stacks are named: the SPOT line, the form of a report and
// the heading of one
assert.equal(payoutsText(rest), 'tournament payouts');
assert.equal(payoutsText(counted), 'tournament payouts and bounties');
for (const [spot, extra, heading] of [
  [{ rake_pct: 5 }, '', 'rake 5%'],
  [{ rake_pct: 0, icm: null }, '', 'rake 0%'],
  [{ rake_pct: 0, icm: rest }, 'tournament payouts', 'tournament payouts'],
  [{ rake_pct: 5, side_gains: [[3, 0], [0, 3]] }, 'side game', 'rake 5% · side game'],
  [{ rake_pct: 5, seven_deuce: { gain: 25, pay: 5 } }, '7-2 prize 25', 'rake 5% · 7-2 prize 25'],
]) assert.deepEqual([extraLabel(spot), moneyText(spot)], [extra, heading]);

console.log('test_postflop_icm: ok');
