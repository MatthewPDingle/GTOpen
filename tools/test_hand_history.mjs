// My Hands, the reader (web/js/hand_history.js): a site's text to plain hands.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { amount, readCard, splitHands, readHand, readHistory, stakesLabel } from '../web/js/hand_history.js';

assert.equal(amount('$1,250.50'), 1250.5);
assert.equal(amount('₮0.25'), 0.25);
assert.equal(amount('(100'), 100);
assert.ok(Number.isNaN(amount('all')));
assert.equal(readCard('ah'), 'Ah');
assert.equal(readCard('10d'), 'Td');
assert.equal(readCard('1x'), null);
assert.equal(stakesLabel(1), 'NL100');
assert.equal(stakesLabel(0.25), 'NL25');

const text = readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8');
assert.equal(splitHands(text).length, 5);
// Windows line ends and a byte order mark read the same
assert.equal(splitHands('﻿' + text.replace(/\n/g, '\r\n')).length, 5);
const { hands, skipped } = readHistory(text);
assert.equal(skipped, 0);
assert.equal(hands.length, 5);
const [river, turn, fold, limped, tourney] = hands;

// ----- hand 1: big blind against the button, folded on the river -----
assert.equal(river.id, '9001');
assert.equal(river.date, '2026-12-06 20:15:01');
assert.equal(river.odd, null);
assert.equal(river.bb, 1);
assert.equal(river.n, 6);
// seats in the order they act before the flop: the big blind is last
assert.deepEqual(river.seats.map(s => s.pos), ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
assert.deepEqual(river.seats.map(s => s.stack), [100, 131.5, 100, 250, 98, 104]);
assert.equal(river.hero, 5);
assert.deepEqual(river.cards, ['As', 'Qd']);
assert.deepEqual(river.posts, [0, 0, 0, 0, 0.5, 1]);
assert.deepEqual(river.pre, [
  { p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' },
  { p: 3, a: 'raise', to: 2.5 }, { p: 4, a: 'fold' }, { p: 5, a: 'call', to: 2.5 },
]);
assert.deepEqual(river.flop, [{ p: 5, a: 'check' }, { p: 3, a: 'bet', to: 1.8 }, { p: 5, a: 'call', to: 1.8 }]);
assert.deepEqual(river.river, [{ p: 5, a: 'check' }, { p: 3, a: 'bet', to: 17 }, { p: 5, a: 'fold' }]);
assert.deepEqual(river.board, ['Qh', '8s', '4d', '2c', 'Ks']);
// nobody's name is kept
assert.ok(!JSON.stringify(river).includes('villain'));
assert.ok(!JSON.stringify(river).includes('Hero'));

// ----- hand 2: a raise on the turn, an all-in on the river -----
assert.deepEqual(turn.seats.map(s => s.pos), ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB']);
assert.equal(turn.hero, 4);
assert.deepEqual(turn.turn, [{ p: 4, a: 'bet', to: 4 }, { p: 2, a: 'raise', to: 13 }, { p: 4, a: 'call', to: 13 }]);
assert.deepEqual(turn.river[1], { p: 2, a: 'bet', to: 60, allin: true });
// the small blind's call is counted from what it had already posted
assert.deepEqual(turn.pre.find(s => s.p === 4), { p: 4, a: 'call', to: 2.5 });

// ----- hand 3: five players, folded on the button -----
assert.equal(fold.n, 5);
assert.deepEqual(fold.seats.map(s => s.pos), positionsOf(5));
assert.equal(fold.seats[fold.hero].pos, 'BTN');
assert.equal(fold.board.length, 0);
assert.equal(fold.odd, null);

// ----- hand 4: a limped pot, five to the flop -----
assert.equal(limped.odd, null);
assert.equal(limped.pre.filter(s => s.a === 'call').length, 4);
assert.equal(limped.pre.at(-1).a, 'check');
assert.equal(limped.flop.length, 7);

// ----- hand 5: a tournament hand is listed but not checked -----
assert.equal(tourney.odd, 'a tournament hand');
assert.equal(tourney.n, 3);

// ----- things a hand cannot be checked with -----
const lines = splitHands(text)[0];
assert.equal(readHand([...lines.slice(0, 9), 'villain_a: posts straddle $2', ...lines.slice(9)]).odd, 'a straddle');
assert.equal(readHand([...lines.slice(0, 9), 'villain_a: posts big blind $1', ...lines.slice(9)]).odd, 'an extra blind was posted');
assert.equal(readHand(lines.filter(l => !l.startsWith('Dealt to'))).odd, 'your cards are not in the hand');
assert.equal(readHand(lines.map(l => l.replace('*** FLOP *** [Qh 8s 4d]', '*** FIRST FLOP *** [Qh 8s 4d]'))).odd, 'the board was run more than once');
assert.equal(readHand(lines.map(l => l.replace("Hold'em No Limit", 'Omaha Pot Limit'))).odd, 'not no-limit hold’em');
assert.equal(readHand(['PokerStars Hand #1: Hold\'em No Limit ($1/$2)']).odd, 'no cards were dealt');
// an ante is read per seat, in big blinds
const anted = readHand([...lines.slice(0, 8), ...['villain_a', 'villain_b', 'villain_c', 'villain_d', 'villain_e', 'Hero'].map(n => `${n}: posts the ante $0.10`), ...lines.slice(8)]);
assert.equal(anted.odd, null);
assert.equal(anted.ante, 0.1);
// a name with a colon in it still speaks
const colon = readHand(lines.map(l => l.replaceAll('villain_d', 'd: the great')));
assert.deepEqual(colon.pre[3], { p: 3, a: 'raise', to: 2.5 });
// other currencies and no currency at all
const tether = readHand(lines.map(l => l.replaceAll('$', '₮')));
assert.deepEqual(tether.flop, river.flop);
const bare = readHand(lines.map(l => l.replaceAll('$', '').replace(' USD', '')));
assert.deepEqual(bare.river, river.river);
// heads-up: the button is the small blind and acts first before the flop
const hu = readHand([
  "PokerStars Hand #7: Hold'em No Limit ($1/$2) - 2026/12/01 10:00:00",
  "Table 'HU' 2-max Seat #1 is the button",
  'Seat 1: Hero ($200 in chips)', 'Seat 2: v ($200 in chips)',
  'Hero: posts small blind $1', 'v: posts big blind $2',
  '*** HOLE CARDS ***', 'Dealt to Hero [Ah Ad]', 'Hero: raises $3 to $5', 'v: folds',
]);
assert.equal(hu.odd, null);
assert.deepEqual(hu.seats.map(s => s.pos), ['SB', 'BB']);
assert.equal(hu.hero, 0);
assert.deepEqual(hu.pre[0], { p: 0, a: 'raise', to: 2.5 });

// the text CoinPoker's histories arrive in: the site's name twice, an ante from
// every seat, and an all-in raise written without its total
const ante = readHand([
  "PokerStars PokerStars Hand #124: Hold'em No Limit ($0.50/$1.00 USD) - 2025/08/01 01:00:00 ET",
  "Table 'COIP123' 7-max Seat #3 is the button",
  'Seat 1: P1 ($100 in chips)', 'Seat 2: Hero ($80 in chips)', 'Seat 3: P3 ($100 in chips)',
  'P1: posts the ante $0.10', 'Hero: posts the ante $0.10', 'P3: posts the ante $0.10',
  'P1: posts small blind $0.50', 'Hero: posts big blind $1',
  '*** HOLE CARDS ***', 'Dealt to Hero [Kh Kd]', 'P3: raises $2 to $3', 'P1: folds',
  'Hero: raises $78.90 and is all-in', 'P3: folds', 'Uncalled bet ($76.90) returned to Hero',
]);
assert.equal(ante.odd, null);
assert.equal(ante.id, '124');
assert.equal(ante.ante, 0.1);
assert.deepEqual(ante.seats.map(s => s.pos), ['BTN', 'SB', 'BB']);
assert.deepEqual(ante.pre[2], { p: 2, a: 'raise', to: 79.9, allin: true });

// text that is not a hand history at all
assert.deepEqual(readHistory('hello\nworld'), { hands: [], skipped: 0 });

function positionsOf(n) { return { 5: ['HJ', 'CO', 'BTN', 'SB', 'BB'] }[n]; }
console.log('hand history reader: ok');
