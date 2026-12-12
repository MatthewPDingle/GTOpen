// Seat names: the seat before the hijack is LJ, an older game's "MP" is read
// as LJ, and the straddling seat is marked where it is shown.
import assert from 'node:assert/strict';
import {
  positionsFor, hasOldSeatName, seatNames, seatNameAt, readSeatView, readSeatGame,
  readSeatLibrary, readSeatRows, readSeatScenario, straddleLabel,
} from '../web/js/seat_names.js';
import { blindPosts } from '../web/js/preflop_blinds.js';
import { sizingConfig } from '../web/js/preflop_sizing.js';
import { stacksConfig } from '../web/js/preflop_stacks.js';

// --- the names of each table size ---
assert.deepEqual(positionsFor(2), ['SB', 'BB']);
assert.deepEqual(positionsFor(3), ['BTN', 'SB', 'BB']);
assert.deepEqual(positionsFor(4), ['CO', 'BTN', 'SB', 'BB']);
assert.deepEqual(positionsFor(5), ['HJ', 'CO', 'BTN', 'SB', 'BB']);
// six players: the seat before HJ is UTG and stays UTG
assert.deepEqual(positionsFor(6), ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
assert.deepEqual(positionsFor(7), ['UTG', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
assert.deepEqual(positionsFor(8), ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
// nine players: LJ was there already, MP is the seat before it
assert.deepEqual(positionsFor(9), ['UTG', 'UTG1', 'MP', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
for (let n = 2; n <= 9; n++) {
  const seats = positionsFor(n);
  assert.equal(seats.length, n);
  assert.equal(new Set(seats).size, n, 'every seat has its own name');
  // no table calls the seat before HJ "MP"
  assert.notEqual(seats[seats.indexOf('HJ') - 1], 'MP');
  assert.ok(!hasOldSeatName(seats));
  // the blinds and the straddle still find their seats by name
  const posts = blindPosts(seats, { smallBlind: 0.5, bigBlind: 1, straddle: n >= 4 ? 2 : 0 });
  assert.equal(posts[seats.indexOf('SB')], 0.5);
  assert.equal(posts[seats.indexOf('BB')], 1);
  if (n >= 4) assert.equal(posts[0], 2);
}

// --- an older game's seat list ---
const OLD7 = ['UTG', 'MP', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
const OLD8 = ['UTG', 'UTG1', 'MP', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
assert.deepEqual(seatNames(OLD7), positionsFor(7));
assert.deepEqual(seatNames(OLD8), positionsFor(8));
assert.deepEqual(OLD8[2], 'MP', 'the list given is not changed');
const NINE = positionsFor(9);
assert.equal(seatNames(NINE), NINE, 'nine players keep MP');
const SIX = positionsFor(6);
assert.equal(seatNames(SIX), SIX);
assert.equal(seatNames(null), null);

// one name, when the table is known
assert.equal(seatNameAt(positionsFor(8), 'MP'), 'LJ');
assert.equal(seatNameAt(positionsFor(7), 'MP'), 'LJ');
assert.equal(seatNameAt(positionsFor(9), 'MP'), 'MP');
assert.equal(seatNameAt(positionsFor(6), 'MP'), 'MP', 'no LJ at this table: leave the name alone');
assert.equal(seatNameAt(positionsFor(8), 'HJ'), 'HJ');
assert.equal(seatNameAt(null, 'MP'), 'MP');

// --- a node view of an older 8-player game ---
const view = {
  kind: 'action', actor: 2, actor_pos: 'MP', positions: OLD8,
  strategy: [0.25, 0.75], reach: [1, 1], reaches_all: [[1, 0.5], []], live: [true, true, true, true, true, true, true, true],
  strategy_note: 'Not solved — MP has no accumulated strategy at this point.',
  side_pots: [{ amount: 12, seats: ['MP', 'BTN'] }],
  actions: [{ label: 'Fold', kind: 'fold', freq: 0.8 }, { label: 'Raise 3x', kind: 'raise', to: 3, freq: 0.2 }],
  history: [
    { kind: 'action', actor_pos: 'UTG', chosen: 0, actions: [{ label: 'Fold', kind: 'fold', freq: 1 }] },
    { kind: 'action', actor_pos: 'MP', chosen: null, actions: [{ label: 'Fold', kind: 'fold', freq: 0.8 }] },
  ],
};
const read = readSeatView(view);
assert.deepEqual(read.positions, positionsFor(8));
assert.equal(read.actor_pos, 'LJ');
assert.equal(read.history[1].actor_pos, 'LJ');
assert.equal(read.history[0].actor_pos, 'UTG');
assert.deepEqual(read.side_pots[0].seats, ['LJ', 'BTN']);
assert.equal(read.strategy_note, 'Not solved — LJ has no accumulated strategy at this point.');
// numbers, flags and action names come through as they were
assert.equal(read.strategy, view.strategy);
assert.deepEqual(read.reaches_all, view.reaches_all);
assert.deepEqual(read.live, view.live);
assert.deepEqual(read.actions, view.actions);
assert.equal(read.actor, 2);
assert.equal(view.actor_pos, 'MP', 'the reply itself is not changed');
// a view that needs nothing is handed back as it is
const nine = { ...view, positions: NINE };
assert.equal(readSeatView(nine), nine);
const six = { kind: 'action', actor_pos: 'UTG', positions: positionsFor(6), history: [] };
assert.equal(readSeatView(six), six);
assert.equal(readSeatView(null), null);

// --- a loaded game and the running session ---
const game = { config: { positions: OLD8, stack: 150, posts: [0, 0, 0, 0, 0, 0, 0.4, 1] }, iteration: 400, seats: [] };
const loaded = readSeatGame(game);
assert.deepEqual(loaded.config.positions, positionsFor(8));
assert.equal(loaded.config.stack, 150);
assert.equal(loaded.iteration, 400);
assert.deepEqual(game.config.positions, OLD8);
const fresh = { config: { positions: positionsFor(8) } };
assert.equal(readSeatGame(fresh), fresh);
assert.equal(readSeatGame(null), null);
assert.deepEqual(readSeatGame({}), {});

// --- the pre-solved charts' list of games ---
const lib = { total: 2, games: [{ tag: 'reg', positions: OLD8 }, { tag: 'cev9', positions: NINE }, { tag: 'x' }] };
const libRead = readSeatLibrary(lib);
assert.deepEqual(libRead.games[0].positions, positionsFor(8));
assert.equal(libRead.games[1], lib.games[1]);
assert.equal(libRead.total, 2);
assert.deepEqual(readSeatLibrary({ total: 0, dirs: [] }), { total: 0, dirs: [] });

// --- a saved scenario's settings by seat ---
const rows = { UTG: { open: '4' }, MP: { open: '5', three: '3.5' }, HJ: { open: '' } };
const moved = readSeatRows(rows, 8);
assert.deepEqual(moved, { UTG: { open: '4' }, LJ: { open: '5', three: '3.5' }, HJ: { open: '' } });
assert.deepEqual(Object.keys(moved), ['UTG', 'LJ', 'HJ'], 'the order of the seats is kept');
assert.equal(readSeatRows(rows, 9), rows, 'nine players have an MP of their own');
assert.equal(readSeatRows(rows, 6), rows);
const both = { MP: { open: '5' }, LJ: { open: '6' } };
assert.equal(readSeatRows(both, 8), both, 'never write over what LJ already has');
assert.equal(readSeatRows(undefined, 8), undefined);
// the moved settings reach the right seat of the game that is built
const cfg = sizingConfig(positionsFor(8), moved, '', '3');
assert.deepEqual(cfg.open_raises_by_seat[2], [5]);
assert.deepEqual(cfg.raise_mults_by_seat[2], [3.5]);
assert.deepEqual(stacksConfig(positionsFor(8), readSeatRows({ MP: '80' }, 8), 150).stacks?.[2], 80);

const scenario = { name: 'my 8-max', players: 8, stack: 150, positionSizes: rows, seatStacks: { MP: '80' }, opens: '3,4' };
const scn = readSeatScenario(scenario);
assert.deepEqual(Object.keys(scn.positionSizes), ['UTG', 'LJ', 'HJ']);
assert.deepEqual(scn.seatStacks, { LJ: '80' });
assert.equal(scn.name, 'my 8-max');
assert.equal(scn.opens, '3,4');
assert.deepEqual(Object.keys(scenario.positionSizes), ['UTG', 'MP', 'HJ']);
const plain = { name: '6-max', players: 6, stack: 100 };
assert.deepEqual(readSeatScenario(plain), plain);
assert.deepEqual(readSeatScenario({ ...scenario, players: 9 }).seatStacks, { MP: '80' });

// --- the straddling seat ---
assert.equal(straddleLabel('UTG', 'UTG'), 'UTG (str)');
assert.equal(straddleLabel('HJ', 'UTG'), 'HJ');
assert.equal(straddleLabel('UTG', null), 'UTG', 'no straddle in this game');
assert.equal(straddleLabel(null, null), null);
assert.equal(straddleLabel(undefined, 'UTG'), undefined);
// three-handed, the button straddles
assert.equal(straddleLabel('BTN', positionsFor(3)[0]), 'BTN (str)');

console.log('seat names: ok');
