// My Hands, the reader (web/js/hand_history.js): a site's text to plain hands.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { amount, readCard, splitHands, readHand, readHistory, stakesLabel, sessionLabel, gameOf, usualBb } from '../web/js/hand_history.js';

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
assert.deepEqual(readHistory(text).left, { bomb: 0, other: 0 });
const [river, turn, fold, limped, tourney] = hands;

// ----- hand 1: big blind against the button, folded on the river -----
assert.equal(river.id, '9001');
assert.equal(river.date, '2026-12-06 20:15:01');
// PokerStars writes the hours before ten with one digit
assert.equal(readHistory(text.replace('20:15:01', '4:05:09')).hands[0].date, '2026-12-06 04:05:09');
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

// ----- hand 5: a tournament hand reads like any other, and says it is one -----
assert.equal(tourney.odd, null);
assert.equal(tourney.tour, '77');
assert.equal(river.tour, undefined);
assert.equal(tourney.n, 3);

// ----- a file of tournament hands -----
{
  const file = readFileSync(new URL('./fixtures/hands_tournament.txt', import.meta.url), 'utf8');
  const read = readHistory(file);
  assert.equal(read.skipped, 0);
  const [full, gg, ko, hunters] = read.hands;
  // a player who sits out is dealt in, posts and folds: six players, not five
  assert.equal(full.odd, null);
  assert.equal(full.tour, '345');
  assert.equal(full.n, 6);
  assert.equal(full.bb, 100);
  assert.equal(full.ante, 0.12);
  assert.deepEqual(full.seats.map(s => s.stack), [20.12, 25.12, 19.12, 21.12, 8.12, 22.62]);
  assert.equal(full.seats[full.hero].pos, 'BTN');
  assert.equal(full.river.at(-1).a, 'call');
  // the other way of writing a level: "Level12(1,250/2,500)"
  assert.equal(gg.odd, null);
  assert.equal(gg.bb, 2500);
  assert.equal(gg.ante, 0.12);
  assert.equal(gg.seats[gg.hero].stack, 12.12);
  // a knockout says so: by its seat lines, its buy-in or its name. The bounties
  // are kept in starting bounties, in the order the players act
  for (const h of [ko, hunters]) {
    assert.equal(h.odd, null);
    assert.equal(h.ko, 'ko');
    assert.equal(h.n, 3);
    assert.equal(h.cards.length, 2);
  }
  assert.deepEqual(ko.seats.map(s => s.pos), ['BTN', 'SB', 'BB']);
  assert.deepEqual(ko.heads, [1, 1, 1.5]);
  // GGPoker writes no bounties at all, and a file without the buy-in's three
  // parts does not say what they started at
  assert.equal(hunters.heads, undefined);
  const seatsOnly = readHistory(file.replace('$4.60+$4.60+$0.80', '$9.20+$0.80')).hands[2];
  assert.equal(seatsOnly.ko, 'ko');
  assert.equal(seatsOnly.heads, undefined);
  const buyInOnly = readHistory(file.replace(/, \$[\d.]+ bounty/g, '')).hands[2];
  assert.equal(buyInOnly.ko, 'ko');
  assert.equal(buyInOnly.heads, undefined);
  assert.equal(readHistory(file.replace('Bounty Hunters', 'Mystery Bounty')).hands[3].ko, 'mystery');
  // big buy-ins: a comma is not a decimal point, and whole dollars have none
  const high = readHistory(file.replace('$4.60+$4.60+$0.80', '$1,000+$1,000+$100').replace('$6.90 bounty', '$2,250.50 bounty').replaceAll('$4.60 bounty', '$1,000 bounty')).hands[2];
  assert.deepEqual(high.heads, [1, 1, 2.2505]);
  assert.equal(full.ko, undefined);
  assert.equal(full.heads, undefined);
  // in a cash game a player who sits out is not in the hand
  const cash = readHistory(file.replace(/Tournament #345, \S+ USD /, '').replace('Level IV (50/100)', '(50/100)')).hands[0];
  assert.equal(cash.tour, undefined);
  assert.equal(cash.n, 5);
  // what a session of them is called
  assert.equal(sessionLabel(read.hands), 'Tournaments');
  assert.equal(sessionLabel([full]), 'Tournament');
  assert.equal(sessionLabel([river, turn, full]), 'NL100');
}

// ----- things a hand cannot be checked with -----
const lines = splitHands(text)[0];
assert.equal(readHand([...lines.slice(0, 9), 'villain_a: posts straddle $2', ...lines.slice(9)]).odd, 'a straddle');
assert.equal(readHand([...lines.slice(0, 9), 'villain_a: posts big blind $1', ...lines.slice(9)]).odd, 'an extra blind was posted');
assert.equal(readHand(lines.filter(l => !l.startsWith('Dealt to'))).odd, 'your cards are not in the hand');
// a hand run twice names its streets "FIRST FLOP": the first board is read
assert.deepEqual(readHand(lines.map(l => l.replace('*** FLOP *** [Qh 8s 4d]', '*** FIRST FLOP *** [Qh 8s 4d]'))), river);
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

// a big blind who is all-in with less than the blind: the others call the whole of it
const little = readHand([
  "PokerStars Hand #8: Tournament #9, $5+$0.50 USD Hold'em No Limit - Level V (50/100) - 2026/12/01 10:00:00 ET",
  "Table '9 1' 6-max Seat #1 is the button",
  'Seat 1: Hero (1000 in chips)', 'Seat 2: v (2000 in chips)', 'Seat 3: w (40 in chips)',
  'v: posts small blind 50', 'w: posts big blind 40 and is all-in',
  '*** HOLE CARDS ***', 'Dealt to Hero [Ah Kd]', 'Hero: calls 100', 'v: calls 50',
]);
assert.equal(little.odd, 'the big blind was short');
assert.deepEqual(little.posts, [0, 0.5, 0.4]);
assert.deepEqual(little.pre, [{ p: 0, a: 'call', to: 1 }, { p: 1, a: 'call', to: 1 }]);

// ----- CoinPoker's own export (tools/fixtures/hands_coinpoker.txt, made-up hands) -----
assert.equal(gameOf('CoinPoker Hand #1: NLH (₮0.05/₮0.10) 2026/05/02 19:00:10 ACST'), 'holdem');
assert.equal(gameOf('CoinPoker Hand #1: NLH BombPot (₮0.05/₮0.10/₮0.30) 2026/05/02 19:00:10 ACST'), 'bomb');
assert.equal(gameOf('CoinPoker Hand #1: PLO 4 (₮0.01/₮0.02) 2026/05/02 19:00:10 ACST'), 'other');
assert.equal(gameOf("PokerStars Hand #1: Hold'em No Limit ($1/$2)"), 'holdem');
{
  const coin = readHistory(readFileSync(new URL('./fixtures/hands_coinpoker.txt', import.meta.url), 'utf8'));
  // the bomb pot and the Omaha hand are counted and left out; nothing is unreadable
  assert.deepEqual(coin.left, { bomb: 1, other: 1 });
  assert.equal(coin.skipped, 0);
  const [hu, extra, shove, twice, straddle, anted, even, splash, short, river, mucked] = coin.hands;
  assert.equal(coin.hands.length, 11);
  assert.equal(usualBb(coin.hands), 0.1);

  // "NLH" is no-limit hold'em; "RETURN" and "Dealt to <player>" without cards are passed over
  assert.equal(hu.odd, null);
  assert.equal(hu.id, '5001');
  assert.equal(hu.date, '2026-05-02 19:00:10');
  assert.equal(hu.bb, 0.1);
  assert.deepEqual(hu.seats, [{ pos: 'SB', stack: 80 }, { pos: 'BB', stack: 100 }]);
  assert.deepEqual(hu.cards, ['8s', '3d']);
  assert.deepEqual(hu.pre, [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'fold' }]);
  assert.ok(!JSON.stringify(coin.hands).includes('aa11bb22'));

  // "posts auto big blind": an extra blind, with its amount (seat lines out of order)
  assert.equal(extra.odd, 'an extra blind was posted');
  assert.deepEqual(extra.posts, [0, 0, 1, 0, 0.5, 1]);
  assert.equal(extra.seats[extra.hero].pos, 'CO');
  assert.deepEqual(extra.pre[2], { p: 2, a: 'check' });

  // "ALLIN <chips added>" before the flop is a raise to everything
  assert.equal(shove.odd, null);
  assert.deepEqual(shove.pre, [
    { p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'raise', to: 125, allin: true }, { p: 2, a: 'fold' }, { p: 0, a: 'fold' },
  ]);

  // run two times: the first board, an all-in raise and an all-in call on the flop
  assert.equal(twice.odd, null);
  assert.deepEqual(twice.flop, [
    { p: 1, a: 'bet', to: 5 }, { p: 0, a: 'raise', to: 16 },
    { p: 1, a: 'raise', to: 52, allin: true }, { p: 0, a: 'call', to: 52, allin: true },
  ]);
  assert.deepEqual(twice.board, ['Qd', '7h', '2h', '9c', '3s']);
  // an all-in into nothing is a bet
  const lead = readHand(splitHands(readFileSync(new URL('./fixtures/hands_coinpoker.txt', import.meta.url), 'utf8'))[3]
    .filter(l => !/bets ₮0\.50|raises ₮1\.10|Hero: ALLIN/.test(l)));
  assert.deepEqual(lead.flop, [{ p: 1, a: 'bet', to: 47, allin: true }]);

  // "STRADDLE" comes after the cards: it is a blind, and the hand is not checked
  assert.equal(straddle.odd, 'a straddle');
  assert.deepEqual(straddle.posts, [2, 0, 0.5, 1]);
  assert.deepEqual(straddle.pre, [{ p: 1, a: 'raise', to: 6 }, { p: 2, a: 'fold' }, { p: 3, a: 'fold' }, { p: 0, a: 'call', to: 6 }]);

  // three stakes: the third is the ante
  assert.equal(anted.odd, null);
  assert.equal(anted.bb, 0.5);
  assert.equal(anted.ante, 0.16);
  assert.deepEqual(anted.turn, [{ p: 1, a: 'check' }, { p: 0, a: 'bet', to: 2 }, { p: 1, a: 'fold' }]);

  // small blind = big blind = ante: the small blind may check
  assert.equal(even.odd, null);
  assert.equal(even.ante, 1);
  assert.deepEqual(even.posts, [0, 0, 0, 1, 1]);
  assert.deepEqual(even.pre[3], { p: 3, a: 'check' });

  // a splash pot has money in it that no seat paid
  assert.equal(splash.odd, 'a splash pot');
  assert.deepEqual(splash.pre.at(-1), { p: 1, a: 'call', to: 45 });

  // a blind posted all-in
  assert.equal(short.odd, null);
  assert.deepEqual(short.posts, [0, 0, 0.5, 1]);
  assert.equal(short.board.length, 5);

  // ----- how a hand ended: the shown cards, who took the pot -----
  // won without a showdown: the pot, in big blinds, and nobody's cards
  assert.deepEqual(hu.end, { won: { 0: 2 } });
  assert.deepEqual(straddle.end, { won: { 1: 12.8 } });
  // a river bet called: both hands are turned over, the file's words for them kept
  assert.equal(river.odd, null);
  assert.deepEqual(river.end, {
    won: { 2: 59.2 },
    shown: { 1: ['2s', '2d'], 2: ['Ah', '7h'] },
    rank: { 1: 'One Pair', 2: 'Straight' },
  });
  // a hand that is mucked is not shown; the user's own cards are known anyway
  assert.deepEqual(mucked.end, { won: { 3: 57 }, shown: { 3: ['Qd', 'Tc'] }, rank: { 3: 'Full House' } });
  // run two times: `won` is the total, `runs` has each board with its winner
  assert.deepEqual(twice.end.won, { 0: 57, 1: 57 });
  assert.deepEqual(twice.end.shown, { 0: ['Kh', 'Qh'], 1: ['Qs', 'Qc'] });
  assert.deepEqual(twice.end.runs, [
    { board: ['Qd', '7h', '2h', '9c', '3s'], won: { 1: 57 }, rank: { 0: 'One Pair', 1: 'Three Of A Kind' } },
    { board: ['Qd', '7h', '2h', 'Ah', '5d'], won: { 0: 57 }, rank: { 0: 'Flush', 1: 'Three Of A Kind' } },
  ]);
  // the second board changes nothing of what was read before it
  assert.deepEqual(twice.board, ['Qd', '7h', '2h', '9c', '3s']);
  // a cash-out is not money from the pot
  assert.deepEqual(splash.end.won, { 1: 108.5 });
  assert.deepEqual(splash.end.out, { 3: 25 });
  assert.deepEqual(Object.keys(splash.end.shown), ['1', '3']);
  // nobody's name gets into the ending
  assert.ok(!/[a-f]\d[a-f]\d/.test(JSON.stringify(coin.hands.map(h => h.end))));
  // PokerStars text: "collected ... from pot" right after the last fold, no showdown
  assert.deepEqual(readHistory(text).hands[0].end, { won: { 3: 21.65 } });
  // a file that says nothing of the ending gives no `end`
  assert.equal(readHistory(text).hands[1].end, null);

  // read on their own, the other games say what they are
  const blocks = splitHands(readFileSync(new URL('./fixtures/hands_coinpoker.txt', import.meta.url), 'utf8'));
  assert.equal(readHand(blocks[9]).odd, 'a bomb pot');
  assert.equal(readHand(blocks[10]).odd, 'not no-limit hold’em');
}

// text that is not a hand history at all
assert.deepEqual(readHistory('hello\nworld'), { hands: [], skipped: 0, left: { bomb: 0, other: 0 } });

// ----- European decimals, site prefixes with digits/dots, taker prefix collision -----
assert.equal(amount('€1,50'), 1.5);
assert.equal(amount('€0,5'), 0.5);
assert.equal(amount('€1.250,50'), 1250.5);
assert.equal(amount('€1.000.000,50'), 1000000.5);
assert.equal(amount('20,300'), 20300);
assert.equal(amount('1,000,000'), 1000000);
{
  const euro = readHistory([
    "888poker Hand #7788: Hold'em No Limit (€0,50/€1,00 EUR) - 2026/12/01 12:00:00",
    "Table 'Madrid' 2-max Seat #1 is the button",
    'Seat 1: Hero (€100,50 in chips)', 'Seat 2: Vill (€1.250,50 in chips)',
    'Hero: posts small blind €0,50', 'Vill: posts big blind €1,00',
    '*** HOLE CARDS ***', 'Dealt to Hero [Ah Ad]',
    'Hero: raises €1,50 to €2,50', 'Vill: folds',
    'Hero collected €2,00 from pot',
  ].join('\n')).hands[0];
  assert.equal(euro.id, '7788');
  assert.equal(euro.odd, null);
  assert.equal(euro.bb, 1);
  assert.deepEqual(euro.seats.map(s => s.stack), [100.5, 1250.5]);
  assert.deepEqual(euro.pre[0], { p: 0, a: 'raise', to: 2.5 });
  assert.deepEqual(euro.end, { won: { 0: 2 } });
  assert.equal(splitHands("PokerStars.es Hand #42: Hold'em No Limit (€0,50/€1,00)").length, 1);
}
{
  // seated player "d" must not swallow "d: the great collected $5 from pot"
  const col = readHand([
    "PokerStars Hand #88: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/01 12:00:00",
    "Table 'T' 3-max Seat #1 is the button",
    'Seat 1: d: the great ($100 in chips)', 'Seat 2: d ($100 in chips)', 'Seat 3: Hero ($100 in chips)',
    'd: posts small blind $0.50', 'Hero: posts big blind $1',
    '*** HOLE CARDS ***', 'Dealt to Hero [Kh Qd]',
    'd: the great: raises $2 to $3', 'd: folds', 'Hero: folds',
    'd: the great collected $2.50 from pot',
  ]);
  assert.equal(col.odd, null);
  assert.deepEqual(col.end, { won: { 0: 2.5 } });
}

// ----- non-uniform antes (BB-ante), dead SB + live BB, short all-in BB -----
{
  // uniform antes leave `antes` unset
  assert.equal(anted.antes, undefined);
  // BB-ante: only BB posts the ante
  const bba = readHand([
    "PokerStars Hand #91: Tournament #1, Hold'em No Limit - Level I (50/100)",
    "Table '1 1' 3-max Seat #1 is the button",
    'Seat 1: Hero (10000 in chips)', 'Seat 2: P2 (10000 in chips)', 'Seat 3: P3 (10000 in chips)',
    'P3: posts the ante 100',
    'P2: posts small blind 50', 'P3: posts big blind 100',
    '*** HOLE CARDS ***', 'Dealt to Hero [7c 2d]',
    'Hero: folds', 'P2: raises 200 to 250', 'P3: folds',
    'P2 collected 300 from pot',
  ]);
  assert.equal(bba.odd, 'not everyone paid the same ante');
  assert.equal(bba.ante, 1);
  assert.deepEqual(bba.antes, [0, 0, 1]);

  // returning player posts small & big blinds $1.50: $0.50 dead (ante), $1 live (blind)
  const dead = readHand([
    "PokerStars Hand #92: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/01 12:00:00",
    "Table 'T' 4-max Seat #2 is the button",
    'Seat 1: Hero ($100 in chips)', 'Seat 2: BTN ($100 in chips)',
    'Seat 3: SB ($100 in chips)', 'Seat 4: BB ($100 in chips)',
    'SB: posts small blind $0.50', 'BB: posts big blind $1.00',
    'Hero: posts small & big blinds $1.50',
    '*** HOLE CARDS ***', 'Dealt to Hero [As Kd]',
    'Hero: checks', 'BTN: raises $2 to $3', 'SB: folds', 'BB: folds', 'Hero: calls $2',
    'BTN collected $8.00 from pot',
  ]);
  assert.equal(dead.odd, 'an extra blind was posted');
  assert.deepEqual(dead.posts, [1, 0, 0.5, 1]);
  assert.deepEqual(dead.antes, [0.5, 0, 0, 0]);
  assert.deepEqual(dead.pre.at(-1), { p: 0, a: 'call', to: 3 });

  // dead blind alone goes into ante, not live blind
  const deadOnly = readHand([
    "PokerStars Hand #93: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/01 12:00:00",
    "Table 'T' 4-max Seat #2 is the button",
    'Seat 1: Hero ($100 in chips)', 'Seat 2: BTN ($100 in chips)',
    'Seat 3: SB ($100 in chips)', 'Seat 4: BB ($100 in chips)',
    'SB: posts small blind $0.50', 'BB: posts big blind $1.00',
    'Hero: posts dead blind $0.50',
    '*** HOLE CARDS ***', 'Dealt to Hero [As Kd]',
    'Hero: folds', 'BTN: folds', 'SB: folds',
    'BB collected $2.00 from pot',
  ]);
  assert.equal(deadOnly.odd, 'an extra blind was posted');
  assert.deepEqual(deadOnly.posts, [0, 0, 0.5, 1]);
  assert.deepEqual(deadOnly.antes, [0.5, 0, 0, 0]);

  // short all-in BB (< SB): preflop limp is still to 1 bb, not clamped to 0.5 bb
  const shortBb = readHand([
    "PokerStars Hand #94: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/01 12:00:00",
    "Table 'T' 3-max Seat #1 is the button",
    'Seat 1: Hero ($100 in chips)', 'Seat 2: SB ($100 in chips)', 'Seat 3: BB ($0.30 in chips)',
    'SB: posts small blind $0.50', 'BB: posts big blind $0.30 and is all-in',
    '*** HOLE CARDS ***', 'Dealt to Hero [Ah Kh]',
    'Hero: calls $1.00', 'SB: calls $0.50',
    'Hero collected $2.30 from pot',
  ]);
  assert.equal(shortBb.odd, 'the big blind was short');
  assert.deepEqual(shortBb.pre, [{ p: 0, a: 'call', to: 1 }, { p: 1, a: 'call', to: 1 }]);
}

function positionsOf(n) { return { 5: ['HJ', 'CO', 'BTN', 'SB', 'BB'] }[n]; }
console.log('hand history reader: ok');
