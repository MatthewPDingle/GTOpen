// Another spot is built or loaded while Browse still reads a decision of the one before (web/js/browse.js): nothing of
// the old one is taken over, also not its boxes above the chart.
// node tools/test_browse_reset.mjs
import assert from 'node:assert/strict';
import { reply, wait } from './mini_dom.mjs';
import { Browser } from '../web/js/browse.js';

const hand = { c1: 0, c2: 1, reach: 1, valid: 1, ev: 1, eq: 0.5, strategy: [1] };
const old = { node_type: 'action', player: 0, board: ['Ah', 'Kd', '2c'], actions: [{ kind: 'check', label: 'Check' }], history: ['the old line'], players: [{ hands: [hand] }, { hands: [hand] }] };
globalThis.fetch = async url => { await wait(5); return reply(200, String(url).endsWith('/node') ? old : []); };

const b = Object.assign(Object.create(Browser.prototype), {
  els: { matrix: { style: {} }, pot: { textContent: '' } }, path: [], line: [], lineHistory: null, view: null, handIdx: [], player: 0,
  _refreshGen: 0, _exploitGen: 0, lockSel: new Set(), lockLabels: [], lockCells: new Map(), filterCats: new Set(), filterSuits: new Set(), live: {},
});
// the painting needs a page
for (const f of ['hideHandPop', 'renderEmptyState', 'renderLocksBar', 'saveLockCells', 'dropWhy', 'pruneLockCells', 'setLockHistory', 'fail']) b[f] = () => {};
let painted = false;
for (const f of ['renderHistory', 'renderVillainLocks', 'renderActions', 'renderMatrix', 'renderLegend', 'renderHandsPanel', 'buildEqCurves', 'renderEqStats', 'drawEquityChart', 'syncSegs']) b[f] = () => { painted = true; };

b.path = [{ type: 'action', index: 0 }];
const going = b.refresh().catch(() => { painted = true; });   // (this page has nothing to draw on)
b.reset();
await going;
assert.deepEqual([b.view, b.path, b.line, b.lineHistory, painted], [null, [], [], null, false]);

console.log('browse reset: ok');
