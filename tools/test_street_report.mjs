// node tools/test_street_report.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import * as SR from '../web/js/street_report.js';
import { turnKinds } from '../web/js/report_turns.js';
import { cardFromString as cs, cardsHtml } from '../web/js/cards.js';

// ---- kinds of card: one kind each, by the flop reports' own rules ----
const kinds = (board, cards) => cards.split(' ').map(c => SR.cardKind(board, c));
assert.deepEqual(kinds('As7h2d', 'Kc Qc Jc Tc'), ['high', 'high', 'high', 'high']);
assert.deepEqual(kinds('As7h2d', '9c 8c 6c'), ['blank', 'blank', 'blank']);
assert.deepEqual(kinds('As7h2d', '5c 4c 3c'), ['straight', 'straight', 'straight']);
assert.deepEqual(kinds('As7h2d', 'Ac 7c 2c'), ['pair', 'pair', 'pair']);
assert.equal(SR.cardKind('8s5h2d', 'Kc'), 'over');
assert.equal(SR.cardKind('Ks7s2d', '3s'), 'flush');
assert.equal(SR.cardKind('Ks7s2d', '7c'), 'pair', 'a pair wins over the rest');
assert.equal(SR.cardKind('As7h2dKs', '3s'), 'flush', 'a river card that brings the third of a suit');
assert.equal(SR.cardKind('As7h2dKc', 'Qh'), 'straight', 'a river: A K Q');
assert.equal(SR.cardKind(['As', '7h', '2d'], cs('Kc')), 'high', 'cards as strings or numbers');
// held to report_turns.js on every flop and turn card of the server's own cases
const rust = fs.readFileSync(new URL('../crates/solver/src/report.rs', import.meta.url), 'utf8');
const cases = [...rust.matchAll(/assert_eq!\(turn\("(\w+)", "(\w+)"\)/g)].map(m => [m[1], m[2]]);
assert.ok(cases.length >= 15);
for (const [flop, card] of cases) {
  const old = turnKinds(flop, card), now = SR.cardKind(flop, card);
  const want = old.some(k => k.startsWith('pair')) ? 'pair' : old.includes('flush') ? 'flush' : old.includes('straight') ? 'straight'
    : old.includes('over') ? 'over' : null;
  if (want) assert.equal(now, want, `${flop} ${card}`); else assert.ok(['high', 'blank'].includes(now), `${flop} ${card}`);
}
// the groups split the deck
const deck = [];
for (const r of 'AKQJT98765432') for (const s of 'shdc') if (!'As7h2d'.includes(r + s)) deck.push(r + s);
const groups = SR.cardGroups('As7h2d', deck, 'kind');
assert.deepEqual(groups.map(g => [g.key, g.sub, g.cards.length]), [['high', 'K Q J T', 16], ['blank', '9 8 6', 12], ['straight', '5 4 3', 12], ['pair', 'A 7 2', 9]]);
assert.equal(groups.reduce((n, g) => n + g.cards.length, 0), 49);
assert.deepEqual(SR.cardGroups('As7h2d', deck, 'rank').map(g => g.label).join(''), 'AKQJT98765432');
// by suit: four groups, high to low inside each, named by what the suit does on this board
const suits = SR.cardGroups('As7h2d', deck, 'suit');
assert.deepEqual(suits.map(g => [g.key, g.label, g.sub, g.cards.length, g.cards[0]]),
  [['ss', 'Spades', 'one on the board', 12, 'Ks'], ['sh', 'Hearts', 'one on the board', 12, 'Ah'], ['sd', 'Diamonds', 'one on the board', 12, 'Ad'], ['sc', 'Clubs', 'none on the board', 13, 'Ac']]);
assert.equal(SR.cardGroups('As7s2d', ['Ks', 'Kh'], 'suit')[0].sub, 'flush card');
// by rank on a two-tone flop: a rank is named for what most of its cards are,
// and the one card that brings the flush is listed apart (not "Flush card" for all four)
const tone = [];
for (const r of 'AKQJT98765432') for (const s of 'shdc') if (!'2s2hTs'.includes(r + s)) tone.push(r + s);
const toneRanks = SR.cardGroups('2s2hTs', tone, 'rank');
assert.deepEqual(toneRanks.map(g => [g.label, g.sub, g.flush.join(' ')]), [
  ['A', 'Overcard', 'As'], ['K', 'Overcard', 'Ks'], ['Q', 'Overcard', 'Qs'], ['J', 'Overcard', 'Js'], ['T', 'Pairs the board', ''],
  ['9', 'Blank', '9s'], ['8', 'Blank', '8s'], ['7', 'Blank', '7s'], ['6', 'Blank', '6s'], ['5', 'Blank', '5s'], ['4', 'Blank', '4s'], ['3', 'Blank', '3s'], ['2', 'Pairs the board', '']]);
assert.deepEqual(SR.cardGroups('As7h2d', deck, 'rank').map(g => g.flush.length), new Array(13).fill(0));
// a rank left with only its flush card is a flush card
assert.deepEqual(SR.cardGroups('2s2hTs', ['As'], 'rank').map(g => [g.sub, g.flush.length]), [['Flush card', 0]]);
assert.equal(SR.aRank('A'), 'an A'); assert.equal(SR.aRank('8'), 'an 8'); assert.equal(SR.aRank('K'), 'a K');

// ---- a read that fails in passing is tried again ----
{
  const cut = Object.assign(new Error('200 — invalid JSON response'), { status: 200 });
  const gone = Object.assign(new Error('server unreachable'), { status: 0 });
  const bad = Object.assign(new Error('400 — no such node'), { status: 400 });
  assert.equal(SR.passing(cut), true); assert.equal(SR.passing(gone), true); assert.equal(SR.passing(bad), false);
  assert.equal(SR.passing(Object.assign(new Error('503 — busy'), { status: 503 })), true);
  assert.equal(SR.passing(new Error('The hand has no decision there.')), false);
  const waits = [], sleep = async ms => { waits.push(ms); };
  let n = 0;
  assert.equal(await SR.retry(async () => { if (++n < 3) throw cut; return 'read'; }, { sleep }), 'read');
  assert.deepEqual([n, waits], [3, [500, 1500]]);
  n = 0;
  await assert.rejects(SR.retry(async () => { n++; throw gone; }, { sleep }), /unreachable/);
  assert.equal(n, 4);                       // four tries, then it gives up
  n = 0;
  await assert.rejects(SR.retry(async () => { n++; throw bad; }, { sleep }), /no such node/);
  assert.equal(n, 1);                       // a real refusal is not asked again
  assert.match(SR.errorWords(cut), /connection to GTOpen was lost/);
  assert.equal(SR.errorWords(bad), '400 — no such node');
}

// ---- kinds of hand ----
const flop = ['As', '7h', '2d'].map(cs);
const hg = (a, b, board = flop) => SR.handGroup(board, cs(a), cs(b));
assert.equal(hg('7c', '7d'), 'set'); assert.equal(hg('Ac', '7c'), 'two_pair');
assert.equal(hg('Ac', 'Kc'), 'top');
assert.equal(hg('Kc', 'Kd'), 'mid'); assert.equal(hg('8c', '8d'), 'mid');
assert.equal(hg('6c', '6d'), 'lowpp'); assert.equal(hg('3c', '3d'), 'lowpp');
assert.equal(hg('7c', '6c'), 'second'); assert.equal(hg('2c', '3c'), 'low');
assert.equal(hg('5c', '4c'), 'gutshot'); assert.equal(hg('Kc', 'Qc'), 'king'); assert.equal(hg('Jc', 'Tc'), 'air');
assert.equal(hg('5c', '5d', [...flop, cs('5h')]), 'set', '55 on a 5 is a set');
assert.equal(hg('Kc', 'Kd', ['8s', '5h', '2d'].map(cs)), 'overpair');
// the strong hands and the draws are each their own kind, by Browse's names
const wet = ['Ts', '9s', '2h'].map(cs);
assert.equal(hg('As', '4s', [...wet, cs('6s')]), 'flush'); assert.equal(hg('Qd', 'Jd', [...wet, cs('8c')]), 'straight');
assert.equal(hg('Td', 'Tc', wet), 'set'); assert.equal(hg('Td', '2c', wet), 'two_pair');
assert.equal(hg('Td', '8c', [...wet, cs('Th')]), 'trips'); assert.equal(hg('Td', '2c', [...wet, cs('Th')]), 'boat');
assert.equal(hg('As', '4s', wet), 'nut_fd'); assert.equal(hg('7s', '4s', wet), 'fd');
assert.equal(hg('Qd', 'Jd', wet), 'oesd'); assert.equal(hg('Qs', 'Js', wet), 'combo'); assert.equal(hg('Kd', 'Qd', wet), 'gutshot');
assert.equal(hg('Ts', '4s', [...wet, cs('6s')].filter(c => c !== cs('Ts')).concat(cs('Td'))), 'top', 'a pair with a flush draw counts as its pair');
for (const k of ['sf', 'quads', 'boat', 'flush', 'straight', 'set', 'trips', 'two_pair', 'combo', 'nut_fd', 'fd', 'oesd', 'gutshot'])
  assert.ok(SR.HAND_GROUPS.some(g => g[0] === k), k + ' has a row');
const held = SR.groupsHeld([[cs('Kc'), cs('Kd'), 1], [cs('8c'), cs('8d'), 1], [cs('6c'), cs('6d'), 2], [cs('3c'), cs('3d'), 1],
  [cs('Ac'), cs('Kc'), 5], [cs('Jc'), cs('Tc'), 0.01]], (a, b) => SR.handGroup(flop, a, b));
assert.deepEqual(held.map(g => [g.key, g.label]), [['top', 'Top pair'], ['mid', 'KK to 88'], ['lowpp', 'Low pairs (66 to 33)']]);
assert.ok(Math.abs(held[0].share - 5 / 10.01) < 1e-9);

// ---- a small level: two cards, three hands, [check, bet 50%, bet 125%] ----
const actions = [{ label: 'Check', kind: 'check', amount: 0 }, { label: 'Bet 5 (50%)', kind: 'bet', amount: 5 }, { label: 'Bet 12.5 (125%)', kind: 'bet', amount: 12.5 }];
const hand = (a, b, w, s, ev = 1, eq = 0.5) => [cs(a), cs(b), w, w / 10, ev, eq, ...s];
const level = { actor: 1, pot: 10, actions, cards: {
  Kc: { p: [{ w: 10, ev: 4, eq: 0.4 }, { w: 10, ev: 6, eq: 0.6 }], h: [hand('6c', '6d', 2, [0.5, 0, 0.5]), hand('Ac', 'Qc', 6, [0.5, 0.25, 0.25], 3), hand('Jd', 'Td', 2, [1, 0, 0])] },
  '9c': { p: [{ w: 30, ev: 5, eq: 0.5 }, { w: 30, ev: 5, eq: 0.5 }], h: [hand('6c', '6d', 2, [1, 0, 0]), hand('Ac', 'Qc', 6, [0.75, 0.25, 0]), hand('Jd', 'Td', 2, [1, 0, 0])] },
} };
const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg || ''} ${a} vs ${b}`);
const k = SR.pool(level, ['Kc']);
near(k.w, 10); near(k.f[0], 0.6); near(k.f[1], 0.15); near(k.f[2], 0.25); near(k.ev, (2 + 18 + 2) / 10);
const low = (c1, c2) => SR.handGroup(flop, c1, c2) === 'lowpp';
near(SR.pool(level, ['Kc', '9c'], low).f[0], 0.75, 'low pairs over both cards');
const lead = SR.leadOf(actions);
assert.equal(lead.verb, 'bets'); near(SR.leadShare(k.f, lead), 0.4);
assert.equal(SR.leadOf([{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }]).verb, 'continues');
const pp = SR.poolPlayers(level, ['Kc', '9c']);
near(pp[0].ev, (10 * 4 + 30 * 5) / 40); near(pp[1].eq, (10 * 0.6 + 30 * 0.5) / 40);
near(SR.eqr(6, 0.6, 10), 1); assert.equal(SR.eqr(1, 0, 10), null);
assert.equal(SR.eqr(-0.12, 0.6, null), null);
for (const values of [[-2, 0, 3], [-3, -1], [1, 2], [0, 0]]) {
  const heights = values.map(SR.evScale(values));
  assert.ok(heights.every(h => h >= 0 && h <= 1));
  if (values[0] !== values.at(-1)) assert.ok(heights[0] < heights.at(-1));
}

// the grid: where a hand sits, how full the cell is, a filter keeps its own numbers
assert.deepEqual(SR.cellOf(cs('6c'), cs('6d')), [8, 8]);
assert.deepEqual(SR.cellOf(cs('Ac'), cs('Qc')), [0, 2]); assert.deepEqual(SR.cellOf(cs('Ac'), cs('Qd')), [2, 0]);
assert.equal(SR.cellName(0, 2), 'AQs'); assert.equal(SR.cellName(2, 0), 'AQo'); assert.equal(SR.cellName(8, 8), '66');
const grid = SR.gridOf(level, ['Kc'], flop);
near(grid[8][8].f[2], 0.5); near(grid[8][8].fill, 0.2 / 6, '66: one combo at reach 0.2 of six');
near(grid[0][2].fill, 0.6 / 3, 'AQs: the spade ace is on the board, three combos left');
const picked = SR.gridOf(level, ['Kc'], flop, low);
assert.equal(picked[0][2].w, 0); assert.ok(picked[0][2].all > 0, 'in the range, but not of the picked kind');

// sizes
assert.equal(SR.sizeLabel(actions[2], 10), '125%'); assert.equal(SR.sizeLabel({ label: 'All-in 94.86', kind: 'bet', amount: 94.86 }, 10), 'All-in');
const split = SR.sizeSplit(k.f, actions, 10);
near(split.bet, 0.4); near(split.sizes[1].share, 0.625); near(split.mean, 0.375 * 50 + 0.625 * 125); assert.equal(split.word, 'mostly 125%');
assert.equal(SR.sizeSplit([0.95, 0.05, 0], actions, 10).word, 'hardly bets');
assert.equal(SR.sizeSplit([0, 0.05, 0.95], actions, 10).word, '125%');
const cols = SR.actionColors([...actions, { label: 'All-in 90', kind: 'bet', amount: 90 }]);
assert.equal(new Set(cols).size, 4, 'every action its own colour');
assert.equal(SR.actionColors([{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise', amount: 3 }])[0], '#4a78c8');

// packNode: reach x valid weights, the actor's hands, both players' numbers
const view = { player: 1, players: [
  { hands: [{ c1: 1, c2: 2, reach: 1, valid: 2, ev: 4, eq: 0.4 }, { c1: 3, c2: 5, reach: 0, valid: 2, ev: 9, eq: 0.9 }] },
  { hands: [{ c1: 8, c2: 9, reach: 0.5, valid: 4, ev: 6, eq: 0.6, strategy: [0.25, 0.75] }, { c1: 10, c2: 11, reach: 0.00001, valid: 4, ev: 1, eq: 0.1, strategy: [1, 0] }] }] };
const packed = SR.packNode(view);
assert.deepEqual(packed.h, [[8, 9, 2, 0.5, 6, 0.6, 0.25, 0.75]]);
assert.deepEqual(packed.p[0], { w: 2, ev: 4, eq: 0.4 });

// ---- in short ----
const many = { actor: 1, pot: 10, actions, cards: {} };
for (const c of deck) {
  const kind = SR.cardKind('As7h2d', c);
  const bet = kind === 'high' ? 0.5 : kind === 'pair' ? 0.05 : 0.1;
  many.cards[c] = { p: [{ w: 10, ev: 4, eq: 0.4 }, { w: 10, ev: 6, eq: 0.6 }],
    h: [hand('6c', '6d', 2, [1 - bet, 0, bet]), hand('Ac', 'Qc', 6, [0.7, 0, 0.3])].filter(h => !c.includes('6') || h[0] !== cs('6c')) };
}
const groupOf = (a, b) => SR.handGroup(flop, a, b);
const heldMany = SR.groupsHeld(deck.flatMap(c => many.cards[c].h.map(h => [h[0], h[1], h[2], c])), groupOf);
const short = SR.streetShort({ level: many, board: 'As7h2d', cards: deck, who: 'BTN', street: 'turn', groupOf,
  groupNow: (a, b, card) => SR.handGroup([...flop, cs(card)], a, b), held: heldMany });
const text = short.map(SR.shortText);
assert.match(text[0], /^BTN bets \d+% of the time over all 49 turn cards, mostly the 125% size\.$/);
assert.ok(text.some(t => /^With low pairs \(66\), BTN bets 50% on a high card and 5% on a card that pairs the board\.$/.test(t)), text.join(' | '));
assert.equal(short.find(l => l.hand)?.hand, 'lowpp');
assert.deepEqual(SR.streetShort({ level: { ...many, actions: [actions[0]] }, board: 'As7h2d', cards: [], who: 'BTN', street: 'turn' }), []);

// ---- WHY: kept small, pooled with the level's weights, and what moved ----
const parts = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised'];
const reply = (g66, gAQ) => ({ parts, hands: [
  { c1: cs('6c'), c2: cs('6d'), reach: 0.2, freq: 0.5, gain: g66.reduce((a, b) => a + b, 0), parts: g66 },
  { c1: cs('Ac'), c2: cs('Qc'), reach: 0.6, freq: 0.25, gain: gAQ.reduce((a, b) => a + b, 0), parts: gAQ },
  { c1: cs('Jd'), c2: cs('Td'), reach: 0.2, freq: 0, gain: 0, parts: null }] });
const why = { Kc: SR.packWhy(reply([0, 0.2, 0.4, 0, -0.1, -0.2, 0, -0.1], [0.5, 0, 0, 0, -0.1, -0.2, 0, 0])),
  '9c': SR.packWhy(reply([0, 0.1, 0.1, 0, -0.1, -0.2, 0, -0.3], [0.3, 0, 0, 0, -0.1, -0.2, 0, 0])) };
assert.equal(why.Kc.h.length, 2, 'a hand with no parts is left out');
const A = SR.poolWhy(why, level, ['Kc'], low), B = SR.poolWhy(why, level, ['9c'], low);
near(A.gain, 0.2); near(B.gain, -0.4); near(A.bet, 0.5); assert.equal(A.cards, 1);
near(SR.poolWhy(why, level, ['Kc']).P.value, 6 * 0.5 / 8, 'weighted by the level, over the hands with an answer');
const moved = SR.whatMoved(A, B, 'BB');
near(moved.total, 0.6);
assert.deepEqual(moved.rows.map(r => r.label), ['More better hands fold', 'BB raises less', 'More equity denied']);
assert.match(SR.movedText(moved, { hand: 'low pairs', a: 'a high card', b: 'a blank', bet: '125% bet' }),
  /^On a high card the 125% bet with low pairs does better than on a blank mainly because more better hands fold and BB raises less\.$/);
const wg = SR.whyGrid(why, level, ['Kc']);
near(wg.g[8][8].bet, 0.5); near(wg.g[8][8].sh.bluff, 0.4 / 0.6); near(wg.g[0][2].sh.value, 1);
assert.equal(SR.whyAsk(level, 'Kc', 0, 2), true); assert.equal(SR.whyAsk(level, '9c', 0, 2), false, 'a bet the range hardly makes is not asked about');

// ---- other sizes: the street as its own spot ----
assert.equal(SR.sweepPlayer(level, [0], [{ kind: 'check' }]), 1);
assert.equal(SR.sweepPlayer({ ...level, actor: 0 }, []), 0);
assert.equal(SR.sweepPlayer(level, [1], [{ kind: 'check' }, { kind: 'bet' }]), null);
const spot = SR.streetSpot({ board: 'As7h2d', range_oop: 'x', range_ip: 'y', starting_pot: 6.5, effective_stack: 97, rake_pct: 5, oop: [1], ip: [2] }, {
  board: ['As', '7h', '2d', 'Kc'], pot: 10.79, put: [5.395, 5.395], history: [{ kind: 'action', stack: 97 }, { kind: 'card' }, { kind: 'action', stack: 94.855 }],
  players: [{ hands: [{ c1: cs('9c'), c2: cs('8c'), reach: 0.3 }, { c1: cs('9d'), c2: cs('8d'), reach: 0.6 }] }, { hands: [{ c1: cs('Jh'), c2: cs('Th'), reach: 1 }] }] });
assert.equal(spot.board, 'As7h2dKc'); assert.equal(spot.starting_pot, 10.79); assert.equal(spot.effective_stack, 94.855);
assert.equal(spot.range_oop, '9c8c:0.5,9d8d'); assert.equal(spot.range_ip, 'JhTh'); assert.equal(spot.rake_pct, 5); assert.deepEqual(spot.ip, [2]);
// ICM/PKO spot: behind stacks drop by what was put in, shorter stack stays equal to effective_stack, input untouched
{
  const icmInput = {
    board: 'As7h2d', range_oop: 'x', range_ip: 'y', starting_pot: 6.5, effective_stack: 20, rake_pct: 0, oop: [1], ip: [2],
    icm: { payouts: [50, 30, 20], behind: [20, 35.5], others: [25], bounties: { seats: [10, 5], elsewhere: 10, paid: 0.5 } },
  };
  const icmTurn = SR.streetSpot(icmInput, {
    board: ['As', '7h', '2d', 'Kc'], pot: 10.79, put: [5.395, 5.395],
    history: [{ kind: 'action', stack: 20 }, { kind: 'card' }, { kind: 'action', stack: 17.855 }],
    players: [{ hands: [{ c1: cs('9c'), c2: cs('8c'), reach: 1 }] }, { hands: [{ c1: cs('Jh'), c2: cs('Th'), reach: 1 }] }],
  });
  assert.equal(icmTurn.effective_stack, 17.855);
  assert.deepEqual(icmTurn.icm.behind, [17.855, 33.355]);
  assert.equal(Math.min(...icmTurn.icm.behind), icmTurn.effective_stack);
  assert.deepEqual(icmTurn.icm.bounties, icmInput.icm.bounties);
  assert.deepEqual(icmInput.icm.behind, [20, 35.5], 'input spot.icm is not mutated');
  // fractional rounding keeps shorter behind equal to effective_stack
  const odd = SR.streetSpot({ ...icmInput, effective_stack: 18.8123, icm: { ...icmInput.icm, behind: [20.3123, 18.8123] } }, {
    board: ['As', '7h', '2d', 'Kc'], pot: 13.8777, put: [6.93885, 6.93885],
    history: [{ kind: 'action', stack: 15.123449999999999 }],
    players: [{ hands: [{ c1: cs('9c'), c2: cs('8c'), reach: 1 }] }, { hands: [{ c1: cs('Jh'), c2: cs('Th'), reach: 1 }] }],
  });
  assert.equal(odd.effective_stack, 15.1234);
  assert.deepEqual(odd.icm.behind, [16.6234, 15.1234]);
  assert.equal(Math.min(...odd.icm.behind), odd.effective_stack);
}
// the name a street's spot is kept under: its own again, or the next free one
{
  const sorted = x => Object.fromEntries(Object.entries(x).sort());   // the server writes a report's fields in this order
  const kept = { 'Best size X': { spot: sorted({ ...spot, positions: ['BB', 'BTN'] }) }, 'Best size X (2)': { spot: sorted({ ...spot, range_ip: 'QQ' }) }, 'Best size old': {} };
  const read = async name => kept[name] || Promise.reject(new Error('none'));
  assert.equal(await SR.freeName('Best size X', spot, read), 'Best size X', 'the same spot; the players\' names are labels');
  assert.equal(await SR.freeName('Best size X', { ...spot, range_ip: 'QQ' }, read), 'Best size X (2)');
  for (const other of [{ starting_pot: 20 }, { effective_stack: 40 }, { ip: [{ bet: '50' }] }, { icm: { payouts: [60, 40], others: [10] } }, { side_gains: [[3, -3], [-3, 3]] }, { add_allin: true }, { allin_threshold: 30 }])
    assert.equal(await SR.freeName('Best size X', { ...spot, ...other }, read), 'Best size X (3)', JSON.stringify(other));
  assert.equal(await SR.freeName('Best size Y', spot, read), 'Best size Y');
  assert.equal(await SR.freeName('Best size old', spot, read), 'Best size old (2)', 'a report that does not say which spot it is of is kept');
}

// ---- names ----
const path = [{ type: 'action', index: 0 }, { type: 'action', index: 1 }, { type: 'action', index: 1 }];
assert.equal(SR.reportName(['As', '7h', '2d'], path, 'turn'), 'turn cards As7h2d a0,a1,a1');
const rep = { spot: { board: 'As7h2d', positions: ['BB', 'BTN'] }, iteration: 290 };
assert.equal(SR.sameSolve(rep, { spot_request: { board: 'As7h2d', positions: null }, iteration: 290 }), true, 'seat names are labels only');
assert.equal(SR.sameSolve(rep, { spot_request: { board: 'As7h2d' }, iteration: 300 }), false);
assert.equal(SR.sameSolve(rep, { spot_request: null, iteration: 290 }), false);

// the same cards in another spot, or with play locked, are a report of their own
{
  const spot = { board: 'As7h2d', starting_pot: 6.5, positions: ['BB', 'BTN'] }, board = ['As', '7h', '2d'];
  const lock = { path: [{ type: 'action', index: 0 }], line: ['Check'], player: 1, label: 'x', actions: ['Check', 'Bet 4.25 (65%)'], freqs: [0.1, 0.9] };
  const list = { locks: [lock], profile: [0, 0] };
  const locked = SR.settledOf(list), name = (s, x, plays, rates) => SR.reportName(board, path, 'turn', s, SR.settledKey(x, plays, rates));
  assert.equal(SR.settledOf({ locks: [], profile: [0, 0] }), null);
  assert.equal(SR.settledOf(null, 0.8), null, 'an older server has no list');
  assert.equal(name(spot, null), name({ ...spot, positions: ['SB', 'CO'] }, null), 'the same spot again takes its place');
  assert.ok(name(spot, null).startsWith('turn cards As7h2d a0,a1,a1 #'));
  const other = SR.settledOf({ ...list, locks: [{ ...lock, freqs: [0.5, 0.5] }] });
  const model = (n, trust = null) => SR.settledOf({ locks: [], profile: [0, 12] }, trust, { undo: [`Profile locks · IP = ${n}`, 'Profile locks · IP = Whale', 'Profile locks · OOP = Fish'] });
  assert.equal(new Set([name(spot, null), name({ ...spot, starting_pot: 20 }, null), name(spot, locked), name(spot, other),
    name(spot, model('Nit')), name(spot, model('Station')), name(spot, model('Nit', 0.8)), name(spot, model('Nit'), [], ['profile: turn stab 20%'])]).size, 8, 'one player model does not replace another');
  assert.equal(name(spot, model('Nit')), name(spot, model('Nit', 1)), 'full trust is what an unset dial means');
  assert.equal(name(spot, locked), name(spot, SR.settledOf(list, 0.8)), 'the dial says nothing about a lock');
  // the range's own frequencies at a lock move while the solve runs on; how each hand plays there does not
  const view = (reach, bet = 0.9) => ({ player: 1, players: [null, { hands: [{ combo: 'AhKh', reach, strategy: [1 - bet, bet] }] }] });
  const moved = SR.settledOf({ ...list, locks: [{ ...lock, freqs: [0.13, 0.87] }] });
  assert.equal(name(spot, locked, [SR.playAt(view(1))]), name(spot, moved, [SR.playAt(view(0.4))]), 'solved on: the same report again');
  assert.notEqual(name(spot, locked, [SR.playAt(view(1))]), name(spot, locked, [SR.playAt(view(1, 0.8))]), 'one hand locked otherwise');
  // what is read later has to come from the solve with the same play locked
  const now = { spot_request: spot, iteration: 60 }, r = { spot, iteration: 60, settled: locked };
  assert.equal(SR.sameSolve(r, now, SR.settledOf(list)), true);
  assert.equal(SR.sameSolve(r, now, null), false); assert.equal(SR.sameSolve({ ...r, settled: null }, now, locked), false);
  assert.equal(SR.sameSolve({ spot, iteration: 60 }, now, locked), true, 'a report from before says nothing about locks');
  assert.equal(SR.sameSolve({ ...r, settled: model('Nit') }, now, model('Station')), false, 'another model');
  assert.equal(SR.sameSolve({ ...r, settled: model('Nit') }, now, SR.settledOf({ locks: [], profile: [0, 12] })), true, 'a saved solve comes back without the name');
  // and it says so
  const pos = p => ['BB', 'BTN'][p], words = s => SR.settledTags(s, pos).map(t => t.word), tip = (s, i = 0) => SR.settledTags(s, pos)[i].tip;
  assert.deepEqual(words(null), []); assert.deepEqual(words(locked), ['locked play']);
  assert.deepEqual(SR.settledTags(null, pos, true).map(t => t.word), ['locks removed']);
  // a lock undone at once leaves a right report, so the tip does not claim more than it knows
  assert.match(SR.settledTags(null, pos, true)[0].tip, /can still be the answer to it, not GTO/);
  assert.notEqual(SR.reportName(board, path, 'turn', spot, null, true), name(spot, null));
  assert.deepEqual(SR.settledTags(locked, pos, true).map(t => t.word), ['locked play']);
  assert.equal(tip(locked), 'You locked play in this solve: BTN after Check (Check 10%, Bet 4.25 (65%) 90%). So the report shows the answer to that, not GTO.');
  assert.match(tip({ ...locked, unsolved: true }), /90%\)\. It was not solved again after that, so all other play is still from before\.$/);
  assert.equal(tip(model('Nit')), 'BTN plays the player model Nit in this solve, so the report shows play against that, not GTO.');
  const four = SR.settledOf({ locks: [0, 1, 2, 3].map(() => ({ ...lock, line: [], actions: [], player: 0 })), profile: [3, 4] }, 0.8, { undo: ['Profile locks · OOP = Fish'] });
  assert.deepEqual(words(four), ['player model', 'locked play']);
  assert.match(tip(four), /^BB plays the player model Fish and BTN plays a player model in this solve, trusted 80%, /);
  assert.match(tip(four, 1), /BB first to act; BB first to act; BB first to act; and 1 more\./);
}

// cards inside a name are written in their suit colours; plain words are left alone
assert.equal(cardsHtml('Best size As7h2dQs BTN'),
  'Best size A<span class="suit-s">♠</span>7<span class="suit-h">♥</span>2<span class="suit-d">♦</span>Q<span class="suit-s">♠</span> BTN');
assert.equal(cardsHtml('on the Q♠'), 'on the Q<span class="suit-s">♠</span>');
assert.equal(cardsHtml('As held on the flop <b>'), 'As held on the flop &lt;b&gt;');
assert.equal(cardsHtml('Mateos Hand 2'), 'Mateos Hand 2');
// an all-in bet gets its size as a share of the pot, once; a raise all-in is left alone
{
  const acts = [{ label: 'Check', kind: 'check', amount: 0 }, { label: 'Bet 5.39 (50%)', kind: 'bet', amount: 5.395 },
    { label: 'All-in 94.86', kind: 'bet', amount: 94.855 }, { label: 'All-in 94.86', kind: 'raise', amount: 94.855 }];
  SR.nameAllIn(acts, 10.79); SR.nameAllIn(acts, 10.79);
  assert.deepEqual(acts.map(a => a.label), ['Check', 'Bet 5.39 (50%)', 'All-in 94.86 (879%)', 'All-in 94.86']);
  assert.equal(SR.sizeLabel(acts[2], 10.79), 'All-in');
}
// rows sorted by their own order, by one action or by the lead share
{
  const rows = [{ k: 'A', f: [0.2, 0.8] }, { k: 'K', f: [0.6, 0.4] }, { k: 'Q', f: [0.4, 0.6] }];
  const order = sort => SR.sortRows(rows, sort, r => r.f, r => r.f[1]).map(r => r.k).join('');
  assert.equal(order({ col: 'nat', dir: 1 }), 'AKQ');
  assert.equal(order({ col: 'nat', dir: -1 }), 'QKA');
  assert.equal(order({ col: '0', dir: -1 }), 'KQA');
  assert.equal(order({ col: 'lead', dir: -1 }), 'AQK');
  assert.equal(order({ col: 'lead', dir: 1 }), 'KQA');
}
// a typed hand, as the grid names it covers
assert.deepEqual(SR.parseHand('55'), ['55']);
assert.deepEqual(SR.parseHand(' a5S '), ['A5s']);
assert.deepEqual(SR.parseHand('5ao'), ['A5o']);
assert.deepEqual(SR.parseHand('ka'), ['AKs', 'AKo']);
assert.equal(SR.parseHand('55s'), null);
assert.equal(SR.parseHand('A'), null);
assert.equal(SR.parseHand('top pair'), null);
assert.equal(SR.handText(['AKs', 'AKo']), 'AK');
assert.equal(SR.handText(['A5s']), 'A5s');
// ---- three players ----
{
  const spot = { ranges: ['', '', ''], stacks: [60, 40, 60], starting_pot: 30 };
  const h = (reach, ev, eq, strategy) => ({ c1: 1, c2: 2, reach, valid: 2, ev, eq, strategy });
  const node = { player: 2, live: [true, false, true], put: [10, 10, 10], next: ['chance', 'action'], players: [
    { hands: [h(1, 12, 0.4)] }, { hands: [h(1, null, null)] }, { hands: [h(0.5, 18, 0.6, [0.25, 0.75])] }] };
  const one = SR.packNode(node);
  assert.deepEqual(one.p, [{ w: 2, ev: 12, eq: 0.4 }, { w: 0, ev: 0, eq: 0, out: true }, { w: 1, ev: 18, eq: 0.6 }]);
  assert.equal(one.h.length, 1, 'the hands of the third player, who acts');
  const lvl = { actor: 2, pot: 30, actions: actions.slice(0, 2), cards: { Kc: one, '9c': one } };
  const all = SR.poolPlayers(lvl, ['Kc', '9c']);
  assert.deepEqual(all.map(x => x.ev), [12, 0, 18]); assert.equal(all[1].out, true); assert.equal(all[0].w, 4);

  // who can still put money in: not a player who folded or is all-in
  assert.deepEqual(SR.ableOf(node, spot), [true, false, true]);
  assert.deepEqual(SR.ableOf({ ...node, live: [true, true, true], put: [50, 50, 50] }, spot), [true, false, true], 'all-in with 40 behind a third of the pot');
  const odd = { starting_pot: 5, stacks: [90, 90, 95] }, allIn = Math.fround(5 / 3 + 90);   // the server's short number is a little under
  assert.ok(allIn < 5 / 3 + 90 - 2e-6);
  assert.deepEqual(SR.ableOf({ ...node, live: [true, true, true], put: [allIn, allIn, allIn] }, odd), [false, false, true]);
  // the ways a bet gets to the next card, the answers in the order they act
  const names = p => ['SB', 'BB', 'BTN'][p];
  const lines = (able, bettor) => SR.callLines(able, bettor).map(l => `${l.key}: ${SR.callWords(l, names)}`);
  assert.deepEqual(lines([true, true, true], 1), ['2: BTN calls, SB folds', '0: BTN folds, SB calls', '2+0: BTN and SB call']);
  assert.deepEqual(lines([true, false, true], 2), ['0: SB calls']);
  assert.deepEqual(lines([false, false, true], 2), []);

  // a player model of three players: the server's list of edits names it by the seat, or P1 to P3 for a spot without names
  const seats = SR.historySeats({ ranges: ['', '', ''], seats: ['SB', ' ', 'BTN'] });
  assert.deepEqual(seats, ['SB', 'P2', 'BTN']);
  assert.deepEqual(SR.historySeats({ range_oop: 'AA', positions: ['BB', 'BTN'] }), ['OOP', 'IP']);
  const edits = { undo: ['Profile locks · BTN = Whale', 'Profile locks · P2', 'Profile locks · BTN = Nit', 'Profile locks · OOP = Fish'] };
  const models = SR.settledOf({ locks: [], profile: [0, 3, 5] }, null, edits, seats);
  assert.deepEqual(models.models, [{ player: 1, name: null }, { player: 2, name: 'Whale' }]);
  assert.equal(SR.settledTags(models, names)[0].tip, 'BB plays a player model and BTN plays the player model Whale in this solve, so the report shows play against that, not GTO.');
  const key = x => JSON.stringify(SR.settledKey(x));
  assert.notEqual(key(models), key(SR.settledOf({ locks: [], profile: [0, 3, 5] }, null, { undo: edits.undo.slice(2) }, seats)), 'another model on the button is another report');
}
console.log('street report: ok');
