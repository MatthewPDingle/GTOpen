import assert from 'node:assert/strict';
import { icmFingerprint, parseStacks, payoutsText, spotBounties, spotBountyFields } from '../web/js/postflop_icm.js';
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

// ----- bounties -----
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
