// The mouse on Setup's range grid (web/js/range_editor.js): its main button paints, the one for the menu does not,
// and a stroke whose end went to a menu stops when the mouse comes back with no button down.
// node tools/test_range_editor.mjs
import assert from 'node:assert/strict';
import { El, reply } from './mini_dom.mjs';
import { RangeEditor } from '../web/js/range_editor.js';

let release;
globalThis.addEventListener = (_, listener) => { release = listener; };
const part = tag => new El(tag), grid = part('div'), brushEl = Object.assign(part('input'), { value: '100' });
const ed = new RangeEditor(grid, { textEl: part('textarea'), countEl: part('span'), brushEl, brushValEl: part('span') });
const mouse = (type, cell, buttons, button = 0) => grid.children[cell].fire(type, { button, buttons });
mouse('mousedown', 0, 2, 2);
mouse('mouseover', 1, 2);
assert.deepEqual([ed.weights.some(w => w > 0), ed.painting], [false, false], 'the right button paints nothing');
mouse('mousedown', 0, 1);
mouse('mouseover', 1, 1);
mouse('mouseover', 2, 0);
mouse('mouseover', 3, 1);
assert.deepEqual([ed.textEl.value, ed.painting], ['AA,AKs', false]);
mouse('mousedown', 2, 1);
release();
assert.deepEqual([ed.textEl.value, ed.painting], ['AA,AKs,AQs', false]);

// A saved spot can write the same range another way. Its own text goes back to the server for as long as the
// range is that one: written anew, SETUP would look edited and RE-SOLVE would throw the loaded solve away.
const original = 'AQs,AKs,AA', weights = Array.from(ed.weights);
globalThis.fetch = async () => reply(200, { weights });
await ed.setWeightsFromText(original, { saved: true });
ed.syncText();
assert.deepEqual([ed.textEl.value, ed.textFor(0)], ['AA,AKs,AQs', original]);
mouse('mousedown', 0, 1);
release();
assert.equal(ed.textFor(0), 'AKs,AQs', 'an edit shows');
mouse('mousedown', 0, 1);
release();
assert.equal(ed.textFor(0), original, 'and is gone when it is taken back');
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

// an error under the box is about the text it was found in, and goes with it
globalThis.fetch = async () => reply(400, 'no such hand');
await ed.setWeightsFromText('A?');
assert.equal(ed.errorEl.hidden, false);
ed.setPlayer(1);
assert.equal(ed.errorEl.hidden, true);

console.log('range editor ok');
