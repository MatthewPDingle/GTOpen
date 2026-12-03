// Plain black or white text on the 13x13 hand grids.
//
// A cell's hand name and its number sit on whatever the cell is filled with:
// the action colours, the EV and EQ colour scales, the range orange, and the
// dark cell itself where the fill does not reach. Each piece of text is drawn
// in plain black or plain white, whichever is easier to read on what is behind
// it; there is no outline or shadow.
//
// One colour for the whole name (or number) whenever one colour reads well on
// everything behind it. Only when it cannot (the name half on a bright yellow
// bar and half on the dark cell) the letters change colour exactly where the
// background does, so every part of every letter stays readable.
//
// The pure part (colours, the choice) has no DOM and is tested by
// tools/test_cell_text.mjs. The DOM part reads what the grid code already
// wrote into a cell (`.bars`, `.fill` and their inline sizes and colours), so
// the four grids need no drawing code of their own for this: they call
// `paintGridText(grid)` after painting, or `paintCellText(cell)` for one cell.

export const WHITE = '#fff';
export const BLACK = '#000';

const BASE = [26, 26, 26];        // --bg2, a cell with nothing on it
const RARE_OPACITY = 0.42;        // .cell.rare in app.css
const FILL_OPACITY = 0.8;         // .cell .fill in app.css
/** A contrast this high reads well enough to keep one colour across two
 *  backgrounds (near the turn from white to black, on the oranges and golds
 *  of EV and EQ, both colours reach about 50 and neither much more); under
 *  it text counts as partly lost, and at LOW or under (white on yellow, black
 *  on the dark cell) as lost. */
const FULL = 45, LOW = 30;
/** One colour for a whole name or number when at least this much of every
 *  character reads, by area; under that the letters are split. */
const WHOLE = 0.85;

// ----------------------------- colours ---------------------------------

/** `#rgb`, `#rrggbb`, `rgb()`, `rgba()` or `hsl()` -> [r, g, b, a], or null. */
export function parseColor(s) {
  if (!s) return null;
  s = String(s).trim();
  let m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(s);
  if (m) {
    const h = m[1].length === 3 ? [...m[1]].map(c => c + c).join('') : m[1];
    return [0, 2, 4].map(k => parseInt(h.slice(k, k + 2), 16)).concat(1);
  }
  m = /^rgba?\(([^)]+)\)$/i.exec(s);
  if (m) {
    const p = m[1].split(/[\s,/]+/).filter(Boolean).map(parseFloat);
    if (p.length >= 3 && p.every(Number.isFinite)) return [p[0], p[1], p[2], p[3] ?? 1];
    return null;
  }
  m = /^hsla?\(([^)]+)\)$/i.exec(s);
  if (m) {
    const p = m[1].split(/[\s,/]+/).filter(Boolean).map(parseFloat);
    if (p.length < 3 || !p.every(Number.isFinite)) return null;
    const h = ((p[0] % 360) + 360) % 360, sat = p[1] / 100, l = p[2] / 100;
    const c = (1 - Math.abs(2 * l - 1)) * sat, x = c * (1 - Math.abs((h / 60) % 2 - 1)), k = l - c / 2;
    const [r, g, b] = h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x]
      : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x];
    return [(r + k) * 255, (g + k) * 255, (b + k) * 255, p[3] ?? 1];
  }
  return null;
}

/** `rgb` at `alpha` laid over `under`. */
export function over(rgb, alpha, under = BASE) {
  return [0, 1, 2].map(k => rgb[k] * alpha + under[k] * (1 - alpha));
}

// How readable text of one colour is on a background, as the eye sees it: the
// contrast measure of the WCAG 3 draft (APCA). The older WCAG 2 ratio rates
// black on a mid green or red far above white, which is not how it looks.
function lum([r, g, b]) {
  const y = 0.2126729 * (r / 255) ** 2.4 + 0.7151522 * (g / 255) ** 2.4 + 0.072175 * (b / 255) ** 2.4;
  return y > 0.022 ? y : y + (0.022 - y) ** 1.414;
}
const Y_WHITE = lum([255, 255, 255]), Y_BLACK = lum([0, 0, 0]);

/** Contrast of white (`white` true) or black text on `rgb`, 0 to about 106. */
export function contrast(white, rgb) {
  const bg = lum(rgb), txt = white ? Y_WHITE : Y_BLACK;
  if (Math.abs(bg - txt) < 0.0005) return 0;
  const c = bg > txt ? (bg ** 0.56 - txt ** 0.57) * 1.14 : (txt ** 0.62 - bg ** 0.65) * 1.14;
  return c < 0.1 ? 0 : (c - 0.027) * 100;
}

/** Black or white, whichever reads better on this colour (a CSS colour or
 *  [r, g, b]); white when the colour cannot be read. */
export function textOn(color) {
  const rgb = typeof color === 'string' ? parseColor(color) : color;
  if (!rgb) return WHITE;
  return contrast(false, rgb) > contrast(true, rgb) ? BLACK : WHITE;
}

// ------------------------------ the choice ------------------------------

const NX = 3, NY = 8;   // sample points per character
const reads = c => Math.max(0, Math.min(1, (c - LOW) / (FULL - LOW)));

/**
 * The colour for one piece of text.
 * `regions`: what is painted in the cell, later ones on top, each
 * `{ x0, x1, y0, y1, rgb }` in fractions of the cell (y from the top).
 * `box`: where the text's ink is, the same way; `chars`: how many characters
 * it holds, side by side. `base`: the bare cell.
 * Returns `{ color }` for one colour, or `{ split: [...] }`: the regions
 * behind the text, each with the `color` its part of the letters takes
 * (the rest of the letters, over the bare cell, takes `rest`).
 */
export function pickText(regions, box, chars = 1, base = BASE) {
  const near = regions.filter(r => r.x1 > box.x0 && r.x0 < box.x1 && r.y1 > box.y0 && r.y0 < box.y1);
  if (!near.length) return { color: textOn(base) };
  // How much of each character reads in white and in black: every bit of its
  // area counts in full at a contrast of FULL, not at all at LOW, in part
  // between. A colour is judged by the character it serves worst, so that no
  // single letter or digit is lost.
  const n = Math.max(1, chars), cw = (box.x1 - box.x0) / n;
  const seen = new Set();
  let white = 1, black = 1, whiteRaw = 0, blackRaw = 0;
  for (let c = 0; c < n; c++) {
    let w = 0, k = 0;
    for (let a = 0; a < NX; a++) {
      const x = box.x0 + (c + (a + 0.5) / NX) * cw;
      for (let b = 0; b < NY; b++) {
        const y = box.y0 + (b + 0.5) / NY * (box.y1 - box.y0);
        let rgb = base;
        for (let i = near.length - 1; i >= 0; i--) {
          const r = near[i];
          if (x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1) { rgb = r.rgb; break; }
        }
        seen.add(rgb);
        const cW = contrast(true, rgb), cK = contrast(false, rgb);
        w += reads(cW); k += reads(cK);
        whiteRaw += cW; blackRaw += cK;
      }
    }
    white = Math.min(white, w / (NX * NY));
    black = Math.min(black, k / (NX * NY));
  }
  // one thing behind all of it: the better of the two, however good
  if (seen.size === 1) return { color: blackRaw > whiteRaw ? BLACK : WHITE };
  if (Math.max(white, black) >= WHOLE) {
    return { color: black > white || (black === white && blackRaw > whiteRaw) ? BLACK : WHITE };
  }
  return {
    rest: textOn(base),
    split: near.map(r => ({ x0: r.x0, x1: r.x1, y0: r.y0, y1: r.y1, color: textOn(r.rgb) })),
  };
}

/** The CSS background that colours split text: one flat layer per region,
 *  the last region on top, over the colour for the bare cell. The text
 *  element covers the whole cell, so the fractions are the cell's own. */
export function splitBackground({ split, rest }) {
  const clamp = v => Math.max(0, Math.min(1, v));
  const img = [], size = [], pos = [];
  for (let k = split.length - 1; k >= 0; k--) {
    const r = split[k];
    const x0 = clamp(r.x0), x1 = clamp(r.x1), y0 = clamp(r.y0), y1 = clamp(r.y1);
    const w = x1 - x0, h = y1 - y0;
    if (w <= 0 || h <= 0) continue;
    img.push(`linear-gradient(${r.color},${r.color})`);
    size.push(`${(w * 100).toFixed(3)}% ${(h * 100).toFixed(3)}%`);
    // a background position in percent places that point of the image on
    // that point of the box: x0 = p * (1 - w)
    const p = (o, s) => (s >= 1 ? 0 : o / (1 - s) * 100).toFixed(3);
    pos.push(`${p(x0, w)}% ${p(y0, h)}%`);
  }
  img.push(`linear-gradient(${rest},${rest})`);
  size.push('100% 100%');
  pos.push('0 0');
  return { image: img.join(','), size: size.join(','), position: pos.join(',') };
}

// --------------------------- reading a cell -----------------------------

const frac = s => (s && String(s).trim().endsWith('%') ? parseFloat(s) / 100 : null);

/**
 * What the grid code painted into a cell, from the inline styles it wrote:
 * `.bars` (a row of columns, each full height or with its own height, a
 * column maybe stacked from the top) and `.fill` (one block from the bottom).
 * `fillColor`: the `.fill` colour where the style sheet gives it.
 */
export function cellRegions(cell, { fillColor = '#2fc26e', base = BASE } = {}) {
  const out = [];
  const rare = cell.classList.contains('rare');
  const paint = (x0, x1, y0, y1, color, opacity) => {
    const c = parseColor(color);
    if (!c || x1 - x0 <= 0 || y1 - y0 <= 0) return;
    const a = c[3] * opacity;
    if (a > 0.01) out.push({ x0, x1, y0, y1, rgb: over(c, a, base) });
  };
  const opacityOf = (el, dflt) => {
    if (rare) return RARE_OPACITY;
    const o = parseFloat(el.style.opacity);
    return Number.isFinite(o) ? o : dflt;
  };
  for (const el of cell.children) {
    if (el.classList.contains('bars')) {
      const op = opacityOf(el, 1);
      const H = frac(el.style.height) ?? 1;
      if (op <= 0 || H <= 0) continue;
      let x = 0;
      for (const col of el.children) {
        const w = frac(col.style.width) ?? 0;
        const h = H * (frac(col.style.height) ?? 1);
        const top = 1 - h;
        if (col.children.length) {
          let y = top;
          for (const seg of col.children) {
            const sh = h * (frac(seg.style.height) ?? 0);
            paint(x, x + w, y, y + sh, seg.style.backgroundColor, op);
            y += sh;
          }
        } else {
          paint(x, x + w, top, 1, col.style.backgroundColor, op);
        }
        x += w;
      }
    } else if (el.classList.contains('fill')) {
      const h = frac(el.style.height) ?? 0;
      const op = opacityOf(el, FILL_OPACITY);
      if (h > 0 && op > 0) paint(0, 1, 1 - h, 1, el.style.backgroundColor || fillColor, op);
    }
  }
  return out;
}

/** Where the ink of the name and of the number is, in fractions of a cell
 *  `cell` pixels wide. `m` from `metrics()`; `n` characters. */
export function tagBox(m, n, cell) {
  const w = n * m.adv;
  const x0 = m.centre ? (cell - w) / 2 : m.padL;
  const base = m.centre ? (cell - (m.fAsc + m.fDesc)) / 2 + m.fAsc : m.padT + m.fAsc;
  return { x0: x0 / cell, x1: (x0 + w) / cell, y0: (base - m.inkAsc) / cell, y1: (base + m.inkDesc) / cell };
}
export function subBox(m, n, cell) {
  const w = n * m.adv;
  // bottom right, or bottom left where the style sheet starts it there (a
  // word under the bar it names, in Browse's WHY view)
  const x1 = m.left ? m.padL + w : cell - m.padR, base = cell - m.padB - m.fDesc;
  return { x0: (x1 - w) / cell, x1: x1 / cell, y0: (base - m.inkAsc) / cell, y1: (base + m.inkDesc) / cell };
}

// ------------------------------- the DOM --------------------------------

const grids = new WeakMap();   // grid element -> { cell, tag, sub, opts }
const watched = new Set();     // grids to repaint when the fonts arrive

let canvas = null;
function metrics(el, probe) {
  const cs = getComputedStyle(el);
  const fs = parseFloat(cs.fontSize) || 12;
  let adv = fs * 0.6, inkAsc = fs * 0.72, inkDesc = 0, fAsc = fs * 1.0, fDesc = fs * 0.28;
  try {
    canvas ||= document.createElement('canvas').getContext('2d');
    canvas.font = `${cs.fontWeight} ${fs}px ${cs.fontFamily}`;
    const t = canvas.measureText(probe);
    adv = t.width / probe.length;
    inkAsc = t.actualBoundingBoxAscent;
    inkDesc = t.actualBoundingBoxDescent;
    if (t.fontBoundingBoxAscent) { fAsc = t.fontBoundingBoxAscent; fDesc = t.fontBoundingBoxDescent; }
  } catch { /* the estimates above */ }
  return {
    adv: adv + (parseFloat(cs.letterSpacing) || 0), inkAsc, inkDesc, fAsc, fDesc,
    padL: parseFloat(cs.paddingLeft) || 0, padT: parseFloat(cs.paddingTop) || 0,
    padR: parseFloat(cs.paddingRight) || 0, padB: parseFloat(cs.paddingBottom) || 0,
    centre: cs.display === 'flex' && cs.alignItems === 'center',
    left: cs.display === 'flex' && cs.justifyContent === 'flex-start',
  };
}

function gridState(grid, opts) {
  let st = grids.get(grid);
  if (!st) {
    st = { cell: 0, tag: null, sub: null, opts: opts || {} };
    grids.set(grid, st);
    watched.add(grid);
    // the cells grow and shrink with the window: where the text sits on a
    // cell changes with it. (Also runs when a hidden grid is first shown.)
    if (typeof ResizeObserver !== 'undefined') {
      new ResizeObserver(() => {
        const w = grid.firstElementChild?.offsetWidth || 0;
        if (Math.abs(w - st.cell) < 0.5) return;
        st.cell = w;
        st.tag = st.sub = null;
        if (w) paintGridText(grid);
      }).observe(grid);
    }
  } else if (opts) {
    st.opts = opts;
  }
  if (!st.cell) st.cell = grid.firstElementChild?.offsetWidth || 0;
  if (st.cell && !st.tag) {
    const first = grid.firstElementChild;
    const tag = first?.querySelector('.tag'), sub = first?.querySelector('.sub');
    // the height of the letters a name is made of, and of the digits
    st.tag = tag ? metrics(tag, 'AKJT98s') : null;
    st.sub = sub ? metrics(sub, '0123456789') : null;
  }
  return st;
}

function apply(el, pick) {
  if (!pick || pick.color) {
    el.classList.remove('split');
    el.style.color = pick ? pick.color : '';
    el.style.backgroundImage = el.style.backgroundSize = el.style.backgroundPosition = '';
    return;
  }
  const bg = splitBackground(pick);
  el.classList.add('split');
  el.style.color = '';
  el.style.backgroundImage = bg.image;
  el.style.backgroundSize = bg.size;
  el.style.backgroundPosition = bg.position;
}

function paintCell(cell, st) {
  const tag = cell.querySelector('.tag'), sub = cell.querySelector('.sub');
  // a hand outside the range keeps the style sheet's grey name; a grid that
  // is not on screen yet is painted when it shows
  if (cell.classList.contains('empty') || !st.cell || !st.tag) {
    if (tag) apply(tag, null);
    if (sub) apply(sub, null);
    return;
  }
  const regions = cellRegions(cell, st.opts);
  if (tag) {
    const n = tag.textContent.length;
    apply(tag, pickText(regions, tagBox(st.tag, n, st.cell), n));
  }
  if (sub) {
    const n = sub.textContent.length;
    apply(sub, n && st.sub ? pickText(regions, subBox(st.sub, n, st.cell), n) : null);
  }
}

/** Colour the name and the number of every cell of a grid from what is now
 *  painted in it. Call after painting the grid. */
export function paintGridText(grid, opts) {
  if (!grid) return;
  const st = gridState(grid, opts);
  for (const cell of grid.children) paintCell(cell, st);
}

/** Measure a grid's text again at its next paint: call when a class on the
 *  grid changes where its text sits or how big it is. */
export function remeasureGridText(grid) {
  const st = grids.get(grid);
  if (st) st.tag = st.sub = null;
}

/** The same for one cell (a grid that repaints hand by hand). */
export function paintCellText(cell, opts) {
  const grid = cell?.parentElement;
  if (grid) paintCell(cell, gridState(grid, opts));
}

// The web font has other letter sizes than the stand-in drawn before it
// loads, and a weight loads only when it is first used: measure again and
// repaint each time fonts have arrived.
if (typeof document !== 'undefined' && document.fonts?.addEventListener) {
  document.fonts.addEventListener('loadingdone', () => {
    for (const grid of watched) {
      const st = grids.get(grid);
      if (!st || !grid.isConnected) continue;
      st.tag = st.sub = null;
      paintGridText(grid);
    }
  });
}
