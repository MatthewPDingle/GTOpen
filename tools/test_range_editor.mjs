// Setup's range grid (web/js/range_editor.js): what the mouse paints, what undo takes back and what it says, and
// the text a range goes to the server with.
// node tools/test_range_editor.mjs
import assert from 'node:assert/strict';
import { El, reply } from './mini_dom.mjs';
import { cellInfo, cellCombos, comboIndex } from '../web/js/cards.js';
import { RangeEditor } from '../web/js/range_editor.js';

let release;
globalThis.addEventListener = (type, listener) => { if (type === 'mouseup') release = listener; };
const part = (tag, attrs = {}) => { const el = new El(tag); for (const k in attrs) el.setAttribute(k, attrs[k]); document.body.append(el); return el; };
const heard = [];
let grid;
/** A new editor on the page; the one before is out of sight. */
function make() {
  grid?.classList.add('hidden');
  grid = part('div');
  return new RangeEditor(grid, {
    textEl: part('textarea'), countEl: part('span'), brushEl: part('input', { type: 'range', value: '100' }), brushValEl: part('span'),
    undoEl: part('button'), redoEl: part('button'), noteEl: part('p'), onStep: (...x) => heard.push(x),
  });
}
let ed = make();
const mouse = (type, cell, buttons, button = 0) => ed.el.children[cell].fire(type, { button, buttons });
/** A stroke over the hands of these cells (0 is AA, 1 AKs, 2 AQs). */
const stroke = (...cells) => { mouse('mousedown', cells[0], 1); for (const c of cells.slice(1)) mouse('mouseover', c, 1); release(); };
const text = () => ed.textEl.value;
/** What the two buttons would do, as their tips say it; null for one that is off. */
const tips = () => [ed.undoEl, ed.redoEl].map(b => (b.disabled ? null : b.dataset.tip));
const undo = () => ed.undoEl.click(), redo = () => ed.redoEl.click();

// ----- the mouse: its main button paints, the one for the menu does not, and a stroke whose end went to a menu
// stops when the mouse comes back with no button down -----
mouse('mousedown', 0, 2, 2);
mouse('mouseover', 1, 2);
assert.deepEqual([ed.weights.some(w => w > 0), ed.stroke, tips()], [false, null, [null, null]], 'the right button paints nothing');
mouse('mousedown', 0, 1);
mouse('mouseover', 1, 1);
mouse('mouseover', 2, 0);
mouse('mouseover', 3, 1);
assert.deepEqual([text(), ed.stroke], ['AA,AKs', null]);
mouse('mousedown', 2, 1);
release();
assert.deepEqual([text(), ed.stroke], ['AA,AKs,AQs', null]);

// ----- a saved spot can write the same range another way. Its own text goes back to the server for as long as the
// range is that one: written anew, SETUP would look edited and RE-SOLVE would throw the loaded solve away -----
const original = 'AQs,AKs,AA', weights = Array.from(ed.weights);
globalThis.fetch = async () => reply(200, { weights });
await ed.setWeightsFromText(original, { saved: true });
ed.syncText();
assert.deepEqual([text(), ed.textFor(0)], ['AA,AKs,AQs', original]);
stroke(0);
assert.equal(ed.textFor(0), 'AKs,AQs', 'an edit shows');
stroke(0);
assert.equal(ed.textFor(0), original, 'and is gone when it is taken back');
stroke(0);
undo();
assert.equal(ed.textFor(0), original, 'with undo too');
// the same for a tab that is not on show (three players)
await ed.setRangeText(1, original, { saved: true });
assert.equal(ed.textFor(1), original);
await ed.setRangeText(1, 'AA,AKs,AQs');
assert.equal(ed.textFor(1), original, 'the same range');
// text that is no spot's (typed in, a Preflop Lab export) is still written the page's way
const other = Array.from(weights, w => w / 2);
globalThis.fetch = async () => reply(200, { weights: other });
await ed.setWeightsFromText('AQs:0.5,AKs:0.5,AA:0.5');
assert.equal(ed.textFor(0), 'AA:0.5,AKs:0.5,AQs:0.5');

// ----- an error under the box is about the text it was found in, and goes with it -----
globalThis.fetch = async () => reply(400, 'no such hand');
await ed.setWeightsFromText('A?');
assert.equal(ed.errorEl.hidden, false);
ed.setPlayer(1);
assert.equal(ed.errorEl.hidden, true);

// ----- undo and redo -----
// the server's reader, for the pairs the texts below name
const PAIRS = ['AA', 'KK', 'QQ'];
globalThis.fetch = async (_, { body }) => {
  const read = Array(1326).fill(0);
  for (const name of JSON.parse(body).text.split(',')) {
    const at = PAIRS.indexOf(name);
    if (at < 0) return reply(400, 'no such hand');
    for (const [a, b] of cellCombos(cellInfo(at, at))) read[comboIndex(a, b)] = 1;
  }
  return reply(200, { weights: read });
};

// a stroke is one step however many hands it goes over; clear, fill 100% and an applied text are one each
ed = make();
stroke(0, 1, 2);
stroke(1);                       // painted before: this takes AKs out again
assert.equal(text(), 'AA,AQs');
assert.deepEqual(tips(), ['Undo: painting (Ctrl/Cmd+Z). 1 more step after this.', null]);
ed.clear();
assert.deepEqual([text(), ed.countEl.textContent], ['', '0.0 combos \u00b7 0.0%']);
ed.fillAll();
assert.equal(ed.countEl.textContent, '1326.0 combos \u00b7 100.0%');
ed.textEl.value = 'KK';
await ed.applyText();
assert.deepEqual(tips(), ['Undo: apply text (Ctrl/Cmd+Z). 4 more steps after this.', null]);
undo();
assert.deepEqual([ed.countEl.textContent, tips()], ['1326.0 combos \u00b7 100.0%',
  ['Undo: fill 100% (Ctrl/Cmd+Z). 3 more steps after this.', 'Redo: apply text (Ctrl/Cmd+Shift+Z).']]);
undo();
assert.equal(text(), '');
undo();
assert.equal(text(), 'AA,AQs', 'clear is taken back');
undo();
assert.equal(text(), 'AA,AKs,AQs', 'the whole of the second stroke');
undo();
assert.deepEqual([text(), tips()], ['', [null, 'Redo: painting (Ctrl/Cmd+Shift+Z). 4 more steps after this.']], 'the drag over three hands was one step');
redo();
redo();
assert.equal(text(), 'AA,AQs');
stroke(14);
assert.deepEqual([text(), tips()[1]], ['AA,AQs,KK', null], 'a new change ends what could be made again');
// what changes nothing is no step
const before = tips();
ed.textEl.value = text();
ed.put(0, ed.weights.slice(), { what: 'apply text' });
mouse('mousedown', 0, 1);        // AA out ...
release();
undo();                          // ... and back
assert.deepEqual(tips()[0], before[0]);
// the oldest steps go when there are more than a hundred
for (let i = 0; i < 120; i++) stroke(5);
assert.match(tips()[0], / 99 more steps /);

// each player's range has steps of its own, and a text goes to the tab it was applied in
ed = make();
stroke(0);
ed.setPlayer(1);
assert.deepEqual([text(), tips()], ['', [null, null]]);
stroke(1);
ed.textEl.value = 'KK';
const late = ed.applyText();
ed.setPlayer(0);                 // before the server has answered
await late;
assert.deepEqual([text(), tips()[0]], ['AA', 'Undo: painting (Ctrl/Cmd+Z).']);
undo();
assert.equal(text(), '');
ed.setPlayer(1);
assert.deepEqual([text(), tips()[0]], ['KK', 'Undo: apply text (Ctrl/Cmd+Z). 1 more step after this.']);
undo();
assert.equal(text(), 'AKs', 'never the range of the other player');

// a stroke whose end this page did not hear is a step of its own when the next one starts
ed = make();
mouse('mousedown', 0, 1);
mouse('mousedown', 1, 1);
release();
assert.deepEqual([text(), tips()[0]], ['AA,AKs', 'Undo: painting (Ctrl/Cmd+Z). 1 more step after this.']);
undo();
assert.equal(text(), 'AA');

// a tab that opens while the button is down: the stroke ends there
ed = make();
mouse('mousedown', 0, 1);
ed.setPlayer(1);
mouse('mouseover', 1, 1);
release();
assert.deepEqual([text(), tips()], ['', [null, null]]);
ed.setPlayer(0);
assert.deepEqual([text(), tips()[0]], ['AA', 'Undo: painting (Ctrl/Cmd+Z).']);

// the ranges a page starts with are no step
ed = make();
await ed.setWeightsFromText('AA');
await ed.setRangeText(1, 'KK');
assert.deepEqual([tips(), ed.past[1].length], [[null, null], 0]);
await ed.setRangeText(0, 'KK');  // the spot the server holds, over them: undo must not lead back from it
assert.deepEqual(tips(), [null, null]);

// ----- a range that came with another spot can be had back, and the page says that it is an old one -----
const from = 'the loaded solve', OLD = 'This range is from before the loaded solve. Only this range went back, nothing else in Setup.';
const note = () => (ed.noteEl.hidden ? null : ed.noteEl.textContent);
stroke(0);
assert.equal(text(), 'AA,KK');
await ed.setRangeText(0, 'QQ', { saved: true, from });
await ed.setRangeText(1, 'AA', { saved: true, from });
assert.deepEqual([text(), note(), tips()[0]], ['QQ', null, 'Undo: the range of the loaded solve (Ctrl/Cmd+Z). 1 more step after this.']);
undo();
assert.deepEqual([text(), note(), tips()[1]], ['AA,KK', OLD, 'Redo: the range of the loaded solve (Ctrl/Cmd+Shift+Z).']);
undo();
assert.deepEqual([text(), note()], ['KK', OLD], 'and what is behind it is as old');
ed.setPlayer(1);
assert.deepEqual([text(), note()], ['AA', null], 'the other range did not go back');
ed.setPlayer(0);
assert.equal(note(), OLD);
redo();
assert.equal(note(), OLD);
redo();
assert.deepEqual([text(), note()], ['QQ', null]);
// painted on, it is the user's own; that taken back, it is the old one again
undo();
stroke(2);
assert.deepEqual([text(), note()], ['AA,AQs,KK', null]);
undo();
assert.deepEqual([text(), note()], ['AA,KK', OLD]);
// another spot arrives, with the very range that is there: it is that spot's now
await ed.setRangeText(0, 'AA,KK', { from: 'the Preflop Lab spot' });
assert.deepEqual([note(), tips()[1]], [null, null]);
// two spots after each other
await ed.setRangeText(0, 'KK', { from });
undo();
undo();
assert.equal(text(), 'KK');
redo();
assert.deepEqual([text(), note()], ['AA,KK', OLD]);
redo();
assert.equal(note(), null);
// a tree built with an old range makes it a range of this spot: nothing is older than the rest of Setup then
undo();
assert.deepEqual([text(), note()], ['AA,KK', OLD]);
ed.settle(1, 1);
assert.equal(note(), OLD, 'a tree of other tabs (three players, say) says nothing about this one');
ed.settle(0, 1);
assert.deepEqual([text(), note()], ['AA,KK', null]);
undo();
assert.equal(note(), null);
redo();
redo();
undo();
assert.deepEqual([text(), note()], ['AA,KK', OLD], 'back past the spot once more');
redo();
// a spot that arrives in the middle of a stroke: two steps, and the stroke's leads back to its own start
ed = make();
await ed.setWeightsFromText('AA');
mouse('mousedown', 1, 1);
await ed.setRangeText(0, 'QQ', { from });
mouse('mouseover', 2, 1);
release();
assert.deepEqual([text(), tips()[0]], ['QQ', 'Undo: the range of the loaded solve (Ctrl/Cmd+Z). 1 more step after this.']);
undo();
assert.deepEqual([text(), tips()[0]], ['AA,AKs', 'Undo: painting (Ctrl/Cmd+Z).']);
// a spot of four players in tabs nobody has used: the empty grid is nothing to go back to
await ed.setRangeText(1, 'QQ', { from });
ed.setPlayer(1);
assert.deepEqual([text(), tips()], ['QQ', [null, null]]);

// ----- the keys -----
ed = make();
heard.length = 0;
stroke(0);
stroke(1);
const press = (init, at = document.body) => {
  let used = false;
  at.fire('keydown', { key: 'z', code: 'KeyZ', ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, preventDefault() { used = true; }, ...init });
  return [text(), used];
};
assert.deepEqual(press({}), ['AA', true]);
assert.deepEqual(press({ key: 'Z', shiftKey: true }), ['AA,AKs', true]);
assert.deepEqual(press({ ctrlKey: false, metaKey: true }), ['AA', true], 'Cmd on a Mac');
assert.deepEqual(press({ key: 'y', code: 'KeyY' }), ['AA,AKs', true]);
assert.deepEqual(press({ key: '\u314b' }), ['AA', true], 'with Korean letters turned on');
assert.deepEqual(press({ key: '\u044f', shiftKey: true }), ['AA,AKs', true], 'and with Russian ones');
assert.deepEqual(press({ key: 'y', code: 'KeyZ' }), ['AA,AKs', false], 'a German keyboard has Y there: redo, and there is none');
assert.deepEqual(press({ ctrlKey: false }), ['AA,AKs', false]);
assert.deepEqual(press({ altKey: true }), ['AA,AKs', false], 'AltGr is Ctrl+Alt');
assert.deepEqual(heard.map(([dir, what, byKey]) => `${dir} ${what} ${byKey}`),
  ['undo', 'redo', 'undo', 'redo', 'undo', 'redo'].map(dir => `${dir} painting true`), 'the page hears of each');
// in a box one types in the keys are for its text, on the slider and a list they are for the grid
for (const box of [ed.textEl, part('input', { type: 'number' }), part('input')]) assert.deepEqual(press({}, box), ['AA,AKs', false]);
assert.deepEqual(press({}, ed.brushEl), ['AA', true]);
assert.deepEqual(press({ shiftKey: true }, part('select')), ['AA,AKs', true]);
// not in the middle of a stroke
mouse('mousedown', 2, 1);
assert.equal(press({})[1], false);
mouse('mouseover', 3, 1);
release();
assert.deepEqual([text(), ed.past[0].length], ['AA,AKs,AQs,AJs', 3]);
undo();
// painting takes the cursor out of the box it was in
ed.textEl.focus();
stroke(2);
assert.ok(document.activeElement === document.body);
undo();
assert.deepEqual(heard.at(-1), ['undo', 'painting', false], 'the button is no key');
// not from the panel for sharing solves
const panel = part('div', { role: 'dialog' }), inPanel = new El('button');
panel.append(inPanel);
assert.deepEqual(press({}, inPanel), ['AA,AKs', false]);
// not with a window over the page, and not while Browse or the Preflop Lab is on show: the keys are for locks there
const over = part('dialog', { open: '' });
assert.deepEqual(press({}), ['AA,AKs', false]);
over.removeAttribute('open');
const page = part('main', { class: 'hidden' });
page.append(ed.el);
assert.deepEqual(press({}), ['AA,AKs', false]);
page.classList.remove('hidden');
assert.deepEqual(press({}), ['AA', true]);
assert.deepEqual(press({}), ['', true]);
assert.deepEqual(press({}), ['', false], 'with nothing left the key is the browser\u2019s');

console.log('range editor ok');
