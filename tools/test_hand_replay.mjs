// My Hands, the replay (web/js/hand_replay.js): a hand as one frame per action.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory, readHand } from '../web/js/hand_history.js';
import { timeline } from '../web/js/hand_words.js';
import { replayFrames, seatSpots, buttonSeat, stepWords, stepBadge, frameOfMine, endWords, rankWords, handNet, netText, uncalled } from '../web/js/hand_replay.js';

const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
const [river, turn, fold] = hands;

// ----- hand 1: the big blind calls the button, check-calls twice, folds the river -----
const frames = replayFrames(river);
// the deal, six actions before the flop, then a frame for each street's cards and its three actions
// and, since the file says who took the pot, one last frame for how it ended
assert.equal(frames.length, 1 + 6 + 3 * (1 + 3) + 1);
assert.deepEqual(frames.map(f => f.street), ['pre', ...Array(6).fill('pre'), ...Array(4).fill(0), ...Array(4).fill(1), ...Array(5).fill(2)]);
assert.deepEqual(frames.map(f => !!f.end), [...Array(19).fill(false), true]);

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
const last = frames.at(-2);
assert.deepEqual(last.step, { p: 5, a: 'fold' });
assert.equal(last.put[3], 17);
assert.equal(last.live[5], false);
assert.equal(last.board.length, 5);

// words and labels
assert.equal(stepWords(river, frames[0]), 'The cards are dealt');
// 1.5 over the call of 1, into the blinds with that call
assert.equal(stepWords(river, frames[4]), 'BTN raises to 2.5 (60%)');
assert.equal(stepWords(river, frames[6]), 'You call 1.5');
assert.equal(stepWords(river, frames[7]), 'The flop');
assert.equal(stepWords(river, last), 'You fold');
assert.equal(stepBadge(frames[0]), '');
assert.equal(stepBadge(frames[1]), 'FOLD');
assert.equal(stepBadge(frames[4]), 'RAISE TO 2.5');
assert.equal(stepBadge(frames[6]), 'CALL 1.5');
assert.equal(stepBadge(frames[8]), 'CHECK');

// ----- how it ended: the bet nobody called goes back, the button takes the pot -----
{
  const end = frames.at(-1);
  assert.equal(end.step, null);
  assert.equal(end.mine, -1);
  assert.equal(end.board.length, 5);
  assert.equal(end.back[3], 17);
  assert.deepEqual(end.put, [0, 0, 0, 0, 0, 0]);
  assert.equal(end.pot, 22.7);
  assert.equal(end.won[3], 21.65);
  assert.equal(end.rake, 1.05);
  // the stacks the hand ended with: what the user put in is gone
  assert.equal(end.stacks[5], 103 - 10.1);
  assert.equal(end.net, -11.1);
  assert.equal(end.stacks[3], 250 - 11.1 + 21.65);
  assert.deepEqual(end.shown, [null, null, null, null, null, null]);
  const w = endWords(river, end);
  assert.equal(w.head, 'End of the hand');
  assert.equal(w.title, 'BTN wins the pot, 21.7 bb');
  assert.equal(w.net, '−11.1 bb');
  assert.deepEqual(w.lines, []);   // nobody showed: the title says it all
  assert.equal(stepWords(river, end), 'How the hand ended');
  assert.equal(stepBadge(end), '');
}

// ----- endings in CoinPoker's export (tools/fixtures/hands_coinpoker.txt) -----
{
  const coin = readHistory(readFileSync(new URL('./fixtures/hands_coinpoker.txt', import.meta.url), 'utf8')).hands;
  const ends = Object.fromEntries(coin.map(h => [h.id, { h, f: replayFrames(h).at(-1) }]));
  for (const { f } of Object.values(ends)) assert.equal(f.end, true);

  // a river bet called and lost: the other player's cards are on the table
  let { h, f } = ends['5012'];
  assert.deepEqual(f.shown[2], ['Ah', '7h']);
  assert.equal(f.pot, 62.3);
  assert.equal(f.won[2], 59.2);
  assert.equal(f.rake, 3.1);
  assert.equal(f.net, -30.4);
  let w = endWords(h, f);
  assert.equal(w.head, 'Showdown');
  assert.equal(w.title, 'CO wins the pot, 59.2 bb');
  assert.equal(w.net, '−30.4 bb');
  assert.deepEqual(w.lines.map(x => [x.name, x.cards.join(''), x.rank, x.won]), [['CO', 'Ah7h', 'straight', 59.2], ['You', '2s2d', 'one pair', 0]]);

  // three at the showdown: the winner shows, one mucks, the user's own cards are known
  ({ h, f } = ends['5013']);
  w = endWords(h, f);
  assert.deepEqual(w.lines.map(x => [x.name, x.cards?.join('') ?? null, x.rank]), [['BB', 'QdTc', 'full house'], ['You', 'Td8d', ''], ['CO', null, '']]);
  assert.equal(w.net, '−20 bb');

  // won without a showdown: what the user made is the pot less their own chips
  ({ h, f } = ends['5005']);
  w = endWords(h, f);
  assert.equal(w.title, 'You win the pot, 12.8 bb');
  assert.equal(w.net, '+6.8 bb');
  assert.equal(f.back[1], 4.5);    // the flop bet nobody called
  assert.deepEqual(w.lines, []);

  // folded in the big blind: the blind is lost; folded with nothing in: nothing to say
  assert.equal(endWords(ends['5001'].h, ends['5001'].f).net, '−1 bb');
  assert.equal(endWords(ends['5009'].h, ends['5009'].f).net, '');

  // run two times: one board each, so the pot is shared, and each board names its winner
  ({ h, f } = ends['5004']);
  w = endWords(h, f);
  assert.equal(w.title, 'You and BB share the pot');
  assert.equal(w.net, '−3 bb');
  assert.deepEqual(w.boards.map(b => [b.board.join(''), b.who, b.rank]), [['Qd7h2h9c3s', 'BB', 'three of a kind'], ['Qd7h2hAh5d', 'You', 'flush']]);
  assert.ok(w.lines.every(x => x.rank === ''));   // the hand differs by board
  // all the money in the middle is paid out or raked: nothing is made up
  assert.equal(Math.round((f.stacks[0] + f.stacks[1] + f.rake) * 100) / 100, 140 + 60);

  // a cash-out is not the pot: the winner takes the pot alone
  ({ h, f } = ends['5008']);
  w = endWords(h, f);
  assert.equal(w.title, 'BTN wins the pot, 109 bb');
  assert.equal(f.out[3], 25);
  assert.equal(f.rake, null);
  assert.deepEqual(w.lines.map(x => [x.name, x.won, x.out]), [['BTN', 108.5, 0], ['BB', 0, 25]]);
}
// the pot less what was taken is only called rake when it can be rake
{
  const hand = {
    n: 2, ante: 0, hero: 0, seats: [{ pos: 'SB', stack: 100 }, { pos: 'BB', stack: 100 }], posts: [0.5, 1],
    pre: [{ p: 0, a: 'raise', to: 50 }, { p: 1, a: 'call', to: 50 }], flop: [], turn: [], river: [], board: [],
    end: { won: { 1: 95 } },
  };
  assert.equal(replayFrames(hand).at(-1).rake, 5);
  hand.end = { won: { 1: 70 } };
  assert.equal(replayFrames(hand).at(-1).rake, null);
  assert.equal(replayFrames(hand).at(-1).net, -50);
}
// ----- the list's RESULT column: what each hand did to the user's stack -----
{
  const coin = readHistory(readFileSync(new URL('./fixtures/hands_coinpoker.txt', import.meta.url), 'utf8')).hands;
  const by = Object.fromEntries(coin.map(h => [h.id, h]));
  assert.equal(handNet(by['5012']), -30.4);   // called a river bet and lost
  assert.equal(handNet(by['5005']), 6.8);     // took the pot without a showdown
  assert.equal(handNet(by['5001']), -1);      // folded the big blind
  assert.equal(handNet(by['5009']), 0);       // folded with nothing in: a real 0
  assert.equal(handNet(by['5004']), -3);      // run twice, one board each, less the rake
  // every made-up hand has a result, and it is the replay's own last frame
  for (const h of coin) assert.equal(handNet(h), replayFrames(h).at(-1).net);
  // a session read in before the endings were kept has none
  const old = { ...by['5012'] }; delete old.end;
  assert.equal(handNet(old), null);
  // the ending comes later (the file is dropped again): the answer follows it
  old.end = by['5012'].end;
  assert.equal(handNet(old), -30.4);
  // a file that names no winner says nothing about the result
  assert.equal(handNet({ ...by['5012'], end: { won: {} } }), null);
  assert.equal(netText(6.84), '+6.8');
  assert.equal(netText(-31.26), '−31.3');
  assert.deepEqual([netText(-6.35), netText(6.35)], ['−6.4', '+6.4'], 'half a tenth as in the opened hand');
  assert.equal(netText(-112), '−112.0');
  assert.equal(netText(0), '0.0');
  assert.equal(netText(-0.04), '0.0');
  assert.equal(netText(null), '');
}
assert.equal(rankWords('Three Of A Kind'), 'three of a kind');
assert.equal(rankWords('a pair of Tens'), 'a pair of Tens');
assert.equal(rankWords(undefined), '');

// a hand whose file says nothing of the ending stops at the last action, as before
assert.equal(replayFrames(turn).at(-1).end, undefined);

// ----- hand 2: an all-in on the river; the part nobody called goes back -----
{
  const f2 = replayFrames(turn);
  const shove = f2.find(f => f.step?.allin);
  assert.equal(stepBadge(shove), 'ALL-IN 60');
  // 60 into the 32 in the middle
  assert.match(stepWords(turn, shove), /bets 60 \(188%\), all-in$/);
  assert.ok(Math.abs(shove.share - 60 / 32) < 1e-9);
  // every bet and raise has it, before the flop too; a call or a check has none
  assert.ok(f2.every(f => (f.share != null) === ['bet', 'raise'].includes(f.step?.a)));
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

// ----- the part of a bet that nobody can call -----
{
  // heads-up, 100 bb against 40: the shove's last 60 can never be called
  const hand = {
    n: 2, ante: 0, hero: 1, seats: [{ pos: 'SB', stack: 100 }, { pos: 'BB', stack: 40 }], posts: [0.5, 1],
    pre: [{ p: 0, a: 'raise', to: 100, allin: true }, { p: 1, a: 'fold' }],
    flop: [], turn: [], river: [], board: [], end: { won: { 0: 2 } },
  };
  const f = replayFrames(hand);
  assert.deepEqual(uncalled(f, 0), { back: 0, who: -1 });    // the blinds
  assert.deepEqual(uncalled(f, 1), { back: 60, who: 0 });    // the shove
  // the fold's frame shows the bet as it stood when the user made up their mind
  assert.deepEqual(uncalled(f, 2), { back: 60, who: 0 });
  assert.deepEqual(uncalled(f, 3), { back: 0, who: -1 });    // the end has its own words
  assert.deepEqual(uncalled(f, 9), { back: 0, who: -1 });
  // the shorter stack shoves: every chip can be called
  const short = { ...hand, hero: 0, pre: [{ p: 0, a: 'call', to: 1 }, { p: 1, a: 'raise', to: 40, allin: true }, { p: 0, a: 'fold' }] };
  assert.ok(replayFrames(short).every((_, i, all) => uncalled(all, i).back === 0));
  // three players: a third who covers the shove can still call all of it,
  // and once they fold the rest is out of reach
  const three = {
    n: 3, ante: 0, hero: 2, seats: [{ pos: 'BTN', stack: 100 }, { pos: 'SB', stack: 150 }, { pos: 'BB', stack: 40 }], posts: [0, 0.5, 1],
    pre: [{ p: 0, a: 'raise', to: 100, allin: true }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' }], flop: [], turn: [], river: [], board: [],
  };
  const t = replayFrames(three);
  assert.equal(uncalled(t, 1).back, 0);
  assert.equal(uncalled(t, 2).back, 0);                       // the small blind's fold: they could have called
  assert.deepEqual(uncalled(t, 3), { back: 60, who: 0 });     // the big blind's fold: 40 was all they had
  // a call for less: the rest of the bet goes back
  const called = { ...hand, pre: [{ p: 0, a: 'raise', to: 100, allin: true }, { p: 1, a: 'call', to: 40, allin: true }], board: ['Ah', 'Kd', '2c', '7s', '7d'], end: null };
  assert.deepEqual(uncalled(replayFrames(called), 2), { back: 60, who: 0 });
  assert.equal(uncalled(replayFrames(called), 3).back, 0);    // the flop: nothing in front of anyone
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

// ----- BB-ante, posted dead SB + live BB, and all-in cash-out accounting -----
{
  // BB-ante: only BB paid 1 bb ante; BTN folds with 0 in -> net === 0, pot === 1
  const bba = readHand([
    "PokerStars Hand #101: Tournament #1, Hold'em No Limit - Level I (50/100)",
    "Table '1 1' 3-max Seat #1 is the button",
    'Seat 1: Hero (10000 in chips)', 'Seat 2: P2 (10000 in chips)', 'Seat 3: P3 (10000 in chips)',
    'P3: posts the ante 100',
    'P2: posts small blind 50', 'P3: posts big blind 100',
    '*** HOLE CARDS ***', 'Dealt to Hero [7c 2d]',
    'Hero: folds', 'P2: raises 200 to 250', 'P3: folds',
    'P2 collected 300 from pot',
  ]);
  const f = replayFrames(bba);
  assert.equal(f[0].pot, 1);
  assert.deepEqual(f[0].stacks, [100, 99.5, 98]);
  assert.equal(f.at(-1).pot, 3);
  assert.equal(f.at(-1).net, 0);
  assert.equal(handNet(bba), 0);

  // posted small & big blinds $1.50: $0.50 dead in pot, $1 live in front; fold loses 1.5 bb
  const dead = readHand([
    "PokerStars Hand #102: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/01 12:00:00",
    "Table 'T' 4-max Seat #2 is the button",
    'Seat 1: Hero ($100 in chips)', 'Seat 2: BTN ($100 in chips)',
    'Seat 3: SB ($100 in chips)', 'Seat 4: BB ($100 in chips)',
    'SB: posts small blind $0.50', 'BB: posts big blind $1.00',
    'Hero: posts small & big blinds $1.50',
    '*** HOLE CARDS ***', 'Dealt to Hero [7c 2d]',
    'Hero: checks', 'BTN: raises $2 to $3', 'SB: folds', 'BB: folds', 'Hero: folds',
    'BTN collected $4.00 from pot',
  ]);
  const df = replayFrames(dead);
  assert.equal(df[0].pot, 0.5);
  assert.deepEqual(df[0].put, [1, 0, 0.5, 1]);
  assert.equal(df[0].stacks[0], 98.5);
  assert.equal(df.at(-1).pot, 4);
  assert.equal(handNet(dead), -1.5);

  // all-in cash-out with no pot winner (`won: {}`, `out: { 0: 60 }`): net !== null, rake === null
  const cashout = {
    n: 2, ante: 0, hero: 0, seats: [{ pos: 'SB', stack: 100 }, { pos: 'BB', stack: 100 }], posts: [0.5, 1],
    pre: [{ p: 0, a: 'raise', to: 50, allin: true }, { p: 1, a: 'call', to: 50, allin: true }],
    flop: [], turn: [], river: [], board: ['Ah', 'Kd', '2c', '7s', '7d'],
    end: { won: {}, out: { 0: 60 } },
  };
  const cf = replayFrames(cashout).at(-1);
  assert.equal(cf.net, 10);
  assert.equal(cf.rake, null);
  assert.equal(handNet(cashout), 10);
  const lostOut = { ...cashout, end: { won: {}, out: { 1: 60 } } };
  assert.equal(handNet(lostOut), -50);
}
console.log('hand replay: ok');
