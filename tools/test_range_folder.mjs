// A folder of ranges, from file names and the range parser's
// replies to the Preflop Lab's own controls. node tools/test_range_folder.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { reply, until, words } from './mini_dom.mjs';
import { ApiError } from '../web/js/api.js';
import { cardFromString, comboIndex } from '../web/js/cards.js';
import { droppedRanges, folderLine, folderView, readRangeFolder } from '../web/js/range_folder.js';
import { initPreflopLab } from '../web/js/preflop_lab.js';

const file = (path, text) => ({ webkitRelativePath: path, name: path.split('/').at(-1), size: text.length, text: async () => text });
const combo = name => comboIndex(cardFromString(name), cardFromString(name.slice(2)));
const AA = 168, AKs = 167, AKo = 155;
const near = (n, want) => assert.ok(Math.abs(n - want) < 1e-6, `${n} vs ${want}`);
const share = (chart, action, hand) => chart.strategy[169 * chart.actions.findIndex(a => a.kind === action) + hand];

// Fixed replies from /api/range/parse. The syntax itself (including a
// later token replacing an earlier one) is tested in solver/src/range.rs.
const aces = ['AcAd', 'AcAh', 'AcAs', 'AdAh', 'AdAs', 'AhAs'];
const answers = {
  AA: aces, 'AA:0.5': aces.map(c => [c, .5]), 'AA:0.25': aces.map(c => [c, .25]),
  'AA:1,KK:0.5,AKs:0.75': [...aces, ...aces.map(c => [c.replaceAll('A', 'K'), .5]), ...[...'cdhs'].map(s => [`A${s}K${s}`, .75])],
  'AcAd,AhKh:0.5,AdKd,AcKh': ['AcAd', ['AhKh', .5], 'AdKd', 'AcKh'],
  'AhKh': ['AhKh'], 'AhKh:0.25': [['AhKh', .25]], 'AhKh:0.75': [['AhKh', .75]],
  'QQ:0': [], 'AA,AA:0.25': aces.map(c => [c, .25]),
  'AsKs:0.0000001': [['AsKs', 1e-7]], 'AhKh:0.7': [['AhKh', .7]], 'AhKh:0.3': [['AhKh', .3]],
  'AhKh:0.333333': [['AhKh', 0.333333]], 'AhKh:0.166667': [['AhKh', 0.166667]],
  'AhKh:0.333': [['AhKh', 0.333]], 'AhKh:0.167': [['AhKh', 0.167]],
  'AhKh:0.3334': [['AhKh', 0.3334]], 'AhKh:0.3333': [['AhKh', 0.3333]],
  'ALL:0.333333': Array.from({ length: 1326 }, (_, i) => [i, 0.333333]),
};
async function parse(text) {
  if (!Object.hasOwn(answers, text)) throw new ApiError(400, 'invalid range token', '/api/range/parse');
  const weights = Array(1326).fill(0);
  for (const item of answers[text]) {
    const [hand, w] = typeof item === 'string' ? [item, 1] : item;
    weights[typeof hand === 'number' ? hand : combo(hand)] = Math.fround(w);
  }
  return { weights };
}
const read = rows => readRangeFolder(rows.map(([path, text]) => file(path, text)), parse);

test('flat, nested and numbered names describe the same decision', () => {
  for (const path of ['UTG/RFI.txt', 'UTG_open.txt', '0_UTG/Raise.txt', 'Utg-Open.TXT']) {
    assert.equal(folderLine(path).key, folderLine('UTG/Raise.txt').key);
  }
  const line = folderLine('UTG_Raise/BTN_3bet.txt');
  assert.deepEqual([line.pos, line.action, line.label], ['BTN', '3-bet', 'UTG open · BTN']);
  for (const path of ['BTN_vs_UTG_3bet.txt', '0_UTG/Raise/1_BTN/Call.txt', 'BTN_vs_UTG_call.txt',
    'UTG/Open/BTN/3-bet.txt', 'BU vs UTG/3 bet.txt', 'UTG_OpEn\\BTN\\call.txt']) {
    assert.equal(folderLine(path).key, line.key, path);
  }
  assert.equal(folderLine('BB vs BTN/Call.txt').key, folderLine('BTN/Open/BB/Call.txt').key);
  assert.equal(folderLine('UTG+1/RFI.txt').pos, 'UTG1');
  assert.equal(folderLine('CO/Raise.txt').label, 'CO');
  assert.equal(folderLine('UTG vs BTN 3bet/Call.txt').key, folderLine('UTG_Raise/BTN_3bet/UTG_Call.txt').key);
  assert.equal(folderLine('BTN vs UTG 4bet/Call.txt').key, folderLine('UTG_Open/BTN_3bet/UTG_4bet/BTN_Call.txt').key);
  assert.equal(folderLine('SB_vs_BB_iso_call.txt').key, folderLine('SB_Limp/BB_Iso/SB_Call.txt').key);
  assert.equal(folderLine('BTN_vs_UTG_3b.txt').key, line.key);
  assert.equal(folderLine('UTG+2/RFI.txt').pos, 'MP');
  assert.equal(folderLine('UTG_Jam/BTN_Jam.txt').action, 'All-in');
  assert.equal(folderLine('5_BB/Call.txt'), null);
  assert.equal(folderLine('UTG/Open/5_BB/Call.txt').pos, 'BB');
  // Stack/size folders with space, underscore, or hyphen before bb must never become seat BB.
  for (const path of ['100 bb/UTG/Open.txt', '100_bb/UTG/Open.txt', '50-bb/UTG/Open.txt', '100 BB/UTG/Open.txt']) {
    const parsed = folderLine(path);
    assert.equal(parsed.pos, 'UTG', path);
    assert.equal(parsed.action, 'Open', path);
    assert.ok(parsed.label.includes('UTG'), path);
  }
  // Container folders starting with a seat token (e.g. CO_100bb, BB_defense) stay part of the group.
  assert.equal(folderLine('CO_100bb/UTG/Open.txt').label, 'CO_100bb · UTG');
  assert.equal(folderLine('BB_defense/BB_vs_BTN_call.txt').label, 'BB_defense · BTN open · BB');
  for (const path of ['notes.txt', 'Open.txt', 'BB/Open.txt', 'UTG/Check.txt', 'CO/3bet.txt',
    'BTN/Raise/UTG/Call.txt', 'UTG_Raise/BTN_4bet.txt', 'UTG_Jam/BTN_Raise.txt', 'SB_Jam/BB_Jam.txt',
    'UTG/Raise/draft.txt', 'UTG_Open/BTN_3bet/10 bb/Call.txt', 'UTG/Raise/3 bb/3bet.txt',
    'BTN/Open/3 bb/Call.txt', 'UTG/13_Bet.txt']) {
    assert.equal(folderLine(path), null, path);
  }
});

test('the names range libraries use: sizes, seat and action in one word, folders by seat', () => {
  const said = path => { const l = folderLine(path); return l && [...l.label.split(' · '), l.action].join(' · '); };
  for (const [path, want] of [
    ['LJ2bets/HJ_raise.txt', 'LJ open · HJ · 3-bet'],
    ['LJfolds/HJ2bets/COfolds/B3bets/SBfolds/BBfolds/HJ4bets/B_call(1).txt', 'HJ open · BTN 3-bet · HJ 4-bet · BTN · Call'],
    ['BTN/CO_2.5bb_BTN_8.5bb.txt', 'CO open 2.5 bb · BTN · 3-bet 8.5 bb'],
    ['BB/vs_3bet/BTN_2.5bb_SB_11.0bb_BB_AllIn.txt', 'BTN open 2.5 bb · SB 3-bet 11 bb · BB · All-in'],
    ['CO/vs_3bet/CO_2.5bb_BTN_8.5bb_CO_FOLD.txt', 'CO open 2.5 bb · BTN 3-bet 8.5 bb · CO · Fold'],
    ['UTG_2.5x/BTN_call.txt', 'UTG open 2.5x · BTN · Call'],
    ['UTG/2.5bb/BTN/Call/UTG_range.txt', 'UTG · Open 2.5 bb'],
    ['UTG/2.5bb/BTN/Call/BTN_range.txt', 'UTG open 2.5 bb · BTN · Call'],
    ['3bet/BB_vs_BTN_3bet.txt', 'BTN open · BB · 3-bet'],
    ['Cash/BB vs open/BTN_open_BB_call.txt', 'Cash · BTN open · BB · Call'],
    ['Bovada 100bb/UTG_open.txt', 'Bovada 100bb · UTG · Open'],
  ]) assert.equal(said(path), want, path);
  // A folder that is part of the play but cannot be read: no answer, never another action.
  for (const path of ['UTG_min/BTN_raise.txt', 'UTGmin/BTN_raise.txt', 'UTG/min/BTN/raise.txt', '4bet/BTN_raise.txt',
    'CO/BTN_raise.txt', 'vs UTG/BTN_call.txt', 'UTG/vs_3bet/UTG_call.txt', 'vs open/BTN_call.txt', '3bet pots/BTN_call.txt', 'BB_vs_BTN_2.5bb.txt', 'BTN_range.txt', '5.1.3.txt']) assert.equal(folderLine(path), null, path);
});

test('a folder picked from the middle of a line must agree with it, and says so', async () => {
  const pick = async path => {
    const { accepted: [row], midHand } = await read([[path, 'AA']]);
    return [row?.label ?? null, midHand];
  };
  for (const [path, label, midHand] of [
    ['vs_3bet/BTN_11bb.txt', null, true],
    ['vs_3bet/BTN_call.txt', null, true],
    ['vs BB/BTN_raise.txt', null, true],
    ['vs open/BTN_raise.txt', null, true],
    ['11.0bb/BTN/24.0bb.txt', null, true],
    ['Call/BB/Fold/BTN_range.txt', null, true],
    // the file has the whole line
    ['vs_3bet/BTN_2.5bb_BB_11bb_BTN_call.txt', 'BTN open 2.5 bb · BB 3-bet 11 bb · BTN call', true],
    ['vs BB/BTN_open_BB_3bet_BTN_call.txt', 'BTN open · BB 3-bet · BTN call', true],
    // looks the same at the top of a library and inside one
    ['BTN/raise.txt', 'BTN open', true],
    ['HJfolds/CO_raise.txt', 'CO open', true],
    ['3bet pots/BTN_raise.txt', 'BTN open', true],
    // names of a whole set
    ['BTN_open/BB_call.txt', 'BTN open · BB call', false],
    ['RFI and 3bet ranges/UTG_open.txt', 'UTG open', false],
    ['MyRanges_100bb_3x/UTG_open.txt', 'UTG open', false],
    ['100bb/UTG_open.txt', 'UTG open', false],
    ['6max_range/BTN_fold.txt', 'BTN fold', false],
  ]) assert.deepEqual(await pick(path), [label, midHand], path);
  // From the folder above, the same files get the same answer.
  assert.equal(folderLine('Ranges/vs_3bet/BTN_11bb.txt', true), null);
  assert.equal(folderLine('Ranges/vs open/BTN_raise.txt', true), null);
  assert.equal(folderLine('Ranges/vs BB/BTN_open_BB_3bet_BTN_call.txt', true).label, 'BTN open · BB 3-bet · BTN');
  assert.equal(folderLine('Ranges/RFI/SB_call.txt', true).action, 'Limp');
});

test('two sizes of one raise are two actions, and each leads to its own answer', async () => {
  const { charts } = await read([['BTN_2bb.txt', 'AhKh:0.25'], ['BTN_3bb.txt', 'AhKh:0.75'],
    ['BTN_3bb_BB_Call.txt', 'AA'], ['BTN_3bb_BB_9bb.txt', 'AhKh']]);
  assert.deepEqual(charts[0].actions.map(a => a.label), ['Fold', 'Open 2 bb', 'Open 3 bb']);
  assert.deepEqual(charts[0].actions.map(a => a.next), [undefined, undefined, 1]);
  assert.deepEqual(folderView(charts, 0, [2]).actions.map(a => a.label), ['Fold', 'Call', '3-bet 9 bb']);
});

test('suit weights use all 6, 4 or 12 combos in GTOpen order and survive in the range', async () => {
  const { charts: [chart], accepted } = await read([['CO/Raise.txt', '\uFEFFAcAd,AhKh:0.5,AdKd,AcKh\r\n']]);
  assert.equal(accepted[0].combos, 3.5);
  near(chart.actions[1].freq, 3.5 / 1326);
  near(share(chart, 'raise', AA), 1 / 6);
  near(share(chart, 'raise', AKs), 1.5 / 4);
  near(share(chart, 'raise', AKo), 1 / 12);
  near(share(chart, 'fold', AKs), 2.5 / 4);
  assert.equal(share(chart, 'fold', 0), 1);
  const end = folderView([chart], 0, [1]);
  assert.equal(end.kind, 'range');
  near(end.reach[AKs], .375);
  assert.equal(end.weights[combo('AhKh')], .5);
  assert.equal(end.weights[combo('AsKs')], 0);
});

test('the opener faces a 3-bet with just the hands it opened, even with intervening folds', async () => {
  const { charts } = await read([
    ['BTN_vs_UTG_call.txt', 'AhKh:0.25'], ['UTG/RFI.txt', 'AA:0.5'],
    ['UTG_Raise/BTN_3bet.txt', 'AhKh:0.75'], ['UTG/Raise/BTN/3bet/UTG/Call.txt', 'AA:0.25'],
  ]);
  const btn = folderView(charts, 0, [1]);
  assert.deepEqual(btn.actions.map(a => a.kind), ['fold', 'call', 'raise']);
  near(share(btn, 'call', AKs), .25 / 4);
  near(share(btn, 'raise', AKs), .75 / 4);
  const reply = folderView(charts, 0, [1, 2]);
  assert.deepEqual(reply.history.map(h => h.actor_pos), ['UTG', 'BTN', 'UTG']);
  assert.deepEqual(reply.path, [1, 2]);
  near(reply.reach[AA], .5);
  near(share(reply, 'call', AA), .5);
  near(reply.actions[1].freq, .5);
  near(folderView(charts, 0, [1, 2, 1]).reach[AA], .25);
});

test('a limp gives the big blind a free check and an isolated chart can be opened directly', async () => {
  const { charts } = await read([['SB_Limp.txt', 'AA'], ['SB_Limp/BB_Iso.txt', 'AA:0.25'],
    ['BB vs BTN/Call.txt', 'AA'], ['UTG_Open/BTN_3bet/UTG_Call.txt', 'AhKh']]);
  const sb = charts.find(c => c.actor_pos === 'SB');
  const bb = folderView(charts, sb.root, [1]);
  assert.deepEqual(bb.actions.map(a => a.kind), ['check', 'raise']);
  near(share(bb, 'check', AA), .75);
  const isolated = charts.find(c => c.label === 'BTN open · BB');
  assert.equal(folderView(charts, isolated.root, isolated.path).label, isolated.label);
  const partial = charts.find(c => c.actor_pos === 'UTG');
  assert.ok(partial.partial);
  near(partial.reach[AKs], .25);
});

test('identical files count once, different games stay apart', async () => {
  const { charts, accepted, repeats, skipped } = await read([['50bb/UTG/Open.txt', 'AA,AA:0.25'],
    ['50bb/UTG_RFI.txt', 'AA:0.25'], ['100bb/UTG_open.txt', 'AA:1,KK:0.5,AKs:0.75']]);
  assert.deepEqual([charts.length, accepted.length, repeats.length, skipped.length], [2, 2, 1, 0]);
  assert.match(repeats[0].reason, /Same range/);
  const full = charts.find(c => c.label.includes('100bb'));
  near(share(full, 'raise', AA), 1);
  near(share(full, 'raise', 154), .5);
  near(share(full, 'raise', AKs), .75);
});

test('an explicit but incomplete fold file limits the chart to the listed hands', async () => {
  const { charts: [chart], accepted } = await read([['BTN/Fold.txt', 'AA:0.25'], ['BTN/All-in.txt', 'AA:0.5']]);
  assert.ok(chart.partial && accepted.every(f => f.partial));
  near(chart.reach[AA], .75);
  near(share(chart, 'jam', AA), 2 / 3);
  near(share(chart, 'fold', AA), 1 / 3);
  near(share(chart, 'fold', AKs), 0);
  assert.equal(folderLine('BTN_Jam/BB_Call.txt').action, 'Call');
});

test('allow a rounded split, never put back a combo that the opener folded', async () => {
  const { charts, skipped } = await read([['UTG_open.txt', 'AA'], ['BTN_vs_UTG_call.txt', 'AhKh:0.3'],
    ['BTN_vs_UTG_3bet.txt', 'AhKh:0.7'], ['UTG_open/BTN_3bet/UTG_call.txt', 'AsKs:0.0000001']]);
  assert.equal(charts.length, 2);
  assert.equal(skipped.length, 1);
  assert.match(skipped[0].reason, /AsKs/);
  near(share(charts[1], 'call', AKs) + share(charts[1], 'raise', AKs), .25);

  // 6-decimal files and 3-decimal GTOpen copy-range rounded parent->child splits
  for (const [openW, childW] of [['AhKh:0.333333', 'AhKh:0.166667'], ['AhKh:0.333', 'AhKh:0.167']]) {
    const r = await read([
      ['100 bb/UTG/Open.txt', openW],
      ['100 bb/UTG/Open/BTN/3bet/UTG/Call.txt', childW],
      ['100 bb/UTG/Open/BTN/3bet/UTG/4bet.txt', childW],
    ]);
    assert.equal(r.skipped.length, 0, openW);
    const reply = r.charts.find(c => c.label.includes('BTN 3-bet'));
    assert.ok(reply && !reply.partial, openW);
    const totalShare = reply.actions.reduce((s, a) => s + share(reply, a.kind, AKs), 0);
    near(totalShare, 1);
    near(reply.actions.reduce((s, a) => s + a.freq, 0), 1);
  }

  // 4-decimal 3-way mix summing to 1.0001
  const mix3 = await read([
    ['BTN/Call.txt', 'AhKh:0.3334'], ['BTN/Raise.txt', 'AhKh:0.3334'], ['BTN/All-in.txt', 'AhKh:0.3333'],
  ]);
  assert.equal(mix3.skipped.length, 0);
  near(mix3.charts[0].actions.reduce((s, a) => s + share(mix3.charts[0], a.kind, AKs), 0), 1);

  // Complete 6-decimal explicit fold file must not be downgraded to partial
  const fullExplicit = await read([
    ['BTN/Fold.txt', 'ALL:0.333333'], ['BTN/Call.txt', 'ALL:0.333333'], ['BTN/Raise.txt', 'ALL:0.333333'],
  ]);
  assert.equal(fullExplicit.skipped.length, 0);
  assert.equal(fullExplicit.charts[0].partial, false);
  near(fullExplicit.charts[0].actions.reduce((s, a) => s + share(fullExplicit.charts[0], a.kind, AKs), 0), 1);
});

test('skip a conflicting decision as a whole, never pick a winner by file order', async () => {
  const rows = [['UTG/Open.txt', 'AA'], ['UTG_RFI.txt', 'AA:0.5'], ['BB vs BTN/Call.txt', 'AhKh'],
    ['BB vs BTN/3bet.txt', 'AhKh'], ['CO/Open.txt', 'AA:0.25'], ['CO_Open/BTN_3bet/CO_Call.txt', 'AA:0.5']];
  for (const list of [rows, [...rows].reverse()]) {
    const { charts, skipped } = await read(list);
    assert.deepEqual(charts.map(c => c.actor_pos), ['CO']);
    assert.equal(skipped.filter(s => /Two different/.test(s.reason)).length, 2);
    assert.equal(skipped.filter(s => /AhKh/.test(s.reason)).length, 2);
    assert.equal(skipped.filter(s => /than CO has/.test(s.reason)).length, 1);
  }
});

test('skip junk before reading it and distinguish a bad range from a lost server', async () => {
  const never = () => assert.fail('should not read this file');
  const junk = ['.DS_Store', 'desktop.ini', 'UTG/open.csv', '.bad/UTG_open.txt', 'readme.txt']
    .map(path => ({ ...file(path, 'x'), text: never }));
  const ok = file('CO_raise.tXt', 'AA');
  const { accepted, skipped } = await readRangeFolder([...junk, ok, { ...ok, size: 0, text: never },
    { ...ok, size: 200000, text: never }, { ...ok, text: async () => { throw Error('gone'); } },
    ...['   ', 'QQ:0', 'invalid', '#Range0#AA'].map(s => file('UTG_open.txt', s))], parse);
  assert.deepEqual(accepted.map(f => f.path), ['CO_raise.tXt']);
  assert.equal(skipped.length, 12);
  assert.ok(skipped.some(f => f.reason.includes('Setup')));
  assert.deepEqual((await readRangeFolder([], parse)).charts, []);
  await assert.rejects(readRangeFolder([ok], async () => { throw new ApiError(0, 'offline'); }), /offline/);
  await assert.rejects(readRangeFolder([ok], async () => ({ weights: [1] })), /full range/);
  const big = { ...ok, size: 128 * 1024, text: never };
  await assert.rejects(readRangeFolder(Array(65).fill(big), parse), /8 MB/);
  await assert.rejects(readRangeFolder(Array(5001).fill(big), parse), /5,000/);
});

test('a dropped directory is read past the first batch, with the full relative names', async () => {
  const entry = fullPath => ({ isFile: true, fullPath, file: ok => ok(file('Call.txt', 'AA')) });
  const dir = (fullPath, ...batches) => ({ fullPath, isDirectory: true, createReader: () => ({ readEntries: ok => ok(batches.shift() || []) }) });
  const gone = { ...entry('/Ranges/CO_open.txt'), file: (_, fail) => fail(Error('moved')) };
  const folder = dir('/Ranges', [gone, entry('/Ranges/BTN_open.txt')], [dir('/Ranges/BB vs BTN', [entry('/Ranges/BB vs BTN/Call.txt')])]);
  const drop = { items: [{ kind: 'file', webkitGetAsEntry: () => folder }, { kind: 'string', webkitGetAsEntry: () => null }] };
  const files = await droppedRanges(drop);
  const { charts, skipped } = await readRangeFolder(files, parse);
  assert.equal(skipped.length, 1);
  assert.match(skipped[0].reason, /Could not read/);
  assert.equal(folderView(charts, 0, [1]).actor_pos, 'BB');
  const signal = new AbortController().signal;
  await assert.rejects(droppedRanges({ items: [drop.items[0], drop.items[0]] }, signal), /one folder/);
  await assert.rejects(droppedRanges({ items: Array(5001).fill(drop.items[0]) }, signal), /5,000/);
});

// The real markup and wiring, with a two-seat game already solved.
const $ = id => document.getElementById(id);
const hidden = el => el.classList.contains('hidden');
const change = (el, value) => { el.value = value; return el.fire('change'); };
async function lab(t) {
  const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
  document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
  const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from))
    .matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], $(m[2])]));
  const config = { positions: ['SB', 'BB'], posts: [.5, 1], stack: 25, open_raises: [2.5], raise_mults: [3],
    max_raises: 2, limp: false, add_allin: false, realization: 'raw' };
  const game = { state: 'done', iteration: 70, hero: null };
  const stamp = { session_id: 'g', revision: 3, lock_count: 0, locks_moved: false, published_iteration: 70 };
  const step = { kind: 'action', actor: 0, actor_pos: 'SB', pot: 1.5, actions: [{ kind: 'fold', label: 'Fold', freq: 1 }] };
  const blank = { call: Array(169).fill(0), raise: Array(169).fill(0), jam: Array(169).fill(0) };
  const requests = [], errors = [];
  const out = {};
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText(text) { out.copied = text; } } } });
  t.mock.method(globalThis, 'fetch', async (url, opt) => {
    const what = url.split('?')[0].replace('/api/preflop/', ''), data = opt.body && JSON.parse(opt.body);
    requests.push([what, data]);
    if (what === '/api/range/parse') {
      try { return reply(200, await parse(data.text)); } catch { return reply(400, { error: 'invalid range' }); }
    }
    if (what === 'spot') return new Promise(ok => { out.finishBuild = () => ok(reply(200, { nodes: 101, lock_state: stamp })); });
    if (what === 'profiles/save') { out.saved = data; return reply(200, { ok: true }); }
    const answer = {
      solve: { ok: true },
      '/api/version': { server_level: 80 }, status: { ...game, ...stamp }, session: { ...game, config, seats: [{}, {}], locks: [], lock_state: stamp },
      node: { ...step, history: [step], positions: config.positions, live: [true, true], invested: config.posts,
        publication: stamp, reach: Array(169).fill(1), strategy: Array(169).fill(1) },
      locks: { locks: [], lock_state: stamp }, capabilities: {}, estimate: { ok: true, nodes: 101, mem_bytes: 1e6 },
      saves: [], scenarios: [], archetypes: [], profiles: ['Player'], 'profiles/get': { name: 'Player', buckets: Array(5).fill(blank) },
      'model-evidence': { kind: 'saved_policy', label: 'Stored policy', summary: 'Stored probabilities.', details: [] },
    }[what];
    return answer ? reply(200, answer) : reply(404, {});
  });
  initPreflopLab({ els, toast(msg, bad) { if (bad) errors.push(msg); }, onExport() {}, onExport3() {}, gotoSetup() {} });
  for (const d of document.querySelectorAll('dialog')) Object.assign(d, {
    showModal() { this.open = true; this.setAttribute('open', ''); },
    close() { this.open = false; this.removeAttribute('open'); this.fire('close'); },
  });
  const dlg = document.querySelector('.range-folder'), input = dlg.querySelector('input');
  const pick = files => { input.files = files; return input.fire('change'); };
  const source = value => change(els.source, value);
  const open = dlg.querySelector('[data-do="open"]');
  const tip = h => els.grid.children[168 - h]?.dataset.tip;
  await until('the solved game', () => tip(AA)?.includes('100.0%'));
  requests.length = 0;
  return { els, dlg, input, pick, source, open, tip, requests, errors, blank, out };
}

async function pasteInto(bucket) {
  await document.querySelector('.pfl-model-manager-open').click();
  await document.querySelector('[data-edit-model="saved:Player"]').click();
  await until('the player editor', () => $('pfe-chart-paste'));
  await document.querySelector(`#pfe-buckets [data-b="${bucket}"]`).click();
  await $('pfe-chart-paste').click();
}

test('preview, cancel, walk, copy a range, then paste a chart and save the player in the Lab', async t => {
  const { els, dlg, input, pick, source, open, tip, requests, errors, blank, out } = await lab(t);
  const original = tip(AA);
  await source('folder');
  assert.ok(dlg.open && input.hasAttribute('webkitdirectory'));
  await pick([file('Ranges/UTG_open.txt', 'bad')]);
  assert.ok(open.disabled);
  assert.match(words(dlg), /No ranges to open/);
  assert.doesNotMatch(words(dlg), /part of a hand/);
  await pick([file('vs_3bet/BTN_call.txt', 'AA')]);
  assert.ok(open.disabled);
  assert.match(words(dlg), /“vs_3bet” looks like part of a hand\. If it sits inside a bigger folder, pick that one/);
  let finish;
  const pending = pick([{ ...file('Old/CO_open.txt', 'AA'), text: () => new Promise(ok => { finish = ok; }) }]);
  await dlg.querySelector('[data-do="cancel"]').click();
  assert.equal(els.source.value, 'solve');
  await source('folder');
  await pick([file('Ranges/UTG/RFI.txt', 'AA:0.5'), file('Ranges/BTN_vs_UTG_call.txt', 'AhKh:0.25'),
    file('Ranges/UTG_raise/BTN_3bet.txt', 'AhKh:0.75'), file('Ranges/<img>.txt', 'notes')]);
  finish('AA');
  await pending;
  assert.match(words(dlg), /3 ranges at 2 decisions · 1 skipped/);
  assert.equal(dlg.querySelector('img'), null);
  assert.equal(tip(AA), original);
  assert.equal(open.disabled, false);
  await open.click();
  assert.equal(els.source.value, 'folder');
  assert.match(tip(AA), /Open  50\.0%/);
  assert.ok([els.lockPanel, $('pfl-export-card'), els.exportState, $('pfl-valueseg')].every(hidden));
  await els.ribbon.querySelector('.current').querySelectorAll('.hist-chip')[1].click();
  assert.match(tip(AKs), /3-bet  18\.8%/);
  await els.copyRange.children[0].click();
  await els.copyRange.querySelectorAll('.vm-item')[2].click();
  assert.equal(out.copied, 'AhKh:0.25');
  await els.folderWalk.querySelector('button').click();
  await els.ribbon.querySelector('.current').querySelectorAll('.hist-chip')[1].click();
  assert.match(words(els.gridCap), /UTG open · BTN call/);
  assert.ok(hidden(els.folderWalk.querySelector('button')));
  await els.copyRange.children[0].click();
  assert.match(words(els.copyRange), /all of BTN's hands here/);
  await els.copyRange.querySelector('.vm-item').click();
  assert.equal(out.copied, 'AhKh:0.25');
  await els.ribbon.querySelectorAll('.hist-seg')[1].click();
  const parsed = requests.filter(([what]) => what === '/api/range/parse').map(([, body]) => body);
  assert.deepEqual(new Set(parsed), new Set(['bad', 'AhKh:0.25', 'AhKh:0.75', 'AA:0.5'].map(text => ({ text }))));
  assert.ok(!requests.some(([what]) => /spot|solve|locks|save|rangelab/.test(what)));
  await source('solve');
  await until('the original game', () => tip(AA) === original);
  await source('folder');
  assert.match(tip(AKs), /3-bet  18\.8%/);
  await els.folderBox.querySelector('button').click();
  await pick([file('New/CO_Open.txt', 'AA')]);
  await dlg.querySelector('[data-do="cancel"]').click();
  assert.match(tip(AKs), /3-bet  18\.8%/);
  await change(els.folderWalk.querySelector('select'), '0');
  assert.match(tip(AA), /Open  50\.0%/);
  await els.folderBox.querySelector('button').click();
  await dlg.fire('drop', { dataTransfer: { files: [file('New/UTG_open/BTN_3bet/UTG_Call.txt', 'AA:0.25')] } });
  assert.match(words(dlg), /part of the range/);
  await open.click();
  assert.match(words(els.gridCap), /Only some hands/);
  assert.equal(els.ribbon.querySelectorAll('.hist-seg').length, 1);
  assert.ok(hidden(els.folderWalk.querySelector('button')));
  await source('solve');
  await pasteInto(2);
  assert.ok(!hidden($('pfe-paint-undo')));
  await $('pfe-paint-undo').click();
  await $('pfe-chart-paste').click();
  assert.equal(out.saved, undefined);
  await $('pfe-save').click();
  const { saved } = out;
  assert.equal(saved.name, 'Player');
  near(saved.profile.buckets[2].raise[AKs], .75 / 4);
  near(saved.profile.buckets[2].call[AKs], .25 / 4);
  assert.deepEqual(saved.profile.buckets[0], blank);
  assert.deepEqual(errors, []);
});

test('a copied big blind check goes in the player model’s call share', async t => {
  const { els, source, pick, open, out } = await lab(t);
  await source('folder');
  await pick([file('SB_Limp/BB_Iso.txt', 'AA:0.25')]);
  await open.click();
  await els.folderWalk.querySelector('button').click();
  await source('solve');
  await pasteInto(1);
  await $('pfe-save').click();
  const vsLimps = out.saved.profile.buckets[1];
  near(vsLimps.raise[AA], .25);
  near(vsLimps.call[AA], .75);
  near(vsLimps.call[AKs], 1);
});

test('finishing a build and starting a solve leaves the folder on its own line', async t => {
  const { els, source, pick, open, tip, requests, out, errors } = await lab(t);
  els.stack.value = '30';
  await els.stack.fire('input');
  const solving = els.solve.click();
  await until('building the new game', () => out.finishBuild);
  await source('folder');
  await pick([file('BTN_open.txt', 'AA'), file('BB_vs_BTN_call.txt', 'AA:0.25')]);
  await open.click();
  await els.ribbon.querySelector('.current').querySelectorAll('.hist-chip')[1].click();
  assert.match(tip(AA), /Call  25\.0%/);
  out.finishBuild();
  await solving;
  const solve = requests.findIndex(([route]) => route === 'solve');
  assert.ok(solve >= 0);
  await until('the final status', () => requests.slice(solve + 1).some(([route]) => route === 'status'));
  assert.match(tip(AA), /Call  25\.0%/);
  await els.ribbon.querySelector('.hist-seg').click();
  assert.match(tip(AA), /Open  100\.0%/);
  assert.deepEqual(errors, []);
});
