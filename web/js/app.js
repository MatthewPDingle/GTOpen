// App bootstrap: tabs, the Setup/Solve Postflop page, browser wiring.

import { api, toast, normalizeError, spotPlayers, isThreeWay, spotPlayerCount, isMultiway, hasFourPlayers, hasFourGpu } from './api.js';
import { createSeatSizing, fourDeadCards, fourTreeText, fourComputeText, watchFourEstimate, renderFourResults, enableFourEngine } from './four_players.js';
import { RangeEditor } from './range_editor.js';
import { initRangeCopy, toRoom } from './range_copy.js';
import { Browser, cardChip } from './browse.js';
import { initPhoneBar } from './phone_bar.js';
import { initPhoneBrowse } from './phone_browse.js';
import { RANKS, SUITS, SUIT_GLYPH, cardToString, weightsToText } from './cards.js';
import { initTooltips } from './tooltip.js';
import { initPreflopLab } from './preflop_lab.js';
import { exportPublicationLabel } from './preflop_preview.js';
import { chips, findLabExport, labBrowseContext } from './lab_context.js';
import { initReports } from './reports.js';
import { initMyHands } from './my_hands.js';
import { initPractice } from './practice.js';
import { browsePath, browseCell, roomFor } from './hand_check.js';
import { initBrowseBestSize } from './best_size.js';
import { initResize, canResize } from './resize.js';
import { initTrust } from './trust.js';
import { allinThresholdPercent, allinThresholdRequest } from './threshold.js';
import { createPostflopIcm, icmFingerprint } from './postflop_icm.js';
import { createPostflopSideGame, sideFingerprint } from './postflop_side_game.js';
import { extraLabel } from './postflop_ev.js';
import { initPixelGrids } from './pixel_grid.js';
import { fileKey, writtenOver } from './file_name.js';
import { DELETE_SAVES_LEVEL, deleteQuestion, deletedText, saveLine } from './saves_list.js';
import { initUpdate, initVersion } from './version.js';
import { initShare, SHARE_LEVEL } from './share.js';
import { cleanName, cleanPositions, sidesText, tabLabel, withPositions, THREE_SEATS as SEAT_DEFAULTS } from './positions.js';
import { SEAT_SIZES_LEVEL, menusDiffer, seatMenus, sizeFields } from './seat_sizes.js';
import { startTab, DEFAULT_TAB, TAB_STORE } from './start_tab.js';
import { openBrowse, HANDS_OFF } from './live_solve.js';
import { solveLeft, LEFT_TIP } from './time_left.js';
import { isTreeText } from './tree_text.js';
import { treeImport } from './tree_import.js';
import { layoutConvergence, nearestCheckPoint, formatCheckExploit, placeCallout } from './convergence_chart.js';

const $ = id => document.getElementById(id);
initTooltips();
initPixelGrids();
const versionInfo = api.version().catch(() => null); // an older server has no /api/version
initVersion($('app-version'), () => versionInfo, $('app-restart')).then(async () => {
  // (a phone on a tunnel cannot install anything on the computer GTOpen runs on)
  if (['127.0.0.1', 'localhost'].includes(location.hostname)) initUpdate($('app-restart'), await versionInfo);
});
/** True once the running server is known to keep position names with a spot
 *  (server level 9). An older one refuses a spot request that carries them,
 *  so until then the names stay on this page only. */
let serverKeepsPositions = false;
const positionsReady = versionInfo.then(info => {
  serverKeepsPositions = (info?.server_level ?? 0) >= 9;
});
// SHARE SOLVES: the top bar's opt-in switch (off until the user turns it on)
const serverLevel = versionInfo.then(info => info?.server_level ?? 0);
let serverShares = false;
serverLevel.then(lv => { serverShares = lv >= SHARE_LEVEL; });
const SEAT_SIZES_OLD = 'Separate sizes for three players need the newest GTOpen. Close GTOpen and start it again (it rebuilds itself), then refresh this page.';
// A server that is older has no sizes per player: the box cannot be ticked
// there. A spot from this browser may have ticked it, and then it can still be
// unticked.
let seatSizesOld = false;
function lockSeatSizes() {
  const box = $('three-seat-sizes');
  box.disabled = seatSizesOld && !box.checked;
}
$('three-seat-sizes').addEventListener('change', lockSeatSizes);
serverLevel.then(lv => {
  seatSizesOld = lv < SEAT_SIZES_LEVEL;
  if (!seatSizesOld) return;
  $('three-seat-sizes').parentElement.dataset.tip = SEAT_SIZES_OLD;
  lockSeatSizes();
});
initShare({
  els: {
    item: $('share-item'), label: $('share-label'), light: $('share-light'), note: $('share-note'),
    panel: $('share-panel'), toggle: $('share-switch'), word: $('share-switch-word'),
    name: $('share-name'), nameNote: $('share-name-note'),
    postflop: $('share-postflop'), reports: $('share-reports'), hands: $('share-hands'),
    pool: $('share-pool'), poolRow: $('share-pool-row'), poolWord: $('share-pool-word'), old: $('share-old'),
    counts: $('share-counts'), warn: $('share-warn'), sentOpen: $('share-sent-open'), sent: $('share-sent'),
  },
  api, toast, level: serverLevel,
});

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

const tabs = document.querySelectorAll('.tab');
const nameTab = initPhoneBar($('topbar'));
/** The open tab, for the bar of a phone and for css/phone.css. */
function markTab() {
  const { tab, short } = document.querySelector('.tab.active').dataset;
  document.documentElement.dataset.tab = tab;
  nameTab(short);
}
markTab();
// The tab this page was on before a refresh (read before anything shows a
// tab), and whether a tab has been shown since the page loaded.
let tabBeforeRefresh = null;
try { tabBeforeRefresh = sessionStorage.getItem(TAB_STORE); } catch { /* storage off */ }
let tabShown = false;
function showTab(name) {
  tabShown = true;
  const was = document.querySelector('.tab.active')?.dataset.tab;
  try { sessionStorage.setItem(TAB_STORE, name); } catch { /* storage off */ }
  tabs.forEach(t => t.classList.toggle('active', t.dataset.tab === name));
  markTab();
  document.querySelectorAll('.view').forEach(v =>
    v.classList.toggle('active', v.id === `view-${name}`));
  $('spot-strip').classList.toggle('hidden', !STRIP_TABS.has(name));
  // gate on built, not solved: a built tree is browsable even mid-solve (the
  // server keeps mid-solve browse data fresh) — gating on solved showed the
  // PREVIOUS tree's solution until the first solve finished
  if (name === 'browse') {
    if (state.built) browser.refresh();
    else browser.waiting = true; // for a solve that is on its way, or that the page was not told of yet
  }
  if (name === 'setup') {
    drawChart(chartHistory); // canvas can't size/draw while hidden
    recheckFour();
  }
  if (name === 'hands') myHands.show();
  if (name === 'practice') practice.show();
  else if (was === 'practice') practice.hide();
  renderStrip();
}
tabs.forEach(t => t.addEventListener('click', () => showTab(t.dataset.tab)));

const state = {
  built: false,
  solved: false,
  saved: false,         // current solve persisted via save/load (gates discard confirms)
  savedAs: null,        // { name, players } of the save it is in, while `saved`
  running: false,       // last /api/status was "running" (gates discard confirms)
  stopping: false,      // STOP clicked and the solve has not ended yet
  building: false,      // a BUILD request is in flight
  loading: false,       // a save is being opened
  drift: false,         // SETUP no longer describes the built tree
  status: null,         // last /api/status payload (strip + run state derive from it)
  builtFingerprint: null, // canonical fingerprint of the spot the built tree solves
  pendingPreflop: null, // last PREFLOP LAB export applied to SETUP
  pendingPreflopKey: null, // SETUP fingerprint of that export (staleness check)

  board: [],          // card strings
  polling: null,
};

/** Postflop screens that show the shared spot strip (the Preflop Lab has its
 *  own session). */
const STRIP_TABS = new Set(['setup', 'browse', 'reports']);

// ---------------------------------------------------------------------------
// Range editor
// ---------------------------------------------------------------------------

// Tournament payouts (ICM) for the spot, under Pot & stack.
const postflopIcm = createPostflopIcm(document.querySelector('#panel-money .field-grid'), {
  seats: 2, seatNames: () => seatNames(), onChange: () => postflopSide.refresh(),
  stackKey: () => JSON.stringify([+$('cfg-pot').value, ...stacks()]),
});
// The side game of a flop from the Preflop Lab, under the payouts.
const postflopSide = createPostflopSideGame(document.querySelector('#panel-money .postflop-icm'), {
  names: () => (setupPlayers > 2 ? seatNames() : positionNames() || ['OOP', 'IP']),
  payouts: () => postflopIcm.on,
  onChange: () => scheduleSessionRefresh(),
});

/** Each player count keeps its own range slots, in acting order. */
const THREE_SLOT = 2;
const FOUR_SLOT = THREE_SLOT + 3;
const firstSlot = n => n === 4 ? FOUR_SLOT : n === 3 ? THREE_SLOT : 0;
const editor = new RangeEditor($('range-matrix'), {
  textEl: $('range-text'),
  countEl: $('range-combo-count'),
  brushEl: $('brush-weight'),
  brushValEl: $('brush-weight-val'),
  undoEl: $('range-undo'),
  redoEl: $('range-redo'),
  noteEl: $('range-note'),
  onStep: (dir, what, byKey) => {
    // the buttons are at the grid, the keys work from anywhere on the page
    if (byKey) toast(`${dir === 'undo' ? 'undid' : 'redid'}: ${what} (${document.querySelector('.rtab.active').textContent})`);
    scheduleSessionRefresh();
  },
  slots: FOUR_SLOT + 4,
});

/** Show one range tab (and its range in the grid). */
function selectRangeTab(slot) {
  document.querySelectorAll('.rtab').forEach(x =>
    x.classList.toggle('active', +x.dataset.player === slot));
  editor.setPlayer(slot);
}
document.querySelectorAll('.rtab').forEach(b => {
  b.addEventListener('click', () => selectRangeTab(+b.dataset.player));
});

// ---------------------------------------------------------------------------
// Players: 2 (heads-up), 3 or 4
// ---------------------------------------------------------------------------

/** How many players the form on this page is for. The spot that is loaded
 *  has its own count (spotPlayers()); the two differ only until BUILD. */
let setupPlayers = 2;
/** The count the form was on when the page was last used. */
let lastPlayers = 2;
try {
  const count = +localStorage.getItem('gtopen-setup-players');
  if (count === 3 || count === 4) lastPlayers = count;
} catch { /* storage off */ }
const THREE_RANGES = [
  '22-QQ,A2s-AJs,K5s-KJs,Q8s-QJs,J8s+,T7s+,96s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo',
  '22-JJ,A2s-AJs,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo-AJo,KJo+,QJo',
  '22-QQ,A2s-AQs,K7s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,65s,54s,A9o-AQo,KTo+,QTo+,JTo',
];
// A short-stacked demo keeps the initial flop small. Each range is editable.
const FOUR_RANGES = ['77,22,KJs,76s', '99,88,KTs,87s', 'QQ,JJ,AQs,KQs', 'AA,TT,AKs,JTs'];
const seatDefaults = n => n === 4 ? ['SB', 'BB', 'CO', 'BTN'] : SEAT_DEFAULTS;
const cleanSeats = (names, n) => seatDefaults(n).map((name, i) => cleanName(names?.[i]) || name);
const seatField = (key, n = setupPlayers) => $(`cfg-${n === 4 ? 'four-' : ''}${key}`);
const seatNames = (n = setupPlayers) => cleanSeats(seatDefaults(n).map((_, i) => seatField(`seat-${i}`, n).value), n);
const stacks = () => seatDefaults(setupPlayers).map((_, i) => +seatField(`stack-${i}`).value);

function syncSeatNames() {
  if (setupPlayers > 2) seatNames().forEach((name, i) => {
    const tab = document.querySelector(`.rtab[data-player="${firstSlot(setupPlayers) + i}"]`);
    if (tab && tab.textContent !== name) tab.textContent = name;
  });
  if (setupPlayers > 2) seatSizing[setupPlayers].showNames();
  postflopIcm.showNames();
  postflopSide.refresh();
}
document.querySelectorAll('#panel-money .seat-name').forEach(el => el.addEventListener('input', syncSeatNames));
document.querySelectorAll('#panel-money .only-4 .seat-name').forEach((el, i) => {
  el.addEventListener('change', () => { el.value = seatNames(4)[i]; });
});

/** The two-player position names typed in SETUP ([first to act, last to
 *  act]), or null when both are empty: the players are then OOP and IP. */
const positionNames = () => cleanPositions([$('cfg-pos-0').value, $('cfg-pos-1').value]);

/** The two range tabs carry the names: "BB · OOP" / "BTN · IP". */
function syncPositionNames() {
  const names = positionNames();
  [0, 1].forEach(p => {
    const tab = document.querySelector(`.rtab[data-player="${p}"]`);
    const text = tabLabel(names, p);
    if (tab && tab.textContent !== text) tab.textContent = text;
  });
  postflopSide.refresh();
}

function setPositionFields(names) {
  const clean = cleanPositions(names);
  [0, 1].forEach(p => { $(`cfg-pos-${p}`).value = clean?.[p] || ''; });
  syncPositionNames();
}

/** Names are labels, so typing one never asks for a rebuild: while SETUP
 *  still describes the loaded two-player spot, the loaded spot (Browse, and
 *  the next save of it) takes the new names at once. */
let positionsTimer = null;
/** Names typed here are still on their way to the server: a status reply
 *  from before they land must not put the old ones back. */
let positionsDirty = false;
async function pushPositions() {
  positionsTimer = null;
  try {
    if (!state.built || state.building || spotPlayers() !== 2 || setupPlayers !== 2) return;
    const cfg = currentSpotRequest({ quiet: true });
    if (!cfg || spotFingerprint(cfg) !== state.builtFingerprint) return;
    const names = positionNames();
    browser.setPositions(names);
    state.builtSpot = withPositions(state.builtSpot, names);
    renderStrip();
    try { localStorage.setItem('gtopen-last-spot', JSON.stringify(withPositions(cfg, names))); } catch { /* storage off */ }
    if (serverKeepsPositions) await api.setPositions(names);
  } catch (e) {
    reportError(e, pushPositions, 'position names not saved');
  } finally {
    if (positionsTimer == null) positionsDirty = false;
  }
}
for (const p of [0, 1]) {
  $(`cfg-pos-${p}`).addEventListener('input', () => {
    syncPositionNames();
    renderStrip();
    positionsDirty = true;
    clearTimeout(positionsTimer);
    positionsTimer = setTimeout(pushPositions, 400);
  });
}

const REPORT_RUN_TIP = $('rep-run').dataset.tip || '';
/** The server level that came with flop reports for three players; an older
 *  one refuses them. */
const THREE_REPORT_LEVEL = 77;
let serverThreeReports = false;
serverLevel.then(lv => { serverThreeReports = lv >= THREE_REPORT_LEVEL; gateReports(); });
/** Whether the flop reports can run what SETUP holds, and if not why. */
function gateReports() {
  const why = setupPlayers > 3 ? 'Reports are for two and three players only for now. Set Players to 2 or 3 on the Setup/Solve Postflop page to run one.'
    : setupPlayers === 3 && !serverThreeReports ? 'Restart GTOpen to run a report with three players.' : '';
  $('rep-run').disabled = !!why;
  $('rep-run').dataset.tip = why || REPORT_RUN_TIP;
}
/** Switching the draft never changes the loaded solve. */
function setSetupPlayers(n) {
  const refreshDeck = setupPlayers === 4 || n === 4;
  setupPlayers = n === 4 && hasFourPlayers() ? 4 : n === 3 ? 3 : 2;
  if (refreshDeck) renderDeckPicker();
  for (const count of [3, 4]) $('view-setup').classList.toggle(`players-${count}`, setupPlayers === count);
  $('seg-players').querySelectorAll('button').forEach(b => {
    const on = +b.dataset.v === setupPlayers;
    b.classList.toggle('active', on);
    b.setAttribute('aria-pressed', on ? 'true' : 'false');
  });
  postflopIcm.setSeats(setupPlayers);
  syncSeatNames();
  const first = firstSlot(setupPlayers);
  if (editor.player < first || editor.player >= first + setupPlayers) selectRangeTab(first);
  gateReports();
  try { localStorage.setItem('gtopen-setup-players', String(setupPlayers)); } catch { /* storage off */ }
}
$('seg-players').addEventListener('click', async e => {
  const b = e.target.closest('button');
  if (!b || b.disabled || +b.dataset.v === setupPlayers) return;
  setSetupPlayers(+b.dataset.v);
  if (setupPlayers === 4) await fillFourRanges().catch(reportError);
  refreshSession();
});
$('range-clear').addEventListener('click', () => editor.clear());
$('range-all').addEventListener('click', () => editor.fillAll());
$('range-apply-text').addEventListener('click', async () => {
  const text = $('range-text').value;
  if (isTreeText(text)) return void treeWindow.take(text);
  await editor.applyText();
  refreshSession();
});
// a whole tree of another solver pasted into the range box is opened as one
$('range-text').addEventListener('paste', e => {
  const text = e.clipboardData?.getData('text/plain') || '';
  if (!isTreeText(text)) return;
  e.preventDefault();
  treeWindow.take(text);
});
const treeWindow = treeImport({
  // the ranges this page starts with may still be on their way
  apply: async spot => { await rangesReady.catch(() => {}); await applySpotToSetup(spot, { from: 'the tree you opened' }); },
  parseRange: text => api.parseRange(text), panel: $('panel-ranges'), toast,
});

// Range presets are Preflop Lab exports: each one restores both ranges,
// pot, stack and rake in one click (SEND TO POSTFLOP creates them).
// one-time rebrand migration: carry saved lab spots / last config over
for (const [o, n] of [['freepio-pfl-spots', 'gtopen-pfl-spots'],
                      ['freepio-last-spot', 'gtopen-last-spot']]) {
  if (localStorage.getItem(o) != null && localStorage.getItem(n) == null) {
    localStorage.setItem(n, localStorage.getItem(o));
  }
}
const pflSpots = () => JSON.parse(localStorage.getItem('gtopen-pfl-spots') || '[]');

function refreshPresetDropdown() {
  const sel = $('preset-select');
  sel.innerHTML = '<option value="">from Preflop Lab\u2026</option>';
  const labs = pflSpots();
  if (!labs.length) {
    const o = document.createElement('option');
    o.disabled = true;
    o.textContent = 'SEND TO POSTFLOP in the Preflop Lab saves spots here';
    sel.appendChild(o);
  }
  labs.forEach((sp, i) => {
    const o = document.createElement('option');
    o.value = `pfl:${i}`; o.textContent = sp.name;
    sel.appendChild(o);
  });
  sel.append(document.createElement('hr'), new Option('Tree from another solver\u2026', 'tree'));
}
refreshPresetDropdown();
$('preset-select').addEventListener('change', async () => {
  const sel = $('preset-select');
  const v = sel.value;
  sel.value = '';
  if (v === 'tree') treeWindow.show();
  if (!v.startsWith('pfl:')) return;
  const sp = pflSpots()[+v.slice(4)];
  if (!sp) return;
  const put = () => (Array.isArray(sp.positions) ? applyExportedThreeWay(sp) : applyExportedSpot(sp));
  await put().catch(e => reportError(e, put));
});

/** Fingerprint of the SETUP fields a Preflop Lab export pins down (ranges,
 *  pot, stacks) — compared at build time so a build that no longer matches the
 *  export doesn't inherit its ribbon/positions/villain profiles. */
function preflopKey() {
  return JSON.stringify([Array.from({ length: setupPlayers }, (_, i) => rangeFor(i)),
    +$('cfg-pot').value, setupPlayers > 2 ? stacks() : +$('cfg-stack').value]);
}

/** The ranges of a spot into the editor, the first one into slot `first`. With
 *  one that cannot be read it rejects and leaves all of them empty: the ones
 *  of the spot before must not be solved under the new pot and board. `from`
 *  names the spot, and undo can then take each range back; without it they are
 *  the ranges the page starts with. */
async function putRanges(first, texts, { saved, from } = {}) {
  const read = await Promise.allSettled(texts.map(text => editor.weightsOf(text)));
  const failed = read.find(r => r.status === 'rejected');
  read.forEach(({ value }, i) => editor.setRange(first + i, failed ? new Float32Array(1326) : value,
    { saved: saved && !failed, text: texts[i] || '', from }));
  if (failed) throw failed.reason;
}

// A range's text as SETUP sends it (an export's own text is written
// differently), kept so each export is parsed once.
const setupTextCache = new Map();
function setupTextOf(text) {
  if (!setupTextCache.has(text)) {
    const p = api.parseRange(text)
      .then(r => weightsToText(Array.from(Float32Array.from(r.weights))));
    p.catch(() => setupTextCache.delete(text));
    setupTextCache.set(text, p);
  }
  return setupTextCache.get(text);
}

/** Give Browse the Preflop Lab hand of the spot the server holds when the
 *  page no longer has it: after a page refresh, an app restart or a loaded
 *  save. The exports SEND TO POSTFLOP kept in this browser are matched by
 *  ranges, pot and stack, so an edited spot stays without one. Looked up
 *  once per built spot. */
let labCheckedFor = null;
async function restoreLabContext() {
  const fp = state.builtFingerprint, req = state.builtSpot;
  if (!state.built || !fp || !req || browser.preflop || labCheckedFor === fp) return;
  labCheckedFor = fp;
  const ex = await findLabExport(pflSpots(), req, setupTextOf).catch(() => null);
  if (!ex || browser.preflop || state.builtFingerprint !== fp) return;
  browser.preflop = labBrowseContext(ex);
  if ($('view-browse').classList.contains('active')) browser.refresh();
}

/** An export put into SETUP may be of the very spot that is open: the same
 *  hand sent again, or sent from this browser for the first time. SETUP then
 *  describes that spot, SOLVE builds no tree, and Browse gets the hand here. */
async function labContextOfOpenSpot(ex) {
  const fp = state.builtFingerprint, req = state.builtSpot;
  if (!state.built || !fp || !req) return;
  const same = await findLabExport([ex], req, setupTextOf).catch(() => null);
  if (!same || state.builtFingerprint !== fp) return;
  if (!ex.segments && browser.preflop) return; // an entry from before three players had a line
  browser.preflop = labBrowseContext(ex);
  if ($('view-browse').classList.contains('active')) browser.refresh();
}

/** Load a preflop-lab export into SETUP: both ranges, pot, stack, tab labels.
 *  Also remembered so BUILD TREE hands the preflop line to Browse's ribbon. */
async function applyExportedSpot(ex) {
  treeWindow.hideNotes();
  setSetupPlayers(2);
  $('cfg-pot').value = ex.pot_bb;
  $('cfg-stack').value = ex.eff_stack_bb;
  if (ex.rake_pct != null) $('cfg-rake').value = ex.rake_pct;
  if (ex.rake_cap != null) $('cfg-rakecap').value = ex.rake_cap;
  postflopIcm.set(ex.icm || null);
  postflopSide.set(ex);
  await putRanges(0, [ex.range_oop, ex.range_ip], { from: 'the Preflop Lab spot' });
  showExportNote(ex);
  state.pendingPreflop = ex;
  state.pendingPreflopKey = preflopKey();
  // the positions from the lab: the range tabs read "BB · OOP" / "UTG · IP"
  // and Browse names the players by them
  setPositionFields([ex.oop_pos, ex.ip_pos]);
  selectRangeTab(0);
  showTab('setup');
  refreshSession();
  labContextOfOpenSpot(ex);
}

/** Under the ranges: how far the preflop solve was that they come from. It
 *  stands with those ranges only: not while Players is on another number, and
 *  every other way a spot gets into SETUP takes it away. */
function showExportNote(ex) {
  let note = $('setup-preflop-preview');
  if (!note) {
    note = document.createElement('div');
    note.id = 'setup-preflop-preview';
    $('panel-ranges').appendChild(note);
  }
  note.className = `pfl-preview-note only-${Array.isArray(ex.positions) ? 3 : 2}`;
  note.textContent = exportPublicationLabel(ex.publication);
  note.classList.toggle('hidden', !ex.publication);
}

/** Load a three-player Preflop Lab export into SETUP: the three ranges, seat
 *  names, stacks, pot and rake, with Players on 3. The board stays as it is. */
async function applyExportedThreeWay(ex) {
  treeWindow.hideNotes();
  setSetupPlayers(3);
  // Keep the chips as dealt. A fraction of a blind can decide a knockout.
  $('cfg-pot').value = chips(ex.pot_bb);
  ex.positions.forEach((pos, i) => {
    $(`cfg-seat-${i}`).value = cleanName(pos) || SEAT_DEFAULTS[i];
    $(`cfg-stack-${i}`).value = chips(ex.stacks_bb[i]);
  });
  if (ex.rake_pct != null) $('cfg-rake').value = ex.rake_pct;
  if (ex.rake_cap != null) $('cfg-rakecap').value = ex.rake_cap;
  postflopIcm.set(ex.icm || null);
  postflopSide.set(ex);
  await putRanges(THREE_SLOT, ex.ranges, { from: 'the Preflop Lab spot' });
  syncSeatNames();
  selectRangeTab(THREE_SLOT);
  showExportNote(ex);
  state.pendingPreflop = ex;
  state.pendingPreflopKey = preflopKey();
  showTab('setup');
  refreshSession();
  labContextOfOpenSpot(ex);
}

/** The cards of a spot's board. A program may write them with spaces, commas
 *  or in other letters ("Ks, 7H 2d"): the server takes all of these. */
const boardCards = text => fourDeadCards(text || '').match(/.{2}/g) || [];

/** Restore the fields that belong only to this player count. */
function fillSeatFields(spot) {
  const n = spotPlayerCount(spot);
  cleanSeats(spot.seats, n).forEach((name, i) => {
    seatField(`seat-${i}`, n).value = name;
    if (spot.stacks?.[i] != null) seatField(`stack-${i}`, n).value = spot.stacks[i];
  });
  if (spot.max_raises != null) seatField('maxraises', n).value = spot.max_raises;
  if (n === 4) {
    $('cfg-dead').value = spot.dead || '';
    $('run-four-algo').value = spot.algorithm === 'pcfr+' ? 'pcfr+' : 'dcfr';
    seatSizing[4].set(spot.sizes || []);
    return;
  }
  if (spot.seat_sizes || spot.sizes?.length) {
    const menus = seatMenus(spot);
    seatSizing[3].set(menusDiffer(spot) ? menus : menus[0]);
    lockSeatSizes();
  }
}

// A checkpoint can have exact combo weights or use a different shorthand.
// Retain its original range while the corresponding grid is unchanged.
let restoredFour = [];
let fourRangesReady;
// Parse four ranges only on first use or on LOAD. A slower response for
// the starter ranges must never overwrite a newly opened solve.
function fillFourRanges(spot, from) {
  if (!spot && fourRangesReady) return fourRangesReady;
  const raw = spot?.ranges || lastSpot4?.ranges || FOUR_RANGES;
  const prev = fourRangesReady;
  const job = (async () => {
    try {
      await prev?.catch(() => {});
      await putRanges(FOUR_SLOT, raw, { from });
      restoredFour = raw.map((range, i) => ({ raw: range, text: editor.textFor(FOUR_SLOT + i) }));
    } catch (e) {
      if (fourRangesReady === job) fourRangesReady = null;
      throw e;
    }
  })();
  fourRangesReady = job;
  return job;
}

function rangeFor(i) {
  const text = editor.textFor(firstSlot(setupPlayers) + i);
  const held = setupPlayers === 4 && restoredFour[i];
  return held && held.text === text ? held.raw : text;
}

/** `ranges` and `from` as in applySpotToSetup. */
async function fillMultiwayForm(spot, { ranges = true, from } = {}) {
  $('setup-preflop-preview')?.classList.add('hidden');
  treeWindow.hideNotes();
  const n = spotPlayerCount(spot);
  fillSeatFields(spot);
  if (spot.starting_pot != null) $('cfg-pot').value = spot.starting_pot;
  if (spot.rake_pct != null) $('cfg-rake').value = spot.rake_pct;
  if (spot.rake_cap != null) $('cfg-rakecap').value = spot.rake_cap;
  if (spot.allin_threshold != null) $('cfg-allinthr').value = +spot.allin_threshold;
  if (spot.add_allin != null) $('cfg-addallin').checked = !!spot.add_allin;
  postflopIcm.set(spot.icm || null);
  postflopSide.set(spot);
  if (spot.board) {
    state.board = boardCards(spot.board);
    renderBoardInput(); renderDeckPicker();
  }
  syncSeatNames();
  if (ranges) {
    if (n === 4) await fillFourRanges(spot, from);
    else await putRanges(firstSlot(n), Array.from({ length: n }, (_, i) => spot.ranges?.[i]), { saved: true, from });
    if (setupPlayers === n) selectRangeTab(firstSlot(n));
  }
}

/** Put a spot request (the shape /api/spot takes and /api/status echoes as
 *  `spot_request`) into the SETUP form; with `ranges`, the range grids too, and
 *  `from` is what undo calls the spot there (putRanges).
 *  Used by LOAD (SETUP must describe the loaded solve) and by the last-spot
 *  restore at the bottom of this file. */
async function applySpotToSetup(spot, { ranges = true, from } = {}) {
  $('setup-preflop-preview')?.classList.add('hidden');
  treeWindow.hideNotes();
  if (isMultiway(spot)) {
    setSetupPlayers(spotPlayerCount(spot));
    await fillMultiwayForm(spot, { ranges, from });
    refreshSession();
    return;
  }
  setSetupPlayers(2);
  setPositionFields(spot.positions);
  if (spot.starting_pot != null) $('cfg-pot').value = spot.starting_pot;
  if (spot.effective_stack != null) $('cfg-stack').value = spot.effective_stack;
  if (spot.rake_pct != null) $('cfg-rake').value = spot.rake_pct;
  if (spot.rake_cap != null) $('cfg-rakecap').value = spot.rake_cap;
  if (spot.allin_threshold != null) $('cfg-allinthr').value = allinThresholdPercent(spot.allin_threshold);
  if (spot.add_allin != null) $('cfg-addallin').checked = !!spot.add_allin;
  postflopIcm.set(spot.icm || null);
  postflopSide.set(spot);
  if (spot.board) {
    state.board = boardCards(spot.board);
    renderBoardInput(); renderDeckPicker();
  }
  for (const who of ['oop', 'ip']) {
    (spot[who] || []).forEach((sz, st) => {
      for (const kind of ['bet', 'raise', 'donk']) {
        const input = document.querySelector(
          `#sizes-body input[data-who="${who}"][data-kind="${kind}"][data-street="${st}"]`);
        if (input && sz[kind] !== undefined && sz[kind] !== null) input.value = sz[kind];
      }
    });
  }
  if (ranges) {
    await putRanges(0, [spot.range_oop, spot.range_ip], { saved: true, from });
    selectRangeTab(0);
  }
  refreshSession();
}

// last-built spot from a previous session (the rest of it is restored into
// SETUP at the bottom of this file)
function lastBuilt(n) {
  try {
    const spot = JSON.parse(localStorage.getItem(n === 2 ? 'gtopen-last-spot' : `gtopen-last-spot-${n}`));
    return spotPlayerCount(spot) === n ? spot : null;
  } catch { return null; }
}
const lastSpot = lastBuilt(2);
const lastSpot3 = lastBuilt(3);
const lastSpot4 = lastBuilt(4);

// starting ranges: the last-built spot's when present — a rebuild after a
// reload must solve what the user configured, not the demo — else demo
// defaults so the app is usable immediately
const rangesReady = (async () => {
  // Parse each spot as a unit. A broken range must not leave a mixture of
  // saved and demo hands or prevent another table size from loading.
  const failed = [];
  const restore = (n, texts, saved) => putRanges(firstSlot(n), texts, { saved }).catch(error => failed.push({ n, error }));
  await Promise.all([
    restore(2, lastSpot ? [lastSpot.range_oop, lastSpot.range_ip] : [
      '55-22,A8s-A2s,K9s-K6s,Q9s-Q6s,J9s-J7s,T8s+,97s+,86s+,75s+,64s+,54s,AJo-A8o,KTo-K9o,QTo+,JTo,T9o,98o',
      '22+,A2s+,K6s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo',
    ], !!lastSpot),
    restore(3, lastSpot3 ? Array.from({ length: 3 }, (_, i) => lastSpot3.ranges?.[i]) : THREE_RANGES, !!lastSpot3),
  ]);
  // one message for all of them, because the error bar shows only the last one
  if (failed.length) reportError(failed[0].error, null, `Could not restore the ranges for ${failed.map(f => f.n).sort().join(' and ')} players`);
  if (setupPlayers > 2 && editor.player < THREE_SLOT) selectRangeTab(firstSlot(setupPlayers));
  refreshSession();
})();

// ---------------------------------------------------------------------------
// Board picker
// ---------------------------------------------------------------------------

function renderBoardInput() {
  const el = $('board-input-cards');
  $('setup-street').textContent = state.board.length < 3
    ? `${3 - state.board.length} more to select`
    : `${['Flop', 'Turn', 'River'][state.board.length - 3]} · ${state.board.length} cards`;
  el.innerHTML = '';
  state.board.forEach((cs, k) => {
    const chip = cardChip(cs);
    chip.dataset.tip = 'Click to remove this card from the board.';
    chip.addEventListener('click', () => {
      state.board.splice(k, 1);
      renderBoardInput(); renderDeckPicker();
    });
    el.appendChild(chip);
  });
  for (let k = state.board.length; k < 5; k++) {
    const ph = document.createElement('div');
    ph.className = 'placeholder';
    el.appendChild(ph);
  }
}

function renderDeckPicker() {
  const dead = new Set(setupPlayers === 4 ? fourDeadCards($('cfg-dead').value).match(/../g) : []);
  const el = $('deck-picker');
  el.innerHTML = '';
  // one row per suit (s/h/d/c), one column per rank (A..2)
  for (const s of [3, 2, 1, 0]) {
    for (let r = 12; r >= 0; r--) {
      const cs = RANKS[r] + SUITS[s];
      const b = document.createElement('button');
      b.className = 'pick';
      b.innerHTML = `${RANKS[r]}<span class="suit-${SUITS[s]}">${SUIT_GLYPH[SUITS[s]]}</span>`;
      if (state.board.includes(cs)) b.classList.add('on', `cbg-${SUITS[s]}`);
      else if (dead.has(cs)) {
        b.disabled = true;
        b.classList.add('used');
        b.setAttribute('aria-label', cs + ' is a dead card');
      } else if (state.board.length >= 5) b.classList.add('used');
      b.addEventListener('click', () => {
        const i = state.board.indexOf(cs);
        if (i >= 0) state.board.splice(i, 1);
        else if (state.board.length < 5) state.board.push(cs);
        const at = [...el.children].indexOf(b);
        renderBoardInput(); renderDeckPicker();
        el.children[at].focus({ preventScroll: true }); // drawn anew: the keyboard goes on from this card
      });
      el.appendChild(b);
    }
  }
}
$('cfg-dead').addEventListener('input', renderDeckPicker);
$('cfg-dead').addEventListener('change', e => {
  const cards = fourDeadCards(e.target.value);
  if (/^(?:[2-9TJQKA][cdhs])*$/.test(cards)) e.target.value = (cards.match(/../g) || []).join(' ');
});
state.board = ['K' + 's', '7' + 'h', '2' + 'd'];
renderBoardInput();
renderDeckPicker();

// ---------------------------------------------------------------------------
// Sizes table
// ---------------------------------------------------------------------------

const SIZE_ROWS = [
  ['OOP bet', 'oop', 'bet'], ['OOP raise', 'oop', 'raise'], ['OOP donk', 'oop', 'donk'],
  ['IP bet', 'ip', 'bet'], ['IP raise', 'ip', 'raise'],
  // Multiway seats share a menu, separate for each player count.
  ['Bet', 'all', 'bet'], ['Raise', 'all', 'raise'],
  ['Bet', 'four', 'bet'], ['Raise', 'four', 'raise'],
];
const SIZE_TIPS = {
  'OOP bet': 'Sizes OOP may bet when no one has bet yet this street (e.g. a c-bet after raising, or a lead after a check-through).',
  'OOP raise': 'Sizes OOP may raise when facing a bet: % of pot after a hypothetical call, or a 2.5x multiple.',
  'OOP donk': 'Sizes for leading INTO the previous street&#39;s aggressor (e.g. betting the turn after check-calling the flop).',
  'IP bet': 'Sizes IP may bet when checked to (or betting first after a check-through).',
  'IP raise': 'Sizes IP may raise when facing a bet or donk: % of pot after a call, or a 2.5x multiple.',
  'Bet': 'Sizes any player may bet when no one has bet yet this street.',
  'Raise': 'Sizes any player may raise when facing a bet: % of pot after a call, a 2.5x multiple, a for all-in or e for geometric.',
};
const DEFAULT_SIZES = {
  oop: { bet: ['33', '75', '75'], raise: ['60', '60', '60'], donk: ['', '', ''] },
  ip: { bet: ['33 75', '75', '75'], raise: ['60', '60', '60'], donk: ['', '', ''] },
  all: { bet: ['33', '66', '66'], raise: ['a', 'a', 'a'] },
  four: { bet: ['50', '50', '50'], raise: ['a', 'a', 'a'] },
};

function buildSizesTable() {
  const tbody = $('sizes-body');
  tbody.innerHTML = '';
  for (const [label, who, kind] of SIZE_ROWS) {
    const tr = document.createElement('tr');
    tr.className = who === 'four' ? 'only-4' : who === 'all' ? 'only-3' : 'only-2';
    tr.innerHTML = `<td data-tip="${SIZE_TIPS[label]}" tabindex="0">${label}</td>` + [0, 1, 2].map(st =>
      `<td><input type="text" data-who="${who}" data-kind="${kind}" data-street="${st}"
        aria-label="${['Flop', 'Turn', 'River'][st]} ${label}"
        value="${DEFAULT_SIZES[who][kind][st]}"
        ${kind === 'donk' && st === 0 ? 'disabled placeholder="—"' : ''}></td>`).join('');
    tbody.appendChild(tr);
  }
}
buildSizesTable();
const seatSizing = {
  3: createSeatSizing($('sizes-body'), $('three-seat-sizes'), () => seatNames(3), 3),
  4: createSeatSizing($('sizes-body'), $('four-seat-sizes'), () => seatNames(4), 4),
};
/** The size fields of a request for three or four players. */
const multiwaySizes = () => (setupPlayers === 4 ? { sizes: seatSizing[4].read() } : sizeFields(seatSizing[3].read()));

function collectSizes(who) {
  const out = [];
  for (let st = 0; st < 3; st++) {
    const get = kind => {
      const input = document.querySelector(
        `#sizes-body input[data-who="${who}"][data-kind="${kind}"][data-street="${st}"]`);
      return input && !input.disabled ? input.value.trim() : '';
    };
    out.push({ bet: get('bet'), raise: get('raise'), donk: who === 'oop' ? get('donk') : '' });
  }
  return out;
}

// ---------------------------------------------------------------------------
// Build tree
// ---------------------------------------------------------------------------

// ---- memory / GPU-eligibility readout -------------------------------------
function gpuPlanText(info) {
  if (info.gpu_available === undefined) return ''; // server too old to report it
  // (a Mac whose GPU this spot is too big for says what it would need; with
  // three players a server says that without a GPU too)
  if (!info.gpu_available && (info.hands || !info.gpu_min_mb)) return 'no GPU in use: solves on the CPU';
  const budget = (info.gpu_cap_mb / 1000).toFixed(1);
  if (!info.vram_mb) return `${budget} GB of GPU memory free`;
  if (info.vram_mb <= info.gpu_cap_mb) return `fits the GPU (${budget} GB free)`;
  // a spot too big to fit whole can also run on the GPU a part at a time
  if (info.gpu_min_mb > 0) {
    return info.gpu_min_mb <= info.gpu_cap_mb
      ? `fits the GPU a part at a time (${budget} GB free)`
      : `too big for the GPU (${budget} GB free): solves on the CPU`;
  }
  return `may not fit the GPU (${budget} GB free): checked when the solve starts`;
}
function memSummary(info) {
  const mb = info.arena_mb + (info.tree_mb || 0);
  const ram = mb < 5 ? 'RAM under 0.01 GB' : `RAM about ${(mb / 1000).toFixed(2)} GB`;
  const vram = info.vram_mb ? ` · GPU memory up to about ${(info.vram_mb / 1000).toFixed(2)} GB` : '';
  const plan = gpuPlanText(info);
  return `${ram}${vram}${plan ? ' · ' + plan : ''}`;
}
// live compute indicator from a poll status. Only asserts GPU/CPU once a solve
// has actually started this session; until then the estimate line carries the plan.
function computeText(st) {
  if (!st.tree) return '';
  if (st.tree.hands?.length === 4) return fourComputeText(st);
  if (st.gpu) return st.state === 'running' ? '⚡ computing on GPU' : '⚡ solved on GPU';
  if (st.gpu_note) return `△ ${st.gpu_note}`;
  if (st.state === 'running') return gpuStarting(st) ? 'starting GPU…' : 'computing on CPU';
  return ''; // built/loaded, not solved: the estimate line already covers it
}
/** A solve before its first round that the GPU may take: nobody can say yet
 *  where it runs. Four players have their engine before they start, and so have
 *  three with "Solve on CPU" (`cpu`). */
function gpuStarting(st) {
  return st.state === 'running' && !st.gpu && !st.cpu && !st.gpu_note && !!st.tree?.gpu_available &&
    st.tree.hands?.length !== 4 && !(st.iters_per_sec > 0);
}

/** The detail line under the Run controls: decision points, hands, memory
 *  and the engine note (the strip owns board/nodes/iter/exploit). */
function detailLine(info, st) {
  const compute = computeText(st);
  if (info.hands?.length === 4) return [fourTreeText(info), compute].filter(Boolean).join(' · ');
  const hands = info.hands ? info.hands.join('/') : `${info.hands_oop}/${info.hands_ip}`;
  const lines = info.script_lines ? 'some bets were set by a script: SETUP does not show them, a rebuild leaves them out · ' : '';
  return `${info.action_nodes.toLocaleString()} decisions · hands ${hands} · ${lines}` +
    `${memSummary(info)}${compute ? ` · ${compute}` : ''}`;
}

/** SETUP's bet sizing for two players, as a SpotRequest has it. */
function betSizing() {
  return {
    allin_threshold: allinThresholdRequest(+$('cfg-allinthr').value),
    add_allin: $('cfg-addallin').checked,
    max_raises: 10,
    oop: collectSizes('oop'),
    ip: collectSizes('ip'),
  };
}

/** The SETUP page's current spot as a SpotRequest (shared by BUILD and
 *  flop reports). Returns null when the config is incomplete. Quiet skips the
 *  error surface (used by live drift checks). */
function currentSpotRequest({ quiet = false } = {}) {
  if (state.board.length < 3) return null;
  let icm;
  try { icm = postflopIcm.request(); } catch (e) {
    if (!quiet) reportError(e);
    return null;
  }
  const sideGame = setupPlayers === 4 ? {} : postflopSide.request();
  if (setupPlayers > 2) {
    return {
      board: state.board.join(''),
      ...(setupPlayers === 4 ? {
        dead: fourDeadCards($('cfg-dead').value),
        algorithm: $('run-four-algo').value,
      } : {}),
      ranges: Array.from({ length: setupPlayers }, (_, i) => rangeFor(i)),
      starting_pot: +$('cfg-pot').value,
      stacks: stacks(),
      ...multiwaySizes(),
      rake_pct: +$('cfg-rake').value,
      rake_cap: +$('cfg-rakecap').value,
      max_raises: +seatField('maxraises').value,
      allin_threshold: +$('cfg-allinthr').value,
      add_allin: $('cfg-addallin').checked,
      seats: seatNames(),
      ...(icm ? { icm } : {}),
      ...sideGame,
    };
  }
  const request = {
    board: state.board.join(''),
    range_oop: editor.textFor(0),
    range_ip: editor.textFor(1),
    starting_pot: +$('cfg-pot').value,
    effective_stack: +$('cfg-stack').value,
    rake_pct: +$('cfg-rake').value,
    rake_cap: +$('cfg-rakecap').value,
    ...betSizing(),
    ...(icm ? { icm } : {}),
    ...sideGame,
    // labels only (not part of the fingerprint below): BB, BTN, …
    ...(serverKeepsPositions && positionNames() ? { positions: positionNames() } : {}),
  };
  // SETUP has no raise cap for two players. A spot that solve-cli saved can
  // have another one: keep it for as long as nothing else was edited.
  const cap = state.built && !isThreeWay(state.builtSpot) ? state.builtSpot?.max_raises : null;
  if (cap != null && cap !== request.max_raises) {
    const held = { ...request, max_raises: cap };
    if (spotFingerprint(held) === state.builtFingerprint) return held;
  }
  return request;
}

/** Canonical fingerprint of a SpotRequest: fixed field order + normalized
 *  values, so the client's own request object and the server's /api/status
 *  echo of it compare equal regardless of JSON key order or f64 round-trip
 *  noise. SOLVE compares SETUP's fingerprint against the built tree's to
 *  catch edits that would otherwise silently solve a stale spot. */
function spotFingerprint(req) {
  if (!req) return null;
  const num = x => Math.round(+x * 1e6) / 1e6; // absorb float round-trips
  const sizes = a => (a || []).map(s =>
    [(s.bet || '').trim(), (s.raise || '').trim(), (s.donk || '').trim()]);
  const board = boardCards(req.board).join('');
  if (isMultiway(req)) {
    return JSON.stringify([
      req.ranges.length, board, req.dead || '', req.ranges,
      num(req.starting_pot), (req.stacks || []).map(num),
      num(req.rake_pct || 0), num(req.rake_cap || 0),
      num(req.allin_threshold), !!req.add_allin, +req.max_raises,
      seatMenus(req).map(sizes),
      cleanSeats(req.seats, req.ranges.length),
      icmFingerprint(req.icm), sideFingerprint(req),
    ]);
  }
  // The tree has no lead on the flop and none for IP. SETUP has no field for
  // them, so a request that names sizes there is still what SETUP shows.
  const leads = (rows, some) => rows.map(([bet, raise, donk], st) => [bet, raise, some && st ? donk : '']);
  return JSON.stringify([
    board, req.range_oop, req.range_ip,
    num(req.starting_pot), num(req.effective_stack),
    num(req.rake_pct), num(req.rake_cap),
    num(allinThresholdPercent(req.allin_threshold)),
    !!req.add_allin, +req.max_raises,
    leads(sizes(req.oop), true), leads(sizes(req.ip), false),
    icmFingerprint(req.icm), sideFingerprint(req),
  ]);
}

// ---------------------------------------------------------------------------
// Session strip + SETUP drift + one error surface
// ---------------------------------------------------------------------------

/** The last failed action, shown in the persistent error bar with a retry. */
let lastFailure = null;

function reportError(e, retry = null, prefix = '') {
  const err = normalizeError(e);
  lastFailure = { message: prefix ? `${prefix} · ${err.message}` : err.message, retry };
  $('error-text').textContent = lastFailure.message;
  $('error-retry').classList.toggle('hidden', !retry);
  $('error-bar').classList.remove('hidden');
}

function clearError() {
  lastFailure = null;
  $('error-bar').classList.add('hidden');
}

$('error-dismiss').addEventListener('click', clearError);
$('error-retry').addEventListener('click', () => {
  const failure = lastFailure;
  if (!failure?.retry) return;
  clearError();
  try {
    const out = failure.retry();
    if (out && typeof out.catch === 'function') out.catch(err => reportError(err, failure.retry));
  } catch (err) {
    reportError(err, failure.retry);
  }
});

const estimateFour = watchFourEstimate(api.estimateFour, (text, blocked) => {
  const box = $('four-estimate');
  box.textContent = text;
  box.classList.toggle('over', blocked);
  state.fourBlocked = blocked;
  syncSolveActions();
});

/** A four-player spot was too big for the memory that was free: look again
 *  when the user comes back, maybe after closing something. */
function recheckFour() {
  if (setupPlayers === 4 && state.fourBlocked) refreshSession();
}
window.addEventListener('focus', recheckFour);

let setupTimer = null;
/** Recompute drift after an edit (debounced: range text is serialized). */
function scheduleSessionRefresh() {
  clearTimeout(setupTimer);
  setupTimer = setTimeout(refreshSession, 150);
}

/** Recompute the strip, the run-state line and the action labels from the
 *  live SETUP + last /api/status. Cheap enough to run on every poll. */
function refreshSession() {
  const cfg = currentSpotRequest({ quiet: true });
  const sig = spotFingerprint(cfg);
  estimateFour(setupPlayers === 4, cfg);
  state.drift = !!(state.built && state.builtFingerprint && sig !== state.builtFingerprint);
  renderStrip();
  syncRunState();
  syncSolveActions();
  state.onSessionRefresh?.(); // Browse's list of locks names the solve button
}

// The strip describes the LOADED spot; while SETUP drifts it keeps showing
// what the tree actually solved, and the state pill says they disagree.
function stripSource() {
  if (state.built && state.builtSpot) return state.builtSpot;
  return currentSpotRequest({ quiet: true }) || {
    board: state.board.join(''),
    starting_pot: +$('cfg-pot').value,
    rake_pct: +$('cfg-rake').value,
    rake_cap: +$('cfg-rakecap').value,
    ...(setupPlayers > 2 ? {
      ranges: Array(setupPlayers).fill(''),
      stacks: stacks(),
      ...multiwaySizes(),
      max_raises: +seatField('maxraises').value,
      seats: seatNames(),
    } : {
      effective_stack: +$('cfg-stack').value,
      oop: collectSizes('oop'),
      ip: collectSizes('ip'),
    }),
  };
}

/** "33/75" or "33/75·75·75": streets separated by ·, sizes by /. */
function sizeSeq(rows, kind) {
  const streets = (rows || []).map(r => (r?.[kind] || '').trim().replace(/\s+/g, '/'));
  const present = streets.filter(Boolean);
  if (!present.length) return '';
  if (present.length === 3 && present.every(s => s === present[0])) return present[0];
  return streets.map(s => s || '—').join('·');
}

function sizeSummary(spot) {
  if (isMultiway(spot)) {
    const separate = menusDiffer(spot);
    const [menu] = seatMenus(spot);
    const bets = !separate && sizeSeq(menu, 'bet');
    const raises = !separate && sizeSeq(menu, 'raise');
    const n = +spot.max_raises;
    return [separate && 'sizes by seat', bets && `bet ${bets}`, raises && `raise ${raises}`,
      Number.isFinite(n) && `max ${n} raise${n === 1 ? '' : 's'}`].filter(Boolean).join(' · ');
  }
  const parts = [];
  for (const who of ['oop', 'ip']) {
    const rows = spot[who] || [];
    const bits = [];
    const bets = sizeSeq(rows, 'bet');
    const raises = sizeSeq(rows, 'raise');
    const donks = who === 'oop' ? sizeSeq(rows, 'donk') : '';
    if (bets) bits.push(`b ${bets}`);
    if (raises) bits.push(`r ${raises}`);
    if (donks) bits.push(`d ${donks}`);
    if (bits.length) parts.push(`${who.toUpperCase()} ${bits.join(' ')}`);
  }
  return parts.join(' · ');
}

function renderStripBoard(board) {
  const el = $('ss-board');
  el.replaceChildren();
  const cards = boardCards(board);
  if (!cards.length) {
    el.textContent = 'no board';
    return;
  }
  for (const cs of cards) {
    const span = document.createElement('span');
    span.className = `ss-card suit-${cs[1]}`;
    span.textContent = cs[0] + SUIT_GLYPH[cs[1]];
    el.append(span);
  }
}

function renderStrip() {
  const spot = stripSource();
  renderStripBoard(spot.board);
  const multi = Array.isArray(spot.ranges);
  // two players as Browse names them; SETUP's own names are those of the next spot, once it has changed
  $('ss-pos').textContent = multi ? cleanSeats(spot.seats, spot.ranges.length).join(' · ')
    : sidesText(state.built && state.builtSpot ? browser.positions : positionNames());
  const amount = x => Number.isFinite(+x) ? +x : '—';
  const stacks = spot.stacks || [];
  const money = [`pot ${amount(spot.starting_pot)}`, !multi
    ? `stack ${amount(spot.effective_stack)}`
    : stacks.every(x => x === stacks[0]) ? `stacks ${amount(stacks[0])}`
      : `stacks ${stacks.map(amount).join(' / ')}`];
  if (+spot.rake_pct > 0) {
    money.push(`rake ${+spot.rake_pct}%${+spot.rake_cap > 0 ? ` cap ${+spot.rake_cap}` : ''}`);
  }
  if (extraLabel(spot)) money.push(extraLabel(spot));
  if (spot.dead) money.push(`dead ${spot.dead}`);
  $('ss-money').textContent = money.join(' · ');
  $('ss-sizes').textContent = sizeSummary(spot);

  const info = stripStateInfo();
  const btn = $('ss-state');
  // write only on change: a poll tick that repeats the same state must not
  // churn the DOM (and must not re-announce)
  if (btn.textContent !== info.text) btn.textContent = info.text;
  btn.dataset.tone = info.tone;
  const label = `Loaded spot: ${info.text}. Go to the control that sets it.`;
  if (btn.getAttribute('aria-label') !== label) btn.setAttribute('aria-label', label);
  // The live region carries the phase, not the numbers: while solving, the
  // iteration count changes every second and would be read out forever.
  if (info.phase !== stripPhase) {
    stripPhase = info.phase;
    const live = $('ss-live');
    if (live) live.textContent = STRIP_SAY[info.phase] || info.text;
  }
}

/** " · 1.32%", the accuracy as it follows the round count, or nothing before
 *  the first check. A solve that ended without a last check (STOP on a game too
 *  slow for one) says which round the number is from. */
function accuracyText(st) {
  if (!(st?.exploit_pct > 0 || st?.history?.length)) return '';
  const at = st.history?.at(-1)?.iteration;
  if (st.partial_round && at === st.iteration) {
    return ` · ${st.exploit_pct.toFixed(2)}% before ${st.error ? 'the error' : 'STOP'}`;
  }
  const earlier = st.state !== 'running' && at != null && at !== st.iteration;
  return ` · ${st.exploit_pct.toFixed(2)}%${earlier ? ` at iter ${at.toLocaleString()}` : ''}`;
}

/** " · about 5 min left" (on one line), or nothing while nobody can say. */
function andLeft(st) {
  const left = solveLeft(st, state.stopping);
  return left && ` · ${left.replaceAll(' ', '\u00a0')}`;
}

function engineToken(st) {
  if (!st?.tree) return '';
  if (st.gpu) return 'GPU · ';
  if (gpuStarting(st)) return ''; // the line under SOLVE says "starting GPU…"
  if (st.state === 'running' || st.gpu_note || (st.tree.hands?.length === 4 && st.solves)) return 'CPU · ';
  return '';
}

/** The strip's state: what to show, its tone, where clicking it should go
 *  (`target`: 'setup' = BUILD TREE, 'solve' = the SOLVE button; both are on
 *  the Setup/Solve Postflop page), and the phase to announce. `phase` changes only on a real state change, so the
 *  live region does not read the iteration count on every poll. */
function stripStateInfo() {
  const st = state.status;
  if (st?.refining) return { text: state.stopping ? 'stopping' : 'solving further', tone: 'live', target: 'browse', phase: 'refining' };
  if (state.building) return { text: 'building…', tone: 'warn', target: 'setup', phase: 'building' };
  if (state.drift) return { text: 'SETUP changed', tone: 'warn', target: 'setup', phase: 'drift' };
  if (!state.built) return { text: 'not built', tone: '', target: 'setup', phase: 'unbuilt' };
  const iter = st?.iteration || 0;
  const pct = accuracyText(st);
  const fits = st?.fits?.length ? ` · fitting ${st.fits.length}` : '';
  if (st?.state === 'running') {
    if (state.stopping) return { text: `stopping · iter ${iter.toLocaleString()}${pct}`, tone: 'live', target: 'solve', phase: 'stopping' };
    return { text: `${engineToken(st)}iter ${iter.toLocaleString()}${pct}${andLeft(st)}`, tone: 'live', target: 'solve', phase: 'running' };
  }
  if (iter > 0) {
    const word = st?.state === 'stopped' ? 'stopped' : 'solved';
    return {
      text: `${engineToken(st)}${word} · iter ${iter.toLocaleString()}${pct}${fits}`,
      tone: 'ok', target: 'solve', phase: `solve-${word}`,
    };
  }
  return {
    text: st?.tree?.nodes
      ? `${engineToken(st)}built ${st.tree.nodes.toLocaleString()} nodes`
      : `${engineToken(st)}built`,
    tone: 'ok',
    target: 'setup',
    phase: 'built',
  };
}

/** What the live region says for a phase: one short phrase, never the numbers. */
const STRIP_SAY = {
  refining: 'solving further in Browse',
  building: 'building the tree',
  drift: 'SETUP changed — the tree no longer matches it',
  unbuilt: 'no tree built',
  running: 'solving',
  stopping: 'stopping the solve',
  'solve-solved': 'solve finished',
  'solve-stopped': 'solve stopped',
  built: 'tree built',
};
let stripPhase = null;

/** What the run line's tooltip says in each state: the explanation that used
 *  to be a notice box across the top of the page. */
const RUN_TIPS = {
  building: 'Building the tree from the setup on this page.',
  loading: 'The save is being opened. It takes the place of what is open now.',
  drift: 'The setup on this page no longer matches the tree that was built. BUILD TREE or SOLVE builds it again from what is on the page now.',
  unbuilt: 'No tree yet. SOLVE builds one from the setup on this page, then solves it.',
  running: 'The solve is running. The % compares what a perfect opponent could still gain with the starting pot in chips. The time left is a guess from how the solve has gone so far.',
  ended: 'How the last solve ended. The % compares what a perfect opponent could still gain with the starting pot in chips.',
  built: 'The tree is built. Press SOLVE to solve it.',
};

/** One short line under BUILD TREE / SOLVE / STOP: what state the tree is in,
 *  or how far the run got. Same numbers as the strip, local to the controls
 *  that use them. */
function syncRunState() {
  const st = state.status;
  const running = st?.state === 'running';
  const el = $('run-state');
  let text = '', tone = '', tip = '';
  if (state.building) { text = 'building…'; tone = 'warn'; tip = RUN_TIPS.building; }
  else if (state.loading) { text = 'opening the save…'; tone = 'warn'; tip = RUN_TIPS.loading; }
  else if (st?.refining) {
    text = state.stopping ? 'stopping' : 'solving further in Browse';
    tone = 'live'; tip = 'One line is solved further. Browse shows how far it is, under the actions. All play before that line stays as it is.';
  }
  else if (state.drift) { text = 'SETUP changed'; tone = 'warn'; tip = RUN_TIPS.drift; }
  else if (!state.built) { text = 'not built'; tone = 'warn'; tip = RUN_TIPS.unbuilt; }
  else if (running) {
    const pct = accuracyText(st);
    text = `${state.stopping ? 'stopping · ' : engineToken(st)}iter ${st.iteration.toLocaleString()}${pct}${andLeft(st)}`;
    tone = 'live'; tip = RUN_TIPS.running;
  } else if ((st?.iteration || 0) > 0) {
    const pct = accuracyText(st);
    const fits = st.fits?.length
      ? ` · fitting ${st.fits.length} (off ${(Math.max(...st.fits.map(f => f.max_error)) * 100).toFixed(1)} pts)`
      : '';
    text = `${engineToken(st)}${st.state} · iter ${st.iteration.toLocaleString()}${pct}${fits}`;
    tone = 'ok'; tip = RUN_TIPS.ended;
  } else {
    text = 'built · not solved'; tip = RUN_TIPS.built;
  }
  // write only on change: this runs on every poll
  if (el.textContent !== text) el.textContent = text;
  el.dataset.tone = tone;
  if (el.dataset.tip !== tip) el.dataset.tip = tip;
  // a changed setup marks the button that rebuilds, instead of a notice box
  $('btn-build').classList.toggle('due', state.drift && !state.building);
  // Browse is the next step as soon as there is a tree (it is browsable mid-solve)
  $('btn-browse').classList.toggle('hidden', !state.built || state.building);
}

/** SOLVE/RE-SOLVE/REBUILD & SOLVE, and the controls that only apply mid-run. */
function syncSolveActions() {
  const st = state.status;
  const running = st?.state === 'running' || !!st?.refining;
  const done = !!st && st.iteration > 0 && (st.state === 'done' || st.state === 'stopped');
  const blocked = setupPlayers === 4 && state.fourBlocked;
  // a save that is being opened takes the place of what is open, as a build
  // does: neither starts while the other is at work
  const busy = !!(state.building || state.loading);
  $('btn-build').disabled = !!(busy || blocked);
  $('btn-load').disabled = busy;
  const label = state.drift ? 'REBUILD & SOLVE' : done ? 'RE-SOLVE' : 'SOLVE';
  for (const id of ['btn-solve', 'btn-solve-top']) {
    // while the tree builds the button keeps the word that was pressed and
    // is dimmed: the status still describes the tree being replaced, so the
    // label would flip to RE-SOLVE for the length of the build
    if (!state.building && $(id).textContent !== label) $(id).textContent = label;
    $(id).disabled = !!(busy || (blocked && (!state.built || state.drift)));
  }
  $('solve-controls').classList.toggle('hidden', !state.built);
  // SOLVE and STOP share one place, in the header and on the page (as in the
  // Preflop Lab): STOP takes it while a solve runs
  for (const id of ['btn-solve', 'btn-solve-top']) $(id).classList.toggle('hidden', running);
  for (const id of ['btn-stop', 'btn-stop-top']) $(id).classList.toggle('hidden', !running);
  // STOP answers at once: both buttons say "stopping" from the click until
  // the solve has ended (it finishes its iteration and measures one last time)
  const stopping = running && state.stopping;
  for (const id of ['btn-stop', 'btn-stop-top']) {
    $(id).disabled = !running || stopping;
    $(id).classList.toggle('busy', stopping);
    const word = stopping ? 'STOPPING\u2026' : 'STOP';
    if ($(id).textContent !== word) $(id).textContent = word;
  }
}

// Clicking the state goes to the control that owns it, on the Postflop Setup
// & Solve page: BUILD TREE for built/not-built/SETUP-changed, SOLVE for a run.
$('ss-state').addEventListener('click', () => {
  const info = stripStateInfo();
  if (info.target === 'browse') { showTab('browse'); return; }
  showTab('setup');
  const btn = info.target === 'solve' ? $('btn-solve') : $('btn-build');
  $('panel-solve').scrollIntoView({ block: 'nearest' });
  // STOP takes SOLVE's place while a run is on
  (btn.classList.contains('hidden') ? $('btn-stop') : btn).focus({ preventScroll: true });
});
$('btn-browse').addEventListener('click', () => showTab('browse'));

// SETUP is the source of truth: any edit re-checks drift. Range painting only
// commits on mouseup, so that is the event the matrix can be watched through.
for (const ev of ['input', 'change', 'click']) {
  $('view-setup').addEventListener(ev, scheduleSessionRefresh);
}
window.addEventListener('mouseup', scheduleSessionRefresh);

/** Build the tree from SETUP. Resolves true when the build landed — shared by
 *  the BUILD TREE button, SOLVE's auto-rebuild on a changed SETUP, and the
 *  reports' OPEN IN BROWSE build-then-solve. */
/** `sure`: do not ask before discarding what is open (the caller's earlier
 *  build asked). `quiet`: a build the server refuses returns null and shows
 *  no error (the caller has another spot to try), and no toast on success.
 *  `solving`: a solve follows, and the caller reads Browse once it has started
 *  (the solve would wait for that read, which can take as long as a round). */
async function buildTree({ quiet = false, sure = false, solving = false } = {}) {
  if (state.building || state.loading) return false;
  await positionsReady; // whether the request may carry the position names
  const cfg = currentSpotRequest();
  if (!cfg) {
    if (state.board.length < 3) reportError(new Error('pick at least a 3-card flop'));
    return false;
  }
  const multi = Array.isArray(cfg.ranges);
  if (multi) {
    const empty = cfg.ranges.findIndex(r => !r);
    if (empty >= 0) { reportError(new Error(`${cfg.seats[empty]} range is empty`)); return false; }
    if (cfg.seat_sizes && await serverLevel < SEAT_SIZES_LEVEL) { reportError(new Error(SEAT_SIZES_OLD)); return false; }
  } else {
    if (!cfg.range_oop) { reportError(new Error('OOP range is empty')); return false; }
    if (!cfg.range_ip) { reportError(new Error('IP range is empty')); return false; }
  }
  // a running solve is destroyed by the session swap (the server stops it
  // once the new spot validates) — never do that unprompted
  // a new tree throws the node locks away (a save made after them keeps a
  // copy), so every discard question names them. Editing a field never
  // raises a modal on its own (the run line carries it).
  if (!sure && state.saved) await refreshSaves(); // is it still there?
  const locks = state.built && !sure ? await api.locks().catch(() => null) : [];
  const lockNote = locks === null
    ? ' Node locks could not be checked and will be discarded if any exist.'
    : locks.length
      ? ` It also throws away your ${locks.length} locked decision${locks.length > 1 ? 's' : ''}.` : '';
  if (!sure && state.running &&
      !confirm(`A solve is RUNNING. Building a new tree stops and discards it.${lockNote} Continue?`)) {
    return false;
  }
  if (!sure && state.solved && !state.saved &&
      !confirm(`The current solve has not been saved. Building a new tree discards it.${lockNote} Continue?`)) {
    return false;
  }
  if (!sure && (locks === null || locks.length) && !state.running && !(state.solved && !state.saved) && !confirm(
    locks === null
      ? 'Could not check whether the current spot has node locks — building a new tree discards any locks on it. Continue?'
      : `Building a new tree throws away your ${locks.length} locked decision${locks.length > 1 ? 's' : ''}. Continue?`)) {
    return false;
  }
  $('btn-build').disabled = true;
  $('btn-build').textContent = 'BUILDING…';
  // the server validates the new spot BEFORE swapping sessions, so the old
  // tree (and any solve on it) survives until the build actually lands. Reset
  // the client's claims optimistically for the in-flight build, but keep the
  // old values to restore if the build is refused.
  const prevBuilt = state.built;
  const prevSolved = state.solved;
  const prevBuiltSpot = state.builtSpot;
  const prevFingerprint = state.builtFingerprint;
  state.building = true;
  state.built = false;
  state.solved = false;
  refreshSession();
  try {
    const info = await api.buildSpot(cfg);
    clearError();
    state.treeInfo = info;
    state.built = true;
    state.running = false; // the server reset its session to "ready"
    state.builtFingerprint = spotFingerprint(cfg); // what the tree now solves
    state.builtSpot = cfg;
    const players = spotPlayerCount(cfg);
    editor.settle(firstSlot(players), players); // only the ranges used by this tree
    browser.reset(); // new tree: drop any stale browse line
    // Preflop context for Browse (position labels + ribbon prefix) comes from
    // the last Preflop Lab export — but only while SETUP still matches it. A
    // build with edited ranges/pot/stack is a different spot: drop the stale
    // lab context (ribbon, villain profiles) for good. The position names
    // are SETUP's own fields now, so they stay until they are changed there.
    if (state.pendingPreflop && preflopKey() !== state.pendingPreflopKey) {
      state.pendingPreflop = null;
      state.pendingPreflopKey = null;
    }
    browser.seats = multi ? cfg.seats.slice() : null;
    browser.setPositions(multi ? null : positionNames());
    // (With no export on the page, e.g. after a refresh, the status poll
    // below looks the spot up among the exports this browser kept.)
    browser.preflop = state.pendingPreflop ? labBrowseContext(state.pendingPreflop) : null;
    labCheckedFor = null;
    try { localStorage.setItem(multi ? `gtopen-last-spot-${cfg.ranges.length}` : 'gtopen-last-spot', JSON.stringify(cfg)); } catch { /* storage full: the tree is built all the same */ }
    // the server reset its status to "ready" (iteration 0, no history): resync
    // the pill, strip, readouts, chart and header solve bar — after a finished
    // solve nothing polls any more, so they kept describing the previous solve
    state.building = false;
    refreshSession();
    updateIps({ state: 'ready' }); // not left to the status: SOLVE can start before it is back, and it is dropped then
    pollStatus();
    // an open Browse page still shows a decision of the tree that is gone
    if (!solving && $('view-browse').classList.contains('active')) browser.refresh();
    if (!quiet) toast('tree built');
    // building used to jump to the Solve tab; SOLVE is now on this page, so
    // only make sure it is in view (and leave Browse or Reports alone)
    if ($('view-setup').classList.contains('active')) {
      $('panel-solve').scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    }
    return true;
  } catch (e) {
    // validate-then-swap on the server: a refused build leaves the previous
    // session — tree, and any completed solve — fully intact. Restore the
    // client's claims to match. Restoring `solved` BEFORE pollStatus is what
    // keeps the completion branch there from mistaking the surviving done
    // session for a fresh solve and toasting 'solve done' over this failure
    // (plus a needless Browse refresh) — that toast must fire only when a run
    // actually finishes.
    state.built = prevBuilt;
    state.solved = prevSolved;
    state.builtSpot = prevBuiltSpot;
    state.builtFingerprint = prevFingerprint;
    state.building = false;
    if (!quiet) reportError(e, buildTree);
    refreshSession();
    pollStatus(); // resync pill + header solve bar with the surviving session
    return quiet ? null : false;
  } finally {
    $('btn-build').disabled = !!state.fourBlocked;
    $('btn-build').textContent = 'BUILD TREE';
    state.building = false;
  }
}
$('btn-build').addEventListener('click', () => { buildTree(); });

// ---------------------------------------------------------------------------
// Solve (step 05 of the Setup/Solve Postflop page)
// ---------------------------------------------------------------------------

/** SOLVE: rebuild first when SETUP no longer describes the tree, then run.
 *  buildTree carries the only discard confirms (running/unsaved/locks); an
 *  edited field alone never raises a modal — the run line shows it. */
async function startSolve() {
  if (state.running || state.building || state.loading) return;
  // SETUP is the source of truth: board clicks and range/stakes/size edits
  // touch no build state, so after build-A-then-edit-to-B a bare solve would
  // silently study A while the UI shows B. Mirror the Preflop Lab: when the
  // SETUP fingerprint no longer matches the built tree (or nothing is built),
  // SOLVE rebuilds first — buildTree carries the discard confirms — and a
  // refused or failed build aborts the solve.
  const cur = currentSpotRequest({ quiet: true });
  const rebuild = !state.built || !cur || spotFingerprint(cur) !== state.builtFingerprint;
  if (rebuild && !await buildTree({ solving: true })) return;
  try {
    const engine = $(spotPlayers() === 4 ? 'run-four-engine' : 'run-engine');
    await api.solve({
      max_iterations: +$('run-iters').value,
      target_exploit_pct: +$('run-target').value,
      engine: engine && !engine.disabled ? engine.value : undefined,
      algorithm: $(spotPlayers() === 4 ? 'run-four-algo' : 'run-algo').value,
    });
    clearError();
    solveErrorShown = '';
    // a fresh run: completion (toast + Browse refresh below) keys on this
    // transition, and the new strategies aren't on disk yet
    state.solved = false;
    state.saved = false;
    toast('solving…');
    solveTarget = +$('run-target').value;
    browseOpener = { target: solveTarget };
    lastTouch = 0; // the press on SOLVE is not somebody busy with the page
    startPolling();
  } catch (e) {
    reportError(e, startSolve);
  }
  // SOLVE in the top bar, with Browse open: that is a decision of the tree that is gone
  if (rebuild && $('view-browse').classList.contains('active')) browser.refresh();
}
$('btn-solve').addEventListener('click', startSolve);

$('btn-stop').addEventListener('click', async () => {
  if (state.stopping) return;
  state.stopping = true;
  refreshSession(); // the buttons and the status lines say "stopping" at once
  $('status-text').textContent = $('status-text').textContent.replace(/^(running|solving further)/, 'stopping');
  // the request returns when the solve has ended, so show that end right away
  try { await api.stop(); } catch (e) { state.stopping = false; reportError(e, () => api.stop()); }
  pollStatus();
});

// Header solve controls — solve/stop/monitor from any screen, so Browse is the
// operational home and re-solving (e.g. after a node lock) never needs a tab switch.
$('btn-solve-top').addEventListener('click', startSolve);
$('btn-stop-top').addEventListener('click', () => $('btn-stop').click());
let firstPoll = true;
/** The last solve error put in the error bar (a three-player solve that
 *  could not run says so in its status). */
let solveErrorShown = '';
/** The aim of the solve started on this page (% of the pot); after a refresh
 *  of the page nobody knows it, and the line in Browse leaves it out. */
let solveTarget = null;

// iterations/sec from successive status polls (client-side delta, so it
// survives resumed solves where iteration is cumulative but elapsed resets);
// lightly smoothed to keep the readout steady.
let ipsPrev = null, ipsEma = null;

// Browse opens by itself once per solve started here, when the solve is close
// enough to read (live_solve.js): never from another tab, never off somebody
// who is using this one.
let browseOpener = null; // { target } until it has opened, or need not
let lastTouch = 0, pointerDown = false;
for (const ev of ['pointerdown', 'pointerup', 'pointercancel', 'keydown', 'input', 'wheel', 'touchmove']) {
  window.addEventListener(ev, () => {
    lastTouch = Date.now();
    if (ev.startsWith('pointer')) pointerDown = ev === 'pointerdown';
  }, { capture: true, passive: true });
}
function busyOnSetup() {
  return pointerDown || Date.now() - lastTouch < HANDS_OFF || state.drift || state.building ||
    !!document.querySelector('dialog[open]') || // the window for another solver's tree
    /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || '');
}
function maybeOpenBrowse(st) {
  if (!browseOpener) return;
  const tab = document.querySelector('.tab.active')?.dataset.tab;
  const what = openBrowse({ st, target: browseOpener.target, tab, busy: busyOnSetup() });
  if (what === 'wait') return;
  browseOpener = null;
  if (what !== 'open') return;
  showTab('browse');
  window.scrollTo(0, 0); // SOLVE is far down the page on a phone
  if (st.state === 'running') toast('close enough to browse \u2014 the solve goes on');
}

function updateIps(st) {
  const el = $('ips-now');
  if (!el) return;
  const text = rate => (rate >= 10 ? rate.toFixed(0) : rate.toFixed(1));
  if (st.state !== 'running') {
    ipsPrev = null; ipsEma = null;
    // a tree that has not been solved (just built or loaded) has no speed, so
    // do not leave the old one up
    if (!st.iteration || !(st.elapsed_secs > 0)) el.textContent = '—';
    // the server's own count over the solve: a river is done before the page
    // has looked twice, and a page that was opened later has not looked at all
    else if (st.iters_per_sec > 0) el.textContent = text(st.iters_per_sec);
    return;
  }
  const now = performance.now();
  if (ipsPrev && st.iteration > ipsPrev.iter) {
    const inst = (st.iteration - ipsPrev.iter) / ((now - ipsPrev.t) / 1000);
    ipsEma = ipsEma == null ? inst : 0.7 * ipsEma + 0.3 * inst;
    el.textContent = text(ipsEma);
  }
  if (!ipsPrev || st.iteration !== ipsPrev.iter) ipsPrev = { iter: st.iteration, t: now };
}

// What a running My Hands check says in the top bar ('' when none runs).
let handsBusy = () => '';
// A status read sent before a solve starts (after BUILD, a lock edit, STOP
// or the page-load poll) can come back after the solve's startPolling(). It
// still describes the old session, so it must not mark the new run done or
// stop its polling. Each startPolling() opens a new generation, and replies
// from an older one are dropped. The next read is scheduled only after the
// last one came back, so at most one is in flight.
let statusPollEpoch = 0;
function stopPolling(epoch) {
  if (epoch !== statusPollEpoch) return;
  if (state.polling !== null) clearTimeout(state.polling);
  state.polling = null;
  statusPollEpoch++;
}
function startPolling() {
  if (state.polling !== null) clearTimeout(state.polling);
  const epoch = ++statusPollEpoch;
  const tick = async () => {
    // finally: a read whose handling threw must not end the chain (with
    // setInterval the next read came anyway)
    try { await pollStatus(epoch); } finally {
      if (epoch === statusPollEpoch && state.polling !== null) {
        state.polling = setTimeout(tick, 1000);
      }
    }
  };
  state.polling = setTimeout(tick, 0);
}

async function pollStatus(epoch = statusPollEpoch) {
  let st;
  try { st = await api.status(); } catch { return; }
  if (epoch !== statusPollEpoch) return;
  state.status = st;
  const busy = st.state === 'running' || !!st.refining;
  if (!busy) state.stopping = false;
  const pill = $('status-pill');
  pill.className = '';
  if (busy) pill.classList.add('running');
  else if (st.state === 'done') pill.classList.add('done');
  else if (st.state === 'ready') pill.classList.add('ready');
  $('status-text').textContent = (state.stopping ? 'stopping' : st.refining ? 'solving further' : st.state) + (st.state === 'running' ? ` · iter ${st.iteration}` : '');
  // a My Hands check works the solver too (it solves each hand's flop): say
  // so here, on every tab, with the way to its progress and its STOP
  const hands = busy ? '' : handsBusy();
  pill.classList.toggle('hands', !!hands);
  if (hands) {
    pill.classList.add('running');
    $('status-text').textContent = hands;
    pill.dataset.tip = 'My Hands is checking your hands: each flop you played is solved on its own, which keeps the GPU busy. Click to see how far it is, or to stop it.';
  } else {
    // (the line itself has no room for it on a small window)
    const left = solveLeft(st, state.stopping);
    if (left) pill.dataset.tip = `${left[0].toUpperCase()}${left.slice(1)}. ${LEFT_TIP}`;
    else delete pill.dataset.tip;
  }

  $('iter-now').textContent = st.iteration;
  $('elapsed-now').textContent = `${Math.round(st.elapsed_secs)}s`;
  updateIps(st);
  $('exploit-now').textContent = st.exploit_pct > 0 || st.history?.length ? st.exploit_pct.toFixed(3) : '—';
  drawChart(st.history || []);
  trustDial.update(st);

  // The strip, run state and action labels all derive from server truth:
  // load (and any other session swap) must not keep describing the previous
  // build. `spot_request` follows the session too, so SOLVE knows when SETUP
  // no longer describes it.
  state.built = !!st.tree;
  if ('spot_request' in st) {
    state.builtFingerprint = spotFingerprint(st.spot_request);
    state.builtSpot = st.spot_request;
  }
  state.running = busy;
  browser.followSolve(st, solveTarget); // before anything is read below: it counts as this accurate
  browser.subgame?.main(st);
  $('mem-info').textContent = st.tree ? detailLine(st.tree, st) : '';
  browser.seats = isMultiway(st.spot_request) ? cleanSeats(st.spot_request.seats, spotPlayers()) : null;
  renderFourResults($('four-results'), st, browser.seats);
  // ... and two players by their positions; the server keeps those with the
  // spot, so they are there after a reload and on a loaded save. (An older
  // server does not: the names set at BUILD then stay as they are.)
  if (serverKeepsPositions && !positionsDirty && st.spot_request &&
      browser.setPositions(isMultiway(st.spot_request) ? null : st.spot_request.positions) &&
      $('view-browse').classList.contains('active')) {
    browser.refresh();
  }
  refreshSession();
  restoreLabContext();
  if (st.error && st.error !== solveErrorShown) {
    solveErrorShown = st.error;
    reportError(new Error(st.error), null, 'solve');
  }
  if (st.state === 'error' && state.polling !== null) stopPolling(epoch);
  // solve completion: toast once per run, and refresh an open Browse view so
  // the lock → re-solve → inspect loop shows the adapted strategies (the view
  // renders from a cached node payload until refreshed)
  if (!st.refining && (st.state === 'done' || st.state === 'stopped')) {
    if (!state.solved && st.iteration > 0) {
      state.solved = true;
      const measured = st.exploit_pct > 0 || st.history?.length ? `exploitability ${st.exploit_pct.toFixed(3)}% pot` : 'accuracy not measured yet';
      toast(`solve ${st.state} — ${measured}${st.fit_note ? ` · ${st.fit_note}` : ''}`);
      if ($('view-browse').classList.contains('active')) browser.reread();
    }
    if (state.polling !== null) stopPolling(epoch);
  }
  maybeOpenBrowse(st);
  // first poll after the page loads: the page opens on the Preflop Lab
  // unless this is a refresh (then the tab it was on) or a link to a Browse
  // node (start_tab.js). AFTER state.solved is settled above, so the tab
  // switch renders. A tab the user clicked in the meantime stays.
  if (firstPoll) {
    firstPoll = false;
    // Deep link: open Browse at a node, e.g. /#line=a1,a1,cQh
    // (a<i> = action index i, c<card> = turn/river card). Honored whenever
    // a tree exists — done, stopped and mid-solve are all browsable.
    const m = location.hash.match(/^#line=([a-zA-Z0-9,]+)$/);
    const tab = startTab({
      navType: performance.getEntriesByType?.('navigation')[0]?.type,
      saved: tabBeforeRefresh, hasTree: !!st.tree, deepLink: !!m,
    });
    if (m && st.tree) {
      // set the path first: the tab switch does the (single) node fetch,
      // and a malformed link falls back to the root via refresh()'s recovery
      browser.path = m[1].split(',').map(t =>
        t[0] === 'a' ? { type: 'action', index: +t.slice(1) }
                     : { type: 'card', card: t.slice(1) });
      showTab('browse');
    } else if (!tabShown && tab !== DEFAULT_TAB) {
      showTab(tab);
    }
  }
  // Browse was opened before its solve was there, or before the page knew of it
  if (browser.waiting && browser.onScreen() && state.built && !state.building && !state.loading) browser.refresh();
}

let chartHistory = []; // last drawn data, for redraws on tab switch / resize
let chartLayout = null;
let chartHoverIdx = null;
const chartCanvas = $('convergence-chart');
const chartDefaultTip = chartCanvas?.dataset.tip || '';

function setChartTip(hovered) {
  if (!chartCanvas) return;
  chartCanvas.style.cursor = hovered ? 'crosshair' : '';
  if (hovered) delete chartCanvas.dataset.tip;
  else if (chartDefaultTip) chartCanvas.dataset.tip = chartDefaultTip;
}

function drawChart(history) {
  chartHistory = history;
  const cv = chartCanvas;
  // render at the element's CSS size x devicePixelRatio so text stays crisp
  // (the CSS stretches the canvas to width:100%); skip while the page is
  // hidden (zero rect) — showTab redraws on entry
  const rect = cv.getBoundingClientRect();
  if (rect.width < 10) return;
  const dpr = window.devicePixelRatio || 1;
  const wantW = Math.round(rect.width * dpr);
  const wantH = Math.round(rect.height * dpr);
  if (cv.width !== wantW || cv.height !== wantH) {
    cv.width = wantW;
    cv.height = wantH;
  }
  const ctx = cv.getContext('2d');
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const W = rect.width, H = rect.height;
  ctx.clearRect(0, 0, W, H);
  ctx.font = '11px IBM Plex Mono';
  const target = +$('run-target').value || 0.3;
  const layout = layoutConvergence(history, { width: W, height: H, target });
  chartLayout = layout;
  if (!layout) {
    chartHoverIdx = null;
    setChartTip(false);
    ctx.fillStyle = '#4d5564';
    ctx.fillText('convergence chart appears here during solving', 20, H / 2);
    return;
  }
  const { pad, xMax, targetY, ticks, points } = layout;
  if (chartHoverIdx != null && chartHoverIdx >= points.length) {
    chartHoverIdx = null;
    setChartTip(false);
  }

  // grid lines at decades (1×) and visual halfway markers (3×)
  const majorYs = ticks.filter(t => t.major).map(t => t.y);
  for (const t of ticks) {
    ctx.strokeStyle = t.major ? '#262b34' : '#1d222a';
    ctx.beginPath(); ctx.moveTo(pad.left, t.y); ctx.lineTo(W - pad.right, t.y); ctx.stroke();
    const crowded = !t.major && majorYs.some(my => Math.abs(my - t.y) < 14);
    if (!crowded) {
      ctx.fillStyle = '#7f8898'; // as the round count: the lines tell the two kinds apart
      ctx.fillText(t.label, 6, t.y + 4);
    }
  }
  // target line
  ctx.strokeStyle = '#3d86c6'; ctx.setLineDash([5, 4]);
  ctx.beginPath(); ctx.moveTo(pad.left, targetY); ctx.lineTo(W - pad.right, targetY); ctx.stroke();
  ctx.setLineDash([]);
  // trend line
  if (points.length >= 2) {
    ctx.strokeStyle = '#2fc26e'; ctx.lineWidth = 2;
    ctx.beginPath();
    points.forEach((pt, k) => {
      if (k === 0) ctx.moveTo(pt.x, pt.y); else ctx.lineTo(pt.x, pt.y);
    });
    ctx.stroke();
    ctx.lineWidth = 1;
  }
  // dot for every accuracy check. The dark rims come first, all of them: in a
  // long solve the dots touch, and a rim drawn later would cover the dot before
  const dotR = points.length > 40 ? 2.5 : 3.2;
  for (const [color, r] of [['#14181f', dotR + 0.6], ['#2fc26e', dotR - 0.6]]) {
    ctx.fillStyle = color;
    for (const pt of points) {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  ctx.lineWidth = 1;
  ctx.fillStyle = '#7f8898';
  ctx.fillText(`iter ${xMax}`, W - 80, H - 8);

  // hover guide, highlight ring and readout for the hovered check dot
  const hov = chartHoverIdx != null ? points[chartHoverIdx] : null;
  if (hov) {
    ctx.strokeStyle = '#5b6474';
    ctx.setLineDash([3, 3]);
    ctx.beginPath();
    ctx.moveTo(hov.x, pad.top);
    ctx.lineTo(hov.x, H - pad.bottom);
    ctx.stroke();
    ctx.setLineDash([]);

    ctx.fillStyle = '#2fc26e';
    ctx.strokeStyle = '#e6edf3';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.arc(hov.x, hov.y, 5.2, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.lineWidth = 1;

    const line1 = `iter ${hov.iteration}`;
    const line2 = `${formatCheckExploit(hov.exploit_pct)} pot`;
    const boxW = Math.max(ctx.measureText(line1).width, ctx.measureText(line2).width) + 16;
    const boxH = 38;
    const pos = placeCallout(hov, boxW, boxH, W, H);
    ctx.fillStyle = 'rgba(18, 22, 29, 0.94)';
    ctx.strokeStyle = '#3a4250';
    ctx.beginPath();
    ctx.roundRect(pos.x, pos.y, boxW, boxH, 4);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = '#9aa4b4';
    ctx.fillText(line1, pos.x + 8, pos.y + 14);
    ctx.fillStyle = '#e6edf3';
    ctx.fillText(line2, pos.x + 8, pos.y + 30);
  }
}
if (chartCanvas) {
  chartCanvas.addEventListener('mousemove', e => {
    if (!chartLayout) return;
    const rect = chartCanvas.getBoundingClientRect();
    const hit = nearestCheckPoint(chartLayout.points, e.clientX - rect.left, e.clientY - rect.top);
    const next = hit ? hit.index : null;
    if (next !== chartHoverIdx) {
      chartHoverIdx = next;
      setChartTip(next != null);
      drawChart(chartHistory);
    }
  });
  chartCanvas.addEventListener('mouseleave', () => {
    if (chartHoverIdx != null) {
      chartHoverIdx = null;
      setChartTip(false);
      drawChart(chartHistory);
    }
  });
}
window.addEventListener('resize', () => drawChart(chartHistory));
// the dashed target line follows the box as it is edited
$('run-target').addEventListener('input', () => drawChart(chartHistory));

// ---------------------------------------------------------------------------
// Save / load
// ---------------------------------------------------------------------------

let savedSolves = []; // [{ name, players, bytes, saved }], for the list and the overwrite confirm
/** The solve that is open is in this very save. */
const isOpenSave = sv => state.saved && state.savedAs?.players === sv.players && fileKey(state.savedAs.name) === fileKey(sv.name);
async function refreshSaves() {
  try {
    const now = await api.saves();
    const sel = $('load-select'), picked = sel.value && savedSolves[+sel.value];
    savedSolves = now;
    sel.innerHTML = '<option value="">saved solves…</option>';
    savedSolves.forEach((sv, i) => {
      const o = document.createElement('option');
      o.value = String(i);
      o.textContent = saveLine(sv);
      o.selected = !!picked && sv.name === picked.name && sv.players === picked.players;
      sel.appendChild(o);
    });
    if (state.saved && !savedSolves.some(isOpenSave)) state.saved = false; // deleted, maybe in another window
    syncDelete();
  } catch {}
}
/** DELETE is there for a save that is picked. */
function syncDelete() { $('btn-delete').disabled = $('load-select').value === ''; }
$('load-select').addEventListener('change', syncDelete);
refreshSaves();

// The server strips filename-hostile characters before writing (main.rs
// sanitize_name keeps letters/digits and "- _ . space", then trims), so the
// overwrite check must compare the REAL on-disk name: 'f/o/o' saves as 'foo'
// and has to warn when 'foo' already exists. Replicated here; the server
// stays authoritative (it sanitizes again).
const sanitizeSaveName = s => String(s).replace(/[^\p{L}\p{N} ._-]/gu, '').trim();

/** `button` says what it does until `work` is done, and cannot be pressed
 *  meanwhile: a big flop takes seconds to write and to read. */
async function whileBusy(button, words, work) {
  const label = button.textContent;
  button.disabled = true;
  button.textContent = words;
  try { return await work(); } finally {
    button.disabled = false;
    button.textContent = label;
  }
}

async function saveSolve() {
  const name = sanitizeSaveName($('save-name').value);
  if (!name) return reportError(new Error('enter a save name (letters, digits, - _ . space)'));
  // Saves are separate by player count, so only a save of the
  // loaded spot's kind can be overwritten
  const players = spotPlayers();
  const there = writtenOver(savedSolves.filter(sv => sv.players === players).map(sv => sv.name), name);
  if (there && !confirm(`"${there}" already exists — overwrite it?`)) return;
  const spot = state.builtFingerprint;
  try {
    await whileBusy($('btn-save'), 'saving…', () => api.save(name));
    clearError();
    // (another spot can be built and solved before a big one is written)
    if (state.builtFingerprint === spot) { state.saved = true; state.savedAs = { name, players }; }
    toast('saved');
    refreshSaves();
  } catch (e) { reportError(e, saveSolve); }
}
$('btn-save').addEventListener('click', saveSolve);

async function loadSolve() {
  if (state.building || state.loading) return;
  await whileOpening(() => whileBusy($('btn-load'), 'loading…', loadPicked));
}
/** `work` puts another solve in the place of the open one. */
async function whileOpening(work) {
  const opening = on => { state.loading = on; syncRunState(); syncSolveActions(); browser.renderEmptyState(); };
  opening(true);
  try { return await work(); } finally { opening(false); }
}
async function loadPicked() {
  const pick = savedSolves[+$('load-select').value];
  if ($('load-select').value === '' || !pick) return reportError(new Error('pick a save'));
  const name = pick.name;
  if (!await mayGo('loading a save')) return;
  try {
    await api.load(name, pick.players);
    state.savedAs = pick;
    await showOpened(pick.players, { saved: true, from: 'the loaded solve' }); // it IS the on-disk copy
    toast('loaded — go to BROWSE');
  } catch (e) {
    refreshSaves();   // the save may be gone: the list lets go of it
    reportError(e, loadSolve);
  }
}
/** Ask before the open solve goes. `what` would drop it: "loading a save". */
async function mayGo(what) {
  if (state.saved) await refreshSaves(); // is it still there?
  // a running solve is stopped and dropped by the session swap — confirm it
  // (state.solved is false mid-run, so the unsaved check below can't fire).
  // Node locks go with it, also those set before the first iteration;
  // if the check fails, ask rather than assuming there are no locks.
  const locks = state.built ? await api.locks().catch(() => null) : [];
  const lockNote = locks === null
    ? ' Node locks could not be checked and will be discarded if any exist.'
    : locks.length
      ? ` It also throws away your ${locks.length} locked decision${locks.length > 1 ? 's' : ''}.` : '';
  if (state.running) return confirm(`A solve is RUNNING — ${what} stops and discards it.${lockNote} Continue?`);
  if (state.solved && !state.saved) return confirm(`The current solve has not been saved — ${what} discards it.${lockNote} Continue?`);
  if (locks === null) return confirm(`Could not check whether the current spot has node locks — ${what} discards any locks on it. Continue?`);
  return !locks.length || confirm(`The current spot has ${locks.length} node lock${locks.length > 1 ? 's' : ''} — ${what} discards them. Continue?`);
}
/** The page after the server opened a finished solve of `players`: `saved` when
 *  it is on disk, `from` what undo calls its ranges in SETUP. */
async function showOpened(players, { saved, from }) {
  clearError();
  state.built = true; state.solved = true;
  state.running = false; // the opened session is settled, not running
  state.saved = saved;
  browser.reset(); // different solve: drop any stale browse line
  labCheckedFor = null; // ... and look its Preflop Lab hand up again
  // SETUP must describe the opened solve: SOLVE compares SETUP's
  // fingerprint against the session's and rebuilds on a mismatch. Left
  // holding the previous spot, that would throw the opened solve (and its
  // node locks) away and re-solve a different spot from scratch.
  try {
    const st = await api.status();
    if (st && st.spot_request) {
      browser.setPositions(players > 2 ? null : st.spot_request.positions);
      // a page refresh restores SETUP from this key: left on the last BUILT
      // spot, the refreshed page would call the opened solve "SETUP changed"
      // and offer to rebuild it
      try {
        localStorage.setItem(players > 2 ? `gtopen-last-spot-${players}` : 'gtopen-last-spot',
          JSON.stringify(st.spot_request));
      } catch { /* storage full */ }
      await applySpotToSetup(st.spot_request, { from });
    }
  } catch (e) { reportError(e, null, 'SETUP not updated'); }
  await pollStatus(); // also refreshes the memory line under SOLVE from the new session
  // gone to BROWSE before it was open: the page still shows a decision of the solve that is gone
  if ($('view-browse').classList.contains('active')) browser.refresh();
}
$('btn-load').addEventListener('click', loadSolve);

/** Deletes the picked save. The solve that is open stays: it is in memory. */
async function deleteSave() {
  const was = savedSolves[+$('load-select').value];
  if ($('load-select').value === '' || !was) return reportError(new Error('pick a save'));
  $('btn-delete').disabled = true; // (a double click asks once)
  await refreshSaves(); // another window may have written over it: the question is about what is there now
  syncDelete();
  const pick = savedSolves.find(sv => sv.name === was.name && sv.players === was.players);
  if (!pick) return reportError(new Error(`"${was.name}" is not there any more`));
  if (!confirm(deleteQuestion(pick, 'solve', isOpenSave(pick)))) return;
  $('load-select').disabled = true; // until it is read again
  try {
    const { freed } = await whileBusy($('btn-delete'), 'deleting…', () =>
      api.deleteSave(pick).finally(refreshSaves)); // (also when another window was first; what is open is unsaved then)
    clearError();
    toast(deletedText(pick.name, freed));
  } catch (e) { reportError(e, deleteSave); }
  $('load-select').disabled = false;
  syncDelete();
}
$('btn-delete').addEventListener('click', deleteSave);
serverLevel.then(lv => $('btn-delete').classList.toggle('hidden', lv < DELETE_SAVES_LEVEL));

// ---------------------------------------------------------------------------
// Browser
// ---------------------------------------------------------------------------

const browser = new Browser({
  matrix: $('browse-matrix'),
  legend: $('matrix-legend'),
  history: $('history-bar'),
  histLeft: $('hist-left'),
  histRight: $('hist-right'),
  pot: $('browse-pot'),
  actionList: $('action-list'),
  actionsTitle: $('actions-title'),
  cardPicker: $('card-picker'),
  subgame: $('subgame-browse'),
  handsContent: $('hands-content'),
  handsLabel: $('hands-label'),
  handsTabs: document.querySelector('.hands-tabs'),
  eqCanvas: $('equity-chart'),
  eqStats: $('eqchart-stats'),
  segPlayer: $('seg-player'),
  segMode: $('seg-mode'),
  empty: $('browse-empty'),
}, {
  onError: reportError,
  currentSpot: () => state.builtSpot,
  // nothing to browse: the server said so, and no solve is on its way
  nothingOpen: () => !!state.status && !state.built && !state.building && !state.loading,
  // a decision could not be read: ask what the server holds (it may have been restarted)
  recheck: () => startPolling(),
});
// expose for console debugging / tooling
window.browser = browser;
browser.onGrid = initRangeCopy($('copy-range'), () => browser.copyRanges());
// the list of locks offers the solve button by its current name, and says so
// when that button would rebuild the tree (and drop the locks)
browser.solveInfo = () => ({
  label: $('btn-solve-top').textContent,
  drift: !!state.drift,
  running: !!state.running,
  refining: !!state.status?.refining,
});
state.onSessionRefresh = () => { browser.renderLocksBar(); browser.renderEmptyState(); browseSizes.sync(); };
browser.onSubgameChange = changed => {
  if (changed) {
    state.saved = false;
    toast(browser.subgame.info.applied ? 'this line is solved further' : 'the play from before is back');
  }
  startPolling(); // invalidate any outstanding read of the previous whole-spot accuracy
};
// Trust the read: the exploit dial under a villain profile lock
const trustDial = initTrust($('trust-panel'), {
  toast,
  villain: () => browser.villainLocked,
  posLabel: p => browser.posLabel(p),
  // the box hangs under the model's chip in the LOCKS list, which shows the level
  anchor: () => document.querySelector('#view-browse .lb-chip.model'),
  evidence: () => browser.modelEvidence(),
  onChange: () => browser.renderLocksBar(),
  onTrustEdit: () => {
    browser.subgame?.clear();
    if (browser.sizes) browser.backToSolve();
    else browser.reread();
    state.saved = false;
    pollStatus();
  },
  startSweep: async () => {
    // A sweep is a solve: it discards a running or unsaved solve, so it takes
    // the same discard confirms as LOAD and BUILD rather than silently losing work.
    if (state.saved) await refreshSaves(); // is it still there?
    if (state.running && !confirm('A solve is RUNNING — starting the sweep discards it. Continue?')) return;
    if (state.solved && !state.saved &&
        !confirm('The current solve has not been saved — starting the sweep discards it. Continue?')) return;
    await api.solve({
      max_iterations: +$('run-iters').value,
      target_exploit_pct: +$('run-target').value,
      sweep: [],
    });
    state.solved = false;
    state.saved = false;
    solveTarget = +$('run-target').value;
    toast('trust sweep: solving each level…');
    startPolling();
  },
});
initPhoneBrowse(browser, window.GTOpenViewport);
browser.onVillainLocksChange = () => trustDial.refresh();
browser.modelDial = () => trustDial.chip();
browser.onModelChip = () => trustDial.toggle();
browser.onLocksBar = () => trustDial.place();
// lock edits mark the session unsaved and resync the server's trust readout
browser.onLockEdit = () => { state.saved = false; startPolling(); }; // (follows a solve that another window started)
// Browse "find best size": a one-board size sweep of the bet at this node
const browseBestSize = initBrowseBestSize($('bestsize-browse'), {
  toast,
  // the tree being browsed (not SETUP, which may have been edited since)
  currentSpot: () => state.builtSpot ? JSON.parse(JSON.stringify(state.builtSpot)) : currentSpotRequest(),
  tree: () => state.builtFingerprint,
  // the bettor's name in the box: its seat (BB, BTN) when the spot has one
  posLabel: p => browser.posLabel(p),
  openInBrowse: (spot, board) => openReportSpot(spot, board, []),
  // the saved sweep lives in the Reports library: refresh it, then open the
  // report by name (the library search may not list its card)
  refreshReports: () => reports.refreshLibrary(),
  openReport: name => reports.openReport(name),
});
// Browse "other bet sizes": solve on from the decision on screen
const browseSizes = initResize($('resize-browse'), {
  posLabel: p => browser.posLabel(p),
  level: () => sizesLevel,
  running: () => !!state.running,
  onScreen: () => $('view-browse').classList.contains('active'),
  show: at => browser.showSizes(at),
  back: () => browser.backToSolve(),
  reread: () => browser.reread(),
});
let sizesLevel = 0;
serverLevel.then(lv => {
  sizesLevel = lv;
  if (browser.view) browser.onReread(browser.view, browser.viewPath); // it was there first
});
browser.onReread = (view, path) => {
  const at = browser.sizes;
  browseSizes.showing(at ? at.i : null, !!at && path.length > at.path.length);
  if (!at) browseSizes.update(canResize(spotPlayers(), sizesLevel) ? view : null, path);
};
// Find best size sweeps the two-player solver.
browser.onNodeChange = (view, path) => {
  browseBestSize.update(spotPlayers() > 2 || browser.sizes ? null : view, path);
  browser.onReread(view, path);
};

// HANDS OF has a button per player, so listen on the group
$('seg-player').addEventListener('click', e => {
  const b = e.target.closest('button');
  if (!b) return;
  browser.player = +b.dataset.v;
  browser.syncSegs(); browser.renderActions(); browser.renderMatrix(); browser.renderLegend();
  browser.renderHandsPanel(); browser.drawEquityChart();
});
$('seg-mode').querySelectorAll('button').forEach(b =>
  b.addEventListener('click', () => {
    browser.mode = b.dataset.v;
    // WHY opens its story beside the grid
    if (browser.mode === 'why') browser.handsTab = 'why';
    // renderActions too: the EXPLOIT banner lives in the actions panel and
    // must appear/disappear with the mode
    browser.syncSegs(); browser.renderActions(); browser.renderMatrix(); browser.renderLegend();
    browser.renderHandsPanel(); // the combo tiles follow EXPLOIT
  }));

// cell-display menu: fill mode (Normalized/Range/Full) + orientation (Vertical/Horizontal)
const viewMenu = $('view-menu');
const viewMenuBtn = $('view-menu-btn');
function syncViewMenu() {
  viewMenu.querySelectorAll('[data-fill]').forEach(b =>
    b.classList.toggle('sel', b.dataset.fill === browser.fillMode));
  viewMenu.querySelectorAll('[data-orient]').forEach(b =>
    b.classList.toggle('sel', (b.dataset.orient === 'vertical') === browser.comboRows));
}
viewMenuBtn.addEventListener('click', () => {
  const open = viewMenu.classList.toggle('hidden') === false;
  viewMenuBtn.classList.toggle('open', open);
  if (open) { syncViewMenu(); toRoom(viewMenu); }
});
viewMenu.querySelectorAll('.vm-item').forEach(b =>
  b.addEventListener('click', (e) => {
    e.stopPropagation();
    if (b.dataset.fill) browser.fillMode = b.dataset.fill;
    else browser.comboRows = b.dataset.orient === 'vertical';
    syncViewMenu();
    browser.renderMatrix();
  }));
function closeViewMenu() {
  viewMenu.classList.add('hidden');
  viewMenuBtn.classList.remove('open');
}
document.addEventListener('click', (e) => {
  if (!viewMenu.classList.contains('hidden') && !viewMenu.parentElement.contains(e.target)) closeViewMenu();
});
viewMenu.parentElement.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape' || viewMenu.classList.contains('hidden')) return;
  e.stopPropagation(); // Browse would let go of the hand that is picked
  closeViewMenu();
  viewMenuBtn.focus();
});
syncViewMenu();

// ---------------------------------------------------------------------------
// Preflop lab (multiway preflop solver) + its bridge into SETUP
// ---------------------------------------------------------------------------

const preflopLab = initPreflopLab({
  els: {
    preset: $('pfl-preset'), scnSave: $('pfl-scn-save'), scnDel: $('pfl-scn-del'),
    players: $('pfl-players'), stack: $('pfl-stack'),
    smallBlind: $('pfl-sb'), bigBlind: $('pfl-bb'),
    straddleType: $('pfl-straddle-type'), straddle: $('pfl-straddle'),
    straddleMore: $('pfl-straddle-more'), straddleNote: $('pfl-straddle-note'),
    straddleSeat: $('pfl-straddle-seat'), straddleFirst: $('pfl-straddle-first'), straddleAmounts: $('pfl-straddle-amounts'),
    opens: $('pfl-opens'), mult: $('pfl-mult'), maxRaises: $('pfl-maxraises'),
    ante: $('pfl-ante'), anteBy: $('pfl-ante-by'), splash: $('pfl-splash'),
    sideGame: $('pfl-side-game'), sideGameBox: $('pfl-side-game-box'), rakeType: $('pfl-raketype'), rakePct: $('pfl-rakepct'), rakeCap: $('pfl-rakecap'),
    limps: $('pfl-limps'), limpSeats: $('pfl-limp-seats'), coldCalls: $('pfl-cold-calls'), coldCallSeats: $('pfl-cold-call-seats'), allin: $('pfl-allin'), jamPct: $('pfl-jampct'),
    build: $('pfl-build'), solve: $('pfl-solve'), stop: $('pfl-stopbtn'),
    prog: $('pfl-prog'),
    buildInfo: $('pfl-buildinfo'), status: $('pfl-status'),
    ribbon: $('pfl-ribbon'), nodeTitle: $('pfl-nodetitle'), nodeEvidence: $('pfl-node-evidence'), preview: $('pfl-publication'),
    ribbonLeft: $('pfl-ribbon-left'), ribbonRight: $('pfl-ribbon-right'),
    rangeSeg: $('pfl-rangeseg'), grid: $('pfl-grid'),
    lockPanel: $('pfl-lock-panel'), lockOpen: $('pfl-lock-open'), locks: $('pfl-locks'), stale: $('pfl-stale'),
    legend: $('pfl-legend'), gridCap: $('pfl-gridcap'), empty: $('pfl-empty'), exportBtn: $('pfl-export'), exportState: $('pfl-export-state'),
    source: $('pfl-source'), sourceHint: $('pfl-source-hint'), canonBox: $('pfl-canon'), canonGame: $('pfl-canon-game'),
    folderBox: $('pfl-folder'), folderWalk: $('pfl-folder-walk'),
    canonVariant: $('pfl-canon-variant'), canonDepth: $('pfl-canon-depth'),
    canonRakePct: $('pfl-canon-rakepct'), canonRakeCap: $('pfl-canon-rakecap'), canonNote: $('pfl-canon-note'),
    solveSetup: $('pfl-solve-setup'), solveSaved: $('pfl-solve-saved'), step5: $('pfl-step5'),
    fillSeg: $('pfl-fillseg'), copyRange: $('pfl-copy-range'), estimate: $('pfl-estimate'),
    modelBox: $('pfl-model'), editor: $('pfl-editor'),
    hero: $('pfl-hero'), applyBtn: $('pfl-apply'), trust: $('pfl-trust'),
    savedSel: $('pfl-savedsel'), loadGame: $('pfl-loadgame'), deleteGame: $('pfl-deletegame'), saveGame: $('pfl-savegame'),
  },
  toast,
  gotoSetup: () => showTab('setup'),
  // a three-player flop: the same page, with Players on 3
  onExport3: async (ex, lineText) => {
    ex.name = `${ex.positions.join(' vs ')} \u00b7 ${chips(ex.pot_bb)}bb pot \u00b7 ${lineText}`;
    const spots = pflSpots().filter(sp => sp.name !== ex.name);
    spots.unshift(ex);
    try { localStorage.setItem('gtopen-pfl-spots', JSON.stringify(spots.slice(0, 20))); } catch { /* storage full: SETUP gets it all the same */ }
    refreshPresetDropdown();
    await applyExportedThreeWay(ex);
    toast('3-player spot loaded: pick a board, then SOLVE');
  },
  onExport: async (ex, lineText) => {
    ex.name = `${ex.oop_pos} vs ${ex.ip_pos} \u00b7 ${ex.pot_bb}bb pot \u00b7 ${lineText}`;
    const spots = pflSpots().filter(sp => sp.name !== ex.name);
    spots.unshift(ex);
    try { localStorage.setItem('gtopen-pfl-spots', JSON.stringify(spots.slice(0, 20))); } catch { /* storage full: SETUP gets it all the same */ }
    refreshPresetDropdown();
    await applyExportedSpot(ex);
  },
});

// ---------------------------------------------------------------------------
// Flop reports
// ---------------------------------------------------------------------------

// A spot (a report's, or a hand's from My Hands) and a board put into SETUP.
// `ranges: false` leaves the range editor alone (the same spot again with
// other sizes); `from` is what undo calls the spot (putRanges).
async function applySpot(spot, board, { ranges = true, from } = {}) {
  $('setup-preflop-preview')?.classList.add('hidden');
  treeWindow.hideNotes();
  if (isMultiway(spot)) return applySpotToSetup({ ...spot, board }, { ranges, from });
  setSetupPlayers(2);
  setPositionFields(spot.positions);
  $('cfg-pot').value = spot.starting_pot;
  $('cfg-stack').value = spot.effective_stack;
  $('cfg-rake').value = spot.rake_pct;
  $('cfg-rakecap').value = spot.rake_cap;
  $('cfg-allinthr').value = allinThresholdPercent(spot.allin_threshold);
  $('cfg-addallin').checked = spot.add_allin;
  // its payouts, or none: the last spot's must not stay in the form either
  postflopIcm.set(spot.icm || null);
  postflopSide.set(spot);
  state.board = board.match(/.{2}/g) || [];
  renderBoardInput(); renderDeckPicker();
  for (const who of ['oop', 'ip']) {
    (spot[who] || []).forEach((sz, st) => {
      for (const kind of ['bet', 'raise', 'donk']) {
        const input = document.querySelector(
          `#sizes-body input[data-who="${who}"][data-kind="${kind}"][data-street="${st}"]`);
        if (input && sz[kind] != null) input.value = sz[kind];
      }
    });
  }
  if (!ranges) return;
  await putRanges(0, [spot.range_oop, spot.range_ip], { from });
  selectRangeTab(0);
}

/** Apply a report's spot + a chosen board into SETUP, then build and solve.
 *  `steps` is where Browse lands: action indices up to the first card. `from`
 *  is what undo calls the spot, `sure`: the open solve may go without asking. */
async function openReportSpot(spot, board, steps = [], { from = "the report's spot", sure = false } = {}) {
  try { await applySpot(spot, board, { from }); } catch (e) { return reportError(e, () => openReportSpot(spot, board, steps, { from, sure })); }
  showTab('setup');
  refreshSession();
  toast(`spot loaded on ${board} — building…`);
  // await the build directly (polling a client flag raced against in-flight
  // builds), then solve, then land in Browse
  if (!await buildTree({ solving: true, sure })) return;
  startSolve();
  // land at the report's line on this flop (its action steps up to the
  // first card; the tree is browsable mid-solve)
  if (steps.length) browser.path = steps.map(i => (typeof i === 'number' ? { type: 'action', index: i } : i));
  showTab('browse');
}

/** A hand of My Hands into SETUP, built, solved and open in Browse at one of
 *  its decisions with the user's cards picked. `spot` is the hand's flop as
 *  the check solved it; `menus` are wider Bet sizing for it, widest first
 *  (`browseMenus`): the first one the machine has room for is kept, and with
 *  room for none the check's own sizes. `steps` are the hand's own steps to
 *  the decision, found again in the tree that was built (`browsePath`). */
async function openHandSpot(hand) {
  // what fails on the way is said: the click has nobody else to tell
  try { await handSpot(hand); } catch (e) { reportError(e, () => openHandSpot(hand)); }
}
async function handSpot({ spot, board, menus = [], steps = [], player, cell }) {
  const tries = [...menus.map(m => ({ ...spot, ...m })), spot];
  const from = 'the hand from My Hands';
  showTab('setup');
  toast(`hand loaded on ${board} — building…`);
  let built = false;
  for (let i = 0; i < tries.length && !built; i++) {
    if (isMultiway(spot)) {
      setSetupPlayers(spotPlayerCount(spot)); // a flop that three players saw
      await fillMultiwayForm(tries[i], { ranges: i === 0, from });
    } else await applySpot(tries[i], board, { ranges: i === 0, from });
    refreshSession();
    const last = i === tries.length - 1;
    // a wider tree the server refuses (not enough memory) is no error: the
    // next one down is tried; only the first build asks before it discards
    const ok = await buildTree({ quiet: !last, sure: i > 0, solving: true });
    if (ok === false) return;
    built = ok && (last || roomFor(state.treeInfo));
  }
  // the hand's line in this tree, read before the solve takes the machine
  const path = await browsePath(steps, p => api.node(p));
  startSolve();
  browser.path = path;
  browser.player = player;
  browser.selectedCell = cell;
  showTab('browse');
}

const reports = initReports({
  els: {
    name: $('rep-name'), flops: $('rep-flops'), vsVillain: $('rep-vsvillain'),
    run: $('rep-run'), stop: $('rep-stop'), progress: $('rep-progress'),
    library: $('rep-library'), viewer: $('rep-viewer'), title: $('rep-title'),
    subtitle: $('rep-subtitle'), controls: $('rep-controls'),
    canvas: $('rep-canvas'), detail: $('rep-detail'),
    aggregate: $('rep-aggregate'), table: $('rep-table'), legend: $('rep-legend'),
    ribbon: $('rep-ribbon'), cats: $('rep-cats'), textures: $('rep-textures'),
    features: $('rep-features'), stdSizes: $('rep-stdsizes'), compare: $('rep-compare'),
  },
  toast,
  onError: reportError,
  currentSpot: opts => (setupPlayers > 3 ? null : currentSpotRequest(opts)),
  villains: () => {
    const pf = browser.preflop;
    // reports are for two players: the models of three belong to another spot
    const p = pf?.villains?.length === 2 ? pf.villains.findIndex(Boolean) : -1;
    if (p < 0) return null;
    const { name, stats } = pf.villains[p];
    return { player: p, name, stats, aggressor: pf.aggressor, pot_type: pf.pot_type ?? null };
  },
  openInBrowse: openReportSpot,
  // a card of a turn or river report: the open solve at that line
  openLine: path => { browser.leaveSizes(); browser.path = path; showTab('browse'); },
});
// MY HANDS: played hands checked against the solve
const myHands = initMyHands({
  els: {
    drop: $('mh-drop'), file: $('mh-file'), addNote: $('mh-add-note'),
    sessions: $('mh-sessions'), count: $('mh-count'), main: $('mh-main'),
    live: $('mh-live'), liveOpen: $('mh-live-open'),
  },
  toast,
  // a hand's flop, solved again in Browse at one of its decisions
  openHand: openHandSpot,
  // the opponents' numbers as a player model, in the Lab's editor
  openModel: player => { showTab('preflop'); preflopLab.newModel(player); },
  // an older server refuses a job that names its Lab export
  namesLab: () => serverShares,
});
handsBusy = myHands.busy;
$('status-pill').addEventListener('click', () => { if (handsBusy()) showTab('hands'); });
/** A decision of the open solve in Browse, with these two cards picked. */
function showLine(path, player, hand) {
  browser.leaveSizes();
  browser.path = path;
  browser.player = player;
  browser.selectedCell = browseCell(hand);
  showTab('browse');
}
/** A flop that Practice solved for one hand, in Browse at a decision of it. */
async function openPracticeFlop(solve, spot, path, player, hand) {
  if (state.building || state.loading || !await mayGo('opening this flop')) return;
  const from = 'the flop from Practice';
  try {
    await whileOpening(async () => {
      await api.practiceFlopsOpen(solve);
      await showOpened(2, { saved: false, from });
    });
  } catch (e) {
    if (e.status !== 410) return reportError(e);
    // the round is over or goes on with another flop: this one is solved again
    await openReportSpot(spot, spot.board, path, { from, sure: true });
    if (!state.built) return;
  }
  showLine(path, player, hand);
}
// PRACTICE: hands dealt again from the user's leaks and the open solves
const practice = initPractice({
  el: $('practice'),
  toast,
  openInMyHands: (session, id, k) => { showTab('hands'); myHands.openAt(session, id, k); },
  openLine: showLine,
  openFlop: openPracticeFlop,
  sizes: betSizing,
  goTab: showTab,
});
// Browse's TURN REPORT / RIVER REPORT button at the card picker
browser.onStreetReport = path => { showTab('reports'); reports.buildStreetReport(path, browser.pendingLockEdits > 0); };

// Browse's DRILL HERE button at a decision
browser.onDrill = (path, history, solve) => practice.drill(path, history, solve);

// ---------------------------------------------------------------------------
// State lines for controls this file does not drive
// ---------------------------------------------------------------------------

/** SEND TO POSTFLOP SETUP is disabled until the lab's line reaches an
 *  exportable flop; the line must say so instead of leaving a dead button. */
const exportBtn = $('pfl-export');
const exportState = $('pfl-export-state');
function syncExportState() {
  const ready = !exportBtn.disabled;
  // preflop_lab writes the destination it resolved (2-way vs 3-way); the
  // button label stays "SEND" so the line does not depend on its text.
  exportState.textContent = ready
    ? (exportBtn.dataset.dest === '3-way' ? '3-way flop ready' : 'flop line ready')
    : 'needs a flop line';
  exportState.dataset.tone = ready ? 'ok' : 'warn';
}
new MutationObserver(syncExportState).observe(exportBtn, {
  attributes: true, attributeFilter: ['disabled', 'data-dest'], childList: true, characterData: true, subtree: true,
});
syncExportState();

// Restore the separate stacks and sizing menus without changing the pot or board.
if (lastSpot3) fillSeatFields(lastSpot3);
if (lastSpot4) fillSeatFields(lastSpot4);
if (lastSpot) applySpotToSetup(lastSpot, { ranges: false }).catch(() => {});

// On refresh the loaded spot wins over local preferences, even mid-solve and
// whoever built it: this browser, another one or a program.
(async () => {
  let want = await api.detectSpot(await serverLevel);
  enableFourEngine($('run-four-engine'), await serverLevel, hasFourGpu());
  $('players-four').disabled = !hasFourPlayers();
  $('players-four').classList.toggle('hidden', !hasFourPlayers());
  const st = await api.status().catch(() => null);
  if (want === 2 && !st?.tree) want = lastPlayers === 4 && !hasFourPlayers() ? 2 : lastPlayers;
  if (want !== setupPlayers) setSetupPlayers(want);
  const held = st?.tree && spotPlayerCount(st.spot_request) === want ? st.spot_request : null;
  if (want > 2) {
    const saved = want === 4 ? lastSpot4 : lastSpot3;
    await rangesReady.catch(() => {});
    if (held || saved) {
      const ranges = want === 4 || (!!held && spotFingerprint(held) !== spotFingerprint(saved));
      await fillMultiwayForm(held || saved, { ranges }).catch(e => reportError(e, null, 'SETUP not updated'));
      if (held && want === 4 && st.algorithm) $('run-four-algo').value = st.algorithm;
    } else if (want === 4) await fillFourRanges().catch(reportError);
  }
  await positionsReady;
  if (want === 2 && held && spotFingerprint(held) !== spotFingerprint(lastSpot)) {
    await rangesReady.catch(() => {}); // the starting ranges must not land on top
    await applySpotToSetup(held).catch(e => reportError(e, null, 'SETUP not updated'));
  } else if (want === 2 && held && serverKeepsPositions) {
    // the server's names for the spot win over the ones this browser
    // remembered (they may have been typed somewhere else)
    setPositionFields(held.positions);
  }
  refreshSession();
  // initial status poll (startPolling reads at once)
  startPolling();
})();
