// My Hands, the replay (web/js/hand_replay.js): a hand as one frame per action.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import { timeline } from '../web/js/hand_words.js';
import { replayFrames, seatSpots, buttonSeat, stepWords, stepBadge, frameOfMine } from '../web/js/hand_replay.js';

const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
const [river, turn, fold] = hands;

// ----- hand 1: the big blind calls the button, check-calls twice, folds the river -----
const frames = replayFrames(river);
// the deal, six actions before the flop, then a frame for each street's cards and its three actions
assert.equal(frames.length, 1 + 6 + 3 * (1 + 3));
assert.deepEqual(frames.map(f => f.street), ['pre', ...Array(6).fill('pre'), ...Array(4).fill(0), ...Array(4).fill(1), ...Array(4).fill(2)]);

// the deal: the blinds are in front of their seats, nothing in the middle
assert.equal(frames[0].deal, true);
assert.equal(frames[0].step, null);
assert.deepEqual(frames[0].put, [0, 0, 0, 0, 0.5, 1]);
assert.equal(frames[0].pot, 0);
assert.deepEqual(frames[0].stacks, [100, 131.5, 100, 250, 97.5, 103]);
assert.deepEqual(frames[0].board, []);

// the button's raise, then the user's call: chips move from the stack to the front
assert.deepEqual(frames[4].step, { p: 3, a: 'raise', to: 2.5 });
assert.equal(frames[4].stacks[3], 247.5);
assert.equal(frames[4].mine, -1);
assert.equal(frames[6].mine, 0);
assert.equal(frames[6].added, 1.5);
assert.deepEqual(frames[6].put, [0, 0, 0, 2.5, 0.5, 2.5]);
assert.deepEqual(frames[6].live, [false, false, false, true, false, true]);

// the flop: the bets go to the middle, the folded small blind's half included
assert.equal(frames[7].deal, true);
assert.deepEqual(frames[7].board, ['Qh', '8s', '4d']);
assert.equal(frames[7].pot, 5.5);
assert.deepEqual(frames[7].put, [0, 0, 0, 0, 0, 0]);

// every decision of the user is a frame, in the order of the timeline
const mine = frames.filter(f => f.mine >= 0);
const told = timeline(river);
assert.equal(mine.length, told.length);
mine.forEach((f, k) => {
  assert.equal(f.mine, k);
  assert.equal(f.street, told[k].street);
  assert.equal(f.step.a, told[k].a);
  assert.equal(frameOfMine(frames, k), frames.indexOf(f));
});
assert.equal(frameOfMine(frames, 99), -1);
// the pot a street begins with is the timeline's
for (const e of told.filter(e => e.first && e.street !== 'pre')) {
  assert.equal(frames.find(f => f.deal && f.street === e.street).pot, Math.round(e.pot * 1e4) / 1e4);
}

// the river: the button's bet stays in front of it when the user folds
const last = frames.at(-1);
assert.deepEqual(last.step, { p: 5, a: 'fold' });
assert.equal(last.put[3], 17);
assert.equal(last.live[5], false);
assert.equal(last.board.length, 5);

// words and labels
assert.equal(stepWords(river, frames[0]), 'The cards are dealt');
assert.equal(stepWords(river, frames[4]), 'BTN raises to 2.5');
assert.equal(stepWords(river, frames[6]), 'You call 1.5');
assert.equal(stepWords(river, frames[7]), 'The flop');
assert.equal(stepWords(river, last), 'You fold');
assert.equal(stepBadge(frames[0]), '');
assert.equal(stepBadge(frames[1]), 'FOLD');
assert.equal(stepBadge(frames[4]), 'RAISE TO 2.5');
assert.equal(stepBadge(frames[6]), 'CALL 1.5');
assert.equal(stepBadge(frames[8]), 'CHECK');

// ----- hand 2: an all-in on the river; the part nobody called goes back -----
{
  const f2 = replayFrames(turn);
  const shove = f2.find(f => f.step?.allin);
  assert.equal(stepBadge(shove), 'ALL-IN 60');
  assert.match(stepWords(turn, shove), /bets 60, all-in$/);
  assert.equal(shove.stacks[shove.step.p], 0);
  assert.ok(f2.every(f => f.stacks.every(x => x >= 0)));
}

// ----- hand 3: folded before the flop, so the replay ends there -----
{
  const f3 = replayFrames(fold);
  assert.ok(f3.every(f => f.street === 'pre'));
  assert.equal(f3.filter(f => f.mine >= 0).length, 1);
}

// a bet nobody called goes back to its stack when the next street is dealt
{
  const hand = {
    n: 2, ante: 0, hero: 0, seats: [{ pos: 'SB', stack: 100 }, { pos: 'BB', stack: 40 }], posts: [0.5, 1],
    pre: [{ p: 0, a: 'raise', to: 100, allin: true }, { p: 1, a: 'call', to: 40, allin: true }],
    flop: [], turn: [], river: [], board: ['Ah', 'Kd', '2c', '7s', '7d'],
  };
  const f = replayFrames(hand);
  assert.equal(f.length, 3 + 3);
  assert.equal(f[3].pot, 80);
  assert.deepEqual(f[3].stacks, [60, 0]);
  assert.equal(f.at(-1).board.length, 5);
}

// ----- the seats round the table: the user at the bottom, the next to act on the left -----
{
  const spots = seatSpots(6, 5);
  assert.equal(spots.length, 6);
  assert.deepEqual(spots[5], { x: 50, y: 87 });               // the user
  assert.ok(spots[0].x < 50 && spots[0].y > 50);              // the next seat: bottom left
  assert.ok(spots[2].y < 20 && Math.abs(spots[2].x - 50) < 1); // across the table
  assert.ok(spots[4].x > 50 && spots[4].y > 50);              // the seat before the user: bottom right
  // heads-up: face to face
  assert.deepEqual(seatSpots(2, 0).map(s => s.y), [87, 13]);
  // nine seats do not sit on each other
  const nine = seatSpots(9, 3);
  for (let i = 0; i < 9; i++) for (let j = i + 1; j < 9; j++) assert.ok(Math.hypot(nine[i].x - nine[j].x, (nine[i].y - nine[j].y) * 0.55) > 12);
  assert.equal(buttonSeat(6), 3);
  assert.equal(buttonSeat(3), 0);
  assert.equal(buttonSeat(2), 0);
}
console.log('hand replay: ok');
