// Convergence chart geometry, hit-testing and formatting (shared by app.js
// and unit tests).

const PAD = { left: 50, right: 20, top: 20, bottom: 28 };

function formatTick(mult, exp) {
  const v = mult * Math.pow(10, exp);
  return exp >= 0 ? `${Math.round(v)}%` : `${v.toFixed(-exp)}%`;
}

/** Compute plot coordinates for every accuracy check in `history`. */
export function layoutConvergence(history, { width, height, target = 0.3 }) {
  if (!history || history.length === 0) return null;
  const safeTarget = target > 0 ? target : 0.3;
  const xs = history.map(h => h.iteration);
  const ys = history.map(h => Math.max(h.exploit_pct, 1e-3));
  const rawXMax = Math.max(...xs);
  const xMax = Math.max(rawXMax, 1);
  const yMax = Math.max(...ys, safeTarget * 2);
  const yMin = Math.min(...ys, safeTarget / 2);
  const logMin = Math.log10(yMin);
  const logSpan = Math.log10(yMax) - logMin + 1e-12;
  const plotW = Math.max(width - PAD.left - PAD.right, 1);
  const plotH = Math.max(height - PAD.top - PAD.bottom, 1);
  const lX = v => PAD.left + (v / xMax) * plotW;
  const lY = v => height - PAD.bottom - ((Math.log10(v) - logMin) / logSpan) * plotH;

  const ticks = [];
  const dMin = Math.floor(logMin);
  const dMax = Math.ceil(Math.log10(yMax));
  for (let d = dMin; d <= dMax; d++) {
    for (const mult of [1, 3]) {
      const value = mult * Math.pow(10, d);
      if (value < yMin * (1 - 1e-9) || value > yMax * (1 + 1e-9)) continue;
      ticks.push({ value, y: lY(value), label: formatTick(mult, d), major: mult === 1 });
    }
  }
  const points = history.map((h, index) => ({
    index,
    iteration: h.iteration,
    exploit_pct: h.exploit_pct,
    elapsed_secs: h.elapsed_secs,
    x: lX(h.iteration),
    y: lY(Math.max(h.exploit_pct, 1e-3)),
  }));
  return {
    pad: PAD,
    xMax: rawXMax,
    targetY: lY(safeTarget),
    ticks,
    points,
  };
}

/** Return the closest plotted check dot within `maxDist` CSS pixels, or null. */
export function nearestCheckPoint(points, mx, my, maxDist = 16) {
  if (!points || !points.length) return null;
  let best = null;
  let bestDist = maxDist;
  for (const pt of points) {
    const d = Math.hypot(pt.x - mx, pt.y - my);
    if (d <= bestDist) {
      bestDist = d;
      best = pt;
    }
  }
  return best;
}

/** Format a check's exploitability (% of pot) for the hover readout. */
export function formatCheckExploit(pct) {
  if (!Number.isFinite(pct)) return '—';
  if (pct === 0) return '0.0000%';
  if (pct > 0 && pct < 0.001) return `${pct.toPrecision(3)}%`;
  return `${pct.toFixed(4)}%`;
}

/** Place the hover callout box near `pt` without clipping outside the canvas. */
export function placeCallout(pt, boxW, boxH, width, height, margin = 6) {
  let x = pt.x + 10;
  if (x + boxW > width - margin) x = pt.x - boxW - 10;
  let y = pt.y - boxH - 10;
  if (y < margin) y = pt.y + 12;
  x = Math.max(margin, Math.min(x, width - boxW - margin));
  y = Math.max(margin, Math.min(y, height - boxH - margin));
  return { x, y };
}
