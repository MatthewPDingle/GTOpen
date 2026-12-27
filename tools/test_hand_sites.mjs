// My Hands, the site readers (web/js/hand_sites.js): the hands poker sites
// write in their own words. The files in tools/fixtures are made up, in each
// site's own format, and tell the same few hands: every one has to come out as
// the PokerStars-style text of it does, and that as worked out by hand here.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import { chipsOf, siteNumber, siteOf, textOf } from '../web/js/hand_sites.js';

const file = name => readFileSync(new URL(`./fixtures/${name}`, import.meta.url), 'utf8');
const one = text => { const { hands } = readHistory(text); assert.equal(hands.length, 1, `one hand in: ${text.slice(0, 80)}`); return hands[0]; };
const swap = (text, a, b) => { assert.ok(text.includes(a), `the text has: ${a}`); return text.replace(a, b); };

// ----- amounts the way each country writes them -----
for (const [text, x] of [
  ['$1,728.25', 1728.25], ['1.728,25 $', 1728.25], ['1\u00a0234,50\u00a0€', 1234.5], ['1\u202f234,50 €', 1234.5], ['1Â 234,50 €', 1234.5],
  ['0,05€', 0.05], ['$0.30 USD', 0.3], ['€0.50', 0.5], ['.25', 0.25], ['0.125', 0.125], ['0,125', 0.125],
  ['1,234', 1234], ['3.243 $', 3243], ['1,234,567', 1234567], ['900.00', 900], ['24.89.', 24.89], ['40', 40],
]) assert.equal(chipsOf(text), x, text);
assert.ok(Number.isNaN(chipsOf('all-in')));
assert.ok(Number.isNaN(chipsOf(undefined)));

// ----- the hands, worked out by hand (0.10/0.25, so an amount times four) -----
const seats = (pos, ...stacks) => pos.split(' ').map((p, i) => ({ pos: p, stack: stacks[i] }));
const f = p => ({ p, a: 'fold' }), x = p => ({ p, a: 'check' }), c = (p, to) => ({ p, a: 'call', to });
const b = (p, to) => ({ p, a: 'bet', to }), r = (p, to) => ({ p, a: 'raise', to }), all = step => ({ ...step, allin: true });
const PLAIN = { bb: 0.25, ante: 0, pre: [], flop: [], turn: [], river: [], odd: null };
const WANT = {
  // 40 against 12.60, all-in with the fifth bet: 27.40 comes back, 26.20 less 1.31 rake is won
  shove: {
    ...PLAIN, n: 6, seats: seats('UTG HJ CO BTN SB BB', 108.4, 100, 125.6, 160, 50.4, 101.4), hero: 3, cards: ['Qh', 'Qd'],
    posts: [0, 0, 0, 0, 0.4, 1], pre: [r(0, 3), f(1), f(2), r(3, 9), r(4, 22), f(5), f(0), all(r(3, 160)), all(c(4, 50.4))],
    board: ['Jh', '7c', '2d', 'Qs', '4h'],
    end: { won: { 3: 99.56 }, shown: { 3: ['Qh', 'Qd'], 4: ['Ks', 'Kd'] } },
  },
  // four limp in, the big blind checks and later check-raises: 4.20 comes back, 8.40 less 0.42 is won
  limped: {
    ...PLAIN, n: 6, seats: seats('UTG HJ CO BTN SB BB', 100, 100.4, 97.4, 104.4, 124.6, 210.6), hero: 5, cards: ['Th', '7h'],
    posts: [0, 0, 0, 0, 0.4, 1], pre: [f(0), c(1, 1), f(2), c(3, 1), c(4, 1), x(5)],
    flop: [x(4), b(5, 2), f(1), r(3, 6.4), f(4), c(5, 6.4)], turn: [x(5), b(3, 8.4), r(5, 25.2), f(3)],
    board: ['9s', '8c', '3d', 'Jh'], end: { won: { 5: 31.92 } },
  },
  // two players: the button is the small blind. 5.00 less 0.25 is won
  headsUp: {
    ...PLAIN, n: 2, seats: seats('SB BB', 200, 98.4), hero: 0, cards: ['Ad', '9d'],
    posts: [0.4, 1], pre: [r(0, 2.4), c(1, 2.4)],
    flop: [x(1), b(0, 1.6), c(1, 1.6)], turn: [x(1), x(0)], river: [b(1, 6), c(0, 6)],
    board: ['Kd', '7c', '2h', '7s', 'As'],
    end: { won: { 0: 19 }, shown: { 0: ['Ad', '9d'], 1: ['Kc', 'Qc'] } },
  },
  // 100/200, ante 25: three all-in, 5,980 in the main pot and 2,330 beside it
  tour: {
    ...PLAIN, bb: 200, n: 4, seats: seats('CO BTN SB BB', 9.925, 26.55, 15.75, 62.4), hero: 2, cards: ['Ah', 'Kd'], tour: '500123',
    ante: 0.125, posts: [0, 0, 0.5, 1], pre: [all(r(0, 9.8)), f(1), all(r(2, 15.625)), c(3, 15.625)],
    board: ['Ts', '6d', '2c', 'Kh', '3s'],
    end: { won: { 0: 29.9, 2: 11.65 }, shown: { 0: ['6h', '6s'], 2: ['Ah', 'Kd'], 3: ['Jc', 'Jd'] } },
  },
  // a player posts to come in: 0.60 less 0.03 is won
  posted: {
    ...PLAIN, n: 4, seats: seats('CO BTN SB BB', 40, 100, 120, 182), hero: 3, cards: ['8s', '8d'],
    posts: [1, 0, 0.4, 1], pre: [x(0), f(1), f(2), x(3)], flop: [b(3, 1.6), f(0)],
    board: ['Qc', '8h', '5s'], odd: 'an extra blind was posted', end: { won: { 3: 2.28 } },
  },
};
// the same with a dead small blind beside it: 0.70 less 0.04
WANT.dead = { ...WANT.posted, ante: 0.4, antes: [0.4, 0, 0, 0], posts: [1, 0, 0.4, 1], end: { won: { 3: 2.64 } } };
// 200/400, ante 50, a knockout whose bounties start at 2.50: 3.50 and 4 are on two heads
WANT.bounty = {
  ...PLAIN, bb: 400, n: 6, seats: seats('UTG HJ CO BTN SB BB', 29.85, 20.8375, 46.625, 23.55, 53.45, 38.1875), hero: 4, cards: ['Kc', 'Ks'],
  tour: '500177', ko: 'ko', heads: [1, 1, 1, 1.4, 1, 1.6],
  ante: 0.125, posts: [0, 0, 0, 0, 0.5, 1], pre: [f(0), f(1), f(2), r(3, 2.1), r(4, 8), f(5), all(r(3, 23.425)), c(4, 23.425)],
  board: ['Th', '8s', '4d', '2c', 'Jd'], end: { won: { 4: 48.6 }, shown: { 3: ['Ac', 'Td'], 4: ['Kc', 'Ks'] } },
};
// 15/30: the button is away, the small blind folds. What nobody called of the big blind comes back
WANT.away = {
  ...PLAIN, bb: 30, n: 3, seats: seats('BTN SB BB', 13.1667, 16.5, 20.3333), hero: 2, cards: ['7d', '4c'], tour: '500188',
  posts: [0, 0.5, 1], pre: [f(0), f(1)], board: [], end: { won: { 2: 1 } },
};

// what differs by file: the number, the clock, and the words for a hand shown
const facts = ({ id, date, end, ...hand }) => { const { rank, ...rest } = end || {}; return { ...hand, ...(end ? { end: rest } : {}) }; };
const DAY = ['20:14:05', '20:31:40', '21:02:19', '21:40:12', '22:05:57', '22:05:57', '22:31:08', '23:04:27'];
const FIVE = ['shove', 'limped', 'headsUp', 'tour', 'posted'], DEAD = [...FIVE.slice(0, 4), 'dead'];
const PLAYERS = ['Quiet Heron', 'Quiet', 'kettle_12', 'mossgarden', 'T. Rook', 'paperboat'];
const FILES = [
  ['hands_twins.txt', '2026-11-02', [...FIVE, 'dead', 'bounty', 'away'], '7001000', '', ['three of a kind, Queens', 'a pair of Kings']],
  ['hands_winamax.txt', '2026-11-02', FIVE, null, 'winamax', ['Trips of Queens', 'One pair: Kings']],
  ['hands_ignition.txt', '2026-11-02', FIVE, '470001000', 'ignition', ['Three of a kind', 'One pair']],
  ['hands_888.txt', '2026-11-02', DEAD, '69001000', '888', null],
  ['hands_party_old.txt', '2017-03-05', FIVE, '1520001000', 'party', ['three of a kind, Queens', 'a pair of Kings']],
  ['hands_party_new.txt', '2026-11-02', DEAD, null, 'party', ['three of a kind, queens', 'a pair of kings']],
  ['hands_acr_old.txt', '2017-03-05', FIVE, '71234000', 'acr', ['Three Of A Kind of Qs', 'One pair of Ks']],
  ['hands_acr_new.txt', '2026-11-02', DEAD, '189001000', 'acr', ['three of a kind, Set of Queens', 'a pair of Kings']],
  ['hands_ipoker_old.xml', '2016-11-02', ['shove', 'limped', 'headsUp', 'posted', 'tour'], '501001000', 'ipoker', null],
  ['hands_ipoker_new.xml', '2026-11-02', ['shove', 'limped', 'headsUp', 'dead'], '1267001000', 'ipoker', null],
  // (the newest hand first, and one of Omaha at the end)
  ['hands_betclic.txt', '2026-11-02', ['away', 'bounty', 'tour', 'headsUp', 'limped', 'shove'], null, 'betclic', ['three of a kind', 'pair']],
];
// a tournament's number where it is another than the twin's: ACR's old files have none
const TOUR = {
  'hands_acr_old.txt': { tour: '' },
  'hands_betclic.txt': { tour: '01M6EMZ4PKA4SN369X43RM8J3R', bounty: '01M6EPP2Q25YE642NZW9GTXVK1', away: '01M6F7YR74P4PZGQ9KMTHFYYWJ' },
};
for (const [name, day, kinds, number, site, rank] of FILES) {
  const read = readHistory(file(name));
  assert.deepEqual([read.skipped, read.left], [0, { bomb: 0, other: site === 'betclic' ? 1 : 0 }], name);
  assert.equal(read.hands.length, kinds.length, name);
  read.hands.forEach((hand, i) => {
    const kind = kinds[i], at = Object.keys(WANT).indexOf(kind), what = `${name}, ${kind}`;
    const tour = TOUR[name]?.[kind], want = tour == null ? WANT[kind] : { ...WANT[kind], tour };
    assert.deepEqual(facts(hand), want, what);
    assert.equal(hand.date, `${day} ${DAY[at]}`, what);
    if (number) assert.equal(siteNumber(hand.id), `${number}${name === 'hands_twins.txt' ? at + 1 : Math.min(at, 4) + 1}`, what);
    assert.ok(hand.id.startsWith(site && `${site}-`), what);
    assert.ok(!PLAYERS.some(who => JSON.stringify(hand).includes(who)), `${what}: nobody's name is kept`);
    if (kind === 'shove') assert.deepEqual(hand.end.rank, rank ? { 3: rank[0], 4: rank[1] } : undefined, what);
  });
}
assert.equal(readHistory(file('hands_winamax.txt')).hands[0].id, 'winamax-70021-1-1793650445');
assert.equal(readHistory(file('hands_party_new.txt')).hands[0].id, 'party-1793650445001ab3c9d0e12fg4');
assert.equal(readHistory(file('hands_betclic.txt')).hands[0].id, 'betclic-01M6F83HNPXTT7JH2ANGE9R7EF');
// the number of a hand of a site that needs no name in front stays as it is
assert.equal(siteNumber('RC123456789'), 'RC123456789');

// ----- everything in one file, with Windows line ends: no two hands with one number -----
{
  const texts = [...FILES.map(([name]) => file(name)), file('hands_sample.txt'), file('hands_coinpoker.txt')];
  const apart = texts.map(t => readHistory(t)), text = `\ufeff${texts.join('\n\ufeff').replace(/\n/g, '\r\n')}`;
  const together = readHistory(text);
  // (XML is taken out of the text first, so the order is not the file's)
  const byId = hands => [...hands].sort((p, q) => (p.id < q.id ? -1 : 1));
  assert.deepEqual(byId(together.hands), byId(apart.flatMap(p => p.hands)));
  assert.deepEqual([together.skipped, together.left.other, together.left.bomb], ['skipped', 'other', 'bomb'].map(k => apart.reduce((n, p) => n + (p[k] ?? p.left[k]), 0)));
  assert.equal(new Set(together.hands.map(h => h.id)).size, together.hands.length);
}

// ----- a wrong amount or a line gone missing is never read as a good hand -----
const blocks = name => {
  const text = file(name);
  if (!name.endsWith('.xml')) return text.split(/\n\s*\n+(?=\S)/).filter(t => /\w/.test(t));
  return text.split(/(?=<\?xml )/).flatMap(doc => {
    const [head, ...games] = doc.split(/(?=<game )/);
    return games.map(g => `${head}${g.slice(0, g.indexOf('</game>'))}</game>\n</session>`);
  });
};
// Where a site does not name the rake a few cents could be that: in its cash
// hands the amounts behind these words are only tried ten times as large
const RAKED = { 'hands_888.txt': /./, 'hands_party_old.txt': /./, 'hands_ignition.txt': /Hand result|Total Pot/i, 'hands_ipoker_old.xml': /win="$/ };
// No other line bears out a small blind whose player raises after it: a raise is what it comes to
const SMALL = /small blind|type="1"/i;
// "2.10" as "2.13", "1960" as "1963"; and as "21.0", "19600"
const nudged = t => t.replace(/\d(?=(?:\.00)?$)/, d => (+d + 3) % 10);
const tenfold = t => (/[.,]\d{1,2}$/.test(t) ? t.replace(/([.,])(\d)(\d?)$/, (_, dot, d, rest) => d + (rest && dot + rest)) : `${t}0`);
// the player a line starts with (Betclic has the clock in front)
const WHO = new RegExp(`^(?:[\\d:]+ - )?(${PLAYERS.join('|')}):? `), who = line => line.match(WHO)?.[1];
const MOVE = /^(?:[\d:]+ - )?(?:Player )?[^:*]*?(?: ?: )?\b(?:folds?|checks?|calls?|bets?|raises?|all-?in(?:\(raise\))?)\b(?! before| on)|<action /i;
let changed = 0, cut = 0;
for (const [name, , kinds] of FILES.slice(1)) {
  blocks(name).forEach((text, i) => {
    if (!kinds[i] || WANT[kinds[i]].odd) return;
    const good = one(text), lines = text.split('\n');
    const start = lines.findIndex(l => / posts | ante \(| has small blind| : (?:Small|Ante) |<round/i.test(l));
    assert.ok(start > 0);
    const same = (read, what) => {
      const hand = read.hands[0];
      if (!hand || hand.odd) return;
      assert.deepEqual(facts(hand), facts(good), `${name}, ${kinds[i]}: ${what}`);
    };
    lines.forEach((line, k) => {
      const money = k >= start || /<player |^(?:Total Pot|Rake): /.test(line);
      // Betclic writes of a raise only what it comes to: what its player had in before is in no other line
      const hidden = /: (?:Posts SB|Raises to) /.test(line) && lines.slice(k + 1).some(l => who(l) === who(line) && /: Raises to /.test(l));
      if (money && !hidden && !/<cards|\bBoard|\*\*|^(?:Table|Seat|Hand|Game)/.test(line) && !(kinds[i] !== 'limped' && SMALL.test(line))) {
        // (a "9d" is a card)
        const at = [...line.matchAll(/(?<![\w#:-])[$€]?\d[\d,.]*(?![\w:])/g)].filter(m => !/(?:no|seat|type|dealer|rebuy|addon|chips)="$/.test(line.slice(0, m.index)));
        for (const m of at) {
          const was = m[0].replace(/[.,]$/, ''), cents = kinds[i] === 'tour' || !RAKED[name]?.test(line.slice(0, m.index));
          for (const now of cents ? [nudged(was), tenfold(was)] : [tenfold(was)]) {
            same(readHistory([...lines.slice(0, k), line.slice(0, m.index) + now + line.slice(m.index + was.length), ...lines.slice(k + 1)].join('\n')), `${was} is ${now} in "${line.trim()}"`);
            changed++;
          }
        }
      }
      // (a player with no other line than a fold cannot be told from one who sits out)
      const alone = / folds\s*$/i.test(line) && who(line) && lines.filter(l => who(l) === who(line) && !/ balance | Forward /.test(l)).length === 1;
      if (k >= start && MOVE.test(line) && !alone && !/shows|Showdown|balance|Bets:|Uncalled|Return|is all-In\.|Forward|type="(?:1|2|15)"/.test(line)) {
        const hand = readHistory([...lines.slice(0, k), ...lines.slice(k + 1)].join('\n')).hands[0];
        assert.ok(!hand || hand.odd, `${name}, ${kinds[i]}: without "${line.trim()}"`);
        cut++;
      }
    });
  });
}
assert.ok(changed > 700 && cut > 300, `${changed} amounts changed, ${cut} moves left out`);

// a hand the file breaks off in is said to be one, and has no ending
{
  const [text] = blocks('hands_acr_new.txt'), hand = one(text.slice(0, text.indexOf('*** TURN')));
  assert.equal(hand.odd, 'the end of the hand is missing');
  assert.equal(hand.end, null);
  assert.deepEqual(hand.cards, ['Qh', 'Qd']);
}

// ----- Winamax -----
{
  const [shove, , , tour, posted] = blocks('hands_winamax.txt');
  assert.equal(one(tour).ko, undefined);
  // a bounty beside the chips, or the tournament's name, says that it is a knockout
  const bounty = one(tour.replace(/^(Seat \d: .* \(\d+)\)$/gm, '$1, 4.50€ bounty)'));
  assert.deepEqual(facts(bounty), { ...WANT.tour, ko: 'ko' });
  assert.equal(one(swap(tour, '"Night Owl"', '"Night Owl KO"')).ko, 'ko');
  assert.equal(one(swap(tour, '"Night Owl"', '"Mystery KO"')).ko, 'mystery');
  // both blinds of a player who comes back are in the first of two lines
  const dead = swap(posted, 'paperboat posts big blind 0.25€ out of position', 'paperboat posts small blind 0.35€ out of position\npaperboat posts big blind 0€ out of position');
  assert.equal(one(dead).posts[0], 1.4);
  assert.equal(one(dead).odd, 'an extra blind was posted');
  // money the room adds to the pot
  assert.equal(one(swap(shove, '*** PRE-FLOP ***', 'Escape to Pot: total 0.10€\n*** PRE-FLOP ***')).odd, 'a splash pot');
  assert.equal(readHistory(shove.replace('Holdem no limit', 'Omaha pot limit')).left.other, 1);
}

// ----- Ignition, Bovada, Bodog -----
{
  const [shove, limped, , tour, posted] = blocks('hands_ignition.txt');
  for (const brand of ['Bovada', 'Bodog', 'Bodog.eu', 'Bodog UK']) assert.deepEqual(one(shove.replace('Ignition', brand)), one(shove));
  assert.deepEqual(one(shove.replace(' TBL#21034567 HOLDEM', '  Zone Poker ID#1708 HOLDEMZonePoker')), one(shove));
  // some files have every line three times
  assert.deepEqual(one(shove.replace(/^(\S.*)$/gm, '$1\n$1\n$1').replace(/^(Ignition.*\n)\1+/m, '$1')), one(shove));
  // two side pots of one size are two lines that say the same, and both were won
  const parts = swap(shove, 'Dealer  [ME] : Hand result $24.89 \n', `${'Dealer  [ME] : Hand result-Side pot $1 \n'.repeat(2)}Dealer  [ME] : Hand result $22.89 \n`);
  assert.deepEqual(one(parts), one(shove));
  // until 2012 a raise is only what it comes to, an all-in the whole stack
  assert.deepEqual(one(shove.replace(/(Raises) \S+ to /g, '$1 ').replace('$37.75 to ', '')), one(shove));
  // a hand broken off in the middle of a line, and the next hand behind it
  const glued = readHistory(`${limped.slice(0, limped.indexOf('Dealer : Raises') + 13)}${shove}`).hands;
  assert.deepEqual(glued.map(h => h.odd), ['the end of the hand is missing', null]);
  assert.deepEqual(facts(glued[1]), WANT.shove);
  // a bounty that somebody won names the whole tournament a knockout
  const won = tour.replace('#4700010004', '#4700010009').replace('UTG : Hand Result', 'UTG : BOUNTY PRIZE 4.50\nUTG : Hand Result');
  assert.deepEqual(readHistory(`${tour}\n\n${won}`).hands.map(h => h.ko), ['ko', 'ko']);
  // a big blind who is all-in with less: the table's other hands say what the blind is
  const short = swap(swap(shove.replace('#4700010001', '#4700010010'), 'Big Blind ($25.35 in chips)', 'Big Blind ($0.15 in chips)'), 'Big Blind : Big blind $0.25', 'Big Blind : All-in $0.15').replace('Big Blind : Folds\n', '');
  assert.deepEqual(readHistory(`${short}\n\n${limped}`).hands.map(h => [h.bb, h.odd]), [[0.25, 'the big blind was short'], [0.25, null]]);
  assert.deepEqual([readHistory(short).hands.length, readHistory(short).skipped], [0, 1]);
  assert.equal(one(swap(posted, 'UTG : Posts chip $0.25', 'UTG : Posts dead chip $0.10\nUTG : Posts chip $0.25')).posts[0], 1);
  assert.equal(readHistory(shove.replace('HOLDEM No Limit', 'OMAHA Pot Limit')).left.other, 1);
  assert.equal(readHistory(shove.replace('HOLDEM No Limit', 'HOLDEM  Fixed Limit')).left.other, 1);
}

// ----- 888poker -----
{
  const [shove, , headsUp, tour] = blocks('hands_888.txt');
  // some of its files count what nobody called into what was collected
  assert.deepEqual(one(swap(shove, '$24.89', '$52.29')), one(shove));
  assert.deepEqual(one(tour.replace(/(\d),(\d{3})/g, '$1\u00a0$2')), one(tour));
  // in Spanish hearts are "c", and nobody can tell them from clubs: no hand of such a file is trusted
  const es = headsUp.replace(/(?<=[\d TJQKA])([shdc])(?=[, ])/g, s => ({ s: 'p', h: 'c', d: 'd', c: 't' })[s]);
  assert.equal(one(es).odd, 'the cards are not in English');
  assert.deepEqual(readHistory(`${es}\n\n${shove}`).hands.map(h => h.odd), ['the cards are not in English', 'the cards are not in English']);
  assert.equal(readHistory(shove.replace('No Limit Holdem', 'Pot Limit Omaha')).left.other, 1);
}

// ----- partypoker -----
{
  const [shove, limped, , tour] = blocks('hands_party_old.txt');
  assert.deepEqual(one(shove.replace(/(\d)\.(\d\d) USD/g, '$1,$2 USD')), one(shove));
  // the Mac client ran lines together
  assert.deepEqual(one(limped.replace('does not show cards.\n', 'does not show cards.')), one(limped));
  // Who had the blinds of a tournament hand is only in the order of the seats. A
  // player all-in from the small blind has no line of their own: the blinds go to
  // the wrong seats, and the hand must not pass
  assert.equal(one(`***** Hand History for Game 15200010007 *****
NL Texas Hold'em $5 USD Buy-in Trny:500123 Level:5  Blinds(100/200) - Sunday, March 05, 21:44:30 EST 2017
Table Night Owl $5 #7 (Real Money)
Seat 6 is the button
Total number of players : 4/6
Seat 1: mossgarden ( 3,150 )
Seat 2: kettle_12 ( 12,480 )
Seat 6: Quiet ( 5,310 )
Seat 7: paperboat ( 60 )
Trny:500123 Level:5
Blinds(100/200)
** Dealing down cards **
Dealt to mossgarden [  Ah Kd ]
kettle_12 folds
Quiet raises [500]
mossgarden calls [300]
** Dealing Flop ** [ As, 7c, 2d ]
mossgarden checks
Quiet checks
** Dealing Turn ** [ 3h ]
mossgarden checks
Quiet checks
** Dealing River ** [ Jh ]
mossgarden checks
Quiet checks
Quiet shows [ Kc, Qc ]high card, Ace.
mossgarden shows [ Ah, Kd ]a pair of Aces.
mossgarden wins 1,060 chips from the main pot with a pair of Aces.`).odd, 'a move is missing');
  // without its button line nobody can say who had them: that hand is left out, the others are read
  const { hands, skipped } = readHistory(`${swap(tour, 'Seat 6 is the button\n', '')}\n\n${limped}`);
  assert.deepEqual([hands, skipped], [[one(limped)], 1]);
  // a player who sat down as the hand began has no seat in the file
  assert.equal(one(limped.replace(/^Seat 6: .*\n/m, '')).odd, 'a player has no seat in the file');
  assert.equal(readHistory(shove.replace("NL Texas Hold'em", "PL Omaha")).left.other, 1);
  const [mailed] = blocks('hands_party_new.txt');
  assert.equal(readHistory(mailed.replace('Texas Holdem Game Table (NL)', 'Omaha Hi Game Table (PL)')).left.other, 1);
  // paid out before the last cards: what the winner would have had stays with the house
  const out = swap(mailed, 'mossgarden balance $52.29, bet $40, collected $52.29, net +$12.29', 'mossgarden Cashed out  balance $47.10, bet $40, collected $47.10, net +$7.10');
  assert.deepEqual(one(out).end, { won: {}, out: { 3: 188.4 }, shown: WANT.shove.end.shown, rank: one(mailed).end.rank });
}

// ----- ACR and its network -----
{
  const [shove, limped, , tour] = blocks('hands_acr_old.txt');
  assert.equal(one(shove.replace(' - 3 (Hold', ' - CAP - 3 (Hold')).odd, 'a cap game');
  assert.equal(one(swap(shove, 'Player T. Rook allin (7.10)', 'Player T. Rook allin')).odd, 'a player lost the connection');
  assert.equal(one(tour.replace('Night Owl', 'Night Owl Knockout')).ko, 'ko');
  // $0.25 of these pots went to the jackpot, and no line says so
  const jackpot = limped.replace('Lantern Bay', 'Lantern Bay (JP)').replace('Pot: 7.98', 'Pot: 7.73').replace('Collects: 7.98. Wins: 4.03', 'Collects: 7.73. Wins: 3.78');
  assert.deepEqual([one(jackpot).odd, one(jackpot).end.won], [null, { 5: 30.92 }]);
  assert.equal(one(jackpot.replace(' (JP)', '')).odd, 'the amounts do not add up');
  // limit hold'em has the same name; its first stake is the big blind
  assert.equal(readHistory(shove.replace('0.10/0.25', '0.25/0.50')).left.other, 1);

  const fresh = blocks('hands_acr_new.txt');
  assert.equal(one(fresh[3]).ko, undefined);
  assert.equal(one(swap(fresh[3], '*** SUMMARY', 'T. Rook wins $4.50 bounty for eliminating kettle_12\n*** SUMMARY')).ko, 'ko');
  assert.equal(one(fresh[0]).end.runs, undefined);
  // run twice: 12.45 and 12.44 of the 24.89
  const twice = swap(swap(fresh[0], '*** FLOP *** [Jh 7c 2d]', '*** RUN IT TWICE ***\n*** FLOP 1 *** [Jh 7c 2d]').replace('*** TURN ***', '*** TURN 1 ***').replace('*** RIVER ***', '*** RIVER 1 ***').replace('*** SHOW DOWN ***', '*** SHOW DOWN 1 ***').replace('collected $24.89', 'collected $12.45'),
    '*** SUMMARY', '*** FLOP 2 *** [5c 5d 9h]\n*** TURN 2 *** [5c 5d 9h] [Kh]\n*** RIVER 2 *** [5c 5d 9h Kh] [2s]\n*** SHOW DOWN 2 ***\nT. Rook shows [Ks Kd] (a full house, Kings full of Fives [Ks Kh Kd 5d 5c])\nmossgarden shows [Qh Qd] (two pair, Queens and Fives [Qh Qd 5d 5c Kh])\nT. Rook collected $12.44 from main pot 2\n*** SUMMARY');
  const runs = one(twice);
  assert.equal(runs.odd, null);
  assert.deepEqual(runs.end.won, { 3: 49.8, 4: 49.76 });
  assert.deepEqual(runs.end.runs, [
    { board: WANT.shove.board, won: { 3: 49.8 }, rank: { 3: 'three of a kind, Set of Queens', 4: 'a pair of Kings' } },
    { board: ['5c', '5d', '9h', 'Kh', '2s'], won: { 4: 49.76 }, rank: { 3: 'two pair, Queens and Fives', 4: 'a full house, Kings full of Fives' } },
  ]);
  assert.deepEqual({ ...facts(runs), end: 0 }, { ...WANT.shove, end: 0 });
  assert.equal(readHistory(fresh[0].replace('Holdem(No Limit)', 'Omaha(Pot Limit)')).left.other, 1);
}

// ----- iPoker -----
{
  const [shove, , , , tour] = blocks('hands_ipoker_old.xml');
  assert.equal(readHistory(shove.replace('Holdem NL', 'Omaha PL')).left.other, 1);
  assert.equal(one(shove.replace(/2016-11-02 (\S+)/g, '02-Nov-2016 $1')).date, '2016-11-02 20:14:05');
  assert.equal(one(tour.replace('<tournamentname>Night Owl', '<tournamentname>Night Owl Bounty')).ko, 'ko');
  // the big blind all-in with less than the blind: a hand before it with the same small blind says what that is
  const short = tour.replace('gamecode="5010010004"', 'gamecode="5010010006"').replace('chips="12,480"', 'chips="175"').replace('win="0" bet="3,150"', 'win="0" bet="175"')
    .replace('type="2" sum="200"', 'type="2" sum="150"').replace(/\s*<action no="10".*/, '').replace('win="2,330" bet="3,150"', 'win="1,165" bet="3,150"').replace('win="5,980"', 'win="4,170"');
  assert.deepEqual([readHistory(short).hands.length, readHistory(short).skipped], [0, 1]);
  assert.deepEqual(readHistory(`${tour}\n${short}`).hands.map(h => [h.bb, h.odd]), [[200, null], [200, 'the big blind was short']]);
  // both are paid, one only what nobody called: that is no win
  const paid = shove.replace('win="€52.29"', 'win="€27.40"').replace('win="€0" bet="€12.60"', 'win="€24.89" bet="€12.60"');
  assert.deepEqual([one(paid).odd, one(paid).end.won], [null, { 4: 99.56 }]);
  // the same hands as the client writes them in another country
  const euros = file('hands_ipoker_new.xml'), behind = euros.replace(/€(\d[\d.]*)/g, (all, x) => `${x.replace('.', ',')}€`);
  assert.ok(behind.includes('<gametype>Holdem NL 0,10€/0,25€<') && !behind.includes('€0'));
  assert.deepEqual(readHistory(behind), readHistory(euros));
  // money, and no word of the stakes: it is no tournament, and it cannot be read
  assert.deepEqual([readHistory(shove.replace(/ €\S+(?=<\/gametype>)/, '')).hands.length, readHistory(shove.replace(/ €\S+(?=<\/gametype>)/, '')).skipped], [0, 1]);
  // XML of another network is no hand at all
  assert.deepEqual(readHistory('<game id="1-2" starttime="20120101120000" numholecards="2">\n<players dealer="1">\n</players>\n</game>'), { hands: [], skipped: 0, left: { bomb: 0, other: 0 } });
}

// ----- Betclic -----
{
  const text = file('hands_betclic.txt'), [away, bounty, tour, , limped, shove] = blocks('hands_betclic.txt');
  assert.deepEqual(readHistory(text.replace(/\n-+\n/g, '')), readHistory(text));
  // a name may have anything in it, and may be how another one starts
  for (const name of ['Quiet: Folds 7 (€2) [BTN]', 'Quiet wins', '22:10:05 - Quiet']) assert.deepEqual(one(shove.replaceAll('Quiet Heron', name)), one(shove), name);
  // the user is who has "Hero" behind the chips; with nobody there no cards are taken for theirs
  const watched = one(swap(shove, '[BTN Hero]', '[BTN]'));
  assert.deepEqual([watched.odd, watched.hero, watched.cards], ['your cards are not in the hand', -1, []]);
  // what is won beside the pot: a prize (a bounty is in the fixture)
  assert.deepEqual(one(`${away}\nmossgarden finished 1st and wins 10.00 EUR\nQuiet finished 2nd`), one(away));
  // a part of a bet nobody called that is less than the rake: the file's pot tells that it is in there
  const small = swap(swap(swap(limped, 'Raises to €6.30', 'Raises to €2.30'), '€12.60', '€8.60'), '€12.18', '€8.18');
  assert.deepEqual([one(small).odd, one(small).end], [null, WANT.limped.end]);
  // "all-in" with chips left is a stack or an amount that is wrong
  assert.equal(one(swap(shove, '(€40.00)', '(€41.00)')).odd, 'the amounts do not add up');

  // a knockout by the bounties alone, or by its name
  assert.deepEqual(one(swap(bounty, 'Tournament Type: SKO\n', '')), one(bounty));
  assert.equal(one(swap(tour, 'NIGHT OWL', 'NIGHT OWL KO')).ko, 'ko');
  assert.equal(one(swap(tour, 'NIGHT OWL', 'MYSTERY KO')).ko, 'mystery');
  // How large the bounties are is only read when the tournament's smallest one in the
  // file is half of the buy-in: that is what they all were at the start
  const later = bounty.replaceAll('€2.50 bounty', '€2.80 bounty').replace('01M6F66H5EG8Z94DQC36EZRZNW', '01M6F6DQ1TB4XZ7Y0N5VH3KC8E');
  assert.deepEqual([one(later).ko, one(later).heads], ['ko', undefined]);
  const both = [[1.12, 1.12, 1.12, 1.4, 1.12, 1.6], WANT.bounty.heads];
  assert.deepEqual(readHistory(`${later}\n\n${bounty}`).hands.map(h => h.heads), both);
  assert.deepEqual(readHistory(`${bounty}\n\n${later}`).hands.map(h => h.heads), [...both].reverse());
  assert.equal(one(swap(bounty, 'Buy In: 5.00€', 'Buy In: 10.00€')).heads, undefined);
  // the first files, of January 2025, have no line for the site and none for the buy-in
  const first = readHistory(text.replace(/^(?:Site|Buy In): .*\n/gm, '')).hands;
  assert.deepEqual(first, readHistory(text).hands.map(({ heads, ...hand }) => hand));

  // the big blind all-in with less: the others call the whole blind, 20 of it are for the side pot
  const short = one(`${swap(swap(swap(away, 'mossgarden (610)', 'mossgarden (20)'), 'BB 30', 'BB 20 and is all-in'), 'Total Pot: 45', 'Total Pot: 80').split('\n23:04:28')[0]}
23:04:43 - Quiet: Calls 30
23:04:47 - T. Rook: Calls 15
*** FLOP *** [Kd 8h 3c]
23:04:52 - T. Rook: Checks
23:04:55 - Quiet: Checks
*** TURN *** [Kd 8h 3c 7s]
23:04:58 - T. Rook: Checks
23:05:01 - Quiet: Checks
*** RIVER *** [Kd 8h 3c 7s 2h]
23:05:04 - T. Rook: Checks
23:05:07 - Quiet: Checks
*** SHOWDOWN ***
T. Rook shows [Jd Ts] (High Card) [Kd Jd Ts 8h 7s]
mossgarden shows [7d 4c] (Pair) [7s 7d Kd 8h 4c]
Quiet shows [Qs 9s] (High Card) [Kd Qs 9s 8h 7s]
*** SUMMARY ***
mossgarden wins main pot of 60
Quiet wins 1st side pot of 20`);
  assert.deepEqual([short.odd, short.pre, short.end.won], ['the big blind was short', [c(0, 1), c(1, 1)], { 0: 0.6667, 2: 2 }]);

  // Not seen in a file yet, so never read as a good hand: a blind from a player whose
  // place it is not (a small one is dead), other posts, other parts, a player with no seat
  const come = (text, ...posts) => one(swap(swap(text, '*** PRE-FLOP ***', ['*** PRE-FLOP ***', ...posts.map(p => `20:31:40 - paperboat: Posts ${p}`)].join('\n')), 'paperboat: Calls €0.25', 'paperboat: Checks'));
  const back = come(limped, 'BB €0.25'), dead = come(limped.replace('€12.60', '€12.70').replace('€12.18', '€12.28'), 'SB €0.10', 'BB €0.25');
  assert.deepEqual([back.odd, back.posts, back.end], ['an extra blind was posted', [0, 1, 0, 0, 0.4, 1], WANT.limped.end]);
  assert.deepEqual([dead.odd, dead.posts, dead.end], ['an extra blind was posted', [0, 1, 0, 0, 0.4, 1], { won: { 5: 32.32 } }]);
  assert.equal(come(limped, 'Straddle €0.50').odd, 'an unusual blind');
  assert.equal(one(swap(shove, '*** TURN ***', '*** SECOND TURN ***')).odd, 'a part of the hand cannot be read');
  assert.equal(one(limped.replace(/^Seat 6: .*\n/m, '')).odd, 'a player has no seat in the file');
  for (const game of ["PL Texas Hold'em", 'PLO5 Omaha']) assert.equal(readHistory(swap(shove, "NL Texas Hold'em", game)).left.other, 1);
}

// ----- the bytes of a file -----
{
  const text = file('hands_acr_old.txt'), bytes = code => { const b = Buffer.from(text, 'utf16le'); return code === 'be' ? b.swap16() : b; };
  const mark = (a, b, rest) => Buffer.concat([Buffer.from([a, b]), rest]);
  for (const raw of [Buffer.from(text), Buffer.from(`\ufeff${text}`), mark(0xff, 0xfe, bytes('le')), bytes('le'), mark(0xfe, 0xff, bytes('be')), bytes('be')]) {
    assert.deepEqual(readHistory(textOf(raw)).hands, readHistory(text).hands);
  }
  assert.equal(textOf(Buffer.from('Zoé posts big blind 0.05€')), 'Zoé posts big blind 0.05€');
  // a file in the letters of an older Windows
  assert.equal(textOf(Buffer.from([0x5a, 0x6f, 0xe9, 0x20, 0x30, 0x2e, 0x30, 0x35, 0x80])), 'Zoé 0.05€');
}

// PokerStars' own text is no business of these readers
for (const line of ["PokerStars Hand #1: Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/06 20:15:01 ET", 'CoinPoker Hand #1: NLH (₮1/₮2) 2026/12/06 20:15:01', 'Poker Hand #RC1: Hold\'em No Limit', '*** HOLE CARDS ***', '']) assert.equal(siteOf(line), null);

console.log('hand histories of the sites: ok');
