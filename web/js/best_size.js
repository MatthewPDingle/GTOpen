// BEST SIZE — size-sweep reports ("dynamic sizing").
//
// A sweep report (kind "sweep", see crates/server/src/sweep.rs) solved one
// single-size tree per candidate size of ONE player's first bet on every
// flop, then refined between the best size's neighbours. Per flop it holds
// every solved point (size, EV for the chooser in % pot, exploitability,
// bet frequency) and a verdict: best size, best grid size, and the tie band
// (sizes whose EV gap to the best is inside the two solves' combined
// exploitability — the solves cannot tell them apart).
//
// This module renders the REPORTS "Best size" view of a sweep and the
// Browse "find best size" panel. Everything recomputes client-side for the
// texture filter, mirroring solver::size_sweep::summarize.

import { api } from './api.js';
import { SUIT_GLYPH, cardsHtml } from './cards.js';
import { RANKS, cardsOf, texOf, TEX } from './textures.js';
import { positionLabel } from './positions.js';
import { prizeLabel } from './postflop_side_game.js';
import { evMode } from './postflop_ev.js';

const esc = s => String(s).replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
/** What to call player p (0 acts first) of a sweep report: the seat (BB,
 *  BTN) when its spot knows the two positions, else OOP / IP. */
const posName = (rep, p) => positionLabel(rep?.spot?.positions, p);
const STREETS = ['flop', 'turn', 'river'];
/** A board as HTML, each card in its suit's color (the .suit-* classes the
 *  SPOT line and the card pickers use). */
const boardHtml = b => (b.match(/.{2}/g) || []).map(c =>
  `<span class="suit-${esc(c[1])}">${esc(c[0])}${SUIT_GLYPH[c[1]] || esc(c[1])}</span>`).join('');
const fmtSize = s => `${+(+s).toFixed(1)}%`;
const fmtPct = (x, d = 2) => `${(+x).toFixed(d)}%`;
// Sweep files scale EV by the starting pot to compare gaps against solver
// accuracy. Undo that scaling for display when chips and payoffs differ.
function sweepValues(spot) {
  const mode = evMode(spot);
  const fmt = mode ? (x, d = 2) => `${(x * spot.starting_pot / 100).toFixed(d)} bb` : fmtPct;
  return { fmt, units: mode?.units || '% pot', mode };
}

const near = (a, b) => Math.abs(a - b) < 1e-6;
/** The size token the server writes into the spot ("33", "12.5"). */
export const sizeToken = s => String(+(+s).toFixed(3));

/** The sizes typed into the box of a size comparison: {sizes}, smallest first,
 *  or {odd}, a message about a word in it that is no number. SETUP's "e", "a"
 *  and "2.5x" are not sizes to compare, and must not be left out in silence. */
export function typedSizes(text) {
  const word = /[^\s,;]*\p{L}[^\s,;]*/u.exec(text)?.[0];
  if (word) return { sizes: [], odd: `“${word}” is not a percentage. Give the sizes to compare as numbers, in % of the pot` };
  const sizes = (text.match(/[\d.]+/g) || []).map(Number).filter(x => x > 0).map(x => +x.toFixed(3));
  return { sizes: [...new Set(sizes)].sort((a, b) => a - b) };
}

// ---------------------------------------------------------------- color ----

/** Ordinal one-hue ramp for n bet sizes (small → large), in the app's
 *  bet reds: lightness falls monotonically with size, so order reads in the
 *  color; identity never relies on it alone (labels, legend, table). */
const rampL = t => 0.88 - 0.42 * t;
export function sizeRamp(n) {
  const out = [];
  for (let i = 0; i < n; i++) {
    const t = n > 1 ? i / (n - 1) : 0;
    out.push(oklchHex(rampL(t), 0.10 + 0.08 * t, 55 - 50 * t));
  }
  return out;
}
/** Readable label ink on ramp step i of n (dark ink on the light steps). */
const rampInk = (i, n) => rampL(n > 1 ? i / (n - 1) : 0) >= 0.62 ? '#141414' : 'var(--ink)';
function oklchHex(L, C, h) {
  const a = C * Math.cos(h * Math.PI / 180), b = C * Math.sin(h * Math.PI / 180);
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.2914855480 * b) ** 3;
  const rgb = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
  ];
  return '#' + rgb.map(x => {
    x = Math.max(0, Math.min(1, x));
    x = x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
    return Math.round(x * 255).toString(16).padStart(2, '0');
  }).join('');
}

// ------------------------------------------------------------- summary ----

/** solver::size_sweep::summarize over a filtered set of sweep rows. */
export function summarize(grid, rows) {
  const fixed = grid.map(size => ({ size, lost: 0, lostGrid: 0, best: 0, tie: 0 }));
  let w = 0, gain = 0, allTie = 0;
  for (const r of rows) {
    const wt = r.weight || 1;
    const gridPts = r.points.filter(p => !p.refined);
    if (!gridPts.length) continue;
    const gridBest = Math.max(...gridPts.map(p => p.ev_pct));
    w += wt;
    gain += wt * Math.max(0, r.verdict.best_ev_pct - gridBest);
    let every = true;
    for (const f of fixed) {
      const p = gridPts.find(q => near(q.size, f.size));
      if (!p) { every = false; continue; }
      f.lost += wt * Math.max(0, r.verdict.best_ev_pct - p.ev_pct);
      f.lostGrid += wt * Math.max(0, gridBest - p.ev_pct);
      if (near(r.verdict.best_grid, f.size)) f.best += wt;
      if (r.verdict.ties.some(t => near(t, f.size))) f.tie += wt; else every = false;
    }
    if (every) allTie += wt;
  }
  const d = w > 0 ? w : 1;
  return {
    n: rows.length,
    fixed: fixed.map(f => ({ size: f.size, lost: f.lost / d, lostGrid: f.lostGrid / d, best: f.best / d, tie: f.tie / d })),
    gain: gain / d,
    allTie: allTie / d,
  };
}

/** Where the swept bet is made, in words. */
export function sweepDecision(rep) {
  const sw = rep.sweep || {};
  const street = STREETS[Math.max(0, ((rep.flops?.[0]?.board || rep.spot?.board || '').length / 2) - 3)] || 'flop';
  return sw.player === 1
    ? `${posName(rep, 1)}'s ${street} bet after a check`
    : `${posName(rep, 0)}'s first ${street} bet`;
}

/** The sweep's spot with the swept bet set to one size (what each variant
 *  and Open in Browse use). */
export function spotWithSize(rep, board, size) {
  const spot = JSON.parse(JSON.stringify(rep.spot));
  const street = Math.max(0, Math.min(2, board.length / 2 - 3));
  const side = rep.sweep.player === 0 ? spot.oop : spot.ip;
  side[street] = { ...side[street], bet: sizeToken(size) };
  return spot;
}

// ---------------------------------------------------------- EV sparkline ----

/** A plain text button that inherits its cell's type (sort headers, cells). */
const PLAIN_BTN = 'background:none;border:0;padding:0;margin:0;font:inherit;color:inherit;text-align:left;cursor:pointer';

/** Small SVG of EV against size (log scale) for one flop: grid
 *  points as dots, refined points as rings, the tie band shaded. The x axis
 *  carries its size ticks and the y axis its top EV. */
function evCurve(row, { width = 168, height = 44, colors, grid, ev } = {}) {
  const pts = row.points.slice().sort((a, b) => a.size - b.size);
  if (!pts.length) return '';
  const lx = s => Math.log(s);
  const x0 = lx(pts[0].size), x1 = lx(pts[pts.length - 1].size);
  const evs = pts.map(p => p.ev_pct);
  const y0 = Math.min(...evs), y1 = Math.max(...evs);
  const pad = 5, base = height - 12;
  const X = s => pad + (x1 > x0 ? (lx(s) - x0) / (x1 - x0) : 0.5) * (width - 2 * pad);
  const Y = e => 8 + (1 - (y1 > y0 ? (e - y0) / (y1 - y0) : 0.5)) * (base - 12);
  const [b0, b1] = row.verdict.band;
  const band = `<rect x="${X(b0) - 3}" y="1" width="${Math.max(6, X(b1) - X(b0) + 6)}" height="${base}" rx="3" fill="var(--accent-soft)"/>`;
  const axis = `<line x1="${pad}" x2="${width - pad}" y1="${base}" y2="${base}" stroke="var(--line2)"/>` +
    `<line x1="${pad}" x2="${width - pad}" y1="${Y(y1)}" y2="${Y(y1)}" stroke="var(--line)" stroke-dasharray="2 3"/>`;
  const ticks = [pts[0].size, pts[Math.floor(pts.length / 2)].size, pts[pts.length - 1].size]
    .filter((s, i, a) => a.indexOf(s) === i)
    .map(s => `<text x="${X(s)}" y="${height - 2}" text-anchor="middle" font-size="7" ` +
      `font-family="var(--font-data)" fill="var(--ink-faint)">${fmtSize(s)}</text>`).join('') +
    `<text x="${pad}" y="${Y(y1) - 2}" font-size="7" font-family="var(--font-data)" fill="var(--ink-faint)">${ev.fmt(y1, ev.mode ? 2 : 0)}</text>`;
  const line = `<polyline fill="none" stroke="var(--ink-dim)" stroke-width="1.5" points="${pts.map(p => `${X(p.size).toFixed(1)},${Y(p.ev_pct).toFixed(1)}`).join(' ')}"/>`;
  const dots = pts.map(p => {
    const gi = grid.findIndex(g => near(g, p.size));
    const best = near(p.size, row.verdict.best);
    const fill = p.refined ? 'var(--panel)' : (colors[gi] || 'var(--ink)');
    return `<circle cx="${X(p.size).toFixed(1)}" cy="${Y(p.ev_pct).toFixed(1)}" r="${best ? 4 : 3}" fill="${fill}" stroke="${best ? 'var(--accent)' : (p.refined ? 'var(--ink-dim)' : 'var(--panel)')}" stroke-width="${best ? 2 : 1.5}"/>`;
  }).join('');
  return `<svg class="bs-curve" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" aria-hidden="true">${band}${axis}${line}${dots}${ticks}</svg>`;
}

/** The sparkline's swatch legend. */
const curveLegend = `<div class="legend bs-legend">` +
  `<span><span class="bs-swatch" style="background:var(--accent-soft)"></span>tie band</span>` +
  `<span><span class="bs-swatch bs-refined"></span>refinement</span>` +
  `<span><span class="bs-swatch" style="background:var(--panel);border:2px solid var(--accent);box-sizing:border-box"></span>best</span></div>`;

const bestPoint = row => row.points.find(p => near(p.size, row.verdict.best)) || row.points[0];
const bandText = v => near(v.band[0], v.band[1]) ? fmtSize(v.best) : `${fmtSize(v.band[0])}–${fmtSize(v.band[1])}`;
const edgeNote = (v, grid) => v.edge
  ? (near(v.best_grid, grid[0]) ? ' · at the smallest size, smaller may be better' : ' · at the largest size, larger may be better')
  : '';

// ------------------------------------------------------------ the view ----

/** The REPORTS Best size view. `ctx`: { toast, openInBrowse(spot, board),
 *  openVariant(name, board) }. Returns { render(rep), name }. */
export function initBestSizeView(el, ctx) {
  const S = { rep: null, tex: 'all', sort: { key: 'rank', dir: -1 }, selected: null, fixed: null };

  function rowsOf() {
    const rows = (S.rep?.flops || []).filter(r => r.board.length !== 6 || texOf(r.board)[S.tex]);
    const { key, dir } = S.sort;
    const val = r => {
      switch (key) {
        case 'best': return r.verdict.best;
        case 'width': return Math.log(r.verdict.band[1] / r.verdict.band[0]);
        case 'ev': return r.verdict.best_ev_pct;
        case 'lost': {
          const p = r.points.find(q => !q.refined && near(q.size, S.fixed));
          return p ? r.verdict.best_ev_pct - p.ev_pct : 0;
        }
        default: {
          const rs = cardsOf(r.board).map(c => RANKS.indexOf(c[0])).sort((a, b) => b - a);
          return rs[0] * 169 + rs[1] * 13 + rs[2];
        }
      }
    };
    return rows.sort((a, b) => dir * (val(b) - val(a)));
  }

  function render(rep) {
    if (rep !== undefined) {
      if (rep?.name !== S.rep?.name) { S.selected = null; S.fixed = null; }
      S.rep = rep;
    }
    el.classList.toggle('hidden', !S.rep);
    if (!S.rep) { el.innerHTML = ''; return; }
    const r = S.rep;
    const ev = sweepValues(r.spot);
    const grid = r.grid || r.sweep.sizes;
    const colors = sizeRamp(grid.length);
    const all = rowsOf();
    const sum = summarize(grid, all);
    const bestFixed = sum.fixed.slice().sort((a, b) => a.lost - b.lost)[0];
    if (S.fixed == null || !grid.some(g => near(g, S.fixed))) S.fixed = bestFixed?.size ?? grid[0];
    const cpu = r.flops.filter(f => f.points.some(p => p.engine === 'cpu')).length;
    const engine = r.flops.length ? (cpu ? ` · ⚠ ${cpu} of ${r.flops.length} flops solved on CPU` : ' · ⚡ GPU') : '';
    const solves = r.flops.reduce((n, f) => n + f.points.length, 0);
    const secs = r.flops.reduce((n, f) => n + f.points.reduce((m, p) => m + (p.seconds || 0), 0), 0);
    const variants = new Map((r.variants || []).map(v => [v.size, v.name]));

    const head =
      // the sweep viewer is its own mutually exclusive Reports view, so its
      // title is that view's h1 (CSS: #rep-sweep-viewer h1)
      `<div class="pfl-nodehead"><h1 class="bs-title" title="${esc(r.name)}">${cardsHtml(r.name)}</h1></div>` +
      `<div class="bs-context">Best size of <b>${esc(sweepDecision(r))}</b> · sizes ${grid.map(fmtSize).join(' / ')} pot · ${ev.mode ? ev.mode.what + ' ' : ''}` +
      `${r.flops.length} flops${r.complete ? '' : ' · PARTIAL RUN'}${r.villain ? ` · vs ${esc(r.villain.name)}` : ''}${r.error ? ` · it failed: ${esc(r.error)}` : ''}</div>` +
      `<details class="rep-settings"><summary>Sweep settings</summary><div class="mono dim bs-settings">` +
      `pot ${r.spot.starting_pot} · stack ${r.spot.effective_stack} · rake ${r.spot.rake_pct}% · ${prizeLabel(r.spot) && `${prizeLabel(r.spot)} · `}` +
      `target ${r.target_pct}% pot per solve · up to ${r.sweep.refine} refinement solves per flop · ` +
      `${solves} solves in ${(secs / 60).toFixed(1)} min${engine}. The rest of the tree uses the report's menu: ` +
      (r.spot.oop || []).map((s, i) => `${['F', 'T', 'R'][i]} ${esc(posName(r, 0))} ${esc(s.bet || '—')} / ${esc(posName(r, 1))} ${esc((r.spot.ip[i] || {}).bet || '—')}`).join(' · ') +
      `.</div></details>`;

    const filters = `<div class="rep-filter-controls"><span class="dim">Filter flops</span><div class="seg" id="bs-tex" aria-label="Filter flops">` +
      TEX.map(([k, l]) => `<button type="button" data-t="${k}" aria-pressed="${S.tex === k}" class="${S.tex === k ? 'active' : ''}">${l}</button>`).join('') +
      `</div></div>`;

    const tiles = `<div class="bs-tiles">` +
      tile('Best single size', bestFixed ? fmtSize(bestFixed.size) : '—',
        bestFixed ? `loses ${ev.fmt(bestFixed.lost)}${ev.mode ? '' : ' pot'} vs each flop's best` : '',
        'EV lost on average against using each flop’s own best size.') +
      tile('Per-flop sizing gain', bestFixed ? `+${ev.fmt(bestFixed.lostGrid)}` : '—', ev.mode ? 'best grid size per flop' : 'pot, best grid size per flop',
        'Gained by choosing the best grid size flop by flop instead of always using the best single size. Compare it with the solves’ target accuracy before reading much into it.') +
      tile('Refinement gain', `+${ev.fmt(sum.gain)}`, ev.mode ? 'over the best grid size' : 'pot over the best grid size',
        'Extra EV found by refining between the best grid size’s neighbours. Usually inside solver noise.') +
      tile('Every size ties', fmtPct(100 * sum.allTie, 0), 'of flops',
        'Flops where every candidate size is within the solves’ combined exploitability of the best: the solves cannot separate the sizes.') +
      `</div>`;

    const fixedTable = `<div class="rep-section"><h3>ALWAYS ONE SIZE <span class="rep-section-note">EV lost against the best size on each flop, ${ev.units} (weighted by flop frequency).</span></h3>` +
      `<table class="bs-table"><thead><tr><th>Size</th><th data-tip="Share of flops where this is the best grid size.">Best on</th>` +
      `<th data-tip="Share of flops where this size is inside the tie band: statistically as good as the best.">Tied best on</th>` +
      sortHead('lost', 'EV lost', 'Mean EV lost against each flop’s best evaluated size (grid and refined). Sorts the flops.') +
      `<th data-tip="Mean EV lost against each flop's best grid size only.">vs best grid</th><th></th></tr></thead><tbody>` +
      sum.fixed.map((f, i) => {
        const isFixed = near(f.size, S.fixed);
        return `<tr class="bs-fixed${isFixed ? ' active' : ''}" data-size="${f.size}" style="cursor:default">` +
          `<td><button type="button" class="bs-pick" data-size="${f.size}" aria-pressed="${isFixed}" ` +
          `data-tip="Always use this size in the flop table." style="${PLAIN_BTN}">` +
          `<span class="bs-swatch" style="background:${colors[i]}"></span>${fmtSize(f.size)}</button></td>` +
          `<td>${fmtPct(100 * f.best, 0)}</td><td>${fmtPct(100 * f.tie, 0)}</td>` +
          `<td class="mono">${ev.fmt(f.lost)}</td><td class="mono">${ev.fmt(f.lostGrid)}</td>` +
          `<td>${variants.has(f.size) ? `<button type="button" class="btn ghost xs" data-variant="${esc(variants.get(f.size))}" data-tip="Open this size as an ordinary report: browse every node across the flops.">OPEN REPORT</button>` : ''}</td></tr>`;
      }).join('') +
      `</tbody></table></div>`;

    // best size mix by texture: stacked shares of the best grid size, each
    // row a pressed filter button
    const legend = `<div class="legend bs-legend">` + grid.map((g, i) =>
      `<span><span class="bs-swatch" style="background:${colors[i]}"></span>${fmtSize(g)}</span>`).join('') + `</div>`;
    const texRows = TEX.map(([k, label]) => {
      const rs = (S.rep.flops || []).filter(r => r.board.length === 6 && texOf(r.board)[k]);
      if (!rs.length) return '';
      let w = 0;
      const share = grid.map(() => 0);
      for (const r of rs) {
        const gi = grid.findIndex(g => near(g, r.verdict.best_grid));
        const wt = r.weight || 1;
        w += wt;
        if (gi >= 0) share[gi] += wt;
      }
      const segs = share.map((s, i) => {
        const f = w > 0 ? s / w : 0;
        if (f <= 0) return '';
        const tip = `${label}: best grid size ${fmtSize(grid[i])} on ${(100 * f).toFixed(0)}% of ${rs.length} flops`;
        return `<span class="bs-seg" style="flex:${f};background:${colors[i]};color:${rampInk(i, grid.length)}" data-tip="${esc(tip)}">${f >= 0.1 ? `${(100 * f).toFixed(0)}%` : ''}</span>`;
      }).join('');
      return `<button type="button" class="bs-texrow${S.tex === k ? ' active' : ''}" data-t="${k}" ` +
        `aria-pressed="${S.tex === k}" style="${PLAIN_BTN};display:grid;width:100%">` +
        `<span class="bs-texname">${label}</span><span class="bs-bar">${segs}</span><span class="dim mono">${rs.length}</span></button>`;
    }).join('');
    const texChart = `<div class="rep-section" role="group" aria-label="Filter flops by texture"><h3>BEST SIZE BY TEXTURE <span class="rep-section-note">Share of flops where each size is the best grid size.</span></h3>${legend}<div class="bs-texchart">${texRows}</div></div>`;

    // per-flop table: every action lives on its column (sort buttons, the
    // board button opens the detail), never on a whole row
    const flopHead = `<div class="rep-section"><h3>FLOPS <span class="rep-section-note">${all.length} shown</span></h3>${curveLegend}`;
    const flopRows = all.map(r => {
      const v = r.verdict;
      const bp = bestPoint(r);
      const fp = r.points.find(q => !q.refined && near(q.size, S.fixed));
      const lost = fp ? v.best_ev_pct - fp.ev_pct : null;
      const sel = S.selected === r.board;
      return `<tr class="bs-flop${sel ? ' active' : ''}" data-board="${esc(r.board)}" style="cursor:default">` +
        `<td class="mono"><button type="button" class="bs-open" data-board="${esc(r.board)}" aria-expanded="${sel}" ` +
        `data-tip="Show this flop's sizes, EVs and engines." style="${PLAIN_BTN}">${boardHtml(r.board)}</button></td>` +
        `<td><b>${fmtSize(v.best)}</b>${v.edge ? ' <span class="dim" data-tip="Best at the edge of the grid: the true best may lie outside it.">edge</span>' : ''}</td>` +
        `<td>${bandText(v)}</td>` +
        `<td class="mono">${ev.fmt(v.best_ev_pct)}</td>` +
        `<td class="mono">${bp?.bet_freq != null ? fmtPct(100 * bp.bet_freq, 0) : '—'}</td>` +
        `<td class="mono">${lost == null ? '—' : ev.fmt(lost)}</td>` +
        `<td>${evCurve(r, { colors, grid, ev })}</td></tr>` +
        (sel ? `<tr class="bs-detail"><td colspan="7">${detail(r, grid, colors, variants, ev)}</td></tr>` : '');
    }).join('');
    const flopTable = flopHead +
      `<table class="bs-table bs-flops"><thead><tr>` +
      sortHead('rank', 'Board') +
      sortHead('best', 'Best') +
      sortHead('width', 'Tie band', 'Sizes the solves cannot tell apart from the best.') +
      sortHead('ev', 'EV', `${posName(r, r.sweep.player)}'s EV at the best size, ${ev.units}.`) +
      `<th data-tip="How often ${esc(posName(r, r.sweep.player))} bets at the best size.">Bets</th>` +
      sortHead('lost', `Lost by ${fmtSize(S.fixed)}`, `EV lost on this flop by always using ${fmtSize(S.fixed)} (pick the size in ALWAYS ONE SIZE).`) +
      `<th>EV by size</th></tr></thead><tbody>${flopRows || '<tr><td colspan="7" class="dim">No flops match this filter.</td></tr>'}</tbody></table></div>`;

    el.innerHTML = head + filters + tiles + fixedTable + texChart + flopTable;

    el.querySelectorAll('#bs-tex button, .bs-texrow').forEach(b => b.addEventListener('click', () => {
      S.tex = S.tex === b.dataset.t && b.classList.contains('bs-texrow') ? 'all' : b.dataset.t;
      render();
    }));
    el.querySelectorAll('[data-sort]').forEach(b => b.addEventListener('click', () => {
      const key = b.dataset.sort;
      S.sort = { key, dir: S.sort.key === key ? -S.sort.dir : (['rank', 'best'].includes(key) ? -1 : 1) };
      render();
    }));
    el.querySelectorAll('.bs-pick').forEach(b => b.addEventListener('click', () => {
      S.fixed = +b.dataset.size;
      render();
    }));
    el.querySelectorAll('[data-variant]').forEach(b => b.addEventListener('click', () =>
      ctx.openVariant(b.dataset.variant, b.dataset.board || S.selected)));
    el.querySelectorAll('.bs-open').forEach(b => b.addEventListener('click', () => {
      S.selected = S.selected === b.dataset.board ? null : b.dataset.board;
      render();
    }));
    el.querySelectorAll('[data-browse]').forEach(b => b.addEventListener('click', e => {
      e.stopPropagation();
      ctx.openInBrowse(spotWithSize(S.rep, b.dataset.board, +b.dataset.browse), b.dataset.board);
    }));
  }

  /** A sortable column header: the button reverses on a second click. */
  function sortHead(key, label, tip) {
    const active = S.sort.key === key;
    const aria = active ? (S.sort.dir === 1 ? 'descending' : 'ascending') : 'none';
    const arrow = active ? (S.sort.dir === 1 ? ' ↓' : ' ↑') : '';
    return `<th aria-sort="${aria}"${tip ? ` data-tip="${esc(tip)}"` : ''}>` +
      `<button type="button" class="bs-sort" data-sort="${key}" style="${PLAIN_BTN}">${label}` +
      `<span aria-hidden="true">${arrow}</span></button></th>`;
  }

  function tile(label, value, sub, tip) {
    return `<div class="bs-tile" tabindex="0" data-tip="${esc(tip)}"><label>${label}</label><div class="mono bs-big">${value}</div><span class="dim">${sub}</span></div>`;
  }

  function detail(r, grid, colors, variants, ev) {
    const v = r.verdict;
    const pts = r.points.slice().sort((a, b) => a.size - b.size);
    return `<div class="bs-detail-body"><div class="dim">${esc(posName(S.rep, S.rep.sweep.player))} bets ${fmtSize(v.best)} best; ` +
      `tied: ${v.ties.map(fmtSize).join(', ')}${edgeNote(v, grid)}.</div>` +
      `<table class="bs-table bs-points"><thead><tr><th>Size</th><th>${ev.mode?.label || 'EV % pot'}</th><th>vs best</th><th>Exploitability</th><th>Bets</th><th>Iterations</th><th>Engine</th><th></th></tr></thead><tbody>` +
      pts.map(p => {
        const gi = grid.findIndex(g => near(g, p.size));
        const tied = v.ties.some(t => near(t, p.size));
        const vname = variants.get(gi >= 0 ? grid[gi] : -1);
        return `<tr class="${near(p.size, v.best) ? 'bs-best' : ''}"><td>${gi >= 0 ? `<span class="bs-swatch" style="background:${colors[gi]}"></span>` : '<span class="bs-swatch bs-refined"></span>'}${fmtSize(p.size)}${p.refined ? ' <span class="dim">refined</span>' : ''}</td>` +
          `<td class="mono">${ev.fmt(p.ev_pct, 3)}</td><td class="mono">${near(p.size, v.best) ? 'best' : `−${ev.fmt(v.best_ev_pct - p.ev_pct, 3)}${tied ? ' · tie' : ''}`}</td>` +
          `<td class="mono">${fmtPct(p.exploit_pct, 3)}</td><td class="mono">${p.bet_freq != null ? fmtPct(100 * p.bet_freq, 1) : '—'}</td>` +
          `<td class="mono">${p.iterations}</td><td>${esc(p.engine || '')}</td>` +
          `<td><button type="button" class="btn ghost xs" data-browse="${p.size}" data-board="${esc(r.board)}" data-tip="Load this size into SETUP, build and solve, then open it in Browse.">BROWSE</button>` +
          (vname ? ` <button type="button" class="btn ghost xs" data-variant="${esc(vname)}" data-board="${esc(r.board)}">REPORT</button>` : '') +
          `</td></tr>`;
      }).join('') + `</tbody></table></div>`;
  }

  return { render, get name() { return S.rep?.name || null; } };
}

// ------------------------------------------------------ Browse panel ----

/** Switch to REPORTS and open a saved sweep by name. The library is
 *  reports.js's; refresh it first so the pane's card highlight is current (a
 *  sweep started here does not touch the Reports poll). Open it through the
 *  Reports tab's direct loader: the library filter can hide the card, and
 *  clicking a row that is not rendered used to fail silently after retrying. */
export async function openSavedReport(name, ctx) {
  document.querySelector('.tab[data-tab="reports"]')?.click();
  // the loader reads the report by name; the list only decorates the pane, so
  // a failed refresh must not block the jump (it reports itself in the pane)
  try { await ctx?.refreshReports?.(); } catch { /* stale library is fine */ }
  try {
    if (ctx?.openReport) return await ctx.openReport(name);
    // no direct loader (older host): fall back to the rendered card if present
    const hit = [...document.querySelectorAll('#rep-library .report-item')].find(b => b.dataset.name === name);
    if (hit) return hit.click();
  } catch (e) {
    return ctx?.toast?.(e instanceof Error ? e.message : String(e), true);
  }
  // no loader and no rendered card: the jump would otherwise do nothing
  ctx?.toast?.(`couldn’t open “${name}” in Reports`, true);
}

/** How far a running one-board sweep is, 0..1, for the Browse progress bar.
 *
 *  The server only says which solve it is on ("size 50% (3/5)", then "refine
 *  62% (1/3)" after every candidate size), so finished solves set the bar and
 *  the clock moves it inside the solve that is running: by the time the
 *  finished solves took on average, or a slow creep on the first one. A
 *  running solve never fills more than 90% of its share, so the bar can only
 *  move forward when the next one starts.
 *
 *  `step`: the status text; `grid`: how many candidate sizes; `total`: every
 *  solve the sweep may run (sizes plus refinements; fewer refinements can
 *  happen, the result then simply shows early); `ms`: time since the sweep
 *  started; `stepMs`: time since this solve was first seen. */
export function sweepProgress({ step, grid, total, ms = 0, stepMs = 0 }) {
  const m = /^(size|refine)\b.*\((\d+)\/(\d+)\)\s*$/.exec(step || '');
  if (!m) return { index: -1, value: 0 };
  const k = +m[2], n = +m[3];
  const sizes = m[1] === 'size' ? n : Math.max(grid || 0, 1);
  const all = Math.max(total || 0, m[1] === 'size' ? sizes : sizes + n, 1);
  const index = Math.min(m[1] === 'size' ? k - 1 : sizes + k - 1, all - 1);
  const avg = index > 0 ? Math.max(ms - stepMs, 0) / index : 0;
  const inside = avg > 0 ? Math.min(stepMs / avg, 1) : 1 - Math.exp(-Math.max(stepMs, 0) / 20000);
  return { index, value: Math.min((index + 0.9 * inside) / all, 1) };
}

/** Browse "find best size": at the first bet decision of the root street
 *  (OOP's root, or IP after a check), run a one-board sweep of that bet on
 *  the spot being browsed and show EV by size inline. `ctx`: { toast,
 *  currentSpot, tree() (tells one built tree from another), posLabel(player),
 *  openInBrowse(spot, board), refreshReports, openReport(name) }.
 *  Returns { update(view, path) }. */
export function initBrowseBestSize(el, ctx) {
  const S = { key: null, player: null, board: null, running: false, rep: null, poll: null, error: '', progress: 0,
    asked: null };   // the decision the last run was for: its answer shows there and nowhere else

  function decisionAt(view, path) {
    if (!view || view.node_type !== 'action') return null;
    const kinds = (view.actions || []).map(a => a.kind);
    if (!kinds.includes('check') || !kinds.includes('bet')) return null;
    if (!path.every(s => s.type === 'action')) return null;
    // the root street's first bet: OOP at the root, IP right after a check
    if (path.length === 0 && view.player === 0) return 0;
    if (path.length === 1 && view.player === 1) return 1;
    return null;
  }

  function update(view, path) {
    const player = decisionAt(view, path);
    const board = view ? (view.board || []).join('') : '';
    // (another pot or range on the same board is another question)
    S.key = player == null ? null : `${board}|${player}|${ctx.tree()}`;
    S.player = player; S.board = board;
    render();
  }

  /** The saved sweep is named after the board and the bettor's seat. */
  const reportName = spot => `Find best size ${S.board} ${posName({ spot }, S.player)}`;
  const pct = () => Math.round(1000 * (S.progress || 0)) / 10;

  function render() {
    if (S.key == null && !S.running) { el.innerHTML = ''; el.classList.add('hidden'); return; }
    el.classList.remove('hidden');
    const sizes = el.querySelector('#bsb-sizes')?.value || '25 33 50 75 125';
    let body = '';
    const here = S.key === S.asked;
    if (S.running) body = `<div class="mono dim" id="bsb-status">${esc(S.status || 'starting…')}</div>` +
      `<div class="bsb-bar" id="bsb-bar" role="progressbar" aria-label="Find best size progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct()}"><i style="width:${pct()}%"></i></div>`;
    else if (S.error && here) body = `<div class="bs-error">${esc(S.error)}</div>`;
    if (S.rep && !S.running && here) {
      const row = S.rep.flops[0];
      if (row) {
        const grid = S.rep.grid || S.rep.sweep.sizes;
        const ev = sweepValues(S.rep.spot);
        const colors = sizeRamp(grid.length);
        const v = row.verdict;
        body += `<div class="bs-browse-result"><div><b>Best ${fmtSize(v.best)}</b> · tie band ${bandText(v)}${edgeNote(v, grid)}</div>` +
          `${evCurve(row, { width: 240, height: 44, colors, grid, ev })}` +
          `<div class="bs-browse-points mono">` + row.points.slice().sort((a, b) => a.size - b.size).map(p =>
            `<span class="${near(p.size, v.best) ? 'bs-best' : ''}">${fmtSize(p.size)} <b>${ev.fmt(p.ev_pct)}</b>` +
            `${p.refined ? ' <span class="bs-swatch bs-refined"></span>' : ''}</span>`).join('') +
          `</div><div class="legend bs-legend">` +
          `<span><span class="bs-swatch bs-refined"></span>refinement</span>` +
          `<span><span class="bs-swatch" style="background:var(--panel);border:2px solid var(--accent);box-sizing:border-box"></span>best</span>` +
          `<span class="dim">EV of ${esc(posName(S.rep, S.rep.sweep.player))} in ${ev.units}</span></div>` +
          `<div class="bs-browse-report"><span class="dim">saved</span> ` +
          `<button type="button" class="btn ghost xs" id="bsb-report" data-tip="Open this sweep in REPORTS">${cardsHtml(S.rep.name)}</button></div>` +
          `<button type="button" class="btn ghost xs" id="bsb-use">SOLVE WITH ${fmtSize(v.best)}</button></div>`;
      }
    }
    // the bettor by seat (BB, BTN) when the spot being browsed knows it
    const who = S.player != null ? (ctx.posLabel?.(S.player) || posName(null, S.player)) : '';
    el.innerHTML = `<div class="bs-browse-head"><b>Find best size</b>` +
      (S.key != null ? ` <span class="dim">${esc(who)}'s bet here</span>` : '') +
      ` <button type="button" class="info-dot" aria-label="How the size sweep solves" data-tip="Solves this board once per candidate size of this bet (the rest of the tree keeps the menu of the tree you are browsing), to 0.15% pot, plus up to 3 refinement solves between the best size's neighbours. Sizes whose EV gap is within the solves' combined exploitability count as tied. Runs in the background.">?</button></div>` +
      `<div class="bs-browse-row"><label>sizes % pot <input type="text" id="bsb-sizes" value="${esc(sizes)}"></label>` +
      (S.running ? `<button type="button" class="btn danger xs" id="bsb-stop">STOP</button>`
        : `<button type="button" class="btn xs" id="bsb-run" ${S.key == null ? 'disabled' : ''}>FIND</button>`) + `</div>` + body;
    el.querySelector('#bsb-run')?.addEventListener('click', run);
    el.querySelector('#bsb-stop')?.addEventListener('click', () => api.reportsStop(S.name).catch(() => {}));
    el.querySelector('#bsb-report')?.addEventListener('click', () => openSavedReport(S.rep.name, ctx));
    el.querySelector('#bsb-use')?.addEventListener('click', () => {
      const row = S.rep.flops[0];
      ctx.openInBrowse(spotWithSize(S.rep, row.board, row.verdict.best), row.board);
    });
  }

  async function run() {
    const spot = ctx.currentSpot();
    if (!spot) return ctx.toast('build a tree first', true);
    const { sizes, odd } = typedSizes(el.querySelector('#bsb-sizes').value);
    if (!sizes.length) return ctx.toast(odd || 'give at least one size, % pot', true);
    spot.board = S.board;
    const name = reportName(spot);
    S.asked = S.key;
    let started;
    try {
      started = await api.reportsRun({
        name, spot, boards: [S.board],
        sweep: { player: S.player, sizes, keep_variants: false },
      });
    } catch (e) { S.rep = null; S.error = e.message; render(); return; }
    S.running = true; S.rep = null; S.error = ''; S.status = 'starting…'; S.name = name;
    // the progress bar: every solve the sweep may run, and when each began
    const grid = sizes.length, total = started?.solves_per_board || grid + 3;
    const t0 = Date.now();
    let stepIndex = -1, stepT0 = t0;
    S.progress = 0;
    render();
    clearInterval(S.poll);
    S.poll = setInterval(async () => {
      let st;
      try { st = await api.reportsStatus(); } catch { return; }
      // (with a report waiting behind this run, that one is running when it has ended)
      if (st.running && st.name === name) {
        // the server's clock only moves when a new solve starts: count here
        const now = Date.now();
        S.status = `${st.step || 'starting'} · ${(Math.max(st.seconds || 0, (now - t0) / 1000) / 60).toFixed(1)} min`;
        const s = el.querySelector('#bsb-status');
        if (s) s.textContent = S.status;
        const at = sweepProgress({ step: st.step, grid, total });
        if (at.index !== stepIndex) { stepIndex = at.index; stepT0 = now; }
        const p = sweepProgress({ step: st.step, grid, total, ms: now - t0, stepMs: now - stepT0 });
        S.progress = Math.max(S.progress, p.value);
        const bar = el.querySelector('#bsb-bar');
        if (bar) {
          bar.setAttribute('aria-valuenow', pct());
          bar.firstElementChild.style.width = `${pct()}%`;
        }
        return;
      }
      clearInterval(S.poll); S.poll = null; S.running = false;
      if (st.error && st.name === name) S.error = st.error;
      try {
        const rep = await api.reportsGet(name);
        if (rep.error) S.error = rep.error;
        if (rep.flops?.length) S.rep = rep;
        else if (!S.error) S.error = 'stopped before the sweep finished';
      } catch (e) { S.error = S.error || e.message; }
      if (S.key !== S.asked) ctx.toast(`${name}: ${S.error || 'done'}`, !!S.error);
      render();
    }, 2000);
  }

  return { update };
}
