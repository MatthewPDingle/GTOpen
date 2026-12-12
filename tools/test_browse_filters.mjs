// Browse: with a filter on, or the pointer on a filter row, a grid cell is
// built from the combos that match only (web/js/browse.js). AKs on a board
// with three spades: the flush combo bets, the other three check, so the
// whole cell is mostly check while its flush is all bet.
import assert from 'node:assert/strict';
import { Browser } from '../web/js/browse.js';
import { cardFromString, comboIndex } from '../web/js/cards.js';
import { classify, suitTags } from '../web/js/classify.js';

const board = ['Ts', '8s', '6s', '5c'].map(cardFromString);
const combo = (a, b, strategy, ev, eq, reach = 1) => {
  const c1 = cardFromString(a), c2 = cardFromString(b);
  return { c1, c2, reach, weight: 1, strategy, ev, eq };
};
const hands = [
  combo('As', 'Ks', [0, 1], 30, 0.99),      // the nut flush: bets
  combo('Ah', 'Kh', [1, 0], 4, 0.3),
  combo('Ad', 'Kd', [1, 0], 4, 0.3),
  combo('Ac', 'Kc', [1, 0], 4, 0.3),
  combo('9h', '9d', [0.5, 0.5], 10, 0.6),   // a pair, no flush
];
const P = Browser.prototype;
const mk = (over = {}) => ({
  view: { node_type: 'action', player: 0, actions: [{ label: 'Check' }, { label: 'Bet' }], players: [{ hands }] },
  mode: 'strategy',
  boardSet: new Set(board),
  handIdx: [new Map(hands.map((h, i) => [comboIndex(h.c1, h.c2), i]))],
  cats: [hands.map(h => ({ ...classify(board, h.c1, h.c2, h.eq), suits: suitTags(h.c1, h.c2) }))],
  filterMode: 'include', filterCats: new Set(), filterSuits: new Set(), filterPreview: null,
  handsFor() { return hands; },
  presence: h => h.reach,
  filtersActive: P.filtersActive, handMatches: P.handMatches,
  previewMatches: P.previewMatches, gridShows: P.gridShows,
  cellAgg: P.cellAgg, cellCombosData: P.cellCombosData,
  ...over,
});
const AKs = [0, 1], P99 = [5, 5];
const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg}: ${a} vs ${b}`);

{
  const b = mk();
  assert.equal(b.cats[0][0].made, 'flush', 'the spade combo is a flush');
  const all = b.cellAgg(...AKs, 0);
  near(all.strat[1], 0.25, 'no filter: every combo counts');
  assert.equal(all.present, 4);
}
{
  // INCLUDE Flush: the cell is the flush combo alone
  const b = mk({ filterCats: new Set(['flush']) });
  const a = b.cellAgg(...AKs, 0);
  near(a.strat[1], 1, 'the flush always bets');
  near(a.ev, 30, 'the number is the flush combo\'s too');
  near(a.eq, 0.99, 'and so is the equity');
  assert.equal(a.present, 1);
  assert.equal(a.total, 4, 'the fill height still counts all four combos');
  assert.deepEqual(b.cellCombosData(...AKs, 0).map(c => c.combo), ['AsKs']);
  assert.equal(b.cellAgg(...P99, 0).present, 0, 'a hand with no flush is left out');
}
{
  // EXCLUDE Flush: the other three combos
  const b = mk({ filterCats: new Set(['flush']), filterMode: 'exclude' });
  const a = b.cellAgg(...AKs, 0);
  near(a.strat[1], 0, 'without the flush the hand checks');
  near(a.ev, 4, 'EV without the flush');
  assert.equal(a.present, 3);
  assert.equal(b.cellAgg(...P99, 0).present, 1);
}
{
  // a suit filter, and a suit with a hand group together
  const hearts = mk({ filterSuits: new Set(['s2']) });
  assert.deepEqual(hearts.cellCombosData(...AKs, 0).map(c => c.combo), ['AhKh']);
  const both = mk({ filterSuits: new Set(['s2']), filterCats: new Set(['flush']) });
  assert.equal(both.cellAgg(...AKs, 0).present, 0, 'a heart flush does not exist here');
  const two = mk({ filterCats: new Set(['flush', mk().cats[0][4].made]) });
  assert.equal(two.cellAgg(...AKs, 0).present, 1);
  assert.equal(two.cellAgg(...P99, 0).present, 1, 'two hand groups: either one');
}
{
  // the pointer on the Flush row: the same cell as with the filter on,
  // without any filter set
  const b = mk({ filterPreview: { type: 'cat', key: 'flush' } });
  const a = b.cellAgg(...AKs, 0, true);
  near(a.strat[1], 1, 'preview: the flush combo alone');
  assert.equal(a.present, 1);
  assert.deepEqual(b.cellCombosData(...AKs, 0, true).map(c => c.combo), ['AsKs']);
  near(b.cellAgg(...AKs, 0).strat[1], 0.25, 'a dimmed cell keeps the whole hand');
  // the row's group alone, whatever filters are on
  const ex = mk({ filterPreview: { type: 'cat', key: 'flush' },
                  filterCats: new Set(['flush']), filterMode: 'exclude' });
  assert.equal(ex.cellAgg(...AKs, 0, true).present, 1);
  // a suit button
  const s = mk({ filterPreview: { type: 'suit', key: 's3' } });
  assert.deepEqual(s.cellCombosData(...AKs, 0, true).map(c => c.combo), ['AsKs']);
}
{
  // A WHY row is a filter too. Its kinds of hand are the WHY tab's own: a
  // hand counts once, under its made hand, or under its draw when it has
  // nothing else. So "Gutshots" there leaves out 99, a pair with a gutshot,
  // which the FILTERS tab's Gutshot row keeps.
  assert.equal(mk({ filterCats: new Set(['gutshot']) }).cellAgg(...P99, 0).present, 1);
  assert.equal(mk({ filterCats: new Set(['kind:gutshot']) }).cellAgg(...P99, 0).present, 0);
  assert.equal(mk({ filterCats: new Set(['kind:underpair']) }).cellAgg(...P99, 0).present, 1);
  const ace = mk({ filterCats: new Set(['kind:ace_high']) });
  assert.deepEqual(ace.cellCombosData(...AKs, 0).map(c => c.combo), ['AcKc', 'AdKd', 'AhKh']);
  near(ace.cellAgg(...AKs, 0).strat[1], 0, 'ace high checks; the flush is left out');
  // with a FILTERS row: either one; EXCLUDE turns it round
  const two = mk({ filterCats: new Set(['kind:ace_high', 'flush']) });
  assert.equal(two.cellAgg(...AKs, 0).present, 4);
  const ex = mk({ filterCats: new Set(['kind:ace_high']), filterMode: 'exclude' });
  assert.deepEqual(ex.cellCombosData(...AKs, 0).map(c => c.combo), ['AsKs']);
  // the pointer on a WHY row
  const pv = mk({ filterPreview: { type: 'cat', key: 'kind:ace_high' } });
  assert.equal(pv.cellAgg(...AKs, 0, true).present, 3);
  assert.equal(pv.cellAgg(...P99, 0, true).present, 0);
}

console.log('browse filters: ok');
