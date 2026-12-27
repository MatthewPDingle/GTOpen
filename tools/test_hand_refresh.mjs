// A checked hand whose flop could not be solved again keeps its check
// (web/js/my_hands.js): node tools/test_hand_refresh.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import { rowsOf, refreshNote, summaryOf } from '../web/js/my_hands.js';
import { decisionRows } from '../web/js/hand_panel.js';
import { oldRules } from '../web/js/hand_why.js';

const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
const hand = hands[0];
const split = v => ({ v, base: 0, target: 1, parts: [{ part: 'draw', ev: 0.2, hands: [] }] });
// a check as WHY's rules 2 left it: the user lost 0.8 bb on the flop
const decision = v => ({
  street: 0, actions: [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 3' }], chosen: 0,
  freqs: [0.4, 0.6], mine: [0, 1], held: 1, evs: [1, 1.8], loss: 0.8, whys: [split(v)],
});
const old = { ok: true, exploit_pct: 0.29, decisions: [decision(2)], cut: null };
const doc = { hands: [hand], pre: { [hand.id]: { decisions: [], cut: null } }, jobs: { [hand.id]: { id: hand.id } } };
const row = flop => rowsOf(doc, { [hand.id]: flop })[0];
const pick = r => ({ lost: r.lost, tag: r.tag, why: r.why, any: r.any, worst: r.worst?.d });

const before = row(old);
assert.equal(before.lost, 0.8);
assert.equal(refreshNote(before.flop), null);

// left out for want of room, or an error: the row reads as before, the
// failure is a line of its own, and the WHY button is still offered
const failures = {
  skip: { left: 'gpu', error: 'This flop needs about 40 GB on the graphics card, and 30 GB of its 32 GB are free.' },
  error: { error: 'the tree is too large (900 MB of solver data, cap 500 MB)' },
};
for (const [kind, refresh_failed] of Object.entries(failures)) {
  const r = row({ ...old, refresh_failed });
  assert.deepEqual(pick(r), pick(before), kind);
  assert.equal(summaryOf(doc, [r]).waiting, 0, `${kind}: CHECK THE REST has nothing to do`);
  assert.ok(r.entries.some(e => oldRules(e.d)), `${kind}: it can be tried again`);
  const note = refreshNote(r.flop);
  assert.match(note.text, /The earlier check is kept\.$/);
  assert.match(note.text, kind === 'skip' ? /did not fit on the graphics card/ : /could not be solved again/);
}
assert.match(refreshNote({ ...old, refresh_failed: failures.skip }).tip, /^This flop needs about 40 GB .* are free\. Try again once/);
assert.equal(refreshNote({ ...old, refresh_failed: failures.error }).tip,
  'The tree is too large (900 MB of solver data, cap 500 MB). You can try again.');

// solved again: the new check, and nothing about a failure
const done = row({ ok: true, exploit_pct: 0.28, decisions: [{ ...decision(3), loss: 0.7 }], cut: null });
assert.equal(done.lost, 0.7);
assert.equal(refreshNote(done.flop), null);

// a hand that was never solved still says why in its row
assert.equal(row({ ok: false, ...failures.error }).tag, 'flop not solved');
assert.equal(row({ ok: false, ...failures.skip }).tag, 'too big for the GPU');
assert.equal(refreshNote({ ok: false, ...failures.error }), null);

// kept by 1.72.4 or older: the user called where these cards should fold and the
// range folds only 4% of the time. The list and the opened hand now agree.
{
  const call = {
    street: 0, actions: [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }, { kind: 'raise', label: 'Raise 9' }], chosen: 1,
    freqs: [0.04, 0.86, 0.1], mine: [1, 0, 0], held: 1, evs: [0, -2.5, -4], loss: 0,
  };
  const kept = { ok: true, decisions: [call], cut: null };
  const r = row(kept);
  assert.equal(r.lost, 2.5);
  assert.equal(r.worst.d.loss, 2.5);
  assert.deepEqual(decisionRows(r.worst.d).map(x => x[3]), ['4.0 bb', '2.5 bb', 'best']);
  assert.equal(call.loss, 0, 'what is stored is left alone');
  // the fold itself gave nothing up, and before the flop its price is not rough
  assert.equal(row({ ...kept, decisions: [{ ...call, chosen: 0 }] }).lost, 0);
  const pre = { ...call, street: 'pre', freqs: [0, 0.9, 0.1] };
  const before = d => rowsOf({ ...doc, pre: { [hand.id]: { decisions: [d], cut: null } }, jobs: {} }, {})[0].entries.find(e => e.d).d;
  assert.equal(before({ ...pre, chosen: 0, rough: true }).rough, false);
  assert.equal(before({ ...pre, rough: true }).rough, true);
  assert.equal(before(pre).loss, 2.5);
  // a fold the range does take was graded right
  const right = { ...call, freqs: [0.3, 0.6, 0.1], loss: 2.5 };
  assert.equal(row({ ...kept, decisions: [right] }).worst.d, right);
}

console.log('hand refresh: ok');
