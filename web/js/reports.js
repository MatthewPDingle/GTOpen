// FLOP REPORTS — solve the current SETUP spot across a canonical flop
// subset and study aggregate strategy/EV/EQ/EQR by texture, GTO-style.
//
// Reports made since the line summaries shipped carry, per board, a summary
// of EVERY recorded node (flop nodes all, turn nodes all, river nodes to the
// first response; turn/river nodes pooled over the cards dealt). The action
// ribbon walks that tree exactly like Browse's: pick an action, the whole
// report re-aggregates at that node — plus a hand-category breakdown and
// texture/feature charts at every stop. Older reports (two fixed nodes)
// still open in the legacy OOP ROOT / IP VS CHECK view.
//
// Chart = one thin stacked frequency bar per flop (the app's semantic
// action colors, aggressive→passive fixed order), hover tooltips, click or
// ← → to inspect + open in Browse. Table + legend ship alongside (identity
// is never color-alone).

import { api, isThreeWay } from './api.js';
import { evMode, evTip, moneyText, NO_EQR } from './postflop_ev.js';
import { icmFingerprint } from './postflop_icm.js';
import { fmtNum, modelLabel, reportCardFacts, reportTimestamp } from './report_labels.js';
import { MADE_LABELS, MADE_ORDER, DRAW_LABELS, DRAW_ORDER, EQA_LABELS } from './classify.js';
import { writtenOver } from './file_name.js';
import { RANKS, cardsOf, texOf, TEX } from './textures.js';
import { positionLabel, SIDES, spotSeats } from './positions.js';
import { menusDiffer, seatMenus } from './seat_sizes.js';
import { allinThresholdPercent } from './threshold.js';
import { inShort } from './report_short.js';
import { prizeLabel, sideFingerprint } from './postflop_side_game.js';
import { spotLine, estimateLine, cardWarning, queueLine, timeLeft, canQueue } from './report_form.js';
import { poolTurns, turnsShort } from './report_turns.js';
import { poolWhy } from './report_why.js';
import { flopsCsv, classesCsv, combosCsv, aggregateCsv, csvName } from './report_csv.js';
import { GAINS, WHY_COLORS, gainsKey, keyHtml, partLabel, betType, typeLabel } from './why.js';
import { initBestSizeView, typedSizes } from './best_size.js';
import { cardHtml, cardsHtml } from './cards.js';
import { initStreetReports, tagsHtml } from './street_report_view.js';

const EQA_ORDER = Object.keys(EQA_LABELS);

// The standard report bet-size menu: aggregated reports are only comparable
// across spots when every report shares one menu. Overrides SETUP's sizes
// when the box is ticked. Sized to keep a 100bb wide-range single-raised
// pot inside a 24 GB GPU (~1.9M nodes): two flop sizes, one turn, one
// river (the all-in threshold turns big river bets into jams), 60% raises.
export const STANDARD_SIZES = {
  oop: [{ bet: '33 75', raise: '60', donk: '' }, { bet: '75', raise: '60', donk: '' }, { bet: '75', raise: '60', donk: '' }],
  ip: [{ bet: '33 75', raise: '60', donk: '' }, { bet: '75', raise: '60', donk: '' }, { bet: '75', raise: '60', donk: '' }],
  max_raises: 3,
};

/** What a flop report leaves out with three players. */
const TWO_ONLY = 'for two players only for now';

export function initReports({ els, toast, onError, currentSpot, villains, openInBrowse, openLine }) {
  /** A failed request or report action: the app's persistent error surface,
   *  with a retry where one makes sense. Input prompts stay toasts. */
  const fail = (e, retry = null) =>
    onError ? onError(e, retry) : toast(e instanceof Error ? e.message : String(e), true);
  /** The same for a report that cannot be read. It may have been deleted in
   *  another window: the library lets go of it. */
  const failRead = (e, retry) => { fail(e, retry); void refreshLibrary(); };
  const S = {
    report: null,      // loaded report json
    mode: 'legacy',    // 'lines' when the report carries per-node summaries
    line: '',          // lines mode: current node key ("" = flop root)
    lineData: null,    // lines mode: {history, rows} for S.line
    rows: [],          // lines mode: normalized per-flop rows at S.line
    sort: { key: 'rank', dir: -1 },
    textureSort: { key: 'name', dir: -1 },
    handSort: { key: 'class', dir: -1 },
    tex: 'all',
    node: 'root',      // legacy: 'root' (OOP first decision) | 'vs_check' (IP reply)
    catDim: 'made',    // category panel: made | draw | eqa
    catPlayer: null,   // category panel: 0 | 1 | null (= the actor)
    selected: null,    // board string
    polling: null,
    running: null,     // the live /api/reports/status while a run writes a file
    lineSeq: 0,        // stale-response guard for line fetches
    loadSeq: 0,
    loadingName: null,
    ribbonKey: null,   // last line the ribbon scrolled to
    display: 'chart',
    grouping: 'flops',
    // side-by-side comparison with a second report (lines mode, both):
    // {name, report, cache: Map(line key -> lines payload), key, rows,
    //  matched (B's line found by sizing rather than label), error}
    cmp: null,
    cmpSeq: 0,
    cmpSort: { key: 'adbet', dir: 1 },
  };

  /** What to call player p (0 acts first) of the open report: its seat name
   *  (BB, BTN) when the report's spot knows the two seats, else OOP / IP. */
  const posName = p => positionLabel(spotSeats(S.report?.spot), p);
  /** A three-player report (`kind` in its file): a number per seat, and no
   *  number for a seat that has folded (`out`). */
  const isThree = rep => rep?.kind === 'three';
  const three = () => isThree(S.report);
  const seats = () => three() ? [0, 1, 2] : [0, 1];
  const evText = (pl, digits = 2) => pl.out ? '—' : pl.ev.toFixed(digits);
  // a report keeps no equity where a card is still to come, nor deep in the turn and river
  const noEq = pl => pl.out || pl.hasEq === false;
  const eqText = (pl, unit = '%') => noEq(pl) ? '—' : (100 * pl.eq).toFixed(1) + unit;
  const eqrText = pl => noEq(pl) || pl.eqr == null ? '—' : `${(100 * pl.eqr).toFixed(0)}%`;

  // size-sweep reports open in their own Best size view
  const bestSize = initBestSizeView(document.getElementById('rep-sweep-viewer'), {
    toast,
    openInBrowse: (spot, board) => openInBrowse(spot, board, []),
    openVariant: async (name, board) => {
      await loadReport(name);
      if (board && S.report?.name === name) { S.selected = board; render(); }
    },
  });
  // turn and river reports (built from the solve open in Browse, kept in
  // this browser) open in their own view too
  const street = initStreetReports(document.getElementById('rep-street-viewer'), {
    toast,
    onChange: () => { renderLibrary(); paintEmptyState(); },
    openInBrowse: path => openLine?.(path),
    openReport: name => loadReport(name),
    refreshReports: () => refreshLibrary(),
  });
  /** Leave the flop report or sweep that is open, for a turn or river report. */
  function leaveOthers() {
    ++S.loadSeq; ++S.lineSeq;
    S.loadingName = null;
    if (S.cmp) { ++S.cmpSeq; S.cmp = null; }
    S.report = null; S.selected = null; S.rows = []; S.lineData = null;
    render();
    bestSize.render(null);
  }
  async function openStreet(name) {
    leaveOthers();
    if (await street.open(name)) store(LAST_KEY, name);
    renderLibrary();
    paintEmptyState();
  }
  /** Browse's TURN REPORT / RIVER REPORT button: build it from the open solve.
   *  `unsolved`: the locks were changed after it. */
  async function buildStreetReport(path, unsolved = false) {
    leaveOthers();
    const building = street.build({ path, unsolved });
    paintEmptyState();
    await building;
    if (street.name) store(LAST_KEY, street.name);
    renderLibrary();
    paintEmptyState();
  }
  const sweepToggle = document.getElementById('rep-sweep');
  sweepToggle?.addEventListener('change', () =>
    document.getElementById('rep-sweep-opts').classList.toggle('hidden', !sweepToggle.checked));

  // ---------------------------------------------------------- helpers ----

  // escape user-supplied text before interpolating into innerHTML/attributes
  const esc = s => String(s).replace(/[&<>"']/g, c =>
    ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  const activeSort = () => S.display === 'textures' ? S.textureSort : S.display === 'hands' ? S.handSort
    : S.display === 'compare' ? S.cmpSort : S.sort;
  function unavailableSort(key) {
    const a = evMode(S.report?.spot);
    const b = S.display === 'compare' && S.cmp?.report ? evMode(S.cmp.report.spot) : a;
    if (/^d?eqr/.test(key) && (a || b)) return NO_EQR;
    if (key.startsWith('dev') && a !== b) return 'These reports measure EV differently, so the EV difference is unavailable.';
    return '';
  }
  const bySeat = () => ['ev|EV', 'eq|equity', 'eqr|EQR'].flatMap(o => {
    const [key, label] = o.split('|');
    return seats().map(p => `${key}${p}|${posName(p)} ${label}`);
  });
  const sortOptions = () => (three() && S.display !== 'hands' ? (S.display === 'compare'
    ? ['adbet|Largest bet / raise change', 'dbet|Bet / raise change', ...seats().map(p => `dev${p}|${posName(p)} EV change`), 'rank|Board rank']
    : S.display === 'textures' ? ['name|Texture', 'count|Flops', 'bet|Bet / raise %', ...bySeat()]
    : ['rank|Board rank', 'bet|Bet / raise %', ...bySeat()])
    : S.display === 'compare'
    ? ['adbet|Largest bet / raise change', 'dbet|Bet / raise change', `dev0|${posName(0)} EV change`, `deqr0|${posName(0)} EQR change`, 'rank|Board rank']
    : S.display === 'textures'
    ? ['name|Texture', 'count|Flops', 'bet|Bet / raise %', `ev0|${posName(0)} EV`, `ev1|${posName(1)} EV`, `eq0|${posName(0)} equity`, `eqr0|${posName(0)} EQR`]
    : S.display === 'hands'
      ? ['class|Hand class', 'share|Range share', 'ev|EV', 'eq|Equity']
      : ['rank|Board rank', 'bet|Bet / raise %', `ev0|${posName(0)} EV`, `ev1|${posName(1)} EV`, `eq0|${posName(0)} equity`, `eq1|${posName(1)} equity`, `eqr0|${posName(0)} EQR`, `eqr1|${posName(1)} EQR`]).filter(x => !unavailableSort(x.split('|')[0]));
  function changeSort(key) {
    const sort = activeSort();
    sort.dir = sort.key === key ? -sort.dir : ['name', 'rank', 'class'].includes(key) ? -1 : 1;
    sort.key = key;
    render();
  }
  function sortHeading(key, label, cls, style = '') {
    const unavailable = unavailableSort(key);
    if (unavailable) return `<span class="${cls}" data-tip="${unavailable}">${label}</span>`;
    const sort = activeSort(), selected = sort.key === key;
    const hint = key === 'bet' ? 'Sort by total bet and raise frequency' : `Sort by ${label}`;
    return `<button type="button" class="rep-column ${cls}${selected ? ' sorted' : ''}" data-sort="${key}" style="${style}" aria-label="${hint}${selected ? (sort.dir === -1 ? ', ascending' : ', descending') : ''}" data-tip="${hint}">${label}<span class="rep-sort-arrow" aria-hidden="true">${selected ? (sort.dir === -1 ? '↑' : '↓') : '↕'}</span></button>`;
  }
  function bindSortHeaders(el) {
    el.querySelectorAll('[data-sort]').forEach(b => b.addEventListener('click', () => changeSort(b.dataset.sort)));
  }

  // action colors: the app's semantic palette (fold blue, check/call green,
  // bets by size in reds, jam purple) — same mapping as every other view
  function actionColor(kind, label, idx, n) {
    if (kind === 'fold') return '#4a78c9';
    if (kind === 'check' || kind === 'call') return '#5ca65f';
    if (/All-in/i.test(label)) return '#7d3ca3';
    const reds = ['#e8484d', '#c73e55', '#a4335f'];
    return reds[Math.min(idx, reds.length - 1)];
  }
  function stratColors(strat) {
    // strat.kinds/labels; index bets by their order among aggressive acts
    let bi = 0;
    return strat.kinds.map((k, i) => {
      const c = actionColor(k, strat.actions[i], bi, strat.kinds.length);
      if (k === 'bet' || k === 'raise') bi++;
      return c;
    });
  }
  // horizontal bars read biggest-action-first (jam / largest raise on the
  // left, fold on the right); the engine lists actions passive-first
  const revIdx = n => Array.from({ length: n }, (_, i) => n - 1 - i);
  const stratOf = row => row.group || S.mode === 'lines'
    ? row.strat
    : (S.node === 'root' ? row.root : row.vs_check) || null;
  // pooling weights: flop iso-weight, times the pair mass at this node in
  // lines mode (a node reached by 2% of pairs must not count like the root)
  const wFreq = row => (row.weight || 1) * (S.mode === 'lines' && row.strat ? row.strat.w : 1);
  const wPlayer = (row, p) => (row.weight || 1) * (S.mode === 'lines' ? (row.players[p].w || 0) : 1);
  const aggrPct = row => {
    const st = stratOf(row);
    if (!st) return 0;
    return st.freqs.reduce((s, f, i) =>
      s + ((st.kinds[i] === 'bet' || st.kinds[i] === 'raise') ? f : 0), 0);
  };
  const metric = (row, key) => {
    const P = row.players;
    switch (key) {
      case 'bet': return aggrPct(row);
      default: {
        const [, what, p] = /^(ev|eq|eqr)(\d)$/.exec(key) || [];
        if (what) return P[p]?.[what] ?? 0;   // a two-player report has no seat 2
        if (row.group) return row.rank;
        const rs = cardsOf(row.board).map(c => RANKS.indexOf(c[0]));
        return rs[0] * 169 + rs[1] * 13 + rs[2];
      }
    }
  };

  function allRows() {
    if (!S.report) return [];
    if (S.mode === 'lines') return S.rows;
    if (!evMode(S.report.spot)) return S.report.flops;
    // Legacy reports may have recorded the old chip ratio.
    return S.report.flops.map(r => ({ ...r, players: r.players.map(p => ({ ...p, eqr: null })) }));
  }
  function visibleRows() {
    const rows = allRows().filter(r => texOf(r.board)[S.tex]);
    const { key, dir } = S.sort;
    return rows.slice().sort((a, b) => dir * (metric(b, key) - metric(a, key)));
  }

  function displayRows(rows) {
    if (S.grouping !== 'high') return rows;
    const groups = Array.from(RANKS, (rank, index) => {
      const members = rows.filter(r => texOf(r.board)._rs[0] === index);
      return members.length ? {
        ...aggregate(members), group: true, rank: index,
        board: `high:${rank}`, label: `${rank}-high`,
      } : null;
    }).filter(Boolean);
    const { key, dir } = S.sort;
    return groups.sort((a, b) => dir * (metric(b, key) - metric(a, key)));
  }

  // weighted aggregate of a row set: strategy freqs + per-player ev/eq/eqr
  function aggregate(rows) {
    const st0 = rows.map(stratOf).find(x => x);
    const na = st0 ? st0.freqs.length : 0;
    const sums = new Array(na).fill(0);
    let fw = 0;
    const P = (rows[0]?.players || seats()).map(() => ({ ev: 0, eq: 0, eqr: 0, w: 0, wr: 0 }));
    for (const r of rows) {
      const st = stratOf(r);
      if (st) {
        const w = wFreq(r);
        fw += w;
        for (let a = 0; a < na; a++) sums[a] += (st.freqs[a] || 0) * w;
      }
      for (let p = 0; p < P.length; p++) {
        const w = wPlayer(r, p);
        P[p].w += w;
        P[p].ev += r.players[p].ev * w;
        P[p].eq += r.players[p].eq * w;
        // one of three can be without any equity on some flops: the others count
        if (r.players[p].eqr == null && w > 0) P[p].eqr = three() ? P[p].eqr : null;
        else if (P[p].eqr != null && w > 0) { P[p].eqr += r.players[p].eqr * w; P[p].wr += w; }
      }
    }
    return {
      strat: st0 ? { ...st0, freqs: sums.map(s => fw > 0 ? s / fw : 0) } : null,
      players: P.map((p, i) => ({ out: rows.length > 0 && rows.every(r => r.players[i].out), hasEq: rows.some(r => r.players[i].hasEq !== false), w: p.w,
        ev: p.w > 0 ? p.ev / p.w : 0, eq: p.w > 0 ? p.eq / p.w : 0,
        eqr: p.eqr != null && p.wr > 0 ? p.eqr / p.wr : null })),
      n: rows.length,
    };
  }

  // ---------------------------------------------------------- library ----

  /** The report opened last, opened again when the page is loaded. */
  const LAST_KEY = 'gtopen.reports.last';

  let libraryNames = [];
  let libraryData = [];
  let libraryError = false;
  const deletingReports = new Set();
  document.getElementById('rep-search').addEventListener('input', renderLibrary);
  // the library panel can be put away to give a report the full width
  {
    const layout = document.querySelector('.reports-layout'), KEY = 'gtopen.reports.sideHidden';
    const setSide = hidden => {
      layout.classList.toggle('side-hidden', hidden);
      try { localStorage.setItem(KEY, hidden ? '1' : ''); } catch { /* private window */ }
      window.dispatchEvent(new Event('resize')); // the open report's chart fits the new width
    };
    let was = ''; try { was = localStorage.getItem(KEY) || ''; } catch { /* private window */ }
    layout.classList.toggle('side-hidden', was === '1');
    document.getElementById('rep-side-hide').addEventListener('click', () => setSide(true));
    document.getElementById('rep-side-show').addEventListener('click', () => setSide(false));
  }

  const metaOf = name => libraryData.find(r => r.name === name) || null;
  /** A report's display title, from the list endpoint's normalized summary. */
  const titleOf = name => metaOf(name)?.summary?.title || String(name ?? '');
  const summaryOf = report => report?.summary || {};
  /** A sweep's size variants share one title; the swept size tells them apart. */
  const cardLabel = report => {
    const summary = summaryOf(report);
    const size = summary.size;
    return `${summary.title || report.name || ''}${size != null ? ` · ${fmtNum(size)}%` : ''}`;
  };
  /** A card label for a run named only in the status payload. */
  const runLabel = name => metaOf(name) ? cardLabel(metaOf(name)) : String(name ?? '');

  /** No library, no selection and a failed refresh are different states; the
   *  error never borrows the empty-state copy. */
  let emptyStateKey = null;
  function paintEmptyState() {
    const el = document.getElementById('rep-empty-state');
    if (!el) return;
    const open = !!(S.report || bestSize.name || street.name || street.busy);
    const key = [open, libraryError, S.loadingName, open ? '' : titleOf(S.loadingName), libraryData.length].join('|');
    if (key === emptyStateKey) return;
    emptyStateKey = key;
    el.classList.toggle('hidden', open);
    if (open) return;
    if (libraryError) {
      el.innerHTML = `<h1>Postflop reports</h1><p>Couldn't refresh the library — <button type="button" class="btn ghost xs" id="rep-empty-retry">retry</button></p>`;
      el.querySelector('#rep-empty-retry').addEventListener('click', refreshLibrary);
    } else if (S.loadingName) {
      el.innerHTML = `<h1>Postflop reports</h1><p>Loading ${esc(titleOf(S.loadingName))}…</p>`;
    } else if (!libraryData.length) {
      el.innerHTML = `<h1>Postflop reports</h1><p>No reports yet. Create one under New report.</p>`;
    } else {
      el.innerHTML = `<h1>Postflop reports</h1><p>Select a report from the library.</p>`;
    }
  }

  async function refreshLibrary() {
    try {
      const list = await api.reportsList();
      libraryData = list;
      libraryNames = list.map(r => r.name);
      libraryError = false;
    } catch {
      libraryError = true;   // keep the stale list; the retry line names the failure
    }
    renderLibrary();
    paintEmptyState();
  }

  /** A report that is being written is running, never merely partial. */
  function reportState(r) {
    const live = S.running?.name === r.name ? S.running : null;
    const size = summaryOf(r).size;
    const n = r.n_flops ?? 0;
    return [
      live ? `running · ${live.done}/${live.total}` : `${n} flop${n === 1 ? '' : 's'} · ${r.complete ? 'Complete' : 'Partial'}`,
      r.kind === 'sweep' ? 'best size' : size != null ? `size ${fmtNum(size)}%` : r.lines ? '' : 'old format',
    ].filter(Boolean).join(' · ');
  }
  /** Re-label cards only: a poll tick must not rebuild the list under the user. */
  function paintRunning() {
    els.library.querySelectorAll('[data-name]').forEach(row => {
      const report = libraryData.find(r => r.name === row.dataset.name);
      const state = row.querySelector('.report-state');
      if (report && state) state.textContent = reportState(report);
    });
  }

  function renderLibrary() {
    const query = document.getElementById('rep-search').value.trim().toLowerCase();
    const list = libraryData.filter(r => {
      const facts = reportCardFacts(summaryOf(r));
      return `${r.name} ${summaryOf(r).title || ''} ${r.villain || ''} ${reportTimestamp(r.created)} ${facts.context}`
        .toLowerCase().includes(query);
    });
    const streets = street.list().filter(m => `${m.title} ${m.street} cards turn river ${(m.tags || []).map(t => t.word).join(' ')}`.toLowerCase().includes(query));
    document.getElementById('rep-library-count').textContent = `${list.length + streets.length}`;
    els.library.innerHTML = '';
    for (const m of streets) {
      const entry = document.createElement('div');
      entry.className = 'report-entry';
      const row = document.createElement('button');
      row.type = 'button';
      const isOpen = street.name === m.name;
      row.className = 'report-item' + (isOpen ? ' active' : '');
      row.setAttribute('aria-pressed', String(isOpen));
      row.dataset.tip = `A ${m.street} report: one decision on every ${m.street} card, read from the solve that was open in Browse. Kept in this browser.`;
      const seats = m.positions?.length === 3 ? m.positions.join(' · ') : [positionLabel(m.positions, 1), positionLabel(m.positions, 0)].join(' vs ');
      row.innerHTML = `<b>${m.board.map(cardHtml).join(' ')} · ${esc(m.street)} cards</b><span class="report-context"><i class="sr-badge">${esc(m.street.toUpperCase())}</i>${esc(seats)}${m.pot ? ` · pot ${esc(m.pot)}` : ''} · ${m.cards} cards${tagsHtml(m.tags)}</span>` +
        `<span class="report-stamp">${esc(reportTimestamp(m.created / 1000))}</span><span class="report-state">from the open solve</span>`;
      row.addEventListener('click', () => openStreet(m.name));
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'report-delete';
      remove.setAttribute('aria-label', `Delete report: ${m.title}`);
      remove.dataset.tip = 'Delete report';
      remove.innerHTML = '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 10v8M14 10v8"/></svg>';
      remove.addEventListener('click', () => { if (confirm(`Delete “${m.title}”?\n\nIt can be built again from the solve in Browse.`)) street.remove(m.name); });
      entry.append(row, remove);
      els.library.appendChild(entry);
    }
    if (libraryError) {
      const warn = document.createElement('div');
      warn.className = 'dim rep-empty';
      warn.innerHTML = `Couldn't refresh the library · <button type="button" class="btn ghost xs">retry</button>`;
      warn.querySelector('button').addEventListener('click', refreshLibrary);
      els.library.append(warn);
    }
    if (!list.length) {
      if (!libraryError && !streets.length) {
        els.library.insertAdjacentHTML('beforeend',
          `<div class="dim rep-empty">${query ? 'No matching reports.' : 'No reports yet. Create one under New report.'}</div>`);
      }
      return;
    }
    // a sweep's per-size reports sit right under their sweep, indented
    const sizeOf = r => summaryOf(r).size ?? 0;
    const parents = new Set(list.filter(r => r.kind === 'sweep').map(r => r.name));
    const ordered = [];
    for (const r of list) {
      if (r.sweep_parent && parents.has(r.sweep_parent)) continue;
      ordered.push(r);
      if (r.kind === 'sweep')
        ordered.push(...list.filter(v => v.sweep_parent === r.name).sort((a, b) => sizeOf(a) - sizeOf(b)));
    }
    for (const r of ordered) {
      const entry = document.createElement('div');
      entry.className = 'report-entry' + (r.sweep_parent && parents.has(r.sweep_parent) ? ' report-variant' : '');
      const row = document.createElement('button');
      row.type = 'button';
      const isOpen = S.report?.name === r.name || bestSize.name === r.name;
      row.className = 'report-item' + (isOpen ? ' active' : '');
      row.setAttribute('aria-pressed', String(isOpen));
      const facts = reportCardFacts(summaryOf(r));
      if (facts.detail) row.dataset.tip = facts.detail;
      const kind = isThree(r) ? '<i class="sr-badge">3 PLAYERS</i>' : '';
      const title = summaryOf(r).title || r.name;
      row.dataset.name = r.name;
      row.innerHTML = `<b>${cardsHtml(title)}</b>` +
        `<span class="report-context">${kind}${esc([facts.context, modelLabel(r.villain)].filter(Boolean).join(' · '))}</span>` +
        `<span class="report-stamp">${esc(reportTimestamp(r.created))}</span>` +
        `<span class="report-state">${esc(reportState(r))}</span>`;
      row.addEventListener('click', () => loadReport(r.name));
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'report-delete';
      remove.disabled = deletingReports.has(r.name);
      remove.setAttribute('aria-label', `Delete report: ${title} · ${reportTimestamp(r.created)}`);
      remove.dataset.tip = remove.disabled ? 'Deleting report…' : 'Delete report';
      remove.innerHTML = remove.disabled ? '…' : '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 10v8M14 10v8"/></svg>';
      remove.addEventListener('click', () => deleteReport(r));
      entry.append(row, remove);
      els.library.appendChild(entry);
    }
  }

  async function deleteReport(report) {
    const name = report.name;
    if (deletingReports.has(name)) return;
    const title = titleOf(name);
    const facts = reportCardFacts(summaryOf(report));
    const sizes = report.kind === 'sweep'
      ? libraryData.filter(r => r.sweep_parent === name).length : 0;
    const what = report.kind === 'sweep'
      ? `Permanently deletes the sweep${sizes ? ` and its ${sizes} size report${sizes === 1 ? '' : 's'}` : ''}.`
      : 'Permanently deletes the report and its board summaries.';
    if (!confirm(`Delete “${title}”?\n${[facts.context, modelLabel(report.villain), reportTimestamp(report.created)].filter(Boolean).join(' · ')}\n\n${what}`)) return;
    deletingReports.add(name);
    renderLibrary();
    try {
      const status = await api.reportsStatus();
      if (status.running && sanitizeReportName(status.name) === sanitizeReportName(name))
        throw new Error('This report is still running — stop it before deleting.');
      await api.reportsDelete(name);
      if (S.loadingName === name) { ++S.loadSeq; S.loadingName = null; }
      if (S.report?.name === name) {
        ++S.lineSeq;
        S.report = null; S.selected = null; S.rows = []; S.lineData = null;
        render();
      }
      if (S.cmp?.name === name) { ++S.cmpSeq; S.cmp = null; render(); }
      if (bestSize.name === name) {
        bestSize.render(null);
        paintEmptyState();
      }
      if (report.kind === 'sweep' && S.report && libraryData.some(r => r.name === S.report.name && r.sweep_parent === name)) {
        ++S.lineSeq;
        S.report = null; S.selected = null; S.rows = []; S.lineData = null;
        render();
      }
      libraryData = libraryData.filter(r => r.name !== name);
      libraryNames = libraryNames.filter(n => n !== name);
      renderLibrary();
      toast(`Deleted “${title}”${sizes ? ` and ${sizes} size reports` : ''}`);
      await refreshLibrary();
    } catch (e) { fail(e); }
    finally { deletingReports.delete(name); renderLibrary(); }
  }

  async function loadReport(name) {
    const seq = ++S.loadSeq;
    S.loadingName = name;
    street.close();
    paintEmptyState();
    try {
      const rep = await api.reportsGet(name);
      if (seq !== S.loadSeq) return;
      if (rep.kind === 'sweep') {
        ++S.lineSeq;
        if (S.cmp) { ++S.cmpSeq; S.cmp = null; }
        S.report = null; S.selected = null; S.rows = []; S.lineData = null;
        render();
        bestSize.render(rep);
        store(LAST_KEY, name);
        paintEmptyState();
        renderLibrary();
        return;
      }
      bestSize.render(null);
      S.report = rep;
      renderLibrary();
      S.selected = null;
      S.mode = rep.lines ? 'lines' : 'legacy';
      S.line = '';
      S.lineData = null;
      S.rows = [];
      // the report compared with the last one stays, unless it is this one or of other players
      if (S.cmp && (S.cmp.name === name || S.mode !== 'lines' || isThree(S.cmp.report) !== three())) { ++S.cmpSeq; S.cmp = null; }
      // no flop finished yet: there is nothing to read at any point of the hand
      if (S.mode === 'lines' && rep.flops.length) await loadLine('');
      if (S.cmp) await loadCompareLine();
      if (seq !== S.loadSeq) return;
      store(LAST_KEY, name);
      render();
    } catch (e) { if (seq === S.loadSeq) failRead(e, () => loadReport(name)); }
    finally {
      if (seq === S.loadSeq) { S.loadingName = null; paintEmptyState(); }
    }
  }

  /** The open report is the one being written: read it again where it is
   *  being read (same point of the hand, same view), so it fills in as flops
   *  finish. Quiet: a failed refresh leaves what is on screen. */
  async function refreshRunning() {
    const name = S.report?.name;
    if (!name || S.loadingName) return;
    const seq = S.loadSeq;
    try {
      const rep = await api.reportsGet(name);
      if (seq !== S.loadSeq || S.report?.name !== name || rep.kind === 'sweep') return;
      const wasEmpty = !S.lineData;
      S.report = rep;
      S.mode = rep.lines ? 'lines' : 'legacy';
      if (S.mode === 'lines' && rep.flops.length) await loadLine(wasEmpty ? '' : S.line);
      if (seq !== S.loadSeq || S.report?.name !== name) return;
      render();
    } catch { /* the next tick tries again */ }
  }

  /** Fetch one node of the current report (lines mode) and normalize its
   *  per-flop rows into the shape the strip/table/aggregates render. */
  async function loadLine(key) {
    const seq = ++S.lineSeq;
    const data = await api.reportsLines(S.report.name, key);
    if (seq !== S.lineSeq) return; // superseded by a later click
    S.line = key;
    S.lineData = data;
    S.rows = normalizeRows(data, S.report.spot);
    if (S.selected && !S.rows.some(r => r.board === S.selected)) S.selected = null;
  }

  /** Per-flop rows of a lines payload in the shape every view renders. */
  function normalizeRows(data, spot) {
    const mode = evMode(spot);
    return data.rows.map(r => {
      const s = r.s;
      const players = (s.players?.length ? s.players : seats()).map((_, p) => {
        const ps = (s.players || [])[p] || { w: 0, ev: 0 };
        return { ev: ps.ev, eq: ps.eq ?? 0, eqr: mode ? null : ps.eqr ?? (three() ? null : 0), w: ps.w,
          out: !!ps.out, cats: ps.cats || null, hasEq: ps.eq != null, hasEqr: ps.eqr != null };
      });
      const strat = s.kind === 'action' ? {
        actor: s.actor, actions: s.actions, kinds: s.kinds, freqs: s.freqs,
        w: players[s.actor].w,
      } : null;
      return { board: r.board, weight: r.weight, rootW: r.root_w, exploit_pct: r.exploit_pct, players, strat, kind: s.kind, pot: s.pot, street: s.street,
        turns: s.turns || null, why: s.why || null };
    });
  }

  async function setLine(key) {
    try {
      await loadLine(key);
      if (S.cmp) await loadCompareLine();
      render();
    } catch (e) { failRead(e, () => setLine(key)); }
  }

  // ------------------------------------------------------- comparison ----

  /** Pick (or clear, name = '') the report compared with the open one. */
  async function setCompare(name) {
    const seq = ++S.cmpSeq;
    if (!name) { S.cmp = null; render(); return; }
    try {
      const report = await api.reportsGet(name);
      if (seq !== S.cmpSeq) return;
      if (!report.lines) throw new Error('That report predates line summaries — re-run it to compare');
      if (isThree(report) !== three()) throw new Error('A two-player and a three-player report cannot be compared');
      S.cmp = { name, report, cache: new Map(), key: null, rows: [], matched: false, error: null };
      await loadCompareLine();
      if (seq === S.cmpSeq) render();
    } catch (e) {
      if (seq === S.cmpSeq) { S.cmp = null; failRead(e, () => setCompare(name)); render(); }
    }
  }

  /** A ⇄ B: read the compared report as A and the open one as B, keeping the
   *  decision the comparison is reading. `c.key` is already in B's action
   *  space (loadCompareLine built it from B's indices), so it survives the
   *  swap; S.line holds A's indices and would land on a different action. */
  async function swapCompare() {
    const c = S.cmp;
    if (!c || !S.report) return;
    const aName = S.report.name, bName = c.name, line = c.key ?? '';
    await loadReport(bName);   // loadReport clears the comparison it replaces
    if (S.report?.name !== bName) return;
    if (line && S.mode === 'lines') {
      try { await loadLine(line); } catch { /* stay at the root when A lacks this line */ }
    }
    await setCompare(aName);
  }

  async function cmpFetch(key) {
    const c = S.cmp;
    if (!c.cache.has(key)) c.cache.set(key, await api.reportsLines(c.name, key));
    return c.cache.get(key);
  }

  // Bet / raise size as a fraction of the pot it goes into, read from the
  // engine's labels ("Bet 3.3 (33%)", "Raise 12", "All-in 40").
  function sizeOf(label, pot) {
    const amount = +(String(label).match(/[\d.]+/) || [NaN])[0];
    return pot > 0 ? amount / pot : NaN;
  }

  /** Index of B's action matching A's action k at the same decision: the
   *  same label, else the same kind at the nearest pot-relative size (within
   *  5% of the pot), all-in to all-in. -1 when B has no counterpart. */
  function matchAction(hA, k, hB) {
    const exact = hB.actions.indexOf(hA.actions[k]);
    if (exact >= 0) return exact;
    const kind = hA.kinds[k];
    const allIn = /^All-in/.test(hA.actions[k]);
    const candidates = hB.actions.map((label, j) => ({ label, j, kind: hB.kinds[j] }))
      .filter(c => c.kind === kind && /^All-in/.test(c.label) === allIn);
    if (kind === 'fold' || kind === 'check' || kind === 'call' || allIn) return candidates.length === 1 ? candidates[0].j : -1;
    const want = sizeOf(hA.actions[k], hA.pot);
    let best = -1, gap = 0.05;
    for (const c of candidates) {
      const d = Math.abs(sizeOf(c.label, hB.pot) - want);
      if (d <= gap) { best = c.j; gap = d; }
    }
    return best;
  }

  /** Follow the open report's line in the compared one, action by action,
   *  and load the compared report's rows there. */
  async function loadCompareLine() {
    const c = S.cmp;
    if (!c || !S.lineData) return;
    const seq = S.cmpSeq;
    const steps = S.line ? S.line.split(',') : [];
    const histA = S.lineData.history;
    const out = [];
    let matched = false, error = null;
    try {
      for (let d = 0; d < steps.length && !error; d++) {
        if (steps[d] === 'c') { out.push('c'); continue; }
        const k = +steps[d].slice(1);
        const hA = histA[d];
        const dataB = await cmpFetch(out.join(','));
        const hB = dataB.history[dataB.history.length - 1];
        if (hB.kind !== 'action' || hB.actor !== hA.actor) {
          error = `the compared report has no ${posName(hA.actor)} decision at this point`;
          break;
        }
        const j = matchAction(hA, k, hB);
        if (j < 0) { error = `the compared report has no “${hA.actions[k]}” here (${hB.actions.join(' / ')})`; break; }
        if (hB.actions[j] !== hA.actions[k]) matched = true;
        out.push(`a${j}`);
      }
      const key = out.join(',');
      const data = error ? null : await cmpFetch(key);
      if (seq !== S.cmpSeq || c !== S.cmp) return;
      Object.assign(c, { key: error ? null : key, matched, error, rows: data ? normalizeRows(data, c.report.spot) : [], lineData: data });
    } catch (e) {
      if (seq !== S.cmpSeq || c !== S.cmp) return;
      Object.assign(c, { key: null, matched, error: e.message, rows: [], lineData: null });
    }
  }

  // ------------------------------------------------------------- run ----

  // 'vs modeled villain' only works with a same-session Preflop Lab export
  // (context is lost on reload) — disable the box instead of silently
  // dropping the villain from the run.
  const villainRow = els.vsVillain.closest('label') || els.vsVillain.parentElement;
  const villainTip = villainRow ? villainRow.dataset.tip : '';
  const trustRow = document.getElementById('rep-villain-trust-row');
  const trustInput = document.getElementById('rep-villain-trust');
  const trustTip = trustRow ? trustRow.dataset.tip : '';
  const NO_VILLAIN = 'No player model in this session. Send a spot from the PREFLOP LAB with a modeled seat first.';
  function updateVillainGate() {
    const threeSpot = isThreeWay(currentSpot({ quiet: true }));
    const has = !!villains() && !threeSpot;
    const none = threeSpot ? `Player models in reports are ${TWO_ONLY}.` : NO_VILLAIN;
    els.vsVillain.disabled = !has;
    if (!has) els.vsVillain.checked = false;
    if (villainRow) {
      villainRow.classList.toggle('dim', !has);
      villainRow.dataset.tip = has ? villainTip : none;
    }
    // the trust dial is only a decision while the run uses a villain
    if (trustRow) {
      trustRow.classList.toggle('hidden', !els.vsVillain.checked);
      trustRow.classList.toggle('dim', !has);
      trustRow.dataset.tip = has ? trustTip : none;
    }
    if (trustInput) trustInput.disabled = !has;
  }
  els.vsVillain.addEventListener('change', updateVillainGate);

  // STOP sits inside the collapsible "New report" panel while the progress
  // line is outside it: move the control beside the run it stops.
  {
    const runState = document.createElement('div');
    runState.id = 'rep-run-state';
    runState.style.cssText = 'display:flex;align-items:center;gap:8px;margin-top:6px';
    els.progress.parentNode.insertBefore(runState, els.progress);
    runState.append(els.stop, els.progress);
    els.progress.style.marginTop = '0';
  }

  // A toast that carries its own action; api.js's toast is text-only.
  let actionToastTimer = null;
  function toastAction(msg, label, action) {
    const el = document.getElementById('toast');
    if (!el) return;
    clearTimeout(actionToastTimer);
    const wrap = document.createElement('span');
    wrap.style.cssText = 'display:inline-flex;align-items:center;gap:10px';
    const text = document.createElement('span');
    text.textContent = msg;
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'btn ghost xs';
    button.textContent = label;
    button.addEventListener('click', () => {
      el.className = '';
      el.textContent = '';
      action();
    });
    wrap.append(text, button);
    el.textContent = '';
    el.append(wrap);
    el.className = 'show';
    actionToastTimer = setTimeout(() => {
      if (!wrap.isConnected) return;   // a later toast replaced this one
      el.className = '';
      el.textContent = '';
    }, 8000);
  }

  // The server strips filename-hostile characters before writing (main.rs
  // report_path keeps letters/digits, space, - and _, then trims), so the
  // overwrite check must compare the REAL on-disk name: 'f/o/o' writes
  // foo.json over an existing 'foo'. The stored report JSON keeps whatever
  // name was submitted (older reports may carry raw names), so sanitize BOTH
  // sides of the comparison. Replicated here; the server stays authoritative.
  const sanitizeReportName = s => String(s).replace(/[^\p{L}\p{N} _-]/gu, '').trim();

  /** The run request the form describes now. `quiet` (the spot line and the
   *  time estimate) never complains: it returns null where a click would. */
  function formBody({ quiet = false } = {}) {
    const say = msg => { if (!quiet) toast(msg, true); return null; };
    const spot = currentSpot({ quiet });
    if (!spot) return say('set up a spot in SETUP first (ranges, sizes and any flop)');
    if (isThreeWay(spot)) {
      return {
        name: '', three: spot,   // its own sizes: see showForm
        flops: +els.flops.value, max_iterations: 600, target: 0.35,
      };
    }
    if (els.stdSizes && els.stdSizes.checked) {
      spot.oop = STANDARD_SIZES.oop.map(s => ({ ...s }));
      spot.ip = STANDARD_SIZES.ip.map(s => ({ ...s }));
      spot.max_raises = STANDARD_SIZES.max_raises;
    }
    const body = {
      name: '', spot,
      flops: +els.flops.value,
      max_iterations: 600,
      target: 0.35,
    };
    if (sweepToggle?.checked) {
      const { sizes, odd } = typedSizes(document.getElementById('rep-sweep-sizes').value);
      if (!sizes.length) return say(`find the best bet size: ${odd || 'give at least one size, % pot'}`);
      body.sweep = {
        player: +document.getElementById('rep-sweep-player').value,
        sizes,
        refine: +document.getElementById('rep-sweep-refine').value,
        keep_variants: document.getElementById('rep-sweep-keep').checked,
      };
    }
    // an older server refuses a field it does not know: the box only shows on a new one
    if (whyBox?.checked && !whyRow.classList.contains('hidden') && !body.sweep) body.why = true;
    if (els.vsVillain.checked) {
      const v = villains();
      if (!v) {
        updateVillainGate();
        return say('against a player model: this session has none. Send the spot from the PREFLOP LAB again or untick the box');
      }
      body.villain = v;
      const trust = Number(document.getElementById('rep-villain-trust')?.value ?? 100);
      if (!Number.isFinite(trust) || trust < 0 || trust > 100) {
        return say('trust the read: give a percent from 0 to 100');
      }
      if (trust < 100) {
        // the name labels the report's villain in the library and Compare
        body.villain = { ...v, name: `${v.name} · trust ${trust}%`, trust: trust / 100 };
      }
    }
    return body;
  }

  // "Explain the bets (WHY)" needs a server that knows it (level 14).
  const whyRow = document.getElementById('rep-why-row');
  const whyBox = document.getElementById('rep-why-on');
  const whyTip = whyRow?.dataset.tip || '';
  let stdWas = !!els.stdSizes?.checked;
  const stdTip = els.stdSizes?.closest('label').dataset.tip || '';
  const sweepTip = sweepToggle?.closest('label').dataset.tip || '';
  api.version().then(info => whyRow?.classList.toggle('hidden', !((info?.server_level ?? 0) >= 14))).catch(() => {});

  // The form says which spot it will run, how long that will likely take and
  // what of it does not fit on the graphics card.
  const spotEl = document.getElementById('rep-spot');
  const estimateEl = document.getElementById('rep-estimate');
  const cardEl = document.getElementById('rep-card-warn');
  const sweepPlayer = document.getElementById('rep-sweep-player');
  let estimateTimer = null, estimateSeq = 0;
  function showForm() {
    updateVillainGate();
    const spot = currentSpot({ quiet: true });
    const threeSpot = isThreeWay(spot);
    if (sweepToggle) {
      if (threeSpot && sweepToggle.checked) { sweepToggle.checked = false; sweepToggle.dispatchEvent(new Event('change')); }
      sweepToggle.disabled = threeSpot;
      const row = sweepToggle.closest('label');
      row.classList.toggle('dim', threeSpot);
      row.dataset.tip = threeSpot ? `Find the best bet size is ${TWO_ONLY}.` : sweepTip;
    }
    if (els.stdSizes) {
      // with three players the standard menu is a tree of 20 GB and more
      if (threeSpot !== els.stdSizes.disabled) {
        if (threeSpot) stdWas = els.stdSizes.checked;
        els.stdSizes.checked = !threeSpot && stdWas;   // back as it was with two
      }
      els.stdSizes.disabled = threeSpot;
      const row = els.stdSizes.closest('label');
      row.classList.toggle('dim', threeSpot);
      row.dataset.tip = threeSpot ? 'With three players a report uses the bet sizes from SETUP. The standard sizes would need more memory than most computers have.' : stdTip;
    }
    const noWhy = threeSpot || !!sweepToggle?.checked;
    if (whyBox) whyBox.disabled = noWhy;
    if (whyRow) {
      whyRow.classList.toggle('dim', noWhy);
      whyRow.dataset.tip = threeSpot ? `WHY is ${TWO_ONLY}.` : whyTip;
    }
    if (spotEl) {
      spotEl.textContent = spot ? `Spot: ${spotLine(spot)}` : 'Set up a spot in SETUP first.';
      spotEl.classList.toggle('dim', !spot);
    }
    if (sweepPlayer) {
      const [first, last] = [0, 1].map(p => positionLabel(spot?.positions, p));
      sweepPlayer.querySelector('option[value="1"]').textContent = `${last}'s flop bet after a check`;
      sweepPlayer.querySelector('option[value="0"]').textContent = `${first}'s first flop bet`;
    }
    clearTimeout(estimateTimer);
    estimateTimer = setTimeout(refreshEstimate, 250);
  }
  // both lines stay away on an older server, the second also when a busy one takes too long
  const CARD_WAIT = 10_000;
  const CHECKING = { text: 'Checking the graphics card…', tip: 'Whether the flops of this report fit in its memory.' };
  const askTime = async body => estimateLine(await api.reportsEstimate(body), { three: !!body.three });
  const askCard = async body => cardWarning(await Promise.race([
    api.reportsCard(body), new Promise(late => setTimeout(late, CARD_WAIT))]), body);
  const said = { time: null, card: null };
  function say(key, words) {
    said[key] = words;
    const card = said.card;
    // no time beside the warning when it may be that of a report that was all on the card
    const time = card && card !== CHECKING && (card.now || said.time?.rough) ? null : said.time;
    for (const [el, line] of [[estimateEl, time], [cardEl, card]]) {
      if (!el) continue;
      el.classList.toggle('hidden', !line);
      el.textContent = line ? line.text : '';
      if (line) el.dataset.tip = line.tip;
    }
  }
  function refreshEstimate() {
    const seq = ++estimateSeq;
    const body = formBody({ quiet: true });
    const fill = async (key, ask) => {
      const words = body ? await ask(body).catch(() => null) : null;
      if (seq === estimateSeq) say(key, words);   // else the form changed while the server answered
    };
    fill('time', askTime);
    // up to some seconds of work for the server: not for a form nobody looks at
    if (els.run.closest('details')?.open) fill('card', askCard);
  }
  {
    const form = els.run.closest('details');
    form?.addEventListener('toggle', () => { if (form.open) showForm(); });
    form?.addEventListener('change', showForm);
    form?.addEventListener('pointerenter', showForm);
    document.querySelector('.tab[data-tab="reports"]')?.addEventListener('click', showForm);
  }

  // a double click is one report, not the same one again under a name made up for it
  let lastRun = { form: '', at: 0 };
  els.run.addEventListener('click', async () => {
    const body = formBody();
    if (!body) return;
    const form = JSON.stringify(body);
    if (form === lastRun.form && Date.now() - lastRun.at < 1500) return;
    const name = sanitizeReportName(els.name.value.trim() ||
      `report ${new Date().toLocaleString('sv').slice(0, 16)}`);   // the user's own clock, in the order Swedes write it: 2026-12-26 03:36
    if (!name) return toast('give the report a name (letters, digits, - _ space)', true);
    const there = writtenOver(libraryNames.map(sanitizeReportName), name);
    // a size run is written over with the reports of its sizes
    const sizes = there ? libraryData.filter(r => r.sweep_parent && writtenOver([sanitizeReportName(r.sweep_parent)], there)).length : 0;
    if (there && !confirm(sizes ? `"${there}" already exists, with ${sizes} size report${sizes === 1 ? '' : 's'}. Overwrite all of them?` : `"${there}" already exists — overwrite it?`)) return;
    body.name = name;
    lastRun = { form, at: Infinity };   // a second click does not count while the card is asked about
    const slow = setTimeout(say, 300, 'card', CHECKING);
    const short = await askCard(body).catch(() => null);
    clearTimeout(slow);
    say('card', short);
    if (short && !confirm(`${short.text}\n\n${short.tip}\n\n${S.running ? 'Add it to the queue' : 'Run the report'} anyway?`)) {
      lastRun = { form: '', at: 0 };
      return;
    }
    lastRun = { form, at: Date.now() };
    try {
      let reply;
      try {
        reply = await api.reportsQueue(body);
      } catch (e) {
        // a server from before the queue: run it the old way (it refuses while one runs)
        if (e?.status !== 404 && e?.status !== 405) throw e;
        reply = await api.reportsRun(body);
      }
      const what = `${body.sweep ? 'best size run' : 'report'} "${name}"`;
      if (reply?.queued) {
        toast(`${what} added to the queue, place ${reply.position}` +
          `${reply.behind_hands ? '; it starts when the My Hands check ends' : ''}`);
      } else {
        els.progress.textContent = 'starting…';
        toast(`${what} running — ${body.flops} flops` +
          `${body.sweep ? ` × ${body.sweep.sizes.length + body.sweep.refine} solves` : ''}${body.villain ? ' vs ' + body.villain.name : ''}`);
      }
      els.name.value = '';   // the next report needs a name of its own
      // a report that waits for a My Hands check: "nothing runs" is not its end,
      // nor that of the report before it
      pollStatus(!reply?.queued);
    } catch (e) {
      lastRun = { form: '', at: 0 };
      if (!S.running) els.progress.textContent = '';
      fail(e, () => els.run.click());
      refreshLibrary();
    }
  });
  els.stop.addEventListener('click', () => { if (S.running) api.reportsStop(S.running.name).catch(() => {}); });

  // fromRun: the poll follows a RUN click, so a not-running status must be
  // reported even if the run died before the first tick painted progress —
  // only the init-time call (page load, nothing started) stays quiet.
  let runStep = -1;
  /** A report ended: say so, and show it when nothing else is open. How it
   *  ended stands in its file: with a report behind it in the queue, the
   *  server's status is that one's by now. */
  async function reportEnded(name) {
    refreshLibrary();
    const kept = await api.reportsGet(name).catch(() => null);
    if (!kept) return;                        // taken out of the line, or deleted
    const how = kept.complete ? 'done' : 'stopped';
    if (kept.error) fail(`“${runLabel(name)}” failed: ${kept.error}`);
    const open = S.report?.name || bestSize.name;
    if (open === name) loadReport(name);      // opened while it was writing
    else if (kept.error) return;
    else if (!open) { toast(`report "${name}" ${how}`); loadReport(name); }
    else toastAction(`“${runLabel(name)}” ${how}`, 'OPEN', () => loadReport(name));
  }
  let awaited = [];   // the reports that ran or waited at the last look
  // The reports waiting for the running one, each with a way out of the line.
  const queueEl = document.getElementById('rep-queue');
  let queueKey = '';
  function renderQueue(queue) {
    if (!queueEl) return;
    const list = Array.isArray(queue) ? queue : [];
    const key = JSON.stringify(list.map(q => [q.id, q.name]));
    if (key === queueKey) return;
    queueKey = key;
    queueEl.classList.toggle('hidden', !list.length);
    queueEl.innerHTML = list.length ? '<div class="rep-queue-title">Waiting</div>' : '';
    list.forEach((entry, i) => {
      const row = document.createElement('div');
      row.className = 'rep-queue-row';
      const text = document.createElement('span');
      text.textContent = queueLine(entry, i);
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'report-delete';
      remove.textContent = '×';
      remove.dataset.tip = 'Take this report out of the queue';
      remove.setAttribute('aria-label', `Take ${entry.name} out of the queue`);
      remove.addEventListener('click', async () => {
        try { await api.reportsQueueRemove(entry.id); awaited = awaited.filter(name => name !== entry.name); } catch (e) { fail(e); }
        pollStatus(!!S.running);   // it may wait for a My Hands check
      });
      row.append(text, remove);
      queueEl.append(row);
    });
  }
  // As in the Preflop Lab: each pollStatus() opens a new generation, and a
  // reading asked for before it is dropped. On a slow link the "nothing runs"
  // of the moment before RUN came back after it and ended the readings, so the
  // new run's progress never showed. The next reading is asked for when the
  // last one is back, also when that one failed or its handling threw.
  let pollEpoch = 0;
  function pollStatus(fromRun = false) {
    clearTimeout(S.polling);
    const epoch = ++pollEpoch;
    let active = fromRun, idle = false;
    const read = async () => {
      let st;
      try { st = await api.reportsStatus(); } catch { return; }
      if (epoch !== pollEpoch) return;
      els.stop.classList.toggle('hidden', !st.running);
      // with a queue the button stays: a click adds the report behind the running one
      els.run.classList.toggle('hidden', st.running && !canQueue(st));
      els.run.textContent = st.running ? 'ADD TO QUEUE' : 'RUN REPORT';
      renderQueue(st.queue);
      // the queue went straight on: the report before has ended, and maybe one that came and went since
      const now = [...(st.running ? [st.name] : []), ...(st.queue || []).map(q => q.name)];
      const ended = awaited.filter(name => !now.includes(name) && (st.running || name !== st.name));
      awaited = now;
      ended.forEach(reportEnded);
      if (st.running) {
        const started = S.running?.name !== st.name;
        active = true;
        S.running = st;
        const left = timeLeft(st);
        els.progress.textContent =
          `${runLabel(st.name)}: ${st.done}/${st.total} · ${st.board}${st.step ? ` · ${st.step}` : ''} · ${(st.seconds / 60).toFixed(1)} min${left ? ` · ${left}` : ''}`;
        els.progress.title = st.name;
        if (started) refreshLibrary();   // the run's file has to list as running
        else paintRunning();
        // the file gains flops in steps of eight (three players: one by one):
        // follow it when it is the open report
        const step = three() ? st.done : Math.floor(st.done / 8);
        if (S.report?.name === st.name && step !== runStep) refreshRunning();
        runStep = step;
      } else {
        S.running = null;
        if (active || els.progress.textContent) {
          els.progress.textContent = st.error ? `failed: ${st.error}` : '';
          if (st.error) { fail(st.error); refreshLibrary(); }
          else if (st.name) reportEnded(st.name);
        }
        paintRunning();
        // a waiting report may still start (the slot went to Browse's best size box)
        if (st.queue?.length) { active = false; return; }
        idle = true;
      }
    };
    const next = () => {
      S.polling = setTimeout(async () => {
        try { await read(); } finally { if (epoch === pollEpoch && !idle) next(); }
      }, 2000);
    };
    next();
  }

  // ----------------------------------------------------------- viewer ----

  const STREET = ['FLOP', 'TURN', 'RIVER'];

  // The canvas caption is a real element: the chart's own fillText is not in
  // the accessibility tree and the table cannot carry it. The live region
  // announces the flop the arrow keys land on.
  const chartCaption = document.createElement('div');
  chartCaption.id = 'rep-chart-caption';
  chartCaption.className = 'dim mono';
  chartCaption.style.cssText = 'font-size:10px;margin:2px 0 4px';
  const chartLive = document.createElement('div');
  chartLive.id = 'rep-chart-live';
  chartLive.setAttribute('role', 'status');
  chartLive.setAttribute('aria-live', 'polite');
  chartLive.style.cssText = 'position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap';
  els.canvas.insertAdjacentElement('beforebegin', chartCaption);
  els.canvas.insertAdjacentElement('afterend', chartLive);
  els.canvas.tabIndex = 0;
  els.canvas.setAttribute('role', 'group');
  els.canvas.setAttribute('aria-label', 'Flop strategy chart');
  els.canvas.setAttribute('aria-describedby', 'rep-chart-caption');

  /** Where the report is being read, in words (chart caption, tooltips). */
  function nodeCaption() {
    if (S.mode !== 'lines') return S.node === 'root' ? `${posName(0)} to act first` : `${posName(1)} after a check`;
    const h = S.lineData && S.lineData.history;
    const cur = h && h[h.length - 1];
    if (!cur) return '';
    if (cur.kind === 'action') return `${posName(cur.actor)} to act · ${STREET[cur.street]}`;
    if (cur.kind === 'chance') return `going to the ${STREET[cur.street]}`;
    return 'hand over';
  }

  function render() {
    const rep = S.report;
    els.viewer.classList.toggle('hidden', !rep);
    paintEmptyState();
    if (!rep) { paintCsv([]); return; }
    const summary = summaryOf(metaOf(rep.name));
    const facts = reportCardFacts(summary);
    els.title.innerHTML = cardsHtml(summary.title || rep.name);
    els.title.title = rep.name;
    document.getElementById('rep-context').textContent =
      [facts.context, modelLabel(rep.villain?.name), `${rep.flops.length} flops`, reportTimestamp(rep.created)]
        .filter(Boolean).join(' · ');
    if (three() && S.display === 'why') S.display = 'chart';
    const menu = rows => (rows || []).map((s, i) => `${['F', 'T', 'R'][i]} ${s.bet || '—'}${s.raise ? ' / r' + s.raise : ''}`).join(' · ');
    const sz = !three() ? menu(rep.spot.oop) : !menusDiffer(rep.spot) ? menu(rep.spot.sizes)
      : seatMenus(rep.spot).map((rows, p) => `${posName(p)} ${menu(rows)}`).join(', ');
    const stacks = !three() ? rep.spot.effective_stack : new Set(rep.spot.stacks).size === 1 ? rep.spot.stacks[0] : rep.spot.stacks.join(' / ');
    // Recorded engine only: CPU can be selected explicitly or used when the card did not take a board
    // (`cpu_because`: why an AMD card is not used).
    const cpuBoards = rep.flops.filter(f => f.engine === 'cpu').length;
    const because = rep.cpu_because ? ` (${rep.cpu_because})` : '';
    const engine = rep.flops.some(f => f.engine)
      ? (cpuBoards ? ` · ⚠ ${cpuBoards} of ${rep.flops.length} boards solved on CPU${because}` : ' · ⚡ GPU')
      : '';
    els.subtitle.textContent =
      `pot ${rep.spot.starting_pot} · stack ${stacks} · ${moneyText(rep.spot)}` +
      ` · sizes ${sz} · target ${rep.target_pct}% pot${rep.complete ? '' : ' · PARTIAL RUN'}${engine}${rep.error ? ` · it failed: ${rep.error}` : ''}`;

    renderRibbon();
    renderShort();
    const empty = !rep.flops.length;
    let waiting = document.getElementById('rep-waiting');
    if (empty && !waiting) {
      waiting = document.createElement('p');
      waiting.id = 'rep-waiting';
      waiting.className = 'rep-empty dim';
      els.ribbon.insertAdjacentElement('afterend', waiting);
    }
    if (waiting) {
      waiting.classList.toggle('hidden', !empty);
      waiting.textContent = S.running?.name === rep.name
        ? 'No flop is finished yet. This page fills in as the report runs.'
        : 'This report has no finished flops.';
    }
    for (const el of [document.getElementById('rep-display'), els.controls]) el.classList.toggle('hidden', empty);
    if (empty) {
      for (const el of [els.aggregate, els.canvas, chartCaption, els.table, els.legend, els.cats, els.textures, els.features, els.compare, els.detail, turnsEl, whyEl])
        el?.classList.add('hidden');
      paintCsv([]);
      return;
    }

    // controls (idempotent rebuild)
    const nodeSeg = S.mode === 'lines' ? '' :
      `<div class="seg" id="rep-node">` +
      `<button data-n="root" class="${S.node === 'root' ? 'active' : ''}" data-tip="${esc(posName(0))}'s first decision on the flop.">${esc(posName(0))} FIRST</button>` +
      `<button data-n="vs_check" class="${S.node === 'vs_check' ? 'active' : ''}" data-tip="${esc(posName(1))}'s decision after ${esc(posName(0))} checks.">${esc(posName(1))} AFTER A CHECK</button></div>`;
    document.getElementById('rep-display').innerHTML = ['chart|Chart', 'table|Table', 'hands|Hand classes', 'textures|Textures', 'turns|Turn cards', 'why|Why', 'compare|Compare']
      .map(item => { const [key, title] = item.split('|'); return `<button type="button" data-display="${key}" aria-pressed="${S.display === key}" class="${S.display === key ? 'active' : ''}"${key === 'why' && three() ? ` disabled data-tip="WHY is ${TWO_ONLY}."` : ''}>${title}</button>`; }).join('');
    document.querySelectorAll('#rep-display button').forEach(b => b.addEventListener('click', () => { S.display = b.dataset.display; render(); }));
    const groupedView = ['chart', 'table'].includes(S.display);
    const sort = activeSort();
    // sorted by what this report has no column for (its prizes, or another number of players)
    if (!sortOptions().some(o => o.split('|')[0] === sort.key)) sort.key = S.display === 'textures' ? 'name' : 'rank';
    els.controls.innerHTML = nodeSeg + `<div class="rep-order-controls">` + (groupedView ?
      `<label class="rep-sort-label">Group by <select id="rep-group">` +
      `<option value="flops" ${S.grouping === 'flops' ? 'selected' : ''}>Individual flops</option>` +
      `<option value="high" ${S.grouping === 'high' ? 'selected' : ''}>High card</option></select></label>` : '') +
      `<label class="rep-sort-label">Sort <select id="rep-sort">` +
      sortOptions().map(o => { const [k, l] = o.split('|'); return `<option value="${k}" ${sort.key === k ? 'selected' : ''}>${l}</option>`; }).join('') +
      `</select></label><button type="button" class="btn ghost xs" id="rep-sort-direction" aria-label="${sort.dir === -1 ? 'Ascending' : 'Descending'} sort; reverse order" data-tip="Reverse sort order">${sort.dir === -1 ? '↑' : '↓'}</button></div>` +
      `<div class="rep-filter-controls"><span class="dim">Filter flops</span><div class="seg" id="rep-tex" aria-label="Filter flops">` +
      TEX.map(([k, l]) => `<button type="button" data-t="${k}" aria-pressed="${S.tex === k}" class="${S.tex === k ? 'active' : ''}">${l}</button>`).join('') +
      `</div></div>`;
    els.controls.querySelectorAll('#rep-node button').forEach(b =>
      b.addEventListener('click', () => { S.node = b.dataset.n; render(); }));
    els.controls.querySelector('#rep-group')?.addEventListener('change', e => {
      S.grouping = e.target.value;
      S.selected = null;
      S.sort = { key: 'rank', dir: S.grouping === 'high' ? 1 : -1 };
      render();
    });
    els.controls.querySelector('#rep-sort').addEventListener('change', e => {
      changeSort(e.target.value);
    });
    els.controls.querySelector('#rep-sort-direction').addEventListener('click', () => changeSort(activeSort().key));
    els.controls.querySelectorAll('#rep-tex button').forEach(b =>
      b.addEventListener('click', () => { S.tex = b.dataset.t; render(); }));

    const rows = visibleRows();
    paintCsv(rows);
    renderAggregate(rows);
    if (S.display === 'table') renderTable(displayRows(rows));
    if (groupedView) renderDetail();
    else els.detail.classList.add('hidden');
    renderLegend(rows);
    if (S.display === 'hands') renderCategories(rows);
    if (S.display === 'textures') { renderTextures(rows); renderFeatures(rows); }
    if (S.display === 'compare') renderCompare(rows);
    renderTurns(S.display === 'turns' ? rows : null);
    renderWhy(S.display === 'why' ? rows : null);
    els.compare.classList.toggle('hidden', S.display !== 'compare');
    els.aggregate.classList.toggle('hidden', S.display === 'compare');
    els.legend.classList.toggle('hidden', ['compare', 'why'].includes(S.display));
    els.canvas.classList.toggle('hidden', S.display !== 'chart');
    chartCaption.classList.toggle('hidden', S.display !== 'chart');
    els.table.classList.toggle('hidden', S.display !== 'table');
    els.cats.classList.toggle('hidden', S.display !== 'hands');
    els.textures.classList.toggle('hidden', S.display !== 'textures');
    els.features.classList.toggle('hidden', S.display !== 'textures');
    if (S.display === 'hands' && !els.cats.innerHTML) els.cats.innerHTML = '<p class="rep-empty dim">No hand-class data at this node.</p>';
    if (S.display === 'chart') {
      const shown = displayRows(rows);
      chartCaption.textContent = shown.length
        ? `${shown.length} ${S.grouping === 'high' ? 'high-card groups' : 'flops'} · ${nodeCaption()} · point at a bar to read it, click to pick it`
        : 'No flops match this filter.';
      drawStrip(shown);
    }
  }

  // ----- as CSV: the flops on the screen, at this point of the hand, as a file -----

  const csvEl = document.getElementById('rep-csv');
  const csvTools = document.getElementById('rep-csv-tools'), more = document.getElementById('rep-csv-more');
  const combos = document.getElementById('rep-csv-combos'), aggButton = document.getElementById('rep-csv-aggregate');
  let csvFile, comboFile, aggregateFile;   // make the files of what was painted last
  let saving = false;
  /** The actions up to the point being read: "BB Check, BTN Bet 3.3 (33%)". */
  function lineWords(names) {
    if (S.mode !== 'lines') return S.node === 'root' ? '' : `${names[0]} Check`;
    return (S.line ? S.line.split(',') : []).map((step, d) => {
      const h = S.lineData.history[d];
      return step === 'c' ? `any ${STREET[h.street].toLowerCase()}` : `${names[h.actor]} ${h.actions[+step.slice(1)]}`;
    }).join(', ');
  }
  /** `rows`: the flops on show. No file in Compare, which shows two reports, nor
   *  where the hand is over: a report keeps no numbers there. All it needs is
   *  taken here, because a click can come while the next point is on its way. */
  function paintCsv(rows) {
    if (!csvEl) return;
    const some = rows.length > 0 && S.display !== 'compare' && !/^terminal/.test(rows[0].kind || '');
    csvEl.classList.toggle('hidden', !some);
    csvTools.classList.toggle('hidden', !some);
    if (!some) { more.open = false; csvFile = comboFile = aggregateFile = null; return; }
    const rep = S.report, mode = evMode(rep.spot), lines = S.mode === 'lines';
    const classes = S.display === 'hands' && rows.some(r => r.players.some(p => p.cats));
    csvEl.textContent = classes ? 'HAND CLASSES AS CSV' : 'FLOPS AS CSV';
    csvEl.dataset.tip = 'Saves a table for a spreadsheet: at this point of the hand, ' + (classes
      ? `each kind of hand on each flop on show, for ${three() ? 'every player still in the hand' : 'both players'}, with its share of the range, EV, equity and actions.`
      : `each flop on show, with the numbers of ${three() ? 'all three' : 'both'} players${rows.some(stratOf) ? ' and how often each action is taken' : ''}.`);

    // a flop counts by how often the hand gets here, which every player still in it knows
    const there = seats().find(p => !rows[0].players[p].out);
    const total = rows.reduce((sum, r) => sum + wPlayer(r, there), 0);
    // an old report has the pot in its spot only
    const pot = lines ? rows[0].pot : rep.spot.starting_pot;
    const shown = rows.map(r => ({ ...r, share: wPlayer(r, there) / total, pot, strat: stratOf(r) }));
    const all = aggregate(rows), n = allRows().length;
    const kind = S.tex === 'all' ? '' : TEX.find(([k]) => k === S.tex)[1].toLowerCase().replace(/\b[akq]\b/g, c => c.toUpperCase());
    Object.assign(all, { label: `${rows.length < n ? `${rows.length} of` : 'All'} ${n} flops${rep.complete ? '' : ' so far'}${kind && `: ${kind}`}`,
      share: 1, pot });

    const names = !three() && posName(0) === posName(1) ? SIDES : seats().map(posName), line = lineWords(names), title = runLabel(rep.name);
    const what = { names, ev: mode ? `${mode.label} (${mode.units})` : 'EV', eqr: !mode,
      // an old report keeps both players' numbers for its first decision only
      when: !lines && S.node !== 'root' ? ' at the first decision' : '',
      about: [['Report', rep.name], ['Line', line || 'start of the flop'],
        ['Model', rep.villain ? `${names[rep.villain.player]}: ${modelLabel(rep.villain.name).slice(3)}` : modelLabel(null)]] };
    csvFile = () => {
      if (!classes) return [flopsCsv([all, ...shown], what), csvName(title, line, `${kind && `${kind} `}flops`)];
      all.players.forEach((p, i) => { p.cats = Object.fromEntries(CLASS_DIMS.map(([dim]) => [dim, poolClasses(rows, i, dim)])); });
      return [classesCsv([all, ...shown], what), csvName(title, line, `hand classes${kind && ` on ${kind} flops`}`)];
    };

    const key = S.line, history = S.lineData?.history;
    const flop = lines && !three() && shown.every(r => r.street === 0 && r.strat);
    const tag = !key ? 'root' : /^a\d+$/.test(key) && history?.[0]?.kinds?.[+key.slice(1)] === 'check' ? 'vs_check' : null;
    // The server started giving root_w and serving the saved hands together.
    const current = shown.every(r => Number.isFinite(r.rootW));
    if (flop && tag) {
      const ids = new Map(rep.flops.map(r => [r.board, r[tag]?.combos]));
      for (const r of shown) r.combos = ids.get(r.board);
    }
    const suffix = kind && ` on ${kind} flops`;
    comboFile = current && shown.every(r => r.combos) ? async () => {
      let done = 0;
      const file = await combosCsv(shown, what, async ids => {
        const data = await api.reportsCombos(rep.name, ids);
        done += ids.length;
        combos.textContent = `SAVING ${done} / ${shown.length}…`;
        return data;
      });
      return [file, csvName(title, line, 'combos' + suffix)];
    } : null;
    combos.disabled = saving || !comboFile;
    document.getElementById('rep-combo-note').textContent = comboFile
      ? 'Both ranges, one row per hand and flop, with suits, EV and actions.'
      : three() || (lines && (!flop || !tag)) ? 'For two players at the start of the flop or after the first check.'
      : lines && !current ? 'Restart GTOpen to read or save combos.'
      : 'This report has no saved combos. Run it again to include them.';

    // An older server already gives us the root mass at the root itself.
    if (flop && !key) for (const r of shown) r.rootW ??= r.players[0].w;
    aggregateFile = flop && !mode && (current || !key) ? () => [
      aggregateCsv([all, ...shown], { name: rep.name, history, line: key }), csvName(title, line, 'aggregation' + suffix),
    ] : null;
    aggButton.disabled = !aggregateFile;
    document.getElementById('rep-aggregate-note').textContent = aggregateFile
      ? 'One row per flop, with the average last.'
      : three() || mode || (lines && !flop) ? 'For two players at a flop decision with EV in chips.'
      : lines ? 'Restart GTOpen for the chance of reaching this line.' : 'Run this report again to include line summaries.';
  }
  function download([text, name]) {
    more.open = false;
    const link = document.createElement('a');
    link.href = URL.createObjectURL(text instanceof Blob ? text : new Blob([text], { type: 'text/csv;charset=utf-8' }));
    link.download = name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 60_000);   // the browser reads it after the click
  }
  csvEl?.addEventListener('click', () => { if (csvFile) download(csvFile()); });
  aggButton?.addEventListener('click', () => { if (aggregateFile) download(aggregateFile()); });
  combos?.addEventListener('click', async () => {
    if (!comboFile || saving) return;
    saving = combos.disabled = true;
    combos.textContent = 'SAVING COMBOS…';
    try { download(await comboFile()); }
    catch (e) { fail(e); }
    finally {
      saving = false;
      combos.disabled = !comboFile;
      combos.textContent = 'COMBOS AS CSV';
    }
  });
  document.addEventListener('click', e => { if (more?.open && !more.contains(e.target)) more.open = false; });
  more?.addEventListener('keydown', e => {
    if (e.key === 'Escape') { more.open = false; more.querySelector('summary').focus(); }
  });

  // ----- In short: the report's main points at this decision, in words -----

  const shortEl = document.getElementById('rep-short');
  const SHORT_KEY = 'gtopen.reports.short';
  const stored = key => { try { return localStorage.getItem(key); } catch { return null; } };
  const store = (key, value) => { try { localStorage.setItem(key, value); } catch { /* private window */ } };

  function renderShort() {
    if (!shortEl) return;
    // every flop of the report at this decision, whatever the flop filter shows
    const rows = S.mode === 'lines' ? S.rows : (S.report?.flops || []).map(r => {
      const st = stratOf(r);
      return { board: r.board, weight: r.weight, players: r.players, pot: 0,
        strat: st ? { ...st, actor: st.actor ?? (S.node === 'root' ? 0 : 1) } : null };
    });
    const short = inShort(rows, { names: seats().map(posName), chipEv: !evMode(S.report.spot) });
    shortEl.classList.toggle('hidden', !short);
    if (!short) { shortEl.innerHTML = ''; return; }
    // at a turn decision: on which turn cards the play changes most
    const turnLine = S.mode === 'lines' ? turnsShort(poolTurns(rows), short.who) : null;
    if (turnLine) short.lines.splice(1, 0, { key: 'turns', parts: turnLine, view: 'turns' });
    const piece = part => part[0] === 'b' ? `<b>${esc(part[1])}</b>`
      : part[0] === 'tex' ? `<button type="button" class="rep-short-link" data-t="${esc(part[1])}" data-tip="Show these flops in the table">${esc(part[2])}</button>`
      : part[0] === 'board' ? `<button type="button" class="rep-short-board rep-board" data-board="${esc(part[1])}" data-tip="Pick this flop">${boardTiles(part[1])}</button>`
      : esc(part[1]);
    shortEl.innerHTML = `<details class="rep-short"${stored(SHORT_KEY) === 'closed' ? '' : ' open'}>` +
      `<summary><span class="rep-short-title">In short</span><span class="dim">${esc(nodeCaption())} · all ${short.flops} flops</span></summary>` +
      `<ul>` + short.lines.map(line => `<li>${line.parts.map(piece).join('')}` +
        (line.view === 'hands' && S.mode === 'lines' ? ` <button type="button" class="rep-short-link" data-view="hands">hand classes</button>` : '') +
        (line.view === 'turns' ? ` <button type="button" class="rep-short-link" data-view="turns">turn cards</button>` : '') + `</li>`).join('') +
      `</ul></details>`;
    shortEl.querySelector('details').addEventListener('toggle', e => store(SHORT_KEY, e.target.open ? 'open' : 'closed'));
    shortEl.querySelectorAll('[data-t]').forEach(b => b.addEventListener('click', () => {
      S.tex = b.dataset.t; S.display = 'table'; S.grouping = 'flops'; S.selected = null; render();
    }));
    shortEl.querySelectorAll('[data-view]').forEach(b => b.addEventListener('click', () => { S.display = b.dataset.view; render(); }));
    shortEl.querySelectorAll('[data-board]').forEach(b => b.addEventListener('click', () => {
      S.selected = b.dataset.board;
      S.grouping = 'flops';
      if (!texOf(S.selected)[S.tex]) S.tex = 'all';
      if (!['chart', 'table'].includes(S.display)) S.display = 'table';
      render();
      els.detail.scrollIntoView?.({ block: 'nearest' });
    }));
  }

  // ----- action ribbon (lines mode) -----

  function renderRibbon() {
    const el = els.ribbon;
    if (!el) return;
    el.innerHTML = '';
    if (S.mode !== 'lines' || !S.lineData) { el.classList.add('hidden'); return; }
    el.classList.remove('hidden');
    const hist = S.lineData.history;
    const steps = S.line ? S.line.split(',') : [];
    const evs = h => seats().filter(p => !h.out?.[p]).map(p => `${posName(p)} ${(+h.ev[p]).toFixed(2)}`).join(' · ');
    // the head is the step-back control; per-action chips are their own
    // buttons, so the segment itself stays a container (no nested buttons)
    const buttonStyle = 'background:none;border:0;padding:0;text-align:left;cursor:pointer';
    hist.forEach((h, d) => {
      const seg = document.createElement('div');
      seg.className = 'hist-seg' + (d === hist.length - 1 ? ' current' : '');
      const head = document.createElement('button');
      head.type = 'button';
      head.className = 'hist-head';
      head.style.cssText = buttonStyle + ';width:100%';
      if (d === hist.length - 1) head.style.cursor = 'default';
      const carried = Number.isFinite(h.n_flops) ? ` · ${h.n_flops} flops` : '';
      if (h.kind === 'action') {
        head.innerHTML = `<span>${posName(h.actor)} · ${STREET[h.street]}${carried}</span><b>${(+h.pot).toFixed(1)}</b>`;
      } else if (h.kind === 'chance') {
        head.innerHTML = `<span>${STREET[h.street]} CARD${carried}</span><b>${(+h.pot).toFixed(1)}</b>`;
      } else {
        head.innerHTML = `<span>END${carried}</span><b>${(+h.pot).toFixed(1)}</b>`;
      }
      if (d === hist.length - 1) head.setAttribute('aria-current', 'step');
      seg.appendChild(head);
      seg.dataset.tip = d === hist.length - 1
        ? `The point you are reading (${h.n_flops} flops carry it). EV ${evs(h)}.`
        : `Click to read the report at this earlier point. EV ${evs(h)}.`;
      head.addEventListener('click', () => {
        if (d !== hist.length - 1) setLine(steps.slice(0, d).join(','));
      });
      const next = steps[d]; // the step taken from this point, if any
      if (h.kind === 'action') {
        h.actions.forEach((label, k) => {
          const chip = document.createElement('button');
          chip.type = 'button';
          const taken = next === `a${k}`;
          chip.className = 'hist-chip' + (taken ? ' taken' : '') + ' has-frequency';
          const actionLabel = document.createElement('span');
          actionLabel.textContent = label;
          const frequency = document.createElement('span');
          frequency.className = 'hist-frequency';
          frequency.textContent = `${(h.freqs[k] * 100).toFixed(0)}%`;
          chip.append(actionLabel, frequency);
          chip.dataset.tip = `${(h.freqs[k] * 100).toFixed(1)}% of the time (all flops, pooled). Click to read the report after this action.`;
          chip.addEventListener('click', () => {
            setLine([...steps.slice(0, d), `a${k}`].join(','));
          });
          seg.appendChild(chip);
        });
      } else if (h.kind === 'chance') {
        const chip = document.createElement('button');
        chip.type = 'button';
        chip.className = 'hist-chip' + (next === 'c' ? ' taken' : '');
        chip.textContent = `any ${STREET[h.street].toLowerCase()} ▸`;
        chip.dataset.tip = `Continue onto the ${STREET[h.street].toLowerCase()}: pooled over every card, on every flop. For one flop card by card, open the flop in Browse and use its ${STREET[h.street].toUpperCase()} REPORT.`;
        chip.addEventListener('click', () => {
          setLine([...steps.slice(0, d), 'c'].join(','));
        });
        seg.appendChild(chip);
      } else {
        const chip = document.createElement('span');
        chip.className = 'hist-chip taken';
        chip.style.cursor = 'default';
        chip.textContent = h.kind === 'terminal_fold' ? 'fold — hand over' : 'showdown';
        seg.appendChild(chip);
      }
      el.appendChild(seg);
    });
    // navigating the ribbon can put the current point outside the visible ribbon
    const current = el.querySelector('.hist-seg.current');
    if (current && S.ribbonKey !== S.line) {
      S.ribbonKey = S.line;
      current.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
    }
  }

  function renderLegend(rows) {
    els.legend.innerHTML = '';
    const st = rows.map(stratOf).find(x => x);
    if (!st) {
      if (S.mode === 'lines' && S.lineData) {
        els.legend.innerHTML = `<span class="key dim">${esc(nodeCaption())} — no strategy at this point; the table shows each player's EV going forward.</span>`;
      }
      return;
    }
    const colors = stratColors(st);
    revIdx(st.actions.length).forEach(i => {
      els.legend.innerHTML += `<span class="key"><i style="background:${colors[i]}"></i>${esc(st.actions[i])}</span>`;
    });
    if (S.mode === 'lines') {
      const mode = evMode(S.report.spot);
      const units = mode ? `${evTip(mode, seats().length)} ${NO_EQR}`
        : `EV is in chips. Without rake the ${three() ? 'three' : 'two'} players' EVs add up to the pot.`;
      els.legend.innerHTML += `<button type="button" class="info-dot" aria-label="How the numbers are pooled" data-tip-click data-tip="${esc(posName(st.actor))} is the player acting. Each flop counts by how often it comes, and each hand by how often it gets to this point. ${units}">?</button>`;
    }
  }

  function renderAggregate(rows) {
    if (!rows.length) { els.aggregate.innerHTML = ''; return; }
    const agg = aggregate(rows);
    const st0 = agg.strat;
    let bar = '';
    if (st0) {
      const colors = stratColors(st0);
      bar = revIdx(st0.freqs.length).map(a =>
        `<div style="width:${(100 * st0.freqs[a]).toFixed(1)}%;background:${colors[a]}" data-tip="${esc(st0.actions[a])}: ${(100 * st0.freqs[a]).toFixed(1)}% pooled over ${rows.length} flops"></div>`).join('');
    }
    const freq = st0 ? revIdx(st0.freqs.length).map(a =>
      `<span><i style="background:${stratColors(st0)[a]}"></i>${esc(st0.actions[a])} <b>${(100 * st0.freqs[a]).toFixed(1)}%</b></span>`).join('') : '';
    els.aggregate.classList.toggle('three', three());
    const stat = ([label, value, more = '']) => `<div class="rep-stat"><label>${esc(label)}</label><b>${rows.length ? value : '—'}</b>${more}</div>`;
    els.aggregate.innerHTML = `<div class="rep-overall"><label>${S.tex === 'all' ? 'Overall' : 'Filtered'} strategy · ${rows.length} / ${allRows().length} flops</label>` +
      `<div class="cbar">${bar}</div><div class="rep-frequencies">${freq || esc(nodeCaption())}</div></div>` +
      (three() ? seats().map(p => agg.players[p].out ? [posName(p), 'folded']
        : [`${posName(p)} EV`, evText(agg.players[p]), `<small>equity ${eqText(agg.players[p])} · EQR ${eqrText(agg.players[p])}</small>`])
      : [[`${posName(0)} EV`, agg.players[0].ev.toFixed(2)], [`${posName(1)} EV`, agg.players[1].ev.toFixed(2)],
       [`${posName(0)} equity`, eqText(agg.players[0])], [`${posName(0)} EQR`, eqrText(agg.players[0])]])
      .map(stat).join('');
  }

  function drawStrip(rows) {
    const cv = els.canvas;
    const W = cv.clientWidth || 1100;
    const H = 300;
    const grouped = S.grouping === 'high';
    const left = 38, top = 16, bottom = grouped ? 54 : 32;
    const plotW = W - left - 12, plotH = H - top - bottom;
    const dpr = window.devicePixelRatio || 1;
    cv.width = W * dpr; cv.height = H * dpr;
    const ctx = cv.getContext('2d');
    ctx.scale(dpr, dpr);
    ctx.clearRect(0, 0, W, H);
    S.stripW = W;      // hitmap coordinate space — rowAt() rescales from CSS px
    S.hitmap = [];
    ctx.font = '10px IBM Plex Mono, monospace';
    for (const pct of [0, 25, 50, 75, 100]) {
      const y = top + plotH * (1 - pct / 100);
      ctx.fillStyle = '#93999e'; ctx.fillText(`${pct}%`, 4, y + 3);
      ctx.strokeStyle = '#303333'; ctx.beginPath(); ctx.moveTo(left, y); ctx.lineTo(W - 12, y); ctx.stroke();
    }
    if (!rows.length) { ctx.fillStyle = '#a0a5aa'; ctx.fillText('No flops match this filter.', left + 20, H / 2); return; }
    const step = plotW / rows.length;
    const bw = grouped ? Math.max(2, step - 12) : Math.max(.5, step - (step >= 4 ? 1 : 0));
    rows.forEach((r, i) => {
      const st = stratOf(r);
      const slot = left + i * step;
      const x = slot + (grouped ? 6 : 0);
      S.hitmap.push({ x0: slot, x1: slot + step, row: r });
      if (grouped) {
        ctx.fillStyle = '#c5c9cd'; ctx.textAlign = 'center';
        ctx.fillText(r.label, slot + step / 2, top + plotH + 17);
        ctx.textAlign = 'left';
      }
      if (!st) return;
      const colors = stratColors(st);
      // draw passive at the bottom, aggressive stacked on top (fixed order)
      let y = top + plotH;
      for (let a = st.freqs.length - 1; a >= 0; a--) {
        const hgt = st.freqs[a] * plotH;
        ctx.fillStyle = colors[a];
        ctx.fillRect(x, y - hgt, bw, hgt);
        y -= hgt;
      }
      if (r.board === S.selected) {
        ctx.strokeStyle = '#e6e6e6';
        ctx.strokeRect(x - 0.5, top, bw + 1, plotH);
      }
    });
    // Sorted by board rank, flops with the same high card sit side by side:
    // name each run under the axis (the bars alone do not say which flop is where).
    if (!grouped && S.sort.key === 'rank') {
      ctx.textAlign = 'center';
      let i = 0;
      while (i < rows.length) {
        const hi = texOf(rows[i].board)._rs[0];
        let j = i;
        while (j < rows.length && texOf(rows[j].board)._rs[0] === hi) j++;
        const x0 = left + i * step + 1, x1 = left + j * step - 2, width = x1 - x0;
        ctx.strokeStyle = '#6a6a6a';
        ctx.beginPath(); ctx.moveTo(x0, top + plotH + 6.5); ctx.lineTo(x1, top + plotH + 6.5); ctx.stroke();
        const label = width >= 44 ? `${RANKS[hi]}-high` : width >= 9 ? RANKS[hi] : '';
        if (label) { ctx.fillStyle = '#c5c9cd'; ctx.fillText(label, (x0 + x1) / 2, top + plotH + 20); }
        i = j;
      }
      ctx.textAlign = 'left';
    }
    // the caption line lives in #rep-chart-caption (render()), not fillText
  }

  function rowAt(ev) {
    // hitmap x-ranges live in draw-time pixels (S.stripW); the canvas is
    // CSS-stretched to width:100%, so rescale the cursor into that space —
    // stays correct after a resize or a hidden (clientWidth 0) render.
    const rect = els.canvas.getBoundingClientRect();
    if (!rect.width || !S.stripW) return null;
    const x = (ev.clientX - rect.left) * (S.stripW / rect.width);
    return (S.hitmap || []).find(h => x >= h.x0 && x < h.x1)?.row || null;
  }
  // redraw at the real width when the reports view becomes visible or the
  // window is resized (a report can finish + render while the tab is hidden)
  const view = els.canvas.closest('.view');
  if (view && typeof ResizeObserver !== 'undefined') {
    new ResizeObserver(() => {
      if (!view.clientWidth) return;   // still hidden
      updateVillainGate();
      if (S.report && els.canvas.clientWidth && els.canvas.clientWidth !== S.stripW)
        drawStrip(displayRows(visibleRows()));
    }).observe(view);
  }
  els.canvas.dataset.tipFollowPointer = '';
  els.canvas.addEventListener('mousemove', ev => {
    const r = rowAt(ev);
    // keep data-tip current per position; tooltip.js re-reads it while the
    // pointer moves. Set '' (not removeAttribute) so the canvas stays a
    // [data-tip] target between bars.
    if (!r) { els.canvas.dataset.tip = ''; els.canvas.dataset.tipHtml = ''; return; }
    const tip = flopTooltip(r);
    if (els.canvas.dataset.tip !== tip.text) {
      els.canvas.dataset.tip = tip.text;
      els.canvas.dataset.tipHtml = tip.html;
    }
  });
  els.canvas.addEventListener('click', ev => {
    const r = rowAt(ev);
    if (r) { S.selected = r.board; render(); announceRow(r); }
  });
  // The canvas is the default view, so it must be readable by keyboard too:
  // ← → walk the same hitmap the pointer uses and the live region announces
  // the selected flop.
  els.canvas.addEventListener('keydown', ev => {
    const step = ev.key === 'ArrowLeft' ? -1 : ev.key === 'ArrowRight' ? 1 : 0;
    if (!step && ev.key !== 'Home' && ev.key !== 'End') return;
    const rows = displayRows(visibleRows());
    if (!rows.length) return;
    ev.preventDefault();
    let i = rows.findIndex(r => r.board === S.selected);
    if (i < 0) i = step > 0 ? -1 : rows.length;
    const next = ev.key === 'Home' ? 0 : ev.key === 'End' ? rows.length - 1
      : Math.max(0, Math.min(rows.length - 1, i + step));
    const row = rows[next];
    S.selected = row.board;
    render();
    announceRow(row);
  });
  els.canvas.addEventListener('focus', () => {
    if (!S.selected) chartLive.textContent = 'Use the left and right arrow keys to inspect flops.';
  });

  const SUIT_GLYPH = { c: '♣', d: '♦', h: '♥', s: '♠' };
  const fmtBoard = b => cardsOf(b).map(c => c[0] + SUIT_GLYPH[c[1]]).join('');
  const boardTiles = b => cardsOf(b).map(c =>
    `<span class="rep-card suit-${esc(c[1])}">${esc(c[0])}${SUIT_GLYPH[c[1]] || ''}</span>`).join('');

  /** One short line for screen readers when the chart selection moves. */
  function announceRow(row) {
    if (!row) return;
    const st = stratOf(row);
    const top = st ? st.actions.map((a, i) => ({ a, f: st.freqs[i] })).sort((x, y) => y.f - x.f)[0] : null;
    chartLive.textContent = `${row.group ? `${row.label} · ${row.n} flops` : fmtBoard(row.board)} · ${nodeCaption()}` +
      (top ? ` · ${top.a} ${(100 * top.f).toFixed(0)}%` : '') +
      ` · EV ${seats().map(p => `${posName(p)} ${evText(row.players[p])}`).join(' · ')}`;
  }

  function strategyTooltipRows(st) {
    const colors = st ? stratColors(st) : [];
    return st ? st.actions.map((a, i) =>
      `<span><i class="rep-tip-swatch" style="background:${colors[i]}"></i>${esc(a)}</span><span>${(100 * st.freqs[i]).toFixed(1)}%</span>`).join('') : '';
  }

  function tooltipAttributes(tip) {
    return `data-tip="${esc(tip.text)}" data-tip-html="${esc(tip.html)}" data-tip-follow-pointer`;
  }

  function flopTooltip(row) {
    const st = stratOf(row);
    const actions = strategyTooltipRows(st);
    const metrics = [
      ['EV', p => evText(p)],
      ['Equity', p => eqText(p)],
      ['EQR', eqrText],
    ];
    return {
      text: `${row.group ? `${row.label} · ${row.n} flops` : fmtBoard(row.board)} · ${nodeCaption()}\n` +
        (st ? st.actions.map((a, i) => `${a} ${(100 * st.freqs[i]).toFixed(1)}%`).join('\n') + '\n' : '') +
        metrics.map(([label, fmt]) => `${label}: ${seats().map(p => `${posName(p)} ${fmt(row.players[p])}`).join(' · ')}`).join('\n'),
      html: `<div class="rep-tip-heading"><b class="rep-board">${row.group ? `${esc(row.label)} · ${row.n} flops` : boardTiles(row.board)}</b><span class="dim">${esc(nodeCaption())}</span></div>` +
        (actions ? `<div class="tip-rows">${actions}</div>` : '') +
        `<div class="rep-tip-metrics${three() ? ' three' : ''}"><span></span>${seats().map(p => `<b>${esc(posName(p))}</b>`).join('')}` +
        metrics.map(([label, fmt]) => `<span class="dim">${label}</span>${seats().map(p => `<span>${fmt(row.players[p])}</span>`).join('')}`).join('') + `</div>`,
    };
  }

  /** Action indices of the current line up to the first card step: the part
   *  of it Browse can open on a specific flop. */
  function browseSteps() {
    if (S.mode !== 'lines' || !S.line) return [];
    const out = [];
    for (const s of S.line.split(',')) {
      if (s[0] !== 'a') break;
      out.push(+s.slice(1));
    }
    return out;
  }

  function renderDetail() {
    if (S.selected?.startsWith('high:')) {
      const group = displayRows(visibleRows()).find(r => r.board === S.selected);
      els.detail.classList.toggle('hidden', !group);
      if (group) {
        const st = group.strat;
        els.detail.innerHTML = `<b>${esc(group.label)} · ${group.n} flops</b><div class="rep-frequencies">` +
          (st ? st.actions.map((a, i) => `<span>${esc(a)} <b>${(100 * st.freqs[i]).toFixed(1)}%</b></span>`).join('') : esc(nodeCaption())) + '</div>';
      }
      return;
    }
    const r = S.report && S.selected
      ? allRows().find(x => x.board === S.selected) : null;
    els.detail.classList.toggle('hidden', !r);
    if (!r) return;
    const st = stratOf(r);
    const colors = st ? stratColors(st) : [];
    const player = p => `<span class="rep-detail-player"><b>${esc(posName(p))}</b> ${r.players[p].out ? 'folded' : `EV ${evText(r.players[p])} · equity ${eqText(r.players[p])} · EQR ${eqrText(r.players[p])}`}</span>`;
    els.detail.innerHTML =
      `<div class="rep-detail-head"><span class="rep-board">${boardTiles(r.board)}</span>` +
      (st ? `<span class="rep-frequencies">${revIdx(st.actions.length).map(i =>
        `<span><i style="background:${colors[i]}"></i>${esc(st.actions[i])} <b>${(100 * st.freqs[i]).toFixed(1)}%</b></span>`).join('')}</span>` : '') +
      `<button class="btn ghost xs" id="rep-open" data-tip="Solves this flop with the report's ranges and sizes, then opens it in Browse${browseSteps().length ? ' at this point of the hand' : ''}.">OPEN IN BROWSE</button></div>` +
      `<div class="rep-detail-players">${seats().map(player).join('')}` +
      (Number.isFinite(+r.exploit_pct) ? `<span class="dim" data-tip="How far this flop's solve is from perfect play, in % of the pot. Smaller is more exact.">solved to ${(+r.exploit_pct).toFixed(2)}% of the pot</span>` : '') + `</div>`;
    els.detail.querySelector('#rep-open').addEventListener('click', () =>
      openInBrowse(S.report.spot, r.board, browseSteps()));
  }

  /** The players' columns of Table and Textures. Two players: both EVs and the
   *  first one's equity and EQR (the other's follow from them). Three: EV and
   *  equity of each. */
  const seatHeads = () => three()
    ? ['ev|EV', 'eq|EQ'].map(o => o.split('|')).flatMap(([key, label]) => seats().map(p => sortHeading(`${key}${p}`, `${esc(posName(p))} ${label}`, 'cnum'))).join('')
    : sortHeading('ev0', `${esc(posName(0))} EV`, 'cnum') + sortHeading('ev1', `${esc(posName(1))} EV`, 'cnum') +
      sortHeading('eq0', `${esc(posName(0))} EQ`, 'cnum') + sortHeading('eqr0', `${esc(posName(0))} EQR`, 'cnum');
  const seatCells = P => (three() ? [...P.map(p => evText(p)), ...P.map(p => eqText(p, ''))]
    : [evText(P[0]), evText(P[1]), eqText(P[0], ''), eqrText(P[0])]).map(x => `<span class="cnum">${x}</span>`).join('');

  function renderTable(rows) {
    const el = els.table;
    el.innerHTML = '';
    // headers drive the same sort state as the #rep-sort dropdown (render()
    // rebuilds the dropdown with the current key selected, so they stay in
    // sync); clicking the active column flips direction
    const head = document.createElement('div');
    head.className = 'combo-row head';
    head.innerHTML =
      sortHeading('rank', S.grouping === 'high' ? 'High card' : 'Flop', 'cname') +
      sortHeading('bet', 'Strategy', 'cbar') +
      seatHeads();
    bindSortHeaders(head);
    el.appendChild(head);
    if (!rows.length) el.insertAdjacentHTML('beforeend', '<p class="rep-empty dim">No flops match this filter. Select ALL to reset.</p>');
    const CAP = 200;
    for (const r of rows.slice(0, CAP)) {
      const st = stratOf(r);
      const colors = st ? stratColors(st) : [];
      const bar = st ? revIdx(st.freqs.length).map(a =>
        `<div style="width:${(st.freqs[a] * 100).toFixed(1)}%;background:${colors[a]}"></div>`).join('') : '';
      const row = document.createElement('div');
      row.className = 'combo-row' + (r.board === S.selected ? ' sel' : '');
      row.innerHTML = `<span class="cname mono rep-board${r.group ? ' rep-group-label' : ''}">${r.group ? `<b>${esc(r.label)}</b><small>${r.n} flops</small>` : boardTiles(r.board)}</span><span class="cbar">${bar}</span>` +
        seatCells(r.players);
      const board = row.querySelector('.rep-board');
      const tip = flopTooltip(r);
      board.dataset.tip = tip.text;
      board.dataset.tipHtml = tip.html;
      const strategyBar = row.querySelector('.cbar');
      strategyBar.dataset.tip = tip.text;
      strategyBar.dataset.tipHtml = tip.html;
      strategyBar.dataset.tipFollowPointer = '';
      row.addEventListener('click', () => { S.selected = r.board; render(); });
      el.appendChild(row);
    }
    if (rows.length > CAP) {
      const more = document.createElement('div');
      more.className = 'dim mono';
      more.style.cssText = 'font-size:11px;padding:6px 2px;text-align:center';
      more.textContent = `showing ${CAP} of ${rows.length} flops — filter or sort to bring others up (strip + averages cover all ${rows.length})`;
      el.appendChild(more);
    }
  }

  // ----- comparison with a second report -----

  const SPOT_FIELDS = [
    ['starting_pot', 'pot', ''], ['effective_stack', 'stack', ''], ['rake_pct', 'rake', '%'],
    ['rake_cap', 'rake cap', ''], ['max_raises', 'raise cap', ''], ['allin_threshold', 'all-in threshold', '%'],
  ];
  const STREETS = ['F', 'T', 'R'];
  const stepText = x => x ? `${x.bet || ''}${x.raise ? '/r' + x.raise : ''}${x.donk ? '/d' + x.donk : ''}` : '';
  const valueText = (x, unit) => x == null ? '—' : `${fmtNum(x)}${unit}`;
  /** The stored villain name doubles as the trust label; split it so the
   *  trust percentage can be compared on its own. */
  const villainName = v => String(v?.name ?? 'none').replace(/\s*·\s*trust\s*\d+%\s*$/i, '');

  /** Settings that differ between the two reports, with both values. */
  function spotDifferences(a, b) {
    const sa = a.spot || {}, sb = b.spot || {};
    const out = [];
    for (const [key, label, unit] of SPOT_FIELDS) {
      const x = allinThresholdPercent(sa[key]) ?? null, y = allinThresholdPercent(sb[key]) ?? null;   // (one under 1% is an object)
      if (x !== y) out.push(`${label} ${valueText(x, unit)} vs ${valueText(y, unit)}`);
    }
    if (!!sa.add_allin !== !!sb.add_allin) out.push(`add all-in ${sa.add_allin ? 'on vs off' : 'off vs on'}`);
    if (sideFingerprint(sa) !== sideFingerprint(sb))
      out.push(prizeLabel(sa) || prizeLabel(sb) ? `${prizeLabel(sa) || 'no 7-2 prize'} vs ${prizeLabel(sb) || 'no 7-2 prize'}` : 'side game');
    if (three()) {
      if (String(sa.stacks) !== String(sb.stacks)) out.push(`stacks ${sa.stacks.join('/')} vs ${sb.stacks.join('/')}`);
      seats().forEach(p => { if (sa.ranges[p] !== sb.ranges[p]) out.push(`${posName(p)} range`); });
    }
    // two players have a menu each, three share one or have their own
    const menus = !three() ? ['oop', 'ip'].map(side => [side === 'ip' ? `${posName(1)} ` : '', sa[side], sb[side]])
      : menusDiffer(sa) || menusDiffer(sb) ? seats().map(p => [`${posName(p)} `, seatMenus(sa)[p], seatMenus(sb)[p]])
      : [['', sa.sizes, sb.sizes]];
    for (const [who, menuA, menuB] of menus) {
      const rowsA = menuA || [], rowsB = menuB || [];
      const streets = [];
      for (let i = 0; i < Math.max(rowsA.length, rowsB.length); i++) {
        const x = stepText(rowsA[i]), y = stepText(rowsB[i]);
        if (x !== y) streets.push(`${STREETS[i] || i + 1} ${x || '—'} vs ${y || '—'}`);
      }
      if (streets.length) out.push(`${who}sizes ${streets.join(', ')}`);
    }
    if (icmFingerprint(sa.icm) !== icmFingerprint(sb.icm)) out.push('tournament payouts or stacks');
    if ((sa.range_oop ?? '') !== (sb.range_oop ?? '')) out.push(`${posName(0)} range`);
    if ((sa.range_ip ?? '') !== (sb.range_ip ?? '')) out.push(`${posName(1)} range`);
    if ((a.target_pct ?? null) !== (b.target_pct ?? null))
      out.push(`target ${valueText(a.target_pct, '%')} vs ${valueText(b.target_pct, '%')}`);
    if (villainName(a.villain) !== villainName(b.villain))
      out.push(`villain ${villainName(a.villain)} vs ${villainName(b.villain)}`);
    const trustA = a.villain?.trust ?? 1, trustB = b.villain?.trust ?? 1;
    if (trustA !== trustB)
      out.push(`villain trust ${Math.round(100 * trustA)}% vs ${Math.round(100 * trustB)}%`);
    return out;
  }

  /** Reports without line summaries cannot be read at a shared node. */
  const compareBlocker = r => r.kind === 'sweep' ? 'best size sweep — pick a size report'
    : !r.lines ? 'no line summaries' : isThree(r) !== three() ? (three() ? 'a two-player report' : 'a three-player report') : '';

  function renderCompare(rowsA) {
    const el = els.compare;
    const c = S.cmp;
    const others = libraryData.filter(r => r.name !== S.report.name);
    const usable = others.filter(r => !compareBlocker(r));
    const blocked = others.filter(compareBlocker);
    const option = r => `<option value="${esc(r.name)}" ${c?.name === r.name ? 'selected' : ''}>` +
      `${esc(cardLabel(r))} · ${esc(reportTimestamp(r.created))}</option>`;
    const picker = `<label class="rep-sort-label">Compare with <select id="rep-compare-select">` +
      `<option value="">Choose a report…</option>` +
      usable.map(option).join('') +
      (blocked.length ? `<optgroup label="Can't compare">` + blocked.map(r =>
        `<option disabled>${esc(cardLabel(r))} · ${esc(compareBlocker(r))}</option>`).join('') + `</optgroup>` : '') +
      `</select></label>` +
      `<button type="button" class="btn ghost xs" id="rep-cmp-swap" ${c ? '' : 'disabled'} aria-label="A ⇄ B — swap the two reports" data-tip="Read B as A and A as B">A ⇄ B</button>`;
    const note = text => `<p class="rep-empty dim">${text}</p>`;
    let body;
    if (S.mode !== 'lines') body = note('This report predates line summaries — re-run it to compare.');
    else if (!usable.length) body = note(others.length
      ? 'No report with line summaries to compare yet.'
      : 'No second report yet. Run one for another stack, size or villain.');
    else if (!c) body = note('Pick a second report. Both are read at the ribbon point, over shared flops.');
    else if (c.error) body = note(`Can’t compare at this point: ${esc(c.error)}. Step back along the ribbon.`);
    else body = compareBody(rowsA, c);
    el.innerHTML = `<div class="rep-compare-head">${picker}</div>${body}`;
    el.querySelector('#rep-compare-select').addEventListener('change', e => setCompare(e.target.value));
    el.querySelector('#rep-cmp-swap').addEventListener('click', swapCompare);
    bindSortHeaders(el);
    el.querySelectorAll('[data-board]').forEach(r => r.addEventListener('click', () => {
      S.selected = r.dataset.board;
      renderCompare(visibleRows());
    }));
  }

  function compareBody(rowsA, c) {
    const byBoard = new Map(c.rows.map(r => [r.board, r]));
    const specA = S.report.spot, specB = c.report.spot;
    // Only chip EV is a share of the pot. Never subtract chips from prizes.
    const modeA = evMode(specA), modeB = evMode(specB);
    const sameUnits = modeA === modeB;
    const pctEv = !modeA && !modeB && specA.starting_pot !== specB.starting_pot;
    const scale = row => !pctEv ? row : {
      ...row, players: row.players.map(p => ({ ...p, ev: row.pot > 0 ? 100 * p.ev / row.pot : 0 })),
    };
    const pairs = rowsA.filter(r => byBoard.has(r.board)).map(a => ({ a: scale(a), b: scale(byBoard.get(a.board)) }));
    const labelA = titleOf(S.report.name);
    const labelB = titleOf(c.report.name);
    const diffs = spotDifferences(S.report, c.report);
    const evUnit = pctEv ? 'EV % pot' : modeA ? `${modeA.label} (bb)` : 'EV';
    const fmtEv = x => pctEv ? `${x.toFixed(1)}%` : x.toFixed(2);
    // sign shown on the rounded value, so a tiny negative never reads "−0.0"
    const signed = (x, digits) => {
      const r = +x.toFixed(digits);
      return `${r > 0 ? '+' : r < 0 ? '−' : '±'}${Math.abs(r).toFixed(digits)}`;
    };

    const head = `<div class="rep-compare-sum">` +
      `<span class="rep-cmp-tag">A</span><b>${esc(labelA)}</b><span class="rep-cmp-vs">vs</span><span class="rep-cmp-tag b">B</span><b>${esc(labelB)}</b>` +
      `<span class="dim">· ${pairs.length} shared flops of ${rowsA.length} shown${c.rows.length !== pairs.length ? ` (B has ${c.rows.length} here)` : ''}` +
      `${c.matched ? ' · B’s line matched by bet size' : ''}</span></div>` +
      `<div class="rep-compare-diff dim">${diffs.length ? `Differs: ${esc(diffs.join(' · '))}` : 'Same spot settings'}` +
      `${pctEv ? ' · EV shown as % of the pot at this point, since the starting pots differ' : ''}</div>`;
    if (!pairs.length) return head + `<p class="rep-empty dim">The two reports share no flops under this filter.</p>`;

    const aggA = aggregate(pairs.map(p => p.a)), aggB = aggregate(pairs.map(p => p.b));
    const bar = agg => agg.strat ? `<div class="cbar">${stackedBar(agg)}</div>` : `<div class="cbar rep-cmp-none dim">${esc(nodeCaption())}</div>`;
    const aggrOf = agg => agg.strat ? agg.strat.freqs.reduce((t, f, i) =>
      t + ((agg.strat.kinds[i] === 'bet' || agg.strat.kinds[i] === 'raise') ? f : 0), 0) : null;
    // per-action change, A's actions matched to B's the same way as the line
    let actionDeltas = '';
    if (aggA.strat && aggB.strat) {
      const potA = S.lineData.history[S.lineData.history.length - 1].pot;
      const potB = c.lineData.history[c.lineData.history.length - 1].pot;
      const hA = { ...aggA.strat, pot: potA }, hB = { ...aggB.strat, pot: potB };
      const colors = stratColors(aggA.strat);
      const colorsB = stratColors(aggB.strat);
      const used = new Set();
      actionDeltas = `<div class="rep-frequencies">` + revIdx(hA.actions.length).map(k => {
        const j = matchAction(hA, k, hB);
        const fa = 100 * hA.freqs[k];
        if (j < 0) return `<span><i style="background:${colors[k]}"></i>${esc(hA.actions[k])} <b>${fa.toFixed(1)}%</b> <span class="dim">(not in B)</span></span>`;
        used.add(j);
        const fb = 100 * hB.freqs[j];
        const same = hB.actions[j] === hA.actions[k] ? '' : ` <span class="dim">(B: ${esc(hB.actions[j])})</span>`;
        return `<span><i style="background:${colors[k]}"></i>${esc(hA.actions[k])} <b>${fa.toFixed(1)}% → ${fb.toFixed(1)}%</b> <span class="rep-delta-text ${fb - fa > 0.05 ? 'up' : fb - fa < -0.05 ? 'down' : ''}">${signed(fb - fa, 1)}</span>${same}</span>`;
      }).join('') + revIdx(hB.actions.length).filter(j => !used.has(j)).map(j =>
        `<span><i style="background:${colorsB[j]}"></i>${esc(hB.actions[j])} <b>${(100 * hB.freqs[j]).toFixed(1)}%</b> <span class="dim">(B only)</span></span>`).join('') + `</div>`;
    }
    const eq = (agg, p, key) => noEq(agg.players[p]) ? null : agg.players[p][key];
    const metrics = [
      ['Bet / raise', aggrOf(aggA), aggrOf(aggB), x => `${(100 * x).toFixed(1)}%`, d => signed(100 * d, 1)],
      ...(three() ? seats().filter(p => !aggA.players[p].out).flatMap(p => [
        [`${posName(p)} ${evUnit}`, sameUnits ? aggA.players[p].ev : null, aggB.players[p].ev, fmtEv, d => signed(d, pctEv ? 1 : 2)],
        // prizes leave no EQR: the equity stands in its place
        modeA || modeB ? [`${posName(p)} equity`, eq(aggA, p, 'eq'), eq(aggB, p, 'eq'), x => `${(100 * x).toFixed(1)}%`, d => signed(100 * d, 1)]
          : [`${posName(p)} EQR`, eq(aggA, p, 'eqr'), eq(aggB, p, 'eqr'), x => `${(100 * x).toFixed(0)}%`, d => signed(100 * d, 0)],
      ]) : [
      [`${posName(0)} ${evUnit}`, sameUnits ? aggA.players[0].ev : null, aggB.players[0].ev, fmtEv, d => signed(d, pctEv ? 1 : 2)],
      [`${posName(0)} equity`, eq(aggA, 0, 'eq'), eq(aggB, 0, 'eq'), x => `${(100 * x).toFixed(1)}%`, d => signed(100 * d, 1)],
      [`${posName(0)} EQR`, eq(aggA, 0, 'eqr'), eq(aggB, 0, 'eqr'), x => `${(100 * x).toFixed(0)}%`, d => signed(100 * d, 0)],
      [`${posName(1)} EQR`, eq(aggA, 1, 'eqr'), eq(aggB, 1, 'eqr'), x => `${(100 * x).toFixed(0)}%`, d => signed(100 * d, 0)],
      ]),
    ].filter(m => m[1] != null && m[2] != null);
    const overall = `<div class="rep-cmp-overall">` +
      `<div class="rep-cmp-bars"><span class="rep-cmp-tag">A</span>${bar(aggA)}<span class="rep-cmp-tag b">B</span>${bar(aggB)}</div>` +
      actionDeltas +
      `<div class="rep-cmp-stats"><span></span><b>A</b><b>B</b><b>B − A</b>` +
      metrics.map(([label, a, b, fmt, fd]) => `<span class="dim">${esc(label)}</span><span>${fmt(a)}</span><span>${fmt(b)}</span><span class="rep-delta-text ${b - a > 1e-9 ? 'up' : b - a < -1e-9 ? 'down' : ''}">${fd(b - a)}</span>`).join('') +
      `</div></div>`;

    // per-flop rows
    const rows = pairs.map(({ a, b }) => {
      const ba = aggrPct(a), bb = aggrPct(b), act = !!(stratOf(a) && stratOf(b));
      return {
        a, b, board: a.board, act,
        dbet: act ? bb - ba : 0, adbet: act ? Math.abs(bb - ba) : 0,
        ...Object.fromEntries(seats().map(p => [`dev${p}`, sameUnits ? b.players[p].ev - a.players[p].ev : null])),
        deqr0: a.players[0].eqr == null || b.players[0].eqr == null ? null : b.players[0].eqr - a.players[0].eqr,
        rank: metric(a, 'rank'),
      };
    });
    const { key, dir } = S.cmpSort;
    rows.sort((x, y) => dir * (y[key] - x[key]));
    const cellBar = row => {
      const st = stratOf(row);
      if (!st) return '';
      const colors = stratColors(st);
      return revIdx(st.freqs.length).map(i => `<div style="width:${(100 * st.freqs[i]).toFixed(1)}%;background:${colors[i]}"></div>`).join('');
    };
    // diverging bar: right/red = more betting in B, left/green = less; a
    // 50-point change fills the half-track
    const deltaCell = r => !r.act ? `<span class="cnum dim rep-delta">—</span>` :
      `<span class="cnum rep-delta" data-tip="Bet + raise frequency: A ${(100 * aggrPct(r.a)).toFixed(1)}% → B ${(100 * aggrPct(r.b)).toFixed(1)}%">` +
      `<span class="rep-delta-track"><i class="${r.dbet < 0 ? 'down' : 'up'}" style="width:${Math.min(50, 100 * Math.abs(r.dbet)).toFixed(1)}%"></i></span>` +
      `<span>${signed(100 * r.dbet, 1)}</span></span>`;
    const CAP = 200;
    const table = `<div class="rep-cmp-table"><div class="combo-row head">` +
      sortHeading('rank', 'Flop', 'cname') +
      `<span class="cbar rep-cmp-col">A strategy</span><span class="cbar rep-cmp-col">B strategy</span>` +
      sortHeading('dbet', 'Δ bet/raise', 'cnum rep-delta-head') +
      (three() ? seats() : [0]).map(p => sortHeading(`dev${p}`, `Δ ${esc(posName(p))} ${pctEv ? 'EV%' : 'EV'}`, 'cnum')).join('') +
      (three() ? '' : sortHeading('deqr0', `Δ ${esc(posName(0))} EQR`, 'cnum')) + `</div>` +
      rows.slice(0, CAP).map(r => {
        const ta = flopTooltip(r.a), tb = flopTooltip(r.b);
        return `<div class="combo-row${r.board === S.selected ? ' sel' : ''}" data-board="${esc(r.board)}">` +
          `<span class="cname mono rep-board">${boardTiles(r.board)}</span>` +
          `<span class="cbar" ${tooltipAttributes(ta)}>${cellBar(r.a)}</span><span class="cbar" ${tooltipAttributes(tb)}>${cellBar(r.b)}</span>` +
          deltaCell(r) +
          (three() ? seats().map(p => `<span class="cnum">${r[`dev${p}`] == null || r.a.players[p].out ? '—' : signed(r[`dev${p}`], pctEv ? 1 : 2)}</span>`).join('')
            : `<span class="cnum">${r.dev0 == null ? '—' : signed(r.dev0, pctEv ? 1 : 2)}</span><span class="cnum">${r.deqr0 == null || noEq(r.a.players[0]) || noEq(r.b.players[0]) ? '—' : signed(100 * r.deqr0, 0)}</span>`) + `</div>`;
      }).join('') +
      (rows.length > CAP ? `<div class="dim mono rep-cmp-more">showing ${CAP} of ${rows.length} flops — sort or filter to bring others up (the summary covers all ${rows.length})</div>` : '') +
      `</div>`;
    const deltaTip = !sameUnits ? unavailableSort('dev0')
      : modeA ? `${evTip(modeA, seats().length)} EV changes can differ for each player.`
      : three() ? '' : `${esc(posName(1))}’s EV change mirrors ${esc(posName(0))}’s (the two share the pot), so only ${esc(posName(0))}’s is shown.`;
    return head + overall +
      `<h3>BY FLOP <button type="button" class="info-dot" aria-label="What the deltas mean" data-tip="${['Δ = B − A.', deltaTip].filter(Boolean).join(' ')}">?</button></h3>` + table;
  }

  // ----- hand-category breakdown (lines mode, action nodes) -----

  const CLASS_DIMS = [['made', 'MADE HANDS', MADE_ORDER, MADE_LABELS], ['draw', 'DRAWS', DRAW_ORDER, DRAW_LABELS], ['eqa', 'EQUITY', EQA_ORDER, EQA_LABELS]];
  /** One player's classes over these flops: flop weight × the category's pair mass. */
  function poolClasses(rows, player, dim) {
    const acc = CLASS_DIMS.find(d => d[0] === dim)[2].map(() => ({ w: 0, ev: 0, eq: 0, freqs: [] }));
    for (const r of rows) {
      (r.players[player].cats?.[dim] || []).forEach((c, k) => {
        if (!acc[k]) return;
        const w = (r.weight || 1) * c.w;
        acc[k].w += w; acc[k].ev += w * c.ev; acc[k].eq += w * c.eq;
        (c.freqs || []).forEach((f, a) => { acc[k].freqs[a] = (acc[k].freqs[a] || 0) + w * f; });
      });
    }
    return acc.map(a => ({ w: a.w, ev: a.ev / (a.w || 1), eq: a.eq / (a.w || 1), freqs: a.freqs.map(f => f / (a.w || 1)) }));
  }

  function renderCategories(rows) {
    const el = els.cats;
    if (!el) return;
    el.innerHTML = '';
    const st0 = rows.map(stratOf).find(x => x);
    const withCats = rows.filter(r => r.players.some(p => p.cats));
    if (S.mode !== 'lines' || !withCats.length) { el.classList.add('hidden'); return; }
    el.classList.remove('hidden');
    const actor = st0 ? st0.actor : 0;
    const there = seats().filter(p => withCats.some(r => r.players[p].cats));   // not who has folded
    const player = there.includes(S.catPlayer) ? S.catPlayer : there.includes(actor) ? actor : there[0];
    const isActor = st0 && player === actor;
    const [, , order, labels] = CLASS_DIMS.find(d => d[0] === S.catDim);
    const acc = poolClasses(withCats, player, S.catDim);
    const total = acc.reduce((s, a) => s + a.w, 0) || 1;
    const colors = st0 ? stratColors(st0) : [];
    const head =
      `<div class="rep-cats-head">` +
      `<div class="seg">${CLASS_DIMS.map(d => `<button data-d="${d[0]}" class="${S.catDim === d[0] ? 'active' : ''}">${d[1]}</button>`).join('')}</div>` +
      `<div class="seg">${there.map(p => `<button data-p="${p}" class="${player === p ? 'active' : ''}" data-tip="${p === actor ? 'The acting player — strategy included.' : 'Not the player to act — no decision here, so no strategy.'}">${posName(p)}${p === actor ? ' · ACTING' : ''}</button>`).join('')}</div>` +
      `<span class="dim" style="font-size:10px">${esc(posName(player))}'s range at this point · pooled over ${withCats.length} flops</span>` +
      `</div>`;
    const hrow = `<div class="combo-row head">` + sortHeading('class', 'Class', 'cname', 'min-width:120px') + sortHeading('share', 'Share', 'cnum', 'min-width:52px') +
      `<span class="cbar" style="background:none">${isActor ? 'strategy' : ''}</span>` + sortHeading('ev', 'EV', 'cnum') + sortHeading('eq', 'EQ', 'cnum') + '</div>';
    const { key: sortKey, dir } = S.handSort;
    const handMetric = k => sortKey === 'share' ? acc[k].w : sortKey === 'ev' ? acc[k].ev : sortKey === 'eq' ? acc[k].eq : k;
    const ordered = order.map((key, k) => ({ key, k })).sort((a, b) => dir * (handMetric(b.k) - handMetric(a.k)));
    const body = ordered.map(({key, k}) => {
      const a = acc[k];
      if (a.w <= 0) return '';
      const share = a.w / total;
      if (share < 0.002) return '';
      const st = isActor ? { ...st0, freqs: a.freqs } : null;
      const caption = `${posName(player)} · pooled over ${withCats.length} flops`;
      const metrics = [['Range share', `${(100 * share).toFixed(1)}%`], ['EV', a.ev.toFixed(2)], ['Equity', `${(100 * a.eq).toFixed(1)}%`]];
      const tip = {
        text: `${labels[key]} · ${caption}\n` + (st ? st.actions.map((action, i) => `${action} ${(100 * st.freqs[i]).toFixed(1)}%`).join('\n') + '\n' : 'No decision for this player here.\n') + metrics.map(([label, value]) => `${label}: ${value}`).join('\n'),
        html: `<div class="rep-tip-heading"><b>${esc(labels[key])}</b><span class="dim">${esc(caption)}</span></div>` +
          (st ? `<div class="tip-rows">${strategyTooltipRows(st)}</div>` : '<div class="dim">No decision for this player here.</div>') +
          `<div class="tip-rows">${metrics.map(([label, value]) => `<span class="dim">${label}</span><span>${value}</span>`).join('')}</div>`,
      };
      const bar = isActor ? revIdx(a.freqs.length).map(i =>
        `<div style="width:${(100 * a.freqs[i]).toFixed(1)}%;background:${colors[i]}"></div>`).join('') : '';
      return `<div class="combo-row" ${tooltipAttributes(tip)}><span class="cname" style="min-width:120px">${esc(labels[key])}</span>` +
        `<span class="cnum" style="min-width:52px"><i class="rep-share" style="width:${Math.min(100, share * 100).toFixed(1)}%"></i>${(100 * share).toFixed(1)}%</span>` +
        `<span class="cbar">${bar}</span>` +
        `<span class="cnum">${a.ev.toFixed(2)}</span><span class="cnum">${(100 * a.eq).toFixed(1)}</span></div>`;
    }).join('');
    el.innerHTML = `<h3>HAND CLASSES <button type="button" class="info-dot" aria-label="How classes are weighted" data-tip="Each class is weighted by how much of it reaches this point on each flop.">?</button></h3>` + head + hrow + body;
    bindSortHeaders(el);
    el.querySelectorAll('.rep-cats-head [data-d]').forEach(b => b.addEventListener('click', () => { S.catDim = b.dataset.d; render(); }));
    el.querySelectorAll('.rep-cats-head [data-p]').forEach(b => b.addEventListener('click', () => { S.catPlayer = +b.dataset.p; render(); }));
  }

  // ----- texture groups + feature charts -----

  function stackedBar(agg) {
    if (!agg.strat) return '';
    const colors = stratColors(agg.strat);
    return revIdx(agg.strat.freqs.length).map(a =>
      `<div style="width:${(100 * agg.strat.freqs[a]).toFixed(1)}%;background:${colors[a]}"></div>`).join('');
  }

  function renderTextures(rows) {
    const el = els.textures;
    if (!el) return;
    el.innerHTML = '';
    if (!rows.length) { el.innerHTML = '<p class="rep-empty dim">No flops match this filter. Select ALL to reset.</p>'; return; }
    el.classList.remove('hidden');
    const groups = TEX.filter(([k]) => k !== 'all').map(([k, l]) => {
      const rs = rows.filter(r => texOf(r.board)[k]);
      return { k, l, n: rs.length, agg: aggregate(rs) };
    }).filter(g => g.n > 0);
    const aggr = g => g.agg.strat ? g.agg.strat.freqs.reduce((s, f, i) =>
      s + ((g.agg.strat.kinds[i] === 'bet' || g.agg.strat.kinds[i] === 'raise') ? f : 0), 0) : 0;
    const { key, dir } = S.textureSort;
    const value = g => key === 'count' ? g.n : key === 'bet' ? aggr(g) : metric({ ...g.agg, group: true }, key);
    groups.sort((a, b) => dir * (key === 'name' ? b.l.localeCompare(a.l) : value(b) - value(a)));
    el.innerHTML = `<h3>BY TEXTURE <button type="button" class="info-dot" aria-label="Texture grouping" data-tip="Groups overlap — a flop can belong to several. Strategy and EV are pooled within the current filter.">?</button><span class="rep-section-note">${rows.length} flops · click a texture name to view its flops</span></h3>` +
      // Strategy and Bet % are one quantity: one sortable heading, one arrow,
      // one sort state (the number keeps its column for alignment only).
      `<div class="combo-row head">` + sortHeading('name', 'Texture', 'cname', 'min-width:90px') + sortHeading('count', 'Flops', 'cnum', 'min-width:48px') + sortHeading('bet', 'Strategy', 'cbar') +
      `<span class="cnum" aria-hidden="true"></span>` + seatHeads() + '</div>' +
      groups.map(g =>
        `<div class="combo-row" ${tooltipAttributes(flopTooltip({ ...g.agg, group: true, label: g.l, n: g.n }))}><button type="button" class="cname rep-texture-link" style="min-width:90px" data-t="${g.k}" data-tip="Filter Table to ${g.l.toLowerCase()} (replaces the current filter)">${g.l}</button><span class="cnum" style="min-width:48px">${g.n}</span>` +
        `<span class="cbar">${stackedBar(g.agg)}</span><span class="cnum">${(100 * aggr(g)).toFixed(0)}%</span>` +
        `${seatCells(g.agg.players)}</div>`).join('');
    bindSortHeaders(el);
    el.querySelectorAll('[data-t]').forEach(r => r.addEventListener('click', () => {
      S.tex = r.dataset.t; S.display = 'table'; S.grouping = 'flops'; S.selected = null; render();
    }));
  }

  // ----- Turn cards: a turn decision by what the turn card did to the flop -----

  const turnsEl = document.getElementById('rep-turns');
  function renderTurns(rows) {
    if (!turnsEl) return;
    turnsEl.classList.toggle('hidden', !rows);
    if (!rows) { turnsEl.innerHTML = ''; return; }
    const pool = poolTurns(rows);
    if (!pool) {
      const onTurn = rows.some(r => r.street === 1 && r.strat);
      turnsEl.innerHTML = `<h3>TURN CARDS</h3><p class="rep-empty dim">${!rows.length ? 'No flops match this filter. Select ALL to reset.'
        : onTurn ? 'This report has no turn-card numbers here. They are kept for the first turn decision and the replies to it, in reports run from version 1.18 on: run it again to get them.'
        : rows.some(r => r.kind === 'chance') ? 'Click “any turn” in the action line above to reach the turn decision.'
        : 'This view reads a turn decision by what the turn card did to the flop. Walk the action line above past the flop (for example a bet, a call, then “any turn”) to see it.'}</p>`;
      return;
    }
    const who = posName(pool.actor);
    const colors = stratColors({ actions: pool.actions, kinds: pool.kinds, freqs: pool.all.freqs });
    const bar = f => revIdx(f.length).map(a => `<div style="width:${(100 * f[a]).toFixed(1)}%;background:${colors[a]}"></div>`).join('');
    const fold = pool.kinds.indexOf('fold');
    const facing = fold >= 0;
    const num = r => facing ? r.freqs[fold] : r.bets;
    const line = (r, whole) => {
      const d = r.ev[pool.actor] - pool.all.ev[pool.actor];
      const tone = whole ? '' : d > 0.05 ? 'color:#5ca65f' : d < -0.05 ? 'color:#e8484d' : '';
      return `<div class="combo-row${whole ? ' rep-turn-all' : ''}"><span class="cname" style="flex:0 0 310px">${esc(r.title)}${r.note ? ` <span class="dim rep-turn-note">${esc(r.note)}</span>` : ''}</span>` +
        `<span class="cnum" style="min-width:56px">${whole ? '' : `${(100 * r.share).toFixed(0)}%`}</span>` +
        `<span class="cbar">${bar(r.freqs)}</span><span class="cnum">${(100 * num(r)).toFixed(0)}%</span>` +
        `<span class="cnum">${(100 * r.eq[pool.actor]).toFixed(0)}%</span>` +
        `<span class="cnum" style="${tone}">${whole ? r.ev[pool.actor].toFixed(2) : Math.abs(d) < 0.005 ? '0.00' : `${d > 0 ? '+' : '−'}${Math.abs(d).toFixed(2)}`}</span></div>`;
    };
    turnsEl.innerHTML = `<h3>TURN CARDS <button type="button" class="info-dot" aria-label="About turn cards" data-tip-click data-tip="${esc(who)}'s play at this decision, by what the turn card did to the flop, over the flops shown. A card can be in two lines (an overcard that also brings a flush), so the lines do not add up to 100%. EV is shown against the average turn card.">?</button>` +
      `<span class="rep-section-note">${esc(nodeCaption())} · ${pool.flops} flops</span></h3>` +
      `<div class="combo-row head"><span class="cname" style="flex:0 0 310px">Turn card</span><span class="cnum" style="min-width:56px">Comes</span>` +
      `<span class="cbar">${esc(who)}'s play</span><span class="cnum">${facing ? 'Folds' : 'Bets'}</span><span class="cnum">${esc(who)} EQ</span><span class="cnum">${esc(who)} EV</span></div>` +
      line({ ...pool.all, title: 'Any turn card', note: '' }, true) + pool.rows.map(r => line(r, false)).join('');
  }

  // ----- Why: Browse's WHY over the report's flops -----

  const whyEl = document.getElementById('rep-why');
  function renderWhy(rows) {
    if (!whyEl) return;
    whyEl.classList.toggle('hidden', !rows);
    if (!rows) { whyEl.innerHTML = ''; return; }
    const st = rows.find(r => r.strat)?.strat;
    const facing = !!st && st.kinds.includes('fold');
    const pool = poolWhy(rows, { base: facing ? 'call' : 'check' });
    if (!pool) {
      const ran = !!S.report?.why;
      whyEl.innerHTML = `<h3>WHY</h3><p class="rep-empty dim">${!rows.length ? 'No flops match this filter. Select ALL to reset.'
        : ran ? `The reasons are kept where each player first bets: ${esc(posName(0))}'s first decision, and ${esc(posName(1))}'s after a check. Walk the action above back to one of those.`
        : 'This report was run without the reasons. Tick “Explain the bets (WHY)” under New report and run it again to see why each kind of hand bets.'}</p>`;
      return;
    }
    const who = posName(st.actor);
    const base = facing ? 'call' : 'check';
    const leftTip = `On these flops ${esc(who)} hardly ever makes the bet (under 5% of the time), so there is no bet to explain. ` +
      `A report from before version 1.21 also leaves out the flops where ${esc(who)} hardly ever ${base}s: run it again to have those in.`;
    if (!pool.n) {
      whyEl.innerHTML = `<h3>WHY ${esc(who).toUpperCase()} BETS</h3><p class="rep-empty dim">No reasons to show on these ${pool.left} flops ` +
        `<button type="button" class="info-dot" aria-label="Why no reasons" data-tip-click data-tip="${leftTip}">?</button></p>`;
      return;
    }
    const bar = shares => GAINS.map(n => `<div style="width:${(100 * shares[n]).toFixed(1)}%;background:${WHY_COLORS[n]}" data-tip="${partLabel(n, { told: pool.told })} ${(100 * shares[n]).toFixed(0)}%"></div>`).join('');
    const words = r => r.quiet ? '<span class="dim">Mostly checks.</span>'
      // a kind of hand has a kind of bet; flops and the whole range mix several
      : (r.own != null && r.gains.length ? `<b>${typeLabel(betType(r.parts, { own: r.own, told: pool.told, base }), { act: facing ? 'raise' : 'bet' })}.</b> ` : '') +
        r.gains.map(g => `<b style="color:${WHY_COLORS[g.part]}">${partLabel(g.part, { own: r.own ?? null, told: pool.told })}:</b> ${esc(g.text)}`).join('. ') + (r.gains.length ? '.' : '') +
        (r.cost ? ` <span class="dim">Cost: ${esc(r.cost.text)}.</span>` : '');
    const size = s => (/\((\d+(?:\.\d+)?%)\)/.exec(s.label) || [])[1] || (/^all-?in/i.test(s.label) ? 'all-in' : s.label);
    const sizes = pool.sizes.map(s => `${esc(size(s))} on ${s.flops}`).join(', ');
    const head = (first, second) => `<div class="combo-row head"><span class="cname" style="flex:0 0 250px;text-align:left">${first}</span>` +
      `<span class="cnum" style="min-width:64px">${second}</span><span class="cbar rep-why-bar">Reasons</span><span class="rep-why-words">In words</span></div>`;
    const row = (name, r, link = '') => `<div class="combo-row">${link || `<span class="cname" style="flex:0 0 250px;text-align:left">${name}</span>`}` +
      `<span class="cnum" style="min-width:64px">${(100 * r.bet).toFixed(0)}%</span>` +
      `<span class="cbar rep-why-bar">${r.quiet ? '' : bar(r.shares)}</span><span class="rep-why-words">${words(r)}</span></div>`;
    whyEl.innerHTML =
      `<h3>WHY ${esc(who).toUpperCase()} BETS <button type="button" class="info-dot" aria-label="About this view" data-tip-click data-tip="What the bet gains over the ${facing ? 'call' : 'check'}, split as in Browse's WHY and added up over the flops shown. On each flop the bet explained is the size ${esc(who)} uses most there (${sizes} flops). “Main bet” is how often a kind of hand makes that bet.">?</button>` +
      `<span class="rep-section-note">${esc(nodeCaption())} · ${pool.n} flops${pool.left ? ` · ${pool.left} left out ` +
        `<button type="button" class="info-dot" aria-label="Why flops are left out" data-tip-click data-tip="${leftTip}">?</button>` : ''}</span></h3>` +
      `<div class="rep-why-key">${keyHtml(gainsKey({ told: pool.told, base }))}</div>` +
      head('All flops', 'Main bet') + row('The whole range', pool.all) +
      (pool.flops.length ? `<h3 class="rep-why-sub">BY KIND OF FLOP</h3>` + head('Flops', 'Main bet') +
        pool.flops.map(f => row('', f, `<button type="button" class="cname rep-texture-link" style="flex:0 0 250px;text-align:left" data-t="${f.key}" data-tip="Show only these flops">${esc(f.name[0].toUpperCase() + f.name.slice(1))} flops <span class="dim rep-turn-note">${f.n}</span></button>`)).join('') : '') +
      `<h3 class="rep-why-sub">BY KIND OF HAND</h3>` + head(`${esc(who)} holds`, 'Main bet') +
      pool.hands.map(h => row(`${esc(h.title)} <span class="dim rep-turn-note">${(100 * h.share).toFixed(0)}% of range</span>`, h)).join('');
    whyEl.querySelectorAll('[data-t]').forEach(b => b.addEventListener('click', () => { S.tex = b.dataset.t; render(); }));
  }

  function renderFeatures(rows) {
    const el = els.features;
    if (!el) return;
    el.innerHTML = '';
    const st0 = rows.map(stratOf).find(x => x);
    if (!rows.length || !st0) { el.classList.add('hidden'); return; }
    el.classList.remove('hidden');
    const aggr = agg => agg.strat ? agg.strat.freqs.reduce((s, f, i) =>
      s + ((agg.strat.kinds[i] === 'bet' || agg.strat.kinds[i] === 'raise') ? f : 0), 0) : 0;
    const charts = [
      { title: 'BY HIGH CARD', groups: ['A', 'K', 'Q', 'J', 'T', '9', '8', '7-'].map(l => [l, r => {
        const hi = texOf(r.board)._rs[0];
        return l === '7-' ? hi <= 5 : RANKS[hi] === l;
      }]) },
      { title: 'BY PAIRING', groups: [['unpaired', r => !texOf(r.board).paired], ['paired', r => texOf(r.board).paired]] },
      { title: 'BY SUITS', groups: [['rainbow', r => texOf(r.board).rainbow], ['two-tone', r => texOf(r.board).twotone], ['monotone', r => texOf(r.board).mono]] },
      { title: 'BY CONNECTEDNESS', groups: [['connected (span ≤4)', r => { const t = texOf(r.board); return !t.paired && t._span <= 4; }],
        ['medium (5–8)', r => { const t = texOf(r.board); return !t.paired && t._span >= 5 && t._span <= 8; }],
        ['wide (9+)', r => { const t = texOf(r.board); return !t.paired && t._span >= 9; }]] },
    ];
    const actorName = posName(st0.actor);
    const evOf = three() ? st0.actor : 0;   // with three the first player may have folded
    el.innerHTML = `<h3>${esc(actorName)} AGGRESSION BY FLOP FEATURE <button type="button" class="info-dot" aria-label="What this chart pools" data-tip="Bet + raise frequency of the acting player, pooled within each feature group; ${esc(posName(evOf))}’s EV beside it.">?</button></h3>` +
      `<div class="rep-feat-grid">` + charts.map(ch => {
        const rowsHtml = ch.groups.map(([label, pred]) => {
          const rs = rows.filter(pred);
          if (!rs.length) return '';
          const agg = aggregate(rs);
          const a = aggr(agg);
          return `<div class="rep-feat-row" ${tooltipAttributes(flopTooltip({ ...agg, group: true, label, n: rs.length }))}>` +
            `<span class="rep-feat-label">${esc(label)}</span><span class="rep-feat-bar"><i style="width:${(100 * a).toFixed(1)}%"></i></span>` +
            `<span class="rep-feat-num">${(100 * a).toFixed(0)}%</span><span class="rep-feat-ev dim">${agg.players[evOf].ev.toFixed(2)}</span></div>`;
        }).join('');
        return rowsHtml ? `<div class="rep-feat"><div class="rep-feat-title">${ch.title}<span class="dim"> · bet % · ${esc(posName(evOf))} EV</span></div>${rowsHtml}</div>` : '';
      }).join('') + `</div>`;
  }

  updateVillainGate();
  refreshLibrary().then(() => {
    const last = stored(LAST_KEY);
    if (last && !S.report && !bestSize.name && !S.loadingName && libraryNames.includes(last)) loadReport(last);
    else if (last && !S.report && !bestSize.name && !S.loadingName && !street.name)
      street.loaded.then(() => { if (!S.report && !S.loadingName && street.list().some(m => m.name === last)) openStreet(last); });
  });
  pollStatus();
  showForm();
  return { refreshLibrary, openReport: loadReport, showForm, buildStreetReport };
}
