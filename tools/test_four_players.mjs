// Four-player Postflop. No running server or browser needed.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { setTimeout as tick } from 'node:timers/promises';
import { api, ApiError, isMultiway, isThreeWay, spotPlayerCount, spotPlayers, setSpotPlayers, hasFourPlayers, hasFourGpu } from '../web/js/api.js';
import { Browser } from '../web/js/browse.js';
import { createSeatSizing, fourDeadCards, fourEstimateText, fourTreeText, fourComputeText, watchFourEstimate, renderFourResults, enableFourEngine } from '../web/js/four_players.js';
import { icmFingerprint, spotBounties, spotBountyFields } from '../web/js/postflop_icm.js';

const seats = ['SB', 'BB', 'CO', 'BTN'];
const spot = {
  board: 'Ks7h2d9cTs', dead: '3s', starting_pot: 60, seats,
  ranges: ['AA', 'KK', 'QQ', 'JJ'], stacks: [20, 25, 30, 35],
  sizes: Array(3).fill({ bet: '50', raise: 'a' }), algorithm: 'pcfr+',
};
const path = [{ type: 'action', index: 0 }, { type: 'card', card: '7h' }];
assert.equal(spotPlayerCount(spot), 4);
assert.ok(isMultiway(spot));
assert.equal(isThreeWay(spot), false);
assert.equal(spotPlayerCount(null), 2);
assert.equal(fourDeadCards(' aS, jh 7D'), 'AsJh7d');
assert.equal(fourDeadCards('AsAs'), 'AsAs', 'the server checks duplicate cards');
assert.equal(fourDeadCards('As, X'), 'AsX', 'invalid cards must not disappear');

// Until the version request succeeds there must be no enabled GPU control.
enableFourEngine(null, 85, true); // still running in a tab with the old Setup markup
{
  const running = { solves: 1, state: 'running', gpu_available: false, gpu_note: 'old build hint' };
  assert.equal(fourComputeText({ ...running, solves: 0 }), '');
  assert.equal(fourComputeText(running), 'computing on CPU');
  assert.equal(fourComputeText({ ...running, state: 'done' }), 'solved on CPU');
  const small = { ...running, gpu_available: true, gpu_note: 'Using the CPU, which is faster for this spot.' };
  assert.equal(fourComputeText(small), small.gpu_note);
  assert.equal(fourComputeText({ ...small, state: 'stopped' }), 'stopped on CPU');
  assert.match(fourComputeText({ ...small, gpu: true }), /computing on GPU/);
}
const setup = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
const [engineMenu] = setup.match(/<select\b[^>]*id="run-four-engine"[^>]*>[\s\S]*?<\/select>/g) ?? [];
assert.match(engineMenu, /^<select\b[^>]*\bdisabled\b/);
assert.deepEqual([...engineMenu.matchAll(/<option value="(\w+)">([^<]+)<\/option>/g)]
  .map(([, value, label]) => [value, label]), [['auto', 'Auto'], ['gpu', 'GPU'], ['cpu', 'CPU']]);

// The per-seat menu starts from the common rows, survives toggles and
// restores native four-menu saves without silently dropping the fourth seat.
{
  function row(kind) {
    const fields = [0, 1, 2].map(street => ({
      value: spot.sizes[street][kind], dataset: { kind, street },
      setAttribute(k, v) { this[k] = v; },
    }));
    return {
      classList: { add() {}, toggle(k, on) { this[k] = on; } },
      querySelectorAll: () => fields, firstElementChild: {}, cloneNode: () => row(kind),
    };
  }
  const copies = [];
  const body = { querySelectorAll: () => [row('bet'), row('raise')], appendChild: r => copies.push(r) };
  const toggle = { checked: false, addEventListener(event, fn) { this[event] = fn; } };
  const names = [...seats];
  const sizes = createSeatSizing(body, toggle, () => names, 4);
  assert.deepEqual(sizes.read(), spot.sizes);
  assert.ok(copies.every(r => r.classList.hidden));
  toggle.checked = true;
  toggle.change();
  assert.deepEqual(sizes.read(), Array(4).fill(spot.sizes));
  copies[6].querySelectorAll()[2].value = ' 25 50 ';
  const individual = sizes.read();
  assert.equal(individual[3][2].bet, '25 50');
  assert.equal(individual[0][2].bet, '50');
  toggle.checked = false;
  toggle.change();
  assert.deepEqual(sizes.read(), spot.sizes);
  toggle.checked = true;
  toggle.change();
  assert.deepEqual(sizes.read(), individual);
  sizes.set(spot.sizes);
  assert.equal(toggle.checked, false);
  sizes.set(individual);
  assert.equal(toggle.checked, true);
  assert.deepEqual(sizes.read(), individual);
  names[3] = '<img src=x>';
  sizes.showNames();
  assert.equal(copies[6].firstElementChild.textContent, '<img src=x> bet');
  assert.equal(copies[7].querySelectorAll()[2]['aria-label'], 'River <img src=x> raise');
}

const calls = [];
const replies = new Map();
const originalFetch = globalThis.fetch;
globalThis.fetch = async (url, opts) => {
  calls.push({ method: opts.method, url, body: opts.body && JSON.parse(opts.body) });
  const reply = replies.get(url);
  if (reply instanceof Error) return { ok: false, status: reply.status, text: async () => reply.message };
  return { ok: true, json: async () => reply ?? {} };
};
try {
  const request = async (fn, method, route, body) => {
    await fn();
    assert.deepEqual(calls.at(-1), { method, url: '/api/mw4/' + route, body });
  };
  setSpotPlayers(3);
  await request(() => api.estimateFour(spot), 'POST', 'estimate', spot);
  assert.equal(spotPlayers(), 3, 'a draft does not change the live session');
  replies.set('/api/mw4/spot', new ApiError(400, 'over RAM cap'));
  await assert.rejects(api.buildSpot(spot), { status: 400 });
  assert.equal(spotPlayers(), 3);
  replies.clear();
  await request(() => api.buildSpot(spot), 'POST', 'spot', spot);
  assert.equal(spotPlayers(), 4);
  const solve = { max_iterations: 60, target_exploit_pct: 0.3, algorithm: 'pcfr+' };
  for (const engine of ['auto', 'gpu', 'cpu']) {
    await request(() => api.solve({ ...solve, engine }), 'POST', 'solve', { ...solve, engine });
  }
  const label = { classList: { toggle(name, on) { this[name] = on; } } };
  const select = { closest: () => label, value: 'gpu' };
  for (const [level, available, wantOn] of [
    [undefined, true, false], [48, true, false], [83, true, false], [84, true, false],
    [85, false, false], [85, true, true], [86, true, true],
  ]) {
    enableFourEngine(select, level, available);
    assert.equal(select.disabled, !wantOn);
    assert.equal(label.classList.hidden, select.disabled);
    await request(() => api.solve({ ...solve, engine: select.disabled ? undefined : select.value }),
      'POST', 'solve', select.disabled ? solve : { ...solve, engine: 'gpu' });
  }
  await request(() => api.node(path), 'POST', 'node', { path });
  for (let exploiter = 0; exploiter < 4; exploiter++) {
    await request(() => api.exploit(path, exploiter), 'POST', 'exploit', { path, exploiter });
  }
  for (const mode of [
    { kind: 'freeze' }, { kind: 'range', freqs: [0.2, 0.8] },
    { kind: 'hands', edits: [{ combo: 'AsAh', freqs: [0, 1] }] },
  ]) {
    await request(() => api.lock(path, mode, 'river', 'own'), 'POST', 'lock',
      { path, mode, label: 'river', lock_path_own: true });
  }
  await request(() => api.unlock(path), 'POST', 'unlock', { path });
  for (const [fn, route] of [
    [api.status, 'status'], [api.locks, 'locks'], [api.locksList, 'locks/list'], [api.lockHistory, 'locks/history'],
  ]) await request(fn, 'GET', route);
  for (const [fn, route] of [
    [api.stop, 'stop'], [api.locksClear, 'locks/clear'], [api.lockUndo, 'locks/undo'], [api.lockRedo, 'locks/redo'],
  ]) await request(fn, 'POST', route);
  replies.set('/api/mw4/locks', new ApiError(409, 'busy'));
  await assert.rejects(api.locks(), { status: 409 });
  replies.clear();
  await request(() => api.save('river'), 'POST', 'save', { name: 'river' });
  const saves = [2, 3, 4].map(players => ({ name: 'river', players }));
  replies.set('/api/saves', saves);
  assert.deepEqual(await api.saves(), saves);
  assert.equal(calls.at(-1).url, '/api/saves', 'do not list three-player saves twice');
  await api.load('river', 2);
  assert.equal(spotPlayers(), 2);
  replies.set('/api/mw4/load', new ApiError(400, 'bad checkpoint'));
  await assert.rejects(api.load('river', 4), { status: 400 });
  assert.equal(spotPlayers(), 2);
  replies.clear();
  await request(() => api.load('river', 4), 'POST', 'load', { name: 'river' });
  assert.equal(spotPlayers(), 4);
  replies.set('/api/mw4/status', { tree: { nodes: 42 }, state: 'running', spot_request: spot, gpu_available: true });
  replies.set('/api/mw/status', { tree: { nodes: 7 }, state: 'done' });
  assert.equal(await api.detectSpot(48), 4);
  assert.ok(hasFourPlayers());
  assert.equal(hasFourGpu(), true);
  calls.length = 0;
  assert.equal(await api.detectSpot(47), 3);
  assert.equal(hasFourPlayers(), false);
  assert.equal(hasFourGpu(), false);
  assert.deepEqual(calls.map(c => c.url), ['/api/mw/status']);
  replies.set('/api/mw4/status', new ApiError(404, 'missing route'));
  assert.equal(await api.detectSpot(48), 3, 'a level 48 server can still be missing the route');
  assert.equal(hasFourPlayers(), false);
  assert.equal(hasFourGpu(), false);
  replies.set('/api/mw4/status', { tree: null, state: 'idle', gpu_available: false });
  replies.set('/api/mw/status', { tree: null, state: 'idle' });
  assert.equal(await api.detectSpot(48), 2);
  assert.ok(hasFourPlayers());
  assert.equal(hasFourGpu(), false);
} finally {
  globalThis.fetch = originalFetch;
  setSpotPlayers(2);
}

// Counting the arena alone can put a spot just under the limit.
const ok = {
  nodes: 100, arena_bytes_f32: 150e6, arena_bytes_compressed: 40e6,
  tree_bytes: 3e6, mem_cap_mb: 100, recommended_storage: 'Compressed', fits_memory: true,
};
assert.match(fourEstimateText(ok, false), /^Needs about 43 MB of memory \(limit 100 MB\)\.$/);
const gpu = { ...ok, gpu_mb: 420, gpu_available: true, gpu_fits: true };
assert.match(fourEstimateText(gpu, false), /420 MB of GPU memory/);
assert.match(fourEstimateText({ ...gpu, gpu_fits: false }, false), /exceeds available GPU memory/);
assert.doesNotMatch(fourEstimateText({ ...gpu, gpu_available: false }, false), /GPU/);
assert.doesNotMatch(fourTreeText({ ...gpu, hands: [3, 5, 7, 9], action_nodes: 38, arena_mb: 40,
  gpu_available: false }), /GPU/);
assert.match(fourEstimateText({ ...ok, recommended_storage: 'F32', mem_cap_mb: 180 }, false), /153 MB of memory/);
// The file's storage and RAM use can differ from a fresh build.
assert.match(fourTreeText({ hands: [3, 5, 7, 9], action_nodes: 38, arena_mb: 40, tree_mb: 3,
  storage: 'Compressed' }), /^Current tree.*3\/5\/7\/9.*43 MB of memory$/);
assert.match(fourEstimateText({ ...ok, arena_bytes_f32: 2600, tree_bytes: 4200,
  recommended_storage: 'F32' }, false), /6\.8 kB of memory/);
const over = { ...ok, fits_memory: false, mem_cap_mb: 41 };
assert.match(fourEstimateText(over, true), /Too big.*flop.*43 MB.*41 MB.*turn or river.*fewer/i);

// No overlapping estimate jobs or stale rejections, even on quick player changes.
{
  const jobs = [], seen = [];
  const watch = watchFourEstimate(cfg => new Promise((resolve, reject) => jobs.push({ cfg, resolve, reject })),
    (text, blocked) => seen.push({ text, blocked }), 0);
  watch(true, spot);
  await tick(5);
  watch(true, { ...spot, dead: 'Ts' });
  watch(true, { ...spot, dead: '4s' });
  await tick(5);
  assert.equal(jobs.length, 1);
  jobs[0].resolve(over);
  await tick(5);
  assert.equal(seen.some(s => s.blocked), false);
  assert.equal(jobs.length, 2);
  assert.equal(jobs[1].cfg.dead, '4s');
  jobs[1].resolve(ok);
  await tick(5);
  assert.match(seen.at(-1).text, /43 MB/);
  watch(true, { ...spot, dead: '4s' });
  await tick(5);
  assert.equal(jobs.length, 2, 'polls must not keep estimating the same spot');
  watch(true, spot);
  await tick(5);
  jobs[2].reject(new ApiError(400, 'over node limit'));
  await tick(5);
  assert.deepEqual(seen.at(-1), { text: 'over node limit', blocked: true });
  watch(true, { ...spot, algorithm: 'dcfr' });
  await tick(5);
  watch(false, null);
  jobs[3].resolve(over);
  await tick(5);
  assert.deepEqual(seen.at(-1), { text: '', blocked: false });
  watch(true, { ...spot, ranges: ['AA', 'KK', 'QQ', ''] });
  assert.match(seen.at(-1).text, /BTN.*range/);
}

// Too big now is not too big for ever: asked again after a while, unlike a
// spot that fits, so freed memory gives SOLVE back without an edit.
{
  const jobs = [], seen = [];
  const watch = watchFourEstimate(() => new Promise(resolve => jobs.push(resolve)),
    (text, blocked) => seen.push(blocked), 0, 20);
  watch(true, spot);
  await tick(5);
  jobs[0](over);
  await tick(1);
  assert.equal(seen.at(-1), true);
  watch(true, spot);
  await tick(5);
  assert.equal(jobs.length, 1, 'not on every poll');
  await tick(30);
  watch(true, spot);
  await tick(5);
  assert.equal(jobs.length, 2);
  jobs[1](ok);
  await tick(30);
  assert.equal(seen.at(-1), false);
  watch(true, spot);
  await tick(5);
  assert.equal(jobs.length, 2);
}

// Four payouts/bounties survive a round trip, with the fourth seat in the
// fingerprint even if the cash settings and all other bounties are identical.
{
  const icm = { payouts: [60, 30, 10], others: [25, 50] };
  icm.bounties = spotBounties({ bounty: 'pko', startBounty: 5, avgBounty: 2,
    rows: { SB: '1', BB: '2', CO: '3', BTN: '4' } }, seats, icm);
  assert.deepEqual(icm.bounties, { start: 5, seats: [5, 10, 15, 20], paid: 0.5, elsewhere: 20 });
  const fields = spotBountyFields(icm, seats);
  assert.deepEqual(spotBounties(fields, seats, icm), icm.bounties);
  const before = icmFingerprint(icm);
  icm.bounties.seats[3] += 1;
  assert.notEqual(icmFingerprint(icm), before);
}

const element = () => ({
  style: {}, dataset: {}, children: [], classList: {
    classes: new Set(),
    toggle(key, on) { if (on) this.classes.add(key); else this.classes.delete(key); },
    contains(key) { return this.classes.has(key); },
  },
  replaceChildren(...cs) { this.children = cs; },
  appendChild(c) { this.children.push(c); },
  querySelector() { return null; },
  querySelectorAll(sel) { return sel === 'button' ? this.children : []; },
});
const prev = globalThis.document;
globalThis.document = { createElement: element };
try {
  const segPlayer = element(), segMode = element(), eqStats = element();
  const why = element();
  why.dataset.v = 'why';
  segMode.replaceChildren(why);
  const browse = Object.assign(Object.create(Browser.prototype), {
    seats, player: 3, mode: 'strategy', serverLevel: 48, filterCats: new Set(),
    els: { segPlayer, segMode, eqStats },
  });
  assert.equal(browse.np, 4, 'four buttons even before first node');
  browse.view = {
    player: 3, node_type: 'action', pot: 20, live: [true, true, true, true],
    players: seats.map((_, i) => ({ hands: [{ reach: 1, eq: 0.1 * (i + 1), ev: 2 * (i + 1) }] })),
  };
  // Equal own reach, different chance that all three opponents have compatible hands.
  const played = [
    [{ weight: 1, reach: 1, valid: 3, strategy: [1, 0] }],
    [{ weight: 1, reach: 1, valid: 1, strategy: [0, 1] }],
  ];
  const summary = np => Browser.prototype.summaryHtml.call({ np }, played, true, ['red', 'blue'],
    [{ label: 'Check' }, { label: 'Bet' }]);
  assert.match(summary(4), /75\.0%.*25\.0%/);
  assert.match(summary(3), /50\.0%.*50\.0%/);
  assert.match(summary(2), /50\.0%.*50\.0%/);
  // Deep four-way lines where reach * valid scales as r^4 (< 1e-9) must still show strategy & EV.
  const deepPlayed = [
    [{ weight: 1, reach: 1e-3, valid: 1e-7, eq: 0.6, ev: 12.0, strategy: [0.25, 0.75], evs: [10.0, 13.0] }],
  ];
  const deepHtml = Browser.prototype.summaryHtml.call({ np: 4 }, deepPlayed, true, ['red', 'blue'],
    [{ label: 'Check' }, { label: 'Bet' }]);
  assert.match(deepHtml, /25\.0%.*75\.0%/);
  assert.match(deepHtml, /60\.0%/);
  assert.match(deepHtml, /12\.0/);
  assert.match(deepHtml, /EV 10\.0.*EV 13\.0/);
  browse.syncSegs();
  assert.deepEqual(segPlayer.children.map(b => b.textContent), seats);
  assert.ok(segPlayer.children[3].classList.contains('active'));
  assert.equal(why.style.display, 'none');
  // WHY is there for three players and not for four
  assert.match(browse.whyBlock(), /two and three players only/);
  const three = Object.assign(Object.create(Browser.prototype), browse, {
    seats: seats.slice(0, 3), player: 2,
    view: { ...browse.view, player: 2, players: browse.view.players.slice(0, 3), live: [true, true, true] },
  });
  three.syncSegs();
  assert.equal(why.style.display, '');
  browse.syncSegs();
  assert.equal(why.style.display, 'none');
  assert.equal(browse.oppLabel(3), 'SB, BB and CO');
  assert.equal(browse.canPickHands(), true);
  browse.serverLevel = 46;
  assert.equal(browse.canPickHands(), false);
  browse.serverLevel = 48;
  browse.view.live[3] = false;
  assert.equal(browse.exploitUnavailable(), true);
  browse.view.live[3] = true;
  assert.equal(browse.exploitUnavailable(), false);
  browse.seats = [...seats.slice(0, 3), '<>"'];
  assert.equal(browse.posLabel(3), 'P4');
  const raw = '<img src=x onerror=alert(1)>';
  browse.posLabel = p => p === 3 ? raw : seats[p];
  browse.renderEqStats();
  const compare = element();
  browse.renderComparePanel(compare);
  for (const html of [eqStats.innerHTML, compare.innerHTML]) {
    assert.doesNotMatch(html, /<img/i);
    assert.match(html, /&lt;img src=x onerror=alert\(1\)&gt;/);
    assert.equal(new Set([...html.matchAll(/background:(#[a-f0-9]+)/ig)].map(m => m[1])).size, 4);
  }
  assert.equal((eqStats.innerHTML.match(/class="eqstat"/g) || []).length, 4);
  assert.match(compare.innerHTML, /40\.0%/);
  const results = element();
  const st = { evs: [1, 2, 3, 4], gaps: [0, 2, 1, 0.17], history: [{ iteration: 10 }] };
  renderFourResults(results, st, ['a', 'b', 'c', raw]);
  assert.equal(results.children.at(-1).textContent, '0.17');
  assert.equal(results.children[6].textContent, 'Net EV');
  renderFourResults(results, { ...st, spot_request: { icm: {} } }, ['a', 'b', 'c', raw]);
  assert.equal(results.children[6].textContent, 'ICM EV');
  assert.ok(results.children.some(c => c.textContent === raw && !c.innerHTML));
  renderFourResults(results, { ...st, partial_round: true }, seats);
  assert.match(results.children[0].textContent, /iteration 10.*before STOP/);
  renderFourResults(results, { ...st, partial_round: true, error: 'download failed' }, seats);
  assert.match(results.children[0].textContent, /iteration 10.*before the error/);
  renderFourResults(results, { ...st, locks_moved: true }, seats);
  assert.ok(results.classList.contains('hidden'), 'lock edits invalidate the displayed accuracy check');
} finally {
  if (prev === undefined) delete globalThis.document;
  else globalThis.document = prev;
}
console.log('four-player setup, browse, locks and saves: ok');
