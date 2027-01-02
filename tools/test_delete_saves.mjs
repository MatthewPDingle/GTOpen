// The lists of saved solves (SETUP) and saved games (Preflop Lab) with size and day, and their DELETE: it asks first,
// what is open stays open, and an older server gets no such button (web/js/saves_list.js, app.js, preflop_lab.js).
// node tools/test_delete_saves.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { reply, until, wait, words } from './mini_dom.mjs';
import { DELETE_SAVES_LEVEL, deleteQuestion, deletedText, saveLine, savedDay, sizeText } from '../web/js/saves_list.js';
import { fileKey, writtenOver } from '../web/js/file_name.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const app = web('js/app.js');
const $ = id => document.getElementById(id);
const openPage = () => { document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, ''); };
const shown = el => !el.classList.contains('hidden');
const lines = select => select.options.map(o => o.textContent).slice(1);
const pick = async (select, value) => { select.value = value; await select.fire('change'); };
assert.ok(NEEDS_SERVER_LEVEL >= DELETE_SAVES_LEVEL);

// ----- what a line says -----
const sizes = [[0, '0 kB'], [40, '1 kB'], [38_400, '39 kB'], [999_600, '1.0 MB'], [3_240_000, '3.2 MB'], [9_960_000, '10 MB'], [412_300_000, '412 MB'], [999_600_000, '1.0 GB'], [1_440_000_000, '1.4 GB'], [undefined, '']];
for (const [bytes, text] of sizes) assert.equal(sizeText(bytes), text);
// the day is that of the user's own clock
const at = (...when) => new Date(...when).getTime() / 1000, now = new Date(2026, 11, 28, 22);
assert.equal(savedDay(at(2026, 11, 28, 0, 1), now), '28 Dec');
assert.equal(savedDay(at(2026, 0, 3, 23, 59), now), '3 Jan');
assert.equal(savedDay(at(2025, 11, 31, 23, 59), now), '31 Dec 2025');
assert.equal(savedDay(0, now), '');
const flop = { name: 'K72 btn vs bb', players: 3, bytes: 412e6, saved: at(2026, 11, 28) };
assert.equal(saveLine(flop, now), 'K72 btn vs bb · 3 players · 412 MB · 28 Dec');
assert.equal(saveLine({ ...flop, players: 2 }, now), 'K72 btn vs bb · 412 MB · 28 Dec');
assert.equal(saveLine({ name: 'K72', players: 4 }), 'K72 · 4 players', 'an older server tells no size and no day');
assert.equal(saveLine({ name: 'K72' }), 'K72');
assert.match(deleteQuestion(flop, 'solve'), /^Delete “K72 btn vs bb”\?\n3 players · 412 MB · 28 Dec( \d+)?\n\nPermanently deletes the saved solve\.$/);
assert.match(deleteQuestion(flop, 'game', true), /saved game\. It is open now: it stays open, but is not saved any more\.$/);

let asked = [], yes = true;
globalThis.confirm = text => { asked.push(text); return yes; };
const told = [];
const toast = (text, bad) => told.push(bad ? `! ${text}` : text);

// ----- SETUP: the whole part of app.js that saves and loads -----
async function setup(level, disk) {
  openPage();
  // in a browser what is picked goes with its option
  Object.defineProperty($('load-select'), 'value', {
    get() { return this.options.find(o => o.selected)?.value ?? ''; },
    set(v) { for (const o of this.options) o.selected = o.value === v; },
  });
  const sent = [], state = {};
  const page = {
    $, document, confirm, toast, state, serverLevel: Promise.resolve(level), spotPlayers: () => 2, clearError() {}, reportError: e => toast(e.message, true),
    syncRunState() {}, syncSolveActions() {}, browser: { renderEmptyState() {} },
    fileKey, writtenOver, saveLine, deleteQuestion, deletedText, DELETE_SAVES_LEVEL,
    api: {
      saves: async () => [...disk.list], save: async () => {},
      deleteSave: async ({ name, players, rev }) => {
        sent.push([name, players]);
        if (disk.list.some(s => s.name === name && s.players === players && s.rev !== rev)) throw new Error('saved again');
        const i = disk.list.findIndex(s => s.name === name && s.players === players);
        if (i < 0) throw new Error(`"${name}" is not there any more`);
        return { ok: true, freed: disk.list.splice(i, 1)[0].bytes };
      },
    },
  };
  const from = app.indexOf('let savedSolves = '), to = app.indexOf('// ----', from);
  assert.ok(from > 0 && to > from);
  new Function('page', `with (page) { ${app.slice(from, to)} }`)(page);
  await wait(0);
  return { page, sent, state, list: $('load-select'), button: $('btn-delete') };
}
{
  const disk = { list: [{ ...flop, name: 'new' }, { ...flop, name: 'K72' }, { ...flop, name: 'K72', players: 2, bytes: 3.2e6 }] };
  const { page, sent, state, list, button } = await setup(DELETE_SAVES_LEVEL, disk);
  assert.match(lines(list).join('\n'), /^new · 3 players · 412 MB · 28 Dec( \d+)?\nK72 · 3 players · 412 MB · .*\nK72 · 3\.2 MB · 28 Dec( \d+)?$/);
  assert.ok(shown(button) && button.disabled, 'nothing is picked');
  await pick(list, '2');
  assert.ok(!button.disabled);
  yes = false;
  await button.click();
  assert.deepEqual([asked.splice(0).length, sent.length, list.value], [1, 0, '2'], 'a no leaves it there');
  yes = true;

  // the open solve is this very save: it stays open, but is not saved any more
  $('save-name').value = 'k/72';   // the server keeps it as "k72", which is one file with "K72"
  await $('btn-save').click();
  asked = [];
  told.length = 0;
  await pick(list, '1');
  await button.click();
  assert.deepEqual([sent.pop(), state.saved], [['K72', 3], true], 'that one was for three players');
  assert.doesNotMatch(asked.pop(), /It is open now/);
  assert.deepEqual([lines(list).length, list.value, button.disabled, told.pop()], [2, '', true, 'Deleted “K72” · 412 MB freed']);
  await pick(list, '1');
  await button.click();
  assert.deepEqual([sent.pop(), state.saved], [['K72', 2], false]);
  assert.match(asked.pop(), /It is open now/);
  assert.equal(told.pop(), 'Deleted “K72” · 3.2 MB freed');

  // another window wrote over it after the list was read: the question is about what is there now
  await pick(list, '0');
  disk.list = [{ ...disk.list[0], bytes: 77e6 }];
  asked = [];
  yes = false;
  await Promise.all([button.click(), button.disabled || button.click()]);
  yes = true;
  assert.equal(asked.length, 1, 'a double click asks once');
  assert.match(asked.pop(), /77 MB/);
  assert.ok(!button.disabled);

  // another window writes over it while the question is open
  disk.list = [{ ...disk.list[0], rev: 'a' }];
  const answer = globalThis.confirm;
  page.confirm = () => { disk.list = [{ ...disk.list[0], rev: 'b' }]; return true; };
  await button.click();
  page.confirm = answer;
  assert.deepEqual([sent.splice(0), told.pop(), lines(list).length, button.disabled], [[['new', 3]], '! saved again', 1, false]);

  // another window deleted the save of the solve that is open here: it is not saved any more, and not dropped unasked
  Object.assign(state, { solved: true, saved: true, savedAs: { name: 'gone', players: 3 } });
  yes = false;
  await $('btn-load').click();
  yes = true;
  assert.match(asked.pop(), /has not been saved/);
  assert.equal(state.saved, false);

  // another window was first
  await pick(list, '0');
  disk.list = [];
  asked = [];
  await button.click();
  assert.deepEqual([asked, sent], [[], []], 'nothing is there to ask about');
  assert.deepEqual([told.pop(), lines(list), list.value, button.disabled, button.textContent], ['! "new" is not there any more', [], '', true, 'delete']);
  assert.ok(!list.disabled);
}
{
  const { button, list } = await setup(DELETE_SAVES_LEVEL - 1, { list: [{ name: 'K72', players: 2 }, { name: 'K72', players: 4 }] });
  assert.ok(!shown(button), 'an older server cannot delete one');
  assert.deepEqual(lines(list), ['K72', 'K72 · 4 players']);
}

// ----- the Preflop Lab against a small server made up here -----
const SEATS = ['SB', 'BB'];
const config = { positions: SEATS, posts: [0.5, 1], stack: 10, open_raises: [], raise_mults: [], max_raises: 1 };
let level = DELETE_SAVES_LEVEL, games = [], sent = [];
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0], name = opt.body && JSON.parse(opt.body).name, there = games.some(g => (g.name ?? g) === name);
  const file = () => (there ? null : { ok: false, status: 400, text: async () => `"${name}" is not there any more` });
  if (path === '/api/version') return reply(200, { version: '1', server_level: level });
  if (path === '/api/preflop/status') return reply(200, { state: 'stopped', iteration: 50, published_iteration: 50 });
  if (path === '/api/preflop/session') return { ok: false, status: 400, text: async () => 'no preflop game built yet' };
  if (path === '/api/preflop/saves') return reply(200, games);
  if (path === '/api/preflop/load') { sent.push(['load', name]); return file() || reply(200, { config, seats: SEATS.map(() => ({ frozen: false, profile: null })), iteration: 50 }); }
  if (path === '/api/preflop/saves/delete') {
    sent.push(['delete', name]);
    assert.equal(JSON.parse(opt.body).rev, games.find(g => g.name === name)?.rev);
    const no = file(), gone = games.find(g => g.name === name);
    games = games.filter(g => g !== gone);
    return no || reply(200, { ok: true, freed: gone.bytes });
  }
  if (/preflop\/(archetypes|profiles|scenarios)$/.test(path)) return reply(200, []);
  return reply(404, { error: 'none' });
};
const { initPreflopLab } = await import('../web/js/preflop_lab.js');
async function lab() {
  openPage();
  // the same boxes as app.js gives it
  const from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], $(m[2])]));
  initPreflopLab({ els, onExport() {}, onExport3() {}, toast, gotoSetup() {} });
  await until('the saved games', () => lines(els.savedSel).length === games.length);
  await wait(20);
  return els;
}
{
  games = [{ name: 'a "new" one', bytes: 1.44e9, saved: at(2025, 4, 1) }, { name: 'old', bytes: 40, saved: at(2025, 3, 30), rev: '40-1' }];
  const { savedSel, loadGame, deleteGame } = await lab();
  assert.deepEqual(lines(savedSel), ['a "new" one · 1.4 GB · 1 May 2025', 'old · 1 kB · 30 Apr 2025']);
  assert.ok(shown(deleteGame) && deleteGame.disabled && loadGame.disabled, 'nothing is picked');
  await pick(savedSel, 'old');
  await wait(20);
  assert.deepEqual([sent, deleteGame.disabled, loadGame.disabled], [[], false, false], 'to pick one loads nothing yet');
  await loadGame.click();
  const chip = () => words($('pfl-save-state'));
  await until('it is open', () => /^old · iter 50 · saved/.test(chip()));
  assert.deepEqual([sent.splice(0), savedSel.value], [[['load', 'old']], 'old']);

  yes = false;
  await deleteGame.click();
  assert.match(asked.pop(), /^Delete “old”\?\n1 kB · 30 Apr 2025\n\nPermanently deletes the saved game\. It is open now/);
  assert.deepEqual(sent, []);
  yes = true;
  await deleteGame.click();
  assert.deepEqual([sent.splice(0), told.pop(), lines(savedSel).length, savedSel.value], [[['delete', 'old']], 'Deleted “old” · 1 kB freed', 1, '']);
  assert.ok(deleteGame.disabled && loadGame.disabled && deleteGame.textContent === 'DELETE');
  assert.match(chip(), /unsaved/);

  await pick(savedSel, 'a "new" one');
  games = [{ ...games[0], bytes: 77e6 }]; // written over in another window
  yes = false;
  await deleteGame.click();
  yes = true;
  assert.match(asked.pop(), /77 MB/);
  assert.ok(!deleteGame.disabled);
  games = [];
  asked = [];
  await deleteGame.click();
  assert.deepEqual([asked, sent, told.pop(), lines(savedSel)], [[], [], '! "a "new" one" is not there any more', []]);
}
{
  level = DELETE_SAVES_LEVEL - 1;
  games = ['one', 'two'];
  const { savedSel, loadGame, deleteGame } = await lab();
  assert.ok(!shown(deleteGame), 'an older server cannot delete one');
  assert.deepEqual(lines(savedSel), ['one', 'two']);
  sent = [];
  await pick(savedSel, 'two');
  await loadGame.click();
  assert.deepEqual(sent, [['load', 'two']]);
}

assert.deepEqual(lost, []);
console.log('delete saves: ok');
process.exit(0);
