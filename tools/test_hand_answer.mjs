// My Hands, ANSWER: what to do about a bet the solve hardly ever makes, against
// a balanced player and one who bets strong hands only (web/js/hand_answer.js).
import assert from 'node:assert/strict';
import { answerOf, canAnswer, ANSWER_LEVEL } from '../web/js/hand_answer.js';
import { handPanel } from '../web/js/hand_panel.js';

const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} vs ${b}`);
const ACTS = [{ kind: 'fold', label: 'Fold', amount: 0 }, { kind: 'call', label: 'Call', amount: 30.3 }, { kind: 'raise', label: 'All-in 86.92', amount: 86.92 }];
// a set (8 * 5) and a pair, as the worker writes kinds; 22 and AA as cells
const opp = { kinds: [40, 6000, 88, 4000], cells: [0, 2500, 168, 7500] };
const cut = (balanced, strong, extra = {}) => ({
  street: 0, who: 'other', action: 'Raise 30.30', freq: 0.0435, eq: 0.6,
  answer: {
    share: 0.12, pot: 66, actions: ACTS, chosen: 0,
    balanced: { freqs: [0.5, 0.4, 0.1], evs: balanced, eq: 0.41, opp },
    strong: { freqs: [0.8, 0.18, 0.02], evs: strong, eq: 0.12, opp },
    ...extra,
  },
});

// ----- which decisions have one -----
{
  const e = { d: null, cut: { street: 0, who: 'other', action: 'Raise 30.30' } };
  assert.equal(canAnswer(e), true);
  assert.equal(canAnswer({ ...e, cut: { ...e.cut, action: 'All-in 80' } }), true);
  // a check, a call or a fold is no bet; a checked decision needs no answer;
  // three players on the flop are not solved for
  assert.equal(canAnswer({ ...e, cut: { ...e.cut, action: 'Check' } }), false);
  assert.equal(canAnswer({ ...e, d: {} }), false);
  assert.equal(canAnswer({ ...e, cut: { ...e.cut, seat: 2 } }), false);
  assert.equal(canAnswer({ d: null }), false);
  assert.ok(ANSWER_LEVEL > 0);
}

// ----- a fold that is right against both, by more than is in doubt -----
{
  const m = answerOf(cut([10, 7, 2], [10, -1.4, -20]));
  assert.equal(m.head, 'your fold is fine either way');
  assert.deepEqual(m.rows.map(r => [r.key, r.best, r.gives]), [['balanced', 0, 0], ['strong', 0, 0]]);
  // in bb more than a fold; a raise the range hardly makes has no number
  m.rows[0].over.forEach((x, i) => near(x, [0, -3, -8][i]));
  near(m.rows[1].over[1], -11.4);
  assert.equal(m.rows[1].over[2], null);
  // the hands, most of them first
  assert.deepEqual(m.rows[0].hands.kinds.map(k => k.share), [0.6, 0.4]);
  assert.equal(m.rows[0].hands.cells.find(c => c.label === 'AA').tall, 1);
  assert.equal(m.rows[0].hands.rest, null);
}

// ----- the answer turns on the player -----
{
  const m = answerOf(cut([10, 13, 9], [10, -1.4, -20]));
  assert.equal(m.head, 'call if they bluff too, fold if they only have strong hands');
  near(m.rows[0].gives, 3);
  assert.equal(m.rows[1].gives, 0);
}

// ----- within 2% of the pot of the best is no mistake -----
{
  const m = answerOf(cut([10, 11.3, 9], [10, -1.4, -20]));
  assert.equal(m.head, 'your fold is fine either way');
  assert.deepEqual(m.rows.map(r => [r.best, r.gives, r.even]), [[1, 0, 'call'], [0, 0, null]]);
  assert.equal(answerOf(cut([10, 11.4, 9], [10, 12, -20])).head, 'call either way');
  // the best is the highest number shown, also a call the range hardly makes;
  // a raise it hardly makes has none
  const rare = cut([10, 15, 14], [10, 12, 30]);
  rare.answer.balanced.freqs = [0.5, 0.01, 0.49];
  assert.deepEqual(answerOf(rare).rows.map(r => r.best), [1, 1]);
  assert.equal(answerOf(cut([10, 9, 12], [10, 9, 12], { chosen: 2 })).head, 'your all-in is fine either way');
}

// ----- nothing to show -----
{
  assert.equal(answerOf(null), null);
  assert.equal(answerOf({ street: 0 }), null);
  assert.equal(answerOf({ answer: { failed: 'no room' } }), null);
}

// ----- the block -----
{
  const fold = { odds: false, why: false, sizes: false, answer: false };
  const panel = handPanel({ level: () => ANSWER_LEVEL, fold });
  const html = panel.answer(cut([10, 13, 9], [10, -1.4, -20]), 'BTN');
  for (const t of ['If BTN raises with', '+3.0', '−11.4', 'you gave up 3.0 bb', 'your play is fine', 'YOU']) assert.ok(html.includes(t), t);
  // every choice, and the two players, explain themselves
  assert.ok(html.includes('The 12% of their hands') && html.includes('raises here 4% of the time') && html.includes('Your cards win 41% of the time'), html);
  assert.ok(panel.answer(cut([10, 11, 9], [10, -1.4, -20]), 'BTN').includes('about even with a call'));
  assert.equal(panel.answer({ street: 0 }, 'BTN'), '');
  fold.answer = true;
  const shut = panel.answer(cut([10, 13, 9], [10, -1.4, -20]), 'BTN');
  assert.ok(shut.includes('call if they bluff too') && !shut.includes('+3.0'));
}
console.log('hand_answer: ok');
