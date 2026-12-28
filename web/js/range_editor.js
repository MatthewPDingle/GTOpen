// 13x13 range editor with drag painting, weight brush, text sync and presets.

import { cellInfo, cellCombos, comboIndex, weightsToText } from './cards.js';
import { api } from './api.js';
import { paintCellText } from './cell_text.js';

// the editor's orange (the middle of the gradient in app.css), for the text colour
const FILL = { fillColor: '#ec8c29' };

export class RangeEditor {
  constructor(matrixEl, opts) {
    this.el = matrixEl;
    this.textEl = opts.textEl;
    this.countEl = opts.countEl;
    this.brushEl = opts.brushEl;
    this.brushValEl = opts.brushValEl;
    // one weights array of 1326 per range tab (two unless `slots` says more)
    this.ranges = Array.from({ length: opts.slots || 2 }, () => new Float32Array(1326));
    this.savedRanges = []; // per tab: the text a held or saved spot wrote its range in
    this.player = 0;
    this.painting = false;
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
      // toggle: if cell already at brush weight, erase; else paint
      const { i, j } = cell.dataset;
      const current = this.cellWeight(+i, +j);
      this.eraseMode = Math.abs(current - this.paintValue) < 1e-4;
      this.painting = true;
      this.paintCell(+i, +j);
    });
    const end = () => {
      if (this.painting) { this.painting = false; this.syncText(); }
    };
    this.el.addEventListener('mouseover', e => {
      if (!this.painting) return;
      // the button came up where this page does not hear it (over a menu)
      if (!(e.buttons & 1)) { end(); return; }
      const cell = e.target.closest('.cell');
      if (cell) this.paintCell(+cell.dataset.i, +cell.dataset.j);
    });
    window.addEventListener('mouseup', end);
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
  }

  updateCount() {
    let n = 0;
    for (const w of this.weights) n += w;
    this.countEl.textContent = `${n.toFixed(1)} combos`;
  }

  syncText() {
    this.textEl.value = weightsToText(Array.from(this.weights));
    this.errorEl.hidden = true;   // it was about the text before
  }

  setPlayer(p) {
    this.player = p;
    this.render();
    this.syncText();
  }

  async applyText({ saved = false } = {}) {
    // capture the target: switching the OOP/IP tab while the parse is in
    // flight must not land these weights on the newly selected player
    const player = this.player;
    try {
      const text = this.textEl.value;
      const res = await api.parseRange(text);
      this.ranges[player] = Float32Array.from(res.weights);
      if (saved) this.keepSavedText(player, text);
      this.errorEl.hidden = true;
      this.render();
    } catch (e) {
      this.errorEl.textContent = `range error: ${e.message}`;
      this.errorEl.hidden = false;
    }
  }

  /** `saved`: the text is that of a spot the server or a file holds. */
  setWeightsFromText(text, options) {
    this.textEl.value = text;
    return this.applyText(options);
  }

  keepSavedText(slot, text) {
    this.savedRanges[slot] = { text, weights: this.ranges[slot].slice() };
  }

  /** Set one tab's range from text without showing that tab (a parse
   *  failure rejects; empty text empties the range). */
  async setRangeText(slot, text, { saved = false } = {}) {
    if (!String(text || '').trim()) this.ranges[slot] = new Float32Array(1326);
    else this.ranges[slot] = Float32Array.from((await api.parseRange(text)).weights);
    if (saved) this.keepSavedText(slot, text);
    if (this.player === slot) { this.render(); this.syncText(); }
  }

  clear() {
    this.ranges[this.player].fill(0);
    this.render();
    this.syncText();
  }

  fillAll() {
    this.ranges[this.player].fill(1);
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
