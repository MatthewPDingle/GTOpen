// A solve, a Preflop Lab game or a report that is in the list but was deleted meanwhile: the page says so, and the
// list lets go of it.
// node tools/test_files_gone.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { saveLine } from '../web/js/saves_list.js';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
El.prototype.insertAdjacentElement = function (where, e) { if (where === 'beforebegin') this.before(e); else this.after(e); return e; };
const app = web('js/app.js');
const gone = name => `"${name}" is not there any more`;

// ----- solves: another reason leaves the pick, so that RETRY can use it -----
{
  const part = from => { const at = app.indexOf(from), end = app.indexOf('\n}\n', at) + 3; assert.ok(at > 0 && end > at, from); return app.slice(at, end); };
  const select = {
    options: [], set innerHTML(_) { this.options = [{ value: '', selected: false }]; }, appendChild(o) { this.options.push(o); },
    get value() { return this.options.find(o => o.selected)?.value ?? ''; }, set value(v) { for (const o of this.options) o.selected = o.value === v; },
  };
  let disk = [{ name: 'a', players: 2 }, { name: 'b', players: 2 }, { name: 'a', players: 3 }], fails = gone('a'), retry;
  const told = [], asked = [];
  const page = {
    $: () => select, document: { createElement: () => ({}) }, state: {}, syncRunState() {}, syncSolveActions() {}, browser: { renderEmptyState() {} }, confirm: () => true,
    api: { saves: async () => disk, load: async (name, players) => { asked.push([name, players]); throw new Error(fails); } },
    reportError: (e, again) => { told.push(e.message); retry = again; }, saveLine, syncDelete() {},
  };
  const { refreshSaves, loadSolve } = new Function('page', `with (page) { ${part('let savedSolves')} ${part('async function whileBusy')} ${part('async function loadSolve')} ${part('async function whileOpening')} ${part('async function loadPicked')} ${part('async function mayGo')} ${part('async function showOpened')} return { refreshSaves, loadSolve }; }`)(page);
  await refreshSaves();
  const list = () => select.options.map(o => o.textContent).slice(1);
  assert.deepEqual(list(), ['a', 'b', 'a · 3 players']);
  select.value = '2';
  disk = disk.slice(0, 2);
  await loadSolve();
  await wait(0);
  assert.deepEqual([told.splice(0), list(), select.value], [[gone('a')], ['a', 'b'], '']);

  select.value = '1';
  fails = 'too large';
  disk = [{ name: '0 new', players: 2 }, ...disk];
  await loadSolve();
  await wait(0);
  assert.deepEqual([told.splice(0), list(), select.value], [['too large'], ['0 new', 'a', 'b'], '2']);
  await retry();
  assert.deepEqual(asked, [['a', 3], ['b', 2], ['b', 2]]);
}

// ----- the Preflop Lab and the reports, against a small server made up here -----
let games = ['one', 'two'], reports = ['one', 'two'];
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0], name = opt.body && JSON.parse(opt.body).name;
  const file = list => (list.includes(name) ? reply(200, { name, created: 1, spot: {}, flops: [] }) : { ok: false, status: 400, text: async () => gone(name) });
  if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
  if (path === '/api/preflop/session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (path === '/api/preflop/status') return reply(200, { state: 'idle', iteration: 0 });
  if (path === '/api/preflop/saves') return reply(200, games);
  if (path === '/api/preflop/load') return file(games);
  if (/preflop\/(archetypes|profiles|scenarios)$/.test(path)) return reply(200, []);
  if (path === '/api/reports') return reply(200, reports.map(name => ({ name, created: 1, complete: true, lines: true, n_flops: 1 })));
  if (path === '/api/reports/get') return file(reports);
  if (path === '/api/reports/status') return reply(200, { running: false, name: '', queue: [] });
  return reply(404, { error: 'none' });
};
// the same boxes as app.js gives them
const boxes = init => {
  const from = app.indexOf(`${init}({`);
  return Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
};
const told = [];
{
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  const els = boxes('initPreflopLab');
  initPreflopLab({ els, onExport() {}, onExport3() {}, toast: (text, bad) => { if (bad) told.push(text); }, gotoSetup() {} });
  const list = () => els.savedSel.options.map(o => o.textContent).slice(1);
  await until('the saved games', () => list().length === 2);
  games = ['two'];
  els.savedSel.value = 'one';
  await els.savedSel.fire('change');
  await els.loadGame.click();
  await until('the list without it', () => list().length === 1);
  assert.deepEqual([told.splice(0), list()], [[`400 — ${gone('one')}`], ['two']]);
}
{
  const { initReports } = await import('../web/js/reports.js');
  const els = boxes('initReports');
  const { openReport } = initReports({ els, toast() {}, onError: e => { told.push(e.message || e); }, currentSpot: () => null, villains: () => null, openInBrowse() {}, openLine() {} });
  await until('the library', () => /one.*two/.test(words(els.library)));
  reports = ['two'];
  await openReport('one');
  await until('the library without it', () => !/one/.test(words(els.library)));
  assert.deepEqual(told.splice(0), [`400 — ${gone('one')}`]);
  assert.match(words(els.library), /two/);
}

assert.deepEqual(lost, []);
console.log('files gone: ok');
process.exit(0);
