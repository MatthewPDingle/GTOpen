// The EV view of the Preflop Lab's grid (web/js/preflop_ev_grid.js): its colors, numbers and words, then the
// switch on the real page code. Run with node tools/test_preflop_ev_grid.mjs. No browser or server needed.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { contrast, parseColor } from '../web/js/cell_text.js';
import {
  EV_SERVER_LEVEL, GIVES_WAY_LEVEL, evBound, evColor, evExact, evLegend, evText, evTip, evUnit, foldEvs, pathOf,
} from '../web/js/preflop_ev_grid.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const web = name => readFileSync(new URL('../web/' + name, import.meta.url), 'utf8');
const NONE = [null, undefined, NaN, Infinity, -Infinity];
const AA = 168, KK = 154, DEUCES = 0;

test('numbers: short in a cell, in full in a tip, never -0.00 and nothing for no EV', () => {
  const short = [[2.44, '+2.4'], [-0.3, '-0.3'], [0, '0.0'], [-0, '0.0'], [0.049, '0.0'], [-0.049, '0.0'], [0.05, '+0.1'],
    [9.94, '+9.9'], [9.96, '+10'], [-12.6, '-13'], [104.4, '+104']];
  for (const [ev, text] of short) assert.equal(evText(ev), text, String(ev));
  const full = [[1.424, '+1.42'], [-0.3, '-0.30'], [0, '0.00'], [-0.0049, '0.00'], [0.0051, '+0.01'], [-1, '-1.00'], [25.128, '+25.13']];
  for (const [ev, text] of full) assert.equal(evExact(ev), text, String(ev));
  for (const none of NONE) assert.deepEqual([evText(none), evExact(none)], ['', '']);
  // five characters at most: what a cell of a 360 px wide page has room for
  for (let ev = -999; ev < 999; ev += 0.37) assert.ok(evText(ev).length <= 5, String(ev));
});

test('units: chips, prize money, a side game', () => {
  const payouts = [50, 30, 20];
  assert.equal(evUnit({}), 'bb');
  assert.equal(evUnit(null), 'bb');
  assert.equal(evUnit({ icm: { payouts } }), 'ICM bb');
  assert.equal(evUnit({ icm: { payouts: [100] } }), 'bb', 'winner takes all is worth its chips');
  assert.equal(evUnit({ icm: { payouts: [100], bounties: { seats: [5, 5], paid: 0.5 } } }), 'ICM bb');
  for (const kind of ['squid', 'seven_deuce', 'stand_up']) assert.equal(evUnit({ side_game: { kind } }), 'bb incl. side game');
});

test('colors: red below zero, grey at zero, green above, as strong on both sides', () => {
  assert.equal(evBound([3, -5, null, NaN]), 5, 'the largest win or loss sets both ends');
  assert.equal(evBound([2, 1]), 2);
  assert.equal(evBound([0.001, -0.002]), 0.5, 'next to nothing does not fill the scale');
  assert.equal(evBound([]), 0.5);
  // the ends are Browse's EV colors
  assert.ok(web('js/browse.js').includes('`hsl(${(t * 130).toFixed(0)} 70% 50%)`'), 'Browse has another EV scale now');
  assert.equal(evColor(5, 5), 'hsl(130 70% 50%)');
  assert.equal(evColor(-5, 5), 'hsl(0 70% 50%)');
  assert.deepEqual(parseColor(evColor(0, 5)).slice(0, 3).map(Math.round), [61, 61, 61], 'the grey of #3d3d3d');
  assert.equal(evColor(9, 5), evColor(5, 5), 'past the end is the end');
  let last = -Infinity;
  for (let ev = -5; ev <= 5; ev += 0.05) {
    const [r, g] = parseColor(evColor(ev, 5));
    assert.ok(g - r >= last - 1.5, `greener all the way: ${ev}`);
    last = g - r;
    assert.equal(evColor(ev, 5).replace('hsl(0', 'hsl(130'), evColor(-ev, 5).replace('hsl(0', 'hsl(130'), 'the same strength');
  }
  for (const none of NONE) assert.equal(evColor(none, 5), '', 'no EV, no color');
  assert.equal(evColor(1, 0), '');
  assert.equal(evColor(1, NaN), '');
});

test('the hand name and its number read on every color of the scale', () => {
  let least = Infinity;
  for (let ev = -5; ev <= 5; ev += 0.01) {
    const rgb = parseColor(evColor(ev, 5));
    least = Math.min(least, Math.max(contrast(true, rgb), contrast(false, rgb)));
  }
  assert.ok(least > 45, `black or white, the better one, comes to ${least.toFixed(1)}`); // FULL in cell_text.js
});

const acts = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call 1.5 bb' }, { kind: 'raise', label: '3-bet 7.5 bb', note: '3x' }];
/** `na x 169` from one value (or function of the hand) per action. */
const rows = (...each) => each.flatMap(v => Array.from({ length: 169 }, (_, h) => (typeof v === 'function' ? v(h) : v)));

test('a fold is the grid\'s 0: each hand\'s own with prizes, what is in where a seat can only check', () => {
  assert.deepEqual(foldEvs({ actions: acts }, rows(-1, 0.2, 0.4), 'bb'), Array(169).fill(-1));
  const own = foldEvs({ actions: acts }, rows(h => -1 + h / 1000, 0, 0), 'ICM bb');
  assert.deepEqual([own.length, own[0], own[168]], [169, -1, -0.832]);
  const free = { actions: acts.slice(1), actor: 1, invested: [1, 1.25] };
  assert.deepEqual(foldEvs(free, rows(1, 2), 'bb'), Array(169).fill(-1.25), 'the ante is in it');
  assert.equal(foldEvs(free, rows(1, 2), 'ICM bb'), null, 'with prizes it goes by who wins');
  assert.equal(foldEvs(free, rows(1, 2), 'bb incl. side game'), null);
});

test('the scale names its unit, its marks and its 0', () => {
  const html = evLegend(8, 'bb');
  assert.deepEqual([...html.matchAll(/<b style="left:(\d+)%">([^<]*)<\/b>/g)].map(m => [+m[1], m[2]]),
    [[0, '-8.0'], [25, '-2.0'], [50, '0'], [75, '+2.0'], [100, '+8.0']], 'a quarter of the end is half way out');
  assert.match(html, /linear-gradient\(90deg,hsl\(0 70% 50%\),.*hsl\(130 0% 24%\),.*hsl\(130 70% 50%\)\)/);
  assert.match(html, /<\/span>bb<\/span>/);
  assert.match(html, /against folding: a fold is 0/);
  assert.doesNotMatch(evLegend(8, 'ICM bb', 'deal'), /fold/);
  assert.match(evLegend(8, 'ICM bb', 'deal'), /ICM bb.*counted from the deal/);
  assert.match(evLegend(8, 'ICM bb', 'give up'), /Red is worse than giving the hand up.*against giving it up: here checking is free/s);
  assert.doesNotMatch(evLegend(8, 'ICM bb', 'give up'), /fold/);
  assert.match(evLegend(0.5, 'bb'), />-0\.13</, 'a small scale has marks of two places');
  assert.doesNotMatch(evLegend(8, '<img src=x>'), /<img/);
});

test('a tip has the hand\'s EV, and each action with how often and its EV', () => {
  const at = { label: 'AKs', hand: 1.421, reach: 1, actions: acts, freqs: [0, 0.25, 0.75], evs: [-1, 0.98, 1.43], unit: 'bb' };
  assert.equal(evTip(at).tip, 'AKs: +1.42 bb\nFold: -1.00 bb  (0.0%)\nCall 1.5 bb: +0.98 bb  (25.0%)\n3-bet 7.5 bb (3x): +1.43 bb  (75.0%)\nAction EVs assume best play after.');
  assert.equal(evTip(at).html, '<b>AKs</b> +1.42 bb<div class="tip-rows ev"><span>Fold</span><span>0.0%</span><span>-1.00 bb</span>' +
    '<span>Call 1.5 bb</span><span>25.0%</span><span>+0.98 bb</span><span>3-bet 7.5 bb (3x)</span><span>75.0%</span><span>+1.43 bb</span></div>' +
    '<div class="dim">Action EVs assume best play after.</div>');
  assert.match(evTip({ ...at, reach: 0.4 }).tip, /40% of combos still in range/);
  assert.match(evTip({ ...at, unit: 'ICM bb' }).tip, /\+1\.42 ICM bb/);
  assert.match(evTip({ ...at, unit: 'bb incl. side game' }).tip, /\+1\.42 bb\n/, 'the scale says it once');
  const none = evTip({ ...at, hand: null, evs: [null, NaN, undefined] });
  assert.match(none.tip, /AKs: no EV here/);
  assert.doesNotMatch(none.tip + none.html, /NaN|undefined|null|0\.00/);
  const bad = evTip({ ...at, label: '<b>x', actions: acts.map(a => ({ ...a, label: '<img src=x onerror=alert(1)>' })) });
  assert.doesNotMatch(bad.html, /<img|<b><b>/);
  assert.match(bad.html, /&lt;img src=x onerror=alert\(1\)&gt;/);
});

test('the line of a view is the way to it', () => {
  assert.deepEqual(pathOf({ history: [{ chosen: null }] }), []);
  assert.deepEqual(pathOf({ history: [{ chosen: 2 }, { chosen: 0 }, { chosen: null }] }), [2, 0]);
});

test('the page asks for the server that sends these EVs', () => {
  assert.equal(EV_SERVER_LEVEL, 56);
  assert.equal(GIVES_WAY_LEVEL, 80);
  assert.ok(NEEDS_SERVER_LEVEL >= GIVES_WAY_LEVEL);
});

// ----- the page: the real lab on the real markup, with a made-up server -----

const config = { positions: ['SB', 'BB'], posts: [0.5, 1], stack: 25, open_raises: [2.5], raise_mults: [3], max_raises: 2,
  limp: false, add_allin: false, realization: 'raw' };
const seatEv = path => (path.length ? -1 : 0); // told apart by the line they are for

async function lab(t, { level = 56, cfg = {}, intercept = () => {} } = {}) {
  document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
  const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from))
    .matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  const asked = [], ways = [], errors = [];
  const game = { meta: { session_id: 'game', revision: 3, locks_moved: false, lock_count: 0 }, state: 'done', iteration: 70, seats: [{}, {}] };
  const publication = () => ({ ...game.meta, published_iteration: game.iteration });
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    const route = url.split('?')[0].split('/').at(-1), data = opts.body ? JSON.parse(opts.body) : {};
    const ok = out => reply(200, out);
    if (route === 'action-evs') { asked.push(data.path); ways.push(data.give_way); }
    const other = await intercept({ route, data, game, ok, publication });
    if (other) return other;
    if (url === '/api/version') return ok({ server_level: level });
    if (route === 'session') return ok({ config: { ...config, ...cfg }, seats: game.seats, state: game.state, iteration: game.iteration,
      hero: null, locks: [], lock_state: game.meta });
    if (route === 'status') return ok({ ...game.meta, state: game.state, iteration: game.iteration, published_iteration: game.iteration, hero: null });
    if (route === 'locks') return ok({ locks: [], lock_state: game.meta });
    if (route === 'estimate') return ok({ ok: true, nodes: 101, mem_bytes: 1e6 });
    if (route === 'capabilities') return ok({});
    if (['archetypes', 'profiles', 'saves', 'scenarios'].includes(route)) return ok([]);
    if (route === 'node') {
      // SB raises, BB answers, and a flop comes after that
      const step = i => ({ kind: i < 2 ? 'action' : 'pot_share', actor: i, actor_pos: config.positions[i] ?? '', chosen: data.path[i] ?? null, pot: 1.5,
        actions: i < 2 ? [{ kind: 'fold', label: 'Fold', freq: 0.6 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5, freq: 0.4 }] : [] });
      const v = step(data.path.length), all = Array(169).fill(1);
      return ok({ ...v, positions: config.positions, live: [true, true], invested: [0.5, 1], reach_prob: 1, reaches_all: [all, all],
        // deuces are not here any more
        reach: all.map((x, h) => (h === DEUCES ? 0 : x)), strategy: v.kind === 'action' ? rows(0.6, 0.4) : null, publication: publication(),
        history: Array.from({ length: data.path.length + 1 }, (_, i) => step(i)) });
    }
    if (route === 'action-evs') {
      const base = seatEv(data.path);
      const hand = Array.from({ length: 169 }, (_, h) => (h === AA ? 4 : h === KK ? -0.3 : h === DEUCES ? null : base));
      return ok({ evs: rows(base, h => (h === AA ? 4.02 : base - 0.1)), hand, note: null, iteration: game.iteration, publication: publication() });
    }
    return reply(404, {});
  });
  const page = initPreflopLab({ els, onExport() {}, onExport3() {}, gotoSetup() {}, toast: (text, bad) => { if (bad) errors.push(text); } });
  const seg = document.getElementById('pfl-valueseg');
  const [strategy, ev] = seg.querySelectorAll('button');
  const cell = h => els.grid.children[168 - h];
  const look = h => ({ text: cell(h).querySelector('.sub').textContent, bars: cell(h).querySelector('.bars').innerHTML,
    seen: cell(h).querySelector('.bars').style.opacity, tip: cell(h).dataset.tip, html: cell(h).dataset.tipHtml });
  const legend = () => words(els.legend), note = () => words(document.getElementById('pfl-evnote'));
  const chips = n => els.ribbon.querySelectorAll('.hist-seg')[n].querySelectorAll('.hist-chip');
  /** Whose decision the ribbon marks as the one on screen. */
  const acting = () => [...els.ribbon.querySelectorAll('.hist-seg')].find(seg => seg.classList.contains('current'))?.querySelector('span')?.textContent.replace(/^\W+/, ''); // without a lock's badge
  await until('the chart', () => acting() === 'SB' && !els.grid.classList.contains('hidden'));
  return { page, acting, els, game, asked, ways, errors, seg, strategy, ev, look, legend, note, chips };
}

test('EV is asked for only when it is switched on, and painted over the strategy', async t => {
  const { els, asked, errors, seg, strategy, ev, look, legend, note } = await lab(t);
  assert.ok(!seg.classList.contains('hidden'));
  const before = [look(AA), legend()];
  assert.match(before[0].bars, /60\.0%/);
  assert.deepEqual(asked, [], 'the strategy costs no EV request');

  await ev.click();
  await until('the EVs', () => look(AA).text === '+4.0');
  assert.deepEqual(asked, [[]]);
  assert.deepEqual([ev.attrs['aria-pressed'], strategy.attrs['aria-pressed']], ['true', 'false']);
  assert.match(look(AA).bars, /^<div style="width:100%;background:hsl\(130 70% 50%\)"><\/div>$/);
  assert.match(look(KK).bars, /background:hsl\(0 /);
  assert.equal(look(KK).text, '-0.3');
  assert.equal(look(5).text, '0.0');
  assert.match(look(AA).tip, /^AA: \+4\.00 bb\nFold: 0\.00 bb  \(60\.0%\)\nRaise 2\.5 bb: \+4\.02 bb  \(40\.0%\)\nAction EVs assume best play after\.$/);
  // a hand that is not here: no color, no number, and the words it has in the strategy view
  assert.deepEqual([look(DEUCES).bars, look(DEUCES).text, look(DEUCES).seen], ['', '', 0]);
  assert.match(look(DEUCES).tip, /almost never holds this here/);
  assert.match(legend(), /-4\.0 -1\.0 0 \+1\.0 \+4\.0 bb · number = the hand's EV against folding/);
  assert.equal(note(), '');

  await strategy.click();
  assert.deepEqual([look(AA), legend()], before, 'the strategy view as it was');
  await ev.click();
  assert.equal(look(AA).text, '+4.0');
  assert.deepEqual(asked, [[]], 'the answer is kept');
  assert.equal(els.grid.classList.contains('hidden'), false);
  assert.deepEqual(errors, []);
});

test('EV stays on along the line, asks for each decision once and leaves flops alone', async t => {
  const { acting, els, asked, seg, ev, look, legend, chips } = await lab(t);
  await ev.click();
  await until('SB', () => look(AA).text === '+4.0');
  assert.equal(els.nodeTitle.textContent, '', 'the ribbon says who acts and what they face');
  await chips(0)[1].click(); // SB raises
  await until('BB', () => acting() === 'BB' && look(5).text === '0.0' && look(AA).text === '+5.0');
  assert.deepEqual(asked, [[], [1]]);
  assert.equal(look(KK).text, '+0.7', 'less than the blind is lost: better than a fold');
  assert.match(look(AA).tip, /^AA: \+5\.00 bb\nFold: 0\.00 bb/);
  await chips(1)[1].click(); // and BB too: the flop
  await until('the flop', () => /^FLOP/.test(els.nodeTitle.textContent));
  assert.ok(seg.classList.contains('hidden'), 'a flop has a range, not a decision');
  assert.match(look(AA).bars, /#f28c26/);
  assert.match(legend(), /range at the flop/);
  await els.ribbon.querySelectorAll('.hist-seg')[0].click();
  await until('SB again', () => acting() === 'SB' && look(5).text === '0.0');
  assert.equal(els.nodeTitle.textContent, '', 'the flop\'s words are gone');
  assert.ok(!seg.classList.contains('hidden'));
  assert.deepEqual(asked, [[], [1]], 'nothing is asked twice');
});

test('an answer that comes late is not painted on another decision, and only one question is out at a time', async t => {
  const hold = [];
  const { acting, els, asked, strategy, ev, look, legend, note, chips } = await lab(t, { intercept: async ({ route }) => {
    if (route === 'action-evs') await new Promise(done => hold.push(done));
  } });
  await ev.click();
  await until('the first question', () => hold.length === 1);
  assert.match(note(), /^Working out the EVs/);
  assert.equal(legend(), '', 'no key to colors that are not there');
  assert.deepEqual([look(AA).text, look(AA).bars], ['', ''], 'no numbers and no strategy colors meanwhile');
  assert.match(look(AA).tip, /Fold {2}60\.0%/, 'the frequencies stay in the tip');
  await chips(0)[1].click();
  await until('BB', () => acting() === 'BB');
  assert.deepEqual(asked, [[]], 'the second question waits for the first');
  hold[0]();
  await until('the second question', () => hold.length === 2);
  assert.equal(look(5).text, '', 'SB\'s EVs are not BB\'s');
  assert.deepEqual(asked, [[], [1]]);
  hold[1]();
  await until('BB\'s own', () => look(5).text === '0.0' && look(AA).text === '+5.0');
  assert.equal(note(), '');

  // back to the strategy before the answer: it stays the strategy
  await chips(0)[0].click();
  await until('the third question', () => hold.length === 3);
  await strategy.click();
  assert.equal(note(), '');
  hold[2]();
  await wait(30);
  assert.match(look(AA).bars, /60\.0%/);
  assert.match(legend(), /colors = what/);
});

test('EVs that gave way are no failure: they are asked for again', async t => {
  let busy = true;
  const hold = [];
  const { acting, els, asked, ways, errors, ev, look, note, chips } = await lab(t, { level: GIVES_WAY_LEVEL, intercept: async ({ route, ok }) => {
    if (route !== 'action-evs' || !busy) return;
    await new Promise(done => hold.push(done));
    return ok(null);
  } });
  await ev.click();
  await until('the question', () => hold.length === 1);
  // another window wants the game: the decision stays on screen
  hold[0]();
  await until('the same question again', () => hold.length === 2);
  assert.match(note(), /^Working out the EVs/);
  assert.deepEqual(asked, [[], []]);
  assert.deepEqual(ways, [true, true]);
  // a click wants it: the player walks on, and comes back later
  await chips(0)[1].click();
  hold[1]();
  await until('BB', () => acting() === 'BB' && hold.length === 3);
  busy = false;
  hold[2]();
  await until('BB\'s EVs', () => look(AA).text === '+5.0');
  await els.ribbon.querySelectorAll('.hist-seg')[0].click();
  await until('SB\'s, asked for again', () => acting() === 'SB' && look(AA).text === '+4.0');
  assert.equal(note(), '');
  assert.deepEqual(errors, []);
});

test('an older server is not asked to give way', async t => {
  const { ways, ev, look } = await lab(t, { level: GIVES_WAY_LEVEL - 1 });
  await ev.click();
  await until('the EVs', () => look(AA).text === '+4.0');
  assert.deepEqual(ways, [undefined]);
});

test('with prizes a free check counts from what the server says giving up is worth', async t => {
  for (const [zero, text, words] of [[Array(169).fill(-0.4), '+0.6', /against giving it up: here checking is free/], [undefined, '+0.2', /counted from the deal/]]) {
    localStorage.clear();
    const { ev, look, legend } = await lab(t, { level: GIVES_WAY_LEVEL, cfg: { icm: { payouts: [50, 30, 20] } }, intercept: ({ route, ok, publication }) => {
      const step = { kind: 'action', actor: 0, actor_pos: 'SB', chosen: null, pot: 2, actions: [{ kind: 'check', label: 'Check', freq: 0.6 }, { kind: 'raise', label: 'Raise 3', to: 3, freq: 0.4 }] };
      if (route === 'node') return ok({ ...step, positions: config.positions, live: [true, true], invested: [1, 1], reach_prob: 1, reach: Array(169).fill(1),
        strategy: rows(0.6, 0.4), publication: publication(), history: [step] });
      if (route === 'action-evs') return ok({ evs: rows(0.2, 0.1), hand: Array(169).fill(0.2), zero, note: null, iteration: 70, publication: publication() });
    } });
    await ev.click();
    await until('the EVs', () => look(AA).text === text);
    assert.match(legend(), words);
  }
});

test('an answer that comes when the chart is gone paints nothing', async t => {
  let done = null, solved = true;
  const { page, els, game, seg, ev, look, legend, note } = await lab(t, { intercept: async ({ route, ok, publication }) => {
    if (route === 'action-evs') await new Promise(go => { done = go; });
    if (route === 'node' && !solved) {
      const step = { kind: 'action', actor: 0, actor_pos: 'SB', chosen: null, pot: 1.5, actions: [{ kind: 'fold', label: 'Fold' }] };
      return ok({ ...step, positions: config.positions, live: [true, true], invested: [0.5, 1], reach: Array(169).fill(1), strategy: null,
        strategy_note: 'Not solved yet', publication: publication(), history: [step] });
    }
  } });
  await ev.click();
  await until('the question', () => !!done);
  solved = false; // another tab built the game anew
  game.meta = { ...game.meta, revision: 4 };
  await page.refresh();
  await until('no chart', () => /Not solved yet/.test(words(els.gridCap)));
  assert.ok(seg.classList.contains('hidden') && els.grid.classList.contains('hidden'));
  done();
  await wait(30);
  assert.deepEqual([look(AA).text, legend(), note()], ['', '', '']);
});

test('a solve that runs, an edit elsewhere and a failed request each say so, and nothing old stays', async t => {
  let fail = true;
  const { page, game, asked, errors, ev, look, note } = await lab(t, { intercept: ({ route }) => {
    if (route === 'action-evs' && fail) return { ok: false, status: 500, headers: { get: () => 'text/plain' }, text: async () => 'out of <b>luck</b>' };
  } });
  await ev.click();
  await until('the failure', () => /Could not work out the EVs/.test(note()));
  assert.match(note(), /out of .*luck.*Click EV to try again/);
  assert.equal(look(AA).text, '');
  await wait(30);
  assert.equal(asked.length, 1, 'it does not keep asking by itself');
  fail = false;
  await ev.click();
  await until('the EVs', () => look(AA).text === '+4.0');

  // another tab edited the game: the answer kept is for the old strategy
  game.meta = { ...game.meta, revision: 4 };
  await page.refresh();
  await until('EVs of the new strategy', () => asked.length === 3 && look(AA).text === '+4.0');
  // a solve starts: its EVs come at its end
  game.state = 'running';
  game.meta = { ...game.meta, revision: 5 };
  await page.refresh();
  await until('the wait', () => /EVs come when the solve stops/.test(note()));
  assert.equal(look(AA).text, '');
  assert.equal(asked.length, 3, 'a running solve is not asked');
  game.state = 'done';
  game.iteration = 140;
  await until('its EVs', () => look(AA).text === '+4.0');
  assert.equal(asked.length, 4);
  assert.deepEqual(errors, []);
});

test('an answer about another strategy than the one on screen is not shown as this one\'s', async t => {
  let ahead = true;
  const { asked, ev, look, legend } = await lab(t, { intercept: ({ route, game, publication, ok }) => {
    if (route !== 'action-evs' || !ahead) return;
    ahead = false;
    game.meta = { ...game.meta, revision: 4 }; // edited in another tab before this question got there
    return ok({ evs: rows(9, 9), hand: Array(169).fill(9), note: null, iteration: 70, publication: publication() });
  } });
  await ev.click();
  await until('the right EVs', () => look(AA).text === '+4.0');
  assert.equal(asked.length, 2);
  assert.doesNotMatch(legend(), /9\.0/);
});

test('the server\'s own reason is shown, as text, and an empty line has its words', async t => {
  let reason = 'Trust <i>is</i> low';
  const { page, ev, look, legend, note, els, game } = await lab(t, { cfg: { icm: { payouts: [50, 30, 20] } }, intercept: ({ route, publication, ok }) => {
    if (route === 'action-evs') return ok({ evs: rows(1, 1), hand: Array(169).fill(null), note: reason, iteration: 70, publication: publication() });
  } });
  await ev.click();
  await until('the reason', () => note() === 'Trust <i>is</i> low');
  assert.equal(els.fillSeg.querySelector('i'), null);
  assert.equal(legend(), '');
  assert.equal(look(AA).text, '');
  assert.match(look(AA).tip, /^AA\nFold/, 'no action EVs either: they are against the wrong players');
  reason = null;
  game.meta = { ...game.meta, revision: 4 };
  await page.refresh();
  await until('the words', () => /the other players almost never take this line/.test(note()));
});

test('painting a player\'s range goes back to Strategy', async t => {
  const policy = { call: Array(169).fill(0), raise: Array(169).fill(0.2), jam: Array(169).fill(0), raise_size: 'min' };
  const profile = { name: 'Caller', buckets: Array(5).fill(policy), postflop: { cbet: [30, 40, 50], fold_to_bet: [45, 48, 52], raise_bet: 9, donk: 22, bet_size: 'min' } };
  const { els, ev, strategy, look, legend } = await lab(t, { intercept: ({ route, game }) => {
    if (route === 'session') game.seats = [{ profile }, {}];
  } });
  await ev.click();
  await until('the EVs', () => look(AA).text === '+4.0');
  Object.assign(El.prototype, { showModal() { this.open = true; }, close() { this.open = false; } }); // the editor is a dialog
  const edit = els.modelBox.querySelectorAll('button').find(b => b.textContent === 'edit');
  await edit.click();
  assert.ok(document.getElementById('pfl-paint'), 'the editor is open');
  assert.equal(strategy.attrs['aria-pressed'], 'true');
  assert.match(look(AA).bars, /60\.0%/);
  assert.match(legend(), /colors = what SB does/);
});

for (const [who, options] of [
  ['an older server', { level: 55 }],
  ['a server without a version', { intercept: ({ route }) => { if (route === 'version') throw new Error('offline'); } }],
]) {
  test(`${who} has no EV switch and is not asked`, async t => {
    const { seg, asked, look } = await lab(t, options);
    await wait(20);
    assert.ok(seg.classList.contains('hidden'));
    assert.match(look(AA).bars, /60\.0%/);
    assert.deepEqual(asked, []);
  });
}

test('the pre-solved charts have no EVs', async t => {
  const { els, seg, asked, ev, look } = await lab(t, { intercept: ({ route, ok, data }) => {
    if (route === 'rangelab') return ok({ total: 1, dirs: [], games: [{ tag: 'g', label: 'Game', variants: [{ key: 'v', label: 'V', depths: [100] }] }] });
    if (route === 'node' && data.tag) {
      const step = { kind: 'action', actor: 0, actor_pos: 'SB', chosen: null, pot: 1.5,
        actions: [{ kind: 'fold', label: 'Fold', freq: 0.5 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5, freq: 0.5 }] };
      return ok({ ...step, path: [], posts: [0.5, 1], positions: ['SB', 'BB'], live: [true, true], invested: [0.5, 1], reach: Array(169).fill(1),
        strategy: rows(0.5, 0.5), history: [step], game: { label: 'Game', variant_label: 'V', depth: 100 } });
    }
  } });
  await ev.click();
  await until('the EVs', () => look(AA).text === '+4.0');
  els.source.value = 'canonical';
  await els.source.fire('change');
  await until('the charts', () => /50\.0%/.test(look(AA).bars));
  assert.ok(seg.classList.contains('hidden'));
  assert.equal(asked.length, 1);
  els.source.value = 'solve';
  await els.source.fire('change');
  await until('the solve again, still on EV', () => look(AA).text === '+4.0');
  assert.equal(asked.length, 1);
  localStorage.clear();
});
