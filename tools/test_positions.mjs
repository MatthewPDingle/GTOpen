// Position names of a two-player postflop spot (web/js/positions.js): the
// page shows BB / BTN when the spot knows them and OOP / IP when it does not.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { cleanName, cleanPositions, positionLabel, tabLabel, samePositions, withPositions }
  from '../web/js/positions.js';

// names are trimmed, capped at the server's length, and carry no markup
assert.equal(cleanName('  BB '), 'BB');
assert.equal(cleanName('UTG+1'), 'UTG+1');
assert.equal(cleanName('<b>BTN</b>'), 'bBTN/b');
assert.equal(cleanName('<img src=x onerror=alert(1)>'), 'img src=x on');
assert.equal(cleanName('  "CO" & \'x\' `y`  '), 'CO  x y');
assert.equal(cleanName('hello world !'), 'hello world');
assert.equal(cleanName('<>&"\'`'), '');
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


// "Find best size" names the bettor by seat too (web/js/best_size.js): the
// saved sweep carries its spot, and with it the two position names
{
  const { sweepDecision } = await import('../web/js/best_size.js');
  const rep = (player, positions) => ({
    sweep: { player }, flops: [{ board: 'JsTh6d' }],
    spot: { board: 'JsTh6d', ...(positions ? { positions } : {}) },
  });
  assert.equal(sweepDecision(rep(0, ['BB', 'BTN'])), "BB's first flop bet");
  assert.equal(sweepDecision(rep(1, ['BB', 'BTN'])), "BTN's flop bet after a check");
  assert.equal(sweepDecision(rep(0)), "OOP's first flop bet");
  assert.equal(sweepDecision(rep(1)), "IP's flop bet after a check");
  assert.equal(sweepDecision(rep(1, ['BB', ''])), "IP's flop bet after a check");
}

// the SPOT line at the top: the names of the spot that is open, whatever SETUP holds by now
{
  const { sidesText } = await import('../web/js/positions.js');
  assert.deepEqual([['BB', 'BTN'], ['', 'BTN'], null].map(sidesText), ['OOP BB · IP BTN', 'OOP · IP BTN', 'OOP · IP']);
  const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');
  const from = app.indexOf('function renderStrip()'), to = app.indexOf('  const amount = x =>', from);
  assert.ok(from > 0 && to > from);
  const line = {}, open = { board: 'Ks7h2d', positions: ['BB', 'BTN'] };
  const state = { built: true, builtSpot: open }, typed = ['SB', 'CO'];
  const render = new Function('stripSource', 'renderStripBoard', 'isThreeWay', '$', 'state', 'browser', 'positionNames', 'sidesText', 'SEAT_DEFAULTS',
    `${app.slice(from, to)} } return renderStrip;`)(() => open, () => {}, spot => Array.isArray(spot.ranges), () => line, state, { positions: ['BB', 'BTN'] }, () => typed, sidesText, []);
  render();
  assert.equal(line.textContent, 'OOP BB · IP BTN');
  state.built = false; // nothing open: the line describes the spot on the page
  render();
  assert.equal(line.textContent, 'OOP SB · IP CO');
}

// the players of a spot request, by how many it has
{
  const { spotSeats } = await import('../web/js/positions.js');
  assert.equal(spotSeats({ board: 'JsTh6d' }), null);
  assert.deepEqual(spotSeats({ positions: ['BB', 'BTN'] }), ['BB', 'BTN']);
  const ranges = ['AA', 'KK', 'QQ'];
  assert.deepEqual(spotSeats({ ranges }), ['BB', 'CO', 'BTN']);
  assert.deepEqual(spotSeats({ ranges, seats: ['SB', ' ', 'BTN'] }), ['SB', 'CO', 'BTN']);
}

console.log('positions: ok');
