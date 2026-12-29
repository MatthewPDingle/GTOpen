// Where a hand grid's hover tip goes (web/js/tip_place.js).
import assert from 'node:assert/strict';
import { fitTiles, placeBesideCell, placeGridTip } from '../web/js/tip_place.js';

// A 13x13 grid of 80x70 cells at (100, 100); the panel ends where the grid
// ends, and the side panel starts right after it.
const W = 80, H = 70, X0 = 100, Y0 = 100;
const cellAt = (i, j) => ({ left: X0 + j * W, top: Y0 + i * H, right: X0 + (j + 1) * W, bottom: Y0 + (i + 1) * H });
const bounds = { left: X0, top: Y0, right: X0 + 13 * W, bottom: Y0 + 13 * H };
const size = { w: 380, h: 100 };
const overlaps = (a, b) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
const box = p => ({ left: p.x, top: p.y, right: p.x + size.w, bottom: p.y + size.h });
const inBounds = p => p.x >= bounds.left && p.y >= bounds.top &&
  p.x + size.w <= bounds.right && p.y + size.h <= bounds.bottom;
const cells = keep => {
  const out = [];
  for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) if (keep(i, j)) out.push(cellAt(i, j));
  return out;
};

// Every hand in the range: the tip goes to the right, lined up with the top
// of the hand, as it always did.
const full = (i, j) => cells((a, b) => !(a === i && b === j));
let p = placeBesideCell({ cell: cellAt(4, 3), size, bounds, avoid: full(4, 3) });
assert.equal(p.side, 'right');
assert.equal(p.x, cellAt(4, 3).right + 10);
assert.equal(p.y, cellAt(4, 3).top - 8);

// Pan's picture: 33 near the right edge. The tip used to spill over the side
// panel; now it stays in the grid, on the left.
p = placeBesideCell({ cell: cellAt(11, 11), size, bounds, avoid: full(11, 11) });
assert.equal(p.side, 'left');
assert.ok(inBounds(p));

// For every hand of a full grid: inside the panel and off the hand itself.
for (let i = 0; i < 13; i++) {
  for (let j = 0; j < 13; j++) {
    const q = placeBesideCell({ cell: cellAt(i, j), size, bounds, avoid: full(i, j) });
    assert.ok(inBounds(q), `hand ${i},${j} leaves the panel`);
    assert.ok(!overlaps(box(q), cellAt(i, j)), `hand ${i},${j} is covered by its own tip`);
  }
}
// The same for the biggest tip (12 combos, many actions).
const big = { w: 420, h: 380 };
for (let i = 0; i < 13; i++) {
  for (let j = 0; j < 13; j++) {
    const q = placeBesideCell({ cell: cellAt(i, j), size: big, bounds, avoid: full(i, j) });
    const b = { left: q.x, top: q.y, right: q.x + big.w, bottom: q.y + big.h };
    assert.ok(b.left >= bounds.left && b.right <= bounds.right && b.top >= bounds.top && b.bottom <= bounds.bottom);
    assert.ok(!overlaps(b, cellAt(i, j)));
  }
}

// A narrow range (pairs and suited hands only, as after a 3-bet): the hands
// under the diagonal are empty, so a pair's tip goes left, over nothing.
const upper = (i, j) => cells((a, b) => b >= a && !(a === i && b === j));
p = placeBesideCell({ cell: cellAt(5, 5), size, bounds, avoid: upper(5, 5) });
assert.equal(p.side, 'left');
assert.equal(p.covered, 0);
// ... and a suited hand in the top row has no free place beside it: it takes
// the place that covers the least, never more than the old place on the right.
p = placeBesideCell({ cell: cellAt(0, 2), size, bounds, avoid: upper(0, 2) });
const right = placeBesideCell({ cell: cellAt(0, 2), size, bounds, avoid: upper(0, 2), sides: ['right'] });
assert.ok(p.covered <= right.covered && p.covered > 0);
assert.ok(inBounds(p) && !overlaps(box(p), cellAt(0, 2)));

// A sliver is not worth a hop: the left side covers a little less than the
// right one here, and the tip stays right.
const strip = (i, j, px) => ({ ...cellAt(i, j), right: cellAt(i, j).left + px });
const busy = [strip(6, 7, 30), strip(6, 2, 10), cellAt(5, 6), cellAt(7, 6)];
p = placeBesideCell({ cell: cellAt(6, 6), size, bounds, avoid: busy });
assert.equal(p.side, 'right');
// ... but a free place always wins over one that covers a whole hand.
p = placeBesideCell({ cell: cellAt(6, 6), size, bounds, avoid: [cellAt(6, 7), cellAt(6, 8)] });
assert.notEqual(p.side, 'right');
assert.equal(p.covered, 0);

// The Preflop Lab tip: centred under the hand when everything is equal,
// pulled in at the panel's edge instead of hanging over the setup column.
const small = { w: 170, h: 90 };
const lab = { sides: ['below', 'above', 'right', 'left'], first: 'center', gap: 9, inset: 0 };
p = placeBesideCell({ cell: cellAt(3, 6), size: small, bounds, avoid: full(3, 6), ...lab });
assert.equal(p.side, 'below');
assert.equal(p.x, (cellAt(3, 6).left + cellAt(3, 6).right) / 2 - small.w / 2);
assert.equal(p.y, cellAt(3, 6).bottom + 9);
p = placeBesideCell({ cell: cellAt(3, 0), size: small, bounds, avoid: full(3, 0), ...lab });
assert.equal(p.x, bounds.left);
// bottom row: no room below inside the panel, so above
p = placeBesideCell({ cell: cellAt(12, 6), size: small, bounds, avoid: full(12, 6), ...lab });
assert.equal(p.side, 'above');

// A window too small for any free place still gives an answer inside the
// left and top edges.
const tiny = { left: 0, top: 0, right: 200, bottom: 150 };
p = placeBesideCell({ cell: { left: 60, top: 40, right: 140, bottom: 110 }, size, bounds: tiny, avoid: [] });
assert.ok(p.x >= 0 && p.y >= 0);

// A phone: a long tip (WHY) goes past the grid's panel when there is no room
// between the bars at the top and the panel's end, and over the bars last. It
// leaves the window only when it is taller than that.
{
  const el = ([left, top, right, bottom], more = {}) => ({ getBoundingClientRect: () => ({ left, top, right, bottom }), getClientRects: () => [1], ...more });
  globalThis.window = { innerWidth: 390, innerHeight: 664 };
  globalThis.document = { querySelectorAll: () => [el([0, 0, 390, 100])] }; // the bars
  const grid = el([14, 200, 376, 562], { closest: () => el([8, 190, 382, 600]), querySelectorAll: () => [] });
  const cell = el([100, 300, 127, 327], { closest: () => grid });
  const place = h => {
    const tip = { offsetWidth: 366, offsetHeight: h, style: {} };
    assert.equal(placeGridTip(cell, tip), true);
    const top = parseInt(tip.style.top, 10);
    return [top, top + h];
  };
  const [top, bottom] = place(200);
  assert.ok(top >= 337 && bottom <= 598, 'a short one is under the hand, inside the panel');
  assert.deepEqual(place(490), [108, 598], 'over the grid, under the bars');
  assert.deepEqual(place(530), [102, 632], 'past the end of the panel');
  assert.deepEqual(place(600), [56, 656], 'over the bars');
  assert.deepEqual(place(700), [8, 708], 'taller than the window: its start shows');
  delete globalThis.window;
  delete globalThis.document;
}

// Three combo tiles in a row, two when their numbers do not fit.
{
  const popup = lines => {
    const classes = new Set(['hand-tiles', 'cols3']);
    const tiles = { classList: { remove: c => classes.delete(c) }, querySelectorAll: () => lines.map(([scrollWidth, clientWidth]) => ({ scrollWidth, clientWidth })) };
    fitTiles({ querySelector: () => (classes.has('cols3') ? tiles : null) });
    return classes.has('cols3') ? 3 : 2;
  };
  assert.equal(popup([[110, 110], [110, 110]]), 3);
  assert.equal(popup([[111, 110]]), 3, 'a rounded pixel is no cut');
  assert.equal(popup([[110, 110], [151, 110]]), 2);
  fitTiles({ querySelector: () => null }); // two columns already, or WHY
}

console.log('tip placement ok');
