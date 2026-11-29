// Position names of a two-player postflop spot (web/js/positions.js): the
// page shows BB / BTN when the spot knows them and OOP / IP when it does not.
import assert from 'node:assert/strict';
import { cleanName, cleanPositions, positionLabel, tabLabel, samePositions, withPositions }
  from '../web/js/positions.js';

// names are trimmed, capped at the server's length, and carry no markup
assert.equal(cleanName('  BB '), 'BB');
assert.equal(cleanName('UTG+1'), 'UTG+1');
assert.equal(cleanName('<b>BTN</b>'), 'bBTN/b');
assert.equal(cleanName('a-very-long-seat-name'), 'a-very-long-');
for (const none of [null, undefined, '', '   ']) assert.equal(cleanName(none), '');

// no names at all is "unknown", not two empty names
for (const none of [null, undefined, [], ['', ' '], 'BB']) assert.equal(cleanPositions(none), null);
assert.deepEqual(cleanPositions([' BB', 'BTN ']), ['BB', 'BTN']);
assert.deepEqual(cleanPositions(['', 'BTN']), ['', 'BTN']);

// Browse's name for each player: the seat when known, else the side
assert.equal(positionLabel(['BB', 'BTN'], 0), 'BB');
assert.equal(positionLabel(['BB', 'BTN'], 1), 'BTN');
assert.equal(positionLabel(null, 0), 'OOP');
assert.equal(positionLabel(undefined, 1), 'IP');
assert.equal(positionLabel(['', 'BTN'], 0), 'OOP'); // one name alone
assert.equal(positionLabel(['', 'BTN'], 1), 'BTN');

// SETUP's range tabs keep the side beside the seat
assert.equal(tabLabel(['BB', 'BTN'], 0), 'BB · OOP');
assert.equal(tabLabel(['BB', 'BTN'], 1), 'BTN · IP');
assert.equal(tabLabel(null, 0), 'OOP');
assert.equal(tabLabel(['', 'BTN'], 0), 'OOP');

assert.equal(samePositions(null, ['', '']), true);
assert.equal(samePositions(['BB', 'BTN'], [' BB', 'BTN']), true);
assert.equal(samePositions(['BB', 'BTN'], ['BB', 'CO']), false);
assert.equal(samePositions(['BB', 'BTN'], null), false);

// the names ride on the spot request, and leave it when cleared
const spot = { board: 'Ts8s6s', range_oop: 'AA', range_ip: 'KK' };
assert.deepEqual(withPositions(spot, ['BB', 'BTN']), { ...spot, positions: ['BB', 'BTN'] });
assert.deepEqual(withPositions({ ...spot, positions: ['BB', 'BTN'] }, null), spot);
assert.deepEqual(withPositions({ ...spot, positions: ['BB', 'BTN'] }, ['', '']), spot);
assert.deepEqual(withPositions(null, null), {});

console.log('positions: ok');
