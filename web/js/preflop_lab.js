// PREFLOP LAB — UI for the multiway preflop solver (equity-model postflop).
// Build a game (any limps/sizes/players), solve it, walk the action tree with
// an action ribbon, and export a heads-up or three-way flop node straight into
// the postflop solver's SETUP.

import { api } from './api.js';
import { createPositionSizing, usesSituationalSizes } from './preflop_sizing.js';
import { positionsFor, seatNameAt, straddleLabel } from './seat_names.js';
import { fileKey, writtenOver } from './file_name.js';
import { DELETE_SAVES_LEVEL, deleteQuestion, deletedText, saveLine } from './saves_list.js';
import { unsupportedPreflopFeatures } from './version.js';
import { createSeatStacks } from './preflop_stacks.js';
import { createIcmControls } from './preflop_icm.js';
import { RARE_STEP, HOW_LABEL, frequencyText, frequencyDetail, lineStatus, lineNote, lineNoteText, segmentLevels } from './preflop_reach.js';
import { studyTarget, studyGuide, studyEditorHint } from './preflop_study.js';
import { publishedIteration, publicationKey, isPreview, previewTip, supportsEarlyPreview, earlyPreviewRequest } from './preflop_preview.js';
import { labSegments } from './lab_context.js';
import { cellInfo } from './cards.js';
import { initRangeCopy, classEntries } from './range_copy.js';
import { createHandLine } from './hand_line.js';
import { paintGridText } from './cell_text.js';
import { actionText, formatPreflopView } from './preflop_actions.js';
import { classAt, createPreflopLocks, discardMessage, lockStamp, LOCK_SERVER_LEVEL } from './preflop_locks.js';
import { createEvGrid } from './preflop_ev_grid.js';
import { blindPosts, gameWithoutBlinds, noBlinds, smallBlindBb, unraisedWinner } from './preflop_blinds.js';
import { createStraddle, preflopOrder, straddleConfig, straddleSeats } from './preflop_straddle.js';
import { coldCallConfig, createColdCalls, usesColdCalls } from './preflop_cold_calls.js';
import { createLimps, limpConfig, usesLimpSeats } from './preflop_limps.js';
import { renderModelEvidence, renderEvidenceLink } from './model_evidence.js';
import { editPostflopBoxes, hasContextualBetting, postflopBoxes, usualFoldToPot } from './postflop_context.js';
import { defaultGame } from './rangelab_ref.js';
import { rangeFolder } from './range_folder_window.js';
import { folderView } from './range_folder.js';
import { initPreflopTrust } from './preflop_trust.js';
import { createLeafNet, NEW_GAME_MODEL, valueTip } from './preflop_leafnet.js';
import { blockersConfig, blockersTag } from './preflop_blockers.js';
import { nextHandsTag, withNextHands } from './preflop_ahead.js';
import { anteBy, anteConfig, anteOf, usesBbAnte } from './preflop_ante.js';
import { createSplashBox, usesSplash } from './preflop_splash.js';
import { createSideGame, usesSevenDeuce, usesSideGame } from './preflop_side_game.js';
import { JAM_PCT_DEFAULT, jamConfig, jamPct, jamPctOf, scenarioJamPct } from './preflop_jam.js';
import { BRUSH_ACTIONS, DRAW_ORDER, pureBrush, setShare, brushParts, handBrush, brushText, rangeTotals, copyChart, pasteChart,
  wheelActions, nudgeHand, rememberMix, mixBrush, sameMix, holdHands, setHeldHands } from './preflop_brush.js';
import { RAKE_TYPE_TIPS, effectiveRakeType, rakeTypeConfig, rakeTypeOf, scenarioRakeType, usesThreeBetRake } from './preflop_rake.js';
import { estimateView } from './preflop_memory.js';
import { SITE_SCENARIOS } from './preflop_sites.js';
import { scenarioGame } from './preflop_scenarios.js';
import { adaptiveFrom } from './model_defaults.js';
import { statusChips as chipsFor, isStopping, runningLabel, endedLabel, noChart } from './preflop_status.js';
import { actionKeys, pressed, walkByKeys } from './line_keys.js';

// Same key as the Browse matrix (browse.js): fold blue, check/call green,
// raises in the postflop bet reds — small / medium / large by size rank,
// jams in the overbet shade.
const COLORS = { fold: '#4a78c9', check: '#5ca65f', call: '#5ca65f' };
const RAISE_SHADES = ['#e8484d', '#c24346', '#a23a3d', '#7c3135'];
// The balanced model alone: games built with it through the API, and
// tournament games from before 1.44.0.
const DEFAULT_REALIZATION = 'balanced';
// What a new game uses: balanced plus the learned flop correction.
const LEARNED_REALIZATION = 'leafnet';
const currentModel = (m) => m === DEFAULT_REALIZATION || m === LEARNED_REALIZATION;
// Where a browser kept the old "learned flop values" tick; no longer read.
const OLD_LEARNED_STORE = 'pfl-leaf';

// One window-level pointer release for the paint grid: a handler registered
// per editor open would pile up one more copy on every open.
let onPaintRelease = null;
// The chart taken with "copy" in the player editor: { chart, from, who }. It
// lives here so it outlasts the editor and can go to another tab or player.
let chartClip = null;
// The mixes painted lately, newest first, kept across visits: a click on one
// gives that brush again.
const RECENT_MIXES_KEY = 'gtopen-pfe-recent-mixes';
let recentMixes = [];
try { recentMixes = rememberMix(JSON.parse(localStorage.getItem(RECENT_MIXES_KEY) || '[]'), null); } catch { recentMixes = []; }
// A wheel turn that is scrolling the page must not start changing hands when
// the grid slides under the pointer: the time of the last turn that scrolled.
let lastScrollWheel = -1e9;
window.addEventListener('wheel', e => {
  if (!(e.target instanceof Element && e.target.closest('#pfl-paint .cell'))) lastScrollWheel = performance.now();
}, { capture: true, passive: true });
window.addEventListener('mouseup', () => { if (onPaintRelease) onPaintRelease(); });

const CHIP_STYLE = 'display:inline-block;padding:1px 6px;border:1px solid var(--line2);' +
  'border-radius:9px;font-size:10px;line-height:1.5;white-space:nowrap';

// How players really size raises: 1 bb more per limper, a re-raise adds the
// callers' money, and 3-bets are 3x in position, 4x out of position. The
// built-in scenarios use it; a scenario saved without these keys has them off.
const REAL_SIZES = { limperExtra: '1', callerMoney: true, multOop: '4' };

const PRESETS = [
  {
    name: 'HU 10bb push/fold',
    players: 2, stack: 10, opens: '', mult: '', maxRaises: 1, jamPct: JAM_PCT_DEFAULT,
    limp: false, allin: true, ante: 0, rakePct: 0, rakeCap: 0,
  },
  {
    name: 'HU 25bb: limp, raise, jam',
    players: 2, stack: 25, opens: '2,2.5', mult: '3', maxRaises: 3, jamPct: JAM_PCT_DEFAULT,
    limperExtra: '1',
    limp: true, allin: true, ante: 0, rakePct: 0, rakeCap: 0,
  },
  {
    name: '6-max 100bb low-stakes: limps + 5% rake',
    players: 6, stack: 100, opens: '2.5,4', mult: '3', maxRaises: 3, jamPct: JAM_PCT_DEFAULT,
    ...REAL_SIZES, laterMult: '2.3', laterOop: '2.7',
    limp: true, allin: false, ante: 0, rakePct: 5, rakeCap: 3,
  },
  {
    name: '8-max 150bb $2/2: limps + 10%, 8.5 cap rake', smallBlind: 2, bigBlind: 2,
    players: 8, stack: 150, opens: '7.5,10', mult: '3', maxRaises: 2, jamPct: JAM_PCT_DEFAULT,
    ...REAL_SIZES,
    limp: true, allin: false, ante: 0, rakePct: 10, rakeCap: 8.5,
  },
  {
    name: '8-max 150bb $2/5: limps + 10%, 9 cap rake', smallBlind: 2, bigBlind: 5,
    players: 8, stack: 150, opens: '3,4', mult: '3', maxRaises: 2, jamPct: JAM_PCT_DEFAULT,
    ...REAL_SIZES,
    limp: true, allin: true, ante: 0, rakePct: 10, rakeCap: 9,
  },
  {
    name: '8-max 200bb $2/5: limps + 5%, 2.2 cap rake', smallBlind: 2, bigBlind: 5,
    players: 8, stack: 200, opens: '3,4', mult: '3', maxRaises: 2, jamPct: JAM_PCT_DEFAULT,
    ...REAL_SIZES,
    limp: true, allin: false, ante: 0, rakePct: 5, rakeCap: 2.2,
  },
  // one per stake of each big online site, with the site's own rake
  ...SITE_SCENARIOS,
];

export function initPreflopLab({ els, onExport, onExport3, toast, gotoSetup }) {
  // The big blind is 1 bb, or 0 at a table where nobody posts a blind.
  const blinds = () => ({ smallBlind: +els.smallBlind.value, bigBlind: +els.bigBlind.value > 0 ? 1 : 0 });
  const seatsFor = n => positionsFor(n, !noBlinds(blinds()));
  // Without blinds the table has other seats, and everyone pays the ante. This
  // comes before the controls below: they read it when the players change.
  let bare = false;
  let bbPaid = false; // who paid the ante, for when there is a big blind again
  function syncBlinds() {
    bare = noBlinds(blinds());
    els.anteBy.disabled = bare;
    if (bare && els.anteBy.value === 'bb') { els.anteBy.value = 'each'; bbPaid = true; }
    else if (!bare && bbPaid) { els.anteBy.value = 'bb'; bbPaid = false; }
  }
  function setBlinds(smallBlind, bigBlind) {
    els.smallBlind.value = smallBlind;
    els.bigBlind.value = bigBlind;
    bbPaid = false;
    syncBlinds();
  }
  els.players.addEventListener('change', syncBlinds);
  const positionSizing = createPositionSizing(els, seatsFor, () => estSoon());
  const seatStacks = createSeatStacks(els, seatsFor, () => estSoon());
  const straddle = createStraddle(els, seatsFor, () => { limps.render(); coldCalls.render(); estSoon(); });
  // who may limp and who may cold call: the blinds and the straddle decide who can
  const table = () => ({ positions: seatsFor(+els.players.value),
    scenario: { ...blinds(), ...straddle.scenario() } });
  const limps = createLimps({ all: els.limps, box: els.limpSeats, players: els.players }, table, () => estSoon());
  const coldCalls = createColdCalls({ all: els.coldCalls, box: els.coldCallSeats, players: els.players }, table, () => estSoon());
  for (const el of [els.smallBlind, els.bigBlind]) el.addEventListener('input', () => {
    if (noBlinds(blinds()) === bare) return limps.render();
    // the table has other seats now, as when the number of players changes
    els.players.dispatchEvent(new Event('change'));
    syncAnteBy();
  });
  els.bigBlind.addEventListener('change', () => { els.bigBlind.value = blinds().bigBlind; });
  localStorage.removeItem(OLD_LEARNED_STORE);
  // The splash box and the side game give way to tournament payouts: a tournament has neither.
  const splashBox = createSplashBox(els.splash);
  const sideGame = createSideGame({ select: els.sideGame, box: els.sideGameBox, players: els.players }, seatsFor, () => estSoon());
  const syncCashOnly = () => {
    const payouts = 'icm' in icmControls.scenario();
    splashBox.hold(payouts);
    sideGame.hold(payouts);
  };
  const icmControls = createIcmControls(els, seatsFor, () => { syncCashOnly(); estSoon(); }, seatStacks, () => leafNets.three());
  syncCashOnly();
  const leafNets = createLeafNet();
  // a new game prices three-player flops with the three-player net only on a server that knows it
  // and has blockers in a tournament game only on one that takes the two together
  let serverLevel = 0;
  const legacyServer = () => serverLevel > 0 && serverLevel < LOCK_SERVER_LEVEL;
  const onServer = info => {
    serverLevel = info?.server_level ?? 0;
    leafNets.server(info); icmControls.server(info);
    els.deleteGame.classList.toggle('hidden', serverLevel < DELETE_SAVES_LEVEL);
  };
  const versionReady = api.version().then(onServer).catch(() => onServer(null));
  // hero mode's trust dial, fed by every status poll
  const trustDial = els.trust ? initPreflopTrust(els.trust, {
    toast, positions: () => S.positions || [],
    applyTrust: async (t, requiredStamp = null) => {
      if (heroBusy) throw new Error('Wait for the table change to finish.');
      heroBusy++;
      try { await modelWrite(expected => api.pfTrust(t, expected), requiredStamp); }
      finally { heroBusy--; startPolling(); }
    },
  }) : null;
  // Both chart sources are read-only. Each source keeps its own line.
  const canon = {
    source: 'solve', lines: {}, summary: null, tag: null, variant: null, depth: null,
    get on() { return this.source !== 'solve'; },
    get folder() { return this.source === 'folder'; },
  };
  // Early strategy previews are always on (a learned strategy after 2
  // iterations, then every 10): the PREVIEW tag above the grid marks them,
  // so there is no switch. An older server without them shows the first
  // strategy at its accuracy checkpoint.
  let earlyPreviews = false;
  const previewCapability = api.pfCapabilities().then(caps => {
    earlyPreviews = supportsEarlyPreview(caps);
    return earlyPreviews;
  }).catch(() => false);
  // A line that is not solved gets a small warning icon above its chart;
  // its tooltip holds the explanation (hover, focus, click or tap).
  const reachWarning = document.createElement('button');
  reachWarning.type = 'button';
  reachWarning.className = 'pfl-reach-warning hidden';
  reachWarning.dataset.tipClick = '';
  reachWarning.innerHTML = '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">' +
    '<path d="M8 1.8 14.8 13.8H1.2z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>' +
    '<path d="M8 6.2v3.6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>' +
    '<circle cx="8" cy="11.7" r=".85" fill="currentColor"/></svg>';
  let refreshCopyMenu = () => {}; // an open "copy range" menu follows the chart
  // "How to study this line": a link beside that icon opens the
  // by-hand steps under it (web/js/preflop_study.js writes the words; the user does the steps).
  const studyOpen = document.createElement('button');
  studyOpen.type = 'button';
  studyOpen.className = 'pfl-study-open hidden';
  studyOpen.textContent = HOW_LABEL;
  studyOpen.setAttribute('aria-expanded', 'false');
  studyOpen.setAttribute('aria-controls', 'pfl-study');
  els.nodeEvidence.before(reachWarning, studyOpen);
  const studyPanel = document.createElement('div');
  studyPanel.id = 'pfl-study';
  studyPanel.className = 'pfl-study hidden';
  studyPanel.setAttribute('role', 'region');
  studyPanel.setAttribute('aria-label', HOW_LABEL);
  els.nodeTitle.parentElement.after(studyPanel);
  const S = {
    built: false,
    noGame: false,  // the server said that it holds none
    formCfg: null,  // visible settings at build/load; independent of saved model metadata
    builtCfg: null, // actual engine config, including a loaded game's original model
    staleGame: false, // the game on screen is not the server's: 'gone' (GTOpen was restarted) or 'other' (another one is open)
    savedStamp: null, // revision that is on the disk: SAVE GAME, a load, or the server says so
    savedName: null,  // on-disk name shown in the save chip
    cursor: [],     // action indices to the node being VIEWED
    lineP: [],      // the full line (cursor is always a prefix of it)
    lineHist: null, // /api/preflop/node history for lineP (ribbon source)
    view: null,
    polling: null,
    positions: [],
    cells: [],      // persistent 13x13 cell divs (same markup as Browse)
    colors: [],
    rangeSeat: 0,   // whose arriving range the grid shows at terminals
    lastState: null, // last solver state seen by poll (drives the progress bar)
    gap0: null,      // first measured BR gap of the current run (progress scale)
    runPct: 0,       // monotonic progress within the current run
    model: null,     // per-seat {mode, profile, implied, label}; hero seat
    applied: null,   // last model actually sent to the solver (drives 🔒)
    appliedSeatSigs: [], // per-seat signatures of what the engine has
    appliedPostflopSigs: [], // tendencies travel with the table but do not reset learning
    syncingSeats: false, // a newer status needs its matching session before APPLY
    solveFrom: null, // revision on which our accepted SOLVE started
    appliedHero: null,   // hero seat the ENGINE actually has (null = off, undefined = read failed)
    heroPending: false,  // hero chosen but deferred until a solve exists
    lastApplyWasSolve: false, // the badge reads "applied with this solve"
    activeModel: null, // value model of the built/loaded game
    multiwayModel: null, // multiway equity version reported by the engine
    engineFrozen: null,  // engine-truth frozen mask from /status, if reported
    solveRunning: false, // mirrors status "running" (table changes refused)
    stopRequested: false, // STOP clicked here and the solve has not ended yet
    runBase: null,   // solver iteration count when the current run started
    runStart: null,  // wall-clock start of the current run (for the timer)
    lastGaps: null,  // per-seat BR gaps from the last checkpoint (bleeds)
    editSeat: null,  // seat open in the profile editor
    editBucket: 0,
    brush: pureBrush('call'), // what a click paints: a mix of call / raise / jam, the rest folds
    painting: false,
  };
  let ARCHETYPES = [];
  let SAVED_PROFILES = [];
  api.pfArchetypes().then(a => { ARCHETYPES = a; renderModel(); }).catch(() => {});
  api.pfProfiles().then(p => { SAVED_PROFILES = p; renderModel(); }).catch(() => {});

  // escape user-supplied text (profile/saved-game names) before
  // interpolating into innerHTML or attribute strings
  const esc = s => String(s).replace(/[&<>"']/g, c =>
    ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  // ----- step rail: numbered steps follow the range source -----
  // Charts skip build/solve/model. A folder has no pot or stack to send.
  const stepEls = {};
  {
    const wanted = [
      ['charts', /^1\s*·\s*CHOOSE THE CHARTS/i],
      ['scenario', /^1\s*·\s*SET UP/i],
      ['build', /^2\s*·\s*BUILD/i],
      ['solve', /^3\s*·\s*SOLVE/i],
      ['model', /^4\s*·\s*MODEL/i],
      ['walk', /^5\s*·\s*SET UP THE PREFLOP/i],
      ['send', /^6\s*·\s*SEND/i],
    ];
    for (const el of document.querySelectorAll('#view-preflop .pfl-step')) {
      const text = el.textContent.trim();
      const hit = wanted.find(([, re]) => re.test(text));
      if (hit && !stepEls[hit[0]]) stepEls[hit[0]] = el;
    }
  }
  const STEP_LABELS = { scenario: 'SCENARIO', build: 'BUILD', solve: 'SOLVE', model: 'MODEL', walk: 'WALK', send: 'SEND', charts: 'CHARTS' };
  const RAIL = {
    solve: ['scenario', 'build', 'solve', 'model', 'walk', 'send'],
    canonical: ['charts', 'walk', 'send'],
    folder: ['charts', 'walk'],
  };
  const railOrder = () => RAIL[canon.source];
  function renderStepRail() {
    const order = railOrder();
    for (const [key, el] of Object.entries(stepEls)) {
      const at = order.indexOf(key);
      el.classList.toggle('hidden', at < 0);
      if (at < 0) continue;
      el.textContent = `${at + 1} · ${STEP_LABELS[key]}`;
      // the rail names the step; the panel below carries the detail
      delete el.dataset.tip;
      el.removeAttribute('tabindex');
    }
  }

  // ----- save state chip (the button says when it can run, the chip why) -----
  const saveChip = document.createElement('div');
  saveChip.id = 'pfl-save-state';
  saveChip.className = 'dim mono';
  saveChip.style.cssText = 'font-size:10px;margin-top:4px;display:flex;gap:5px;align-items:center;flex-wrap:wrap';
  els.saveGame.closest('.btn-row').after(saveChip);
  const saveStamp = () => lockBox.stamp || 'legacy';
  const gameSaved = () => S.savedStamp === saveStamp();
  /** What to call the built game. (The form can hold another one by now.) */
  const gameName = () => `${S.positions.length}-max ${JSON.parse(S.builtCfg).stack}bb`;
  /** The server's word on it: the save that holds this very game, or null.
   *  It knows what another window saved or solved, and of a file that is
   *  gone. An older one says nothing. */
  function takeSaved(name) {
    const stamp = name === null ? null : saveStamp();
    if (name === undefined || (stamp === S.savedStamp && name === S.savedName)) return;
    S.savedStamp = stamp;
    S.savedName = name;
    renderSaveState();
  }
  function renderSaveState() {
    saveChip.classList.toggle('hidden', canon.on);
    els.saveGame.classList.toggle('hidden', canon.on);
    if (canon.on) return;
    const solved = S.built && !S.staleGame && lastIter >= 1;
    els.saveGame.disabled = !solved;
    if (!solved) {
      saveChip.textContent = S.staleGame ? 'nothing to save · that game is closed'
        : S.built ? 'no solve yet · SAVE needs one' : 'nothing built yet';
      saveChip.dataset.tip = 'A save stores the solved strategies.';
      return;
    }
    const name = gameSaved() && S.savedName ? S.savedName : gameName();
    saveChip.innerHTML = `<span>${esc(name)}</span><span>·</span><span>iter ${lastIter}</span><span>·</span>` +
      `<b style="color:${gameSaved() ? '#8fbf8a' : '#e4c377'}">${gameSaved() ? 'saved' : 'unsaved'}</b>`;
    saveChip.dataset.tip = gameSaved()
      ? 'On disk. Solving, editing a lock or changing the table makes it unsaved.'
      : 'Not on disk. SAVE writes the current solution.';
  }

  // ----- export card: preconditions + what is sent, in one place -----
  const exportCard = document.createElement('div');
  exportCard.id = 'pfl-export-card';
  exportCard.style.cssText = 'margin-top:6px;padding:8px;border:1px solid var(--line2);border-radius:4px;font-size:11px;line-height:1.5';
  els.exportBtn.after(exportCard);
  const exportBody = document.createElement('div');
  exportCard.append(exportBody, els.exportBtn);
  els.exportBtn.textContent = 'SEND';
  function renderExportCard(continuation = null) {
    exportCard.classList.toggle('hidden', canon.folder);
    els.exportState.classList.toggle('hidden', canon.folder);
    if (canon.folder) { els.exportBtn.disabled = true; return; }
    const v = S.view;
    if (!v) {
      exportBody.innerHTML = `<div class="pfl-step" style="margin:0 0 4px">POSTFLOP SETUP</div>` +
        `<div><span style="color:#c96a5f">\u2717</span> flop reached</div>` +
        `<div><span style="color:#c96a5f">\u2717</span> two or three players</div>` +
        `<div><span style="color:#c96a5f">\u2717</span> strategy at iter \u2265 2</div>`;
      els.exportBtn.disabled = true;
      return;
    }
    const flop = v.kind === 'pot_share';
    const live = flop ? v.positions.filter((_, i) => v.live[i]) : [];
    const shown = seatShown();
    // exportable is false both for a multiway flop and when the engine has no
    // published strategy at this point (a table change resets it), so the two
    // preconditions are named separately: an unsolved point is not "not
    // heads-up".
    const three = !canon.on && !!v.exportable3;
    const headsUp = flop && live.length === 2;
    const two = headsUp && !!v.exportable && !three;
    const hasStrategy = canon.on ? !!v.exportable : !v.strategy_note;
    const strategyReady = canon.on ? !!v.exportable : hasStrategy && lastIter >= 2;
    // what the postflop solver gets: chips still behind the shallowest live
    // seat (SPR × pot), not the game's starting stack or the chart's depth
    const stack = v.spr != null ? v.spr * v.pot : canon.on ? v.game?.depth : (!canon.on && S.builtCfg ? JSON.parse(S.builtCfg).stack : null);
    const chipsBehind = stack == null || Number(stack) > 1e-9;
    const ready = !!(flop && (two || three) && strategyReady && chipsBehind);
    els.exportBtn.disabled = !ready;
    els.exportBtn.dataset.dest = three ? '3-way' : '2-way';
    const tick = (ok, label) => `<div><span style="color:${ok ? '#8fbf8a' : '#c96a5f'}">${ok ? '\u2713' : '\u2717'}</span> ${label}</div>`;
    const cfg = !canon.on && S.builtCfg ? JSON.parse(S.builtCfg) : {};
    const dest = !flop ? 'POSTFLOP SETUP'
      : three ? 'POSTFLOP · 3-WAY'
      : live.length === 2 ? 'POSTFLOP · 2-WAY'
      : `POSTFLOP · ${live.length}-WAY`;
    const rows = [];
    if (flop) {
      rows.push(['ranges', live.map(shown).join(' · ')]);
      rows.push(['pot', `${v.pot.toFixed(1)} bb`]);
      if (stack != null) rows.push(['stack', `${Number(Number(stack).toFixed(2))} bb`]);
      const rakePct = canon.on ? Number(els.canonRakePct.value) || 0 : Number(cfg.rake_pct) || 0;
      const rakeCap = canon.on ? Number(els.canonRakeCap.value) || 0 : Number(cfg.rake_cap) || 0;
      rows.push(['rake', rakePct ? `${rakePct}%${rakeCap ? ` · cap ${rakeCap} bb` : ' · uncapped'}` : 'none']);
      if (canon.on) rows.push(['source', 'Pre-solved GTO chart']);
      else rows.push(['models', live.map(p => {
        const i = S.positions.indexOf(p);
        const m = i >= 0 ? S.model?.seats[i] : null;
        return m && m.mode === 'ruled' ? `${shown(p)} ${m.label}` : `${shown(p)} solver`;
      }).join(' · ')]);
      let aggressor = null;
      takenSteps(S.cursor.length).forEach(st => { if (st.kind === 'raise' || st.kind === 'jam') aggressor = st.pos; });
      rows.push(['aggressor', shown(aggressor) || 'none']);
    }
    // the single reason the export is not ready, in the order the checks run
    const why = !ready && flop
      ? v.side_pots?.length
        ? 'This flop has side pots — the postflop solver starts from one pot with chips behind.'
        : live.length > (canon.on ? 2 : 3)
          ? `${canon.on ? 'Charts can send a flop with two players only' : 'The postflop solvers take two or three players'}; this line reaches the flop <b>${live.length}-way</b>.`
          : !chipsBehind
            ? 'Nobody has chips behind — the postflop solver needs a stack to bet.'
            : ''
      : '';
    exportBody.innerHTML =
      `<div class="pfl-step" style="margin:0 0 4px">${dest}</div>` +
      (canon.on
        ? tick(flop, 'flop reached') + tick(!!v.exportable, 'pre-solved GTO chart')
        : tick(flop, 'flop reached') + tick(headsUp || three, three ? 'three players' : headsUp ? 'two players' : 'two or three players') +
          tick(strategyReady, hasStrategy
            ? `strategy at iter \u2265 2 · iter ${Math.max(0, lastIter)}`
            : 'no solved strategy at this point') +
          tick(chipsBehind, 'chips behind')) +
      (rows.length ? `<dl style="display:grid;grid-template-columns:auto 1fr;gap:1px 10px;margin:6px 0 0">` +
        rows.map(([k, val]) => `<dt class="dim" style="margin:0">${k}</dt><dd style="margin:0;text-align:right">${esc(String(val))}</dd>`).join('') +
        `</dl>` : '') +
      (why ? `<div class="dim" style="margin-top:6px">${why}</div>` : '') +
      (!ready && flop && !strategyReady && hasStrategy && !canon.on ? `<div class="dim" style="margin-top:6px">Solve to iteration 2 first.</div>` : '');
    if (!ready && flop && live.length > 2) {
      const b = document.createElement('button');
      b.className = 'btn ghost xs';
      b.textContent = 'GO TO SETUP \u2192';
      b.addEventListener('click', gotoSetup);
      exportBody.append(b);
    }
    if (continuation) exportBody.appendChild(continuation);
  }

  // ----- status chips: what the progress bar and the size line do not say (preflop_status.js) -----
  const statusChips = document.createElement('div');
  statusChips.style.cssText = 'display:flex;flex-wrap:wrap;gap:3px 6px;align-items:center';
  const statusWarn = document.createElement('div');
  statusWarn.id = 'pfl-status-warn';
  statusWarn.className = 'hidden'; // poll() fills it, and unhides only when it has something to say
  statusWarn.setAttribute('role', 'status');
  statusWarn.style.cssText = 'margin-top:3px;line-height:1.4';
  els.status.replaceChildren(statusChips, statusWarn);
  delete els.status.dataset.tip; // the chips carry their own tips
  els.applyBtn.dataset.tip = 'Puts your seat and HERO choices into the game. SOLVE does this for you.';
  function statusChip(label, tip) {
    const el = document.createElement('span');
    el.style.cssText = CHIP_STYLE;
    el.textContent = label;
    if (tip) el.dataset.tip = tip;
    return el;
  }

  // ----- model strip: value model + multiway equity in one place -----
  const modelStrip = document.createElement('div');
  modelStrip.id = 'pfl-model-strip';
  modelStrip.className = 'dim';
  modelStrip.style.cssText = 'display:flex;flex-wrap:wrap;gap:4px 6px;align-items:center;margin:4px 0 6px';
  if (stepEls.model) stepEls.model.after(modelStrip);
  else els.modelBox.before(modelStrip);
  const VALUE_LABEL = { leafnet: 'learned flop values', balanced: 'simple flop values' };
  // how pots of three and more are valued, for a table of `seats`; `net`: the three-player leaf net prices flops
  function multiwayChip(model, seats, net) {
    if (seats < 3) return [];
    const flops = net ? 'Flops three players see are valued by a second leaf net, trained on solved three-player flops. ' : '';
    const four = seats > 3 ? ' Pots with four or more players are valued by an estimate of each hand\u2019s share at showdown, after rake.' : '';
    if (model === 'three_way_table_v1') {
      return [statusChip(seats > 3 ? '3 players \u00b7 nearly exact, 4+ \u00b7 estimate' : '3 players \u00b7 nearly exact',
        `${flops}${net ? 'Other three-player pots, all-ins above all,' : 'Three-player pots'} are valued with all three hands dealt from one deck, ` +
        `to about a thousandth of the pot.${four}`)];
    }
    if (model === 'legacy_product') {
      return [statusChip('3+ players \u00b7 older estimate',
        'This saved game keeps the older estimate for pots with three or more players. BUILD GAME starts a game with the current one.')];
    }
    if (model !== 'coupled_deck_v1') return [statusChip(model, '')];
    const now = 'BUILD GAME starts a game that works three-player pots out almost exactly.';
    return [net
      ? statusChip('3 players \u00b7 learned, 4+ \u00b7 estimate', `${flops}In this saved game pots with four or more players, and three-player pots with a side pot ` +
        `or everyone all in, are valued by an estimate of each hand\u2019s share at showdown, after rake. ${now}`)
      : statusChip('3+ players \u00b7 estimate', 'This saved game values pots with three or more players by an estimate of each hand\u2019s share at showdown, after rake. ' +
        `It is roughest when several tight ranges meet. ${now}`)];
  }
  function renderModelStrip() {
    const visible = S.built && !canon.on;
    modelStrip.classList.toggle('hidden', !visible);
    if (!visible) return;
    const value = S.activeModel || 'unknown';
    const legacy = !currentModel(value);
    const builtCfg = JSON.parse(S.builtCfg || '{}');
    // flops three players see, priced by the three-player net
    const three = value === 'leafnet' && !!builtCfg.leaf_net_3p;
    const ahead = nextHandsTag(builtCfg);
    modelStrip.replaceChildren(
      statusChip(legacy ? 'older flop values' : VALUE_LABEL[value],
        legacy
          ? 'This saved game keeps the flop values it was solved with. RE-SOLVE continues it; BUILD GAME starts a game with the current ones.'
          : valueTip(value, !!builtCfg.icm, three, !!builtCfg.leaf_net_icm)),
      ...(S.multiwayModel ? multiwayChip(S.multiwayModel, S.positions.length, three) : []),
      statusChip(...blockersTag(builtCfg)),
      ...(ahead ? [statusChip(...ahead)] : []),
    );
  }

  // Model-library deletion is reversible and local to this browser. Keep the
  // source templates/files and profiles embedded in games intact.
  const deletedModelsKey = 'pfl-deleted-models-v1';
  let deletedModels = new Set();
  try {
    const saved = JSON.parse(localStorage.getItem(deletedModelsKey) || '[]');
    if (Array.isArray(saved)) deletedModels = new Set(saved.filter(x => typeof x === 'string'));
  } catch {}
  const managerButton = document.createElement('button');
  managerButton.type = 'button';
  managerButton.className = 'btn ghost xs pfl-model-manager-open';
  managerButton.textContent = 'Manage models';
  managerButton.setAttribute('aria-haspopup', 'dialog');
  const manager = document.createElement('dialog');
  manager.className = 'pfl-model-manager';
  manager.setAttribute('aria-labelledby', 'pfl-model-manager-title');
  manager.innerHTML = '<div class="pfl-model-manager-heading"><h2 id="pfl-model-manager-title">Manage models</h2><button type="button" class="btn ghost xs" data-close-manager aria-label="Close model manager">Close</button></div><p class="dim">Removes models from the seat menus in this browser. Existing games keep their profiles; Show removed restores a removed model.</p>' +
    '<input type="search" class="pfl-model-search" placeholder="Find a model…" aria-label="Find player models">' +
    '<div class="pfl-model-manager-actions"><button type="button" class="btn primary xs" data-new-model>New model</button><button type="button" class="btn ghost xs" data-clear-generated>Remove generated archetypes</button><label><input type="checkbox" data-show-deleted> Show removed</label></div><div class="pfl-model-library"></div><div class="pfl-model-manager-status dim" role="status" aria-live="polite"></div>';
  const libraryPane = document.createElement('div');
  libraryPane.className = 'pfl-model-library-pane';
  [...manager.children].slice(1, -1).forEach(el => libraryPane.appendChild(el));
  // the manager's own line for messages: the editor has other status lines in it
  const managerStatus = manager.querySelector('.pfl-model-manager-status');
  managerStatus.before(libraryPane, els.editor);
  manager.querySelector('[data-new-model]').addEventListener('click', () => openLibraryEditor(null));
  els.modelBox.before(managerButton);
  document.body.appendChild(manager);
  managerButton.addEventListener('click', () => {
    renderModelManager();
    if (!manager.open) manager.showModal();
    (manager.classList.contains('editing') ? els.editor : manager.querySelector('.pfl-model-search')).focus();
  });
  manager.querySelector('[data-close-manager]').addEventListener('click', () => manager.close());
  manager.addEventListener('close', () => managerButton.focus());
  manager.addEventListener('click', e => {
    const r = manager.getBoundingClientRect();
    if (e.target === manager && (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)) manager.close();
  });
  const managerList = manager.querySelector('.pfl-model-library');
  manager.querySelector('.pfl-model-search').addEventListener('input', renderModelManager);
  manager.querySelector('[data-show-deleted]').addEventListener('change', renderModelManager);
  manager.querySelector('[data-clear-generated]').addEventListener('click', () => {
    const keys = ARCHETYPES.filter(a => !a.name.startsWith('Data')).map(a => `arch:${a.name}`).filter(k => !deletedModels.has(k));
    if (!keys.length) return;
    updateDeletedModels(keys, true);
  });
  function updateDeletedModels(keys, remove) {
    const next = new Set(deletedModels);
    keys.forEach(key => remove ? next.add(key) : next.delete(key));
    try { localStorage.setItem(deletedModelsKey, JSON.stringify([...next])); }
    catch { managerStatus.textContent = 'Could not save model-menu preferences in this browser.'; return; }
    deletedModels = next;
    renderModel();
    const message = remove ? `${keys.length === 1 ? 'Model' : `${keys.length} models`} removed.` : 'Model restored';
    if (manager.open) managerStatus.textContent = message;
    else toast(message);
  }
  let managerSignature = '';
  function archetypeGroups(entries) {
    const groups = new Map();
    // Keep the generated group first: its removal action is intentionally
    // separate from every measured site/stake library.
    groups.set('Generated archetypes', []);
    for (const [a, k] of entries) {
      const coin = /^Data · CoinPoker · (NL\d+) · /.exec(a.name);
      const title = coin ? `CoinPoker · ${coin[1]} · measured` :
        a.name.startsWith('Data · Ignition · ') ? 'Ignition · NL10 regular · measured openings' :
        a.name.startsWith('Data') ? 'HandHQ · 25–50NL · measured (2009)' : 'Generated archetypes';
      if (!groups.has(title)) groups.set(title, []);
      groups.get(title).push([a, k]);
    }
    return [...groups];
  }
  const modelDisplayName = name => name.replace(/^Data · CoinPoker · /, 'CP ').replace(/^Data · Ignition · /, 'Ignition ');
  function renderModelManager() {
    const search = manager.querySelector('.pfl-model-search').value.trim().toLowerCase();
    const showDeleted = manager.querySelector('[data-show-deleted]').checked;
    const groups = [
      ...archetypeGroups(ARCHETYPES.map((a,k) => [a,k])).map(([title, entries]) =>
        [title, entries.map(([a]) => ({name:a.name, key:`arch:${a.name}`, note:a.note || ''}))]),
      ['Saved profiles', SAVED_PROFILES.map(name => ({name, key:`saved:${name}`}))],
    ];
    const seats = (S.model?.seats || []).map((m, i) => ({ m, i })).filter(({m}) => m.mode === 'ruled');
    const signature = JSON.stringify([groups, [...deletedModels], search, showDeleted, seats.map(({m,i}) => [i,m.label])]);
    if (signature === managerSignature) return;
    managerSignature = signature;
    manager.querySelector('[data-clear-generated]').disabled = !groups[0][1].some(m => !deletedModels.has(m.key));
    const currentRows = showDeleted ? [] : seats.filter(({m,i}) => `${S.positions[i]} ${m.label}`.toLowerCase().includes(search));
    managerList.innerHTML = (currentRows.length ? '<h4>Current game</h4>' + currentRows.map(({m,i}) =>
      `<div class="pfl-library-model"><span>${esc(S.positions[i])} · ${esc(m.label)}</span><button type="button" class="btn ghost xs" data-edit-seat="${i}">Edit seat</button></div>`).join('') : '') + groups.map(([title, models]) => {
      const rows = models.filter(m => deletedModels.has(m.key) === showDeleted && m.name.toLowerCase().includes(search));
      if (!rows.length) return '';
      return `<h4>${title} <span class="dim">${rows.length}</span></h4>` + rows.map(m =>
        `<div class="pfl-library-model"><span>${esc(modelDisplayName(m.name))}${m.note ? `<button type="button" class="info-dot"
          aria-label="About ${esc(m.name)}" data-tip="${esc(m.note)}">?</button>` : ''}</span>${showDeleted ? '' : `<button type="button" class="btn ghost xs" data-edit-model="${esc(m.key)}" aria-label="Edit ${esc(m.name)}">Edit</button>`}<button type="button" class="btn ghost xs" data-model-key="${esc(m.key)}" aria-label="${showDeleted ? 'Restore' : 'Remove'} ${esc(m.name)}">${showDeleted ? 'Restore' : 'Remove'}</button></div>`).join('');
    }).join('') || '<p class="dim">No matching models.</p>';
    managerList.querySelectorAll('[data-edit-seat]').forEach(button => button.addEventListener('click', () => openEditor(+button.dataset.editSeat)));
    managerList.querySelectorAll('[data-edit-model]').forEach(button => button.addEventListener('click', () => openLibraryEditor(button.dataset.editModel)));
    managerList.querySelectorAll('[data-model-key]').forEach(button => button.addEventListener('click', () => {
      const key = button.dataset.modelKey;
      updateDeletedModels([key], !showDeleted);
    }));
  }

  const errText = e => e?.message || String(e);

  // The next step of APPLY/SOLVE/SAVE must use the revision returned by
  // our write. A separate status read might already include someone else's edit.
  async function modelWrite(send, requiredStamp = null) {
    if (S.staleGame || S.syncingSeats || switching || starting || lockBox.busy || !S.built
      || (!lockBox.stamp && !legacyServer())) {
      throw new Error('Refresh the preflop game before changing the table.');
    }
    if (requiredStamp && lockBox.stamp !== requiredStamp) {
      throw new Error('The game changed before applying this edit. Refresh and try again.');
    }
    const expected = lockBox.stamp;
    let out;
    try { out = await send(expected || undefined); }
    catch (e) { startPolling(); throw e; }
    if (expected) {
      const next = out.lock_state;
      if (S.staleGame || !lockStamp(next) || next.session_id !== lockBox.session
        || (lockBox.stamp !== expected && lockBox.stamp !== lockStamp(next))) {
        startPolling();
        throw new Error('The game changed while applying the table. Refresh before continuing.');
      }
      lockBox.sync(next);
      renderSaveState();
    }
    return out;
  }

  // All hero calls go through here so poll() can tell when a /status
  // response predates an in-flight (or just-landed) hero change and must
  // not "resync" the dropdown back to the stale engine value.
  let heroBusy = 0, heroEpoch = 0;
  async function heroCall(seat, requiredStamp = null) {
    heroBusy++; heroEpoch++;
    try { return await modelWrite(expected => api.pfHero(seat, expected), requiredStamp); }
    finally { heroBusy--; heroEpoch++; }
  }

  // Browse-identical matrix: same .cell markup/classes; each cell carries a
  // data-tip with its exact numbers (the app tooltip system is delegated, so
  // updating the attribute on repaint is all it takes).
  (function buildGrid() {
    const m = els.grid;
    m.innerHTML = '';
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const cell = document.createElement('div');
        cell.className = 'cell';
        cell.innerHTML =
          `<div class="bars"></div><div class="fill"></div>` +
          `<div class="tag">${esc(cellInfo(i, j).label)}</div><div class="sub"></div>`;
        m.appendChild(cell);
        S.cells.push(cell);
      }
    }
  })();

  const handLine = createHandLine(els.grid);
  // `switching`: the game that is being built or loaded, in words
  let checking = false, switching = false, starting = false;
  let solveAsked = false; // from the click on SOLVE until the solve has started
  const lockBox = createPreflopLocks({
    els, cells: S.cells, api, toast,
    context: () => ({
      level: serverLevel, path: S.cursor, running: S.solveRunning,
      blocked: S.staleGame || S.syncingSeats || switching || starting || heroBusy > 0 || canon.on || !S.built,
      seat: (index, label) => seatShown()(S.positions[index] ?? label),
      hero: S.appliedHero == null ? '' : S.positions[S.appliedHero],
    }),
    go(path) {
      if (!path.every((a, i) => a === S.lineP[i])) S.lineP = [...path];
      S.cursor = path;
      refresh();
    },
    onEdit(changed) {
      if (changed) {
        S.savedStamp = null;
        S.lastGaps = null;
        renderSaveState();
      }
      // One status read drives one coherent refresh, even after a no-op
      // or a rejected edit. Never reactivate the previous decision first.
      lastPublicationKey = '';
      startPolling();
    },
    solve: expected => solveTree(expected),
  });
  // the Strategy | EV switch above the grid: the EVs go over the painted strategy
  const evGrid = createEvGrid({
    seg: document.getElementById('pfl-valueseg'), note: document.getElementById('pfl-evnote'), grid: els.grid, legend: els.legend, cells: S.cells, api,
    context: () => ({ level: serverLevel, charts: canon.on, running: S.solveRunning, cfg: JSON.parse(S.builtCfg || '{}') }),
    repaint() { paintGrid(); renderLegend(S.view, S.colors); evGrid.show(S.view); },
    resync: () => refresh(),
  });

  function resetGameControls(game) {
    gameShown();
    lockBox.reset(game);
    trustDial?.update(null);
    S.syncingSeats = false;
    S.solveFrom = null;
    S.solveRunning = game.state === 'running';
    S.stopRequested = false;
    S.lastState = null;
    S.runStart = null;
    lastPublicationKey = '';
  }

  // ----- config -----
  // Scenarios: the built-in PRESETS plus the user's saved ones
  // (saves/scenarios/). A saved scenario with a built-in's name replaces it.
  let SCENARIOS = [];   // [{...preset, mine: bool}]
  const applyPreset = (p) => {
    setBlinds(smallBlindBb(p), noBlinds(p) ? 0 : 1);
    els.players.value = p.players;
    straddle.restore(p);
    els.stack.value = p.stack;
    els.opens.value = p.opens;
    els.mult.value = p.mult;
    positionSizing.restore(p);
    seatStacks.restore(p);
    els.maxRaises.value = p.maxRaises;
    limps.restore(p);
    coldCalls.restore(p);
    els.allin.checked = p.allin;
    els.jamPct.value = scenarioJamPct(p);
    els.ante.value = p.ante;
    els.anteBy.value = anteBy(p.anteBy);
    syncAnteBy();
    els.rakePct.value = p.rakePct;
    els.rakeCap.value = p.rakeCap;
    els.rakeType.value = scenarioRakeType(p);
    syncRakeTypeTip();
    // after the rake fields: ICM re-reads them as the numbers to restore
    icmControls.restore(p);
    splashBox.set(p.splash);
    sideGame.restore(p);
    syncCashOnly();
    // Scenarios configure fresh games and carry no model choice: picking one
    // goes back to the default net after a loaded game showed its own, and
    // starts fresh when the loaded game was valued another way than a new
    // game would be (an older model, or simple flop values in a cash game).
    leafNets.load(null);
    if (S.built && S.activeModel !== model().realization) S.formCfg = null;
  };
  const currentScenario = () => ({
    players: +els.players.value, stack: +els.stack.value,
    ...blinds(),
    ...straddle.scenario(),
    opens: els.opens.value.trim(), mult: els.mult.value.trim(),
    ...positionSizing.scenario(),
    ...seatStacks.scenario(),
    maxRaises: +els.maxRaises.value, allin: els.allin.checked,
    ...limps.scenario(),
    ...coldCalls.scenario(),
    jamPct: jamPct(els.jamPct.value) ?? '',
    ante: +els.ante.value, anteBy: anteBy(els.anteBy.value), rakePct: +els.rakePct.value, rakeCap: +els.rakeCap.value,
    rakeType: els.rakeType.value,
    splash: splashBox.amount(),
    ...sideGame.scenario(),
    // ICM owns the rake fields while it is on (they show 0): last, so its
    // remembered numbers replace the zero the form is displaying
    ...icmControls.scenario(),
  });
  // Two poker sites can have a table with the same numbers: then it is the one
  // picked or saved last.
  const LAST_SCENARIO = 'gtopen-pfl-scenario';
  const rememberScenario = name => { try { localStorage.setItem(LAST_SCENARIO, name); } catch { /* storage full or off */ } };
  /** The list names the scenario that builds the game on the form. */
  function syncScenarioSelection() {
    const game = scenarioGame(currentScenario());
    const fits = game ? SCENARIOS.filter(s => scenarioGame(s) === game) : [];
    let last = null;
    try { last = localStorage.getItem(LAST_SCENARIO); } catch { /* storage off */ }
    const from = fits.find(s => s.name === last) || fits[0];
    // An older game keeps its flop values when it is built again, and only
    // picking its scenario gives the ones of today: then that one must not be
    // chosen already, or picking it does nothing.
    const older = from && !leafNets.today(+els.players.value, icmControls.config().icm);
    const idx = older ? -1 : SCENARIOS.indexOf(from);
    if (idx < 0) {
      const own = els.preset.querySelector('option[value="-1"]') || els.preset.appendChild(new Option('', '-1'));
      own.textContent = older ? `Older flop values: ${from.name}` : 'Current game (custom settings)';
    }
    els.preset.value = String(idx);
    if (els.scnDel) els.scnDel.classList.toggle('hidden', !(SCENARIOS[idx]?.mine));
  }
  function renderScenarios(selectName) {
    const cur = selectName != null ? selectName
      : (SCENARIOS[+els.preset.value] || {}).name;
    els.preset.innerHTML = '';
    const mine = SCENARIOS.filter(s => s.mine);
    const builtin = SCENARIOS.filter(s => !s.mine);
    const group = (label, list) => {
      if (!list.length) return;
      const g = document.createElement('optgroup');
      g.label = label;
      for (const s of list) {
        const o = document.createElement('option');
        o.value = SCENARIOS.indexOf(s);
        o.textContent = s.name;
        g.appendChild(o);
      }
      els.preset.appendChild(g);
    };
    group('my scenarios', mine);
    group('built-in', builtin.filter(s => !s.site));
    // a poker site's tables under the site's name, sites in the built-ins' order
    for (const site of new Set(builtin.map(s => s.site).filter(Boolean))) {
      group(site, builtin.filter(s => s.site === site));
    }
    const idx = SCENARIOS.findIndex(s => s.name === cur);
    els.preset.value = idx >= 0 ? idx : 0;
    const sel = SCENARIOS[+els.preset.value];
    if (els.scnDel) els.scnDel.classList.toggle('hidden', !(sel && sel.mine));
  }
  async function loadScenarios(selectName) {
    let saved = [];
    try { saved = await api.pfScenarios(); } catch { /* older server: built-ins only */ }
    const byName = new Map(saved.map(s => [s.name, { ...s, mine: true }]));
    SCENARIOS = [
      ...saved.map(s => byName.get(s.name)),
      ...PRESETS.filter(p => !byName.has(p.name)).map(p => ({ ...p, mine: false })),
    ];
    renderScenarios(selectName);
    if (S.built) syncScenarioSelection();
  }
  els.preset.addEventListener('change', () => {
    const s = SCENARIOS[+els.preset.value];
    if (s) { applyPreset(s); rememberScenario(s.name); }
    if (els.scnDel) els.scnDel.classList.toggle('hidden', !(s && s.mine));
    updateEstimate();
  });
  if (els.scnSave) els.scnSave.addEventListener('click', async () => {
    const cur = SCENARIOS[+els.preset.value];
    const name = (prompt('Save scenario as', cur ? cur.name : '') || '').trim();
    if (!name) return;
    try {
      await api.pfScenarioSave(name, { ...currentScenario(), realization: DEFAULT_REALIZATION });
      rememberScenario(name);
      await loadScenarios(name);
      toast(`scenario "${name}" saved`);
    } catch (e) { toast(errText(e), true); }
  });
  if (els.scnDel) els.scnDel.addEventListener('click', async () => {
    const cur = SCENARIOS[+els.preset.value];
    if (!cur || !cur.mine) return;
    if (!confirm(`Delete scenario "${cur.name}"?`)) return;
    try {
      await api.pfScenarioDelete(cur.name);
      await loadScenarios(null);
      const s = SCENARIOS[+els.preset.value];
      if (s) applyPreset(s);
      updateEstimate();
      toast(`scenario "${cur.name}" deleted`);
    } catch (e) { toast(errText(e), true); }
  });
  SCENARIOS = PRESETS.map(p => ({ ...p, mine: false }));
  renderScenarios(PRESETS[0].name);
  applyPreset(PRESETS[0]);
  loadScenarios(PRESETS[0].name);

  // ----- live tree-size estimate -----
  let estSeq = 0;
  async function updateEstimate() {
    const seq = ++estSeq;
    let e;
    try { e = await api.pfEstimate(config()); }
    catch (err) {
      if (seq !== estSeq) return; // superseded by a newer request
      sideGame.showWorth(null);
      els.estimate.textContent = `\u26a0 ${err.message}`;
      els.estimate.classList.add('bad');
      return;
    }
    if (seq !== estSeq) return; // stale response: a newer one is coming
    sideGame.showWorth(e.side_gains);
    // how big the game is, what memory it needs and where it will solve
    let view;
    try { view = estimateView(e); }
    catch (err) { // never a blank line: say that the size could not be shown
      console.warn('could not show the game size', err);
      view = { lines: ['\u26a0 Could not work out this game\u2019s size and memory. Refresh the page; if it stays, restart GTOpen.'], tip: String(err?.message || err), state: 'bad' };
    }
    S.formEngine = e.ok && e.plan ? e.plan.engine : null; // the chips do not repeat it
    els.estimate.classList.toggle('warn', view.state === 'warn');
    els.estimate.classList.toggle('bad', view.state === 'bad');
    els.estimate.replaceChildren();
    view.lines.forEach((line, i) => {
      const row = document.createElement('div');
      row.textContent = line;
      if (i === 0) {
        const dot = document.createElement('button');
        dot.type = 'button';
        dot.className = 'info-dot';
        dot.setAttribute('aria-label', 'About memory and where the game is solved');
        dot.dataset.tip = view.tip;
        dot.textContent = '?';
        row.append(' ', dot);
      }
      els.estimate.append(row);
    });
  }
  window.addEventListener('focus', () => estSoon());
  let estT = null;
  const estSoon = () => { clearTimeout(estT); estT = setTimeout(updateEstimate, 350); };
  // Who pays matters only once there is an ante to pay.
  function syncAnteBy() {
    els.anteBy.closest('label').classList.toggle('pfl-off', !(+els.ante.value > 0) || els.anteBy.disabled);
  }
  els.ante.addEventListener('input', syncAnteBy);
  syncAnteBy();
  // The rake type's rule is the label's tooltip: one line, no extra form row.
  function syncRakeTypeTip() {
    const label = els.rakeType.closest('label');
    const tip = RAKE_TYPE_TIPS[els.rakeType.value] || RAKE_TYPE_TIPS.noflop;
    // While tournament payouts hold the rake controls the label explains
    // that instead; the choice's rule is kept for release (icm_rake.js).
    if (label.classList.contains('icm-rake-off')) label.dataset.rakeTip = tip;
    else label.dataset.tip = tip;
  }
  els.rakeType.addEventListener('change', syncRakeTypeTip);
  syncRakeTypeTip();
  [els.players, els.stack, els.smallBlind, els.bigBlind, els.opens, els.mult, els.maxRaises,
   els.ante, els.anteBy, els.splash, els.allin, els.jamPct].forEach(el => {
    el.addEventListener('input', estSoon);
    el.addEventListener('change', estSoon);
  });
  updateEstimate();

  function config() {
    const n = +els.players.value;
    const positions = seatsFor(n);
    const posts = blindPosts(positions, currentScenario());
    const limping = limpConfig(positions, currentScenario());
    const nums = s => s.split(',').map(x => parseFloat(x)).filter(x => x > 0);
    const rakePct = +els.rakePct.value || 0;
    // With no rake nothing is charged, and ICM forces it to 0: the type has
    // no effect, so the game is the plain no-rake one (an old program need not
    // refuse a save that plays exactly the same game).
    const rakeType = effectiveRakeType(els.rakeType.value, rakePct, !!icmControls.config().icm);
    return withNextHands({
      positions,
      stack: +els.stack.value || 100,
      posts,
      ...straddleConfig(positions, currentScenario()),
      ...anteConfig(els.ante.value, els.anteBy.value),
      ...splashBox.config(),
      ...sideGame.config(),
      ...limping,
      ...coldCallConfig(positions, currentScenario()),
      open_raises: nums(els.opens.value),
      raise_mults: nums(els.mult.value),
      ...positionSizing.config(limping.limp),
      ...seatStacks.config(),
      ...icmControls.config(),
      max_raises: +els.maxRaises.value || 1,
      add_allin: els.allin.checked,
      ...jamConfig(els.jamPct.value),
      rake_pct: rakePct,
      rake_cap: +els.rakeCap.value || 0,
      ...rakeTypeConfig(rakeType),
      ...model(),
    }, serverLevel);
  }
  // the value model and, for learned flop values, its net
  function model() {
    return {
      realization: NEW_GAME_MODEL, ...leafNets.config(true, icmControls.config().icm),
      ...blockersConfig(!!icmControls.config().icm, serverLevel, +els.players.value),
    };
  }

  // ----- build / solve -----

  // One progress strip, always under the solve step. Solve progress is real
  // (iterations and gap). A build is one request that cannot report its own
  // progress, so its bar is an estimate that only moves forward: the planned
  // size times this browser's measured build speed (it slows near the end
  // rather than stopping short or running back), and the label carries the
  // phase, the size and the elapsed time.
  const SOLVE_ITERS = 3000;
  const BUILD_RATE_STORE = 'pfl-build-ms-per-mnode';
  els.stop.after(els.prog); // stable position: under 3 · SOLVE, for build, load and resumed runs
  els.prog.dataset.tip = 'How far along the build or solve is. A solve is done when its gap is down to 0.005 bb.';
  const progFill = els.prog.querySelector('i');
  const progLab = els.prog.querySelector('span');
  let progPulse = null;
  function progressSet(pct, label) {
    clearInterval(progPulse); progPulse = null;
    els.prog.classList.remove('hidden');
    progFill.style.width = `${Math.max(0, Math.min(100, pct)).toFixed(1)}%`;
    progLab.textContent = label;
  }
  // Build: an estimated bar that never moves back. With an expected time it
  // runs to 90% by then and creeps toward 99% after; without one it creeps
  // from the start. Completion sets 100%.
  function progressPulse(labelFn, expectedMs = 0) {
    clearInterval(progPulse);
    els.prog.classList.remove('hidden');
    const t0 = performance.now();
    const tick = () => {
      const el = performance.now() - t0;
      const pct = expectedMs > 0
        ? (el < expectedMs ? 90 * el / expectedMs : 90 + 9 * (1 - Math.exp(-(el - expectedMs) / expectedMs)))
        : 95 * (1 - Math.exp(-el / 8000));
      progFill.style.width = `${pct.toFixed(1)}%`;
      progLab.textContent = labelFn(el);
    };
    tick();
    progPulse = setInterval(tick, 150);
  }
  function progressHide() {
    clearInterval(progPulse); progPulse = null;
    els.prog.classList.add('hidden');
  }

  // A transport error, a malformed reply and an empty server are different.
  // Only the explicit no-game response authorizes the first build.
  const noGame = e => e?.status === 400 && e.detail === 'no preflop game built yet';
  async function readSession() {
    try {
      const game = await api.pfSession();
      if (!game?.config || (!legacyServer() && !lockStamp(game.lock_state))) {
        throw new Error('Incomplete preflop session.');
      }
      return game;
    } catch (e) {
      if (noGame(e)) return null;
      throw e;
    }
  }

  // Both LOAD and BUILD (including an automatic build from SOLVE) replace
  // the one live game. Confirm even saved locks and locks at iteration zero.
  async function replaceGame(doing, install) {
    await initialGame;
    if (checking || switching || starting || heroBusy || lockBox.busy) return false;
    checking = true;
    try {
      // The server might have restarted since the page opened. Check its
      // level before deciding which stamp to send. Preserve staged settings
      // if the initial read failed and a live session is discovered now.
      try { onServer(await api.version()); } catch { /* use the last known level */ }
      await checkGame();
      // With its own game gone, the page can still build or load one: the
      // form is the user's. What is open now is read like an unknown session.
      const lost = !!S.staleGame;
      let recovered;
      if (lost || (!S.built && !knownEmpty)) {
        try { recovered = await readSession(); }
        catch (e) { toast(`Cannot verify the current game. Try again. ${e.message}`, true); return false; }
      }
      if ((S.staleGame && !lost) || starting || heroBusy || lockBox.busy) return false;
      const stamp = lost ? lockStamp(recovered?.lock_state) : lockBox.stamp || lockStamp(recovered?.lock_state);
      const legacy = legacyServer();
      if (!legacy && !stamp && ((S.built && !lost) || recovered)) {
        toast('Refresh the page to verify the current preflop game.', true);
        return false;
      }
      const message = discardMessage(doing, recovered ? {
        running: recovered.state === 'running', unsaved: recovered.iteration > 0 && !recovered.saved,
        count: recovered.lock_state?.lock_count ?? recovered.locks?.length,
      } : lost ? {} : {
        running: S.solveRunning, unsaved: S.built && lastIter > 0 && !gameSaved(), count: lockBox.count,
      });
      if (message && !confirm(message)) return false;
      switching = doing;
      renderNoChart();
      stopPolling(pollEpoch);
      if (!canon.on) { ++refreshSeq; walk.forget(); }
      lockBox.suspend();
      knownEmpty = false; // a lost reply can still mean the swap took place
      return await install(stamp || (legacy ? undefined : 'empty'));
    } finally {
      checking = false;
      if (switching) {
        switching = false;
        renderNoChart();
        if (S.built && !S.staleGame) {
          startPolling();
          if (!canon.on) refresh();
        }
      }
    }
  }
  function buildGame() {
    return replaceGame('Building a new game', buildFromForm);
  }
  async function buildFromForm(expectedGame) {
    let cfg;
    try { cfg = config(); } catch (e) { toast(e.message, true); return false; }
    // A GTOpen program from before these settings would ignore them and
    // quietly build the old game instead. Each feature names the server
    // level that introduced it, so a program that knows the older settings
    // is not refused for them.
    const requestedFeatures = {
      sizing: usesSituationalSizes(cfg),
      bbAnte: usesBbAnte(cfg),
      splash: usesSplash(cfg),
      sideGame: usesSideGame(cfg),
      sevenDeuce: usesSevenDeuce(cfg),
      threeBetRake: usesThreeBetRake(cfg),
      coldCalls: usesColdCalls(cfg),
      limpSeats: usesLimpSeats(cfg),
    };
    if (Object.values(requestedFeatures).some(Boolean)) {
      let info = null;
      try { info = await api.version(); } catch { /* no reply: older still */ }
      const unsupported = unsupportedPreflopFeatures(info, requestedFeatures);
      if (unsupported.length) {
        toast(`Restart GTOpen to use ${unsupported.join(' and ')}: the program that is running is older than this page.`, true);
        return false;
      }
    }
    els.build.disabled = true;
    els.solve.disabled = true;
    els.buildInfo.textContent = '';
    progressSet(0, 'counting · tree size…');
    let expected = 0;
    try { expected = (await api.pfEstimate(cfg)).nodes || 0; } catch { /* build reports errors */ }
    const eqCold = !localStorage.getItem('pfl-eq-built');
    const t0 = performance.now();
    // ms per million nodes of this machine's last build (none on a cold cache:
    // the first build also computes the equity tables)
    const byNodes = !cfg.icm?.hands_ahead; // (the next hands take a few seconds however small the tree)
    const rate = byNodes ? +localStorage.getItem(BUILD_RATE_STORE) || 0 : 0;
    const expectedMs = !eqCold && rate > 0 && expected > 0 ? rate * expected / 1e6 : 0;
    progressPulse(el => `building · ${eqCold ? 'equity cache' : 'allocating'} · ` +
      `${expected ? `${expected.toLocaleString()} nodes · ` : ''}${Math.round(el / 1000)} s` +
      (expectedMs ? ` of about ${Math.max(1, Math.round(expectedMs / 1000))} s` : ''), expectedMs);
    try {
      const info = await api.pfBuild(cfg, null, expectedGame);
      resetGameControls(info);
      S.multiwayModel = info.multiway_equity_model || S.multiwayModel;
      renderModelStrip();
      icmControls.showSummary(info.icm, cfg.positions);
      try {
        if (!eqCold && expected > 0 && byNodes) {
          const took = performance.now() - t0;
          localStorage.setItem(BUILD_RATE_STORE, String(took / expected * 1e6));
        }
        localStorage.setItem('pfl-eq-built', '1');
      } catch { /* storage full: the game is built all the same */ }
      S.built = true;
      S.activeModel = cfg.realization;
      S.savedStamp = null; // fresh tree: nothing of it is on disk
      S.savedName = null;
      S.builtCfg = JSON.stringify(cfg);
      S.formCfg = JSON.stringify(cfg);
      S.positions = cfg.positions;
      resetSolverLine();
      S.model = {
        seats: cfg.positions.map(() => ({ mode: 'live', profile: null, implied: null, label: 'Solver' })),
        hero: null,
      };
      Object.assign(S, seatSnapshot(S.model.seats));
      S.applied = null;
      S.appliedHero = null;
      S.heroPending = false;
      S.lastApplyWasSolve = false;
      S.engineFrozen = null;
      S.lastGaps = null;
      closeEditor();
      renderModel();
      els.buildInfo.textContent = ''; // the size line above has the nodes, memory and engine
      progressSet(100, 'built \u2713');
      setTimeout(() => { if (!starting && !S.solveRunning) progressHide(); }, 1500);
      lastIter = 0;
      els.solve.textContent = 'SOLVE';
      renderSaveState();
      renderModelStrip();
      if (!canon.on) clearRightPanel(); // uniform pre-solve strategies aren't worth showing
      return true;
    } catch (e) {
      toast(e.message, true);
      els.buildInfo.textContent = '';
      progressHide();
      updateEstimate(); // re-sync the size line with the caps that refused us
      return false;
    } finally {
      clearInterval(progPulse); progPulse = null;
      els.build.disabled = false;
      els.solve.disabled = false;
    }
  }
  els.build.addEventListener('click', buildGame);

  // SOLVE builds first when there's nothing built yet or the settings
  // changed since the last build — one button does the right thing.
  els.solve.addEventListener('click', async () => {
    await initialGame;
    if (S.syncingSeats || starting || switching || heroBusy || lockBox.busy || S.solveRunning) return;
    els.solve.disabled = true;
    solveAsked = true;
    renderNoChart();
    try {
      await checkGame();
      if (!S.built || S.staleGame || S.formCfg !== JSON.stringify(config())) {
        if (!(await buildGame())) return;
      }
      // staged table/hero edits apply here, so SOLVE is always one button:
      // the table part no-ops when nothing changed. A deferred hero is
      // re-applied when the run ends (the engine needs a solved table).
      // postflopDirty: tendencies edits don't reset learning on either side,
      // but the engine's profile copy is stale until re-sent — push it so
      // saves/exports carry the edited player.
      if (S.model && (pendingChanges().length || postflopDirty())) {
        if (!(await applyModel({ fromSolve: true, quiet: true }))) return;
      }
      // the table in the engine is the one being solved, whatever was staged
      S.lastApplyWasSolve = true;
      renderApplyState();
      // every seat modeled/frozen and no hero = the solver has nothing to
      // learn: the grids will just show the profiles.
      if (S.model && S.model.hero == null && S.model.seats.every(m => m.mode !== 'live')) {
        toast('Every seat is fixed and no HERO is set — nothing to solve; the grids show those profiles.', true);
      }
      await solveTree(lockBox.stamp || undefined);
    } catch (e) { toast(errText(e), true); progressHide(); }
    finally { els.solve.disabled = false; solveAsked = false; renderNoChart(); }
  });

  // The button beside the chart always re-solves the tree on screen. It
  // must never rebuild it, even if the form has since been edited.
  async function solveTree(expected) {
    if (S.staleGame || S.syncingSeats || starting || switching || heroBusy || lockBox.busy || S.solveRunning) return;
    starting = true;
    lockBox.suspend();
    if (!canon.on) ++refreshSeq;
    stopPolling(pollEpoch);
    try {
      progressSet(0, 'solving');
      const request = { iterations: SOLVE_ITERS, target_gap: 0.005, expected };
      await api.pfSolve(earlyPreviewRequest(request, true, await previewCapability));
      // The first status can already be terminal, even for a resumed run.
      S.solveFrom = expected;
      S.solveRunning = true;
      S.runStart = Date.now();
      renderModel();
      S.savedStamp = null; // strategies are moving away from any on-disk copy
      renderSaveState();
    } catch (e) {
      progressHide();
      if (noGame(e)) gameChanged('gone'); else toast(e.message, true);
    } finally {
      starting = false;
      lastPublicationKey = '';
      startPolling();
    }
  }
  // STOP answers at once: the button and the progress line say "stopping"
  // from the click until the solve has really ended. The solve ends with one
  // last accuracy check, so that can take a few seconds.
  const STOP_LABEL = els.stop.textContent, STOP_TIP = els.stop.dataset.tip;
  function showStopping(stopping) {
    els.stop.disabled = stopping || S.staleGame;
    els.stop.classList.toggle('busy', stopping);
    els.stop.textContent = stopping ? 'STOPPING\u2026' : STOP_LABEL;
    els.stop.dataset.tip = stopping
      ? 'Stopping. The solve finishes with one last accuracy check, so you know how accurate the result is.'
      : STOP_TIP;
  }
  els.stop.addEventListener('click', () => {
    if (S.staleGame || !S.built || switching || S.stopRequested) return;
    S.stopRequested = true;
    showStopping(true);
    // straight away, not at the next status poll
    progLab.textContent = progLab.textContent.replace(/^solving/, 'stopping');
    // follow the stop closely, so its end shows as soon as it happens
    startPolling(250);
    api.pfStop(lockBox.stamp || undefined).then(() => poll(), e => {
      // a swallowed failure would leave the button dead at "stopping…"
      S.stopRequested = false;
      showStopping(false);
      startPolling(); // back to the usual pace, and the line back to "solving"
      toast(`stop failed — ${errText(e)}`, true);
    });
  });

  // ----- saved games: full session snapshots on disk -----

  // The server strips filename-hostile characters before writing (main.rs
  // pf_game_path keeps letters/digits, space, - and _, then trims), so the
  // overwrite check must compare the REAL on-disk name: 'f/o/o' saves as
  // 'foo'. Replicated here; the server stays authoritative.
  const sanitizeGameName = s => String(s).replace(/[^\p{L}\p{N} _-]/gu, '').trim();

  let savedGames = []; // [{ name, bytes, saved }], for the list and the overwrite confirm
  async function refreshSavedGames() {
    try {
      const now = await api.pfSavedGames(), picked = els.savedSel.value;
      savedGames = now;
      els.savedSel.innerHTML = '<option value="">saved games…</option>' +
        savedGames.map(g => `<option value="${esc(g.name)}">${esc(saveLine(g))}</option>`).join('');
      els.savedSel.value = savedGames.some(g => g.name === picked) ? picked : '';
      syncSavedGame();
    } catch { /* server not up yet */ }
  }
  /** LOAD and DELETE are there for a game that is picked. */
  function syncSavedGame() { els.loadGame.disabled = els.deleteGame.disabled = !els.savedSel.value; }
  els.savedSel.addEventListener('change', syncSavedGame);
  refreshSavedGames();

  els.saveGame.addEventListener('click', async () => {
    if (S.staleGame || switching || starting || heroBusy || lockBox.busy) return;
    const origin = S.model;
    let expected = lockBox.stamp;
    const current = () => origin === S.model && !S.staleGame && !switching && !starting
      && !heroBusy && !lockBox.busy && expected === lockBox.stamp;
    if (!S.built || lastIter < 1) return toast('solve something first — a save stores the solved strategies', true);
    if (pendingChanges().length) return toast('APPLY the unapplied table changes first — SAVE stores the engine’s table', true);
    const def = `${gameName()} iter${lastIter}`;
    const raw = window.prompt('save game as…', def);
    if (!raw || !raw.trim()) return;
    const name = sanitizeGameName(raw);
    if (!name) return toast('give the save a name (letters, digits, - _ space)', true);
    els.saveGame.disabled = true;
    try {
      // overwrite check against the on-disk list, refreshed first so a save
      // made elsewhere (other tab, earlier session) still gets a warning
      await refreshSavedGames();
      if (!current() || pendingChanges().length) return toast('Game changed. Save canceled.', true);
      const there = writtenOver(savedGames.map(g => g.name), name);
      if (there && !confirm(`"${there}" already exists — overwrite it?`)) return;
      // tendencies edited since the last apply live only client-side; the
      // save stores the SERVER's profiles — push them first (a postflop-only
      // re-send is free: set_table strips postflop from its reset comparison)
      if (postflopDirty()) {
        if (!(await applyModel({ onTable: out => { expected = lockStamp(out.lock_state); } }))) return;
        if (!current() || pendingChanges().length) return toast('Game changed. Save canceled.', true);
      }
      els.saveGame.textContent = 'SAVING…';
      const out = await api.pfSaveGame(name, expected || undefined);
      if (!current()) {
        toast(`Saved “${name}”. The game has changed since that copy.`);
        return;
      }
      S.savedStamp = saveStamp(); // it IS the on-disk copy now
      S.savedName = out.saved ?? name; // a file that was there keeps its capitals
      renderSaveState();
      toast(`game saved — "${S.savedName}" (iter ${out.iteration})`);
      refreshSavedGames();
      startPolling(); // drops a status read from before the file was there
    } catch (e) { if (noGame(e)) gameChanged('gone'); else toast(e.message, true); }
    finally { els.saveGame.textContent = 'SAVE'; renderSaveState(); }
  });

  els.loadGame.addEventListener('click', async () => {
    const name = els.savedSel.value;
    if (!name) return;
    await replaceGame('Loading a game', async expected => {
      progressSet(40, `loading “${name}”…`);
      try {
        const out = await api.pfLoadGame(name, expected);
        await applyLoadedGame(name, out);
        progressSet(100, 'loaded \u2713');
        setTimeout(() => { if (!starting && !S.solveRunning) progressHide(); }, 1500);
      } catch (e) { progressHide(); toast(e.message, true); refreshSavedGames(); }
    });
  });

  /** Deletes the picked save. The game that is open stays: it is in memory. */
  els.deleteGame.addEventListener('click', async () => {
    const name = els.savedSel.value;
    if (!name) return;
    els.deleteGame.disabled = true; // (a double click asks once)
    await refreshSavedGames(); // another window may have written over it: the question is about what is there now
    syncSavedGame();
    const pick = savedGames.find(g => g.name === name);
    if (!pick) return toast(`"${name}" is not there any more`, true);
    const isOpen = () => gameSaved() && !!S.savedName && fileKey(S.savedName) === fileKey(pick.name);
    if (!confirm(deleteQuestion(pick, 'game', isOpen()))) return;
    els.savedSel.disabled = els.loadGame.disabled = els.deleteGame.disabled = true; // until the list is read again
    els.deleteGame.textContent = 'DELETING…';
    try {
      const { freed } = await api.pfDeleteGame(pick).finally(refreshSavedGames);
      if (isOpen()) {
        S.savedStamp = S.savedName = null;
        renderSaveState();
        startPolling(); // drops a status read while the file was there
      }
      toast(deletedText(pick.name, freed));
    } catch (e) { toast(e.message, true); }
    els.savedSel.disabled = false;
    els.deleteGame.textContent = 'DELETE';
    syncSavedGame();
  });

  /** Restore the whole lab session from a loaded game: config form, built
   *  state, seat models (profiles/frozen), and the solved tree view. */
  async function applyLoadedGame(name, out, opts = {}) {
    resetGameControls(out);
    if (!canon.on) clearRightPanel();
    const cfg = out.config;
    els.players.value = cfg.positions.length;
    els.stack.value = cfg.stack;
    if (gameWithoutBlinds(cfg)) setBlinds(0, 0);
    else setBlinds(cfg.posts[cfg.positions.indexOf('SB')] ?? 0.5, 1);
    straddle.load(cfg);
    els.opens.value = (cfg.open_raises || []).join(',');
    els.mult.value = (cfg.raise_mults || []).join(',');
    positionSizing.load(cfg);
    seatStacks.load(cfg);
    els.maxRaises.value = cfg.max_raises;
    limps.load(cfg);
    coldCalls.load(cfg);
    els.allin.checked = !!cfg.add_allin;
    els.jamPct.value = jamPctOf(cfg);
    const ante = anteOf(cfg);
    els.ante.value = ante.amount;
    els.anteBy.value = ante.by;
    syncAnteBy();
    els.rakePct.value = cfg.rake_pct || 0;
    els.rakeCap.value = cfg.rake_cap || 0;
    els.rakeType.value = rakeTypeOf(cfg);
    syncRakeTypeTip();
    // after the rake fields: ICM shows 0 there while it is on, and reads the
    // loaded numbers as the ones to give back when it is turned off
    icmControls.load(cfg);
    splashBox.set(cfg.splash);
    sideGame.load(cfg);
    syncCashOnly();
    S.activeModel = cfg.realization || 'static';
    leafNets.load(cfg);
    S.built = true;
    syncScenarioSelection();
    S.savedStamp = opts.onDisk !== false ? saveStamp() : null; // a LOADED game IS the on-disk copy; an adopted live session may not be
    S.savedName = opts.onDisk !== false ? name : null;
    S.builtCfg = JSON.stringify(cfg);
    S.formCfg = JSON.stringify(config());
    S.positions = cfg.positions;
    resetSolverLine();
    // Older LOAD replies only report the hero via /status.
    let hero = out.hero ?? null;
    if (out.hero === undefined) {
      try {
        const hst = await api.pfStatus();
        if (lockBox.stamp && hst?.session_id !== lockBox.session) { gameChanged(lostTo(hst)); return; }
        hero = hst?.hero ?? null;
      } catch { /* older server: no hero on /status — flags stay explicit */ }
    }
    S.model = { seats: sessionSeats(out, hero), hero };
    Object.assign(S, seatSnapshot(S.model.seats));
    S.appliedHero = hero; // adopted engine truth (frozen arrives via /status)
    S.heroPending = false;
    S.lastApplyWasSolve = false;
    S.engineFrozen = null;
    S.lastGaps = null;
    S.multiwayModel = out.multiway_equity_model || null;
    closeEditor();
    renderModel();
    renderModelStrip();
    lastIter = out.iteration;
    renderSaveState();
    icmControls.showSummary(out.icm, cfg.positions);
    els.buildInfo.textContent = `loaded “${name}”`;
    updateEstimate();
    if (!switching) {
      startPolling();
      if (!canon.on) refresh();
    }
    if (!opts.quiet) toast(`loaded “${name}” — iter ${out.iteration}; RE-SOLVE continues converging`);
  }

  // A status read sent before a solve starts (BUILD, apply, a loaded game,
  // STOP) can come back after the solve's startPolling(): /status waits on
  // the engine lock, so it can be late. It still describes the idle engine,
  // so it must not end the new run's polling or its progress line. Each
  // startPolling() opens a new generation, and replies from an older one are
  // dropped. The next read is scheduled only after the last one came back,
  // so at most one is in flight and replies cannot arrive out of order.
  let pollEpoch = 0;
  function stopPolling(epoch) {
    if (epoch !== pollEpoch) return;
    if (S.polling !== null) clearTimeout(S.polling);
    S.polling = null;
    pollEpoch++;
  }
  function startPolling(every = 1000) {
    if (S.staleGame) return;
    if (S.polling !== null) clearTimeout(S.polling);
    const epoch = ++pollEpoch;
    const tick = async () => {
      // finally: a read whose handling threw must not end the chain (with
      // setInterval the next read came anyway)
      try { await poll(epoch); } finally {
        if (epoch === pollEpoch && S.polling !== null) S.polling = setTimeout(tick, every);
      }
    };
    S.polling = setTimeout(tick, 0);
  }
  let lastIter = -1;
  let lastPublicationKey = '';
  async function poll(epoch = pollEpoch) {
    const he = heroEpoch; // hero changes during this fetch make st.hero stale
    let st;
    try { st = await api.pfStatus(); } catch { return; }
    if (epoch !== pollEpoch || S.staleGame) return;
    if (lockBox.stamp && st.session_id !== lockBox.session) { gameChanged(lostTo(st)); return; }
    if (!st.state) return;
    const previous = lockBox.stamp;
    let externalSync = false;
    if (previous && lockStamp(st) !== previous) {
      if (!lockStamp(st) || st.revision < lockBox.revision || heroBusy || lockBox.busy) return;
      // SOLVE advances exactly one revision without changing seat models.
      // Any other advance may include another tab's /table. Status alone
      // has only the effective frozen mask and no profiles.
      if (S.solveFrom !== previous || st.revision !== lockBox.revision + 1) {
        externalSync = true;
        S.syncingSeats = true;
        renderApplyState();
        let session;
        try { session = await readSession(); } catch { return; } // retry on the next poll
        if (epoch !== pollEpoch || S.staleGame || heroBusy || lockBox.busy || lockBox.stamp !== previous) return;
        if (session?.lock_state?.session_id !== lockBox.session) { gameChanged(session ? 'other' : 'gone'); return; }
        if (lockStamp(session.lock_state) !== lockStamp(st)
          || !Array.isArray(session.seats) || session.seats.length !== S.positions.length
          || !session.seats.every(seat => seat && typeof seat === 'object')) return;
        syncSeats(session);
        // External revision advance (e.g. another tab set HERO and re-solved):
        // never auto-send this tab's deferred HERO onto someone else's revision.
        S.heroPending = false;
      }
    }
    lockBox.sync(st);
    if (lockBox.stamp && lockStamp(st) !== lockBox.stamp) return;
    S.syncingSeats = false;
    S.solveFrom = null;
    takeSaved(st.saved);
    if (st.multiway_equity_model !== undefined && st.multiway_equity_model !== S.multiwayModel) {
      S.multiwayModel = st.multiway_equity_model;
      renderModelStrip();
    }
    // Engine truth: newer servers report "hero" (number|null) and "frozen"
    // (bool array) on /status. Absent fields mean an older server — treat
    // them as unknown, never as hero-off.
    if (S.model && st.hero !== undefined && heroBusy === 0 && he === heroEpoch) {
      const srvHero = st.hero == null ? null : +st.hero;
      if (S.heroPending) {
        // waiting for a deferred hero: clear the flag once the engine has it
        if (srvHero === S.model.hero) { S.heroPending = false; S.appliedHero = srvHero; }
      } else if (S.model.hero === S.appliedHero) {
        // nothing staged: adopt the engine's hero
        if (srvHero !== S.model.hero) S.model.hero = srvHero;
        S.appliedHero = srvHero;
      } else {
        // a staged hero stays chosen; record the engine's actual state
        S.appliedHero = srvHero;
      }
    }
    if (S.model && Array.isArray(st.frozen) && st.frozen.length === S.positions.length) {
      S.engineFrozen = st.frozen; // engine-truth lock badges for the ribbon
    }
    trustDial?.update(st);
    const running = st.state === 'running';
    const wasRunning = S.solveRunning;
    if (running !== S.solveRunning) {
      // the server refuses table/hero changes mid-solve (409) — mirror it
      S.solveRunning = running;
      els.applyBtn.disabled = running;
    }
    if (st.gaps && st.gaps.length) {
      S.lastGaps = st.gaps;
    } else if (st.accuracy_iteration === null) {
      S.lastGaps = null; // a changed model must not retain the old gap claim
    }
    renderModel(); // cheap: it skips unless its rendered state changed
    const err = st.error || ''; // a crashed worker is not a STOP
    // the engine could not load its realization fit and priced with a fallback:
    // reword its note for this game's model, show it every time, toast it once
    const realizationNote = (st.realization_note || '').replace(
      'balanced uses raw equity; legacy calibrated uses positional values',
      currentModel(S.activeModel)
        ? 'using showdown-equity estimates until the fit is available'
        : 'using the saved game’s fallback values until the fit is available');
    if (st.realization_note && S.lastRealizationNote !== st.realization_note) {
      S.lastRealizationNote = st.realization_note;
      toast(realizationNote, true);
    }
    const shown = publishedIteration(st);
    // each fact once: the progress bar has a running solve's iteration and
    // gap, the size line has memory and the planned engine (preflop_status.js)
    statusChips.replaceChildren(...chipsFor(st, {
      positions: S.positions, formEngine: S.formEngine, stopping: isStopping(st, S.stopRequested),
    })
      .map(chip => statusChip(chip.label, chip.tip)));
    const warnings = [err, realizationNote, st.preview_note || ''].filter(Boolean);
    statusWarn.textContent = warnings.join(' \u00b7 ');
    statusWarn.classList.toggle('hidden', !warnings.length);
    statusWarn.style.color = err ? '#e8847a' : '';
    els.solve.textContent = st.state === 'done' || st.state === 'stopped' ? 'RE-SOLVE' : 'SOLVE';
    els.solve.classList.toggle('hidden', st.state === 'running');
    els.stop.classList.toggle('hidden', st.state !== 'running');
    if (!running) S.stopRequested = false;
    const stopping = isStopping(st, S.stopRequested);
    showStopping(stopping);
    // run timer: wall-clock since this run started (or since the page found
    // it already running)
    const secs = Math.max(0, Math.round((Date.now() - (S.runStart || Date.now())) / 1000));
    const clock = `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, '0')}`;
    if (st.state === 'running') {
      if (S.lastState !== 'running') {
        S.gap0 = null;
        S.runPct = 0;
        // st.iteration is the solver's CUMULATIVE counter (it survives
        // resumes and save/load) — baseline it so the bar measures THIS run
        S.runBase = st.iteration;
        S.runStart ??= Date.now();
      }
      if (S.gap0 == null && st.gap_total > 0) S.gap0 = st.gap_total;
      // Progress is convergence toward the 0.005 bb gap target (log scale),
      // with the iteration cap as a floor; monotonic within a run. The 3000
      // maximum is a safety net, not the destination — most solves stop at
      // the target long before it.
      const gapProg = S.gap0 > 0.005 && st.gap_total > 0
        ? Math.log(S.gap0 / st.gap_total) / Math.log(S.gap0 / 0.005) : 0;
      const runIter = Math.max(0, st.iteration - (S.runBase || 0));
      S.runPct = Math.max(S.runPct,
        100 * Math.max(runIter / SOLVE_ITERS, Math.min(1, Math.max(0, gapProg))));
      progressSet(S.runPct, runningLabel(st, { clock, shown, earlyPreviews, stopping }));
    } else if (wasRunning) {
      // a run just ended (target hit, max iterations, STOP — or a crash,
      // which the engine reports in `error` and must not read as a STOP)
      S.runBase = null;
      S.runStart = null;
      if (st.error) {
        progressSet(100, `stopped — ${st.error}`);
        toast(st.error, true);
      } else {
        progressSet(100, endedLabel(st, clock));
      }
      setTimeout(() => { if (!starting && !S.solveRunning) progressHide(); }, 1200);
      if (!externalSync && S.heroPending && S.model?.hero != null && st.iteration > 0 && !st.error) {
        reapplyHero(lockStamp(st)); // deferred hero: bound strictly to our own solve's revision
      }
    }
    S.lastState = st.state;
    const nextPublicationKey = [publicationKey(st), lockStamp(st), st.locks_moved, running].join('/');
    if (nextPublicationKey !== lastPublicationKey && S.built) {
      lastPublicationKey = nextPublicationKey;
      lastIter = shown;
      renderSaveState();
      if (!canon.on) refresh(); // only a coherent published snapshot changed
    }
    if (st.state !== 'running' && S.polling !== null && shown === lastIter) stopPolling(epoch);
  }

  // ----- node navigation / rendering -----
  let ribbonCursor = null;
  let revealRibbonCursor = false;
  function updateRibbonScroll() {
    const el = els.ribbon;
    const width = el.parentElement.clientWidth;
    if (!width) return; // the lab tab is hidden
    // Compare with the full wrapper, so showing the arrows cannot cause a
    // resize/show/hide loop at the overflow threshold.
    const overflow = el.scrollWidth > width + 2;
    els.ribbonLeft.classList.toggle('hidden', !overflow);
    els.ribbonRight.classList.toggle('hidden', !overflow);
    if (revealRibbonCursor) {
      const current = el.querySelector('.current');
      if (current) {
        const bounds = el.getBoundingClientRect(), selected = current.getBoundingClientRect();
        if (selected.left < bounds.left) el.scrollLeft -= bounds.left - selected.left;
        else if (selected.right > bounds.right) el.scrollLeft += selected.right - bounds.right;
      }
      revealRibbonCursor = false;
    }
    els.ribbonLeft.disabled = el.scrollLeft <= 1;
    els.ribbonRight.disabled = el.scrollLeft >= el.scrollWidth - el.clientWidth - 1;
  }
  for (const [button, direction] of [[els.ribbonLeft, -1], [els.ribbonRight, 1]]) {
    button.addEventListener('click', () => els.ribbon.scrollBy({
      left: direction * Math.max(140, els.ribbon.clientWidth * .7),
      behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth',
    }));
  }
  els.ribbon.addEventListener('scroll', updateRibbonScroll, { passive: true });
  // A click must not leave focus on the strip: the next key press of any kind would then draw its
  // focus outline around the whole ribbon, a second border outside the spot being viewed. Focus from
  // the keyboard stays (the arrow keys go along the line, and the strip follows).
  els.ribbon.addEventListener('mousedown', () => setTimeout(() => {
    if (document.activeElement === els.ribbon) els.ribbon.blur();
  }, 0));
  // Trackpads and the native scrollbar work directly. A vertical mouse wheel
  // also moves a long ribbon, but still scrolls the page at either end.
  els.ribbon.addEventListener('wheel', event => {
    if (event.ctrlKey || Math.abs(event.deltaX) >= Math.abs(event.deltaY)) return;
    const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? els.ribbon.clientWidth : 1);
    const max = els.ribbon.scrollWidth - els.ribbon.clientWidth;
    if ((delta < 0 && els.ribbon.scrollLeft > 0) || (delta > 0 && els.ribbon.scrollLeft < max - 1)) {
      els.ribbon.scrollLeft += delta;
      event.preventDefault();
    }
  }, { passive: false });
  new ResizeObserver(updateRibbonScroll).observe(els.ribbon);

  /** What to do next, in the chart's place while there is no chart. Where the
   *  line above it says what is wrong, that is enough. */
  function renderNoChart() {
    const say = S.view || canon.folder || (S.staleGame && !canon.on) ? null : noChart({
      canonical: canon.on, charts: canon.summary?.total,
      doing: switching, empty: S.noGame, built: S.built,
      running: solveAsked || starting || S.solveRunning, iteration: lastIter, button: els.solve.textContent,
    });
    const [title, text] = els.empty.children;
    if (say && title.textContent !== say.title) title.textContent = say.title; // only on change: this runs on every poll
    if (say && text.textContent !== say.text) text.textContent = say.text;
    els.empty.classList.toggle('hidden', !say);
  }

  function clearRightPanel() {
    ++refreshSeq;
    walk.forget();
    lockBox.hide();
    els.preview.classList.add('hidden');
    reachWarning.className = 'pfl-reach-warning hidden';
    delete reachWarning.dataset.tip;
    delete reachWarning.dataset.tipHtml;
    els.ribbon.innerHTML = '';
    ribbonCursor = null;
    updateRibbonScroll();
    els.nodeTitle.textContent = '';
    renderEvidenceLink(els.nodeEvidence, null);
    S.view = null;
    renderStudy();
    renderExportCard();
    hideGrid();
    renderNoChart();
  }

  let refreshSeq = 0;

  // The keys that walk the line, as in Browse (line_keys.js). `onScreen` is what the strip shows: when that
  // is not what was asked for last, a decision is still on its way.
  let onScreen = {};
  const replacingLine = () => switching && !canon.on;
  const walk = walkByKeys({
    shown: () => !!S.view && !!S.lineHist && !replacingLine() && els.ribbon.getClientRects().length > 0,
    busy: () => onScreen.seq !== refreshSeq || onScreen.cursor !== S.cursor || onScreen.line !== S.lineP,
    press: walkKey,
  });
  /** What a key does here, false when it does nothing. */
  function walkKey(key) {
    const at = S.cursor.length, h = S.lineHist[at];
    // a seat the ready-made charts fold by itself has no decision to stop at
    const next = (d, by) => { while (S.lineHist[d]?.forced) d += by; return d; };
    let to;
    if (key === 'Backspace' || key === 'ArrowLeft') to = next(at - 1, -1);
    else if (key === 'ArrowRight') to = next(at + 1, 1);
    else {
      const k = h?.kind === 'action' ? actionKeys(h.actions).indexOf(key) : -1;
      if (k < 0) return false;
      if (h.chosen === k) to = next(at + 1, 1); // it is on the line: go along it
      else {
        S.lineP = [...S.lineP.slice(0, at), k];
        to = at + 1;
      }
    }
    if (to < 0 || to > S.lineP.length) return false;
    S.cursor = S.lineP.slice(0, to);
    refresh();
    return true;
  }
  /** Draw what was read, then press the keys that waited for it. */
  function drawNode() {
    renderRibbon();
    renderNode();
    onScreen = { seq: refreshSeq, cursor: S.cursor, line: S.lineP };
    walk.ready();
  }

  // A status without a state has no game behind it.
  const lostTo = st => (st?.state ? 'other' : 'gone');

  /** Is the game on screen still the one on the server? Asked before SOLVE,
   *  BUILD and LOAD: an idle page does not poll, so it cannot know yet that
   *  GTOpen was restarted or that another tab opened a game. */
  async function checkGame() {
    if (!S.built || S.staleGame || !lockBox.stamp) return;
    let st;
    try { st = await api.pfStatus(); } catch { return; } // the request itself will say what is wrong
    if (lockBox.stamp && st.session_id !== lockBox.session) gameChanged(lostTo(st));
    else if (lockStamp(st) === lockBox.stamp) takeSaved(st.saved); // BUILD and LOAD ask before an unsaved game goes
  }

  // An idle page asks nothing. Another window can have saved the game, solved
  // it on or closed it since, or its save can be gone: so it asks once when
  // the user comes back to it.
  function lookAgain() {
    if (S.built && !S.staleGame && S.polling === null && !checking && !switching && !starting && !document.hidden) startPolling();
  }
  window.addEventListener('focus', lookAgain);
  document.addEventListener('visibilitychange', lookAgain);

  // The game on screen is not the server's any more. Everything that acts on
  // it goes dead, but the form stays the user's: SOLVE, BUILD and LOAD open
  // the next game from here (`replaceGame`), and `gameShown` wakes the rest.
  function gameChanged(why) {
    S.staleGame = why;
    stopPolling(pollEpoch);
    S.solveRunning = false;
    S.stopRequested = false;
    S.lastState = null;
    els.stop.classList.add('hidden');
    for (const control of [els.hero, els.applyBtn, els.stop]) control.disabled = true;
    renderSaveState();
    els.modelBox.inert = true;
    trustDial?.update(null);
    progressHide();
    lockBox.hide();
    if (canon.on) return;
    clearRightPanel();
    els.nodeTitle.textContent = why === 'gone'
      ? 'GTOpen was restarted and this game is closed. SOLVE builds it again, or load a saved game.'
      : 'Another game is open now. Refresh the page to see it. SOLVE builds the game in the form instead.';
  }

  function gameShown() {
    if (!S.staleGame) return;
    S.staleGame = false;
    els.modelBox.inert = false;
    els.hero.disabled = false;
    showStopping(false);
  }

  function nodeFailed(seq, error) {
    if (seq !== refreshSeq) return;
    if (noGame(error) && !canon.on) { gameChanged('gone'); return; }
    clearRightPanel();
    toast(error.message, true);
    els.nodeTitle.textContent = 'Could not load this decision. ';
    // Neither the old strip nor its lock buttons belong to the requested
    // decision. Retry the current path without leaving old controls live.
    const retry = document.createElement('button');
    retry.type = 'button';
    retry.className = 'btn ghost xs';
    retry.textContent = 'Try again';
    retry.addEventListener('click', () => {
      if (els.nodeTitle.contains(retry)) refresh();
    });
    els.nodeTitle.append(retry);
  }

  async function refresh() {
    lockBox.suspend();
    if (canon.folder) {
      ++refreshSeq;
      S.view = folderView(folderCharts, folderRoot, S.cursor);
      S.lineHist = S.cursor.length === S.lineP.length ? S.view.history : folderView(folderCharts, folderRoot, S.lineP).history;
      decision.value = S.view.id ?? '';
      copyForModel.classList.toggle('hidden', S.view.kind !== 'action' || S.view.partial);
      drawNode();
      return;
    }
    if (canon.on) return refreshCanonical();
    if (S.staleGame) { if (!switching) gameChanged(S.staleGame); return; } // a build shows its own progress
    if (!S.built || switching || starting || lockBox.busy) return;
    if (lastIter < 2) {
      clearRightPanel(); // the table can still have locks after a model reset
      const seq = refreshSeq;
      try {
        const list = lockBox.enabled && !lockBox.listCurrent && !S.solveRunning ? await api.pfLocks() : null;
        if (seq !== refreshSeq) return;
        if (list && list.lock_state?.session_id !== lockBox.session) { gameChanged('other'); return; }
        if (list && lockStamp(list.lock_state) !== lockBox.stamp) { lastPublicationKey = ''; startPolling(); return; }
        lockBox.show(null, [], [], [], list);
      } catch (e) { nodeFailed(seq, e); }
      return;
    }
    // poll-driven and click-driven refreshes race each other: an older
    // response resolving last must not repaint over the newer one
    const seq = ++refreshSeq;
    try {
      const needLine = S.cursor.length !== S.lineP.length;
      const [view, lineView, list] = await Promise.all([
        api.pfNode(S.cursor),
        needLine ? api.pfNode(S.lineP) : Promise.resolve(null),
        lockBox.enabled && !S.solveRunning ? api.pfLocks() : null,
      ]);
      if (seq !== refreshSeq) return; // stale: superseded while in flight
      if (lockBox.stamp) {
        const stamp = lockStamp(view.publication);
        if (view.publication?.session_id !== lockBox.session) { gameChanged('other'); return; }
        if (stamp !== lockBox.stamp || (lineView && stamp !== lockStamp(lineView.publication))
          || (list && stamp !== lockStamp(list.lock_state))) {
          // A solve or an edit landed between the two reads. Re-fetch a
          // coherent line before enabling any button on the old chart.
          lastPublicationKey = '';
          startPolling();
          return;
        }
      }
      S.view = formatPreflopView(view, JSON.parse(S.builtCfg || '{}'));
      S.lineHist = lineView ? formatPreflopView(lineView, JSON.parse(S.builtCfg || '{}')).history : S.view.history;
      lockBox.show(S.view, S.lineP, S.lineHist, actionColors(S.view.actions), list);
    } catch (e) { nodeFailed(seq, e); return; }
    drawNode();
  }

  /** How the results name a seat: a straddling seat reads "UTG (str)".
   *  The pre-solved charts name their straddle seat themselves. */
  function seatShown() {
    const cfg = !canon.on && S.builtCfg ? JSON.parse(S.builtCfg) : {};
    const straddlers = straddleSeats(cfg).map(seat => cfg.positions[seat]);
    return pos => straddleLabel(pos, straddlers);
  }

  /** The built game's straddles, in the order they were posted: [{pos, label, kind}]. */
  const straddlePostsOf = cfg =>
    straddleSeats(cfg).map(seat => ({ pos: cfg.positions[seat], label: `Straddle ${cfg.posts[seat]} bb`, kind: 'straddle' }));

  /** Chosen steps of the line up to the cursor: [{pos, label, kind}]. */
  function takenSteps(upTo) {
    const cfg = !canon.on && S.builtCfg ? JSON.parse(S.builtCfg) : {};
    const out = straddlePostsOf(cfg);
    (S.lineHist || []).slice(0, upTo).forEach(h => {
      if (h.chosen != null && h.actions[h.chosen]) {
        const a = h.actions[h.chosen];
        out.push({ pos: h.actor_pos, label: a.label, kind: a.kind });
      }
    });
    return out;
  }

  // Browse-style ribbon: one segment per decision along the FULL line, every
  // available action as a chip with its frequency. Clicking the taken chip
  // (or the segment) views that point without losing the line; clicking a
  // different chip branches the line there.
  function renderRibbon() {
    syncModelColors();
    const el = els.ribbon;
    const scrollLeft = el.scrollLeft;
    el.innerHTML = '';
    const cfg = !canon.on && S.builtCfg ? JSON.parse(S.builtCfg) : {};
    const shown = seatShown();
    straddlePostsOf(cfg).forEach(st => {
      const post = document.createElement('div');
      post.className = 'hist-seg pfl-straddle-post';
      post.innerHTML = `<div class="hist-head"><span>${esc(shown(st.pos))}</span></div><div class="hist-chip">${esc(st.label)}</div>`;
      post.dataset.tip = `A straddle. ${cfg.positions[preflopOrder(cfg)[0]]} acts first before the flop.`;
      el.appendChild(post);
    });
    const hist = S.lineHist || [];
    const renderedLine = S.lineP.slice();
    const seq = refreshSeq;
    const cursor = S.cursor.length;
    // spots the solve never really worked on (pre-solved GTO charts are not a solve: no marks)
    const levels = canon.on ? [] : segmentLevels(hist);
    hist.forEach((h, d) => {
      const seg = document.createElement('div');
      const path = renderedLine.slice(0, d);
      const unsolved = levels[d] === 'unsolved';
      seg.className = 'hist-seg' + (d === cursor ? ' current' : '') + (unsolved ? ' unsolved' : '');
      const head = document.createElement('div');
      head.className = 'hist-head';
      if (h.kind === 'action') {
        const si = canon.on ? -1 : S.positions.indexOf(h.actor_pos);
        // lock badge: what the client applied, plus engine-truth freezes
        // (e.g. hero mode pins the other seats) when the server reports them
        const locked = si >= 0 && ((S.applied && S.applied[si] !== 'live') ||
          (S.engineFrozen && S.engineFrozen[si]));
        const adaptive = S.model?.seats[si]?.profile?.response?.adaptive_from != null && !S.engineFrozen?.[si];
        head.title = adaptive ? 'Modeled ordinary actions; adaptive large-bet responses' : '';
        // a seat the charts fold automatically says why where its pot would be
        const point = !canon.on && lockBox.isLocked(path);
        const badge = point ? '<span class="hist-lock" data-tip="Node lock at this decision.">🔒</span>'
          : adaptive ? '↔ ' : locked ? '🔒 ' : '';
        if (point) seg.classList.add('pfl-point-lock');
        head.innerHTML = `<span>${badge}${esc(shown(h.actor_pos))}</span>` +
          (h.forced ? '<b class="no-chart">no chart</b>' : canon.folder ? '' : `<b>${h.pot.toFixed(1)}</b>`);
        const position = head.querySelector('span');
        position.dataset.modelSeat = si;
        position.style.color = seatModelColor(si);
      } else if (h.kind === 'range') {
        head.textContent = h.actor_pos;
      } else {
        head.innerHTML = h.kind === 'pot_share'
          ? `<span>FLOP</span><b>${h.pot.toFixed(1)}</b>`
          : `<span>END</span><b>${h.pot.toFixed(1)}</b>`;
      }
      seg.appendChild(head);
      seg.dataset.tip = d === cursor
        ? ''
        : 'Click to view this point (the line is kept). The keys ← and → go along the line.';
      if (unsolved) seg.dataset.tip = (seg.dataset.tip ? seg.dataset.tip + ' ' : '') +
        'Not solved: the line that leads here is one the solution almost never plays.';
      if (h.forced) {
        seg.classList.add('forced');
        seg.dataset.tip = autoFoldTip(h.actor_pos);
      }
      seg.addEventListener('click', () => {
        if (seq !== refreshSeq || replacingLine()) return;
        if (d !== cursor) { S.cursor = path; refresh(); }
      });
      if (h.kind === 'action') {
        const keys = d === cursor && !h.forced ? actionKeys(h.actions) : [];
        h.actions.forEach((a, k) => {
          const chip = document.createElement('div');
          const rare = !canon.on && !h.strategy_note && !(a.freq >= RARE_STEP);
          chip.className = 'hist-chip' + (h.chosen === k ? ' taken' : '') + (rare ? ' rare-step' : '');
          chip.classList.add('has-frequency');
          const actionLabel = document.createElement('span');
          actionLabel.textContent = h.forced ? 'Auto-fold' : a.label;
          const frequency = document.createElement('span');
          frequency.className = 'hist-frequency';
          // an automatic fold is not a chart frequency: no "100%"
          frequency.textContent = h.forced ? '' : h.strategy_note ? "—" : frequencyText(a.freq);
          if (!canon.on && !h.strategy_note) lockBox.compare(frequency, path, k, a);
          chip.append(actionLabel, frequency);
          chip.dataset.tip = h.chosen === k
            ? `${shown(h.actor_pos)} takes ${a.label} ${frequencyDetail(a.freq)} of the time here. Click to view the moment just after it.`
            : `${shown(h.actor_pos)}: ${a.label} ${frequencyDetail(a.freq)} of the time. Click to ${h.chosen == null ? 'take' : 'branch the line onto'} this action.`;
          if (h.strategy_note) chip.dataset.tip = h.strategy_note;
          else if (h.forced) chip.dataset.tip = autoFoldTip(h.actor_pos);
          else if (a.freq === 0 && !canon.folder) chip.dataset.tip += ' Never played here, so the spots after it may not be solved.';
          else if (rare) chip.dataset.tip += ` The solution has all but dropped this action, so the spots after it are not solved. To study them, take this action and click "${HOW_LABEL}" above the chart.`;
          if (a.sizingHint) chip.dataset.tip += ` ${a.sizingHint}`;
          if (keys[k]) chip.dataset.tip += ` Its key is ${keys[k]}.`;
          chip.addEventListener('click', (e) => {
            e.stopPropagation();
            if (seq !== refreshSeq || replacingLine()) return;
            if (h.chosen === k) {
              S.cursor = renderedLine.slice(0, d + 1); // view after the taken action
            } else {
              S.lineP = [...path, k]; // branch (or advance) here
              S.cursor = S.lineP.slice();
            }
            refresh();
          });
          seg.appendChild(chip);
        });
      } else {
        const chip = document.createElement('div');
        chip.className = 'hist-chip taken';
        chip.textContent = h.kind === 'range' ? 'range' : h.kind === 'pot_share' ? 'flop reached' : 'hand over';
        seg.appendChild(chip);
      }
      el.appendChild(seg);
    });
    el.scrollLeft = scrollLeft;
    const cursorKey = JSON.stringify(S.cursor);
    revealRibbonCursor ||= cursorKey !== ribbonCursor;
    ribbonCursor = cursorKey;
    updateRibbonScroll();
  }

  /** Why the charts folded a seat without asking: shown on that seat in the ribbon. */
  function autoFoldTip(pos) {
    return `Folded automatically: the pre-solved GTO charts have no chart for ${pos} at this point. ` +
      `They only cover the common lines, and the next chart on this line assumes ${pos} folded.`;
  }

  function actionColors(actions) {
    // raises darken with size rank (the tree lists them ascending); a jam
    // always takes the overbet shade so it reads the same at every node
    const raises = actions.filter(a => !COLORS[a.kind] && a.kind !== 'jam').length;
    let r = 0;
    return actions.map(a => {
      if (COLORS[a.kind]) return COLORS[a.kind];
      if (a.kind === 'jam') return RAISE_SHADES[3];
      // 1 size -> small; 2 -> small, medium; 3+ -> small … large
      const k = raises <= 1 ? 0 : Math.min(2, Math.round((r / (raises - 1)) * 2));
      r += 1;
      return RAISE_SHADES[k];
    });
  }

  function renderNode() {
    const v = S.view;
    renderNoChart();
    // a line the solution (almost) never plays is not solved: a warning icon above the chart says so, in words
    const lineWarning = canon.on || v.strategy_note ? null : lineNote(lineStatus(v));
    reachWarning.className = `pfl-reach-warning ${lineWarning ? lineWarning.level : 'hidden'}`;
    if (lineWarning) {
      reachWarning.setAttribute('aria-label', lineWarning.title.replace(/\.$/, ''));
      reachWarning.dataset.tip = lineNoteText(lineWarning);
      reachWarning.dataset.tipHtml = `<b class="tip-title">${esc(lineWarning.title)}</b>${esc(lineWarning.text)}` +
        (lineWarning.fix ? `\n\n${esc(lineWarning.fix)}` : '');
    } else {
      delete reachWarning.dataset.tip;
      delete reachWarning.dataset.tipHtml;
    }
    for (const el of [els.grid, els.legend]) el.classList.toggle('pfl-unsolved', lineWarning?.level === 'unsolved');
    // (after a lock change OLD SOLVE or RE-SOLVING stands there instead)
    const preview = isPreview(v.publication) && !(v.publication.locks_moved && lockBox.enabled);
    els.preview.classList.toggle('hidden', !preview);
    if (preview) els.preview.dataset.tip = previewTip(v.publication);
    renderEvidenceLink(els.nodeEvidence, v.model_evidence);
    renderStudy();

    const shown = seatShown();
    // At a decision the ribbon says who acts and what they face, so the title has words only for
    // what it cannot say: a flop's pots, who wins when all fold, an error (Matt, 2026-12-29).
    els.nodeTitle.textContent = '';

    if (v.strategy_note) {
      hideGrid();
      renderExportCard();
      els.gridCap.innerHTML = `<div class="pfl-unavailable" role="status"><strong>${canon.on ? "No pre-solved GTO chart here" : v.strategy_note.startsWith("Unreachable") ? "The solution never reaches this line" : "No solved strategy at this point"}</strong><p>${esc(v.strategy_note)}</p></div>`;
      return;
    }
    let continuation = null;
    if (v.kind !== 'action' || canon.on) handLine.clear();
    if (v.kind === 'action') {
      const colors = actionColors(v.actions);
      S.colors = colors;
      els.rangeSeg.innerHTML = '';
      els.grid.classList.remove('hidden');
      els.fillSeg.classList.remove('hidden');
      paintGrid();
      renderLegend(v, colors);
      if (!canon.on) {
        els.gridCap.innerHTML = '<div class="pfl-hand"></div>';
        handLine.show(els.gridCap.firstElementChild, S.cursor.join('/'),
          `Showing <b>${esc(shown(v.actor_pos))}</b>. Point at a hand, or tap it, for exact numbers.`);
      } else if (canon.folder) {
        els.gridCap.textContent = v.label + (v.partial ? ' · Only some hands are listed. Percentages are for those hands alone.' : '');
      } else {
        els.gridCap.innerHTML =
          `Grid = <b>${esc(v.actor_pos)}</b>'s pre-solved GTO chart at this point (${esc(v.game.label)} · ${esc(v.game.variant_label)} · ${esc(v.game.depth)} bb)` +
          (v.chart ? `: <b>${esc(v.chart.family_label)}</b>, ${esc(v.chart.label)}` : '') +
          `.` +
          (v.note ? `<div class="pfl-context-note">${esc(v.note)}</div>` : '');
      }
      if (v.contextual_prediction && !v.model_evidence) {
        const model = v.contextual_prediction;
        const note = document.createElement('div');
        note.className = 'pfl-context-note';
        note.textContent = `Contextual v1 · ${model.active ? 'using this situation' : 'fallback / override'}${model.nominal_price != null ? ` · call price ${(model.nominal_price * 100).toFixed(1)}%` : ''}. ${model.note}`;
        els.gridCap.appendChild(note);
      }
    } else if (v.kind === 'range') {
      els.rangeSeg.innerHTML = '';
      els.grid.classList.remove('hidden');
      els.fillSeg.classList.add('hidden');
      paintGrid();
      els.gridCap.textContent = v.label;
      els.legend.innerHTML = '<span class="key"><i style="background:#f28c27"></i>Bar height = how much of each hand took this action</span>';
    } else if (v.kind === 'fold_win') {
      const wi = v.live.findIndex(x => x);
      els.nodeTitle.textContent = `everyone folded — ${shown(v.positions[wi])} takes ${v.pot.toFixed(1)} bb`;
      // still worth seeing: the range the winner got through with
      S.rangeSeat = wi;
      els.rangeSeg.innerHTML = '';
      els.grid.classList.remove('hidden');
      els.fillSeg.classList.add('hidden'); // one range and one way to show it: nothing to pick
      paintGrid();
      els.legend.innerHTML =
        `<span class="key"><i style="background:#f28c27"></i>${esc(shown(v.positions[wi]))}'s range when everyone folds. Bar height = how much of each hand gets here</span>`;
      els.gridCap.innerHTML = '';
    } else {
      const live = v.positions.filter((_, i) => v.live[i]).map(shown);
      els.nodeTitle.textContent =
        `FLOP: ${live.join(' vs ')} · pot ${v.pot.toFixed(1)} bb` +
        (v.side_pots?.length
          ? ' · ' + v.side_pots.map((sp, k) => `${k ? `side pot ${k}` : 'main'} ${sp.amount.toFixed(1)} (${sp.seats.map(shown).join(', ')})`).join(' · ')
          : '') +
        (v.spr != null ? ` · SPR ${v.spr.toFixed(1)}` : '');
      // keep the hand grid up: it shows each live player's arriving range
      const liveSeats = v.positions.map((_, i) => i).filter(i => v.live[i]);
      if (!liveSeats.includes(S.rangeSeat)) S.rangeSeat = liveSeats[0];
      els.rangeSeg.innerHTML = '';
      liveSeats.forEach(i => {
        const b = document.createElement('button');
        b.className = S.rangeSeat === i ? 'active' : '';
        b.textContent = shown(v.positions[i]);
        b.addEventListener('click', () => {
          S.rangeSeat = i;
          renderNode();
        });
        els.rangeSeg.appendChild(b);
      });
      els.grid.classList.remove('hidden');
      els.fillSeg.classList.remove('hidden');
      paintGrid();
      els.legend.innerHTML =
        `<span class="key"><i style="background:#f28c27"></i>${esc(shown(v.positions[S.rangeSeat]))}'s range at the flop. Bar height = how much of each hand gets here</span>`;
      els.gridCap.innerHTML = '';
      if (v.continuation) {
        const estimate = v.continuation;
        const estimateNote = estimate.model === 'calibrated'
          ? estimate.note.replace('The calibrated model', 'This saved game’s value model')
          : estimate.note;
        const detail = document.createElement('details');
        detail.className = 'pfl-continuation';
        const rows = [
          ['Pot', estimate.pot_bb],
          ...estimate.players.map(p => [`${p.position}`, p.value_bb]),
          ['Both together', estimate.total_value_bb],
          ['Left over (rake, estimate error)', estimate.unallocated_bb],
        ];
        detail.innerHTML = `<summary>What this flop is worth (estimate)</summary>` +
          `<div class="pfl-continuation-body"><dl>${rows.map(([label,value]) =>
            `<dt>${esc(label)}</dt><dd>${Number(value).toFixed(2)} bb</dd>`).join('')}</dl>` +
          `<div><p>Each player\u2019s average share of the pot from here, with the ranges they arrive with.</p>` +
          `<p>Rake: ${Number(estimate.requested_rake_pct).toFixed(1)}% · ${estimate.requested_rake_cap_bb > 0 ? `cap ${Number(estimate.requested_rake_cap_bb).toFixed(2)} bb` : 'no cap'}.</p>` +
          `<p>${esc(estimateNote)}</p></div></div>`;
        continuation = detail;
      }
    }
    evGrid.show(v);
    renderExportCard(continuation);
  }

  // ----- how to study a line that is not solved -----
  // The steps are the user's to take: the panel names the seat, the tab, the brush and the
  // number, and its buttons only point at the control (or open the seat's editor on the spot).

  let studyShown = false;
  let studySig = '';
  const currentStudyTarget = () => {
    const v = S.view;
    // a branch a seat never takes at all shows no ranges, and is studied the same way
    const blank = v?.strategy_note && !v.strategy_note.startsWith('Unreachable');
    return !v || canon.on || blank ? null : studyTarget(v);
  };
  /** Draw the eye to a control: scroll it into view and ring it for a few seconds. */
  function pointAt(el) {
    if (!el) return;
    el.scrollIntoView({ block: 'nearest', behavior: 'smooth' }); // as little as it takes: the steps stay in view
    el.classList.remove('pfl-pointed');
    void el.offsetWidth; // restart the ring when the same control is pointed at twice
    el.classList.add('pfl-pointed');
    setTimeout(() => el.classList.remove('pfl-pointed'), 3200);
  }
  /** Open a modeled seat's editor on the tab and brush the studied step needs. */
  function openStudyRanges(si, target) {
    openEditor(si);
    if (S.editSeat !== si) return;
    if (target.vs4bet) {
      if (!editingModel()?.profile?.response?.vs_4bet || editorContextualVersion()) {
        pointAt(document.getElementById('pfe-f4b'));
        return;
      }
    } else if (target.entered || target.bucket >= 4) return;
    document.querySelector(`#pfe-buckets button[data-b="${target.bucket}"]`)?.click();
    if (target.vs4bet) {
      S.editReraiseContext = 'vs_4bet';
      paintBucket(); updateRangeNote();
    }
    if (target.bucket === 1) {
      const contexts = S.model.seats[si].profile?.response?.limp_contexts || [];
      const at = contexts.findIndex(c => c.limpers === target.limpers && !!c.free_check === target.freeCheck);
      if (at >= 0) { S.editLimpContext = at; paintBucket(); updateRangeNote(); }
    }
    document.querySelector(`#pfe-palette button[data-a="${target.kind === 'check' ? 'call' : target.kind}"]:not(:disabled)`)?.click();
  }
  function renderStudy() {
    const target = currentStudyTarget();
    if (!target) studyShown = false; // the steps belong to the line they were opened on
    studyOpen.classList.toggle('hidden', !target);
    studyOpen.setAttribute('aria-expanded', String(studyShown));
    studyPanel.classList.toggle('hidden', !studyShown);
    renderEditorStudyHint(target);
    if (!studyShown) { studySig = ''; studyPanel.replaceChildren(); return; }
    const si = S.positions.indexOf(target.pos);
    const m = S.model?.seats[si];
    const seat = m?.mode === 'ruled'
      ? { state: seatSigOf(m) === S.appliedSeatSigs[si] ? 'model' : 'picked', label: m.label }
      : { state: m?.mode === 'frozen' ? 'frozen' : 'solver' };
    const types = ARCHETYPES.map(a => a.name).filter(name => !deletedModels.has(`arch:${name}`));
    const guide = studyGuide(target, seat, types,
      { modelStep: stepEls.model?.textContent.trim(), solveLabel: els.solve.textContent.trim() });
    const sig = JSON.stringify([guide, si, m?.mode, lockBox.enabled, S.cursor]);
    if (sig === studySig) return; // poll() comes through here every second during a solve
    studySig = sig;
    const make = (tag, className, text) => {
      const el = document.createElement(tag);
      if (className) el.className = className;
      if (text != null) el.textContent = text;
      return el;
    };
    const head = make('div', 'pfl-study-head');
    const close = make('button', 'btn ghost xs', 'Close');
    close.type = 'button';
    close.addEventListener('click', () => { studyShown = false; renderStudy(); studyOpen.focus(); });
    head.append(make('strong', '', HOW_LABEL), close);
    const list = make('ol');
    for (const step of guide.steps) {
      const item = make('li', step.done ? 'done' : '');
      item.append(make('span', '', step.text));
      const button = make('button', 'btn ghost xs');
      button.type = 'button';
      if (step.key === 'ranges') {
        button.textContent = `Open ${target.pos}'s ranges`;
        button.disabled = m?.mode !== 'ruled';
        button.dataset.tip = button.disabled ? `Pick a player type for ${target.pos} first (step 1).` : `Opens ${target.pos}'s editor on this spot.`;
        button.addEventListener('click', () => openStudyRanges(si, target));
      } else {
        button.textContent = 'Show me';
        button.dataset.tip = step.key === 'model' ? `Points at ${target.pos}'s row on the left.` : 'Points at the button on the left.';
        button.addEventListener('click', () => pointAt(step.key === 'model' ? els.modelBox.children[si] : els.solve));
      }
      item.append(' ', button);
      list.append(item);
    }
    const model = [make('p', '', guide.why), list, make('p', 'pfl-study-after', guide.after)];
    if (!lockBox.enabled) {
      studyPanel.replaceChildren(head, ...model);
      return;
    }
    const step = make('p', '', `This line gets too little play for reliable ranges. Go back to ${target.pos}’s decision and give ${target.label} a higher frequency in Node locking. Lock the range, then re-solve. `);
    const go = make('button', 'btn ghost xs', `Go to ${target.pos}’s decision`);
    go.type = 'button';
    go.addEventListener('click', async () => {
      if (switching || starting || lockBox.busy || !studyPanel.contains(go) || canon.on) return;
      S.cursor = S.cursor.slice(0, target.index);
      await refresh();
      if (lockBox.unfold()) pointAt(els.lockPanel);
    });
    step.append(go);
    const more = make('details');
    more.append(make('summary', '', 'Study this line with a player model'), ...model);
    studyPanel.replaceChildren(head, step, more);
  }
  studyOpen.addEventListener('click', () => { studyShown = !studyShown; renderStudy(); });
  /** Inside the model editor: where to click for the step the viewed line needs, when it edits that seat. */
  function renderEditorStudyHint(target = currentStudyTarget()) {
    const el = document.getElementById('pfe-study-hint');
    if (!el) return;
    const mine = !!target && S.editSeat != null && S.positions[S.editSeat] === target.pos;
    el.classList.toggle('hidden', !mine);
    el.textContent = mine ? studyEditorHint(target) : '';
  }

  // ----- 4 · MODEL THE PLAYERS -----

  const PCOLORS = { fold: '#4a78c9', call: '#5ca65f', raise: '#e8484d', jam: '#7d3ca3' };
  const BUCKET_NAMES = ['UNOPENED', 'VS LIMPS', 'VS RAISE', 'SQUEEZE', 'VS 3-BET+'];
  const BUCKET_TIPS = [
    'Nobody has entered yet: open-limp, open-raise, or fold.',
    'Facing limper(s), no raise: limp behind, raise, or fold.',
    'Facing one raise and no callers.',
    'Facing a raise that has callers: the squeeze spot.',
    'Facing a re-raise. Choose the situation to see a cold response, the usual response or a separate range against a 4-bet.',
  ];

  // An older engine silently drops unknown profile fields on /table. It
  // can still serve the original five ranges, including old saved players.
  const FOLD_TO_4BET_LEVEL = 69;
  const supportsFoldTo4bet = () => serverLevel >= FOLD_TO_4BET_LEVEL;
  const restartFor4bet = 'Restart GTOpen to use a separate fold to 4-bet range.';
  async function savedPlayer(name) {
    const [profile] = await Promise.all([api.pfProfileGet(name), versionReady]);
    if (!supportsFoldTo4bet() && profile.response?.vs_4bet) throw new Error(restartFor4bet);
    return profile;
  }
  async function generatePlayer(seat, stats, name, adaptive) {
    const out = await api.pfGenerate(seat, stats, name, adaptive);
    if (stats.fold_to_4bet != null && !out.profile.response?.vs_4bet) throw new Error(restartFor4bet);
    return out;
  }

  // Reuse a color for every seat using the same named model. Keep existing
  // assignments when another seat changes, and recycle unused palette entries.
  const modelPalette = ['#7cd3fc', '#fbbf75', '#c4a1ff', '#5ee0bc', '#f59fc4',
    '#e3dc78', '#93b2ff', '#f28f83', '#c1dba0'];
  const modelColors = new Map();
  const modelKey = m => m?.mode === 'ruled' ? (m.label || m.profile?.name || 'Custom') : null;
  function syncModelColors() {
    const keys = new Set((S.model?.seats || []).map(modelKey).filter(Boolean));
    for (const key of modelColors.keys()) if (!keys.has(key)) modelColors.delete(key);
    for (const key of keys) {
      if (!modelColors.has(key)) {
        const used = new Set(modelColors.values());
        modelColors.set(key, modelPalette.find(color => !used.has(color)));
      }
    }
  }
  const seatModelColor = i => modelColors.get(modelKey(S.model?.seats[i])) || '';
  const modelStats = m => m.implied || m.profile?.response?.source_stats || m.stats || null;
  let modelSigRendered = null;
  function renderModel() {
    if (!els.modelBox) return;
    renderApplyState();
    renderModelManager();
    renderStudy(); // its steps follow the seat's model
    syncModelColors();
    els.ribbon.querySelectorAll('[data-model-seat]').forEach(el => {
      el.style.color = seatModelColor(Number(el.dataset.modelSeat));
    });
    // Rebuilding the <select>s closes any dropdown open under the cursor, so
    // skip whenever nothing rendered here actually changed — poll() calls
    // this every second during a solve.
    const sig = JSON.stringify(!S.model ? null : {
      pos: S.positions,
      seats: S.model.seats.map((m, i) => [m.mode, m.selValue || '', m.label,
        modelStats(m), seatModelColor(i), m.profile?.response?.adaptive_from]),
      gaps: S.lastGaps ? S.lastGaps.map(g => g.toFixed(2)) : null,
      applied: !!S.applied,
      edit: S.editSeat,
      arch: ARCHETYPES.map(a => a.name),
      saved: SAVED_PROFILES,
      deleted: [...deletedModels],
      hero: S.model.hero,
      running: !!S.solveRunning,
    });
    if (sig === modelSigRendered) return;
    modelSigRendered = sig;
    els.modelBox.innerHTML = '';
    if (!S.model) return;
    S.model.seats.forEach((m, i) => {
      const row = document.createElement('div');
      row.className = 'pfl-seatrow';
      const sel = document.createElement('select');
      let html = `<option value="live">Solver</option><option value="frozen">Frozen (as solved)</option>`;
      if (ARCHETYPES.length) {
        const available = ARCHETYPES.map((a, k) => [a, k]).filter(([a]) => !deletedModels.has(`arch:${a.name}`));
        for (const [title, entries] of archetypeGroups(available)) {
          if (!entries.length) continue;
          html += `<optgroup label="${esc(title)}">` +
            entries.map(([a, k]) => `<option value="arch:${k}" title="${esc(a.note || '')}">${esc(modelDisplayName(a.name))}</option>`).join('') + '</optgroup>';
        }
      }
      const availableSaved = SAVED_PROFILES.filter(n => !deletedModels.has(`saved:${n}`));
      if (availableSaved.length) {
        // "saved ·" prefix: a saved profile may share an archetype's name,
        // and the CLOSED select shows only the option label
        html += '<optgroup label="saved profiles">' +
          availableSaved.map(n => `<option value="saved:${esc(n)}">saved · ${esc(n)}</option>`).join('') +
          '</optgroup>';
      }
      sel.innerHTML = html;
      sel.dataset.tip = 'Who sits here. Solver: plays the solved strategy. Frozen: stays on what it played ' +
        'at the last solve. Or choose a player type or a saved player to make this seat play like that person.';
      const want = m.mode === 'live' ? 'live' : m.mode === 'frozen' ? 'frozen' : (m.selValue || 'live');
      if (!Array.from(sel.options).some(o => o.value === want)) {
        // the seat's profile matches no option (e.g. a loaded game's
        // archetype profile is not a disk file) — show its name, not blank
        const o = document.createElement('option');
        o.value = want;
        o.disabled = true;
        o.textContent = want.startsWith('custom:') ? m.label : `${m.label} (loaded)`;
        sel.appendChild(o);
      }
      sel.value = want;
      sel.title = sel.selectedOptions[0]?.textContent || m.label;
      sel.disabled = !!S.solveRunning; // table changes are refused mid-solve
      sel.addEventListener('change', () => seatSelect(i, sel));
      const info = document.createElement('span');
      info.className = 'pfl-seatinfo';
      // Implied VPIP/PFR here are first-in rates, which do not exist for BB.
      const useImplied = !!m.implied && i !== unraisedWinner(editorContextualConfig(), S.positions);
      const stats = useImplied ? m.implied : m.profile?.response?.source_stats || m.stats || null;
      info.dataset.tip = (m.note ? m.note + ' \u2014 ' : '') +
        (useImplied ? 'What this seat\u2019s ranges come to' : 'The numbers this player was built from') + ': VPIP / PFR / 3-bet, in percent.';
      info.textContent = m.mode === 'ruled' && stats &&
        [stats.vpip, stats.pfr, stats.threebet].every(Number.isFinite)
        ? `${stats.vpip.toFixed(0)}/${stats.pfr.toFixed(0)}/${stats.threebet.toFixed(1)}%` : '';
      row.innerHTML = `<b>${esc(S.positions[i])}</b>`;
      row.querySelector('b').style.color = seatModelColor(i);
      row.appendChild(sel);
      row.appendChild(info);
      if (m.mode === 'ruled') {
        const ed = document.createElement('button');
        ed.className = 'btn ghost xs';
        ed.textContent = S.editSeat === i ? 'editing…' : 'edit';
        ed.addEventListener('click', () => openEditor(i));
        row.appendChild(ed);
      }
      els.modelBox.appendChild(row);
    });
    // hero options: staged like every other table edit (the badge carries
    // what is not on the engine yet)
    const hero = els.hero;
    const cur = S.model.hero == null ? '' : String(S.model.hero);
    hero.innerHTML = '<option value="">off</option>' +
      S.positions.map((p, i) => `<option value="${i}">${esc(p)}</option>`).join('');
    hero.value = cur;
    hero.disabled = S.staleGame || !!S.solveRunning; // hero changes are refused mid-solve
  }

  async function seatSelect(i, sel) {
    const v = sel.value;
    const m = S.model.seats[i];
    // what the dropdown showed before this pick (renderModel's `want`
    // derivation) — a blocked pick must restore model AND visual state
    const prev = m.mode === 'live' ? 'live'
      : m.mode === 'frozen' ? 'frozen' : (m.selValue || 'live');
    m.selValue = v;
    // staleness guard: rapid re-picks of the same seat race their async
    // fetches — only the response for the NEWEST pick may land on the seat
    const seq = (m.selSeq = (m.selSeq || 0) + 1);
    const fresh = () => S.model && S.model.seats[i] === m && m.selSeq === seq;
    try {
      if (v === 'live') {
        Object.assign(m, { mode: 'live', profile: null, implied: null, label: 'Solver' });
      } else if (v === 'frozen') {
        Object.assign(m, { mode: 'frozen', profile: null, implied: null, label: 'Frozen' });
      } else if (v.startsWith('arch:')) {
        if (lastIter < 1) {
          toast('solve the unlocked game first — profiles distort that equilibrium', true);
          // revert to what the seat actually still is: m.mode/profile were
          // never touched, so showing 'live' here would claim Solver while
          // APPLY/SOLVE still send the previous (e.g. ruled) model
          m.selValue = prev;
          sel.value = prev;
          return;
        }
        const a = ARCHETYPES[+v.slice(5)];
        const out = await generatePlayer(i, a.stats, a.name, adaptiveFrom(a.stats));
        if (!fresh()) return;
        Object.assign(m, { mode: 'ruled', profile: out.profile, implied: out.implied, label: a.name, stats: { ...a.stats },
          postflop: a.postflop ? JSON.parse(JSON.stringify(a.postflop)) : null, painted: false, note: a.note || '' });
      } else if (v.startsWith('saved:')) {
        const prof = await savedPlayer(v.slice(6));
        if (!fresh()) return;
        // painted: any paint in a saved profile happened in an earlier
        // session — protect it from silent auto-GENERATE on stat edits
        Object.assign(m, { mode: 'ruled', profile: prof, implied: null, label: prof.name,
          stats: prof.response?.source_stats || (prof.stats ? { ...prof.stats } : null),
          postflop: prof.postflop || null, painted: true });
      }
      // A pick replaces the seat's profile: its paint history belongs to the
      // old one, and restorePaint would write those bands into the new model.
      delete m.tableFrozen;
      resetPaint(m);
    } catch (e) {
      if (!fresh()) return;
      m.selValue = prev;
      sel.value = prev;
      toast(errText(e), true);
    }
    if (S.editSeat === i && m.mode !== 'ruled') closeEditor();
    S.lastApplyWasSolve = false;
    renderModel();
    if (S.editSeat === i) openEditor(i);
  }

  function sessionSeats(game, hero = game.hero) {
    return (game.seats || []).map((st, i) => {
      // HERO temporarily freezes its opponents. Only explicit table freezes
      // belong in the next /table body. Older servers only sent the mask.
      const frozen = game.table_frozen?.[i] ?? (!!st.frozen && hero == null);
      const profile = st.profile;
      // Loaded buckets may include paint. Keep GENERATE explicit.
      if (profile) return {
        mode: 'ruled', profile, implied: null, label: profile.name, tableFrozen: frozen,
        stats: profile.response?.source_stats || profile.stats || null,
        postflop: profile.postflop || null, selValue: `saved:${profile.name}`, painted: true,
      };
      return frozen
        ? { mode: 'frozen', profile: null, implied: null, label: 'Frozen', selValue: 'frozen' }
        : { mode: 'live', profile: null, implied: null, label: 'Solver', selValue: 'live' };
    });
  }

  const seatFrozen = m => m.mode === 'frozen' || (m.mode === 'ruled' && !!m.tableFrozen);
  const seatPostflop = m => m.mode === 'ruled' ? m.postflop || m.profile?.postflop || null : null;
  // Tendencies travel with the table but never count as a preflop edit.
  const seatSigOf = m => JSON.stringify({
    mode: m.mode, frozen: seatFrozen(m),
    profile: m.mode === 'ruled' ? { ...m.profile, postflop: undefined } : null,
  });
  const postflopSigOf = m => JSON.stringify(seatPostflop(m));
  const postflopDirty = () => S.model.seats.some((m, i) => postflopSigOf(m) !== S.appliedPostflopSigs[i]);
  function seatSnapshot(seats) {
    return {
      applied: seats.map(m => m.mode),
      appliedSeatSigs: seats.map(seatSigOf),
      appliedPostflopSigs: seats.map(postflopSigOf),
    };
  }

  const sameSeat = (a, b, i) => a.appliedSeatSigs[i] === b.appliedSeatSigs[i]
    && a.appliedPostflopSigs[i] === b.appliedPostflopSigs[i];

  function syncSeats(session) {
    const seats = sessionSeats(session);
    const incoming = seatSnapshot(seats);
    const staged = seatSnapshot(S.model.seats);
    for (const [i, local] of S.model.seats.entries()) {
      if (sameSeat(staged, incoming, i)) {
        delete local.conflict;
      } else if (sameSeat(staged, S, i)) {
        if (S.editSeat === i) closeEditor();
        S.model.seats[i] = seats[i];
      } else if (!sameSeat(incoming, S, i)) {
        // Both tabs edited this seat. Keep the draft and require an
        // explicit choice before overwriting the other tab's version.
        local.conflict = true;
      }
    }
    Object.assign(S, incoming);
    S.lastApplyWasSolve = false;
  }
  const pendingSeats = () => !S.model ? [] : S.model.seats.map((_, i) => i)
    .filter(i => seatSigOf(S.model.seats[i]) !== S.appliedSeatSigs[i]);
  // Staged table edits: a seat whose model differs from the engine's copy,
  // plus the hero choice. The postflop-only push rides along, uncounted.
  const pendingChanges = () => {
    const out = pendingSeats();
    if (S.model && (S.model.hero ?? null) !== (S.appliedHero ?? null)) out.push('hero');
    return out;
  };
  function renderApplyState() {
    const n = S.model ? pendingChanges().length : 0;
    els.applyBtn.disabled = S.staleGame || S.syncingSeats || !S.model || S.solveRunning || n === 0;
    els.applyBtn.textContent = !S.model ? 'APPLY'
      : S.syncingSeats ? 'Refreshing table…'
      : n ? `${n} unapplied change${n === 1 ? '' : 's'} · APPLY`
      : S.lastApplyWasSolve ? 'applied with this solve' : 'applied';
  }

  function heroMessage(seat) {
    const others = lockBox.rnrActive ? 'Trust the read is active' : 'others frozen';
    return `hero ${S.positions[seat]} — ${others}`;
  }

  async function applyModel({ fromSolve = false, quiet = false, onTable } = {}) {
    if (S.staleGame || S.syncingSeats || S.solveRunning || switching || starting || heroBusy || lockBox.busy) return false;
    if (!S.model) { toast('build a game first', true); return false; }
    const changedSeats = pendingSeats().length > 0;
    const heroTarget = S.model.hero ?? null;
    const heroBefore = S.appliedHero ?? null;
    // pfTable can mutate hero: a CHANGED table leaves hero mode server-side
    // (an unchanged one keeps it), so the hero call below runs whenever the
    // engine's hero is not the staged one. Hold the hero epoch/busy guard
    // across the WHOLE transaction so poll() can't adopt a /status response
    // fetched mid-apply.
    heroBusy++; heroEpoch++;
    let heroOn = false;
    try {
      if (changedSeats || postflopDirty()) {
        // Capture signatures before the await. A player can keep editing
        // while this request is in flight, including painting this seat.
        const sent = seatSnapshot(S.model.seats);
        const conflicts = S.positions.filter((_, i) => S.model.seats[i].conflict && !sameSeat(sent, S, i));
        if (conflicts.length && !confirm(`${conflicts.join(', ')} changed in another tab. Replace those changes with your edits?`)) return false;
        try {
          // postflop tendencies ride along on the profile, so SAVE GAME and
          // exports keep the villain's whole player model, not just preflop
          const out = await modelWrite(expected => api.pfTable(S.model.seats.map(m => ({
            frozen: seatFrozen(m),
            profile: m.mode === 'ruled' && m.profile
              ? { ...m.profile, postflop: seatPostflop(m) }
              : null,
          })), expected));
          onTable?.(out);
          // New servers return HERO and the revision in the same response.
          if (out.hero !== undefined) S.appliedHero = out.hero;
          else if (!lockBox.stamp) {
            try { S.appliedHero = (await api.pfStatus()).hero ?? null; }
            catch { S.appliedHero = undefined; }
          } else S.appliedHero = undefined;
        } catch (e) { toast(errText(e), true); return false; }
        Object.assign(S, sent);
        for (const m of S.model.seats) delete m.conflict;
      }
      if (heroTarget !== S.model.hero) {
        S.heroPending = false;
      } else if (heroTarget !== S.appliedHero) {
        try {
          await heroCall(heroTarget);
          heroOn = heroTarget != null;
          S.heroPending = false;
          S.appliedHero = heroTarget;
        } catch (e) {
          // Only an unsolved table can be fixed by running a baseline.
          // Frozen HERO, adaptive opponents and other refusals must stop SOLVE.
          S.heroPending = heroTarget != null && heroTarget === S.model.hero
            && e.status === 400 && /^solve the table first\b/i.test(e.detail);
          if (!S.heroPending) {
            toast(errText(e), true);
            renderModel();
            return false;
          }
          if (!fromSolve) toast(`hero ${S.positions[heroTarget]} applies with the next SOLVE — ${errText(e)}`, true);
        }
      } else {
        S.heroPending = false;
      }
    } finally {
      heroBusy--; heroEpoch++;
    }
    if (changedSeats || heroOn) {
      S.savedStamp = null; // the engine no longer holds the on-disk strategies
      renderSaveState();
    }
    S.lastApplyWasSolve = fromSolve && !pendingChanges().length;
    const edited = pendingSeats().length || postflopDirty() || S.model.hero !== heroTarget;
    if (edited) {
      toast('The table changed during APPLY. Apply the new changes before continuing.', true);
    } else if (!quiet && !S.heroPending) {
      toast(changedSeats
        ? 'table applied — the next solve converges fresh'
        : heroOn ? heroMessage(heroTarget)
        : heroBefore != null && heroTarget == null ? 'hero off — the table plays as solved'
        : 'table applied');
    }
    renderModel();
    refresh(); // ribbon gets its lock badges
    // the engine's iteration, frozen mask and trust readout all moved: one
    // status poll (it stops itself again when the run is not running)
    startPolling();
    return !edited;
  }
  els.applyBtn.addEventListener('click', applyModel);

  /** Deferred-hero recovery: called when a run ends with hero still staged
   *  (the engine refused it pre-solve because the table had no strategies to
   *  freeze — now it does). */
  async function reapplyHero(requiredStamp = null) {
    const h = S.model.hero;
    S.heroPending = false;
    try {
      await heroCall(h, requiredStamp);
      S.appliedHero = h;
      S.savedStamp = null; // the hero's block was just reset: not what's on disk
      S.lastApplyWasSolve = true;
      toast(heroMessage(h));
      renderSaveState();
      startPolling(); // adopt the engine's reset iteration and repaint the grid
    } catch (e) { toast(errText(e), true); }
    renderModel();
  }

  // Staging: the hero choice is part of the one unapplied-changes badge.
  els.hero.addEventListener('change', () => {
    if (S.staleGame || !S.model) return;
    S.model.hero = els.hero.value === '' ? null : +els.hero.value;
    S.heroPending = false;
    S.lastApplyWasSolve = false;
    renderModel();
  });

  // ----- profile editor (stats → generate → paint) -----

  let editDraft = null;
  let editorEpoch = 0;
  let contextualPreview = null;
  let contextualPreviewKey = '';
  let contextualPreviewRequest = 0;
  let evidencePreviewKey = '';
  let evidencePreview = null;
  let evidencePreviewRequest = 0;
  let editorCleanup = () => {};
  const editingModel = () => editDraft || S.model?.seats[S.editSeat];
  // Per-bucket paint bookkeeping: `paintedBuckets` drives the badge,
  // `paintBase`/`paintHistory` are the session's undo snapshots.
  const resetPaint = m => { m.paintedBuckets = new Set(); m.paintBase = {}; m.paintHistory = {}; };
  const defaultModelStats = () => ({ vpip: 25, pfr: 18, threebet: 6, fold_to_3bet: 50, squeeze: 5, fourbet: null, flatten: 0.2, raise_size: 'min' });
  // a player made of numbers alone: the editor works out the ranges
  const draftOf = ({ label, stats, postflop = null, note = '' }) => ({ mode:'ruled', label, stats, postflop, note, painted:false, needsGeneration:true,
    profile:{ name:label, buckets:[], response:{adaptive_from:adaptiveFrom(stats)}, stats } });
  async function openLibraryEditor(key) {
    const request = ++editorEpoch;
    managerStatus.textContent = 'Opening model…';
    try {
      let draft;
      if (key?.startsWith('saved:')) {
        const profile = await savedPlayer(key.slice(6));
        draft = { mode:'ruled', profile, label:profile.name, stats:profile.response?.source_stats || profile.stats || null, postflop:profile.postflop || null, painted:true };
      } else {
        await versionReady;
        const arch = key ? ARCHETYPES.find(a => `arch:${a.name}` === key) : null;
        const stats = arch ? structuredClone(arch.stats) : defaultModelStats();
        draft = draftOf({ label: arch ? `${arch.name} copy` : 'New player', stats, postflop: arch?.postflop ? structuredClone(arch.postflop) : null, note: arch?.note });
      }
      if (request !== editorEpoch) return;
      openEditor(0, draft);
    } catch (e) { managerStatus.textContent = e.message; }
  }
  function closeEditor() {
    ++editorEpoch;
    ++contextualPreviewRequest;
    editorCleanup();
    S.editSeat = null;
    editDraft = null;
    els.editor.classList.add('hidden');
    els.editor.innerHTML = '';
    manager.classList.remove('editing');
    libraryPane.classList.remove('hidden');
    managerStatus.textContent = '';
    renderModel();
    if (manager.open) manager.querySelector('.pfl-model-search').focus();
  }

  function openEditor(i, draft = null) {
    editorCleanup();
    const epoch = ++editorEpoch;
    editDraft = draft;
    const m = draft || S.model?.seats[i];
    if (!m) return;
    if (m.mode !== 'ruled' || !m.profile) return;
    evGrid.leave(); // a range is painted over what the seat plays, not over EVs
    const editorMessage = message => { managerStatus.textContent = message; };
    S.editSeat = draft ? null : i;
    S.editBucket = 0;
    S.editLimpContext = 0;
    S.editReraiseContext = 'cold';
    contextualPreview = null;
    contextualPreviewKey = '';
    evidencePreview = null;
    evidencePreviewKey = '';
    ++evidencePreviewRequest;
    ++contextualPreviewRequest;
    manager.classList.add('editing');
    libraryPane.classList.add('hidden');
    if (!manager.open) manager.showModal();
    managerStatus.textContent = draft ? 'Library draft — Save player makes it available in the seat menus.' : 'Editing this seat. Apply model or Re-solve to use the changes in the game.';
    const st0 = m.stats || m.profile.response?.source_stats || defaultModelStats();
    const originalStats = structuredClone(st0);
    const measuredBands = st0.cont_vs_raise_bands?.length > 2 ? structuredClone(st0.cont_vs_raise_bands) : null;
    // measured archetypes carry f32 noise (57.299999...) — show one decimal
    const st = Object.fromEntries(Object.entries(st0).map(([k, v]) => [k, typeof v === 'number' && k !== 'flatten' ? Math.round(v * 10) / 10 : v]));
    els.editor.classList.remove('hidden');
    els.editor.innerHTML = `
      <div style="display:flex;justify-content:space-between;align-items:baseline">
        <b style="font-size:12px">${draft ? 'Library model' : esc(S.positions[i])} — ${esc(m.label)}</b>
        <button class="btn ghost xs" id="pfe-close">Back to models</button>
      </div>
      ${draft ? `<label class="pfe-preview-seat">Generate ranges for <select id="pfe-preview-seat">${S.positions.length ? S.positions.map((pos,k) => `<option value="${k}">${esc(pos)}</option>`).join('') : '<option value="0">Build a Preflop game first</option>'}</select></label>` : ''}
      <div class="pfe-layout"><div class="pfe-settings">
      ${!m.stats && !m.profile.response?.source_stats ? '<div class="dim" style="font-size:10px">This older profile has no saved generation stats. The fields below are defaults; generating will replace its ranges.</div>' : ''}
      ${m.note ? `<div class="dim" style="font-size:10px;line-height:1.4;margin:2px 0 4px">${esc(m.note)}</div>` : ''}
      ${st0.dataset ? `<label style="display:block;margin:8px 0"><input type="checkbox" id="pfe-dataset" checked> Use ${esc(st0.dataset.site)} ${st0.dataset.response_policies?.length ? 'measured preflop ranges' : st0.dataset.empirical_opening ? 'measured opening ranges' : 'measured entry contexts'}</label><div class="dim" style="font-size:10px">Disabled fields show pooled source rates; the dataset supplies the matching hand policies. Uncheck to edit those rates and generate reference-ordered ranges.</div>` : ''}
      <div class="pfl-step" style="margin-top:6px" data-tip="How this player plays before the flop. Each number is how often they do it when the situation comes up.">PREFLOP TENDENCIES</div>
      <div class="field-grid" id="pfe-stats" style="margin:6px 0">
        <label data-tip="VPIP: how often they put money in before the flop by choice, by limping, calling or raising.">VPIP % <input id="pfe-vpip" type="number" value="${st.vpip}" min="1" max="100"></label>
        <label data-tip="PFR: how often they raise before the flop. VPIP minus PFR is how often they just limp or call.">PFR % <input id="pfe-pfr" type="number" value="${st.pfr}" min="0" max="100"></label>
        <label data-tip="How often they raise when everyone has folded to them. Leave empty to work it out from PFR.">open-raise % <input id="pfe-or" type="number" value="${st.open_raise != null ? st.open_raise : ''}" min="0" max="100" step="0.5"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they limp when everyone has folded to them. Regulars almost never do; very loose players limp a third to half the time. Leave empty to work it out from VPIP and PFR.">open-limp % <input id="pfe-ol" type="number" value="${st.open_limp != null ? st.open_limp : ''}" min="0" max="100" step="0.5"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they re-raise when facing one raise and no callers. Their strongest hands 3-bet first.">3-bet % <input id="pfe-3b" type="number" value="${st.threebet}" min="0" max="100" step="0.5"></label>
        <label data-tip="How often they fold to a re-raise after raising themselves, over all seats. The number is for a usual size, such as 8 bb over a raise to 2.5. They fold more to a bigger re-raise, and more of what they opened from a late seat. Players who only called or limped fold more often than this.">fold to 3-bet % <input id="pfe-f3b" type="number" value="${st.fold_to_3bet}" min="0" max="100" step="any"></label>
        <label data-tip="How often they re-raise when a raise has already been called. Most players do this less often than they 3-bet.">squeeze % <input id="pfe-sq" type="number" value="${st.squeeze}" min="0" max="100" step="0.5"></label>
        <label data-tip="How often they fold after 3-betting or squeezing and facing a 4-bet. Online regulars give up about half of those hands, loose passive players less than a fifth. Their strongest hands stay in. The number is for a usual size, such as 20 bb over a 3-bet to 8: they fold more to a bigger one and less to a smaller one. Leave empty to answer as they do against a 3-bet.">fold to 4-bet % <input id="pfe-f4b" type="number" value="${Number.isFinite(st0.fold_to_4bet) ? st0.fold_to_4bet : ''}" min="0" max="100" step="any" placeholder="as vs 3-bet"></label>
        <label data-tip="How often they fold to one raise with no money in yet, over all seats. Online players fold 80 to 90% of the time here. They fold more to a big raise, to one from an early seat and to one over limpers. They fold less from the big blind, where the call costs less, and to a raise from the small blind.">fold vs raise % <input id="pfe-fvr" type="number" value="${st.cont_vs_raise != null ? (100 - st.cont_vs_raise).toFixed(0) : ''}" min="0" max="100"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they fold when they limped and someone raises. Limpers fold much less than players with no money in, about 30 to 55%, and it matters a lot in games with many limpers. The number is for a usual size, about 4 bb: they fold far more to a bigger raise and hardly ever to the smallest.">fold vs raise after limping % <input id="pfe-fvrl" type="number" value="${st.cont_vs_raise_limped != null ? (100 - st.cont_vs_raise_limped).toFixed(0) : ''}" min="0" max="100"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they raise when one or more players have limped in front of them.">iso-raise vs limpers % <input id="pfe-ir" type="number" value="${st.iso_raise != null ? st.iso_raise : ''}" min="0" max="100" step="0.5"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they limp along after other limpers. This is what builds the big multiway pots in loose live games.">limp behind % <input id="pfe-lb" type="number" value="${st.limp_behind != null ? st.limp_behind : ''}" min="0" max="100" step="0.5"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they fold to a raise to at least the size in the second box. Leave it empty for a player who reacts to the size like most do. With it, every raise from that size on goes by this number, and every smaller one by the number for a raise.">fold vs big raise % <span style="display:inline-flex;align-items:center;gap:3px"><input id="pfe-fvrb" type="number" value="${(st.cont_vs_raise_bands && st.cont_vs_raise_bands.length > 1) ? (100 - st.cont_vs_raise_bands[st.cont_vs_raise_bands.length - 1][1]).toFixed(0) : ''}" min="0" max="100"><span class="dim">\u2265</span><input id="pfe-fvrthr" type="number" value="${(st.cont_vs_raise_bands && st.cont_vs_raise_bands.length > 1) ? st.cont_vs_raise_bands[0][0] : ''}" min="1" step="0.5" placeholder="bb" style="width:56px"><span class="dim">bb</span></span><span class="pfe-needs" id="pfe-fvrb-needs" hidden></span></label>
        <label data-tip="How often they fold to a raise that already has callers, with no money in yet. They fold more to a big raise than to a small one.">fold vs squeeze % <input id="pfe-fsq" type="number" value="${st.cont_squeeze != null ? (100 - st.cont_squeeze).toFixed(0) : ''}" min="0" max="100"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="From 0 to 1: which hands they pick, not how many. At 0 they choose hands like a solver, by position and by how well a hand plays. At 1 they play their cards: the same hands from every seat, high cards and anything suited. A regular is about 0.2, a very loose player 0.7 or more.">naiveté <input id="pfe-flat" type="number" value="${st.flatten}" min="0" max="1" step="0.05"></label>
        <label data-tip="The raise size used when there is no measured size for this player: the smallest, the largest, or all-in.">fallback raise size <select id="pfe-size"><option value="min">min</option><option value="max">max</option><option value="jam">jam</option></select></label>
        ${measuredBands ? `<details style="grid-column:1/-1"><summary>Measured raise-size responses · ${measuredBands.length} bands</summary><div class="field-grid" style="margin-top:6px">${measuredBands.map(([bound,continuing],b) => `<label>Fold vs raise ${b===measuredBands.length-1 ? `above ${measuredBands[b-1][0]}` : b===0 ? `up to ${bound}` : `over ${measuredBands[b-1][0]}, up to ${bound}`} bb %<input id="pfe-band-${b}" type="number" min="0" max="100" step="0.1" value="${Math.round((100-continuing)*100)/100}"></label>`).join('')}</div></details>` : ''}
      </div>
      <label class="dim" style="display:block;margin:8px 0" data-tip="Against a raise to at least this share of the stack, this player works out their own reply instead of using fixed numbers. Leave empty to always use the numbers.">Adaptive responses from % of stack
        <input id="pfe-adaptive" type="number" min="1" max="100" step="1" placeholder="blank = fixed" value="${m.profile.response?.adaptive_from != null ? m.profile.response.adaptive_from * 100 : ''}">
      </label>
      <div class="pfl-step" style="margin-top:10px" data-tip="How this player plays after the flop. Used only when you send a spot to postflop setup. Initiative means they made the last bet or raise.">POSTFLOP TENDENCIES</div>
      <div class="field-grid" id="pfe-pf" style="margin:6px 0">
        <label data-tip="How often they bet the flop as the preflop raiser when nobody has bet yet.">c-bet flop % <input id="pfe-cb0" type="number" min="0" max="100"></label>
        <label data-tip="How often they bet the turn when they still have the initiative and nobody has bet: after their flop bet was called, or after the flop was checked through.">turn barrel % <input id="pfe-cb1" type="number" min="0" max="100"></label>
        <label data-tip="How often they bet the river when they still have the initiative and nobody has bet.">river barrel % <input id="pfe-cb2" type="number" min="0" max="100"></label>
        <label data-tip="How often they fold to a bet of the usual size on the flop, about 40% of the pot. They fold more to a bigger bet and less to a smaller one, and more while three players are in. An all-in counts as half its size, a raise of their own bet as about a quarter of it.">fold vs bet flop % <input id="pfe-fb0" type="number" min="0" max="100"></label>
        <label data-tip="How often they fold to a bet of the usual size on the turn, about 55% of the pot. They fold more to a bigger bet and less to a smaller one, and more while three players are in. An all-in counts as half its size, a raise of their own bet as about a quarter of it.">fold vs bet turn % <input id="pfe-fb1" type="number" min="0" max="100"></label>
        <label data-tip="How often they fold to a bet of the usual size on the river, about half the pot. They fold more to a bigger bet and less to a smaller one, and more while three players are in. An all-in counts as half its size, a raise of their own bet as about a quarter of it.">fold vs bet river % <input id="pfe-fb2" type="number" min="0" max="100"></label>
        <label data-tip="How often they fold to a bet as big as the pot, all streets together. It says how much they mind the size: the same number as above for a player who does not look at it, a much higher one for a player who only pays off small bets. Leave empty to react like most players.">fold vs pot-size bet % <input id="pfe-fbp" type="number" min="0" max="100"><span class="pfe-derived dim" style="font-size:9px;margin-left:3px" hidden>derived</span></label>
        <label data-tip="How often they raise a bet of the usual size, on any street. Of the hands they go on with, the same part raises against every size. Their strongest hands raise first.">raise vs bet % <input id="pfe-rvb" type="number" min="0" max="100" step="0.5"></label>
        <label data-tip="How often they bet first into the player who made the last bet or raise, before that player has checked. One number for all streets.">lead % <input id="pfe-lead" type="number" min="0" max="100"></label>
        <label data-tip="How often they bet without the initiative once the player who had it has checked, or when nobody raised. One number for all streets.">stab % <input id="pfe-stab" type="number" min="0" max="100"></label>
        <label data-tip="The bet they usually make, as a percent of the pot. They use the nearest size on the menu, for raises too.">usual bet, % of pot <input id="pfe-bpct" type="number" min="0" step="1"></label>
      </div>
      <div class="btn-row" style="margin-top:8px">
        <button class="btn" id="pfe-gen" data-tip="Rebuilds this seat's ranges from the numbers above, replacing any hands you painted. It lights up when the numbers and the ranges disagree.">GENERATE FROM STATS</button>
        <button class="btn ghost" id="pfe-copyall" data-tip="Copies these numbers to every other seat and builds each seat's ranges for its position. Painted hands are not copied.">COPY TO ALL SEATS</button>
      </div>
      <div id="pfe-implied" class="mono dim" style="font-size:10px;margin:4px 0 6px" data-tip="What the ranges below actually come to. Compare with the numbers above."></div>
      </div><div class="pfe-ranges"><div class="pfl-step" style="margin-top:6px" data-tip="What this seat does with each hand in each situation. Built from the numbers above. Pick a brush and click or drag over hands to change them. A brush can mix actions, such as call 60% and raise 40%. The mouse wheel over a hand shifts it 10% at a time. Copy and paste take a whole chart to another tab or another player. Painted hands stay until GENERATE FROM STATS runs again.">THE RANGES THIS PLAYER PLAYS</div>
      <div id="pfe-rangenote"></div>
      <div id="pfe-study-hint" class="pfe-study-hint hidden" role="note"></div>
      <div class="seg" id="pfe-buckets" style="margin-top:8px">${
        BUCKET_NAMES.map((n, k) => `<button data-b="${k}" class="${k === 0 ? 'active' : ''}" data-tip="${BUCKET_TIPS[k]}">${n}</button>`).join('')
      }</div>
      <label id="pfe-limp-context-row" class="dim hidden" style="font-size:11px;margin-top:6px">Facing <select id="pfe-limp-context"></select></label>
      <div id="pfe-reraise-context-row" class="pfe-response-context hidden">
        <label>Situation <select id="pfe-reraise-context">
          <option value="cold">Facing a re-raise cold</option>
          <option value="entered">After already entering</option>
        </select></label>
        <p id="pfe-reraise-explanation"></p>
        <div id="pfe-contextual-fields" class="hidden">
          <div class="pfe-contextual-inputs">
            <label>Facing <select id="pfe-context-depth"><option value="2">3-bet</option><option value="3">4-bet+</option></select></label>
            <label>Already in (bb) <input id="pfe-context-invested" type="number" min="0" step="0.5"></label>
            <label>Facing total (bb) <input id="pfe-context-to" type="number" min="0" step="0.5"></label>
            <label>Pot before call (bb) <input id="pfe-context-pot" type="number" min="0" step="0.5"></label>
          </div>
          <p id="pfe-contextual-status" role="status" aria-live="polite"></p>
        </div>
      </div>
      <div id="pfe-paint-state" class="dim" style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;font-size:10px;margin-top:6px">
        <span id="pfe-paint-caption"></span>
        <span id="pfe-paint-badge" class="hidden" style="background:#4b3a1a;color:#f3dfb2;padding:1px 6px;border-radius:8px;font-size:9px;letter-spacing:.08em">painted</span>
        <button type="button" class="btn ghost xs hidden" id="pfe-paint-undo" data-tip="Undo the last stroke in this bucket. A drag over several hands is one stroke.">undo</button>
        <button type="button" class="btn ghost xs hidden" id="pfe-paint-clear" data-tip="Discard every stroke in this bucket from this session.">clear</button>
        <button type="button" class="btn ghost xs hidden" id="pfe-chart-copy" data-tip="Copies the chart on show. Open another tab, or another player, and press paste to start from it.">copy</button>
        <button type="button" class="btn ghost xs hidden" id="pfe-chart-paste">paste</button>
      </div>
      <div id="pfe-paint-controls" class="pfl-gridbar pfe-brush" style="margin-top:6px">
        <div class="pfe-brush-parts" id="pfe-palette" role="group" aria-label="Brush">
          <div class="pfe-part" data-part="fold"><button type="button" data-a="fold">FOLD</button><output id="pfe-mix-fold">0%</output></div>
          <div class="pfe-part" data-part="call"><button type="button" data-a="call">CALL</button><label><input id="pfe-mix-call" type="number" min="0" max="100" step="5" inputmode="numeric" aria-label="call %"><span>%</span></label></div>
          <div class="pfe-part" data-part="raise"><button type="button" data-a="raise">RAISE</button><label><input id="pfe-mix-raise" type="number" min="0" max="100" step="5" inputmode="numeric" aria-label="raise %"><span>%</span></label></div>
          <div class="pfe-part" data-part="jam"><button type="button" data-a="jam">JAM</button><label><input id="pfe-mix-jam" type="number" min="0" max="100" step="5" inputmode="numeric" aria-label="all-in %"><span>%</span></label></div>
        </div>
        <div class="pfe-brush-swatch" id="pfe-brush-swatch" role="img" data-tip-click></div>
      </div>
      <div id="pfe-recent" class="pfe-recent hidden" role="group" aria-label="Recent mixes"></div>
      <div id="pfe-not-applicable" class="pfe-not-applicable hidden" role="status">
        <strong>Not applicable — everyone folded; the last live blind wins</strong>
        <p>There is no opening or calling range here.</p>
        <p>Choose <b>Vs Limps</b> for checks and raises, or a defensive tab for responses to bets.</p>
      </div>
      <div id="pfl-paint" class="matrix browse"></div>
      <div id="pfe-paint-totals" class="legend"></div>
      </div></div><div class="btn-row pfe-save-row" style="margin-top:6px">
        <input type="text" id="pfe-name" placeholder="save as…" value="${esc(m.label)}" data-tip="Name for the saved player (saving under an existing name replaces it).">
        <button class="btn" id="pfe-save" data-tip="Saves this player, with their numbers and ranges, to the saves/profiles folder. They then show under saved profiles for every seat, in any game.">SAVE PLAYER</button>
      </div>`;
    document.getElementById('pfe-size').value = st.raise_size || 'min';
    const fold4 = document.getElementById('pfe-f4b');
    // Measured raise and re-raise policies can stay on. They supply no
    // separate fold-to-4-bet target, so this override remains editable.
    if (!supportsFoldTo4bet()) {
      fold4.disabled = true;
      fold4.placeholder = 'Restart GTOpen';
      fold4.closest('label').dataset.tip = restartFor4bet;
    }
    const invalidFold4 = 'Fold to 4-bet must be between 0 and 100%, or blank.';
    function validFold4() {
      const n = Number(fold4.value);
      const valid = !fold4.validity?.badInput && Number.isFinite(n) && n >= 0 && n <= 100;
      fold4.setAttribute('aria-invalid', String(!valid));
      if (!valid) editorMessage(invalidFold4);
      else if (managerStatus.textContent === invalidFold4) editorMessage('');
      return valid;
    }
    fold4.addEventListener('input', () => {
      // Discard pending generations before a late reply can save a range
      // with the number from a subsequent edit.
      clearTimeout(genTimer);
      m.genSeq = (m.genSeq || 0) + 1;
      validFold4();
    });
    // Derived values live in the field that uses them: a blank first-in or
    // fold field shows the number the engine would use, marked derived.
    const numOf = id => { const v = document.getElementById(id)?.value; return v === '' || v == null ? null : +v; };
    const derivedPlaceholders = {
      'pfe-or': () => [numOf('pfe-pfr'), false],
      'pfe-ol': () => [Math.max(0, (numOf('pfe-vpip') ?? 0) - (numOf('pfe-pfr') ?? 0)), false],
      'pfe-ir': () => [numOf('pfe-pfr'), false],
      'pfe-lb': () => [Math.max(0, (numOf('pfe-vpip') ?? 0) - (numOf('pfe-pfr') ?? 0)), false],
      // the engine blends toward 65% of VPIP continuing vs a raise and 50%
      // in the squeeze spot; shown as approximations
      'pfe-fvr': () => [100 - 0.65 * (numOf('pfe-vpip') ?? 0), true],
      'pfe-fsq': () => [100 - 0.5 * (numOf('pfe-vpip') ?? 0), true],
      // blank = the cold number after limping; for big raises it has none:
      // how much more they fold depends on the size
      'pfe-fvrl': () => [numOf('pfe-fvr') ?? (100 - 0.65 * (numOf('pfe-vpip') ?? 0)), true],
    };
    function syncDerived() {
      for (const [id, value] of Object.entries(derivedPlaceholders)) {
        const input = document.getElementById(id);
        if (!input) continue;
        const [v, approx] = value();
        const usable = input.value.trim() === '' && !input.disabled && Number.isFinite(v);
        input.placeholder = usable ? `${approx ? '\u2248' : ''}${Math.max(0, Math.min(100, v)).toFixed(1)}` : '';
        const tag = input.closest('label')?.querySelector('.pfe-derived');
        if (tag) tag.hidden = !usable;
      }
      // a number for big raises counts with its size, and beside one for the
      // smaller raises (collectStats)
      const needs = document.getElementById('pfe-fvrb-needs');
      needs.textContent = numOf('pfe-fvrb') === null ? ''
        : !(numOf('pfe-fvrthr') > 0) ? 'not used without its size'
        : numOf('pfe-fvr') === null ? 'not used without \u201cfold vs raise\u201d' : '';
      needs.hidden = !needs.textContent;
    }
    document.getElementById('pfe-stats').addEventListener('input', syncDerived);
    syncDerived();
    for (const id of ['pfe-context-invested','pfe-context-to','pfe-context-pot']) {
      document.getElementById(id).addEventListener('input', () => {
        refreshContextualPreview();
      });
    }
    document.getElementById('pfe-context-depth').addEventListener('change', () => {
      resetContextualAmounts();
      refreshContextualPreview();
    });
    if (measuredBands) {
      document.getElementById('pfe-fvrb').closest('label').classList.add('hidden');
      document.getElementById('pfe-fvrthr').closest('label').classList.add('hidden');
    }
    const originalInputs = new Map([...document.querySelectorAll('#pfe-stats input, #pfe-stats select')].map(e => [e.id,e.value]));
    const inputUnchanged = id => document.getElementById(id).value === originalInputs.get(id);
    const pfDef = { cbet: [65, 55, 45], fold_to_bet: [45, 48, 52], raise_bet: 9, donk: 22, lead: 4, stab: 40, bet_size: 'min', bet_pct: 50 };
    const pf = m.postflop || pfDef;
    const boxes = postflopBoxes(pf);
    const sizeBox = document.getElementById('pfe-bpct');
    if (boxes.betPct === '') {
      // a profile from before the box: say what it does while the box is empty
      sizeBox.placeholder = boxes.betEmpty;
      sizeBox.closest('label').dataset.tip += ` Empty: always the ${boxes.betEmpty} size on the menu.`;
    }
    if (hasContextualBetting(pf)) {
      // one disabled box for the old single number; no separate stab box
      const legacy = document.getElementById('pfe-lead');
      legacy.disabled = true;
      legacy.closest('label').firstChild.textContent = 'legacy donk / stab % ';
      legacy.closest('label').dataset.tip = 'Shown for reference only. This player\u2019s bets without the initiative are estimated for each street and pot type instead.';
      document.getElementById('pfe-stab').closest('label').classList.add('hidden');
      sizeBox.closest('label').dataset.tip = `The bet they usually make with their other bets and raises, as a percent of the pot (the nearest size on the menu is used). Bets without the initiative keep the solver\u2019s mix of sizes.${boxes.betPct === '' ? ` Empty: always the ${boxes.betEmpty} size on the menu.` : ''}`;
      const note = document.createElement('div');
      note.className = 'dim';
      note.style.cssText = 'font-size:10px;line-height:1.4;margin:4px 0';
      note.textContent = 'Bets without the initiative are estimated for each street and pot type. Where there is little data they stay close to the solver\u2019s play.';
      note.dataset.tip = pf.contextual_betting.source || '';
      document.getElementById('pfe-pf').before(note);
    }
    [['pfe-cb0', pf.cbet[0]], ['pfe-cb1', pf.cbet[1]], ['pfe-cb2', pf.cbet[2]],
     ['pfe-fb0', pf.fold_to_bet[0]], ['pfe-fb1', pf.fold_to_bet[1]], ['pfe-fb2', pf.fold_to_bet[2]],
     ['pfe-fbp', boxes.foldPot], ['pfe-rvb', pf.raise_bet], ['pfe-lead', boxes.lead], ['pfe-stab', boxes.stab], ['pfe-bpct', boxes.betPct]]
      .forEach(([id, v]) => { document.getElementById(id).value = typeof v === 'number' ? Math.round(v * 10) / 10 : v; });
    const originalPfInputs = new Map([...document.querySelectorAll('#pfe-pf input')].map(e => [e.id,e.value]));
    const pfValue = (id, original) => document.getElementById(id).value === originalPfInputs.get(id) ? original : +document.getElementById(id).value;
    const collectPf = () => editPostflopBoxes(pf, {
      cbet: pf.cbet.map((v,j) => pfValue(`pfe-cb${j}`,v)),
      fold_to_bet: pf.fold_to_bet.map((v,j) => pfValue(`pfe-fb${j}`,v)),
      raise_bet: pfValue('pfe-rvb',pf.raise_bet),
    }, {
      lead: document.getElementById('pfe-lead').value,
      stab: document.getElementById('pfe-stab').value,
      betPct: document.getElementById('pfe-bpct').value,
      foldPot: document.getElementById('pfe-fbp').value,
    });
    // an empty box shows what it stands for, like the numbers before the flop
    const showFoldPot = () => {
      const box = document.getElementById('pfe-fbp'), empty = box.value.trim() === '';
      box.placeholder = empty ? `\u2248${Math.round(usualFoldToPot(collectPf().fold_to_bet))}` : '';
      box.closest('label').querySelector('.pfe-derived').hidden = !empty;
    };
    showFoldPot();
    document.getElementById('pfe-pf').addEventListener('input', () => {
      m.postflop = collectPf();
      showFoldPot();
    });
    const changedFold4 = () => {
      const source = m.profile.response?.source_stats || m.profile.stats;
      return numOf('pfe-f4b') !== (source?.fold_to_4bet ?? null);
    };
    document.getElementById('pfe-close').addEventListener('click', async () => {
      // Leaving an assigned seat can beat the debounce or an in-flight reply.
      // Never regenerate a saved or hand-painted range just by closing it.
      if (!draft && !m.painted && lastIter >= 1 && changedFold4() && !await doGenerate(false)) return;
      closeEditor();
    });
    // Every HUD number the editor holds, on top of the seat's current stats
    // (measured overrides the editor has no field for survive a nudge).
    // Fold-vs-raise / big-raise / squeeze are entered as FOLD %, stored as
    // the engine's continue % (blank = leave to the VPIP blend).
    const collectStats = () => {
      const prev = m.stats || {};
      const num = id => { const v = document.getElementById(id).value; return v === '' ? null : +v; };
      const threebet = +document.getElementById('pfe-3b').value;
      const fvr = num('pfe-fvr');
      const fvrb = num('pfe-fvrb');
      const thr = num('pfe-fvrthr');
      const fsq = num('pfe-fsq');
      const fvrl = num('pfe-fvrl');
      const firstIn = { open_raise: num('pfe-or'), open_limp: num('pfe-ol'), iso_raise: num('pfe-ir'), limp_behind: num('pfe-lb') };
      const cont = f => Math.max(threebet, Math.min(100, 100 - f)); // engine requires continue >= 3-bet
      const stats = {
        ...prev,
        vpip: +document.getElementById('pfe-vpip').value,
        pfr: +document.getElementById('pfe-pfr').value,
        threebet,
        fold_to_3bet: +document.getElementById('pfe-f3b').value,
        fold_to_4bet: num('pfe-f4b'),
        squeeze: +document.getElementById('pfe-sq').value,
        fourbet: prev.fourbet != null ? prev.fourbet : null,
        flatten: +document.getElementById('pfe-flat').value,
        raise_size: document.getElementById('pfe-size').value,
        cont_vs_raise: fvr != null ? cont(fvr) : null,
        cont_vs_raise_bands: (fvr != null && fvrb != null && thr != null && thr > 0)
          ? [[thr - 0.01, cont(fvr)], [999, cont(fvrb)]] : null,
        cont_squeeze: fsq != null ? Math.max(+document.getElementById('pfe-sq').value, Math.min(100, 100 - fsq)) : null,
        cont_vs_raise_limped: fvrl != null ? Math.max(0, Math.min(100, 100 - fvrl)) : null,
        ...firstIn,
      };
      // Display rounding must not rewrite measured percentages just because a
      // user previews or saves the model, or edits an unrelated field.
      const fields = {vpip:'pfe-vpip',pfr:'pfe-pfr',threebet:'pfe-3b',fold_to_3bet:'pfe-f3b',fold_to_4bet:'pfe-f4b',squeeze:'pfe-sq',
        flatten:'pfe-flat',raise_size:'pfe-size',cont_vs_raise:'pfe-fvr',cont_squeeze:'pfe-fsq',
        cont_vs_raise_limped:'pfe-fvrl',open_raise:'pfe-or',open_limp:'pfe-ol',iso_raise:'pfe-ir',limp_behind:'pfe-lb'};
      for (const [key,id] of Object.entries(fields)) {
        if (inputUnchanged(id) && Object.hasOwn(originalStats,key)) stats[key] = originalStats[key];
      }
      if (stats.fold_to_4bet == null) delete stats.fold_to_4bet;
      if (measuredBands) {
        stats.cont_vs_raise_bands = measuredBands.map(([bound,value],b) => [bound,
          Math.max(stats.threebet, inputUnchanged(`pfe-band-${b}`) ? value : 100-num(`pfe-band-${b}`))]);
      } else if (['pfe-fvr','pfe-fvrb','pfe-fvrthr'].every(inputUnchanged)) {
        stats.cont_vs_raise_bands = originalStats.cont_vs_raise_bands?.map(([bound,value]) => [bound,Math.max(stats.threebet,value)]) ?? null;
      }
      if (stats.cont_vs_raise != null) stats.cont_vs_raise = Math.max(stats.threebet,stats.cont_vs_raise);
      if (stats.cont_squeeze != null) stats.cont_squeeze = Math.max(stats.squeeze,stats.cont_squeeze);
      stats.dataset = document.getElementById('pfe-dataset')?.checked ? originalStats.dataset : null;
      return stats;
    };
    async function doGenerate(auto) {
      clearTimeout(genTimer);
      if (epoch !== editorEpoch || !validFold4()) return false;
      if (!S.model || lastIter < 1) {
        managerStatus.textContent = 'Build and solve a Preflop game first to generate this model’s positional ranges.';
        return false;
      }
      // Start from the seat's current stats so the measured overrides the
      // editor has no fields for (cont_vs_raise, cont_squeeze,
      // cont_vs_raise_bands, fourbet — the CoinPoker archetypes carry them)
      // survive a stat nudge instead of silently reverting to the VPIP blend.
      const stats = collectStats();
      // staleness guard: a slow generate must not overwrite a newer one for
      // THIS seat (or a seat that was reassigned while it was in flight).
      // Per-seat (like m.selSeq): seat B generating in its own editor must
      // NOT cancel seat A's in-flight generate — a global counter silently
      // dropped A's stat edit.
      const seq = (m.genSeq = (m.genSeq || 0) + 1);
      try {
        const adaptive = document.getElementById('pfe-adaptive').value;
        const out = await generatePlayer(i, stats, m.label, adaptive === '' ? null : Number(adaptive) / 100);
        if (epoch !== editorEpoch || seq !== m.genSeq || (!draft && S.model?.seats[i] !== m)) return false;
        Object.assign(m, { profile: out.profile, implied: out.implied, stats, painted: false, needsGeneration:false });
        if (!auto) editorMessage(`Ranges generated for ${S.positions[i]}.`);
        resetPaint(m);
        evidencePreviewKey = '';
        evidencePreview = null;
        ++evidencePreviewRequest;
        updateRangeNote();
        const impEl = document.getElementById('pfe-implied');
        if (editingModel() === m && impEl) {
          renderEditorImplied();
          document.getElementById('pfe-gen').classList.remove('attn');
          paintBucket();
        }
        renderModel();
        return true;
      } catch (e) {
        if (epoch !== editorEpoch || seq !== m.genSeq) return false;
        // auto-runs report quietly (e.g. "solve first" right after an apply)
        const impEl = document.getElementById('pfe-implied');
        if (impEl) impEl.textContent = e.message;
        managerStatus.textContent = e.message;
        return false;
      }
    }
    document.getElementById('pfe-gen').addEventListener('click', () => doGenerate(false));
    document.getElementById('pfe-preview-seat')?.addEventListener('change', e => {
      i = +e.target.value;
      contextualPreviewKey = '';
      resetContextualAmounts();
      S.painting = false;
      paintBucket();
      updateRangeNote();
      if (!m.painted) doGenerate(true);
      else managerStatus.textContent = 'Click Generate from stats to replace painted ranges for the selected position.';
    });
    document.getElementById('pfe-adaptive').addEventListener('change', () => {
      const v = document.getElementById('pfe-adaptive').value;
      const f = v === '' ? null : Number(v) / 100;
      if (f !== null && (!Number.isFinite(f) || f <= 0 || f > 1)) return editorMessage('Use 1 to 100, or blank for fixed responses');
      m.profile.response = { ...m.profile.response, adaptive_from: f };
      paintBucket();
      updateRangeNote();
      renderModel();
    });
    // one set of numbers for the whole table: copy this seat's stats +
    // postflop tendencies to every other seat and generate each seat's
    // (positional) profile from them
    document.getElementById('pfe-copyall').addEventListener('click', async () => {
      if (!validFold4()) return;
      if (lastIter < 1) return editorMessage('Build and solve a Preflop game first');
      if (!draft && !m.painted && changedFold4() && !await doGenerate(false)) return;
      const stats = collectStats();
      const pf = collectPf();
      const label = m.label;
      const adaptive = document.getElementById('pfe-adaptive').value;
      const btn = document.getElementById('pfe-copyall');
      btn.classList.add('busy');
      let n = 0;
      const failures = [];
      try {
        for (let j = 0; j < S.model.seats.length; j++) {
          if (!draft && j === i) continue;
          const mj = S.model.seats[j];
          try {
            const out = await generatePlayer(j, stats, label, adaptive === '' ? null : Number(adaptive) / 100);
            if (!S.model || S.model.seats[j] !== mj) continue;
            Object.assign(mj, {
              mode: 'ruled', profile: out.profile, implied: out.implied, label,
              stats: { ...stats }, postflop: JSON.parse(JSON.stringify(pf)),
              painted: false, selValue: `custom:${label}`,
            });
            resetPaint(mj);
            n++;
          } catch (e) { failures.push(`${S.positions[j]}: ${errText(e)}`); }
        }
        if (!m.painted) m.stats = stats;
        m.postflop = pf;
        renderModel();
        editorMessage([`"${label}" tendencies copied to ${n} seat${n === 1 ? '' : 's'}`, ...failures].join(' · '));
      } finally {
        btn.classList.remove('busy');
      }
    });
    // Stat edits regenerate automatically — EXCEPT when the profile has
    // hand-painted edits, which a rebuild would replace: then the button
    // lights up and the user chooses.
    let genTimer = null;
    editorCleanup = () => { clearTimeout(genTimer); S.painting = false; };
    const datasetToggle = document.getElementById('pfe-dataset');
    const datasetFields = () => {
      for (const id of ['pfe-or','pfe-ol','pfe-ir','pfe-lb']) document.getElementById(id).disabled = !!datasetToggle?.checked;
      const responses = st0.dataset?.rows?.some(r => r.responses?.raise != null);
      for (const id of ['pfe-3b','pfe-fvr','pfe-sq','pfe-fsq','pfe-f3b','pfe-fvrb','pfe-fvrthr',...(measuredBands || []).map((_,i)=>`pfe-band-${i}`)]) {
        document.getElementById(id).disabled = !!datasetToggle?.checked && !!responses;
      }
      syncDerived();
    };
    datasetFields();
    datasetToggle?.addEventListener('change', () => {
      datasetFields();
      document.getElementById('pfe-stats').dispatchEvent(new Event('change'));
    });
    document.getElementById('pfe-stats').addEventListener('change', () => {
      clearTimeout(genTimer);
      if (!validFold4()) return;
      if (m.painted) {
        document.getElementById('pfe-gen').classList.add('attn');
        document.getElementById('pfe-implied').textContent =
          'stats edited — GENERATE rebuilds the ranges (replaces your painted edits)';
        return;
      }
      genTimer = setTimeout(() => doGenerate(true), 400);
    });
    document.querySelectorAll('#pfe-buckets button').forEach(b =>
      b.addEventListener('click', () => {
        S.editBucket = +b.dataset.b;
        document.querySelectorAll('#pfe-buckets button').forEach(x =>
          x.classList.toggle('active', x === b));
        paintBucket();
        updateRangeNote();
      }));
    // the brush (S.brush) survives across editor sessions: the controls show
    // what a click paints. A name sets a pure brush; a number box mixes.
    document.querySelectorAll('#pfe-palette button').forEach(b => {
      b.addEventListener('click', () => {
        S.brush = pureBrush(b.dataset.a);
        brushBase = S.brush;
        renderBrush();
      });
    });
    for (const action of BRUSH_ACTIONS) {
      const box = document.getElementById(`pfe-mix-${action}`);
      // Every keystroke is applied to the brush as it was when the box was
      // entered, so a half-typed number never eats another action's share.
      box.addEventListener('focus', () => { brushBase = S.brush; box.select(); });
      box.addEventListener('input', () => {
        S.brush = setShare(brushBase || S.brush, action, box.value === '' ? 0 : box.value);
        renderBrush(box);
      });
      box.addEventListener('blur', () => { brushBase = null; renderBrush(); });
      box.addEventListener('keydown', e => { if (e.key === 'Enter') box.blur(); });
    }
    document.getElementById('pfe-paint-undo').addEventListener('click', () => {
      undoPaint(); paintBucket(); updateRangeNote();
    });
    document.getElementById('pfe-paint-clear').addEventListener('click', () => {
      clearPaint(); paintBucket(); updateRangeNote();
    });
    document.getElementById('pfe-chart-copy').addEventListener('click', e => {
      const chart = canCopyChart() ? copyChart(bucketPol()) : null;
      if (!chart) return;
      chartClip = { chart, from: paintSituation(), who: editingModel()?.label || '' };
      // say so on the button for a moment, then show paste beside it
      e.currentTarget.textContent = 'copied';
      setTimeout(() => { const b = document.getElementById('pfe-chart-copy'); if (b) b.textContent = 'copy'; }, 1200);
      renderPaintState();
    });
    document.getElementById('pfe-chart-paste').addEventListener('click', pasteCopiedChart);
    document.getElementById('pfe-save').addEventListener('click', async () => {
      const name = document.getElementById('pfe-name').value.trim();
      if (!name) return editorMessage('Give the model a name before saving');
      if (!validFold4()) return;
      if (m.painted && !m.needsGeneration && changedFold4()) {
        return editorMessage('Choose GENERATE FROM STATS to apply the new fold to 4-bet before saving. This replaces painted hands.');
      }
      const button = document.getElementById('pfe-save');
      button.disabled = true;
      try {
        clearTimeout(genTimer);
        if ((m.needsGeneration || !m.painted) && !await doGenerate(false)) return;
        if (epoch !== editorEpoch) return;
        m.profile.name = name;
        m.label = name;
        m.profile.postflop = m.postflop || collectPf();
        // the numbers the ranges came from travel with the file, so the
        // editor shows them again on reload (the engine ignores the key)
        m.profile.stats = collectStats();
        m.stats = { ...m.profile.stats };
        await api.pfProfileSave(name, m.profile);
        SAVED_PROFILES = await api.pfProfiles();
        if (deletedModels.has(`saved:${name}`)) updateDeletedModels([`saved:${name}`], false);
        editorMessage(`Model "${name}" saved`);
        renderModel();
      } catch (e) { managerStatus.textContent = e.message; }
      finally { button.disabled = false; }
    });
    buildPaintGrid();
    updateRangeNote();
    renderEditorImplied();
    paintBucket();
    renderEditorStudyHint();
    els.editor.tabIndex = -1;
    els.editor.scrollTop = 0;
    els.editor.focus();
    if (m.needsGeneration) doGenerate(true);
  }

  let paintCells = [];
  // One undo step per stroke: the first hand of a click or drag saves the
  // range as it was, the hands the drag passes over afterwards do not.
  let strokeStart = false;
  // The brush as it was when a number box was entered (see the box wiring).
  let brushBase = null;
  function buildPaintGrid() {
    const g = document.getElementById('pfl-paint');
    g.innerHTML = '';
    paintCells = [];
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const cell = document.createElement('div');
        cell.className = 'cell';
        cell.innerHTML = `<div class="bars"></div><div class="fill"></div><div class="tag">${esc(cellInfo(i, j).label)}</div><div class="sub"></div>`;
        const idx = classAt(i, j);
        cell.dataset.idx = String(idx);
        // roving tabindex: the grid is one tab stop, arrows move inside it
        cell.tabIndex = paintCells.length ? -1 : 0;
        cell.setAttribute('role', 'button');
        cell.addEventListener('mousedown', e => {
          if (e.button !== 0) return; // the right button copies a hand's mix
          e.preventDefault();
          // done typing in a number box (preventDefault keeps the focus there)
          if (document.activeElement?.closest?.('#pfe-palette')) document.activeElement.blur();
          S.painting = true;
          strokeStart = true;
          paintClass(idx);
        });
        cell.addEventListener('mouseenter', () => { if (S.painting) paintClass(idx); });
        cell.addEventListener('contextmenu', e => { e.preventDefault(); pickUpHand(idx); });
        g.appendChild(cell);
        paintCells.push(cell);
      }
    }
    g.addEventListener('keydown', e => {
      const cell = e.target.closest('.cell');
      if (!cell || !g.contains(cell)) return;
      const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -13, ArrowDown: 13 }[e.key];
      if (step) {
        e.preventDefault();
        const next = paintCells[paintCells.indexOf(cell) + step];
        if (!next) return;
        cell.tabIndex = -1;
        next.tabIndex = 0;
        next.focus();
      } else if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        strokeStart = true;
        paintClass(+cell.dataset.idx);
      } else if (pressed(e) === 'C') {
        pickUpHand(+cell.dataset.idx);
      } else if (e.key === '+' || e.key === '=' || e.key === '-' || e.key === '_') {
        e.preventDefault();
        strokeStart = true;
        nudgeClass(+cell.dataset.idx, e.key === '-' || e.key === '_' ? -1 : 1);
      }
    });
    // The mouse wheel over a hand shifts it one step. A wheel notch is one
    // step (its size in pixels changes with the zoom, so anything of 30 or
    // more counts as one, at most one every 60 ms); the small movements of a
    // trackpad add up to one. A turn that was scrolling the page a moment
    // ago goes on scrolling.
    let wheelCell = -1, wheelAt = 0, wheelSum = 0, wheelStepAt = 0;
    g.addEventListener('wheel', e => {
      const cell = e.target instanceof Element ? e.target.closest('.cell') : null;
      if (!cell || !g.contains(cell) || e.ctrlKey || !e.deltaY) return;
      if (!canPaint() || !bucketPol()) return;
      const t = performance.now();
      if (t - lastScrollWheel < 400) { lastScrollWheel = t; return; }
      e.preventDefault();
      const idx = +cell.dataset.idx;
      // one undo step for a run of turns on the same hand
      if (idx !== wheelCell || t - wheelAt > 700) { wheelSum = 0; strokeStart = true; }
      wheelCell = idx; wheelAt = t;
      const delta = e.deltaMode === 0 ? e.deltaY : e.deltaY * 100;
      let steps = 0;
      if (Math.abs(delta) >= 30) {
        wheelSum = 0;
        if (t - wheelStepAt >= 60) steps = Math.sign(delta);
      } else {
        if (Math.sign(delta) !== Math.sign(wheelSum)) wheelSum = 0;
        wheelSum += delta;
        if (Math.abs(wheelSum) >= 100) { steps = Math.sign(wheelSum); wheelSum = 0; }
      }
      if (steps) wheelStepAt = t;
      if (steps) nudgeClass(idx, -steps); // wheel up = more
    }, { passive: false });
  }
  // The window-level mouseup lives at module scope (one handler, not one per
  // editor open).
  onPaintRelease = () => { S.painting = false; };

  function bucketPol(forPainting = false) {
    const m = editingModel();
    if (!m || !m.profile) return null;
    if (S.editBucket === 4 && editorContextualVersion()) {
      // A contextual grid is an inspection of one state, never a replacement
      // for the model or a hand-paintable global re-raise policy.
      if (!contextualPreview || contextualPreview.error) return null;
      if (contextualPreview.policy) return contextualPreview.policy;
    }
    if (S.editBucket === 4 && editorVs4bet()) return m.profile.response.vs_4bet;
    if (S.editBucket === 4 && editorColdReraise()) return m.profile.response.cold_reraise;
    const contexts = m.profile.response?.limp_contexts;
    if (S.editBucket === 1 && contexts?.length) {
      const context = contexts[S.editLimpContext || 0] || contexts[0];
      if (forPainting && !(S.editLimpContext || 0)) m.profile.buckets[1] = context.policy;
      return context.policy;
    }
    let pol = m.profile.buckets[S.editBucket];
    if (!pol && forPainting) {
      // take over a solver-played bucket: start from all-fold
      pol = {
        call: new Array(169).fill(0),
        raise: new Array(169).fill(0),
        jam: new Array(169).fill(0),
        raise_size: (m.stats && m.stats.raise_size) || 'min',
      };
      m.profile.buckets[S.editBucket] = pol;
    }
    return pol;
  }

  function editorWinsUnopened() {
    const seat = S.editSeat ?? Number(document.getElementById('pfe-preview-seat')?.value || 0);
    return seat === unraisedWinner(editorContextualConfig(), S.positions);
  }

  function editorColdReraise() {
    return S.editReraiseContext === 'cold' && !!editingModel()?.profile?.response?.cold_reraise;
  }

  function editorVs4bet() {
    if (!editingModel()?.profile?.response?.vs_4bet) return false;
    if (!editorContextualVersion()) return S.editReraiseContext === 'vs_4bet';
    // Outside the predictor's support the saved response applies.
    return !contextualPreview?.policy && S.editReraiseContext === 'raised'
      && document.getElementById('pfe-context-depth')?.value === '3';
  }

  function editorContextualVersion() {
    return editingModel()?.profile?.response?.contextual_reraise || null;
  }

  function editorContextualConfig() {
    // Preview the built game, even if the scenario form has unbuilt edits.
    if (S.builtCfg) return JSON.parse(S.builtCfg);
    try { return config(); } catch {
      // a size that cannot be read: SOLVE says so, the editor opens all the same
      const positions = seatsFor(+els.players.value);
      return { positions, stack: +els.stack.value || 100, posts: positions.map(p => ({ SB: .5, BB: 1 })[p] || 0) };
    }
  }

  function resetContextualAmounts() {
    const cfg = editorContextualConfig();
    const seat = S.editSeat ?? Number(document.getElementById('pfe-preview-seat')?.value || 0);
    const depth = Number(document.getElementById('pfe-context-depth')?.value || 2);
    const post = cfg.posts[seat] || 0;
    const available = cfg.stack - post;
    const open = Math.min(2.5, Math.max(2, cfg.stack * .08));
    const previous = depth === 2 ? open : open * 3;
    const invested = S.editReraiseContext === 'cold' ? post
      : Math.min(Math.max(previous, post + Math.min(.25, available / 4)), post + available * .6);
    // Short stacks may necessarily cross the adaptive threshold. Keep a valid
    // paid entry/call; the explanatory note makes that override visible.
    const faced = Math.max(Math.min(depth === 2 ? open * 3.6 : open * 9.6, cfg.stack * .24),
      invested + Math.min(1, (cfg.stack - invested) / 2));
    document.getElementById('pfe-context-invested').value = Number(invested.toFixed(3));
    document.getElementById('pfe-context-to').value = Number(faced.toFixed(3));
    document.getElementById('pfe-context-pot').value = Number((faced + previous + invested + 1.5).toFixed(3));
  }

  async function refreshContextualPreview() {
    const version = editorContextualVersion();
    if (S.editBucket !== 4 || !version) return;
    const epoch = editorEpoch;
    const cfg = editorContextualConfig();
    const seat = S.editSeat ?? Number(document.getElementById('pfe-preview-seat')?.value || 0);
    const context = {
      entry: S.editReraiseContext,
      raises: Number(document.getElementById('pfe-context-depth').value),
      invested: Number(document.getElementById('pfe-context-invested').value),
      to_call: Number(document.getElementById('pfe-context-to').value),
      pot: Number(document.getElementById('pfe-context-pot').value),
    };
    const key = JSON.stringify({version,cfg,seat,context});
    if (key === contextualPreviewKey) return;
    contextualPreviewKey = key;
    contextualPreview = null;
    const request = ++contextualPreviewRequest;
    // Invalidate evidence immediately, before the frequency request finishes.
    // It has its own key and stale-response guard for these same inputs.
    updateRangeNote();
    const status = document.getElementById('pfe-contextual-status');
    status.textContent = 'Calculating contextual frequencies…';
    document.getElementById('pfl-paint').classList.add('hidden');
    try {
      const out = await api.pfContextualPreview(version, cfg, seat, context);
      if (epoch !== editorEpoch || request !== contextualPreviewRequest) return;
      contextualPreview = out;
    } catch (e) {
      if (epoch !== editorEpoch || request !== contextualPreviewRequest) return;
      contextualPreview = {error: e.message};
    }
    paintBucket();
    updateRangeNote();
  }

  function renderReraiseContext() {
    const row = document.getElementById('pfe-reraise-context-row');
    row?.classList.toggle('hidden', S.editBucket !== 4);
    if (S.editBucket !== 4) return;
    const contextual = !!editorContextualVersion();
    const hasCold = !!editingModel()?.profile?.response?.cold_reraise;
    const separate = !!editingModel()?.profile?.response?.vs_4bet;
    const select = document.getElementById('pfe-reraise-context');
    const layout = contextual ? 'contextual' : separate ? 'separate' : 'shared';
    if (select.dataset.layout !== layout) {
      select.dataset.layout = layout;
      select.innerHTML = contextual
        ? '<option value="cold">No voluntary entry yet</option><option value="called">Previously limped / called</option><option value="raised">Previously raised</option>'
        : '<option value="cold">Facing a re-raise cold</option>' + (separate
          ? '<option value="entered">Vs 3-bet after entering</option><option value="vs_4bet">Vs 4-bet+ after raising</option>'
          : '<option value="entered">After already entering</option>');
      S.editReraiseContext = hasCold || contextual ? 'cold' : 'entered';
      contextualPreviewKey = '';
      resetContextualAmounts();
    }
    select.querySelector('[value="cold"]').disabled = !hasCold;
    if (!contextual && !hasCold && S.editReraiseContext === 'cold') S.editReraiseContext = 'entered';
    select.value = S.editReraiseContext;
    select.onchange = () => {
      S.painting = false;
      S.editReraiseContext = select.value;
      if (contextual) resetContextualAmounts();
      paintBucket(); updateRangeNote();
    };
    document.getElementById('pfe-contextual-fields').classList.toggle('hidden', !contextual);
    document.getElementById('pfe-reraise-explanation').textContent = contextual
      ? `${editorContextualConfig().stack}bb starting stack. Each number is how often they do it once they get here, not a share of all hands dealt. This view cannot be edited.`
      : editorColdReraise()
      ? 'No money in yet: for example, an open and a 3-bet before the big blind acts.'
      : editorVs4bet()
      ? 'After raising, facing a 4-bet or later raise. The fold target is a share of the hands this player 3-bets, including squeezes.'
      : separate
      ? 'Facing a 3-bet after entering. Players who have only limped or called also use this range against later raises.'
      : 'After already limping, calling or raising. Each number is how often they do it once they get here, not a share of all hands dealt.';
    if (contextual) {
      refreshContextualPreview();
      if (contextualPreview) {
        const out = contextualPreview;
        const adaptive = editingModel()?.profile?.response?.adaptive_from;
        const faced = Number(document.getElementById('pfe-context-to').value);
        const learns = adaptive != null && faced >= editorContextualConfig().stack * adaptive;
        document.getElementById('pfe-contextual-status').textContent = out.error ||
          `${!out.policy && out.nominal_price != null ? `Call price ${(out.nominal_price * 100).toFixed(1)}% · ` : ''}${out.note}${learns ? ' In the game, this amount reaches the adaptive threshold: the solver learns the response instead of fixing these frequencies.' : ''}`;
      }
    }
  }

  function editorUnopenedNotApplicable() {
    return S.editBucket === 0 && editorWinsUnopened();
  }

  function renderEditorImplied() {
    const el = document.getElementById('pfe-implied');
    if (!el) return;
    el.classList.toggle('hidden', editorUnopenedNotApplicable());
    const m = editingModel(), imp = m?.implied;
    if (!imp) { el.textContent = ''; return; }
    const prefix = editorWinsUnopened() ? '' : `first-in ${imp.vpip.toFixed(1)}% (raises ${imp.pfr.toFixed(1)}%) · `;
    el.textContent = prefix + `3-bets ${imp.threebet.toFixed(1)}% · folds to a raise ${(100 - imp.cont_vs_raise).toFixed(0)}% cold` +
      (m.stats?.cont_vs_raise_limped != null ? ` / ${(100 - m.stats.cont_vs_raise_limped).toFixed(0)}% after limping` : '') +
      (editorContextualVersion() ? ' · re-raise responses vary with the situation' : editorWinsUnopened() ? '' : ` · folds to a 3-bet ${(100 - imp.cont_vs_3bet).toFixed(0)}% of its opens`) +
      (!editorContextualVersion() && !m.painted && Number.isFinite(imp.cont_vs_4bet)
        ? ` · folds to a 4-bet ${(100 - imp.cont_vs_4bet).toFixed(1)}% of its 3-bets` : '');
  }

  /** Read-only provenance for this exact grid, with stale responses discarded. */
  async function updateRangeNote() {
    const el = document.getElementById('pfe-rangenote');
    const pm = editingModel();
    if (!el || !pm) return;
    if (editorUnopenedNotApplicable()) {
      ++evidencePreviewRequest;
      evidencePreviewKey = '';
      evidencePreview = null;
      renderModelEvidence(el, null);
      return;
    }
    if (pm.needsGeneration) {
      ++evidencePreviewRequest;
      evidencePreviewKey = '';
      evidencePreview = null;
      renderModelEvidence(el, {kind:'pending',label:'Ranges not generated',summary:'Generate from stats to create this model.',details:[]});
      return;
    }
    const contextual = S.editBucket === 4 && !!editorContextualVersion();
    const body = {
      cfg: editorContextualConfig(),
      seat: S.editSeat ?? Number(document.getElementById('pfe-preview-seat')?.value || 0),
      profile: pm.profile,
      bucket: S.editBucket,
      cold: S.editBucket === 4 && editorColdReraise(),
    };
    const limp = pm.profile.response?.limp_contexts?.[S.editLimpContext || 0];
    if (S.editBucket === 1 && limp) body.limp_context = {limpers:limp.limpers,free_check:limp.free_check};
    if (S.editBucket === 4 && !contextual && editorVs4bet()) body.vs_4bet = true;
    if (contextual) body.context = {
      entry: S.editReraiseContext,
      raises: Number(document.getElementById('pfe-context-depth').value),
      invested: Number(document.getElementById('pfe-context-invested').value),
      to_call: Number(document.getElementById('pfe-context-to').value),
      pot: Number(document.getElementById('pfe-context-pot').value),
    };
    const key = JSON.stringify(body);
    if (key === evidencePreviewKey && evidencePreview) {
      renderModelEvidence(el, evidencePreview);
      return;
    }
    if (key === evidencePreviewKey) return;
    evidencePreviewKey = key;
    evidencePreview = null;
    const request = ++evidencePreviewRequest;
    const epoch = editorEpoch;
    renderModelEvidence(el, {kind:'pending',label:'Checking source',summary:'Reading evidence for this situation…',details:[]});
    // Drag-painting and rapid context changes need only the final source query.
    await new Promise(resolve => setTimeout(resolve, 80));
    if (epoch !== editorEpoch || request !== evidencePreviewRequest) return;
    try {
      const out = await api.pfModelEvidence(body);
      if (epoch !== editorEpoch || request !== evidencePreviewRequest) return;
      const generatedKey = body.vs_4bet ? 'vs_4bet' : body.cold ? 'cold_reraise' : ['unopened','limps','raise','squeeze','reraise'][body.bucket];
      const generated = !pm.painted && pm.implied?.model_evidence?.[generatedKey];
      evidencePreview = !contextual && out.kind === 'saved_policy' && generated?.kind === 'stat_derived' ? {...generated, sizing: out.sizing} : out;
    } catch (e) {
      if (epoch !== editorEpoch || request !== evidencePreviewRequest) return;
      evidencePreview = {kind:'unavailable',label:'Evidence unavailable',summary:'The source could not be checked.',details:[e.message]};
    }
    renderModelEvidence(el, evidencePreview);
  }

  // ----- paint state: the bucket badge, its caption, undo/clear -----
  // A bucket key names the exact policy being painted (limp contexts and the
  // re-raise situations are separate policies).
  const bucketKey = () => S.editBucket === 1 ? `limps:${S.editLimpContext || 0}`
    : S.editBucket === 4 ? (editorVs4bet() ? 'vs_4bet' : editorColdReraise() ? 'reraise:cold' : 'reraise:entered')
    : ['unopened', 'limps', 'raise', 'squeeze', 'reraise'][S.editBucket];
  /** The answer to a raise the chart on show is, as the engine names it. */
  const raiseAnswer = () => S.editBucket === 4 ? (editorVs4bet() ? 'vs_4bet' : editorColdReraise() ? null : 'reraise')
    : { 2: 'raise', 3: 'squeeze' }[S.editBucket] || null;
  function paintSituation() {
    const m = editingModel();
    if (S.editBucket === 0) return editorWinsUnopened() ? 'UNOPENED · last blind' : 'UNOPENED · first in';
    if (S.editBucket === 1) {
      const c = m?.profile?.response?.limp_contexts?.[S.editLimpContext || 0];
      return c ? `VS LIMPS · ${c.limpers === 3 ? '3+' : c.limpers} limper${c.limpers === 1 ? '' : 's'} · ${c.free_check ? 'check free' : 'call / complete'}` : 'VS LIMPS';
    }
    if (S.editBucket === 2) return 'VS RAISE · one raise';
    if (S.editBucket === 3) return 'SQUEEZE · raise + callers';
    if (editorContextualVersion()) {
      const depth = document.getElementById('pfe-context-depth')?.value;
      const entry = { cold: 'no voluntary entry', called: 'after limp / call', raised: 'after raising' }[S.editReraiseContext] || S.editReraiseContext;
      return `VS 3-BET+ · ${entry} · ${depth === '3' ? '4-bet+' : '3-bet'}`;
    }
    if (editorVs4bet()) return 'VS 4-BET+ · after raising';
    if (editorColdReraise()) return 'VS 3-BET+ · no voluntary entry';
    return m?.profile?.response?.vs_4bet ? 'VS 3-BET · after entering' : 'VS 3-BET+ · after entering';
  }
  function bucketPolExists() {
    const m = editingModel();
    if (!m?.profile) return false;
    if (S.editBucket === 4 && (editorColdReraise() || editorVs4bet())) return true;
    if (S.editBucket === 1 && m.profile.response?.limp_contexts?.length) {
      return !!(S.editLimpContext || 0) || !!m.profile.buckets[1];
    }
    return !!m.profile.buckets[S.editBucket];
  }
  function paintSnapshot() {
    const m = editingModel();
    const pol = bucketPol();
    const bands = S.editBucket === 2 && m?.profile?.vs_raise_bands
      ? m.profile.vs_raise_bands.map(([, b]) => [[...b.call], [...b.raise], [...b.jam]]) : null;
    // A solver-managed bucket has no policy yet: the snapshot only records
    // that undoing the first stroke must give it back to the solver.
    const held = m?.profile?.response?.painted_hands?.[raiseAnswer()];
    if (!pol && !bands) return { bucket: S.editBucket, existed: bucketPolExists(), pol: null, bands: null, held };
    return {
      bucket: S.editBucket,
      existed: bucketPolExists(),
      held,
      pol,
      call: pol ? [...pol.call] : null,
      raise: pol ? [...pol.raise] : null,
      jam: pol ? [...pol.jam] : null,
      bands,
    };
  }
  function restorePaint(snap) {
    if (!snap) return;
    const m = editingModel();
    setHeldHands(m?.profile?.response, raiseAnswer(), snap.held);
    if (snap.pol && snap.call) {
      snap.pol.call = [...snap.call];
      snap.pol.raise = [...snap.raise];
      snap.pol.jam = [...snap.jam];
    }
    if (!snap.existed && m?.profile?.buckets) {
      delete m.profile.buckets[snap.bucket]; // back to solver-managed
    }
    if (snap.bands && m?.profile?.vs_raise_bands) {
      m.profile.vs_raise_bands.forEach(([, b], k) => {
        const s = snap.bands[k];
        if (!s) return;
        b.call = [...s[0]]; b.raise = [...s[1]]; b.jam = [...s[2]];
      });
    }
  }
  function undoPaint() {
    const m = editingModel();
    const key = bucketKey();
    const history = m?.paintHistory?.[key];
    if (!history?.length) return;
    restorePaint(history.pop());
    if (!history.length) {
      delete m.paintHistory[key];
      delete m.paintBase[key];
      m.paintedBuckets?.delete(key);
    }
  }
  function clearPaint() {
    const m = editingModel();
    const key = bucketKey();
    const base = m?.paintBase?.[key];
    if (!base) return;
    restorePaint(base);
    delete m.paintHistory[key];
    delete m.paintBase[key];
    m.paintedBuckets?.delete(key);
  }
  function renderPaintState() {
    const caption = document.getElementById('pfe-paint-caption');
    const badge = document.getElementById('pfe-paint-badge');
    const undo = document.getElementById('pfe-paint-undo');
    const clear = document.getElementById('pfe-paint-clear');
    const m = editingModel();
    if (!caption || !badge || !m) return;
    const moves = !!m.profile?.response?.usual_prices?.[raiseAnswer()];
    caption.textContent = `Painting ${paintSituation()}${moves ? ' · for a usual size' : ''}`;
    if (moves) caption.dataset.tip = 'They fold more to a bigger raise than this chart says, and less to a smaller one. Hands you paint do the same against every size.';
    else delete caption.dataset.tip;
    renderPaintTotals();
    const key = bucketKey();
    const painted = !!m.paintedBuckets?.has(key);
    badge.classList.toggle('hidden', !painted);
    undo.classList.toggle('hidden', !painted);
    clear.classList.toggle('hidden', !painted);
    const canClear = !!m.paintBase?.[key];
    clear.disabled = !canClear;
    clear.dataset.tip = canClear ? 'Discard every stroke in this bucket from this session.' : 'No pre-paint copy in this session.';
    const copy = document.getElementById('pfe-chart-copy');
    const paste = document.getElementById('pfe-chart-paste');
    if (!copy || !paste) return;
    copy.classList.toggle('hidden', !canCopyChart());
    paste.classList.toggle('hidden', !chartClip || !canPaint());
    if (chartClip) {
      paste.dataset.tip = `Replaces this chart with the one you copied: ${chartClip.from}${chartClip.who ? ` of ${chartClip.who}` : ''}. `
        + 'Each hand keeps how often it raises, goes all-in and calls (a call is a limp in UNOPENED and VS LIMPS). '
        + (editorFreeCheck() ? 'Checking is free here, so the folding share checks. ' : '')
        + 'Undo takes it back.';
    }
  }

  /** Hands can be changed in the grid on show (it is not a read-only view). */
  function canPaint() {
    return !editorUnopenedNotApplicable() && !editingModel()?.needsGeneration
      && !(S.editBucket === 4 && editorContextualVersion());
  }
  /** There is a chart on show to copy. */
  function canCopyChart() {
    return !editorUnopenedNotApplicable() && !editingModel()?.needsGeneration && !!bucketPol();
  }
  /** One undo step for a change to the chart on show: `before` is paintSnapshot()
   *  taken before bucketPol(true) could create the policy. */
  function rememberPaint(pm, key, before) {
    const history = (pm.paintHistory ??= {})[key] ??= [];
    history.push(before);
    if (history.length > 40) history.shift();
    (pm.paintBase ??= {})[key] ??= before;
    (pm.paintedBuckets ??= new Set()).add(key);
  }
  /** "paste": the chart on show becomes the copied one, as one undo step. */
  function pasteCopiedChart() {
    if (!chartClip || !canPaint()) return;
    const pm = editingModel();
    const key = bucketKey();
    const before = paintSnapshot();
    const pol = bucketPol(true);
    if (!pm || !pol) return;
    pm.painted = true; // stat edits now need explicit GENERATE
    if (before) rememberPaint(pm, key, before);
    const chart = pasteChart(chartClip.chart, editorFreeCheck());
    for (const action of BRUSH_ACTIONS) pol[action] = [...chart[action]];
    holdHands(pm.profile.response, raiseAnswer(), pol.call.keys());
    // A pasted cold response must reach the live size-band policies too.
    if (S.editBucket === 2 && pm.profile.vs_raise_bands) {
      for (const [, band] of pm.profile.vs_raise_bands) {
        for (const action of BRUSH_ACTIONS) band[action] = [...chart[action]];
      }
    }
    paintBucket();
    updateRangeNote();
  }

  /** Under the grid: the colour key, with what the grid adds up to. */
  function renderPaintTotals() {
    const el = document.getElementById('pfe-paint-totals');
    if (!el) return;
    const pol = editorUnopenedNotApplicable() ? null : bucketPol();
    el.classList.toggle('hidden', !pol);
    if (!pol) return;
    const free = editorFreeCheck();
    // "After entering" holds each hand's play once it gets there, and not
    // every hand does, so a share of all hands would mislead on that grid.
    const whole = !(S.editBucket === 4 && (editorContextualVersion() || !editorColdReraise()));
    const totals = rangeTotals(pol, free);
    el.replaceChildren(...DRAW_ORDER.filter(a => !(free && a === 'fold')).map(a => {
      const key = document.createElement('span');
      key.className = 'key';
      const dot = document.createElement('i');
      dot.style.background = a === 'fold' ? '#20242a' : PCOLORS[a];
      const name = { raise: 'Raise', jam: 'Jam', call: free ? 'Check' : 'Call', fold: 'Fold' }[a];
      key.append(dot, whole ? `${name} ${totals[a].toFixed(1)}%` : name);
      return key;
    }));
    el.dataset.tip = whole ? 'What this grid adds up to, as a share of all hands dealt.' : 'The colours of the grid.';
  }

  /** Checking is free in this grid (a blind facing limps): no hand folds. */
  function editorFreeCheck() {
    return S.editBucket === 1 && !!editingModel()?.profile?.response?.limp_contexts?.[S.editLimpContext || 0]?.free_check;
  }

  const BRUSH_TIPS = {
    fold: 'Folds whatever the other actions leave. Click FOLD for a brush that only folds.',
    call: 'How often a painted hand calls (limps, in unopened spots). Click CALL for a brush that only calls.',
    raise: 'How often a painted hand raises, at this player\u2019s raise size. Click RAISE for a brush that only raises.',
    jam: 'How often a painted hand goes all-in. Click JAM for a brush that only goes all-in.',
    foldFree: 'Checking is free here, so no hand folds.',
    callFree: 'Checks whatever the raises leave. Click CHECK for a brush that only checks.',
  };
  /** Show the brush: each action's share, and a swatch of what a click paints.
   *  `typing` is the number box being typed in; its text is left alone. */
  function renderBrush(typing = null) {
    const palette = document.getElementById('pfe-palette');
    if (!palette) return;
    const free = editorFreeCheck();
    const parts = brushParts(S.brush, free);
    for (const action of ['fold', ...BRUSH_ACTIONS]) {
      const part = palette.querySelector(`[data-part="${action}"]`);
      const share = Math.round(parts[action] * 100);
      part.classList.toggle('on', share > 0);
      part.style.setProperty('--share', `${share}%`);
      part.style.setProperty('--tone', PCOLORS[action]);
      part.dataset.tip = BRUSH_TIPS[free && (action === 'fold' || action === 'call') ? `${action}Free` : action];
      const button = part.querySelector('button');
      if (action === 'fold') {
        button.disabled = free;
        part.querySelector('output').textContent = free ? '\u2013' : `${share}%`;
        continue;
      }
      if (action === 'call') button.textContent = free ? 'CHECK' : 'CALL';
      const box = part.querySelector('input');
      // where checking is free the check share is what the raises leave
      box.readOnly = free && action === 'call';
      if (box !== typing) box.value = share;
    }
    const swatch = document.getElementById('pfe-brush-swatch');
    const text = brushText(S.brush, free);
    swatch.replaceChildren(...DRAW_ORDER.filter(a => parts[a] > 0.0005).map(a => {
      const bar = document.createElement('div');
      bar.style.width = `${parts[a] * 100}%`;
      bar.style.background = a === 'fold' ? '#20242a' : PCOLORS[a];
      return bar;
    }));
    swatch.setAttribute('aria-label', `Brush: ${text}`);
    swatch.dataset.tip = `A click or drag paints: ${text}. Right-click a hand to copy its mix into the brush. ${wheelTip(free)}`;
    renderRecentMixes(free);
  }

  /** What the mouse wheel does with the brush as it is, in words. */
  function wheelTip(free) {
    const name = a => ({ raise: 'raise', jam: 'all-in', call: free ? 'check' : 'call', fold: 'fold' }[a]);
    const parts = brushParts(S.brush, free);
    const mixed = DRAW_ORDER.filter(a => parts[a] > 0.0005).length > 1;
    const { main, other } = wheelActions(S.brush, free);
    return `The mouse wheel over a hand shifts it 10% at a time: up for more ${name(main)}, down for less, `
      + (mixed ? `traded with ${name(other)}.` : 'traded with whatever else that hand does most.');
  }

  /** Under the brush: the mixes painted lately. A click gives that brush again. */
  function renderRecentMixes(free) {
    const row = document.getElementById('pfe-recent');
    if (!row) return;
    row.classList.toggle('hidden', !recentMixes.length);
    const label = document.createElement('span');
    label.textContent = 'recent';
    row.replaceChildren(label, ...recentMixes.map(mix => {
      const brush = mixBrush(mix);
      const parts = brushParts(brush, free);
      const button = document.createElement('button');
      button.type = 'button';
      button.classList.toggle('on', sameMix(mix, S.brush));
      const text = brushText(brush, free);
      button.setAttribute('aria-label', `Paint with ${text}`);
      button.dataset.tip = `${text}. Click to paint with this mix again.`;
      button.replaceChildren(...DRAW_ORDER.filter(a => parts[a] > 0.0005).map(a => {
        const bar = document.createElement('div');
        bar.style.width = `${parts[a] * 100}%`;
        bar.style.background = a === 'fold' ? '#20242a' : PCOLORS[a];
        return bar;
      }));
      button.addEventListener('click', () => { S.brush = brush; brushBase = null; renderBrush(); });
      return button;
    }));
  }

  /** Right-click (or C on a focused hand): the brush takes that hand's mix. */
  function pickUpHand(idx) {
    if (editorUnopenedNotApplicable() || (S.editBucket === 4 && editorContextualVersion())) return;
    const pol = bucketPol();
    if (!pol) return;
    S.brush = handBrush(pol.call[idx], pol.raise[idx], pol.jam[idx]);
    brushBase = document.activeElement?.closest?.('#pfe-palette') ? S.brush : null;
    renderBrush();
  }

  /** Gives one hand a new mix, with the undo bookkeeping of a stroke.
   *  `mixOf(pol)` returns the hand's call, raise and all-in shares. */
  function changeHand(idx, mixOf) {
    if (!canPaint()) return;
    const pm = editingModel();
    const key = bucketKey();
    const before = paintSnapshot();
    const pol = bucketPol(true);
    if (!pol) return;
    if (pm) {
      pm.painted = true; // stat edits now need explicit GENERATE
      if (before && strokeStart) rememberPaint(pm, key, before);
    }
    strokeStart = false;
    const mix = mixOf(pol);
    for (const action of BRUSH_ACTIONS) pol[action][idx] = mix[action];
    holdHands(pm?.profile.response, raiseAnswer(), [idx]);
    // A hand-painted cold response must reach the live size-band policies too.
    if (S.editBucket === 2 && pm?.profile.vs_raise_bands) {
      for (const [, band] of pm.profile.vs_raise_bands) {
        for (const action of ['call','raise','jam']) band[action][idx] = pol[action][idx];
      }
    }
    paintBucket();
    updateRangeNote();
  }

  function paintClass(idx) {
    if (!canPaint()) return;
    if (strokeStart) {
      // a mix that gets painted joins the row of recent mixes
      const next = rememberMix(recentMixes, S.brush);
      if (next.length !== recentMixes.length || next.some((m, k) => !sameMix(m, recentMixes[k]))) {
        recentMixes = next;
        try { localStorage.setItem(RECENT_MIXES_KEY, JSON.stringify(recentMixes)); } catch { /* private mode */ }
      }
    }
    // Where checking is free there is no fold: the brush's remainder checks.
    changeHand(idx, () => brushParts(S.brush, editorFreeCheck()));
  }

  /** The mouse wheel (or + and -) on a hand: one step more or less of the
   *  brush's main action. A chart the solver still plays is left alone. */
  function nudgeClass(idx, direction) {
    if (!canPaint()) return false;
    const pol = bucketPol();
    if (!pol) return false;
    const now = { call: pol.call[idx] || 0, raise: pol.raise[idx] || 0, jam: pol.jam[idx] || 0 };
    const next = nudgeHand(now, S.brush, direction, editorFreeCheck());
    if (BRUSH_ACTIONS.every(a => Math.abs(next[a] - now[a]) < 1e-6)) return true; // already at the end
    changeHand(idx, () => next);
    return true;
  }

  function paintBucket() {
    renderReraiseContext();
    const unavailable = editorUnopenedNotApplicable();
    const contextual = S.editBucket === 4 && !!editorContextualVersion();
    document.getElementById('pfe-not-applicable')?.classList.toggle('hidden', !unavailable);
    document.getElementById('pfe-paint-controls')?.classList.toggle('hidden', unavailable || contextual);
    document.getElementById('pfl-paint')?.classList.toggle('hidden', unavailable || (contextual && (!contextualPreview || !!contextualPreview.error)));
    renderEditorImplied();
    renderPaintState();
    if (unavailable) {
      S.painting = false;
      document.getElementById('pfe-limp-context-row')?.classList.add('hidden');
      return;
    }
    const contexts = editingModel()?.profile?.response?.limp_contexts || [];
    const select = document.getElementById('pfe-limp-context');
    const row = document.getElementById('pfe-limp-context-row');
    if (row) row.classList.toggle('hidden', S.editBucket !== 1 || !contexts.length);
    if (select && contexts.length) {
      select.innerHTML = contexts.map((c, i) => c.free_check === contexts[0].free_check
        ? `<option value="${i}">${c.limpers === 3 ? '3+' : c.limpers} limper${c.limpers === 1 ? '' : 's'} · ${c.free_check ? 'check free' : 'call / complete'}</option>` : '').join('');
      select.value = String(S.editLimpContext || 0);
      select.onchange = () => { S.editLimpContext = +select.value; paintBucket(); updateRangeNote(); };
    }
    const pol = bucketPol();
    const freeLimp = S.editBucket === 1 && contexts[S.editLimpContext || 0]?.free_check;
    renderBrush();
    if (!pol) {
      // Inspecting a solver-managed bucket must not create an all-fold lock.
      // Only an explicit brush action takes ownership of this bucket.
      for (const cell of paintCells) {
        cell.querySelector('.bars').replaceChildren();
        cell.classList.add('empty');
        cell.dataset.tip = 'Solver-managed range · paint a hand to create a fixed policy';
        cell.setAttribute('aria-label', cell.dataset.tip);
      }
      paintGridText(document.getElementById('pfl-paint'));
      return;
    }
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const cell = paintCells[i * 13 + j];
        const idx = classAt(i, j);
        const c = pol.call[idx] || 0, r = pol.raise[idx] || 0, jm = pol.jam[idx] || 0;
        const f = Math.max(0, 1 - c - r - jm);
        const bars = cell.querySelector('.bars');
        bars.style.height = '100%';
        bars.style.opacity = 1;
        bars.innerHTML =
          (r > 0.001 ? `<div style="width:${r * 100}%;background:${PCOLORS.raise}"></div>` : '') +
          (jm > 0.001 ? `<div style="width:${jm * 100}%;background:${PCOLORS.jam}"></div>` : '') +
          (c > 0.001 ? `<div style="width:${c * 100}%;background:${PCOLORS.call}"></div>` : '') +
          (f > 0.001 ? `<div style="width:${f * 100}%;background:#20242a"></div>` : '');
        cell.classList.toggle('empty', c + r + jm < 0.002);
        cell.dataset.tip = `${cellInfo(i, j).label}: raise ${(r * 100).toFixed(0)}% · jam ${(jm * 100).toFixed(0)}% · ${freeLimp ? 'check' : 'call'} ${(c * 100).toFixed(0)}%${freeLimp ? '' : ` · fold ${(f * 100).toFixed(0)}%`}`;
        if (S.editBucket === 4) cell.dataset.tip += editorColdReraise() ? ' · facing a re-raise cold' : ' · conditional on prior entry';
        cell.setAttribute('aria-label', cell.dataset.tip);
      }
    }
    paintGridText(document.getElementById('pfl-paint'));
  }

  /** What a flop takes along for the player models in Browse, for the players
   *  who see it, first to act first: the model after the flop of each seat that
   *  has one, and who of them comes with the initiative. */
  function flopModels(positions) {
    const modelAt = pos => {
      const seat = canon.on ? null : S.model?.seats[S.positions.indexOf(pos)];
      return seat?.mode === 'ruled' && seat.postflop ? { name: seat.label, stats: seat.postflop } : null;
    };
    const raiser = takenSteps(S.cursor.length).findLast(st => st.kind === 'raise' || st.kind === 'jam')?.pos;
    const at = positions.indexOf(raiser);
    return { villains: positions.map(modelAt), aggressor: at < 0 ? null : at };
  }

  /** A line in words, for the name of a spot in SETUP's "from Preflop Lab…". */
  const lineWords = steps => steps.map(s => `${s.pos} ${s.label}`).join(' · ') || 'root';

  els.exportBtn.addEventListener('click', async () => {
    if (canon.folder) return;
    if (S.view && S.view.exportable3 && !canon.on) {
      try {
        const ex = await api.pfExport3(S.cursor);
        // a game from before the seat was renamed still answers "MP"
        ex.positions = ex.positions.map(pos => seatNameAt(S.positions, pos));
        const steps = takenSteps(S.cursor.length);
        ex.segments = labSegments(steps, seatShown());
        Object.assign(ex, flopModels(ex.positions));
        await onExport3?.(ex, lineWords(steps));
      } catch (e) { toast(e.message, true); }
      return;
    }
    try {
      const ex = canon.on
        ? await api.rangeLabExport({ ...canonRequest(S.cursor), rake_pct: Number(els.canonRakePct.value) || 0, rake_cap: Number(els.canonRakeCap.value) || 0 })
        : await api.pfExport(S.cursor);
      // a game from before the seat was renamed still answers "MP"
      const table = S.view?.positions || S.positions;
      ex.oop_pos = seatNameAt(table, ex.oop_pos);
      ex.ip_pos = seatNameAt(table, ex.ip_pos);
      const steps = takenSteps(S.cursor.length);
      const shown = seatShown();
      const lineText = canon.on
        ? 'Pre-solved GTO charts · ' + lineWords(steps.filter(s => s.kind !== 'fold'))
        : lineWords(steps);
      ex.segments = labSegments(steps, shown);
      Object.assign(ex, flopModels([ex.oop_pos, ex.ip_pos]));
      await onExport(ex, lineText);
    } catch (e) { toast(e.message, true); }
  });

  function hideGrid() {
    handLine.clear();
    els.grid.classList.add('hidden');
    els.fillSeg.classList.add('hidden');
    els.copyRange?.classList.add('hidden'); // nothing to copy without a chart
    refreshCopyMenu();
    els.rangeSeg.innerHTML = '';
    els.legend.innerHTML = '';
    els.gridCap.innerHTML = '';
    evGrid.show(null);
  }

  /** Repaint the persistent cells from the current view (Browse STRAT style:
   *  discrete action colors at full opacity, reach shown as bottom-anchored
   *  bar height, empty cells dark with a dim label). */
  function paintGrid() {
    const v = S.view;
    if (!v) return;
    const shown = seatShown();
    // action nodes paint the actor's strategy; flop terminals paint the
    // selected live player's ARRIVING RANGE (single-color, reach heights)
    const na = v.kind === 'action' ? v.actions.length : 0;
    const reachVec = v.kind === 'action' || v.kind === 'range' ? v.reach : v.reaches_all?.[S.rangeSeat];
    if (!reachVec) return;
    const colors = S.colors;
    // bar height = the actual fraction of the hand's combos still held here
    const fillH = r => (r <= 1e-9 ? 0 : Math.min(1, r));
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const cell = S.cells[i * 13 + j];
        const idx = classAt(i, j);
        const reach = reachVec[idx] || 0;
        const bars = cell.querySelector('.bars');
        const segs = [];
        let cont = 0; // how often the hand continues (everything but fold)
        if (v.kind === 'action') {
          // biggest action on the LEFT (jam / largest raise), fold on the
          // right — the engine lists actions fold-first, so walk backwards
          for (let a = na - 1; a >= 0; a--) {
            const f = v.strategy[a * 169 + idx];
            if (v.actions[a].kind !== 'fold') cont += f;
            if (f > 0.001) {
              segs.push(`<div style="width:${(f * 100).toFixed(1)}%;background:${colors[a]}"></div>`);
            }
          }
        } else {
          segs.push('<div style="width:100%;background:#f28c27"></div>');
        }
        bars.innerHTML = segs.join('');
        bars.style.height = `${(fillH(reach) * 100).toFixed(1)}%`;
        bars.style.opacity = reach > 1e-9 ? 1 : 0;
        cell.classList.toggle('empty', reach < 0.002);
        const lab = cellInfo(i, j).label;
        if (v.kind === 'action') {
          // plain text (one action per line) in data-tip; the aligned
          // two-column table in data-tip-html for tooltip.js to prefer
          const pct = k => `${(v.strategy[k * 169 + idx] * 100).toFixed(1)}%`;
          const inRange = reach < 0.995 ? `${(reach * 100).toFixed(0)}% of combos still in range` : '';
          if (reach < 0.002) {
            cell.dataset.tip = `${lab} — ${shown(v.actor_pos)} almost never holds this here`;
            cell.dataset.tipHtml = '';
          } else {
            cell.dataset.tip = lab + (inRange ? ` — ${inRange}` : '') + '\n' +
              v.actions.map((a, k) => `${actionText(a)}  ${pct(k)}`).join('\n');
            cell.dataset.tipHtml = `<b>${esc(lab)}</b>` +
              (inRange ? ` <span class="dim">${inRange}</span>` : '') +
              `<div class="tip-rows">` + v.actions.map((a, k) =>
                `<span>${esc(actionText(a))}</span><span>${pct(k)}</span>`).join('') +
              `</div>`;
          }
        } else {
          const pos = shown(v.kind === 'range' ? v.actor_pos : v.positions[S.rangeSeat]);
          cell.dataset.tip = reach < 0.002
            ? `${lab} — not in ${pos}'s range here`
            : `${lab} — ${(reach * 100).toFixed(0)}% of ${pos}'s combos still held here`;
          cell.dataset.tipHtml = '';
        }
        // corner number, as in Browse: the continue frequency of a MIXED
        // hand (pure folds / pure continues stay clean)
        const mixed = v.kind === 'action' && reach >= 0.002 && cont >= 0.03 && cont <= 0.97;
        cell.querySelector('.sub').textContent = mixed ? `${Math.round(cont * 100)}%` : '';
      }
    }
    paintGridText(els.grid);
    els.copyRange?.classList.remove('hidden');
    refreshCopyMenu();
  }


  /** What "copy range" offers (range_copy.js): the hands on the chart and, at a
   *  decision, those that take each action and how often a hand does. */
  function copyRanges() {
    const v = S.view, acts = v?.kind === 'action';
    if (!v || els.grid.classList.contains('hidden')) return []; // no chart (yet)
    // The chart averages the suits, but a copied range can keep every combo.
    if (canon.folder) return [
      { name: `all of ${v.actor_pos}'s hands here`, entries: [...v.weights.entries()] },
      ...v.actions.map(a => ({
        name: `${v.actor_pos}: ${a.label}`, entries: [...a.weights.entries()],
        strategy: Array.from(a.weights, (w, i) => [i, v.weights[i] ? w / v.weights[i] : 0]),
      })),
    ];
    const who = seatShown()(acts ? v.actor_pos : v.positions[S.rangeSeat]);
    const reach = (acts ? v.reach : v.reaches_all?.[S.rangeSeat]) || [];
    const chart = at => classEntries((i, j) => at((12 - i) * 13 + (12 - j)));
    const part = share => chart(h => (reach[h] || 0) * share(h));
    return [
      { name: `all of ${who}'s hands here`, entries: part(() => 1) },
      ...(acts ? v.actions : []).map((a, k) => ({
        name: `${who}: ${actionText(a)}`,
        entries: part(h => v.strategy[k * 169 + h]),
        strategy: chart(h => (reach[h] >= 0.0005 ? v.strategy[k * 169 + h] : 0)),
      })),
    ];
  }
  if (els.copyRange) refreshCopyMenu = initRangeCopy(els.copyRange, copyRanges);

  function renderLegend(v, colors) {
    els.legend.innerHTML =
      `<span class="key dim">colors = what ${esc(seatShown()(v.actor_pos))} does:</span>` +
      [...v.actions.keys()].reverse().map(k =>
        `<span class="key"><i style="background:${colors[k]}"></i>${esc(actionText(v.actions[k]))}</span>`).join('') +
      `<span class="key dim">\u00b7 bar height = how much of the hand is still in the range \u00b7 number = how often a mixed hand continues \u00b7 dark = hand no longer in the range</span>`;
  }

  // ----- A FOLDER OF RANGES as the chart source -----
  let folderCharts = [], folderRoot = 0;
  const decision = els.folderWalk.querySelector('select');
  const copyForModel = els.folderWalk.querySelector('button');
  const openFolder = rangeFolder({
    parseRange: text => api.parseRange(text),
    apply({ charts, name }) {
      folderCharts = charts;
      folderRoot = 0;
      els.folderBox.querySelector('span').textContent = `${name} · ${charts.length} chart${charts.length === 1 ? '' : 's'}`;
      const pick = new Option('Pick a decision…', '');
      pick.disabled = true;
      decision.replaceChildren(pick, ...charts.map(c => new Option(c.label, c.id)));
      // A second folder starts a new line, even when the first is on screen.
      if (canon.folder) { S.cursor = []; S.lineP = []; }
      else delete canon.lines.folder;
      setSource('folder');
    },
  });
  els.folderBox.querySelector('button').addEventListener('click', openFolder);
  decision.addEventListener('change', () => {
    if (!canon.folder || decision.value === '') return;
    const chart = folderCharts[+decision.value];
    folderRoot = chart.root;
    S.cursor = [...chart.path];
    S.lineP = [...chart.path];
    refresh();
  });
  copyForModel.addEventListener('click', () => {
    const v = S.view;
    if (!canon.folder || v?.kind !== 'action' || v.partial) return;
    const policy = {};
    v.actions.forEach((a, i) => {
      // In a player model the call share also holds a blind's free check.
      const key = a.kind === 'check' ? 'call' : a.kind;
      const share = v.strategy.slice(i * 169, (i + 1) * 169);
      policy[key] = policy[key]?.map((x, h) => x + share[h]) ?? share; // two raise sizes are one there
    });
    chartClip = { chart: copyChart(policy), from: v.label, who: 'your folder' };
    toast('Chart copied. Switch to GTOpen’s solver, edit a player model and press paste.');
  });

  // ----- PRE-SOLVED GTO CHARTS as the range source -----

  const CANON_KEY = 'pfl-canon';
  const pill = els.canonBox.closest('.pfl-side').querySelector('h2 .pill');
  const PILL_SOLVE = pill?.textContent;
  const canonPrefs = (() => { try { return JSON.parse(localStorage.getItem(CANON_KEY)) || {}; } catch { return {}; } })();
  Object.assign(canon, { tag: canonPrefs.tag ?? null, variant: canonPrefs.variant ?? null, depth: canonPrefs.depth ?? null });
  els.canonRakePct.value = canonPrefs.rakePct ?? els.rakePct.value;
  els.canonRakeCap.value = canonPrefs.rakeCap ?? els.rakeCap.value;
  function saveCanonPrefs() {
    if (canon.folder) return; // the folder belongs to this page only
    try {
      localStorage.setItem(CANON_KEY, JSON.stringify({ on: canon.on, tag: canon.tag, variant: canon.variant, depth: canon.depth,
        rakePct: els.canonRakePct.value, rakeCap: els.canonRakeCap.value }));
    } catch { /* private window: preferences just aren't kept */ }
  }
  function canonRequest(path) {
    return { tag: canon.tag, variant: canon.variant, depth: canon.depth, path };
  }
  // one line under "Ranges from" saying what the chosen source is
  const SOURCE_HINT = {
    solve: els.sourceHint.textContent,
    canonical: 'Ready-made charts for a few standard games. Nothing to solve.',
    folder: 'Your ranges, open in this tab. The game in the solver stays as it was.',
  };
  const nearestBy = (list, key, x) => list.reduce((a, b) => Math.abs(key(b) - x) < Math.abs(key(a) - x) ? b : a);

  /** Open size / stage and stack lists for the chosen game, keeping the
   *  current choice when it exists, else the closest to the scenario. */
  function fillCanonAxes() {
    const g = canon.summary?.games.find(x => x.tag === canon.tag);
    const variants = g?.variants || [];
    if (!variants.some(v => v.key === canon.variant)) {
      const open = Math.min(...els.opens.value.split(',').map(parseFloat).filter(x => x > 0));
      const sized = variants.filter(v => v.open_bb != null);
      canon.variant = (Number.isFinite(open) && sized.length ? nearestBy(sized, v => v.open_bb, open) : variants[0])?.key ?? null;
    }
    els.canonVariant.innerHTML = variants.map(v => `<option value="${esc(v.key)}">${esc(v.label)}</option>`).join('');
    if (canon.variant != null) els.canonVariant.value = canon.variant;
    const depths = variants.find(v => v.key === canon.variant)?.depths || [];
    if (!depths.includes(canon.depth)) {
      canon.depth = depths.length ? nearestBy(depths, d => d, Number(canon.depth ?? els.stack.value) || 100) : null;
    }
    els.canonDepth.innerHTML = depths.map(d => `<option value="${d}">${d} bb</option>`).join('');
    if (canon.depth != null) els.canonDepth.value = String(canon.depth);
  }

  async function loadCanon() {
    try { canon.summary = await api.rangeLab(); } catch (e) { els.canonNote.textContent = `Pre-solved GTO charts unavailable: ${e.message}`; return; }
    const sm = canon.summary;
    if (!sm.total) {
      els.canonGame.innerHTML = '';
      els.canonNote.innerHTML = 'No chart files found on this computer. Put <code>data.js</code> and <code>cash-data.js</code> in ' +
        sm.dirs.map(d => `<code>${esc(d)}</code>`).join(' or ') + ', then pick “Pre-solved GTO charts” again.';
      renderNoChart();
      return;
    }
    els.canonGame.innerHTML = sm.games.map(g => `<option value="${esc(g.tag)}">${esc(g.label)}</option>`).join('');
    if (!sm.games.some(g => g.tag === canon.tag)) {
      const table = { players: Number(els.players.value), straddle: straddle.classic(), ante: Number(els.ante.value) };
      canon.tag = (defaultGame(table, sm.games) || sm.games[0]).tag;
    }
    els.canonGame.value = canon.tag;
    fillCanonAxes();
    saveCanonPrefs();
    els.canonNote.textContent = `${sm.total.toLocaleString()} charts on this computer.`;
    if (canon.source === 'canonical') refresh();
  }

  async function refreshCanonical() {
    if (!canon.tag || canon.variant == null || canon.depth == null) { clearRightPanel(); return; }
    const seq = ++refreshSeq;
    try {
      // the line follows seats without a chart (forced folds) to the next decision
      const atEnd = S.cursor.length === S.lineP.length;
      const lineView = await api.rangeLabNode({ ...canonRequest(S.lineP), extend: true });
      if (seq !== refreshSeq) return;
      S.lineP = lineView.path;
      if (atEnd) S.cursor = S.lineP.slice();
      const view = atEnd ? lineView : await api.rangeLabNode(canonRequest(S.cursor));
      if (seq !== refreshSeq) return;
      const cfg = { posts: lineView.posts };
      S.view = formatPreflopView(view, cfg);
      S.lineHist = formatPreflopView(lineView, cfg).history;
    } catch (e) { nodeFailed(seq, e); return; }
    drawNode();
  }

  // A build or load can finish after the player switched to a chart.
  function resetSolverLine() {
    if (canon.on) delete canon.lines.solve;
    else { S.cursor = []; S.lineP = []; S.lineHist = null; }
  }

  function setSource(source) {
    els.source.value = source;
    els.sourceHint.textContent = SOURCE_HINT[source];
    if (canon.source !== source) {
      canon.lines[canon.source] = { cursor: S.cursor, lineP: S.lineP };
      const next = canon.lines[source] || { cursor: [], lineP: [] };
      S.cursor = next.cursor;
      S.lineP = next.lineP;
      S.lineHist = null;
      S.view = null;
      canon.source = source;
    }
    els.canonBox.classList.toggle('hidden', source !== 'canonical');
    els.folderBox.classList.toggle('hidden', !canon.folder);
    els.folderWalk.classList.toggle('hidden', !canon.folder);
    els.solveSetup.classList.toggle('hidden', canon.on);
    els.solveSaved.classList.toggle('hidden', canon.on);
    // charts have no solve to explain: the rail renumbers instead
    els.step5.classList.toggle('hidden', canon.on);
    renderStepRail();
    renderSaveState();
    renderModelStrip();
    renderApplyState();
    renderExportCard();
    if (pill) pill.textContent = canon.folder ? '· ranges from your folder' : canon.on ? '· pre-solved GTO charts, no solve' : PILL_SOLVE;
    saveCanonPrefs();
    if (source === 'canonical' && !canon.summary) loadCanon();
    clearRightPanel();
    refresh();
  }

  const restartCanonLine = () => { S.cursor = []; S.lineP = []; saveCanonPrefs(); refresh(); };
  els.source.addEventListener('change', () => {
    if (els.source.value === 'folder' && !folderCharts.length) {
      els.source.value = canon.source;
      openFolder();
      return;
    }
    if (els.source.value === 'canonical' && canon.summary && !canon.summary.total) canon.summary = null; // rescan the folders
    setSource(els.source.value);
  });
  els.canonGame.addEventListener('change', () => { canon.tag = els.canonGame.value; fillCanonAxes(); restartCanonLine(); });
  els.canonVariant.addEventListener('change', () => { canon.variant = els.canonVariant.value; fillCanonAxes(); restartCanonLine(); });
  els.canonDepth.addEventListener('change', () => { canon.depth = Number(els.canonDepth.value); restartCanonLine(); });
  els.canonRakePct.addEventListener('change', saveCanonPrefs);
  els.canonRakeCap.addEventListener('change', saveCanonPrefs);
  if (canonPrefs.on) setSource('canonical');

  // A reload must not hide a live or solved session: adopt the engine's
  // current game (config, seat models, iteration) the way LOAD does, so
  // SOLVE continues it instead of rebuilding over it — pf_build silently
  // stops-and-joins a running solve — and a running solve shows its
  // progress with STOP available instead of an empty lab.
  let knownEmpty = false;
  const initialGame = (async () => {
    await versionReady;
    let sess;
    try { sess = await readSession(); } catch { return; }
    if (!sess) { knownEmpty = S.noGame = true; renderNoChart(); return; }
    try {
      await applyLoadedGame(sess.saved || 'current session', sess, { quiet: true, onDisk: !!sess.saved });
      els.buildInfo.textContent = 'session resumed';
      if (sess.state === 'running') { progressSet(0, 'solving'); }
    } catch (e) { console.warn('could not adopt the preflop session', e); }
  })();

  renderStepRail();
  renderSaveState();
  renderModelStrip();
  renderApplyState();
  renderExportCard();

  return {
    refresh,
    /** Open a player made somewhere else (`{ label, stats, postflop, note }`,
     *  the opponents of My Hands) in the model editor, not saved yet. */
    newModel: player => versionReady.then(() => openEditor(0, draftOf(player))),
  };
}
