// Where a hand grid's hover tip goes (the Browse combo popup and the Preflop
// Lab cell tip). The rule, in order:
//   1. it stays inside the grid's own panel, so it never lies over the panel
//      beside the grid (the Browse right-hand side, the Preflop Lab setup);
//   2. it never covers the hand it is about;
//   3. of the places left (right, left, below, above the hand), it takes one
//      that covers no hand of the range when there is one: hands outside the
//      range are free space. When every place covers some, it keeps to the
//      first side in `sides` unless another covers clearly fewer, so a full
//      grid behaves as it always did.
//
// placeBesideCell is pure geometry (node tools/test_tip_place.mjs);
// placeGridTip reads the page and calls it.

const overlap = (a, b) =>
  Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) *
  Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));

/**
 * @param cell   rect of the hovered hand
 * @param size   {w, h} of the tip
 * @param bounds rect the tip must stay inside
 * @param avoid  rects worth keeping in view (the hands in the range)
 * @param sides  sides to try, most wanted first
 * @param first  'start': line the tip up with the hand's top/left edge first
 *               (nudged out by `inset`); 'center': centre it on the hand first
 * @returns {x, y, side, covered} top-left corner of the tip, in the rects' units
 */
export function placeBesideCell({
  cell, size, bounds, avoid = [],
  sides = ['right', 'left', 'below', 'above'], first = 'start', gap = 10, inset = 8,
}) {
  const { w, h } = size;
  const clampX = x => Math.max(bounds.left, Math.min(x, bounds.right - w));
  const clampY = y => Math.max(bounds.top, Math.min(y, bounds.bottom - h));
  // along the hand's edge: lined up with its start (nudged out by `inset`,
  // then flush), centred, lined up with its end
  const along = (lo, hi, len) => {
    const center = (lo + hi) / 2 - len / 2;
    const rest = [lo, hi - len, hi + inset - len];
    return first === 'center' ? [center, lo - inset, ...rest] : [lo - inset, center, ...rest];
  };
  const spots = {
    right: () => along(cell.top, cell.bottom, h).map(y => [cell.right + gap, y]),
    left: () => along(cell.top, cell.bottom, h).map(y => [cell.left - gap - w, y]),
    below: () => along(cell.left, cell.right, w).map(x => [x, cell.bottom + gap]),
    above: () => along(cell.left, cell.right, w).map(x => [x, cell.top - gap - h]),
  };
  // a place has to be clearly better (two hands' worth) to pull the tip off
  // an earlier one: in a full part of the grid it stays on its usual side
  // instead of hopping about from hand to hand
  const slack = 2 * (cell.right - cell.left) * (cell.bottom - cell.top);
  // is `a` a better place than the earlier `b`?
  const better = (a, b) => {
    // off the hovered hand comes first (only a tiny window leaves no such place)
    if ((a.onCell > 0) !== (b.onCell > 0)) return a.onCell === 0;
    if (a.onCell > 0) return a.onCell < b.onCell - 1;
    return a.covered < b.covered - slack || (a.covered === 0 && b.covered > 0);
  };
  let best = null;
  for (const side of sides) {
    for (const [px, py] of spots[side]()) {
      const x = clampX(px), y = clampY(py);
      const box = { left: x, top: y, right: x + w, bottom: y + h };
      const onCell = overlap(box, cell);
      let covered = 0;
      for (const r of avoid) covered += overlap(box, r);
      const spot = { x, y, side, covered, onCell };
      if (!best || better(spot, best)) best = spot;
    }
  }
  return { x: best.x, y: best.y, side: best.side, covered: best.covered };
}

const rectOf = el => {
  const r = el.getBoundingClientRect();
  return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
};
const shown = el => !!el && el.getClientRects().length > 0;

/**
 * Three combo tiles side by side can be too narrow for their numbers on a
 * phone, and the last one, the EV, is cut off: two in a row then. `tipEl` is
 * filled and visible, and not placed yet.
 */
export function fitTiles(tipEl) {
  const tiles = tipEl.querySelector('.hand-tiles.cols3');
  if (!tiles) return;
  const cut = [...tiles.querySelectorAll('.hth, .hand-line')].some(line => line.scrollWidth > line.clientWidth + 1);
  if (cut) tiles.classList.remove('cols3');
}

/**
 * Place `tipEl` (position: fixed, already filled and visible so it has a
 * size) for the grid cell `cellEl`. Returns false when the cell is not in a
 * hand grid, so the caller can fall back to its own placing.
 */
export function placeGridTip(cellEl, tipEl, opts = {}) {
  const grid = cellEl.closest('.matrix');
  if (!grid) return false;
  const g = rectOf(grid);
  const panel = rectOf(grid.closest('.panel') || grid);
  // the bars that stay put at the top of the page while it scrolls
  let bars = 8;
  for (const bar of document.querySelectorAll('#topbar, #spot-strip, .browse-top.has-locks')) {
    if (shown(bar)) bars = Math.max(bars, bar.getBoundingClientRect().bottom + 2);
  }
  const edge = 8;
  const bounds = {
    left: Math.max(edge, panel.left + 2),
    right: Math.min(window.innerWidth - edge, panel.right - 2),
    top: Math.max(bars, g.top),
    bottom: Math.min(window.innerHeight - edge, panel.bottom - 2),
  };
  // a window too short to hold the tip between the grid's top and its own
  // bottom edge: let the tip rise above the grid rather than leave the screen
  const tall = tipEl.offsetHeight, fits = () => bounds.bottom - bounds.top >= tall;
  if (!fits()) bounds.top = Math.max(bars, bounds.bottom - tall);
  // a phone, where a long tip (WHY) needs still more: down past the grid's
  // panel first, then up over the bars, which the next tap shows again
  if (!fits()) bounds.bottom = Math.max(bounds.bottom, Math.min(window.innerHeight - edge, bounds.top + tall));
  if (!fits()) bounds.top = Math.max(edge, bounds.bottom - tall);
  const avoid = [];
  for (const c of grid.querySelectorAll('.cell')) {
    if (c !== cellEl && !c.classList.contains('empty')) avoid.push(rectOf(c));
  }
  const { x, y } = placeBesideCell({
    cell: rectOf(cellEl), size: { w: tipEl.offsetWidth, h: tipEl.offsetHeight }, bounds, avoid, ...opts,
  });
  tipEl.style.left = `${Math.round(x)}px`;
  tipEl.style.top = `${Math.round(y)}px`;
  return true;
}
