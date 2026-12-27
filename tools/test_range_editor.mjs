// The mouse on Setup's range grid (web/js/range_editor.js): its main button paints, the one for the menu does not,
// and a stroke whose end went to a menu stops when the mouse comes back with no button down.
// node tools/test_range_editor.mjs
import assert from 'node:assert/strict';
import { El } from './mini_dom.mjs';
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

console.log('range editor ok');
