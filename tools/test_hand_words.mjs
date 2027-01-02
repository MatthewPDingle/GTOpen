// My Hands, the words (web/js/hand_words.js) and the page's pure helpers
// (web/js/my_hands.js): a hand told from the user's side, one entry per
// decision, and the rows the list is made of.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import { preWords, timeline, num, sideWords, potShare, shareText, sizedDecision } from '../web/js/hand_words.js';

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);
const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
const byId = id => hands.find(h => h.id === id);

assert.equal(num(2.5), '2.5');
assert.equal(num(17), '17');
assert.equal(num(22.7), '22.7');
assert.equal(num(131.5), '132');
assert.equal(num(NaN), '');

// ----- the play before the flop, from the user's side -----
assert.equal(preWords(byId('9001')), "Called BTN's open");
assert.equal(preWords(byId('9002')), "Called CO's open");
assert.equal(preWords(byId('9003')), 'Folded first in');
assert.equal(preWords(byId('9004')), 'Limped');
assert.equal(preWords(byId('9005')), 'Opened, everyone folded');
{
  // an open, a 3-bet behind, a call: both of the user's actions are told
  const h = { hero: 0, seats: [{ pos: 'CO' }, { pos: 'BTN' }, { pos: 'SB' }, { pos: 'BB' }],
    pre: [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'raise', to: 8 }, { p: 2, a: 'fold' }, { p: 3, a: 'fold' }, { p: 0, a: 'call', to: 8 }] };
  assert.equal(preWords(h), "Opened, called BTN's 3-bet");
  h.pre = [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'fold' }, { p: 2, a: 'call', to: 2.5 }, { p: 3, a: 'call', to: 2.5 }];
  assert.equal(preWords(h), 'Opened, SB and BB called');
  h.hero = 1;
  h.pre = [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'raise', to: 8 }, { p: 2, a: 'fold' }, { p: 3, a: 'fold' }, { p: 0, a: 'raise', to: 20 }, { p: 1, a: 'fold' }];
  assert.equal(preWords(h), "3-bet CO's open, folded to CO's 4-bet");
  h.hero = 3;
  h.pre = [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'call', to: 1 }, { p: 3, a: 'check' }];
  assert.equal(preWords(h), 'Checked the big blind');
}

// ----- one entry per decision of the user, with what came before it -----
{
  const t = timeline(byId('9001'));
  assert.deepEqual(t.map(e => e.street), ['pre', 0, 0, 1, 1, 2, 2]);
  assert.deepEqual(t.map(e => e.text), ['Call 1.5', 'Check', 'Call 1.8', 'Check', 'Call 6.8', 'Check', 'Fold']);
  assert.deepEqual(t.map(e => e.first), [true, true, false, true, false, true, false]);
  // a raise before the flop says its share too: 1.5 over the call of 1, into 1.5 of blinds with that call
  assert.equal(t[0].before, '3 players fold, BTN raises to 2.5 (60%), SB folds');
  assert.equal(t[0].plain, '3 players fold, BTN raises to 2.5, SB folds');
  // a bet after the flop says its share of the pot: 1.8 into 5.5, 6.8 into 9.1
  assert.equal(t[2].before, 'you check, BTN bets 1.8 (33%)');
  assert.equal(t[4].before, 'you check, BTN bets 6.8 (75%)');
  // `plain` is the same without the shares
  assert.equal(t[2].plain, 'you check, BTN bets 1.8');
  // the pot each street begins with: blinds and calls, bets nobody called left out
  near(t[0].pot, 1.5);
  near(t[1].pot, 5.5);
  near(t[3].pot, 9.1);
  near(t[5].pot, 22.7);
  // and the pot when the user acted, with what there was to call
  near(t[6].potNow, 39.7);
  near(t[6].facing, 17);
  assert.deepEqual(t[5].cards, ['Ks']);
}
{
  const t = timeline(byId('9002'));
  assert.deepEqual(t.map(e => e.text), ['Call 2', 'Check', 'Bet 4 (67%)', 'Call 9', 'Check', 'Fold']);
  // a raise's share: what it adds over the call (9) of the pot with the call in it (6 + 4 + 4)
  assert.equal(t[3].before, 'you bet 4 (67%), CO raises to 13 (64%)');
  assert.equal(t[5].before, 'you check, CO bets 60 (188%, all-in)');
  assert.equal(t[5].plain, 'you check, CO bets 60 (all-in)');
  near(t[4].pot, 32);
}
// ----- a bet or raise as a share of the pot -----
{
  // a bet against the pot it goes into
  near(potShare(9, 0, 0, 15), 0.6);
  // a raise by what it adds over the call, against the pot with the call in
  // it: to 28.72 over 9 into 14.9 is 19.72 of 32.9
  near(potShare(28.72, 9, 0, 23.9), 19.72 / 32.9);
  // the raiser's own chips on the street count: a bet of 6.105 raised to
  // 21.46, raised again to 52.17, is 30.71 of 61.42
  near(potShare(52.17, 21.46, 6.105, 46.065), 0.5);
  assert.equal(potShare(9, 9, 0, 15), null);
  assert.equal(potShare(9, 0, 0, 0), null);
  assert.equal(shareText(0.5994), ' (60%)');
  assert.equal(shareText(null), '');
  // the user's own raise says it as their bet does, all-in or not
  const h = JSON.parse(JSON.stringify(byId('9002')));
  const k = h.turn.findIndex(s => s.p === h.hero && s.a === 'call');
  h.turn = [...h.turn.slice(0, k), { p: h.hero, a: 'raise', to: 27, allin: true }];
  h.river = []; h.board = h.board.slice(0, 4);
  // 14 more than the call, of 6 + 4 + 13 + 9
  assert.equal(timeline(h).at(-1).text, 'Raise to 27 (44%), all-in');
  // before the flop too (Matt, 2026-12-24, of a 4-bet: "how much of a raise
  // this is in %"). Five seats with 1.2 of antes: SB opens to 3, the user
  // 3-bets to 9, SB 4-bets to 24.2 and is called.
  const four = {
    n: 5, hero: 4, ante: 0.24, posts: [0, 0, 0, 0.5, 1], cards: ['Th', 'Ts'], board: [],
    seats: ['HJ', 'CO', 'BTN', 'SB', 'BB'].map((pos, i) => ({ pos, stack: [98, 31, 185, 228, 137][i] })),
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'fold' }, { p: 2, a: 'fold' }, { p: 3, a: 'raise', to: 3 }, { p: 4, a: 'raise', to: 9 }, { p: 3, a: 'raise', to: 24.2 }, { p: 4, a: 'call', to: 24.2 }],
    flop: [], turn: [], river: [],
  };
  const t4 = timeline(four);
  // 2 over the call of 0.5, into 1.2 + 0.5 + 1 with that call
  assert.equal(t4[0].before, '3 players fold, SB raises to 3 (63%)');
  // 6 over the call of 2, into 1.2 + 3 + 1 with that call
  assert.equal(t4[0].text, 'Raise to 9 (83%)');
  // 15.2 over the call of 6, into 1.2 + 3 + 9 with that call
  assert.equal(t4[1].before, 'you raise to 9 (83%), SB raises to 24.2 (79%)');
  assert.equal(t4[1].text, 'Call 15.2');
  near(t4[1].potNow, 34.4); near(t4[1].facing, 15.2);

  // the solve's own choices: its label has the share for a bet, and a raise
  // or an all-in gets it in the same words
  const facing = { street: 0, pot: 46.065, actions: [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 21.46 }, { kind: 'raise', label: 'Raise 52.17', amount: 52.17 }, { kind: 'raise', label: 'All-in 91', amount: 91 }] };
  const sized = sizedDecision(facing, { putNow: 6.1 });
  assert.deepEqual(sized.actions.map(a => a.label), ['Fold', 'Call', 'Raise 52.17 (50%)', 'All-in 91 (113%)']);
  // the decision that was kept is left as it is
  assert.equal(facing.actions[2].label, 'Raise 52.17');
  const first = { street: 2, pot: 71.2472, actions: [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 23.51 (33%)', amount: 23.51 }, { kind: 'bet', label: 'All-in 64.63', amount: 64.6264 }] };
  assert.deepEqual(sizedDecision(first).actions.map(a => a.label), ['Check', 'Bet 23.51 (33%)', 'All-in 64.63 (91%)']);
  // nothing to add: the same object comes back
  const plain = { street: 0, pot: 18.5, actions: [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 6.11 (33%)', amount: 6.105 }] };
  assert.equal(sizedDecision(plain), plain);
  // before the flop the raise is read against the hand's own money: the
  // user's choices facing the 4-bet, and facing the open
  const pre = { street: 'pre', pot: 34.4, actions: [{ kind: 'fold', label: 'Fold', to: 0 }, { kind: 'call', label: 'Call 24.2', to: 24.2 }, { kind: 'raise', label: 'Raise 55', to: 55 }, { kind: 'jam', label: 'All-in 137', to: 137 }] };
  // 30.8 and 112.8 over the call, into 34.4 + 15.2
  assert.deepEqual(sizedDecision(pre, t4[1]).actions.map(a => a.label), ['Fold', 'Call 24.2', 'Raise 55 (62%)', 'All-in 137 (227%)']);
  const open = { street: 'pre', pot: 5.2, actions: [{ kind: 'fold', label: 'Fold', to: 0 }, { kind: 'call', label: 'Call 3', to: 3 }, { kind: 'raise', label: 'Raise 9', to: 9 }] };
  assert.deepEqual(sizedDecision(open, t4[0]).actions.map(a => a.label), ['Fold', 'Call 3', 'Raise 9 (83%)']);
  // with no entry there is no money to read it against
  assert.equal(sizedDecision(pre), pre);
  assert.equal(sizedDecision(null), null);
}
// a hand the user folded before the flop has one entry and no board
assert.equal(timeline(byId('9003')).length, 1);

// ----- a bet for more than the user has counts as far as they can call it -----
{
  // The hijack (100 bb) 4-bets to 24 and is called by the cutoff (120 bb):
  // 49.5 in the pot. They bet 12 and the cutoff shoves 96. With 64 left they
  // can match 76 of it, so 20 goes back to the cutoff whatever they do.
  const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
  const h = {
    id: '1', n: 6, hero: 1, ante: 0, posts: [0, 0, 0, 0, 0.5, 1], cards: ['Qc', 'Qd'], board: ['8s', '2h', 'Ah'],
    seats: POS.map((pos, i) => ({ pos, stack: [100, 100, 120, 100, 100, 100][i] })),
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'raise', to: 2.5 }, { p: 2, a: 'raise', to: 8 }, { p: 3, a: 'fold' }, { p: 4, a: 'fold' }, { p: 5, a: 'fold' }, { p: 1, a: 'raise', to: 24 }, { p: 2, a: 'call', to: 24 }],
    flop: [{ p: 1, a: 'bet', to: 12 }, { p: 2, a: 'raise', to: 96, allin: true }, { p: 1, a: 'fold' }], turn: [], river: [],
  };
  const t = timeline(h);
  const e = t.at(-1);
  assert.equal(e.before, 'you bet 12 (24%), CO raises to 96 (114%, all-in)');   // told as it was played, and sized as it was made
  assert.equal(e.plain, 'you bet 12, CO raises to 96 (all-in)');
  near(e.facing, 64);                 // all they have left, not 84
  near(e.potNow, 49.5 + 12 + 76);     // 137.5, not 157.5
  near(e.side, 20); assert.equal(e.sideOf, 2); assert.equal(e.back, true);
  assert.deepEqual(sideWords(h, e), {
    text: "20 bb of CO's raise goes back",
    tip: 'CO raised to 96 bb, 20 bb more than you can match with all your chips. Nobody can call that part: it goes back to CO whatever you do, so the pot and the call here are counted without it.',
  });
  // every other decision of the hand is as before, and says nothing
  assert.deepEqual(t.slice(0, -1).map(x => [x.side, sideWords(h, x)]), [[0, null], [0, null], [0, null]]);
  near(t[2].potNow, 49.5); near(t[1].facing, 5.5);
  // a first bet for more than they have
  const lead = { ...h, hero: 2, seats: h.seats.map((x, i) => ({ ...x, stack: [100, 120, 100, 100, 100, 100][i] })), flop: [{ p: 1, a: 'bet', to: 96, allin: true }, { p: 2, a: 'call', to: 76, allin: true }] };
  const l = timeline(lead).at(-1);
  near(l.facing, 76); near(l.potNow, 49.5 + 76); assert.equal(l.text, 'Call 76, all-in');
  assert.equal(sideWords(lead, l).text, "20 bb of HJ's bet goes back");
  assert.match(sideWords(lead, l).tip, /^HJ bet 96 bb, 20 bb more than you can match/);
  // called all-in, the hand goes on: the next street starts with the matched chips only
  // (a stack that covers the bet has nothing left out)
  const deep = { ...h, seats: h.seats.map((x, i) => ({ ...x, stack: i === 1 ? 150 : x.stack })) };
  const d = timeline(deep).at(-1);
  near(d.facing, 84); near(d.potNow, 157.5); assert.equal(d.side, 0);

  // Three players: the short stack (21 bb) opens, the button 3-bets, the small
  // blind calls and the big blind makes it 26. The 5 bb over their stack are
  // played for by the others, so they do not go back.
  const three = {
    id: '2', n: 6, hero: 1, ante: 0, posts: [0, 0, 0, 0, 0.5, 1], cards: ['8d', '7d'], board: [],
    seats: POS.map((pos, i) => ({ pos, stack: [100, 21, 100, 100, 80, 190][i] })),
    pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'raise', to: 2.5 }, { p: 2, a: 'fold' }, { p: 3, a: 'raise', to: 6.5 }, { p: 4, a: 'call', to: 6.5 }, { p: 5, a: 'raise', to: 26 }, { p: 1, a: 'fold' }],
    flop: [], turn: [], river: [],
  };
  const s3 = timeline(three).at(-1);
  near(s3.facing, 18.5); near(s3.potNow, 21 + 6.5 + 6.5 + 2.5); near(s3.side, 5);
  assert.equal(s3.back, false);
  assert.equal(sideWords(three, s3).text, '5 bb is in a side pot');
  // with the others out of the way the same 5 bb would go back
  const alone = { ...three, pre: [{ p: 0, a: 'fold' }, { p: 1, a: 'raise', to: 2.5 }, { p: 2, a: 'fold' }, { p: 3, a: 'fold' }, { p: 4, a: 'fold' }, { p: 5, a: 'raise', to: 26 }, { p: 1, a: 'fold' }] };
  assert.equal(sideWords(alone, timeline(alone).at(-1)).text, "5 bb of BB's raise goes back");
}

// ----- non-uniform antes (BB-ante): exact pot and per-seat stacks in timeline -----
{
  const bba = {
    n: 3, hero: 0, ante: 1, antes: [0, 0, 1], posts: [0, 0.5, 1], cards: ['Ah', 'Kh'], board: ['Qh', '8s', '4d'],
    seats: [{ pos: 'BTN', stack: 20 }, { pos: 'SB', stack: 20 }, { pos: 'BB', stack: 20 }],
    pre: [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'fold' }, { p: 2, a: 'call', to: 2.5 }],
    flop: [{ p: 2, a: 'check' }, { p: 0, a: 'bet', to: 3 }], turn: [], river: [],
  };
  const t = timeline(bba);
  // pot starts at 1 ante + 0.5 SB + 1 BB = 2.5 (not 3 antes + 1.5 = 4.5)
  near(t[0].pot, 2.5);
  near(t[0].potNow, 2.5);
  // flop starts at 1 ante + 2.5 BTN + 0.5 SB + 2.5 BB = 6.5 (not 8.5)
  near(t[1].pot, 6.5);
  assert.equal(t[1].text, 'Bet 3 (46%)');
  // BTN paid 0 ante so has all 20 bb behind; facing a 19 bb shove from BB leaves 0 side pot
  const shove = { ...bba, board: [], flop: [], pre: [{ p: 0, a: 'raise', to: 2.5 }, { p: 1, a: 'fold' }, { p: 2, a: 'raise', to: 19, allin: true }, { p: 0, a: 'call', to: 19 }] };
  const ts = timeline(shove);
  near(ts[1].side, 0);
  near(ts[1].facing, 16.5);
}

// ----- the page's rows: each decision the check priced sits on the user's action it is about -----
{
  const { rowsOf, summaryOf, cleanName, daysText, dayText, whenText, dateKey, leftOutText, newHands, knownFrom, repeatsText, fillEnds, endsText, paceText, ranText, busyText, readOpts, readFold, secondsLeft, flopBits, checkLeft, leftText, barShare, notePace, recentPace, noEnd } = await import('../web/js/my_hands.js');
  const dec = (street, loss) => ({ street, loss, chosen: 0, actions: [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }], freqs: [0.5, 0.5], evs: [0, loss], mine: [0, 1], held: 1 });
  const h = byId('9001');
  const doc = {
    hands: [h, byId('9003')],
    pre: { 9001: { decisions: [dec('pre', 0)], cut: null, end: {} }, 9003: { decisions: [dec('pre', 0.4)], cut: null, end: {} } },
    jobs: { 9001: { id: '9001' } }, skips: {},
  };
  // before the flop results are in: the flop is waiting, and says so
  let rows = rowsOf(doc, {}, false);
  assert.equal(rows[0].tag, 'flop not solved yet');
  assert.equal(rowsOf(doc, {}, true)[0].tag, 'flop being solved');
  // a flop left out as too big for the card is still to be solved, and says why
  const leftOut = rowsOf(doc, { 9001: { ok: false, left: 'gpu', error: 'This flop needs about 40 GB on the graphics card, which has 32 GB.' } }, false)[0];
  assert.equal(leftOut.tag, 'too big for the GPU');
  assert.match(leftOut.why, /^This flop needs about 40 GB .* CHECK THE REST tries it again.* Untick GPU only/);
  assert.equal(leftOut.flop, null);
  assert.equal(summaryOf(doc, rows).waiting, 1);
  // the worker priced the user's first four decisions after the flop and stopped
  const flop = { ok: true, cut: { street: 2, who: 'other', action: 'Bet 17', freq: 0.01 }, decisions: [dec(0, 0), dec(0, 0), dec(1, 0), dec(1, 1.5)] };
  rows = rowsOf(doc, { 9001: flop }, false);
  const r = rows[0];
  assert.deepEqual(r.entries.map(e => (e.d ? e.d.street : null)), ['pre', 0, 0, 1, 1, null, null]);
  assert.equal(r.worst.text, 'Call 6.8');
  near(r.lost, 1.5);
  assert.equal(r.tag, 'checked to the river');
  // the cut sits on the user's answer to that river bet and on nothing else:
  // ODDS reads the equity against the bet from it
  assert.deepEqual(r.entries.map(e => !!e.cut), [false, false, false, false, false, true, false]);
  assert.equal(r.entries[5].cut, flop.cut);
  // a cut on an earlier street than the next unchecked decision is not about a bet they face
  assert.ok(!rowsOf(doc, { 9001: { ...flop, cut: { ...flop.cut, street: 1 } } }, false)[0].entries.some(e => e.cut));
  assert.ok(!rowsOf(doc, { 9001: { ...flop, cut: { street: 2, who: 'tree', why: 'x' } } }, false)[0].entries.some(e => e.cut));
  assert.equal(rows[1].worst.text, 'Fold');
  const sum = summaryOf(doc, rows);
  assert.equal(sum.hands, 2);
  near(sum.lost, 1.9);
  assert.equal(sum.waiting, 0);
  assert.equal(summaryOf({ hands: [h] }, []).checked, false);

  assert.equal(cleanName('NL100 6 Dec 2026'), 'NL100 6 Dec 2026');
  assert.equal(cleanName('  a/b\\c: "d"  '), 'a b c d');
  // a running check in words: the pace, how long it has run, and the top bar's line
  assert.equal(paceText(0), '');
  assert.equal(paceText(0.2), '0.2 s a flop');
  assert.equal(paceText(0.01), '0.1 s a flop');
  assert.equal(paceText(1.96), '2.0 s a flop');
  assert.equal(paceText(9.96), '10 s a flop');
  assert.equal(paceText(38.4), '38 s a flop');
  assert.equal(paceText(144), '2.4 min a flop');
  assert.equal(ranText(0), '');
  assert.equal(ranText(40), '40 s');
  assert.equal(ranText(720), '12 min');
  assert.equal(ranText(3.2 * 3600), '3.2 hours');
  assert.equal(busyText(null), '');
  assert.equal(busyText({ phase: 'pre', done: 10, total: 16415 }), 'checking hands · before the flop');
  assert.equal(busyText({ phase: 'flop', done: 12, total: 2104 }), 'checking hands · flop 13 of 2,104');
  assert.equal(busyText({ phase: 'flop', done: 2104, total: 2104 }), 'checking hands · flop 2,104 of 2,104');
  // a session is named by its days, the year once when it is the same
  assert.equal(daysText(['2026-12-06 20:15:01']), '6 Dec 2026');
  assert.equal(daysText(['2026-12-10 09:00', '2026-03-03 10:00', '']), '3 Mar to 10 Dec 2026');
  assert.equal(daysText(['2025-12-30', '2026-01-02']), '30 Dec 2025 to 2 Jan 2026');
  // how the flops are solved: quickest first unless the file's order was picked
  assert.deepEqual(readOpts(null), { order: 'quickest', gpuOnly: false, three: true });
  assert.deepEqual(readOpts('{"order":"file","gpuOnly":true,"three":false}'), { order: 'file', gpuOnly: true, three: false });
  assert.deepEqual(readOpts('{"order":"biggest","gpuOnly":"yes"}'), { order: 'quickest', gpuOnly: false, three: true });
  assert.deepEqual(readOpts('not json'), { order: 'quickest', gpuOnly: false, three: true });
  // the folded blocks of an opened hand: open unless the user folded them
  assert.deepEqual(readFold(null), { odds: false, why: false, sizes: false, answer: false });
  assert.deepEqual(readFold('{"odds":true}'), { odds: true, why: false, sizes: false, answer: false });
  assert.deepEqual(readFold('{"odds":"yes","why":true,"more":1}'), { odds: false, why: true, sizes: false, answer: false });
  assert.deepEqual(readFold('{"sizes":true}'), { odds: false, why: false, sizes: true, answer: false });
  assert.deepEqual(readFold('{"answer":true}'), { odds: false, why: false, sizes: false, answer: true });
  assert.deepEqual(readFold('not json'), { odds: false, why: false, sizes: false, answer: false });
  assert.deepEqual(readOpts('null'), { order: 'quickest', gpuOnly: false, three: true });
  // the time left: by the flops' sizes when the server sized them up, else by their number
  assert.equal(secondsLeft({ done: 0, total: 10, seconds: 0 }), null);
  assert.equal(secondsLeft({ done: 5, total: 10, seconds: 100 }), 100);
  assert.equal(secondsLeft({ done: 5, total: 10, seconds: 100, work: 0.1 }), 900, 'half the flops, a tenth of the work');
  assert.equal(secondsLeft({ done: 10, total: 10, seconds: 100, work: 1 }), 0);
  assert.equal(secondsLeft({ done: 3, left: 3, total: 10, seconds: 40, work: 0.1 }), null, 'three left out as too big, and the first one still being solved');
  // the flop on the solver says about when it will be done
  assert.equal(checkLeft({ done: 5, total: 10, seconds: 100 }), 100, 'an older server says nothing');
  assert.equal(checkLeft({ done: 0, total: 1, seconds: 0, flopLeft: 190 }), 190);
  assert.equal(checkLeft({ done: 9, total: 10, seconds: 90, flopLeft: 300 }), 300, 'the last one is a big one');
  assert.equal(checkLeft({ done: 9, total: 10, seconds: 9000, flopLeft: 0 }), 1, 'not the quarter of an hour the others took each');
  assert.equal(checkLeft({ done: 5, total: 10, seconds: 100, flopLeft: 40 }), 100);
  assert.equal(checkLeft({ done: 5, total: 10, seconds: 100, flopLeft: 400 }), 400);
  assert.equal(checkLeft({ done: 0, total: 10, seconds: 0, flopLeft: 40 }), null, 'nine more, and nobody knows how long');
  assert.equal(checkLeft(null), null);
  // as the server says it, one look after the other
  const told = (run, hand, pct, left) => ({ hand, ...flopBits(run, { hand, flop_pct: pct, flop_goal: pct && 0.3, flop_left: left }) });
  let at = told(null, 'a', null, null);
  assert.deepEqual(at, { hand: 'a', slow: false, flopPct: null, flopGoal: null, flopLeft: null });
  at = told(at, 'a', 4, null);
  assert.equal(at.slow, false, 'one check says nothing yet');
  at = told(at, 'a', 2, 30);
  assert.deepEqual(at, { hand: 'a', slow: true, flopPct: 2, flopGoal: 0.3, flopLeft: 30 });
  at = told(at, 'a', 0.4, 3);
  assert.deepEqual(at, { hand: 'a', slow: true, flopPct: 0.4, flopGoal: 0.3, flopLeft: 3 });
  assert.equal(told(at, 'a', 6, null).flopLeft, null, 'the card gave up, and the processor began again');
  at = told(at, 'a', null, null);
  assert.deepEqual(at, { hand: 'a', slow: true, flopPct: null, flopGoal: null, flopLeft: 0 }, 'solved, and being read');
  assert.deepEqual(told(at, 'b', null, null), { hand: 'b', slow: false, flopPct: null, flopGoal: null, flopLeft: null });
  assert.deepEqual(flopBits({ hand: 'a' }, { hand: 'a' }), { slow: false, flopPct: null, flopGoal: null, flopLeft: null }, 'an older server');
  // in words: the last flop's own time, a flop's while that of the check is not known, else the check's
  const slow = { done: 0, total: 10, slow: true, flopPct: 0.823, flopGoal: 0.5, flopLeft: 190 };
  const says = run => leftText(run)[0];
  assert.equal(says(slow), 'about 3 min left for this flop');
  assert.equal(says({ ...slow, total: 1 }), 'about 3 min left');
  assert.equal(says({ ...slow, total: 1, flopLeft: 12 }), 'under a minute left');
  assert.match(leftText({ ...slow, total: 1 })[1], /0\.82% of the pot from its solve\. It ends at 0\.5%\.$/);
  assert.equal(says({ ...slow, done: 5, seconds: 600 }), 'about 10 min left');
  assert.match(leftText({ ...slow, done: 5, seconds: 600, work: 0.4 })[1], /^The quickest flops/);
  assert.equal(says({ ...slow, done: 9, flopPct: null, flopLeft: 0 }), 'finishing this hand');
  assert.equal(says({ ...slow, flopPct: null, flopLeft: 0 }), '', 'the first of ten is being read');
  assert.equal(says({ done: 0, total: 1 }), '', 'no check yet, or an older server');
  assert.equal(says({ done: 5, total: 10, seconds: 600 }), 'about 10 min left', 'quick ones');
  // the bar goes by the number of flops, whatever their size
  assert.equal(barShare({ done: 216, total: 1395, seconds: 300, work: 0.026 }), 216 / 1395);
  assert.equal(barShare({ done: 5, total: 10 }), 0.5);
  assert.equal(barShare({ done: 3, total: 10, sizing: true }), 0, 'sizing up is not solving');
  assert.equal(barShare({ done: 0, total: 0 }), 0);
  assert.equal(barShare(null), 0);
  // the pace now: over about the last minute of solving
  let marks = [];
  assert.equal(recentPace(marks), null);
  marks = notePace(marks, 10, 20);
  assert.equal(recentPace(marks), null, 'one look is no pace');
  marks = notePace(marks, 10, 20);
  assert.equal(marks.length, 1, 'the count did not move');
  marks = notePace(marks, 20, 30);
  assert.equal(recentPace(marks), 1);
  marks = notePace(marks, 30, 70);
  assert.equal(recentPace(marks), 2.5, '20 flops in the last 50 s');
  marks = notePace(marks, 35, 100);
  assert.equal(recentPace(marks), 6, 'the first look is over a minute old: 5 flops in 30 s');
  marks = notePace(marks, 36, 400);
  assert.equal(recentPace(marks), 300, 'a long flop: that flop alone');
  assert.ok(marks.length <= 2, 'old looks are dropped');
  assert.deepEqual(notePace(marks, 3, 5), [{ done: 3, seconds: 5 }], 'a new check starts the list anew');
  assert.equal(busyText({ phase: 'flop', sizing: true, done: 40, total: 900 }), 'checking hands · sizing up the flops');
  assert.equal(daysText([]), '');
  // the list's DATE column: the day in the row, the clock in its tooltip
  assert.equal(dayText('2026-12-06 20:15:01'), '6 Dec 2026');
  assert.equal(dayText(''), '');
  assert.equal(whenText('2026-12-06 20:15:01'), '6 Dec 2026 at 20:15');
  assert.equal(whenText('2026-12-06'), '6 Dec 2026');
  assert.equal(whenText(undefined), '');
  // and its order: by day and clock, a hand without a date first
  assert.ok(dateKey('2026-12-06 20:15:01') > dateKey('2026-12-06 20:14:59'));
  assert.ok(dateKey('2026-12-06') < dateKey('2026-12-06 00:00:01'));
  assert.ok(dateKey('2026-03-03 23:59:59') < dateKey('2026-12-06'));
  assert.equal(dateKey(''), 0);
  assert.equal(cleanName(`NL10 ${daysText(['2026-03-03', '2026-12-10'])}`), 'NL10 3 Mar to 10 Dec 2026');
  // what a file's reading left out
  assert.equal(leftOutText({ skipped: 0, left: { bomb: 0, other: 0 } }), '');
  assert.equal(leftOutText({ skipped: 0, left: { bomb: 1390, other: 125 } }), 'Left out: 1,390 bomb pots and 125 hands of other games. My Hands checks no-limit hold’em.');
  assert.equal(leftOutText({ skipped: 2, left: { bomb: 1, other: 0 } }), 'Left out: 1 bomb pot. My Hands checks no-limit hold’em. 2 hands in the file could not be read.');
  // a hand another session holds is not taken twice
  {
    const h = (id, odd = null) => ({ id, odd });
    const known = knownFrom(new Map(), 'NL10 3 Mar 2026', [h('1'), h('2'), h('3', 'a straddle')]);
    knownFrom(known, 'NL10 4 Mar 2026', [h('2'), h('4'), h('5')]);
    // the first session to hold a hand names it
    assert.equal(known.get('2').name, 'NL10 3 Mar 2026');
    let got = newHands([h('1'), h('2'), h('4'), h('6'), h('7')], known);
    assert.deepEqual(got.fresh.map(x => x.id), ['6', '7']);
    assert.equal(got.repeats, 3);
    assert.deepEqual(got.names, ['NL10 3 Mar 2026', 'NL10 4 Mar 2026']);
    // nothing known: every hand is new, in the file's order
    got = newHands([h('9'), h('8')], new Map());
    assert.deepEqual(got.fresh.map(x => x.id), ['9', '8']);
    assert.equal(got.repeats, 0);
    assert.deepEqual(got.names, []);
    // a hand the old session could not read comes in once this reading can;
    // one neither can read is a repeat like any other
    assert.equal(newHands([h('3')], known).fresh.length, 1);
    assert.equal(newHands([h('3', 'a straddle')], known).fresh.length, 0);
    // and a readable copy in a later session then stands for the hand
    knownFrom(known, 'NL10 5 Mar 2026', [h('3')]);
    assert.equal(known.get('3').name, 'NL10 5 Mar 2026');
    assert.equal(newHands([h('3')], known).fresh.length, 0);
    assert.equal(repeatsText(0, []), '');
    assert.equal(repeatsText(1, ['NL10 3 Mar 2026']), '1 hand already in “NL10 3 Mar 2026” was skipped.');
    assert.equal(repeatsText(16290, ['NL10 3 Mar to 10 Dec 2026']), '16,290 hands already in “NL10 3 Mar to 10 Dec 2026” were skipped.');
    assert.equal(repeatsText(3, ['a', 'b']), '3 hands already in 2 other sessions were skipped.');
    assert.equal(repeatsText(9, ['NL10 3 Mar 2026'], true), 'Nothing new: all 9 hands in that file are already in “NL10 3 Mar 2026”. To read them in again, delete that session first.');
    assert.equal(repeatsText(1, ['NL10 3 Mar 2026'], true), 'Nothing new: the hand in that file is already in “NL10 3 Mar 2026”. To read it in again, delete that session first.');
    assert.equal(repeatsText(9, ['a', 'b'], true), 'Nothing new: all 9 hands in that file are already in 2 other sessions. To read them in again, delete those sessions first.');
    // a session read in before the ending was kept gets it from a new reading
    // of the file: only where it has none, and nothing else of the hand changes
    const mine = [{ id: '1', pre: ['kept'] }, { id: '2', end: { won: { 0: 9 } } }, { id: '3' }];
    const read = new Map([{ id: '1', pre: ['new'], end: { won: { 1: 2 } } }, { id: '2', end: { won: { 0: 1 } } }, { id: '4', end: { won: {} } }].map(x => [x.id, x]));
    assert.equal(fillEnds(mine, read), 1);
    assert.deepEqual(mine, [{ id: '1', pre: ['kept'], end: { won: { 1: 2 } } }, { id: '2', end: { won: { 0: 9 } } }, { id: '3' }]);
    assert.equal(fillEnds(mine, read), 0);
    assert.equal(fillEnds(undefined, read), 0);
    // dropping the file again helps an old session, and nobody else
    assert.match(noEnd({}), /Drop your hand history file/);
    assert.match(noEnd({ typed: true }), /CHANGE THIS HAND/);
    assert.equal(noEnd({ end: null, odd: 'the amounts do not add up' }), 'How this hand ended cannot be read from its file: the amounts do not add up.');
    assert.equal(noEnd({ end: null }), 'How this hand ended cannot be read from its file.');
    assert.equal(endsText(0, []), '');
    assert.equal(endsText(1, ['A']), 'The hand in “A” now shows how it ended, at the last step of the replay. What was checked is kept.');
    assert.equal(endsText(16290, ['NL10 3 Mar to 10 Dec 2026']), '16,290 hands in “NL10 3 Mar to 10 Dec 2026” now show how they ended, at the last step of the replay. What was checked is kept.');
    assert.equal(endsText(30, ['a', 'b']), '30 hands in 2 sessions now show how they ended, at the last step of the replay. What was checked is kept.');
  }
}
// ----- a preflop game that is far from solved gets a tag -----
{
  const { gameGap, roughTag, ROUGH_GAP } = await import('../web/js/my_hands.js');
  const rough = { publication: { gap_total: 1.0877 }, seats: [{ profile: null, frozen: false }] };
  const seat = (buckets, more = {}) => ({ ...rough, seats: [...rough.seats, { profile: { name: 'whale', buckets, ...more }, frozen: false }] });
  assert.equal(gameGap(rough), 1.0877);
  assert.match(roughTag(1.0877), /could still gain 1\.1 bb a hand .*RE-SOLVE.*>rough solve</);
  assert.match(roughTag(0.074), /could still gain 0\.07 bb/);
  // Practice says what it means there
  assert.match(roughTag(1, 'So its answers are rough.'), /less than 0\.005\. So its answers are rough\.">rough solve</);
  // close enough, not measured, or no word about it: nothing is said
  for (const gap of [ROUGH_GAP, 0.0049, 0, null, undefined]) assert.equal(roughTag(gap), '');
  assert.equal(gameGap({ ...rough, publication: { gap_total: null } }), 0);
  assert.equal(gameGap({ config: {} }), 0);
  // a player model or a frozen seat is not in the sum, so it does not hide a rough solve
  assert.equal(gameGap(seat([{}, {}, {}, {}, {}])), 1.0877);
  assert.equal(gameGap(seat([null, {}, {}, {}, {}], { response: { adaptive_from: 0.25 } })), 1.0877);
  // one that rules only some of its seat's play is, with what the seat gives away there
  assert.equal(gameGap(seat([null, {}, {}, {}, {}])), 0);
  const held = seat([null, {}, {}, {}, {}]);
  held.seats[1].frozen = true;
  assert.equal(gameGap(held), 1.0877);
}
console.log('hand words: ok');
