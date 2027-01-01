// Another solver's tree opened in SETUP: the window and the notes (web/js/tree_import.js), the range box, and what is left of
// the spot before (applySpotToSetup of web/js/app.js). Reading a tree is tools/test_tree_text.mjs.
// node tools/test_tree_import.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, wait, words } from './mini_dom.mjs';
import { ApiError, isMultiway } from '../web/js/api.js';
import { cleanPositions } from '../web/js/positions.js';
import { allinThresholdPercent } from '../web/js/threshold.js';
import { createPostflopIcm } from '../web/js/postflop_icm.js';
import { createPostflopSideGame } from '../web/js/postflop_side_game.js';
import { HANDS_OFF } from '../web/js/live_solve.js';
import { isTreeText } from '../web/js/tree_text.js';
import { treeImport } from '../web/js/tree_import.js';

El.prototype.showModal = function () { this.setAttribute('open', ''); };
El.prototype.close = function () { this.removeAttribute('open'); };
Object.defineProperty(El.prototype, 'open', { get() { return this.hasAttribute('open'); } });

const TREE = `#Range0#AA,KK:0.5
#Range1#QQ,JJ
#Board#Qs Jh 2h 5c
#Pot#40
#EffectiveStacks#230
#AllinThreshold#100
#AddAllinOnlyIfLessThanThisTimesThePot#300
#Rake.Fraction#0.05
#Rake.Cap#3
#TurnConfig.BetSize#50
#TurnConfig.AddAllin#True
#RiverConfigIP.RaiseSize#60`;
const LEFT_OUT = `${TREE}\n#RiverConfig.BetSize#75,20c\n#CapEnabled#True`;
const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');
/** The code of app.js from `a` to the first `b` behind `past`. */
const part = (a, b = '\n}\n', past = a) => { const at = app.indexOf(a), end = app.indexOf(b, app.indexOf(past, at)) + b.length; assert.ok(at > 0 && end > at, a); return app.slice(at, end); };

/** SETUP with the parts a spot fills in, run by the code of app.js, and a server that knows a few hands. */
function setup(lab = []) {
  const boxes = new Map(), $ = id => { if (!boxes.has(id)) boxes.set(id, Object.assign(new El('input'), { id })); return boxes.get(id); };
  $('preset-select').tag = 'select';
  const money = new El('div'), sizes = new El('div'), said = [], asked = [];
  sizes.id = 'sizes-body';
  for (const [who, kind] of [['oop', 'bet'], ['oop', 'raise'], ['oop', 'donk'], ['ip', 'bet'], ['ip', 'raise']]) {
    for (const street of [0, 1, 2]) sizes.insertAdjacentHTML('beforeend', `<input data-who="${who}" data-kind="${kind}" data-street="${street}" value="99">`);
  }
  document.body.replaceChildren(money, sizes);
  const field = new El('div');
  money.append(field);
  field.innerHTML = '<label><input id="cfg-rake"></label><label><input id="cfg-rakecap"></label>';
  for (const el of field.querySelectorAll('input')) boxes.set(el.id, el);
  const postflopIcm = createPostflopIcm(field, {});
  const page = {
    $, api: {}, toast: t => said.push(t), treeImport, isTreeText, isMultiway, cleanPositions, allinThresholdPercent, document, boardCards: text => text.match(/../g) || [],
    state: { board: ['Ks', '7h', '2d'] }, rangesReady: Promise.resolve(), ranges: ['99', '88'], down: false, drawn: 0,
    postflopIcm, postflopSide: createPostflopSideGame(field, { names: () => ['OOP', 'IP'], payouts: () => postflopIcm.on }),
    editor: { applyText: async () => { page.typed = $('range-text').value; } }, pflSpots: () => lab, reportError: e => { throw e; },
    putRanges: async (first, texts, how) => { page.ranges = texts; page.how = how; }, setSetupPlayers: n => { page.players = n; },
    pointerDown: false, lastTouch: 0, HANDS_OFF,
    selectRangeTab() {}, refreshSession: () => { page.drawn++; }, renderBoardInput() {}, renderDeckPicker() {}, syncPositionNames() {},
  };
  page.api.parseRange = async text => {
    asked.push(text);
    if (page.down) throw new ApiError(0, 'server unreachable', '');
    if (/ZZ/.test(text)) throw new ApiError(400, 'invalid range token: "ZZ"', '');
    return { weights: [] };
  };
  new Function('page', `with (page) { ${part('function setPositionFields(')} ${part("$('range-apply-text').addEventListener(", '\n});\n', 'const treeWindow = treeImport({')}
    ${part('function refreshPresetDropdown() {', '\n});\n')} ${part('async function applySpotToSetup(')} ${part('function busyOnSetup() {')}
    Object.assign(page, { treeWindow, applySpotToSetup, busyOnSetup }); }`)(page);
  const dialog = document.body.querySelector('dialog');
  const click = name => dialog.querySelector(`[data-do="${name}"]`).click();
  return {
    page, $, said, asked, dialog, click, box: dialog.querySelector('textarea'), error: dialog.querySelector('#tree-error'), file: dialog.querySelector('input'),
    notes: $('panel-ranges').children[0], size: (who, kind, street) => sizes.querySelector(`[data-who="${who}"][data-kind="${kind}"][data-street="${street}"]`).value,
    paste: async text => { let kept = true; await $('range-text').fire('paste', { clipboardData: { getData: () => text }, preventDefault() { kept = false; } }); await wait(5); return kept; },
  };
}
const TOURNAMENT = { icm: { payouts: [50, 30], others: [20] }, positions: ['BB', 'BTN'], rake_pct: 0, rake_cap: 0 };

// ----- a tree pasted into the range box goes into SETUP; the payouts, the side game and the names of the spot before are gone -----
for (const before of [TOURNAMENT, { seven_deuce: { gain: 25, pay: 5 }, positions: ['SB', 'CO'] }, { side_gains: [[1, -1], [-1, 1]] }, { side_note: 'Solved without the prize.' }]) {
  const s = setup();
  await s.page.applySpotToSetup(before);
  assert.deepEqual([s.page.postflopIcm.on, Object.keys(s.page.postflopSide.request())[0]], [!!before.icm, Object.keys(before).find(k => k === 'seven_deuce' || k === 'side_gains')]);
  assert.equal(await s.paste(TREE), false, 'the text does not stay in the range box');
  assert.deepEqual([s.page.postflopIcm.on, s.page.postflopIcm.request(), s.page.postflopSide.request()], [false, undefined, {}]);
  assert.ok(document.body.querySelector('.postflop-side').hidden, 'nor a note on the side game');
  assert.deepEqual([s.$('cfg-pos-0').value, s.$('cfg-pos-1').value], ['', '']);
  assert.deepEqual(['cfg-pot', 'cfg-stack', 'cfg-rake', 'cfg-rakecap', 'cfg-allinthr'].map(id => s.$(id).value), ['40', '230', '5', '3', '100']);
  assert.ok(!s.$('cfg-rake').disabled && !s.$('cfg-addallin').checked);
  assert.deepEqual([s.page.state.board, s.page.players, s.page.ranges, s.page.how], [['Qs', 'Jh', '2h', '5c'], 2, ['AA,KK:0.5', 'QQ,JJ'], { saved: true, from: 'the tree you opened' }]);
  // no size of the spot before stays
  assert.deepEqual([s.size('oop', 'bet', 1), s.size('ip', 'raise', 2)], ['50 a300', '60']);
  assert.deepEqual([s.size('oop', 'bet', 0), s.size('oop', 'raise', 1), s.size('oop', 'donk', 2), s.size('ip', 'bet', 2)], ['', '', '', '']);
  assert.deepEqual([!!s.dialog.open, words(s.notes), s.notes.hidden], [false, 'From the tree you opened: Qs Jh 2h 5c · pot 40 · stack 230 · 5% rake', false]);
  assert.deepEqual(s.said, ['Tree opened: Qs Jh 2h 5c · pot 40 · stack 230 · 5% rake']);
}

// ----- a range is never taken for a tree, nor a tree for a range: pasted, and with "apply text" -----
{
  const s = setup();
  for (const text of ['AA,KK:0.5', '[50]QQ,JJ[/50]', '22+, A2s+\nKTo+', '']) assert.equal(await s.paste(text), true, `${text}: the box takes it`);
  s.$('range-text').value = '[50]QQ,JJ[/50]';
  await s.$('range-apply-text').click();
  assert.deepEqual([s.page.typed, s.page.players, s.said], ['[50]QQ,JJ[/50]', undefined, []]);
  s.$('range-text').value = TREE;
  await s.$('range-apply-text').click(); await wait(5);
  assert.deepEqual([s.page.typed, s.page.players, s.page.ranges], ['[50]QQ,JJ[/50]', 2, ['AA,KK:0.5', 'QQ,JJ']]);
}

// ----- the window: from the list, with or without spots of the Preflop Lab in it; what is not the same is listed -----
for (const lab of [[], [{ name: 'BB vs BTN' }]]) {
  const s = setup(lab), list = s.$('preset-select');
  assert.equal(list.children.length, 4);
  assert.deepEqual([list.children.at(-1).value, list.children.at(-1).textContent], ['tree', 'Tree from another solver…']);
  list.value = 'tree';
  await list.fire('change');
  assert.deepEqual([s.dialog.open, list.value, s.box.value, s.error.hidden], [true, '', '', true]);
  await s.click('open');
  assert.deepEqual([s.error.textContent, s.error.hidden, s.box.getAttribute('aria-invalid')], ['Paste a tree first.', false, 'true']);
  s.box.value = LEFT_OUT;
  await s.box.fire('input');
  assert.deepEqual([s.error.hidden, s.box.getAttribute('aria-invalid')], [true, 'false']);
  await s.click('open'); await wait(5);
  assert.equal(s.dialog.open, false);
  // one line, and what is not the same is in the tip of its link
  const link = s.notes.querySelector('button');
  assert.equal(link.textContent, '2 differences');
  assert.equal(link.dataset.tip, 'Not the same as in the solver it came from:\n\u2022 Sizes GTOpen does not have were left out: “20c” (river OOP bet).\n\u2022 The cap on raises is not carried over.');
  assert.ok(link.hasAttribute('data-tip-click'), 'a tap opens it too');
  assert.match(words(s.notes), /5% rake · 2 differences$/);
  assert.equal(s.notes.querySelector('.tree-missing'), null);
  assert.match(s.said[0], /5% rake$/);
  assert.ok(s.notes.classList.contains('only-2'), 'not beside the ranges of three players');
  // where no size is left the user has to type one: that stays in sight
  await s.page.treeWindow.take(LEFT_OUT.replace('75,20c', '20c'));
  assert.match(s.notes.querySelector('.tree-missing').textContent, /^No size is left for: river OOP bet\. Type one/);
  // a second tree has its own notes, and another spot has none
  await s.page.treeWindow.take(TREE);
  assert.deepEqual([s.notes.querySelector('button'), s.notes.querySelector('.tree-missing')], [null, null]);
  await s.page.applySpotToSetup({});
  assert.ok(s.notes.hidden);
}

// ----- a tree that cannot be opened changes nothing: the window says why and holds the text -----
{
  const s = setup();
  await s.page.applySpotToSetup(TOURNAMENT);
  const { drawn } = s.page;
  for (const [text, says, down] of [
    [TREE.replace('QQ,JJ', 'QQ,ZZ'), 'The range of the player in position could not be read: invalid range token: "ZZ"'],
    [TREE.replace('AA,KK:0.5', 'ZZ'), 'The range of the player out of position could not be read: invalid range token: "ZZ"'],
    [TREE, 'server unreachable', true],
    ['#Range0#AA', 'The tree has no pot (#Pot#).'],
  ]) {
    s.page.down = !!down;
    await s.paste(text);
    assert.deepEqual([s.dialog.open, s.box.value, s.error.textContent, s.error.hidden], [true, text, says, false]);
    assert.deepEqual([s.page.drawn, s.page.postflopIcm.on, s.$('cfg-pos-0').value, s.notes.hidden, s.said], [drawn, true, 'BB', true, []], 'SETUP is as it was');
    await s.click('cancel');
    assert.equal(s.dialog.open, false);
  }
  // the server is gone between the check and the filling: said in the window too
  s.page.down = false;
  s.page.putRanges = async () => { throw new ApiError(0, 'server unreachable', ''); };
  await s.paste(TREE);
  assert.deepEqual([s.dialog.open, s.error.textContent, s.said], [true, 'server unreachable', []]);
}

// ----- the .txt file it was saved in -----
{
  const s = setup(), pick = async file => { s.file.value = 'C:\\fakepath\\tree.txt'; s.file.files = [file]; await s.file.fire('change'); await wait(5); };
  s.page.treeWindow.show();
  await pick({ size: 9e7, text: () => assert.fail('not read') });
  assert.deepEqual([s.error.textContent, s.page.players], ['That file is too large to be a tree.', undefined]);
  await pick({ size: 9, text: async () => { throw new Error('the file is gone'); } });
  assert.deepEqual([s.error.textContent, s.dialog.open], ['That file could not be read.', true]);
  await pick({ size: 9, text: async () => 'AA,KK' });
  assert.match(s.error.textContent, /^This is not a tree GTOpen can read/);
  await pick({ size: 900, text: async () => TREE });
  assert.deepEqual([s.dialog.open, s.page.players, s.file.value], [false, 2, ''], 'and the same file can be picked again');
}

// ----- a solve is running: Browse does not open by itself while the window is open, also behind a list of files -----
{
  const s = setup();
  document.activeElement?.blur();
  assert.equal(s.page.busyOnSetup(), false);
  s.page.treeWindow.show();
  s.dialog.querySelector('[data-do="file"]').focus();
  assert.equal(s.page.busyOnSetup(), true);
  await s.click('cancel');
  document.activeElement?.blur();
  assert.equal(s.page.busyOnSetup(), false);
}

// ----- the ranges the page starts with are still on their way: they do not land on top of the tree's -----
{
  const s = setup();
  let ready;
  s.page.rangesReady = new Promise(done => { ready = done; });
  await s.paste(TREE);
  assert.equal(s.page.players, undefined);
  ready();
  await wait(5);
  assert.deepEqual([s.page.players, s.page.ranges], [2, ['AA,KK:0.5', 'QQ,JJ']]);
  // and when they never came, the tree opens all the same
  s.page.players = 3;
  s.page.rangesReady = Promise.reject(new Error('server unreachable'));
  s.page.rangesReady.catch(() => {});
  await s.paste(TREE);
  assert.deepEqual([s.page.players, s.dialog.open], [2, false]);
}

// every other way a spot gets into SETUP takes the notes away
for (const way of ['async function applyExportedSpot(', 'async function applyExportedThreeWay(', 'async function fillMultiwayForm(', 'async function applySpotToSetup(', 'async function applySpot(']) {
  assert.ok(part(way).includes('treeWindow.hideNotes();'), way);
}
assert.equal(app.split('postflopSide.set(').length, app.split('treeWindow.hideNotes();').length, 'a way was added without it');
console.log('tree import: ok');
