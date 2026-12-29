import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { ALL_IN_COUNTS, answerTo, editPostflopBoxes, editPostflopStats, hasContextualBetting, postflopBoxes, rootBettingEvidence, usualFoldToPot } from '../web/js/postflop_context.js';
import { api } from '../web/js/api.js';

const stats = {
  cbet: [60, 50, 40], fold_to_bet: [40, 45, 50], raise_bet: 8, donk: 25.25, bet_size: 'min',
  contextual_betting: { version: 1, source: 'test histories', cells: [
    { street: 0, kind: 'donk', pot_type: 'three_bet_plus', opportunities: 100, bets: 5 },
  ] },
};
const edited = editPostflopStats(stats, { raise_bet: 10, bet_size: 'max' });
assert.deepEqual(edited.contextual_betting, stats.contextual_betting);
assert.notEqual(edited.contextual_betting, stats.contextual_betting);
edited.contextual_betting.cells[0].bets = 12;
assert.equal(stats.contextual_betting.cells[0].bets, 5, 'editing a copy must not change original source evidence');
assert.equal(edited.raise_bet, 10);
assert.equal(hasContextualBetting(stats), true);
assert.equal(hasContextualBetting({ donk: 25.25 }), false);

// lead %, stab % and the usual bet: a profile from before those boxes
const old = { cbet: [90, 80, 70], fold_to_bet: [18, 22, 28], raise_bet: 22, donk: 30, bet_size: 'max' };
assert.deepEqual(postflopBoxes(old), { lead: 30, stab: 30, betPct: '', foldPot: '', betEmpty: 'largest' });
assert.equal(postflopBoxes({ ...old, bet_size: 'min' }).betEmpty, 'smallest');
// untouched boxes leave it exactly as it was (it keeps playing the same)
const untouched = editPostflopBoxes(old, { raise_bet: 25 }, { lead: '30', stab: '30', betPct: '' });
assert.deepEqual(untouched, { ...old, raise_bet: 25 });
// one edited rate writes both, so neither falls back to the old number alone
const split = editPostflopBoxes(old, {}, { lead: '8', stab: '30', betPct: '' });
assert.deepEqual([split.lead, split.stab, split.donk, split.bet_pct], [8, 30, 30, undefined]);
// a usual bet takes over from smallest / largest; emptying the box goes back
const sized = editPostflopBoxes(split, {}, { lead: '8', stab: '30', betPct: '75' });
assert.deepEqual([sized.lead, sized.stab, sized.bet_pct, sized.bet_size], [8, 30, 75, 'max']);
assert.deepEqual(postflopBoxes(sized), { lead: 8, stab: 30, betPct: 75, foldPot: '', betEmpty: 'largest' });
assert.equal('bet_pct' in editPostflopBoxes(sized, {}, { lead: '8', stab: '30', betPct: '' }), false);
// a split profile stays split, an emptied rate keeps its last value, rates clamp
const kept = editPostflopBoxes(sized, {}, { lead: '', stab: '140', betPct: 'x' });
assert.deepEqual([kept.lead, kept.stab, kept.bet_pct], [8, 100, 75]);
// the fold to a pot-size bet: a number of its own, or empty for most players'
const boxes = { lead: '30', stab: '30', betPct: '' };
assert.equal(editPostflopBoxes(old, {}, { ...boxes, foldPot: '55' }).fold_to_pot, 55);
assert.equal(editPostflopBoxes(old, {}, { ...boxes, foldPot: '130' }).fold_to_pot, 100);
const measured = { ...old, fold_to_pot: 52.34 };
assert.equal(postflopBoxes(measured).foldPot, 52.3);
assert.equal(editPostflopBoxes(measured, {}, { ...boxes, foldPot: '52.3' }).fold_to_pot, 52.34, 'an untouched box keeps the measured number');
assert.equal('fold_to_pot' in editPostflopBoxes(measured, {}, { ...boxes, foldPot: '' }), false);
// what the empty box says is what the server plays: the same numbers
const rust = readFileSync(new URL('../crates/solver/src/query.rs', import.meta.url), 'utf8');
const page = readFileSync(new URL('../web/js/postflop_context.js', import.meta.url), 'utf8');
const three = readFileSync(new URL('../crates/solver/src/multiway/profile.rs', import.meta.url), 'utf8');
for (const name of ['USUAL_BET', 'SIZE_SENSE', 'RAISE_COUNTS', 'ALL_IN_COUNTS', 'THREE_LEFT']) {
  const there = (name === 'THREE_LEFT' ? three : rust).match(new RegExp(`const ${name}: [^=]+ = ([^;]+);`)), here = page.match(new RegExp(`const ${name} = ([^;]+);`));
  assert.deepEqual(JSON.parse(here[1]), JSON.parse(there[1]), name);
}
assert.equal(Math.round(usualFoldToPot([45, 45, 45])), 63);
assert.ok(usualFoldToPot([0, 0, 0]) < 2);
// who folds 45% to the usual flop bet folds 40% to 33% of the pot, 67% to the pot and 75% to an all-in of three times it (the change log's example)
assert.deepEqual([0.33, 1, 3 * ALL_IN_COUNTS].map(size => Math.round(100 * answerTo(size, 0, 0.45, 0.1).fold)), [40, 67, 75]);
// the usual bet: the player's own numbers. Of the hands that stay in, the same part raises at every size
assert.deepEqual(Object.values(answerTo(0.55, 1, 0.45, 0.11)).map(x => Math.round(1e6 * x) / 1e6), [0.45, 0.11]);
for (const size of [0.1, 1, 3]) { const a = answerTo(size, 2, 0.45, 0.11); assert.ok(Math.abs(a.raise / (1 - a.fold) - 0.2) < 1e-9); }
assert.deepEqual([answerTo(1, 0, 0, 0.3), answerTo(1, 0, 1, 0.3), answerTo(1, 0, 0.5, 0.8).raise], [{ fold: 0, raise: 0.3 }, { fold: 1, raise: 0 }, 1 - answerTo(1, 0, 0.5, 0).fold]);
// the measured evidence of a profile survives these edits too
assert.deepEqual(editPostflopBoxes(stats, {}, { lead: '25.3', stab: '25.3', betPct: '50' }).contextual_betting, stats.contextual_betting);

const calls = [];
globalThis.fetch = async (url, options) => {
  calls.push({ url, body: JSON.parse(options.body) });
  return { ok: true, json: async () => ({ locked: 1, rows: [] }) };
};
await api.profileLocks(0, stats, 1, 'three_bet_plus');
assert.equal(calls[0].body.pot_type, 'three_bet_plus');
assert.deepEqual(calls[0].body.stats.contextual_betting, stats.contextual_betting);
await api.profileLocks(0, stats, 1);
assert.equal(calls[1].body.pot_type, null, 'legacy transfers must not invent a pot context');
await api.reportsRun({ name: 'context fixture', villain: { player: 0, stats, aggressor: 1, pot_type: 'three_bet_plus' } });
assert.deepEqual(calls[2].body.villain.stats.contextual_betting, stats.contextual_betting);
assert.equal(calls[2].body.villain.pot_type, 'three_bet_plus');

const fallback = rootBettingEvidence({ kind: 'donk', opportunities: 0, observed: null, target: 0.02, achieved: 0.02 });
assert.match(fallback, /Root/);
assert.doesNotMatch(fallback, /observed/);
assert.match(rootBettingEvidence({ kind: 'donk', opportunities: 100, observed: 5, target: 2, achieved: 1.8 }), /observed 5.0%.*target 2.0%.*achieved 1.8%/);
console.log('Contextual evidence survives model edits and Browse/report requests; missing context and evidence labels passed.');
