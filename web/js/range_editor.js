// 13x13 range editor with drag painting, weight brush, text sync, undo and presets.

import { cellInfo, cellCombos, comboIndex, weightsToText } from './cards.js';
import { api } from './api.js';
import { paintCellText } from './cell_text.js';

// the editor's orange (the middle of the gradient in app.css), for the text colour
const FILL = { fillColor: '#ec8c29' };
const COMBOS = 1326;
const STEPS = 100; // how many changes of a range can be taken back
// a box one types in: Ctrl+Z there is for its own text
const TEXT_BOX = 'textarea, input:not([type="range"]):not([type="checkbox"]):not([type="radio"])';

export class RangeEditor {
  constructor(matrixEl, opts) {
    this.el = matrixEl;
    this.textEl = opts.textEl;
    this.countEl = opts.countEl;
    this.brushEl = opts.brushEl;
    this.brushValEl = opts.brushValEl;
    this.undoEl = opts.undoEl;
    this.redoEl = opts.redoEl;
    this.noteEl = opts.noteEl;
    this.onStep = opts.onStep;
    // one weights array of 1326 per range tab (two unless `slots` says more)
    this.ranges = Array.from({ length: opts.slots || 2 }, () => new Float32Array(COMBOS));
    this.savedRanges = []; // per tab: the text a held or saved spot wrote its range in
    // per tab: the changes undo can take back and those it took back, each with
    // the range it leads to; and the spot that the range there now is older than
    this.past = this.ranges.map(() => []);
    this.future = this.ranges.map(() => []);
    this.olderThan = this.ranges.map(() => null);
    this.player = 0;
    this.stroke = null; // the one being painted: { slot, was }
    this.paintValue = 1.0;
    // parse failures stay under the box until the next edit
    this.errorEl = document.createElement('p');
    this.errorEl.className = 'bs-error';
    this.errorEl.setAttribute('role', 'alert');
    this.errorEl.hidden = true;
    this.textEl.after(this.errorEl);
    this.buildGrid();
    this.bind();
    this.render();
  }

  get weights() { return this.ranges[this.player]; }

  buildGrid() {
    this.el.innerHTML = '';
    this.cells = [];
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const info = cellInfo(i, j);
        const cell = document.createElement('div');
        cell.className = 'cell';
        cell.dataset.i = i;
        cell.dataset.j = j;
        cell.innerHTML = `<div class="fill"></div><div class="tag">${info.label}</div><div class="sub"></div>`;
        this.el.appendChild(cell);
        this.cells.push(cell);
      }
    }
  }

  bind() {
    const brush = () => {
      this.paintValue = parseInt(this.brushEl.value, 10) / 100;
      this.brushValEl.textContent = `${this.brushEl.value}%`;
    };
    this.brushEl.addEventListener('input', brush);
    brush();
    this.textEl.addEventListener('input', () => { this.errorEl.hidden = true; });

    this.el.addEventListener('mousedown', e => {
      const cell = e.target.closest('.cell');
      if (!cell || e.button !== 0) return;
      e.preventDefault();
      this.endStroke(); // one whose end this page did not hear
      // that leaves the cursor in the box typed in last, and Ctrl+Z is for the grid from here on
      if (document.activeElement?.closest?.(TEXT_BOX)) document.activeElement.blur();
      // toggle: if cell already at brush weight, erase; else paint
      const { i, j } = cell.dataset;
      const current = this.cellWeight(+i, +j);
      this.eraseMode = Math.abs(current - this.paintValue) < 1e-4;
      this.stroke = { slot: this.player, was: this.weights.slice() };
      this.paintCell(+i, +j);
    });
    this.el.addEventListener('mouseover', e => {
      if (!this.stroke) return;
      // the button came up where this page does not hear it (over a menu)
      if (!(e.buttons & 1)) { this.endStroke(); return; }
      const cell = e.target.closest('.cell');
      if (cell) this.paintCell(+cell.dataset.i, +cell.dataset.j);
    });
    window.addEventListener('mouseup', () => this.endStroke());

    this.undoEl?.addEventListener('click', () => this.step('undo'));
    this.redoEl?.addEventListener('click', () => this.step('redo'));
    // only while the grid is on the page: Browse and the Preflop Lab have these keys for their locks
    document.addEventListener('keydown', e => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.defaultPrevented || !this.el.offsetParent) return;
      // Korean or Russian letters turned on: the key itself says which one it is
      const key = /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : { KeyZ: 'z', KeyY: 'y' }[e.code];
      if (key !== 'z' && key !== 'y') return;
      if (e.target.closest?.(`${TEXT_BOX}, [role="dialog"]`) || document.querySelector('dialog[open]')) return;
      if (this.step(key === 'y' || e.shiftKey ? 'redo' : 'undo', true)) e.preventDefault();
    });
  }

  /** A stroke is one step, however many hands it went over. It also ends when
   *  something else changes the grid under it. */
  endStroke() {
    if (!this.stroke) return;
    const { slot, was } = this.stroke;
    this.stroke = null;
    this.changed(slot, was, { what: 'painting' });
    this.syncText();
  }

  /** Another range for a tab. `what` changed it, in words; `from` names the spot
   *  that brought it. Without `what` the tab starts with this range, and no
   *  step leads behind it. */
  put(slot, weights, { what, from } = {}) {
    if (this.stroke?.slot === slot) this.endStroke();
    const was = this.ranges[slot], past = this.past[slot];
    this.ranges[slot] = weights;
    // a spot in an empty tab nobody used leaves nothing to go back to either
    if (!what || (from && !past.length && was.every(w => !w))) this.past[slot] = [];
    else this.changed(slot, was, { what, from });
    if (!what || from) { this.future[slot] = []; this.olderThan[slot] = null; }
  }

  /** The range of a tab is no longer `was`: one step for undo. */
  changed(slot, was, step) {
    if (was.every((w, k) => w === this.ranges[slot][k])) return;
    this.past[slot].push({ ...step, range: was, olderThan: this.olderThan[slot] });
    if (this.past[slot].length > STEPS) this.past[slot].shift();
    this.future[slot] = [];
    this.olderThan[slot] = null;
    this.paintSteps();
  }

  /** Take the last change of the range on show back ('undo'), or make it again
   *  ('redo'). False when there is none. */
  step(dir, byKey = false) {
    const p = this.player, undo = dir === 'undo';
    const [steps, back] = undo ? [this.past[p], this.future[p]] : [this.future[p], this.past[p]];
    if (this.stroke || !steps.length) return false;
    const { range, olderThan, ...step } = steps.pop();
    back.push({ ...step, range: this.ranges[p], olderThan: this.olderThan[p] });
    this.ranges[p] = range;
    // back past the arrival of a spot, and from there on for every step behind it
    this.olderThan[p] = undo ? step.from || olderThan || this.olderThan[p] : olderThan;
    this.render();
    this.syncText();
    this.onStep?.(dir, step.what, byKey);
    return true;
  }

  /** The ranges on the page are a spot of their own from here on (its tree was
   *  built), so none of them is older than the rest of Setup any more. */
  settle() {
    this.olderThan.fill(null);
    for (const step of [...this.past, ...this.future].flat()) step.olderThan = null;
    this.paintSteps();
  }

  /** The two buttons, and the line that says when the range on show is one from
   *  before a spot was opened: the rest of the page is still that spot's. */
  paintSteps() {
    const p = this.player, spot = this.olderThan[p];
    for (const [el, word, steps, keys] of [[this.undoEl, 'Undo', this.past[p], 'Ctrl/Cmd+Z'], [this.redoEl, 'Redo', this.future[p], 'Ctrl/Cmd+Shift+Z']]) {
      if (!el) continue;
      const more = steps.length - 1;
      const says = steps.length ? `${word}: ${steps.at(-1).what}` : `Nothing to ${word.toLowerCase()}`;
      el.disabled = !steps.length;
      el.setAttribute('aria-label', says);
      el.dataset.tip = `${says} (${keys}).${more > 0 ? ` ${more} more step${more > 1 ? 's' : ''} after this.` : ''}`;
    }
    if (!this.noteEl) return;
    this.noteEl.textContent = spot ? `This range is from before ${spot}. Only this range went back, nothing else in Setup.` : '';
    this.noteEl.hidden = !spot;
  }

  cellWeight(i, j) {
    const combos = cellCombos(cellInfo(i, j));
    let max = 0;
    for (const [a, b] of combos) max = Math.max(max, this.weights[comboIndex(a, b)]);
    return max;
  }

  paintCell(i, j) {
    const combos = cellCombos(cellInfo(i, j));
    const w = this.eraseMode ? 0 : this.paintValue;
    for (const [a, b] of combos) this.weights[comboIndex(a, b)] = w;
    this.renderCell(i, j);
    this.updateCount();
  }

  renderCell(i, j) {
    const cell = this.cells[i * 13 + j];
    const combos = cellCombos(cellInfo(i, j));
    let sum = 0, max = 0;
    for (const [a, b] of combos) {
      const w = this.weights[comboIndex(a, b)];
      sum += w; max = Math.max(max, w);
    }
    const fill = cell.querySelector('.fill');
    const sub = cell.querySelector('.sub');
    fill.style.height = `${max * 100}%`;
    fill.style.opacity = max > 0 ? 0.35 + 0.5 * (sum / combos.length / Math.max(max, 1e-9)) : 0;
    sub.textContent = max > 0 && max < 0.9995 ? Math.round(max * 100) + '' : '';
    cell.classList.toggle('empty', max <= 0);
    paintCellText(cell, FILL);
  }

  render() {
    for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) this.renderCell(i, j);
    this.updateCount();
    this.paintSteps();
  }

  updateCount() {
    let n = 0;
    for (const w of this.weights) n += w;
    this.countEl.textContent = `${n.toFixed(1)} combos \u00b7 ${(100 * n / COMBOS).toFixed(1)}%`;
  }

  syncText() {
    this.textEl.value = weightsToText(Array.from(this.weights));
    this.errorEl.hidden = true;   // it was about the text before
  }

  setPlayer(p) {
    this.endStroke();
    this.player = p;
    this.render();
    this.syncText();
  }

  async applyText({ saved = false, what = 'apply text' } = {}) {
    // capture the target: switching the OOP/IP tab while the parse is in
    // flight must not land these weights on the newly selected player
    const player = this.player;
    try {
      const text = this.textEl.value;
      this.put(player, await this.weightsOf(text), { what });
      if (saved) this.keepSavedText(player, text);
      this.errorEl.hidden = true;
      this.render();
    } catch (e) {
      this.errorEl.textContent = `range error: ${e.message}`;
      this.errorEl.hidden = false;
    }
  }

  /** The range the tab on show starts with. `saved`: the text is that of a spot
   *  the server or a file holds. */
  setWeightsFromText(text, options) {
    this.textEl.value = text;
    return this.applyText({ ...options, what: null });
  }

  keepSavedText(slot, text) {
    this.savedRanges[slot] = { text, weights: this.ranges[slot].slice() };
  }

  /** What a text says, or an error; empty text is an empty range. */
  async weightsOf(text) {
    if (!String(text || '').trim()) return new Float32Array(COMBOS);
    return Float32Array.from((await api.parseRange(text)).weights);
  }

  /** Set one tab's range from text without showing that tab (a parse
   *  failure rejects; empty text empties the range). */
  async setRangeText(slot, text, options) {
    this.setRange(slot, await this.weightsOf(text), { ...options, text });
  }

  /** Set one tab's range without showing that tab. `from`: the spot it comes
   *  with, in words, when undo may take it back. */
  setRange(slot, weights, { saved = false, text, from } = {}) {
    this.put(slot, weights, from ? { what: `the range of ${from}`, from } : {});
    if (saved) this.keepSavedText(slot, text);
    if (this.player === slot) { this.render(); this.syncText(); }
  }

  clear() { this.setAll(0, 'clear'); }

  fillAll() { this.setAll(1, 'fill 100%'); }

  setAll(weight, what) {
    this.put(this.player, new Float32Array(COMBOS).fill(weight), { what });
    this.render();
    this.syncText();
  }

  // Range text for sending to the server.
  textFor(p) {
    // A held spot can write the same range another way (another order, "TT+",
    // a hand at 0.03% as ":0"). Rewritten, SETUP would look edited and
    // RE-SOLVE would build the spot anew, without its solution and its locks.
    const saved = this.savedRanges[p];
    if (saved && this.ranges[p].every((w, i) => w === saved.weights[i])) return saved.text;
    return weightsToText(Array.from(this.ranges[p]));
  }
}
