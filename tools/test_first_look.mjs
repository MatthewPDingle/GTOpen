// What Browse and the Preflop Lab say while there is nothing to see yet, and what an empty size box says.
// node tools/test_first_look.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until, wait, words } from './mini_dom.mjs';
import { noChart } from '../web/js/preflop_status.js';
import { neverSolved } from '../web/js/live_solve.js';
import { Browser } from '../web/js/browse.js';

const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const app = web('js/app.js'), html = web('index.html');
const page = () => { document.body.innerHTML = html.replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, ''); };
const hidden = el => el.classList.contains('hidden');

// ----- the words of the Lab -----
const lab = { canonical: false, empty: false, built: false, running: false, iteration: -1 };
assert.equal(noChart(lab), null, 'the server was not heard yet');
assert.match(noChart({ ...lab, empty: true }).text, /^Pick a scenario or .* press SOLVE\./);
assert.equal(noChart({ ...lab, empty: true, doing: 'Building a new game' }).title, 'Building a new game…');
assert.equal(noChart({ ...lab, built: true, iteration: 0 }).title, 'Not solved yet');
assert.match(noChart({ ...lab, built: true, iteration: 1, button: 'RE-SOLVE' }).text, /^Press RE-SOLVE\./);
assert.equal(noChart({ ...lab, built: true, iteration: 0, running: true }).title, 'Solving…');
for (const running of [false, true]) assert.equal(noChart({ ...lab, built: true, iteration: 70, running }), null, 'its chart is being read');
// pre-solved GTO charts: a word only when this computer has none (undefined: not counted yet)
for (const charts of [undefined, 12]) assert.equal(noChart({ ...lab, canonical: true, charts, empty: true, running: true }), null);
assert.match(noChart({ canonical: true, charts: 0 }).text, /note under .*Ranges from/);

// ----- the Lab itself, against a small server made up here -----
const NONE = { ok: false, status: 400, text: async () => 'no preflop game built yet' };
const config = { positions: ['SB', 'BB'], posts: [0.5, 1], stack: 25, open_raises: [2.5], raise_mults: [3], max_raises: 2, limp: false, add_allin: false, realization: 'balanced' };
const stamp = (session_id, revision) => ({ session_id, revision, locks_moved: false, lock_count: 0 });
const node = meta => {
  const step = { kind: 'action', actor: 0, actor_pos: 'SB', chosen: null, pot: 1.5, actions: [{ kind: 'fold', label: 'Fold', freq: 0.6 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5, freq: 0.4 }] };
  return { ...step, positions: config.positions, live: [true, true], invested: [0.5, 1], reach_prob: 1, reach: Array(169).fill(1), strategy: step.actions.flatMap(a => Array(169).fill(a.freq)), publication: meta, history: [step] };
};
async function openLab(server) {
  page();
  globalThis.fetch = async (url, opt = {}) => {
    const route = String(url).split('?')[0].split('/').at(-1), body = opt.body ? JSON.parse(opt.body) : {};
    if (server[route]) return server[route](body);
    if (route === 'version') return reply(200, { version: '1', server_level: 99 });
    if (route === 'estimate') return reply(200, { ok: true, nodes: 101, mem_bytes: 1e6 });
    if (route === 'locks') return reply(200, { locks: [], lock_state: server.meta });
    if (['archetypes', 'profiles', 'saves', 'scenarios'].includes(route)) return reply(200, []);
    return reply(200, {});
  };
  const from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
  // everything that is ever put on the screen there
  const shown = [], toggle = els.empty.classList.toggle.bind(els.empty.classList);
  const list = els.empty.classList;
  list.toggle = (name, on) => { if (name === 'hidden' && !on && shown.at(-1) !== words(els.empty)) shown.push(words(els.empty)); return toggle(name, on); };
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  initPreflopLab({ els, onExport() {}, onExport3() {}, toast: text => server.said?.push(text), gotoSetup() {} });
  return { els, shown, says: () => (hidden(els.empty) ? '' : words(els.empty)) };
}
/** A request that is answered when the test says so. */
const later = () => { let answer; const reply = new Promise(ok => { answer = ok; }), ask = () => { ask.asked = true; return reply; }; return Object.assign(ask, { answer }); };

assert.match(html, /id="pfl-empty" class="[^"]*\bhidden\b/, 'nothing flashes up while the page loads');
{
  const server = { session: later(), said: [], meta: stamp('a', 0), status: () => reply(200, { state: 'idle', iteration: 0 }) };
  const { els, says } = await openLab(server);
  await wait(20);
  assert.equal(says(), '', 'the server has not said yet whether it holds a game');
  server.session.answer(NONE);
  await until('what to do first', () => /^No game yet Pick a scenario/.test(says()));

  // pre-solved GTO charts, on a computer without them, and back
  const source = value => { els.source.value = value; els.source.fire('change'); };
  server['range-lab'] = later();
  for (const route of ['rangelab', 'range-lab', 'summary']) server[route] = server['range-lab'];
  source('canonical');
  assert.equal(says(), '', 'not counted yet');
  server['range-lab'].answer(reply(200, { total: 0, games: [], dirs: ['cache/rangelab'] }));
  await until('no charts', () => /^No pre-solved GTO charts on this computer/.test(says()));
  source('solve');
  assert.match(says(), /^No game yet/);

  // a game that the server refuses: the first words are back
  server.spot = later();
  let click = els.build.fire('click');
  await until('it is being built', () => says() === 'Building a new game…');
  server.spot.answer({ ok: false, status: 400, text: async () => 'too big' });
  await click;
  assert.match(says(), /^No game yet/);
  assert.match(server.said.join(), /too big/);

  // built, and nothing solved yet
  server.spot = () => reply(200, { nodes: 101, lock_state: server.meta });
  server.status = () => reply(200, { ...server.meta, state: 'idle', iteration: 0, published_iteration: 0 });
  await els.build.fire('click');
  assert.match(says(), /^Not solved yet Press SOLVE\./);

  // from the click on SOLVE until the first chart is there
  server.solve = later();
  server.node = later();
  click = els.solve.fire('click');
  await until('the solve starts', () => /^Solving…/.test(says()));
  server.meta = stamp('a', 1);
  let round = 1;
  server.status = () => reply(200, { ...server.meta, state: 'running', iteration: round, published_iteration: round });
  server.solve.answer(reply(200, { ok: true }));
  await click;
  await wait(30);
  assert.match(says(), /^Solving…/, 'one round is no chart yet');
  round = 2;
  await wait(1100);
  assert.match(says(), /^Solving…/, 'the chart is on its way');
  server.node.answer(reply(200, node(server.meta)));
  await until('the chart', () => !hidden(els.grid));
  assert.equal(says(), '');

  // GTOpen was restarted: the line over the chart's place says that, and nothing else does
  server.status = () => reply(200, {});
  await until('the game is gone', () => /GTOpen was restarted/.test(els.nodeTitle.textContent));
  assert.equal(says(), '');
}
// STOP in the first round, a new game after it, and a solve that is over before the page read its first status
{
  const server = { meta: stamp('c', 0), said: [], session: () => NONE, estimate: () => reply(200, { ok: true, nodes: 11, mem_bytes: 1e6 }), node: async () => { await wait(20); return reply(200, node(server.meta)); } };
  const is = (state, iteration) => { server.status = () => reply(200, { ...server.meta, state, iteration, published_iteration: iteration }); };
  server.spot = () => { is('idle', 0); return reply(200, { nodes: 11, lock_state: server.meta }); };
  const solved = (state, iteration) => { server.solve = () => { server.meta = stamp('c', server.meta.revision + 1); is(state, iteration); return reply(200, { ok: true }); }; };
  solved('stopped', 0);
  const { els, shown, says } = await openLab(server);
  await until('what to do first', () => says());
  await els.solve.fire('click');
  await until('it was stopped', () => /^Not solved yet Press RE-SOLVE\./.test(says()));
  shown.length = 0;
  await els.build.fire('click');
  assert.match(says(), /^Not solved yet Press SOLVE\./, 'the new game was never solved');
  assert.equal(shown.length, 2, shown.join(' / ')); // (being built, and this)
  solved('done', 60);
  shown.length = 0;
  await els.solve.fire('click');
  await until('the chart', () => !hidden(els.grid));
  assert.deepEqual(shown.map(text => text.split(' ')[0]), ['Solving…']);
  // the next game is being built: the old chart stays until it is there, without a word under it
  const spot = server.spot;
  server.spot = later();
  globalThis.confirm = () => true;
  let click = els.build.fire('click');
  await until('it is asked for', () => server.spot.asked);
  assert.deepEqual([hidden(els.grid), says()], [false, '']);
  server.spot.answer(spot());
  await click;
  assert.match(says(), /^Not solved yet/);
  // that one is gone, because GTOpen was restarted: the line above says it, and that is enough
  server.status = () => reply(200, {});
  server.spot = later();
  click = els.build.fire('click');
  await until('it is asked for', () => server.spot.asked);
  assert.match(els.nodeTitle.textContent, /^GTOpen was restarted/);
  assert.equal(says(), '');
  server.spot.answer(spot());
  await click;
  assert.match(says(), /^Not solved yet/);
}
// a page that is opened, or loaded again, with a game that is solved
{
  const meta = stamp('b', 3);
  const server = {
    meta, session: () => reply(200, { config, seats: [{}, {}], state: 'done', iteration: 70, hero: null, locks: [], lock_state: meta }),
    status: () => reply(200, { ...meta, state: 'done', iteration: 70, published_iteration: 70 }), node: async () => { await wait(20); return reply(200, node(meta)); },
  };
  // (first while the game is being solved, then a solve that is done)
  let state = 'running';
  Object.assign(server, {
    session: () => reply(200, { config, seats: [{}, {}], state, iteration: 70, hero: null, locks: [], lock_state: meta }),
    status: () => reply(200, { ...meta, state, iteration: 70, published_iteration: 70 }),
  });
  for (state of ['running', 'done']) {
    const { els, shown } = await openLab(server);
    await until('the chart', () => !hidden(els.grid));
    assert.deepEqual(shown, [], 'nothing flashes up before it');
    if (state === 'running') { state = 'done'; await wait(1100); } // (its status reads end)
  }
  const { els } = await openLab(server);
  await until('the chart', () => !hidden(els.grid));

  // ----- an empty size box: what it means, also in the boxes of the seats -----
  const grey = () => [els.opens.placeholder, els.mult.placeholder];
  const seat = size => els.mult.closest('.pfl-grid2').parentElement.querySelectorAll('td input').find(i => i.dataset.size === size).placeholder;
  const set = (el, value, how = 'input') => { if (typeof value === 'boolean') el.checked = value; else el.value = value; el.fire(how); };
  const later4 = [...document.querySelectorAll('input')].find(i => /^4-bet and later multipliers; empty uses the 3-bet/.test(i.getAttribute('aria-label')));
  for (const box of [els.opens, els.mult, later4]) set(box, '');
  set(els.allin, false, 'change'); set(els.maxRaises, '4', 'change');
  assert.deepEqual([...grey(), seat('open'), seat('three'), seat('later')], ['no raise', 'no 3-bet', 'no raise', 'no 3-bet', 'no 4-bet']);
  set(els.allin, true, 'change');
  assert.deepEqual([...grey(), seat('open'), seat('three'), seat('later')], Array(5).fill('all-in'));
  // with one raise allowed nobody 3-bets, with two nobody 4-bets
  set(els.maxRaises, '2', 'change');
  assert.deepEqual([...grey(), seat('later')], ['all-in', 'all-in', 'no 4-bet']);
  set(els.maxRaises, '1', 'change');
  assert.deepEqual(grey(), ['all-in', 'no 3-bet']);
  set(els.opens, '2.5'); set(els.mult, '3');
  assert.deepEqual([seat('open'), seat('three'), seat('later')], ['2.5', '3', '3']);
}

// ----- Browse -----
assert.match(html, /id="browse-empty" class="[^"]*\bhidden\b/, 'it does not flash up either');
page();
const make = (over = {}) => Object.assign(Object.create(Browser.prototype), {
  els: { empty: document.getElementById('browse-empty'), matrix: { style: {} }, pot: { textContent: '' } }, view: null, loadingNode: false, waiting: false,
  path: [], line: [], live: {}, _refreshGen: 0, hideHandPop() {}, renderLocksBar() {}, fail() {},
}, over);
{
  const main = document.getElementById('view-browse');
  let nothing = false;
  const b = make({ nothingOpen: () => nothing });
  const says = () => { b.renderEmptyState(); assert.equal(main.classList.contains('no-solve'), !hidden(b.els.empty)); return !hidden(b.els.empty); };
  assert.equal(says(), false, 'the server holds a solve, or has not said');
  nothing = true;
  assert.equal(says(), true);
  assert.equal(b.waiting, true, 'the next solve that is there is read');
  b.loadingNode = true;
  assert.equal(says(), false, 'a decision is being read');
  Object.assign(b, { loadingNode: false, view: {} });
  assert.equal(says(), false, 'there is one on the screen');
  assert.match(words(b.els.empty), /^No solve open .* GO TO SETUP$/);
}
// nothing is open once the server said so, and not while a solve is on its way
{
  const nothing = new Function('state', `return (${app.match(/\n {2}nothingOpen: (.+),\n/)[1]})();`);
  const said = { status: { state: 'ready' }, built: false, building: false, loading: false };
  assert.equal(nothing(said), true);
  for (const over of [{ status: null }, { built: true }, { building: true }, { loading: true }]) assert.equal(nothing({ ...said, ...over }), false, JSON.stringify(over));
}
// opened before its solve was there, or before the page was told of it: read once, as soon as it is
{
  const at = app.indexOf('function showTab'), show = app.slice(at, app.indexOf('\n}\n', at) + 3), rule = app.match(/\n {2}(if \(browser\.waiting .+)\n\}/)[1];
  const did = [], state = { built: false, building: true, loading: false };
  const browser = { waiting: false, onScreen: () => tab === 'browse', refresh: () => { did.push('read'); browser.waiting = false; } };
  let tab = '';
  const world = {
    state, browser, tabs: [], markTab() {}, tabShown: false, TAB_STORE: '', sessionStorage: { setItem() {} }, STRIP_TABS: new Set(), $: () => ({ classList: { toggle() {} }, querySelector: () => null }),
    document: { querySelector: () => null, querySelectorAll: () => [] }, renderStrip() {}, myHands: { show() {} }, drawChart() {}, chartHistory: [], recheckFour() {},
  };
  const { showTab, told } = new Function('world', `with (world) { ${show} return { showTab, told: () => { ${rule} } }; }`)(world);
  const go = name => { tab = name; showTab(name); };
  told();
  assert.deepEqual(did, [], 'Browse is not open');
  go('browse');
  told();
  assert.deepEqual(did, [], 'the solve is not there');
  state.building = false;
  told();
  assert.deepEqual(did, [], 'nothing is open');
  Object.assign(state, { built: true, building: false });
  go('setup');
  told();
  assert.deepEqual(did, [], 'they left again');
  tab = 'browse';
  told(); told();
  assert.deepEqual(did, ['read']);
  go('browse');
  assert.deepEqual(did, ['read', 'read'], 'with a solve there it is read at once, as before');
}
// a decision that cannot be read: the page asks what the server holds, and does not try for ever
{
  let asked = 0, told = 0;
  const read = async why => {
    globalThis.fetch = async () => ({ ok: false, status: 400, text: async () => why });
    const b = make({ waiting: true, nothingOpen: () => false, recheck: () => asked++, fail: () => told++ });
    await b.refresh();
    return [asked, told, b.waiting, b.view, b.loadingNode];
  };
  assert.deepEqual(await read('out of memory'), [1, 1, false, null, false]);
  // GTOpen was restarted and holds nothing: the panel says it, and not an error as well
  const server = ['main', 'multiway_api', 'multiway4_api'].map(f => readFileSync(new URL(`../crates/server/src/${f}.rs`, import.meta.url), 'utf8')).join();
  for (const why of ['no spot built yet', 'no 3-way spot built yet', 'no four-player spot built yet']) {
    assert.ok(server.includes(`"${why}"`), 'what the server says');
    assert.equal((await read(why))[1], 1);
  }
}
// a tree nobody has solved
assert.deepEqual([{ state: 'ready', tree: {}, iteration: 0 }, { state: 'done', tree: {}, iteration: 0 }].map(neverSolved), [true, true], 'built, or a save of such a tree');
assert.deepEqual([null, { state: 'ready', iteration: 0 }, { state: 'running', tree: {}, iteration: 0 }, { state: 'stopped', tree: {}, iteration: 3 }].map(neverSolved), Array(4).fill(false));

console.log('first look: ok');
process.exit(0);
