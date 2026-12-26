// A checked hand whose flop could not be solved again keeps its check
// (web/js/my_hands.js): node tools/test_hand_refresh.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import { rowsOf, refreshNote, summaryOf, syncRunningResults } from '../web/js/my_hands.js';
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

// poll() session-switch race: switching sessions while handsGet is in flight
// must not overwrite the newly selected session's results or marks
{
  let resolveFetch;
  const sessionBResults = { hB: { ok: true } };
  const S = { name: 'session-a', results: {} };
  let marks = 0, rebuilt = 0, rendered = 0;
  const pending = syncRunningResults(S, 'session-a', {
    fetchResults: () => new Promise(res => { resolveFetch = res; }),
    canMark: () => true,
    takeMarks: () => { marks++; },
    rebuild: () => { rebuilt++; },
    renderList: () => { rendered++; },
  });
  // user switches to session-b before session-a's handsGet returns
  S.name = 'session-b';
  S.results = sessionBResults;
  resolveFetch({ results: { hA: { ok: true } }, notes: { hA: { note: 'stale' } } });
  assert.equal(await pending, false, 'stale poll reply ignored after session switch');
  assert.deepEqual(S.results, sessionBResults, 'newly selected session results stay intact');
  assert.equal(marks, 0);
  assert.equal(rebuilt, 0);
  assert.equal(rendered, 0);

  // same session still selected: results, marks, rebuild and renderList apply
  const S2 = { name: 'session-a', results: {} };
  let seenNotes = null;
  const applied = await syncRunningResults(S2, 'session-a', {
    fetchResults: async () => ({ results: { hA: { ok: true } }, notes: { hA: { note: 'ok' } } }),
    canMark: () => true,
    takeMarks: n => { seenNotes = n; marks++; },
    rebuild: () => { rebuilt++; },
    renderList: () => { rendered++; },
  });
  assert.equal(applied, true);
  assert.deepEqual(S2.results, { hA: { ok: true } });
  assert.deepEqual(seenNotes, { hA: { note: 'ok' } });
  assert.equal(marks, 1);
  assert.equal(rebuilt, 1);
  assert.equal(rendered, 1);
}

console.log('hand refresh: ok');
