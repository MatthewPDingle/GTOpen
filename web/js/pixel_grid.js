// Hand grids (.matrix): 13 x 13 cells separated by 1 px lines (the grid's
// background showing through its gap). With columns of 1fr, cell edges fall
// between device pixels, and at display scaling such as 125% or 150% a 1 px
// line is 1.25 or 1.5 device pixels: the browser snaps each one to 1 or 2,
// so some lines look doubled. Here every grid gets cells of a whole number of
// device pixels and lines of exactly one device pixel, so every line is drawn
// the same way, refitted when its container or the zoom changes.

const done = new WeakSet();
const fitHeightGrids = new Set();

function docTop(el) {
  let y = 0;
  for (let n = el; n; n = n.offsetParent) y += n.offsetTop + (n !== el ? n.clientTop : 0);
  return y;
}

function fit(el) {
  const parent = el.parentElement;
  if (!parent || el.offsetParent === null) return; // hidden: fitted when shown
  const dpr = window.devicePixelRatio || 1;
  const ps = getComputedStyle(parent);
  const padX = parseFloat(ps.paddingLeft) + parseFloat(ps.paddingRight);
  const browseGrid = el.id === 'browse-matrix' ? el.closest('.browse-grid') : null;
  let avail;
  let nextCol = '';
  const panelChromeX = padX + (parseFloat(ps.borderLeftWidth) || 0) + (parseFloat(ps.borderRightWidth) || 0);

  if (browseGrid && window.innerWidth > 1100) {
    const gs = getComputedStyle(browseGrid);
    const gridW = browseGrid.clientWidth - parseFloat(gs.paddingLeft) - parseFloat(gs.paddingRight);
    const colGap = parseFloat(gs.columnGap) || parseFloat(gs.gap) || 0;
    const maxCol = Math.min(Math.max(560, (gridW - colGap) * 1.4 / 2.4), gridW - colGap - 360);
    const maxW = maxCol - panelChromeX;
    let below = (parseFloat(ps.paddingBottom) || 0) + (parseFloat(ps.borderBottomWidth) || 0);
    for (let sib = el.nextElementSibling; sib; sib = sib.nextElementSibling) {
      const ss = getComputedStyle(sib);
      if (ss.display === 'none') continue;
      below += sib.offsetHeight + (parseFloat(ss.marginTop) || 0) + (parseFloat(ss.marginBottom) || 0);
    }
    const availH = window.innerHeight - docTop(el) - below;
    const minSide = 404; // 13 * 30 + 14: keep cells legible on very short windows
    avail = Math.min(maxW, Math.max(minSide, availH));
  } else {
    if (browseGrid) browseGrid.style.removeProperty('--browse-mat-col');
    avail = parent.clientWidth - padX;
    const max = parseFloat(getComputedStyle(el).maxWidth);
    if (Number.isFinite(max)) avail = Math.min(avail, max);
  }

  const availDev = Math.floor(avail * dpr);
  const cellDev = Math.floor((availDev - 14) / 13); // 12 gaps and 2 borders of one device pixel
  if (cellDev < 4) return;
  const px = n => `${n / dpr}px`;
  const gridWidth = px(13 * cellDev + 14);
  if (browseGrid && window.innerWidth > 1100) {
    nextCol = `${(13 * cellDev + 14) / dpr + panelChromeX}px`;
    if (browseGrid.style.getPropertyValue('--browse-mat-col') !== nextCol) {
      browseGrid.style.setProperty('--browse-mat-col', nextCol);
    }
  }
  const s = el.style;
  if (s.width === gridWidth && s.gridAutoRows === px(cellDev) && s.borderWidth === px(1)) return;
  s.gridTemplateColumns = `repeat(13, ${px(cellDev)})`;
  s.gridAutoRows = px(cellDev);
  s.gap = px(1);
  s.borderWidth = px(1);
  s.width = gridWidth; // border-box
  // what stands above a grid can end where the grid does
  el.closest('[data-grid-width]')?.style.setProperty('--grid-width', s.width);
}

function watch(el) {
  if (done.has(el)) return;
  done.add(el);
  const ro = new ResizeObserver(() => fit(el));
  ro.observe(el);
  if (el.parentElement) ro.observe(el.parentElement);
  if (el.id === 'browse-matrix') {
    fitHeightGrids.add(el);
    const browseGrid = el.closest('.browse-grid');
    if (browseGrid) ro.observe(browseGrid);
    const view = el.closest('.view');
    for (const sel of ['#history-wrap', '.browse-top', '#matrix-legend']) {
      const node = view?.querySelector(sel);
      if (node) ro.observe(node);
    }
  }
  fit(el);
}

export function initPixelGrids(root = document.body) {
  root.querySelectorAll('.matrix').forEach(watch);
  new MutationObserver(records => {
    for (const r of records) {
      for (const n of r.addedNodes) {
        if (n.nodeType !== 1) continue;
        if (n.classList.contains('matrix')) watch(n);
        n.querySelectorAll?.('.matrix').forEach(watch);
      }
      // a grid shown again (class "hidden" removed) is fitted on its next resize;
      // a class change on the grid itself refits it at once
      if (r.type === 'attributes' && r.target.classList?.contains('matrix')) fit(r.target);
    }
  }).observe(root, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
  let dpr = window.devicePixelRatio;
  window.addEventListener('resize', () => {
    if (window.devicePixelRatio !== dpr) {
      dpr = window.devicePixelRatio;
      root.querySelectorAll('.matrix').forEach(fit);
    } else {
      fitHeightGrids.forEach(fit);
    }
  });
}
