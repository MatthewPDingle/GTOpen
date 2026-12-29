// Another spot is built or loaded while Browse still reads a decision of the one before (web/js/browse.js): nothing of
// the old one is taken over, also not its boxes above the chart. And one that is built while Browse is open is read at once.
// node tools/test_browse_reset.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, wait } from './mini_dom.mjs';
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

const tab = new El('main');
tab.id = 'view-browse';
document.body.append(tab);
b.path = [{ type: 'action', index: 0 }];
const going = b.refresh().catch(() => { painted = true; });   // (this page has nothing to draw on)
b.reset();
await going;
assert.deepEqual([b.view, b.path, b.line, b.lineHistory, painted], [null, [], [], null, false]);
// what is drawn on the page is still of the old one: out of sight until a decision of the new one is there
assert.ok(tab.classList.contains('unread'));
await b.refresh().catch(() => {});
assert.ok(b.view && !tab.classList.contains('unread'));
const css = readFileSync(new URL('../web/css/app.css', import.meta.url), 'utf8');
assert.match(css, /#view-browse\.unread :is\(#history-wrap, #browse-matrix, #matrix-legend, \.browse-right\) \{ visibility: hidden; \}/);

// ----- REBUILD & SOLVE is in the top bar, so Browse can be the page that is open (web/js/app.js) -----
{
  const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  const part = name => { const at = app.indexOf(name), end = app.indexOf('\n}\n', at) + 3; assert.ok(at > 0 && end > at); return app.slice(at, end); };
  const did = [], page = {
    $: id => ({ classList: { contains: () => id === `view-${page.open}` }, scrollIntoView() {}, value: '1' }), open: 'browse', state: {}, localStorage: { setItem() {} },
    api: {
      buildSpot: async () => { if (page.refused) throw new Error('too large'); did.push('built'); return {}; }, locks: async () => [],
      solve: async () => { if (page.fails) throw new Error('busy'); did.push('solving'); },
    },
    browser: { reset() {}, refresh: () => did.push('Browse'), setPositions() {} }, editor: { settle() {} }, currentSpotRequest: () => ({ range_oop: 'AA', range_ip: 'KK' }), spotFingerprint: () => page.setup,
    firstSlot: () => 0, spotPlayerCount: () => 2,
    setup: 'a flop', refused: false, fails: false, labCheckedFor: null, positionsReady: null, solveErrorShown: '', solveTarget: null, browseOpener: null, lastTouch: 0,
  };
  for (const name of ['refreshSession', 'clearError', 'toast', 'pollStatus', 'isThreeWay', 'positionNames', 'updateIps', 'reportError', 'spotPlayers', 'startPolling']) page[name] = () => {};
  const [buildTree, startSolve] = new Function('page', `with (page) { ${part('async function buildTree(')} ${part('async function startSolve(')} return [buildTree, startSolve]; }`)(page);
  const after = async (what, more = {}) => { Object.assign(page, more); await what(); return did.splice(0).join(', '); };
  // one read of a new tree can take as long as a round, and a solve that starts meanwhile waits for it
  assert.equal(await after(startSolve), 'built, solving, Browse', 'the solve starts first');
  assert.equal(await after(startSolve), 'solving', 'the same tree: Browse goes on showing it');
  assert.equal(await after(startSolve, { setup: 'another flop', fails: true }), 'built, Browse', 'no solve, but the tree is a new one');
  assert.equal(await after(buildTree), 'built, Browse', 'gone to Browse before the tree was there');
  assert.equal(await after(buildTree, { open: 'setup' }), 'built', 'the tab reads it when it is opened');
  assert.equal(await after(startSolve, { setup: 'a third flop', fails: false }), 'built, solving');
  assert.equal(await after(startSolve, { open: 'browse', setup: 'a fourth flop', refused: true }), '', 'the tree before is still there, and Browse shows it');
}

console.log('browse reset: ok');
