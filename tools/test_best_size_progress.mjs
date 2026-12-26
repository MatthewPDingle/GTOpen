import assert from 'node:assert/strict';

// Browse's "find best size" shows a progress bar while the sizes solve. The
// server only reports which solve it is on ("size 50% (3/5)", "refine 62%
// (1/3)"), so the bar's position is worked out on the page: finished solves
// set it, the clock moves it inside the running one.
const { sweepProgress } = await import('../web/js/best_size.js');

const close = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);
const at = o => sweepProgress({ grid: 5, total: 8, ...o });

// nothing to read yet: an empty bar
assert.deepEqual(at({ step: '' }), { index: -1, value: 0 });
assert.deepEqual(at({ step: undefined }), { index: -1, value: 0 });
assert.deepEqual(at({ step: 'starting' }), { index: -1, value: 0 });

// each candidate size is one share of the bar; five sizes and up to three
// refinements make eight
assert.equal(at({ step: 'size 25% (1/5)' }).index, 0);
close(at({ step: 'size 25% (1/5)' }).value, 0);
close(at({ step: 'size 50% (3/5)' }).value, 2 / 8);
close(at({ step: 'size 125% (5/5)' }).value, 4 / 8);
assert.equal(at({ step: 'size 12.5% (2/5)' }).index, 1);

// refinements come after every size
assert.equal(at({ step: 'refine 62% (1/3)' }).index, 5);
close(at({ step: 'refine 62% (1/3)' }).value, 5 / 8);
close(at({ step: 'refine 58.5% (3/3)' }).value, 7 / 8);

// inside a solve the bar follows the clock: the finished solves took 10 s
// each, so 5 s into the third one it is half way through that share (which
// never fills past 90% while the solve still runs)
close(at({ step: 'size 50% (3/5)', ms: 25000, stepMs: 5000 }).value, (2 + 0.9 * 0.5) / 8);
close(at({ step: 'size 50% (3/5)', ms: 60000, stepMs: 40000 }).value, (2 + 0.9) / 8);

// the first solve has nothing to go by: it creeps, and stays under its share
const first = [1000, 10000, 60000, 600000].map(stepMs => at({ step: 'size 25% (1/5)', ms: stepMs, stepMs }).value);
for (let i = 1; i < first.length; i++) assert.ok(first[i] > first[i - 1], 'the first solve keeps moving');
assert.ok(first[0] > 0 && first.at(-1) < 1 / 8);

// the bar never goes back when the next solve starts
let last = 0;
const walk = [
  ['size 25% (1/5)', 0, 0], ['size 25% (1/5)', 9000, 9000],
  ['size 33% (2/5)', 10000, 0], ['size 33% (2/5)', 30000, 20000],
  ['size 50% (3/5)', 31000, 0], ['size 75% (4/5)', 40000, 0], ['size 125% (5/5)', 52000, 2000],
  ['refine 62% (1/3)', 60000, 0], ['refine 58% (2/3)', 75000, 1000], ['refine 60% (3/3)', 99000, 9000],
];
for (const [step, ms, stepMs] of walk) {
  const v = at({ step, ms, stepMs }).value;
  assert.ok(v >= last, `${step} at ${ms} ms moved back: ${v} < ${last}`);
  assert.ok(v <= 1);
  last = v;
}

// a server that did not say how many solves it runs, and odd totals
close(sweepProgress({ step: 'size 50% (2/2)', grid: 2 }).value, 1 / 2);
close(sweepProgress({ step: 'refine 40% (1/3)', grid: 2 }).value, 2 / 5);
assert.ok(sweepProgress({ step: 'refine 40% (3/3)', grid: 5, total: 6 }).value <= 1);
close(sweepProgress({ step: 'size 50% (1/1)', grid: 1, total: 1, ms: 5000, stepMs: 5000 }).value,
  0.9 * (1 - Math.exp(-5000 / 20000)));

// Browse "find best size" polling: chained setTimeout (never setInterval),
// exits when a different queued report starts running, and refuses to attach
// an old node's sweep under a new node/player after navigation.
{
  const { initBrowseBestSize } = await import('../web/js/best_size.js');
  const prevFetch = globalThis.fetch;
  const prevSetInterval = globalThis.setInterval;
  const prevClearInterval = globalThis.clearInterval;
  const prevSetTimeout = globalThis.setTimeout;
  const prevClearTimeout = globalThis.clearTimeout;

  let intervalCalls = 0;
  let nextTimerId = 1;
  const timers = new Map();
  globalThis.setInterval = () => { intervalCalls++; return 0; };
  globalThis.clearInterval = () => {};
  globalThis.setTimeout = (fn) => { const id = nextTimerId++; timers.set(id, fn); return id; };
  globalThis.clearTimeout = (id) => { timers.delete(id); };

  const fireNextTimer = async () => {
    const entry = timers.entries().next().value;
    assert.ok(entry, 'expected a scheduled poll timer');
    const [id, fn] = entry;
    timers.delete(id);
    await fn();
  };

  let statusReplies = [];
  let getReplies = {};
  let getCalls = [];
  let runCalls = 0;
  let runHandler = null;
  globalThis.fetch = async (url, opts = {}) => {
    const body = opts.body ? JSON.parse(opts.body) : null;
    if (url === '/api/reports/run') {
      runCalls++;
      if (runHandler) return runHandler(body);
      return { ok: true, status: 200, json: async () => ({ solves_per_board: 5 }) };
    }
    if (url === '/api/reports/status') {
      const st = statusReplies.shift() ?? { running: false };
      return { ok: true, status: 200, json: async () => st };
    }
    if (url === '/api/reports/get') {
      getCalls.push(body?.name);
      return { ok: true, status: 200, json: async () => getReplies[body?.name] || {} };
    }
    throw new Error(`unexpected fetch ${url}`);
  };

  const makeEl = () => {
    const handlers = {};
    const statusEl = { textContent: '' };
    const barFill = { style: { width: '' } };
    const barEl = { setAttribute() {}, firstElementChild: barFill };
    const sizesEl = { value: '25 50' };
    const classes = new Set();
    return {
      innerHTML: '',
      classList: {
        add(c) { classes.add(c); },
        remove(c) { classes.delete(c); },
        contains(c) { return classes.has(c); },
      },
      querySelector(sel) {
        if (sel === '#bsb-sizes') return sizesEl;
        if (sel === '#bsb-status') return statusEl;
        if (sel === '#bsb-bar') return barEl;
        if (sel === '#bsb-run' || sel === '#bsb-stop' || sel === '#bsb-report' || sel === '#bsb-use') {
          return { addEventListener(_ev, fn) { handlers[sel] = fn; } };
        }
        return null;
      },
      clickRun: () => handlers['#bsb-run'](),
      statusEl,
    };
  };

  const mkView = (player) => ({
    node_type: 'action',
    player,
    board: ['Ks', '7h', '2d'],
    actions: [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 50%' }],
  });
  const sweepName = 'Find best size Ks7h2d OOP';
  const sweepRep = {
    name: sweepName,
    grid: [25, 50],
    sweep: { player: 0, sizes: [25, 50] },
    spot: { board: 'Ks7h2d' },
    flops: [{
      board: 'Ks7h2d',
      points: [
        { size: 25, ev_pct: 48.2, refined: false },
        { size: 50, ev_pct: 49.5, refined: false },
      ],
      verdict: { best: 50, best_grid: 50, band: [50, 50], edge: false },
    }],
  };

  try {
    // 1. Queue hijack: another report starts immediately after our sweep finishes
    const el1 = makeEl();
    const toasts1 = [];
    const ctrl1 = initBrowseBestSize(el1, {
      toast: (m, err) => toasts1.push([m, !!err]),
      currentSpot: () => ({ board: 'Ks7h2d' }),
      posLabel: p => (p === 0 ? 'OOP' : 'IP'),
      openInBrowse() {},
      refreshReports() {},
    });
    ctrl1.update(mkView(0), []);
    statusReplies = [
      { running: true, name: sweepName, step: 'size 50% (2/2)', seconds: 4 },
      // our sweep finished and a queued report from Reports took the worker slot
      { running: true, name: 'Queued Flop Report', step: 'size 25% (1/5)', seconds: 1 },
    ];
    getReplies = { [sweepName]: sweepRep };
    getCalls = [];
    await el1.clickRun();
    assert.equal(intervalCalls, 0, 'uses chained setTimeout, never setInterval');
    assert.equal(timers.size, 1, 'schedules next poll');

    await fireNextTimer(); // still our sweep running
    assert.equal(timers.size, 1, 'continues polling while our sweep runs');
    assert.match(el1.statusEl.textContent, /size 50% \(2\/2\)/);

    await fireNextTimer(); // queued report now running: must stop polling & load our sweep
    assert.equal(timers.size, 0, 'exits polling when another report starts running');
    assert.deepEqual(getCalls, [sweepName]);
    assert.match(el1.innerHTML, /Best 50%/, 'renders our finished sweep inline');
    assert.equal(toasts1.length, 0);

    // 2. Node-switch guard: user moves to IP after starting OOP's sweep
    const el2 = makeEl();
    const toasts2 = [];
    const ctrl2 = initBrowseBestSize(el2, {
      toast: (m, err) => toasts2.push([m, !!err]),
      currentSpot: () => ({ board: 'Ks7h2d' }),
      posLabel: p => (p === 0 ? 'OOP' : 'IP'),
      openInBrowse() {},
      refreshReports() {},
    });
    ctrl2.update(mkView(0), []);
    statusReplies = [{ running: false, name: sweepName }];
    getReplies = { [sweepName]: sweepRep };
    getCalls = [];
    await el2.clickRun();
    // navigate to IP's decision while OOP's sweep is still running
    ctrl2.update(mkView(1), [{ type: 'action', index: 0 }]);
    await fireNextTimer();
    assert.equal(timers.size, 0);
    assert.deepEqual(getCalls, [sweepName]);
    assert.doesNotMatch(el2.innerHTML, /bs-browse-result/,
      'must not attach OOP sweep result under IP heading');
    assert.match(el2.innerHTML, /IP's bet here/);
    assert.equal(toasts2.length, 1, 'notifies user via toast that the sweep finished in Reports');
    assert.match(toasts2[0][0], /Reports/);
    assert.equal(toasts2[0][1], false);
    assert.equal(intervalCalls, 0);

    // 3. Double-click guard & pre-reportsRun error isolation across node switch
    const el3 = makeEl();
    const ctrl3 = initBrowseBestSize(el3, {
      toast() {},
      currentSpot: () => ({ board: 'Ks7h2d' }),
      posLabel: p => (p === 0 ? 'OOP' : 'IP'),
      openInBrowse() {},
      refreshReports() {},
    });
    ctrl3.update(mkView(0), []);
    runCalls = 0;
    let resolveRun;
    runHandler = () => new Promise(res => { resolveRun = res; });
    const firstClick = el3.clickRun();
    const secondClick = el3.clickRun(); // ignored while S.starting is true
    assert.equal(runCalls, 1, 'double-click while starting sends only one reportsRun');
    // navigate to IP before OOP's reportsRun rejects with 409
    ctrl3.update(mkView(1), [{ type: 'action', index: 0 }]);
    resolveRun({ ok: false, status: 409, text: async () => 'already running' });
    await Promise.all([firstClick, secondClick]);
    assert.doesNotMatch(el3.innerHTML, /bs-error/,
      'error from prior node must not bleed onto new node');
    assert.match(el3.innerHTML, /IP's bet here/);
    runHandler = null;
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.setInterval = prevSetInterval;
    globalThis.clearInterval = prevClearInterval;
    globalThis.setTimeout = prevSetTimeout;
    globalThis.clearTimeout = prevClearTimeout;
  }
}

console.log('ok: find best size progress');
