// node tools/test_trust_load.mjs
// Opening a saved solve is a read. Posting the dial again would restart it.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, words } from './mini_dom.mjs';
import { Browser } from '../web/js/browse.js';
import { initTrust, trustPercent } from '../web/js/trust.js';
import { initPreflopLab } from '../web/js/preflop_lab.js';

const edits = [];
for (const trust of [0, 0.1, 0.37123457, 0.375, 0.99999994, 1]) {
  const saved = Math.fround(trust);
  assert.equal(Math.fround(trustPercent(saved) / 100), saved);
}
const slider = panel => panel.querySelector('.trust-slider');
const level = (panel, pct) => {
  assert.equal(panel.classList.contains('hidden'), false);
  assert.equal(slider(panel)?.value, String(pct));
  assert.equal(slider(panel).getAttribute('step'), pct % 5 === 0 ? '5' : Number.isInteger(pct) ? '1' : 'any');
  assert.equal(panel.querySelector('.trust-val').textContent, pct + '%');
};

// A .gto on another machine has the profile locks but no Lab export.
// The lock list must suffice even when lock history is unavailable.
{
  let profile = [0, 3];
  const view = { node_type: 'action', player: 0, board: ['Ah', 'Kd', '2c'],
    pot: 20, put: [10, 10], history: [], players: [{ hands: [] }, { hands: [] }] };
  globalThis.fetch = async url => {
    if (url === '/api/node') return reply(200, view);
    if (url === '/api/locks') return reply(200, []);
    if (url === '/api/locks/list') return reply(200, { locks: [], profile });
    if (url === '/api/trust') edits.push(url);
    return reply(404, {});
  };
  const panel = new El('div'), bar = new El('div');
  const b = Object.assign(Object.create(Browser.prototype), {
    els: { pot: new El('div') }, locksBar: bar, lockCells: new Map(), lockSel: new Set(),
    preflop: null, player: 0, path: [], line: [], _refreshGen: 0, _exploitGen: 0,
  });
  for (const f of ['hideHandPop', 'renderEmptyState', 'dropWhy', 'pruneLockCells', 'saveLockCells',
    'renderHistory', 'renderActions', 'renderMatrix', 'renderLegend', 'renderHandsPanel',
    'buildEqCurves', 'renderEqStats', 'drawEquityChart', 'syncSegs', 'clearPendingAfterSolve']) b[f] = () => {};
  const dial = initTrust(panel, {
    villain: () => b.villainLocked, posLabel: p => b.posLabel(p),
    onChange: () => b.renderLocksBar(), toast: assert.fail,
  });
  b.onVillainLocksChange = () => dial.refresh();
  b.modelDial = () => dial.chip();
  b.onModelChip = () => dial.toggle();
  for (const [trust, pct] of [[0.5, 50], [0, 0], [Math.fround(0.37), 37], [0.375, 37.5], [undefined, 100]]) {
    b.reset();
    dial.reset();
    dial.update({ state: 'done', trust });
    await b.refresh();
    const chip = bar.querySelector('.lb-chip.model .lb-go');
    assert.ok(chip && words(chip).includes('trust ' + pct + '%'));
    await chip.click();
    level(panel, pct);
    profile = profile.slice().reverse();
  }
  profile = [0, 0];
  await b.refresh();
  assert.equal(dial.chip(), null);
  assert.ok(panel.classList.contains('hidden'));
}

// Run the Lab's real page adoption and LOAD paths, including a partially
// dragged dial and fallback to /status on a server with the old replies.
{
  const web = f => readFileSync(new URL('../web/' + f, import.meta.url), 'utf8');
  document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
  const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)]
    .map(m => [m[1], document.getElementById(m[2])]));
  const config = { positions: ['BTN', 'SB', 'BB'], posts: [0, 0.5, 1], stack: 20,
    open_raises: [2.5], raise_mults: [3], max_raises: 2, add_allin: true, realization: 'raw' };
  const seats = [{ frozen: false }, { frozen: true, profile: { name: 'Maniac' } }, { frozen: true }];
  const game = { config, seats, iteration: 15 };
  let status = { state: 'stopped', iteration: 15, hero: 0, trust: 0.5, trust_seats: [1] };
  let loaded;
  const errors = [];
  const posts = [];
  globalThis.fetch = async (url, opts = {}) => {
    const path = String(url).split('?')[0];
    // Node and size queries are also POSTs. Only count changes to the game.
    if (opts.method === 'POST' && path.startsWith('/api/preflop/') &&
        !['/api/preflop/node', '/api/preflop/estimate'].includes(path)) posts.push(path);
    if (path === '/api/preflop/session') return reply(200, { ...game, ...status });
    if (path === '/api/preflop/load') return reply(200, loaded);
    if (path === '/api/preflop/status') return reply(200, status);
    if (path === '/api/preflop/trust') edits.push(path);
    if (path === '/api/preflop/estimate') return reply(200, { ok: true, nodes: 100, mem_bytes: 10000 });
    if (path === '/api/preflop/capabilities') return reply(200, {});
    if (path === '/api/preflop/node') {
      const actions = [{ kind: 'fold', label: 'Fold', freq: 1 }];
      const at = { kind: 'action', actor: 0, actor_pos: 'BTN', pot: 1.5, actions };
      return reply(200, { ...at, positions: config.positions, live: [true, true, true], invested: config.posts,
        reach: Array(169).fill(1), reach_prob: 1, strategy: Array(169).fill(1), locks: [], history: [at] });
    }
    return reply(200, []);
  };
  initPreflopLab({ els, onExport() {}, onExport3() {}, gotoSetup() {},
    toast: (msg, bad) => { if (bad) errors.push(msg); } });
  await until('adopted hero session', () => els.buildInfo.textContent === 'session resumed');
  level(els.trust, 50);
  assert.match(words(els.trust), /applies to SB/);
  const oldSlider = slider(els.trust);
  oldSlider.value = '75';
  await oldSlider.fire('input');
  level(els.trust, 75);
  const load = async out => {
    loaded = out;
    els.savedSel.value = 'trust';
    await els.savedSel.fire('change');
    assert.deepEqual(errors, []);
  };
  status = { ...status, trust: 0 };
  await load({ ...game, ...status });
  await oldSlider.fire('change'); // stale detached slider must not post /api/preflop/trust
  level(els.trust, 0);
  posts.length = 0;
  await els.solve.click();
  assert.deepEqual(posts, ['/api/preflop/solve'], 'RE-SOLVE keeps the loaded hero, table, and dial');
  assert.deepEqual(errors, []);
  status = { ...status, trust: 0.37 };
  await load(game);
  level(els.trust, 37);
  status = { ...status, trust: 0.375 };
  await load({ ...game, ...status });
  level(els.trust, 37.5);
  status = { state: 'stopped', iteration: 15, hero: 0 };
  await load(game);
  assert.ok(els.trust.classList.contains('hidden'));
}
assert.deepEqual(edits, []);
console.log('trust load: ok');
