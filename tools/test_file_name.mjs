// Windows and macOS keep two names that differ only in upper and lower case as one file: the page asks before SAVE
// replaces such a solve, Preflop Lab game or report, and gives a session of My Hands a number.
// node tools/test_file_name.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait } from './mini_dom.mjs';
import { writtenOver } from '../web/js/file_name.js';
import { act, newDraft, play } from '../web/js/live_hand.js';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
El.prototype.insertAdjacentElement = function (where, e) { if (where === 'beforebegin') this.before(e); else this.after(e); return e; };
const app = web('js/app.js');

// ----- which names are one file (seen on a Mac's disk) -----
const there = ['btn vs bb', 'ΠΟΤ ΟΔΟΣ', '가나다', 'Ångström'];
for (const [name, file] of [['btn vs bb', 0], ['BTN vs BB', 0], ['ποτ οδοσ', 1], ['ποτ οδος', 1], ['가나다'.normalize('NFD'), 2],
  ['ÅNGSTRÖM'.normalize('NFD'), 3], ['btn vs bb 2'], ['라마바']]) assert.equal(writtenOver(there, name), there[file], name);

const asked = [], sent = [];
let yes = false;
globalThis.confirm = text => { asked.push(text); return yes; };
globalThis.prompt = () => 'BTN vs BB';
/** What was asked, and what was sent, since the last look. */
const since = () => [asked.splice(0), sent.splice(0)];
const QUESTION = '"btn vs bb" already exists — overwrite it?';

// ----- solves: two- and three-player saves are kept apart -----
{
  const at = app.indexOf('const sanitizeSaveName'), end = app.indexOf('\n}\n', app.indexOf('async function saveSolve(', at)) + 3;
  assert.ok(at > 0 && end > at);
  let players = 2, name = 'BTN vs BB';
  const page = {
    $: () => ({ value: name }), savedSolves: [{ name: 'btn vs bb', players: 2 }, { name: 'three', players: 3 }], spotPlayers: () => players, writtenOver, state: {},
    api: { save: async n => sent.push(n) }, clearError() {}, toast() {}, refreshSaves() {}, reportError: e => { throw e; },
  };
  const saveSolve = new Function('page', `with (page) { ${app.slice(at, end)} return saveSolve; }`)(page);
  await saveSolve();
  assert.deepEqual(since(), [[QUESTION], []]);
  yes = true;
  await saveSolve();
  assert.deepEqual(since(), [[QUESTION], ['BTN vs BB']]);
  yes = false;
  players = 3;
  await saveSolve();
  assert.deepEqual(since(), [[], ['BTN vs BB']]);
  name = 'THREE';
  await saveSolve();
  assert.deepEqual(since(), [['"three" already exists — overwrite it?'], []]);
}

// ----- the other pages, against a small server made up here -----
const sessions = new Map(), stamp = { session_id: 'game', revision: 3, locks_moved: false };
const config = { positions: ['SB', 'BB'], posts: [0.5, 1], stack: 25, open_raises: [2.5], raise_mults: [3], max_raises: 2, limp: false, add_allin: false, realization: 'balanced' };
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0], said = opt.body ? JSON.parse(opt.body) : {};
  if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
  if (path === '/api/preflop/session') return reply(200, { config, seats: [{}, {}], state: 'done', iteration: 70, hero: null, locks: [], lock_state: stamp });
  if (path === '/api/preflop/status') return reply(200, { ...stamp, state: 'done', iteration: 70, published_iteration: 70, hero: null });
  if (path === '/api/preflop/saves') return reply(200, ['btn vs bb']);
  if (/preflop\/(archetypes|profiles|scenarios)$/.test(path)) return reply(200, []);
  if (path === '/api/reports') return reply(200, [{ name: 'btn vs bb', created: 1, complete: true, lines: true, n_flops: 1 }]);
  if (path === '/api/reports/status') return reply(200, { running: false, name: '', queue: [] });
  if (path === '/api/hands') return reply(200, { card: true, sessions: [...sessions].map(([name, doc]) => ({ name, summary: doc.summary })) });
  if (path === '/api/hands/get') return reply(200, { doc: sessions.get(said.name), results: {}, notes: {} });
  if (path === '/api/hands/save') { sessions.set(said.name, said.doc); return reply(200, { ok: true }); }
  if (/^\/api\/(preflop\/save|reports\/queue)$/.test(path)) { sent.push(said.name); return reply(200, { iteration: 70 }); }
  return reply(404, { error: 'none' });
};
// the same boxes as app.js gives them
const boxes = init => {
  const from = app.indexOf(`${init}({`);
  return Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
};
{
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  const els = boxes('initPreflopLab');
  initPreflopLab({ els, onExport() {}, onExport3() {}, toast() {}, gotoSetup() {} });
  await until('the game', () => els.buildInfo.textContent === 'session resumed');
  await els.saveGame.click();
  assert.deepEqual(since(), [[QUESTION], []]);
  yes = true;
  await els.saveGame.click();
  assert.deepEqual(since(), [[QUESTION], ['BTN vs BB']]);
  yes = false;
}
{
  const { initReports } = await import('../web/js/reports.js');
  const els = boxes('initReports');
  const spot = { board: '7h2c2d', starting_pot: 10, effective_stack: 95, range_oop: 'AA', range_ip: 'KK', oop: [], ip: [], positions: ['BB', 'BTN'] };
  initReports({ els, toast() {}, onError: e => { throw e; }, currentSpot: () => ({ ...spot }), villains: () => null, openInBrowse() {}, openLine() {} });
  await until('the library', () => /btn vs bb/.test(els.library.textContent));
  els.name.value = 'BTN vs BB';
  await els.run.click();
  assert.deepEqual(since(), [[QUESTION], []]);
  yes = true;
  await els.run.click();
  assert.deepEqual(since(), [[QUESTION], ['BTN vs BB']]);
}
{
  // a typed hand, in a new session with a title of the user's
  const { initMyHands } = await import('../web/js/my_hands.js');
  const els = Object.fromEntries(['main', 'sessions', 'drop', 'file', 'liveOpen', 'live', 'addNote', 'count'].map(k => [k, new El('div')]));
  document.body.append(...Object.values(els));
  const page = initMyHands({ els, toast: text => assert.fail(text), openHand() {} });
  await page.show();
  const type = async title => {
    await els.live.querySelector('[data-l="close"]')?.click();
    let d = { ...newDraft({ seats: 6, sb: 1, bb: 2, stack: 200 }, 3), cards: ['Ah', 'Kh'] };
    for (let i = 0; i < 12 && play(d).turn >= 0; i++) d = act(d, play(d).turn === 3 ? 'raise' : 'fold', 6);
    localStorage.setItem('gtopen-live-hand', JSON.stringify({ d, unit: '$', session: null, title, at: Date.now() }));
    await els.liveOpen.click();
    await wait(20);
    const n = sessions.size;
    await els.live.querySelector('[data-l="save"]').click();
    await until('the hand is kept', () => sessions.size > n);
    await wait(20);
  };
  await type('friday');
  await type('Friday');
  assert.deepEqual([...sessions.keys()], ['friday', 'Friday 2']);
}

assert.deepEqual(lost, []);
console.log('file name: ok');
process.exit(0);
