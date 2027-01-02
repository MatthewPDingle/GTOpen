// The Preflop Lab's saved games and its scenario list (web/js/preflop_lab.js) on the page's own index.html, against a
// small server made up here. A game has the name of its save after a refresh and in a second window, as long as it is
// the game in that file. The list names the scenario a game was built from.
// node tools/test_preflop_saved.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { reply, until, wait, words } from './mini_dom.mjs';
import { scenarioConfig } from '../web/js/preflop_scenarios.js';
import { SITE_SCENARIOS } from '../web/js/preflop_sites.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
const html = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
const boxes = [...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)];

// ----- the server: one open game, and saves that are another object each time a file is written -----
let open = null, disk = {}, scenarios = [], sessions = 0, old = false, hold = {};
let sent = null; // the last game built
const start = more => {
  open = { session: `s${++sessions}`, revision: 0, state: 'idle', iteration: 0, save: null, opened: false, ...more };
};
const keep = name => { disk[name] = { config: open.config, iteration: open.iteration }; open.save = { name, file: disk[name], revision: open.revision }; };
const says = () => {
  const { save, revision, opened } = open;
  return old ? {} : { saved: save && save.revision === revision && disk[save.name] === save.file ? save.name : null, opened };
};
const stamp = () => ({ session_id: open.session, revision: open.revision, locks_moved: false, lock_count: 0 });
const session = () => {
  const { opened, ...saved } = says();
  return { config: open.config, seats: open.config.positions.map(() => ({})), state: open.state, iteration: open.iteration, hero: null, locks: [], lock_state: stamp(), ...saved };
};
/** A solve that another window or this one started has ended. */
const solved = iteration => { open.state = 'done'; open.iteration = iteration; };
const view = path => {
  const names = open.config.positions, i = Math.min(path.length, names.length - 1);
  const actions = [{ kind: 'fold', label: 'Fold', freq: 0.6 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5, freq: 0.4 }];
  const step = { kind: 'action', actor: i, actor_pos: names[i], pot: 1.5, actions };
  return {
    ...step, positions: names, live: names.map(() => true), invested: names.map(() => 0), reach: Array(169).fill(1), reach_prob: 1,
    strategy: actions.flatMap(a => Array(169).fill(a.freq)), publication: stamp(), history: [{ ...step, chosen: null }],
  };
};
const ok = data => reply(200, data);
const refused = (status, why) => ({ ok: false, status, headers: { get: () => 'text/plain' }, text: async () => why });
function answer(path, body, expected) {
  if (path === '/api/version') return ok({ version: '1', server_level: old ? 62 : NEEDS_SERVER_LEVEL });
  if (path === 'status') {
    return ok(open ? { ...stamp(), state: open.state, iteration: open.iteration, published_iteration: open.iteration, hero: null, ...says() } : { session_id: 'none', revision: 0 });
  }
  if (path === 'session') return open ? ok(session()) : refused(400, 'no preflop game built yet');
  if (path === 'estimate') return ok({ ok: true, nodes: 1000, mem_bytes: 1e6 });
  if (path === 'spot') {
    if (open && expected && expected !== `${open.session}.${open.revision}`) return refused(409, 'The preflop game changed.');
    sent = body;
    start({ config: body });
    return ok({ nodes: 1000, lock_state: stamp() });
  }
  if (path === 'solve') { open.state = 'running'; open.opened = false; open.revision++; return ok({ ok: true }); }
  if (path === 'save') { keep(disk[body.name.toLowerCase()] ? body.name.toLowerCase() : body.name); return ok({ ok: true, iteration: open.iteration, ...(old ? {} : { saved: open.save.name }) }); }
  if (path === 'load') {
    const file = disk[body.name];
    start({ ...file, state: 'stopped', opened: true });
    open.save = { name: body.name, file, revision: 0 };
    // the engine writes the usual stack-off rate out
    if (open.config.icm) open.config = { ...open.config, icm: { stack_off: 0.4, ...open.config.icm } };
    return ok({ ...session(), saved: undefined });
  }
  if (path === 'node') return ok(view(body.path));
  if (path === 'locks') return ok({ locks: [], lock_state: stamp() });
  if (path === 'saves') return ok(Object.keys(disk));
  if (path === 'capabilities') return ok({});
  if (path === 'scenarios') return ok(scenarios);
  if (path === 'scenarios/save') { scenarios = [...scenarios.filter(s => s.name !== body.name), { ...body.scenario, name: body.name }]; return ok({ ok: true }); }
  return ok([]);
}
globalThis.fetch = async (url, opt = {}) => {
  const { pathname, searchParams } = new URL(url, 'http://x'), path = pathname.replace('/api/preflop/', '');
  const out = answer(path, opt.body ? JSON.parse(opt.body) : {}, searchParams.get('expected')); // as things are now, however late it comes
  await hold[path];
  return out;
};
/** Replies of `path` are late from now on. Gives back what lets them go. */
function late(path) {
  let go;
  hold[path] = new Promise(done => { go = done; });
  return () => { delete hold[path]; go(); };
}

// ----- windows of the browser: each has the page's own boxes, and hears only its own focus -----
const asked = [], errors = [], told = [];
let yes = false, name = '', offered = '';
globalThis.confirm = text => { asked.push(text); return yes; };
globalThis.prompt = (_, text) => { offered = text; return name; };
let heard = {};
for (const target of [globalThis, document]) {
  const listen = target.addEventListener.bind(target);
  target.addEventListener = (type, fn, more) => { if (type === 'focus' || type === 'visibilitychange') heard[type] = fn; else listen(type, fn, more); };
}
const { initPreflopLab } = await import('../web/js/preflop_lab.js');
/** A window that is opened, or refreshed. */
async function page() {
  document.body.innerHTML = html;
  const els = Object.fromEntries(boxes.map(m => [m[1], document.getElementById(m[2])]));
  const own = heard = {};
  initPreflopLab({ els, onExport() {}, onExport3() {}, gotoSetup() {}, toast: (text, bad) => (bad ? errors : told).push(text) });
  const chip = document.getElementById('pfl-save-state'), status = els.status;
  const it = {
    els,
    save: () => words(chip), chips: () => words(status),
    scenario: () => els.preset.options.find(o => o.value === els.preset.value)?.textContent,
    focus: () => own.focus(),
    shown: () => own.visibilitychange(), // back to its tab
    says: async (what, more = '') => until(`"${what}", not "${words(chip)}"`, () => words(chip) === what && words(status).includes(more)),
    pick: async which => { els.preset.value = els.preset.options.find(o => o.textContent === which).value; await els.preset.fire('change'); },
    load: async which => { els.savedSel.value = which; await els.savedSel.fire('change'); await els.loadGame.click(); },
    keep: async as => { await until('SAVE', () => !els.saveGame.disabled); name = as; await els.saveGame.click(); },
    solve: async rounds => { await els.solve.click(); await until('a solve', () => open.state === 'running'); solved(rounds); },
  };
  await wait(30);
  return it;
}
const fresh = () => { open = null; disk = {}; scenarios = []; old = false; hold = {}; yes = false; asked.length = errors.length = told.length = 0; localStorage.clear(); };
const HU = 'HU 25bb: limp, raise, jam';

test('a saved game has its name after a refresh, until it is solved on', async () => {
  fresh();
  let p = await page();
  await p.pick(HU);
  await p.solve(94);
  await p.says('2-max 25bb · iter 94 · unsaved', 'done · iter 94');
  await p.keep('mine');
  await p.says('mine · iter 94 · saved');

  let go = late('status'); // the name is there before it answers
  p = await page();
  await p.says('mine · iter 94 · saved');
  assert.equal(p.scenario(), HU);
  go();
  await p.load('mine');
  assert.deepEqual(asked, [], 'nothing is lost');
  await p.says('mine · iter 94 · saved', 'opened · iter 94');
  assert.equal(p.scenario(), HU);

  await p.solve(140);
  await p.says('2-max 25bb · iter 140 · unsaved', 'done · iter 140');
  p = await page();
  await p.says('2-max 25bb · iter 140 · unsaved');
  await p.load('mine');
  assert.match(asked[0], /discard the unsaved solve/);
  assert.deepEqual(errors, []);
});

test('two windows on one game: each says what the other did when the user comes back to it', async () => {
  fresh();
  const a = await page();
  await a.pick(HU);
  await a.solve(94);
  await a.says('2-max 25bb · iter 94 · unsaved');
  const b = await page();
  await b.says('2-max 25bb · iter 94 · unsaved');
  await b.keep('mine');
  await b.says('mine · iter 94 · saved');
  a.focus();
  await a.says('mine · iter 94 · saved');
  await b.solve(200);
  await b.says('2-max 25bb · iter 200 · unsaved');
  a.shown();
  await a.says('2-max 25bb · iter 200 · unsaved');
  await a.keep('longer');
  await a.says('longer · iter 200 · saved');
  b.focus();
  await b.says('longer · iter 200 · saved');
  assert.deepEqual([asked, errors], [[], []]);

  // solved on once more, and BUILD in the other window before it looked: refused, nothing is lost
  await a.solve(300);
  await a.says('2-max 25bb · iter 300 · unsaved');
  await b.els.build.click();
  assert.deepEqual([asked, errors], [[], ['409 — The preflop game changed.']]);
  await b.says('2-max 25bb · iter 300 · unsaved');
  // another game in the one window: the other has none
  yes = true;
  await b.load('mine');
  assert.match(asked[0], /discard the unsaved solve/);
  await b.says('mine · iter 94 · saved', 'opened');
  a.focus();
  await until('closed', () => /that game is closed/.test(a.save()));
});

test('a save that is gone, or another game in its place, does not name the open one', async () => {
  fresh();
  const p = await page();
  await p.pick(HU);
  await p.solve(94);
  await p.keep('mine');
  await p.says('mine · iter 94 · saved');
  delete disk.mine;
  p.focus();
  await p.says('2-max 25bb · iter 94 · unsaved');

  await p.keep('mine');
  await p.says('mine · iter 94 · saved');
  disk.mine = { config: open.config, iteration: 7 };
  // straight to BUILD: it asks before the only copy goes
  await p.els.build.click();
  assert.match(asked[0], /discard the unsaved solve/);
  await p.says('2-max 25bb · iter 94 · unsaved');
});

test('BUILD in a window whose game was closed asks only when the game that is open now is not saved', async () => {
  fresh();
  const a = await page();
  await a.pick(HU);
  await a.solve(94);
  await a.says('2-max 25bb · iter 94 · unsaved');
  start({ config: open.config, state: 'done', iteration: 50 });
  a.focus();
  await until('closed', () => /that game is closed/.test(a.save()));
  await a.els.build.click();
  assert.equal(asked.length, 1);
  keep('theirs');
  await a.els.build.click();
  assert.equal(asked.length, 1);
  await until('built', () => /SAVE needs one/.test(a.save()));
});

test('a look at the wrong moment changes nothing', async () => {
  fresh();
  const p = await page();
  await p.pick(HU);
  await p.solve(94);
  await p.says('2-max 25bb · iter 94 · unsaved', 'done');
  // a status from before the file was there
  let go = late('status');
  p.focus();
  await wait(20);
  await p.keep('mine');
  go();
  await wait(60);
  assert.equal(p.save(), 'mine · iter 94 · saved');
  // the server has the next game open already, the page waits for it
  go = late('load');
  const loading = p.load('mine');
  await wait(20);
  p.focus();
  await wait(60);
  assert.equal(p.save(), 'mine · iter 94 · saved');
  go();
  await loading;
  await p.says('mine · iter 94 · saved', 'opened · iter 94');
});

test('the name is that of the solved game and of the file, not of the form', async () => {
  fresh();
  const p = await page();
  await p.pick(HU);
  await p.solve(94);
  await p.says('2-max 25bb · iter 94 · unsaved');
  p.els.stack.value = '77'; // nobody built that yet
  await p.els.stack.fire('input');
  await p.keep('mine');
  assert.equal(offered, '2-max 25bb iter94');
  // Windows and macOS: one file, which keeps the name it was given first
  yes = true;
  await p.keep('MINE');
  await p.says('mine · iter 94 · saved');
  assert.match(asked[0], /"mine" already exists/);
  assert.equal(told.at(-1), 'game saved — "mine" (iter 94)');
});

test('an older GTOpen does not say what is saved or opened: as before', async () => {
  fresh();
  old = true;
  let p = await page();
  await p.pick(HU);
  await p.solve(94);
  await p.says('2-max 25bb · iter 94 · unsaved');
  await p.keep('mine');
  await wait(40);
  p.focus();
  await wait(40);
  assert.equal(p.save(), 'mine · iter 94 · saved');
  await p.load('mine');
  await p.says('mine · iter 94 · saved', 'stopped · iter 94');
  p = await page();
  await p.says('2-max 25bb · iter 94 · unsaved');
  assert.deepEqual(errors, []);
});

// ----- the scenario list -----
/** BUILD, SOLVE and SAVE, then the game opened again; the list's word for it. */
async function again(p) {
  yes = true;
  await p.els.build.click();
  assert.deepEqual(errors, []);
  solved(20);
  keep('again');
  await p.load('again');
  return p.scenario();
}
/** The settings of a game that a scenario has: all but how hands are valued. (0.02 / 0.05 is not quite 0.4.) */
const settings = ({ realization, leaf_net, leaf_net_3p, leaf_net_icm, card_removal, folded_cards, ...rest }) =>
  JSON.parse(JSON.stringify(rest, (_, v) => (typeof v === 'number' ? +v.toPrecision(9) : v)));

test('every built-in scenario is found again', async () => {
  fresh();
  let p = await page();
  const names = p.els.preset.options.map(o => o.textContent);
  assert.ok(names.length > SITE_SCENARIOS.length);
  for (const which of names) {
    await p.pick(which);
    assert.equal(await again(p), which);
    // the rule compares what the form builds
    const site = SITE_SCENARIOS.find(s => s.name === which);
    if (site) assert.deepEqual(settings(sent), settings(scenarioConfig(site)));
  }
  p = await page();
  assert.equal(p.scenario(), names.at(-1), 'after a refresh too');

  // two sites with one table: without the last pick it is the first of them
  const twin = SITE_SCENARIOS.find(s => s.name.startsWith('GGPoker NL2 '));
  await p.pick(twin.name);
  assert.equal(await again(p), twin.name);
  localStorage.clear();
  p = await page();
  assert.equal(p.scenario(), SITE_SCENARIOS[0].name);
});

test('a game with older flop values is not its scenario of today, so that one can be picked', async () => {
  fresh();
  let p = await page();
  const { els } = p, old = '6-max 100bb low-stakes: limps + 5% rake';
  const kept = async (which, change) => {
    await p.pick(which);
    yes = true;
    await els.build.click();
    solved(20);
    change(open.config);
    keep('from last month');
    await p.load('from last month');
    return p.scenario();
  };
  assert.equal(await kept(old, c => { delete c.leaf_net_3p; }), `Older flop values: ${old}`);
  assert.ok(els.scnDel.classList.contains('hidden'));
  await els.build.click(); // as it was solved
  assert.deepEqual([sent.leaf_net, sent.leaf_net_3p], ['v4', undefined]);
  await p.pick(old);
  await els.build.click();
  assert.deepEqual([sent.leaf_net, sent.leaf_net_3p], ['v4', 'v1']);
  assert.equal(p.scenario(), old);
  assert.equal(await kept(old, c => { c.leaf_net = 'v3'; }), `Older flop values: ${old}`);
  // heads-up there is no flop three players see
  assert.equal(await kept(HU, c => { delete c.leaf_net_3p; }), HU);
  assert.equal(await kept(HU, c => { c.leaf_net = 'v2'; }), `Older flop values: ${HU}`);
  assert.equal(els.preset.options.filter(o => o.value === '-1').length, 1);
  assert.deepEqual(errors, []);
});

test('your own scenarios are found again, whatever is set in them', async () => {
  fresh();
  const p = await page(), { els } = p;
  const set = async (e, value) => { e.value = value; await e.fire('input'); await e.fire('change'); };
  const tick = async (e, on) => { e.checked = on; await e.fire('change'); };
  const panel = document.querySelector('.pfl-icm'), seats = () => document.querySelector('.pfl-seat-stacks').querySelectorAll('input');
  const prizes = on => tick(panel.querySelectorAll('input').find(e => e.type === 'checkbox'), on);
  const keepScenario = async as => {
    name = as;
    await els.scnSave.click();
    await until(as, () => scenarios.some(s => s.name === as) && p.scenario() === as);
    assert.ok(!els.scnDel.classList.contains('hidden'), 'it can be deleted');
    assert.equal(await again(p), as);
    assert.ok(!els.scnDel.classList.contains('hidden'));
    if (!sent.icm) assert.deepEqual(settings(sent), settings(scenarioConfig(scenarios.find(s => s.name === as))));
  };
  await p.pick('6-max 100bb low-stakes: limps + 5% rake');
  await again(p); // some game is open: from now on the list goes by the form
  await set(seats()[3], '40');
  await keepScenario('a short button');
  await keepScenario('a copy of it');
  await set(els.opens, '2.50, 4');
  await tick(els.limps, false); // the box for limpers keeps its 1
  await set(els.sideGame, 'seven_deuce');
  await set(els.splash, '5');
  for (const b of els.coldCallSeats.querySelectorAll('button').slice(0, 2)) await b.click();
  await keepScenario('my table');
  assert.deepEqual(sent.no_cold_call_seats, [1, 2]);
  await els.limpSeats.querySelectorAll('button').at(-1).click();
  await keepScenario('only the small blind limps');
  assert.deepEqual(sent.no_limp_seats, [0, 1, 2, 3]);
  await set(els.splash, '6');
  assert.match(await again(p), /^Current game/, 'another splash pot is another game');

  // a tournament: no rake, and the bounties of a progressive one
  await prizes(true);
  await keepScenario('final table');
  await set(panel.querySelectorAll('select')[1], 'pko');
  await set(seats().at(-1), '3');
  await keepScenario('final table with bounties');
  await set(panel.querySelector('textarea'), '60, 40');
  assert.match(await again(p), /^Current game/, 'other prizes');
  await prizes(false);
  assert.match(await again(p), /^Current game/, 'the same table for chips');
  assert.deepEqual(errors, []);
});

test('a game without blinds: both boxes at 0, its scenario, and back', async () => {
  fresh();
  const p = await page(), { els } = p;
  const set = async (e, value) => { e.value = value; await e.fire('input'); await e.fire('change'); };
  const tick = async (e, on) => { e.checked = on; await e.fire('change'); };
  const seat = (box, name) => box.querySelectorAll('button').find(b => b.textContent === name);
  const lit = box => box.querySelectorAll('button').filter(b => b.attrs['aria-pressed'] === 'true').map(b => b.textContent).join(' ');
  const lines = () => [els.anteBy.value, els.straddleType.value, lit(els.limpSeats), lit(els.coldCallSeats)];
  await p.pick('6-max 100bb low-stakes: limps + 5% rake');
  await set(els.ante, '1');
  await set(els.anteBy, 'bb');
  await tick(els.limps, false);
  await seat(els.limpSeats, 'SB').click();
  await tick(els.coldCalls, false);
  await seat(els.coldCallSeats, 'BB').click();
  // one blind at 0 changes nothing yet, and BUILD says what is missing
  await set(els.smallBlind, '0');
  assert.deepEqual(lines(), ['bb', 'none', 'SB', 'BB']);
  await els.build.click();
  assert.match(errors.pop(), /set both blinds to 0/);
  await set(els.bigBlind, '0');
  // everyone pays the ante, no seat has anything to limp for, and there is no big blind to call
  assert.deepEqual(lines(), ['each', 'none', '', '']);
  assert.ok([els.anteBy, els.limps, els.straddleType].every(e => e.disabled) && !els.coldCalls.disabled);
  assert.equal(els.limpSeats.querySelectorAll('span').length, 6);
  // the small blind first and then the big one: all is as it was, and the box is 1 whatever is typed
  await set(els.smallBlind, '0.5');
  await set(els.bigBlind, '2');
  assert.deepEqual([els.bigBlind.value, ...lines()].map(String), ['1', 'bb', 'none', 'SB', 'BB']);
  assert.ok(![els.anteBy, els.limps, els.straddleType].some(e => e.disabled));

  await set(els.smallBlind, '0');
  await set(els.bigBlind, '0');
  await tick(els.coldCalls, true);
  yes = true;
  name = 'boot game';
  await els.build.click(); // some game is open: from now on the list goes by the form
  await els.scnSave.click();
  await until('boot game', () => p.scenario() === 'boot game');
  assert.equal(await again(p), 'boot game');
  assert.deepEqual([sent.positions, sent.posts, sent.ante], [['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN'], [0, 0, 0, 0, 0, 0], 1]);
  assert.deepEqual([sent.limp, sent.bb_ante, sent.limper_extra, sent.utg_straddle, sent.no_cold_call_seats], [false, undefined, undefined, undefined, undefined]);
  assert.deepEqual(settings(sent), settings(scenarioConfig(scenarios[0])));

  // another scenario has its blinds, and this one has none again
  await p.pick(HU);
  assert.deepEqual([els.smallBlind.value, els.bigBlind.value].map(Number), [0.5, 1]);
  assert.ok(!els.limps.disabled);
  await p.pick('boot game');
  assert.deepEqual([els.smallBlind.value, els.bigBlind.value].map(Number), [0, 0]);
  assert.deepEqual(errors, []);
  // two players always have blinds
  await set(els.players, '2');
  await els.build.click();
  assert.match(errors.pop(), /3 or more players/);
});
