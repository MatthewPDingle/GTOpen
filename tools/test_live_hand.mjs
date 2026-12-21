// Typing in a live hand (web/js/live_hand.js): whose move it is, what may be
// done, a step changed later on, and the hand it makes for My Hands.
import assert from 'node:assert/strict';
import {
  newDraft, nextDraft, play, choices, act, deal, skipTo, canSkipTo, restFold, setGame, setHero, setStack, ready, missing,
  toHand, draftOf, readDraft, readGame, readAmount, moneyText, story, storyWords, usedCards, stackOf, FIRST_GAME,
} from '../web/js/live_hand.js';
import { replayFrames, handNet } from '../web/js/hand_replay.js';
import { timeline, preWords } from '../web/js/hand_words.js';
import { gameFit, atTheFlop, flopJob } from '../web/js/hand_check.js';

const GAME = { seats: 8, sb: 2, bb: 5, stack: 1000 };
const [UTG, UTG1, LJ, HJ, CO, BTN, SB, BB] = [0, 1, 2, 3, 4, 5, 6, 7];
const turnOf = d => play(d).turn;

// ----- the hand of the mock-up: HJ opens to $20, the user calls on the button -----
let d = { ...newDraft(GAME, BTN), cards: ['Ah', 'Jh'] };
assert.equal(turnOf(d), UTG);
assert.equal(missing(newDraft(GAME)), 'Pick your seat first.');
d = skipTo(d, HJ);
assert.equal(turnOf(d), HJ);
assert.equal(d.events.length, 3);
{
  const c = choices(d);
  assert.deepEqual([c.fold, c.check, c.call, c.minTo, c.maxTo], [true, false, 5, 10, 1000]);
  assert.deepEqual(c.sizes.map(x => x.to), [15, 20, 25]);
}
d = act(d, 'raise', 20);
assert.equal(turnOf(d), CO);
assert.equal(canSkipTo(d, HJ), false);
assert.equal(canSkipTo(d, BB), false);   // the user sits between: it stops with them
assert.equal(turnOf(skipTo(d, BB)), BTN);
d = act(d, 'fold');
assert.equal(ready(d), false);
assert.match(missing(d), /your move/);
d = act(d, 'call');
assert.equal(ready(d), true);
d = restFold(d);
{
  const s = play(d);
  assert.deepEqual([s.need, s.pot, s.turn, s.over], ['flop', 47, -1, null]);
  assert.deepEqual([s.stacks[BTN], s.stacks[SB], s.stacks[BB]], [980, 998, 995]);
}
d = deal(d, ['Jc', '7h', '2s']);
assert.equal(turnOf(d), HJ);
assert.deepEqual(choices(d).sizes.map(x => x.to), [15, 25, 35, 45]);
d = act(d, 'bet', 25);
{
  const c = choices(d);
  assert.deepEqual([c.call, c.minTo, c.pot], [25, 50, 72]);
  assert.deepEqual(c.sizes.map(x => x.to), [65, 75, 100]);
}
d = act(d, 'call');
assert.equal(play(d).pot, 97);
assert.equal(play(d).need, 'turn');
assert.deepEqual([...usedCards(d)].sort(), ['2s', '7h', 'Ah', 'Jc', 'Jh']);
assert.deepEqual(story(d).map(g => g.steps.map(x => storyWords(x, v => moneyText(v, '$', 5)))), [
  ['UTG to LJ fold', 'HJ raises to $20', 'CO folds', 'you call $20', 'SB, BB fold'], ['HJ bets $25', 'you call $25'], []]);

// what My Hands makes of it
{
  const h = toHand(d, { id: 'live-1', date: '2026-12-22 09:00' });
  assert.equal(h.bb, 5);
  assert.deepEqual(h.posts, [0, 0, 0, 0, 0, 0, 0.4, 1]);
  assert.equal(preWords(h), "Called HJ's open");
  assert.deepEqual(timeline(h).map(e => [e.street, e.text]), [['pre', 'Call 4'], [0, 'Call 5']]);
  assert.equal(atTheFlop(h).pot, 9.4);
  const f = replayFrames(h);
  assert.equal(f.at(-1).pot + f.at(-1).put.reduce((a, b) => a + b, 0), 19.4);
  const job = flopJob(h, { range_oop: 'AA', range_ip: 'KK' });
  assert.equal(job.spot.starting_pot, 9.4);
  assert.equal(job.hero, 1);
  // and back again
  const back = draftOf(h);
  assert.deepEqual(back.events, d.events);
  assert.deepEqual([back.game.seats, back.game.sb, back.game.bb, back.game.stack, back.hero], [8, 2, 5, 1000, BTN]);
}

// ----- a step changed later keeps what still fits -----
{
  const at = d.events.findIndex(e => e.a === 'raise');
  const more = act(d, 'raise', 25, at);
  assert.equal(more.events.length, d.events.length);          // the call follows the new size
  assert.equal(play(more).pot, 25 + 25 + 7 + 50);
  const limp = act(d, 'call', null, at);                       // no raise: the blinds may still fold, the flop bet stands
  assert.equal(play(limp).bad, false);
  assert.equal(play(limp).steps.pre.filter(x => x.a === 'raise').length, 0);
  const out = act(d, 'fold', null, at);                        // HJ folded: the flop bet cannot be theirs
  assert.ok(out.events.length < d.events.length);
  assert.equal(play(out).bad, false);
  const card = d.events.findIndex(e => e.k === 'cards');
  assert.deepEqual(play(deal(d, ['Js', '7d', '2c'], card)).board, ['Js', '7d', '2c']);
  assert.ok(!usedCards(d, card).has('Jc'));
}
// an action that is not allowed leaves the hand as it was
assert.equal(act(d, 'check'), d);
assert.equal(act(newDraft(GAME, 0), 'check').events.length, 0);
assert.equal(act(newDraft(GAME, 0), 'raise', 4).events.length, 0);
assert.equal(deal(newDraft(GAME, 0), ['Ah', 'Kh', 'Qh']).events.length, 0);

// ----- all-in for less, side pots, what comes back -----
{
  let h = setStack({ ...newDraft({ seats: 3, sb: 1, bb: 2, stack: 200 }, 0), cards: ['As', 'Ks'] }, 1, 50);
  h = act(h, 'raise', 80);                                     // BTN
  h = act(h, 'call');                                          // SB is all-in for 50
  assert.equal(play(h).step.allin, true);
  assert.equal(play(h).step.to, 50);
  h = act(h, 'call');                                          // BB calls 80
  let s = play(h);
  assert.deepEqual([s.pot, s.need], [210, 'flop']);
  h = deal(h, ['2c', '3c', '4c']);
  assert.equal(turnOf(h), 2);                                  // the small blind has nothing left to bet
  h = act(act(h, 'bet', 120), 'call');
  s = play(h);
  assert.deepEqual([s.need, s.pot, s.turn], ['turn', 450, -1]);
  h = deal(deal(h, ['9d']), ['9h']);                           // nobody can act: straight to the end
  assert.equal(play(h).over, 'showdown');
  // the short stack wins the main pot, the button the side pot
  const won = w => toHand({ ...h, win: w }, { id: 'x' }).end?.won;
  assert.deepEqual(won([1, 0]), { 0: (75 + 300) / 2, 1: 37.5 });
  assert.deepEqual(won([0]), { 0: 225 });
  assert.equal(won([1]), undefined);                           // who took the side pot was not said
}
{
  // a shove bigger than the caller: the rest comes back
  let h = setStack({ ...newDraft({ seats: 2, sb: 1, bb: 2, stack: 100 }, 0), cards: ['As', 'Ks'] }, 1, 30);
  assert.equal(turnOf(h), 0);
  h = act(h, 'raise', 100);
  h = act(h, 'call');
  const s = play(h);
  assert.deepEqual([s.pot, s.stacks[0], s.stacks[1], s.need], [60, 70, 0, 'flop']);
  const j = toHand({ ...deal(deal(deal(h, ['2c', '3c', '4c']), ['9d']), ['9h']), win: [0], shown: { 1: ['Qd', 'Qc'] } }, { id: 'y' });
  assert.deepEqual(j.end, { won: { 0: 30 }, shown: { 0: ['As', 'Ks'], 1: ['Qd', 'Qc'] } });
  assert.equal(handNet(j), 15);
}
// everyone folds: the pot is won without a word; folding costs what was put in
{
  let h = { ...newDraft(GAME, HJ), cards: ['As', 'Ks'] };
  h = restFold(act(skipTo(h, HJ), 'raise', 20));
  assert.equal(play(h).over, 'fold');
  assert.equal(choices(h), null);
  assert.equal(handNet(toHand(h)), 1.4);
  let f = { ...newDraft(GAME, HJ), cards: ['As', 'Ks'] };
  f = act(act(act(skipTo(f, HJ), 'raise', 20), 'raise', 70), 'fold');
  f = act(act(f, 'fold'), 'fold');                             // the blinds
  assert.equal(turnOf(f), HJ);
  f = act(f, 'fold');
  assert.equal(handNet(toHand(f)), -4);
}
// the big blind has its option after limps, and heads-up the small blind starts
{
  let h = newDraft({ seats: 3, sb: 1, bb: 2, stack: 200 }, 0);
  h = act(act(h, 'call'), 'call');
  assert.equal(turnOf(h), 2);
  assert.equal(choices(h).check, true);
  h = act(h, 'check');
  assert.equal(play(h).need, 'flop');
  h = deal(h, ['2c', '3c', '4c']);
  assert.equal(turnOf(h), 1);
  assert.equal(turnOf(skipTo(setHero(h, 2), 0) || h), 2);      // stops at the user
}

// ----- straddles -----
{
  const g = { seats: 6, sb: 2, bb: 5, stack: 1000, straddle: 'utg', straddleTo: 10 };
  let h = { ...newDraft(g, 3), cards: ['As', 'Ks'] };
  assert.equal(turnOf(h), 1);
  assert.equal(choices(h).call, 10);
  h = act(restFold(act(skipTo(h, 3), 'raise', 40)), 'fold') || h;
  const hand = toHand(act(skipTo({ ...newDraft(g, 3), cards: ['As', 'Ks'] }, 3), 'raise', 40), { id: 'z' });
  assert.deepEqual(hand.straddle, { seat: 0, to: 2 });
  const table = { positions: ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], posts: [0, 0, 0, 0, 0.5, 1], ante: 0 };
  assert.match(gameFit(hand, table).why, /the game has none/);
  assert.equal(gameFit(hand, { ...table, utg_straddle: true, posts: [2, 0, 0, 0, 0.5, 1] }).ok, true);
  assert.match(gameFit(hand, { ...table, straddle: { seats: [3] }, posts: [0, 0, 0, 2, 0.5, 1] }).why, /another one/);
  assert.match(gameFit(hand, { ...table, utg_straddle: true, posts: [4, 0, 0, 0, 0.5, 1] }).why, /the straddle was 2 bb/);
  const { straddle, ...plain } = hand;
  assert.match(gameFit({ ...plain, posts: [0, 0, 0, 0, 0.4, 1] }, { ...table, utg_straddle: true, posts: [2, 0, 0, 0, 0.5, 1] }).why, /the hand had none/);
  assert.equal(draftOf(hand).game.straddle, 'utg');
  // the button's: the small blind acts first
  assert.equal(turnOf(newDraft({ ...g, straddle: 'btn' }, 3)), 4);
}

// ----- the game, the next hand, what is kept -----
assert.deepEqual(readGame({}), FIRST_GAME.stack === 1000 ? { ...FIRST_GAME, sb: 2.5, stack: 500 } : null);
assert.equal(readGame({ seats: 40, bb: 5 }).seats, 9);
assert.equal(nextDraft(newDraft(GAME, BTN)).hero, CO);
assert.equal(nextDraft(newDraft(GAME, UTG)).hero, BB);
{
  const six = setGame(d, { seats: 6 });
  assert.deepEqual([six.hero, six.events.length, six.cards.length], [3, 0, 2]);   // still the button
  const deep = setGame(d, { stack: 2000 });
  assert.equal(deep.events.length, d.events.length);
  assert.equal(stackOf(deep, HJ), 2000);
  // a stack too short for the bet that was typed: the bet is all of it
  const short = setStack(d, HJ, 40);
  assert.deepEqual([play(short).steps.flop[0].to, play(short).steps.flop[0].allin], [20, true]);
}
assert.deepEqual(readDraft(JSON.stringify(d)), refitted(d));
function refitted(x) { return { ...x }; }
assert.equal(readDraft('nonsense'), null);
assert.equal(readAmount('$1,250'), 1250);
assert.ok(Number.isNaN(readAmount('abc')));
assert.equal(moneyText(1250, '$', 5), '$1,250');
assert.equal(moneyText(2.5, '$', 5), '$2.50');
assert.equal(moneyText(62.5, 'bb', 5), '12.5');

console.log('live hand: ok');
