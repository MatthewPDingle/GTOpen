// Strategy browser: navigate the tree, render the 13x13 strategy matrix,
// action frequencies, per-combo detail, EV and equity displays.

import { cellInfo, cellCombos, comboIndex, comboName, cardToString, cardFromString,
         rank, suit, RANKS, SUIT_GLYPH, SUITS } from './cards.js';
import { api, toast } from './api.js';
import { Subgame } from './subgame.js';
import { canResize } from './resize.js';
import { cleanName, cleanPositions, positionLabel, samePositions } from './positions.js';
import { fitTiles, placeGridTip } from './tip_place.js';
import { paintGridText, remeasureGridText, textOn, BLACK } from './cell_text.js';
import { GAINS, WHY_COLORS, WHY_REST, WHY_PENDING, WHY_COST, gainsKey, keyHtml,
         GROUPS, storyGroup, kindKey, readWhy, cellStory, handTypeRows, rangeStory, popRows,
         popFoot, verbsOf, netOf, comboStories, comboKinds, subsetWords, rareLines, sideNote, howRarely,
         betType, typeLabel, sortOfGroups, rangeBet, rangeBetText, signed, MIXES, weighing } from './why.js';
import { WAY_COLORS, amount, readSplit, splitStory, splitRows, splitCombos, splitTip, wayRows, wayWord, waysKey,
         lastLine, lockNote, oftenText, unsolvedNote } from './why_three.js';
import { AGAINST_LEVEL, whoChart, chartHtml } from './why_against.js';
import { hasContextualBetting, rootBettingEvidence } from './postflop_context.js';
import { rangeStats, compareRows } from './range_compare.js';
import { evMode, evTip, NO_EQR } from './postflop_ev.js';
import { liveNote, neverSolved, rereadDue, shownPct } from './live_solve.js';
import { actionKeys, nextCard, otherCard, pressed, walkByKeys } from './line_keys.js';
import { RunoutMap, runoutMapShows } from './hand_runouts.js';
import { lockSwitch, switchTips, wasText, WITHOUT_LOCKS_LEVEL } from './without_locks.js';
import { classify, suitTags, MADE_LABELS, MADE_ORDER, DRAW_LABELS, DRAW_ORDER,
         EQS_LABELS, EQA_LABELS } from './classify.js';

/** SOLVE at the top of the page, pressed from a note or a row about the locks. */
const solveAgain = () => document.getElementById('btn-solve-top')?.click();
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

// Strategy color palette.
const ACTION_COLORS = {
  fold: '#4a78c9',
  check: '#5ca65f',
  call: '#5ca65f',
};
// Bet/raise reds by size category (Small / Medium / Large / Overbet),
// classified by the wager as a fraction of the pot.
const BET_SHADES = {
  small: '#e8484d',
  medium: '#c24346',
  large: '#a23a3d',
  overbet: '#7c3135',
};
// Player colors: OOP light cyan, IP green; with three players the first to
// act is cyan, the second amber, the last green.
const EQ_COLORS = ['#8edbed', '#47b556'];
const EQ_COLORS_3 = ['#8edbed', '#f2a23a', '#47b556'];
const EQ_COLORS_4 = ['#8edbed', '#f2a23a', '#c2a4ff', '#47b556'];
const playerColor = (p, np) => (np === 4 ? EQ_COLORS_4 : np === 3 ? EQ_COLORS_3 : EQ_COLORS)[p];
/** "BB", "BB and CO": names in a sentence. */
const joinNames = names => names.length <= 1 ? (names[0] || '')
  : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
/** The pointer rests on a hand this long (ms) before the chart of its popup is asked for. */
const AGAINST_WAIT = 120;
/** The colours of WHY's bars: the reasons, and with three players who stays in. */
const WHY_FILL = { ...WHY_COLORS, ...WAY_COLORS };
// Equity chart margins (CSS px); the roomier left/bottom hold axis titles.
const EQ_M = { L: 50, R: 12, T: 14, B: 38 };

/** Toast suffix for a lock reply that also kept earlier decisions as solved. */
function frozenNote(out) {
  const n = out?.frozen || 0;
  return n ? `, and ${n} earlier decision${n > 1 ? 's' : ''} kept as solved` : '';
}

/** An action label without its "(50%)" pot share: "Bet 4.25 (50%)" -> "Bet 4.25". */
export function shortAction(label) {
  return String(label || '').replace(/\s*\(\d+(\.\d+)?%\)\s*$/, '');
}

/** An action's compact name: the kind plus %-of-pot only ("Bet 75%", "Check",
 *  "All-in"). Chip amounts stay in the side panel and the tooltips. */
export function compactAction(act) {
  if (act.label.startsWith('All-in')) return 'All-in';
  const m = act.label.match(/\((\d+)%\)/);
  if (act.kind === 'bet' && m) return `Bet ${m[1]}%`;
  // anything else with a bracket (a raise) keeps its amount: "Raise 12"
  return shortAction(act.label);
}

/** The name on a combo tile of the side panel. A narrow one has room for the
 *  compact name only (app.css): three bets that all read "Be…" are no use. */
export function tileAction(act) {
  const compact = compactAction(act);
  return compact === act.label ? esc(act.label)
    : `<span class="lab-full">${esc(act.label)}</span><span class="lab-short">${esc(compact)}</span>`;
}

/** WHY's word of a grid cell in as many letters as the cell has room for:
 *  whole, else its short form, else none. Half a word says less than the colour. */
export function cellWord(word, letters) {
  const short = { 'eq. denial': 'denial', 'semi-bluff': 'semi', 'stops bluffs': 'stops' }[word];
  return [word, short].find(w => w && w.length <= letters) || '';
}

/** Solves of the spot that have ended, from the server's status. The one that
 *  runs is left out: it takes in a lock set now. (A server from before
 *  `solves` never restarts its iteration count, so that count tells too.) */
export function solvesEnded(st) {
  return st.solves == null ? st.iteration : st.solves - (st.state === 'running' ? 1 : 0);
}

/** Where a lock sits, from the actions that lead to it: "first decision",
 *  "after Check", "after … › Call › 7h › Check". */
export function lockWhere(line) {
  if (!line?.length) return 'first decision';
  const parts = line.map(shortAction);
  const tail = parts.length > 3 ? ['…', ...parts.slice(-3)] : parts;
  return `after ${tail.join(' › ')}`;
}

/** What a lock makes the range do: "100% Check", "48% Check, 52% All-in 26". */
export function lockMix(actions, freqs) {
  const parts = [];
  (actions || []).forEach((a, k) => {
    const pct = Math.round((freqs?.[k] || 0) * 100);
    if (pct >= 1) parts.push(`${pct}% ${shortAction(a)}`);
  });
  return parts.join(', ');
}

/** Hand names for a sentence: "AA, AKs, AKo" or "AA, AKs, AKo, KK, QQ + 4 more". */
export function handList(names, max = 6) {
  if (names.length <= max) return names.join(', ');
  return `${names.slice(0, max - 1).join(', ')} + ${names.length - (max - 1)} more`;
}

function betShade(amount, pot) {
  const pct = pot > 0 ? (amount / pot) * 100 : 100;
  if (pct <= 40) return BET_SHADES.small;
  if (pct <= 80) return BET_SHADES.medium;
  if (pct <= 135) return BET_SHADES.large;
  return BET_SHADES.overbet;
}

function stepEq(a, b) {
  if (!a || !b || a.type !== b.type) return false;
  return a.type === 'action' ? a.index === b.index : a.card === b.card;
}
function isPrefix(a, b) {
  return a.length <= b.length && a.every((s, i) => stepEq(s, b[i]));
}

/** Earlier decisions a freeze-earlier lock would still freeze: action steps
 *  on the line whose node (the prefix BEFORE the step, as freeze_line walks
 *  it) carries no lock. Pure so the per-ancestor rule is testable: a lock at
 *  the node being viewed must never make its ancestors look locked. */
export function freezeableAncestors(path, pathLabels, board, isLocked, isOwn = () => true) {
  let n = 0;
  for (let i = 0; i < path.length; i++) {
    if (path[i].type !== 'action') continue;
    // only the locked player's own decisions, when the server keeps just those
    if (!isOwn(i)) continue;
    const prefix = pathLabels.slice(0, i);
    const desc = prefix.length ? `${board} ${prefix.join(' > ')}` : `${board} root`;
    if (!isLocked(desc)) n++;
  }
  return n;
}

const valueTip = browser => evTip(evMode(browser.currentSpot?.()), browser.np);

/** Tooltips of the modes that name the opposition: [two players, more]. */
const MODE_TIPS = {
  eq: [
    "Equity at showdown vs the opponent's current range if all betting stopped. Compare with EV to see which hands over/under-realize their equity.",
    'Equity at showdown against the current ranges of the players still in the hand, if all betting stopped. Compare with EV to see which hands over/under-realize their equity.',
  ],
  exploit: [
    'The best play for the player whose hands are showing, against the other player as that player plays now, locks included. It needs no solve. Lock how someone plays, then read here what beats it. The number is what each hand gains.',
    'The best play for the player whose hands are showing, against the other players as they play now, locks included. It needs no solve. The number is what each hand gains.',
  ],
  why: [
    'Why each hand bets: what the bet gains over a check, split into value, bluff, denial and draw. The colored part of a hand is how often it bets. Hover a hand for its gains and costs.',
    'Why each hand bets: what the bet gains over a check when both players fold, when one stays in and when both do. The colored part of a hand is how often it bets. Hover a hand for the numbers.',
  ],
};

/** The server level that came with the turn and river reports of three players. */
const THREE_STREET_LEVEL = 70;

export class Browser {
  constructor(els, hooks = {}) {
    this.els = els;
    /** The app's persistent failure surface (app.js reportError); falls back to
     *  a toast when the browser is constructed on its own. */
    this.onError = hooks.onError || null;
    this.currentSpot = hooks.currentSpot; // the open solve, even if SETUP has changed
    this.nothingOpen = hooks.nothingOpen; // is there nothing to browse?
    this.recheck = hooks.recheck;         // ask the server again what it holds
    this.waiting = false;  // opened with nothing to read: app.js reads as soon as there is
    this.phone = null;     // the phone's page (phone_browse.js) while it is on: `draw` after each part is painted
    this.path = [];        // the node currently VIEWED (a prefix of `line`)
    this.line = [];        // the full navigated line (cursor can sit anywhere on it)
    this.lineHistory = null; // cached node history for the whole line (ribbon source)
    this.preflop = null;   // {oop, ip, potBb, effStackBb, segments} from preflop study setup, else null
    this.seats = null;     // seat names of a multiway spot, in the order they act
    this.positions = null; // [first, last] position names of a two-player spot, else null
    this.view = null;
    // LOCKS ON / OFF (switchLocks): the decision on screen in the solve and as
    // it was before the locks. `view` is one of them.
    this.solved = null;
    this.before = null;
    this.locksOff = false;
    this.modeOn = null;    // EXPLOIT or WHY, which read the solve: back with ON
    this.peeked = false;   // where the switch goes back to when L is let go
    this.sizes = null;     // a decision solved again with other bet sizes is on screen (showSizes)
    // a solve that is running (followSolve): its last status and its aim; how
    // accurate it was when what is on screen was read (`shown`), how many
    // solves had ended by then, when that was and how long it took; the last
    // read, how many are not answered yet and a wait for the next
    this.live = { st: null, target: null, shown: null, ended: null, last: 0, took: 0, read: null, reading: 0, timer: null };
    this._refreshGen = 0;  // serializes overlapping /api/node refreshes (stale-response guard)
    this._nodeCache = new Map(); // cached NodeView replies keyed by solve/state + path (when idle)
    this._nodeCacheTag = null;
    this._lastLocksMoved = null;
    this._prefetchGen = 0;
    this._keptEra = 0; // one more with every clearNodeCache
    this._prefetchTimer = null;
    this._prefetchInFlight = null; // { key, promise }
    this.lockHistory = null; // server's lock undo/redo stacks (labels), see setLockHistory
    this.lockStepBusy = false;
    // Lock option: also freeze the earlier decisions on the line. On by
    // default — a lock below the root otherwise shifts earlier play silently.
    this.freezeLine = true;
    try {
      const saved = localStorage.getItem('gtopen.freezeLine');
      if (saved != null) this.freezeLine = saved === '1';
    } catch { /* storage off */ }
    // The lock box is folded away under its heading until it is opened; the
    // choice is remembered across reloads.
    this.lockOpen = false;
    try { this.lockOpen = localStorage.getItem('gtopen.lockOpen') === '1'; } catch { /* storage off */ }
    // Hands picked in the grid for the lock box (cells "i,j" at the viewed
    // node), the numbers typed there, and the list of every lock.
    this.lockSel = new Set();
    this.lockSelAt = '';
    this.lockDraft = null;      // { at, vals }: typed numbers survive re-renders
    this.lockScope = 'range';   // with filters on and nothing picked: 'range' | 'filtered'
    this.locksView = null;      // GET /api/locks/list; null against an older server
    this.serverLevel = null;    // what the running server can do (see version.js)
    if (els.subgame) this.subgame = new Subgame(els.subgame, changed => {
      this.onSubgameChange?.(changed);
      if (changed) { this.clearNodeCache(); this.refresh(); } // current cursor, including its EV, WHY and best response
    });
    api.version().then(v => {
      this.serverLevel = v?.server_level ?? 0;
      if (this.view && this.multiway) { this.renderActions(); this.renderVillainLocks(); }
      if (this.view && !this.loadingNode) this.subgame?.node(this.view, this.viewPath, this.serverLevel, this.currentSpot?.());
      if (this.view) this.renderHandsPanel(); // the RUNOUTS tab needs a server that has the map
    }).catch(() => {
      this.serverLevel = 0;
      if (this.view && this.multiway) this.renderActions();
    });
    this.lockLabels = [];       // GET /api/locks labels (one per locked node)
    this.lockCells = new Map(); // node label -> cells its per-hand lock covers
    try {
      // the server's lock label names only the combo COUNT, so remember which
      // cells this tab locked (validated against /api/locks on every refresh)
      for (const [at, cells] of JSON.parse(sessionStorage.getItem('gtopen.lockCells') || '[]')) {
        this.lockCells.set(at, new Set(cells));
      }
    } catch { /* storage off */ }
    this.pendingLockEdits = 0;  // lock/fit edits since the last finished solve
    this._pendingBase = null;   // solves ended when those edits were made (solvesEnded)
    this._pendingGen = 0;
    this.panelBusy = false;     // pointer/focus inside the filters/blockers panel
    this.loadingNode = false;   // a /api/node fetch is in flight (not "no spot")
    this.player = 0;     // matrix viewpoint
    this.mode = 'strategy';
    this.exploit = null;          // /api/exploit payload for EXPLOIT mode
    this._exploitHands = null;    // view-shaped cache of exploit.hands
    this._exploitLoading = false;
    this._exploitGen = 0;         // bumped whenever a cached BR becomes stale (see loadExploit)
    this.why = null;              // the finished /api/why answer for the decision shown (WHY view)
    this._whyAsk = null;          // the WHY request in flight, or the one that failed
    this.comboRows = false; // orientation: false = Horizontal (combined bar), true = Vertical (per-combo columns)
    this.fillMode = 'normalized'; // 'normalized' | 'range' | 'full'
    this.selectedCell = null; // pinned by click
    this.hoverCell = null;    // transient mouse-over
    this.handsTab = 'hands';
    this.runouts = new RunoutMap({ ask: (...at) => api.handRunouts(...at, this.locksOff), go: path => this.navigate(path) });
    // Filters tab state (persists across navigation)
    this.filterMode = 'include';
    this.filterCats = new Set();  // made/draw/eq bucket keys
    this.filterSuits = new Set(); // s0..s3 (suited), o0..o3 (offsuit containing)
    this.filterPreview = null;    // hovered filter: {type:'cat'|'suit', key}
    this.actionFilter = null;     // selected action tile -> grid shows its range
    this.buildMatrix();
    this.buildBrowseChrome();
    if (this.els.eqCanvas) {
      this.els.eqCanvas.addEventListener('mousemove', e => {
        const r = this.els.eqCanvas.getBoundingClientRect();
        const x = (e.clientX - r.left - EQ_M.L) / (r.width - EQ_M.L - EQ_M.R);
        this.eqHoverX = Math.max(0, Math.min(1, x));
        this.drawEquityChart();
      });
      this.els.eqCanvas.addEventListener('mouseleave', () => {
        this.eqHoverX = null;
        this.drawEquityChart();
      });
    }
    if (this.els.handsTabs) {
      this.els.handsTabs.querySelectorAll('.htab').forEach(b =>
        b.addEventListener('click', () => {
          this.handsTab = b.dataset.v;
          this.els.handsTabs.querySelectorAll('.htab').forEach(x =>
            x.classList.toggle('active', x.dataset.v === this.handsTab));
          this.renderHandsPanel();
        }));
    }
    // action-history ribbon scrolling: arrows, mouse wheel, and arrow refresh
    if (this.els.histLeft) {
      const step = () => Math.max(140, this.els.history.clientWidth * 0.7);
      this.els.histLeft.addEventListener('click', () =>
        this.els.history.scrollBy({ left: -step(), behavior: 'smooth' }));
      this.els.histRight.addEventListener('click', () =>
        this.els.history.scrollBy({ left: step(), behavior: 'smooth' }));
      this.els.history.addEventListener('scroll', () => {
        // (the line slid to its decision and the deck opened after that: no reason to close it)
        if (this.deckPop && this.els.history.scrollLeft !== this.deckPop.slid) this.closeDeck();
        this.updateHistNav();
      });
      this.els.history.addEventListener('wheel', e => {
        // let a vertical wheel scroll the ribbon horizontally
        if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
          this.els.history.scrollLeft += e.deltaY;
          e.preventDefault();
        }
      }, { passive: false });
      window.addEventListener('resize', () => {
        if (this.np === 4) revealHistoryStep(this.els.history);
        this.updateHistNav();
      });
    }
    window.addEventListener('resize', () => this.drawEquityChart());
    // the words of WHY in the cells go by the room there is
    if (typeof ResizeObserver !== 'undefined') {
      new ResizeObserver(() => {
        if (this.view && this.effMode() === 'why' && this.whyRoom() !== this.whyLetters) this.renderMatrix();
      }).observe(this.els.matrix);
    }
    // the keys that walk the line
    this.walk = walkByKeys({
      shown: () => !!this.view && this.onScreen(),
      busy: () => this.loadingNode,
      press: key => this.pressKey(key),
      hold: (key, down) => this.holdKey(key, down),
    });
    // the deck under a box of the line closes on a click anywhere else
    document.addEventListener('click', e => { if (!e.target.closest?.('#hist-deck, .hist-deal')) this.closeDeck(); }, true);
    // Ctrl+Z = undo a lock, Escape = close the deck, else unpin
    document.addEventListener('keydown', e => {
      const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || '');
      if (!this.onScreen() || typing || !this.view) return;
      // Ctrl/Cmd+Z undoes the last lock edit; +Shift (or Ctrl+Y) redoes it
      const mod = (e.ctrlKey || e.metaKey) && !e.altKey, key = pressed(e);
      if (mod && (key === 'Z' || key === 'Y')) {
        e.preventDefault();
        this.stepLockHistory(key === 'Y' || e.shiftKey ? 'redo' : 'undo');
      } else if (e.key === 'Escape' && this.deckPop) {
        this.closeDeck();
      } else if (e.key === 'Escape' && (this.selectedCell || this.lockSel.size)) {
        this.selectedCell = null;
        this.lockSel.clear();
        this.renderMatrix();
        this.renderHandsPanel();
        this.drawEquityChart();
        if (this.view.node_type === 'action') this.renderActions();
      }
    });
  }

  buildMatrix() {
    const m = this.els.matrix;
    m.innerHTML = '';
    this.cells = [];
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const info = cellInfo(i, j);
        const cell = document.createElement('div');
        cell.className = 'cell';
        cell.dataset.i = i; cell.dataset.j = j;
        cell.tabIndex = (i === 0 && j === 0) ? 0 : -1; // roving tab stop
        cell.setAttribute('role', 'button');
        cell.setAttribute('aria-label', info.label);
        cell.setAttribute('aria-pressed', 'false');
        cell.innerHTML = `<div class="bars"></div><div class="fill"></div>` +
          `<div class="tag">${info.label}</div><div class="sub"></div>` +
          `<i class="lk-mark" aria-hidden="true" style="position:absolute;top:3px;right:4px;` +
          `width:6px;height:6px;border-radius:50%;display:none;z-index:4;pointer-events:none"></i>`;
        // press = pick (or pin); keep the button down and move to pick several
        cell.addEventListener('mousedown', e => {
          if (e.button !== 0) return;
          const was = this.lockSel.has(`${i},${j}`);
          this.selectCell(i, j);
          this.dragPick = this.canPickHands() ? { add: !was } : null;
        });
        cell.addEventListener('mouseenter', e => {
          if (this.phone) return; // the tapped hand is the one it shows
          if (this.dragPick && (e.buttons & 1)) this.pickCell(i, j, this.dragPick.add);
          this.hoverCell = [i, j];
          this.renderHandsPanel(); // flips FILTERS/BLOCKERS to HANDS while hovering
          this.drawEquityChart();
          if (!this.finger) this.showHandPop(i, j, cell);
        });
        // keyboard: focus shows the same hand the pointer would (the ring
        // round it is the grid's `keys` class, set below)
        cell.addEventListener('focus', () => {
          if (this.phone) return;
          this.hoverCell = [i, j];
          this.renderHandsPanel();
          this.drawEquityChart();
        });
        cell.addEventListener('blur', () => {
          if (document.activeElement?.closest?.('.matrix')) return;
          this.hoverCell = null;
          this.renderHandsPanel();
          this.drawEquityChart();
        });
        m.appendChild(cell);
        this.cells.push(cell);
      }
    }
    // arrow keys move the roving tab stop, Enter/Space pins the cell (the
    // mouse-free route into the per-hand lock editor)
    m.addEventListener('keydown', e => {
      const cell = e.target.closest?.('.cell');
      if (!cell || cell.parentElement !== m) return;
      const i = +cell.dataset.i, j = +cell.dataset.j;
      const delta = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
      // a click on a hand focuses it too, but without the ring ← and → go along the line
      if (delta?.[1] && !m.classList.contains('keys')) return;
      if (delta || e.key === 'Enter' || e.key === ' ') m.classList.add('keys');
      if (delta) {
        e.preventDefault();
        this.focusCell(Math.max(0, Math.min(12, i + delta[0])), Math.max(0, Math.min(12, j + delta[1])));
      } else if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        this.selectCell(i, j);
        this.focusCell(i, j);
      }
    });
    // The ring round the focused hand is for the keyboard only (class `keys`
    // on the grid: Tab, the arrows, Enter or Space turn it on, a mouse press
    // turns it off). A mouse press focuses the hand too, and a ring there hid
    // the lock colour of the hand just picked and stayed on after the hand was
    // let go. `:focus-visible` will not do: after a click any key, Esc or
    // Shift, makes it match the clicked hand.
    document.addEventListener('keydown', e => { if (e.key === 'Tab') m.classList.add('keys'); }, true);
    document.addEventListener('mousedown', () => m.classList.remove('keys'), true);
    m.style.userSelect = 'none'; // dragging over hands picks them, not their text
    window.addEventListener('mouseup', () => { this.dragPick = null; });
    m.addEventListener('mouseleave', () => {
      this.hoverCell = null;
      this.renderHandsPanel(); // reverts to FILTERS/BLOCKERS when leaving the grid
      this.drawEquityChart();
      this.hideHandPop();
    });
    this.watchFinger();
  }

  /** The popup of a hand for a finger, which cannot hover: a tap on the hand
   *  opens it, and the same hand again, the popup itself, a tap elsewhere or a
   *  scroll closes it. With the lock box open the taps pick hands for that, and
   *  a popup would lie over the next ones. */
  watchFinger() {
    const m = this.els.matrix;
    let was = null; // the hand whose popup was open as the finger came down
    // (the mouse's events come after a tap too, so they do not tell)
    for (const type of ['pointerover', 'pointerdown']) {
      document.addEventListener(type, e => { this.finger = e.pointerType === 'touch'; }, true);
    }
    document.addEventListener('pointerdown', e => {
      was = this.popCell;
      if (this.finger && !m.contains(e.target) && !this.handPop?.contains(e.target)) this.hideHandPop();
    }, true);
    m.addEventListener('click', e => {
      const cell = this.finger && e.target.closest('.cell');
      if (!cell) return;
      if (cell === was || (this.lockOpen && this.canPickHands())) this.hideHandPop();
      else this.showHandPop(+cell.dataset.i, +cell.dataset.j, cell);
    });
    window.addEventListener('scroll', () => { if (this.finger) this.hideHandPop(); }, true);
  }

  /** Move the matrix's single tab stop and focus that cell. */
  focusCell(i, j) {
    const cell = this.cells?.[i * 13 + j];
    if (!cell) return;
    this.cells.forEach(c => { c.tabIndex = -1; });
    cell.tabIndex = 0;
    cell.focus();
  }

  /** Browse-owned chrome: pending-lock bar and the filtered-share line. Built
   *  here so every element the view reads has one owner. */
  buildBrowseChrome() {
    // a button held down (a click, a drag over the grid): no repaint under it
    window.addEventListener('pointerdown', () => { this._pressed = true; }, true);
    for (const ev of ['pointerup', 'pointercancel', 'blur']) {
      window.addEventListener(ev, () => { this._pressed = false; }, true);
    }
    this.els.empty?.querySelector('button').addEventListener('click', () =>
      document.querySelector('.tab[data-tab="setup"]')?.click());
    if (this.els.legend?.after) {
      this.filterStateEl = document.createElement('div');
      this.filterStateEl.style.cssText =
        'display:none;align-items:center;gap:8px;font-size:11px;color:var(--ink-dim);margin-top:6px';
      this.els.legend.after(this.filterStateEl);
    }
    if (this.els.matrix?.before) {
      // one line right above the grid, shown while the solve on screen is
      // older than the locks (see renderStaleNote)
      this.staleNote = document.createElement('div');
      this.staleNote.className = 'stale-note';
      this.staleNote.setAttribute('role', 'status');
      this.staleNote.style.display = 'none';
      this.staleNote.addEventListener('click', e => { if (e.target.closest('button')) solveAgain(); });
      this.els.matrix.before(this.staleNote);
      // the same line while a solve is running (see followSolve)
      this.liveNoteEl = document.createElement('div');
      this.liveNoteEl.className = 'stale-note live';
      this.liveNoteEl.style.display = 'none';
      this.els.matrix.before(this.liveNoteEl);
      // and while other bet sizes than the solve's are shown (see showSizes)
      this.sizesNote = document.createElement('div');
      this.sizesNote.className = 'stale-note sizes';
      this.sizesNote.setAttribute('role', 'status');
      this.sizesNote.style.display = 'none';
      this.els.matrix.before(this.sizesNote);
    }
    const host = document.getElementById('view-browse');
    const top = host?.querySelector('.browse-top');
    if (host && top) {
      // the list of locks: who, where, what — and what to do next. It sits on
      // the HANDS OF line, after the view switches, so it costs no row of its own
      this.locksBar = document.createElement('div');
      this.locksBar.className = 'locks-bar';
      this.locksBar.style.display = 'none';
      this.browseTop = top;
      const modes = top.querySelector('.browse-modes');
      if (modes) modes.after(this.locksBar); else top.prepend(this.locksBar);
    }
    // A filter/blocker edit must survive the pointer passing over the grid:
    // keep the hover-flip off while the panel holds the pointer or the keyboard.
    const content = this.els.handsContent;
    if (content) {
      const enter = () => { this.panelBusy = true; };
      const leave = () => {
        if (content.contains(document.activeElement) || content.matches(':hover')) return;
        this.panelBusy = false;
        this.renderHandsPanel();
      };
      content.addEventListener('pointerenter', enter);
      content.addEventListener('pointerleave', leave);
      // Hover preview: while the pointer is on a filter row, a suit button or
      // a WHY row the grid shows that group's combos only. Listened for here,
      // on the panel itself: a click rebuilds the rows under the pointer, and
      // a row that is replaced never gets its mouseleave.
      content.addEventListener('mouseover', e => {
        const row = e.target.closest?.('.filter-row, .why-row[data-key], .cmp-row[data-key]');
        const btn = row ? null : e.target.closest?.('.suit-btn');
        this.setFilterPreview(row ? { type: 'cat', key: row.dataset.key }
          : btn ? { type: 'suit', key: btn.dataset.suit } : null);
      });
      content.addEventListener('mouseleave', () => this.setFilterPreview(null));
      // A WHY row is a filter too: a click keeps its kind of hand on, as a
      // click on a FILTERS row does. On the panel, because a repaint of the
      // WHY tab that changes nothing leaves its rows as they are.
      content.addEventListener('click', e => {
        const row = e.target.closest?.('.why-row[data-key], .cmp-row[data-key]');
        if (!row) return;
        const k = row.dataset.key;
        if (this.filterCats.has(k)) this.filterCats.delete(k);
        else this.filterCats.add(k);
        this.applyFilters();
      });
      // A combo of the pinned hand opens on every turn and river to come. On
      // the press, as in the grid: the grid lets go of the focus then, the
      // tiles are painted anew, and a click on the old ones never comes.
      content.addEventListener('mousedown', e => {
        const tile = e.button === 0 && e.target.closest?.('.hand-tile[data-combo]');
        if (!tile || !this.runoutsShow()) return;
        // a finger reads the numbers of a tile's blocks with a tap: only the hand's name leads on
        if (this.finger && e.target.closest('[data-tip]') !== tile) return;
        this.runouts.picked = tile.dataset.combo;
        this.handsTab = 'runouts';
        this.renderHandsPanel();
      });
      content.addEventListener('focusin', enter);
      // defer: during focusout the browser has not moved focus to the next
      // control yet, and rebuilding the panel here would drop it
      content.addEventListener('focusout', () => setTimeout(leave, 0));
    }
  }

  /** No solve is open: say what to do, in place of the parts that would be
   *  empty (CSS hides them). Not before the server said what it holds, and not
   *  while a solve is being built, opened or read. */
  renderEmptyState() {
    const empty = !this.view && !this.loadingNode && !!this.nothingOpen?.();
    if (empty) this.waiting = true;
    this.els.empty?.classList.toggle('hidden', !empty);
    this.els.empty?.parentElement.classList.toggle('no-solve', empty);
    if (this.filterStateEl && !this.view) this.filterStateEl.style.display = 'none';
  }

  /** Matched share of the reach in the range under the active filters, and
   *  whether anything matched at all. Null when no filter is on. */
  filterShare() {
    if (!this.view || !this.filtersActive()) return null;
    const p = this.player;
    const hands = this.handsFor(p);
    let matched = 0, total = 0, any = false;
    hands.forEach((h, hi) => {
      if (!(h.reach > 1e-9)) return;
      total += h.reach;
      if (this.handMatches(p, hi)) { matched += h.reach; any = true; }
    });
    return { share: total > 0 ? matched / total : 0, any };
  }

  renderFilterState() {
    const el = this.filterStateEl;
    if (!el) return;
    const fs = this.filterShare();
    el.innerHTML = '';
    if (!fs) { el.style.display = 'none'; return; }
    el.style.display = 'flex';
    const txt = document.createElement('span');
    if (!fs.any) {
      txt.textContent = 'showing 0% of range — no hands match';
      const clear = document.createElement('button');
      clear.className = 'btn ghost xs';
      clear.textContent = 'clear filters';
      clear.addEventListener('click', () => {
        this.filterCats.clear();
        this.filterSuits.clear();
        this.applyFilters();
      });
      el.append(txt, clear);
      return;
    }
    const pct = fs.share * 100;
    txt.textContent = `showing ${pct < 10 ? pct.toFixed(1) : Math.round(pct)}% of range`;
    el.appendChild(txt);
  }

  /** Record a lock/fit edit: the displayed strategy is stale until the next
   *  solve, and the list of locks says so until one has run. */
  noteLockEdit() {
    this.clearNodeCache();
    this.switchLocks(false);
    this.leaveSizes(); // they were worked out without this lock
    this.subgame?.reset();
    this.pendingLockEdits += 1;
    // the last status is from before this lock and says nothing of what is read next
    const st = this.live.st;
    if (shownPct(st) != null) this.live.st = { ...st, shown_pct: null };
    if (this._pendingBase == null) {
      const gen = ++this._pendingGen;
      api.status().then(st => {
        if (gen === this._pendingGen && this._pendingBase == null) this._pendingBase = solvesEnded(st);
      }).catch(() => { /* no baseline: the note is still true */ });
    }
    this.onLockEdit?.(); // app.js resyncs the server's trust readout
    this.renderLocksBar();
  }

  /** Remove every lock. One Undo brings them all back. */
  async clearAllLocks() {
    try {
      const out = await api.locksClear();
      this.setLockHistory(out.history);
      this.lockCells.clear();
      this.saveLockCells();
      this.syncVillainLocked(out.history);
      this.noteLockEdit();
      toast('all locks cleared (Undo brings them back)');
      this.renderVillainLocks();
      await this.refresh();
    } catch (e) { this.fail(e); }
  }

  /** Remove one lock from the list, wherever the grid is. */
  async removeLock(l) {
    try {
      const out = await api.unlock(l.path);
      this.setLockHistory(out.history);
      this.forgetLockCells(l.label);
      this.noteLockEdit();
      toast('lock removed');
      await this.refresh();
    } catch (e) { this.fail(e); }
  }

  /** The list of locks on the HANDS OF line: one chip per locked decision
   *  (who, where, what), click to go there, x to remove. A player model that
   *  is on comes first, as one chip for all its decisions; trust the read
   *  hangs off that chip (trust.js). After a lock change the list also says
   *  the solve is older than the locks and offers to solve again (the instant
   *  answer is the EXPLOIT view, which has its own button). */
  renderLocksBar() {
    this.renderStaleNote();
    const bar = this.locksBar;
    if (!bar) return;
    const lv = this.locksView;
    const labels = this.lockLabels || [];
    const profile = lv?.profile || [0, 0];
    const count = this.lockCount();
    const pending = this.pendingLockEdits > 0;
    const solve = this.solveInfo?.() || { label: 'RE-SOLVE', drift: false, running: false };
    const shown = !!this.view && (count > 0 || pending);
    // the line stays in view while the page scrolls, as long as it carries locks
    this.browseTop?.classList.toggle('has-locks', shown);
    // a model that is on is the chip here, not a second button beside it
    const models = profile.map((n, p) => (shown && lv && n && this.modelOn(p) ? this.seatModel(p) : null));
    if (String(models.map(Boolean)) !== String(this._modelChips)) {
      this._modelChips = models.map(Boolean);
      this.renderVillainLocks();
    }
    if (!shown) {
      bar.style.display = 'none';
      bar.innerHTML = '';
      this._locksBarKey = null;
      return;
    }
    // Trust the read hangs off the model's chip (heads-up only), also when this
    // page does not know the model by name (a save opened in another browser).
    const dialFor = !this.multiway && shown && lv && this.villainLocked !== null && profile[this.villainLocked]
      ? this.villainLocked : null;
    const dial = dialFor !== null ? this.modelDial?.() || null : null;
    // repaint only on a real change: this runs on every status poll, and a
    // rebuilt bar would drop the tooltip or the focus the user has on it
    const onOff = this.lockSwitch();
    const key = JSON.stringify([onOff, lv, lv ? null : labels, pending, solve, this.path, this.player,
      this.villainLocked, dial?.label, models.map(m => m?.name), [...this.lockCells].map(([at, cells]) => [at, cells.size])]);
    // open or closed, on or off is set on the button as it stands: one rebuilt
    // under the pointer would leave its tooltip behind
    const syncOpen = () => {
      for (const b of bar.querySelectorAll('.lb-seg button')) {
        const on = (b.dataset.v === 'off') === this.locksOff;
        b.classList.toggle('active', on);
        b.setAttribute('aria-pressed', on ? 'true' : 'false');
      }
      const main = bar.querySelector('.lb-chip.model .lb-go');
      if (!main || !dial) return;
      main.setAttribute('aria-expanded', dial.open ? 'true' : 'false');
      if (dial.open) delete main.dataset.tip; // the open box says it all, and the tip would cover it
      else main.dataset.tip = main._tip;
    };
    if (key === this._locksBarKey) { syncOpen(); return; }
    this._locksBarKey = key;
    bar.style.display = 'flex';
    bar.innerHTML = '';
    const head = document.createElement('span');
    head.className = 'lb-head';
    head.textContent = 'LOCKS';
    bar.appendChild(head);
    if (onOff) bar.appendChild(this.lockSwitchButtons(onOff));

    const here = JSON.stringify(this.path);
    const chip = (text, tip, { current = false, go = null, remove = null, removeTip = '', model = false } = {}) => {
      const c = document.createElement('span');
      c.className = 'lb-chip' + (current ? ' current' : '') + (model ? ' model' : '');
      const main = document.createElement(go ? 'button' : 'span');
      main.className = 'lb-go';
      if (go) { main.type = 'button'; main.addEventListener('click', go); }
      main._tip = tip;
      main.textContent = text;
      main.dataset.tip = tip;
      c.appendChild(main);
      if (remove) {
        const x = document.createElement('button');
        x.type = 'button';
        x.className = 'lb-x';
        x.textContent = '×';
        x.setAttribute('aria-label', `remove: ${text}`);
        x.dataset.tip = removeTip;
        x.addEventListener('click', remove);
        c.appendChild(x);
      }
      bar.appendChild(c);
    };
    if (lv) {
      profile.forEach((n, p) => {
        if (!n) return;
        const who = this.posLabel(p);
        const v = models[p];
        const remove = () => (v
          ? this.toggleVillainLock(p, v)
          : this.clearProfileLocks(this.multiway ? p : null));
        const removeTip = `Remove the player model from ${who}. Your own locks stay.`;
        if (v) {
          // the model this page turned on: its chip also opens trust the read
          chip(`\u{1F512} ${who} = ${v.name}${dial ? ` \u00b7 ${dial.label} \u25be` : ''}`,
            `Every ${who} decision after the flop is locked to ${v.name}: ${n} decisions, at the model's bet, fold and raise rates.` +
            (dial ? ' Click for trust the read and SWEEP.' : ''), {
              model: true, go: dial ? () => this.onModelChip?.() : null, remove, removeTip,
            });
          return;
        }
        const own = dialFor === p ? dial : null;
        chip(`${who} · every decision · plays like a player model${own ? ` \u00b7 ${own.label} \u25be` : ''}`,
          `${n} of ${who}'s decisions are locked to the model's bet, fold and raise rates.` +
          (own ? ' Click for trust the read and SWEEP.' : ''), {
            model: !!own, go: own ? () => this.onModelChip?.() : null, remove, removeTip,
          });
      });
      for (const l of lv.locks) {
        const who = this.posLabel(l.player);
        const what = l.kind === 'kept' ? 'kept as solved' : lockMix(l.actions, l.freqs);
        const cells = [...(this.lockCells.get(l.label) || [])]
          .map(k => cellInfo(...k.split(',').map(Number)).label);
        let tip = `${who}, ${lockWhere(l.line)}: ${what}.`;
        if (cells.length) tip += ` You set ${handList(cells, 12)}; ${who}'s other hands play as they did then.`;
        if (l.kind === 'kept') tip += ` Held the way the solve had it, because it leads to another of ${who}'s locks.`;
        if (l.kind === 'fit') tip += ' The result of a "Least exploitable" lock.';
        const isHere = l.path && JSON.stringify(l.path) === here;
        tip += isHere ? ' You are looking at it.' : l.path ? ' Click to go to this decision.' : '';
        const some = cells.length && l.kind === 'manual' ? `${cells.length} hand${cells.length === 1 ? '' : 's'} set · ` : '';
        chip(`${who} · ${lockWhere(l.line)} · ${some}${what}`, tip, {
          current: isHere,
          go: l.path && !isHere ? () => this.navigate(l.path) : null,
          remove: l.path ? () => this.removeLock(l) : null,
          removeTip: 'Remove this lock. The other locks stay.',
        });
      }
    } else {
      // an older server only names the locks: restart GTOpen for the full list
      for (const l of labels) chip(l, 'Restart GTOpen to jump to a lock or remove it from here.');
    }
    if (!count) {
      const none = document.createElement('span');
      none.className = 'lb-note';
      none.textContent = 'none';
      bar.appendChild(none);
    } else if (lv && count > 1) {
      const all = document.createElement('button');
      all.type = 'button';
      all.className = 'btn ghost xs';
      all.textContent = 'clear all';
      all.dataset.tip = 'Remove every lock. One Undo brings them all back.';
      all.addEventListener('click', () => this.clearAllLocks());
      bar.appendChild(all);
    }
    syncOpen();
    if (!pending || solve.running) { this.onLocksBar?.(); return; }
    // the next step after a lock change sits with the locks; the grid itself
    // says that it is out of date (renderStaleNote)
    const next = document.createElement('span');
    next.className = 'lb-next';
    {
      const again = document.createElement('button');
      again.type = 'button';
      again.className = 'btn sm' + (solve.drift ? ' ghost' : ' due');
      again.textContent = solve.label;
      again.dataset.tip = this.solveAgainTip(solve.drift);
      again.addEventListener('click', solveAgain);
      next.appendChild(again);
    }
    bar.appendChild(next);
    this.onLocksBar?.();
  }

  /** The tip of the button that solves again with the locks. */
  solveAgainTip(drift) {
    return drift
      ? 'Setup no longer matches the tree you locked, so solving builds a new tree and drops these locks. To keep them, put Setup back the way it was.'
      : `The solve on screen is from before your last lock change. Solve again with the locks in place, so ${this.multiway ? 'all players' : 'both players'} adjust around them.`;
  }

  /** How many locks there are; a player model that is on is one. */
  lockCount() {
    const lv = this.locksView;
    return lv ? lv.locks.length + (lv.profile || []).filter(Boolean).length : this.lockLabels?.length || 0;
  }

  /** What LOCKS ON / OFF can do now (without_locks.js). */
  lockSwitch() {
    return lockSwitch({
      level: this.serverLevel, locks: this.lockCount(), pending: this.locksPend(), here: !!this.before, st: this.live.st, sizes: !!this.sizes,
    });
  }

  lockSwitchButtons({ why }) {
    const seg = document.createElement('div');
    seg.className = 'seg lb-seg';
    seg.setAttribute('role', 'group');
    seg.setAttribute('aria-label', 'The play with your locks, or before them');
    const tips = switchTips({ st: this.live.st, key: !matchMedia('(hover: none)').matches });
    for (const v of ['on', 'off']) {
      const b = document.createElement('button');
      b.type = 'button';
      b.dataset.v = v;
      b.innerHTML = v === 'on' ? 'ON' : 'OFF<kbd class="with-keyboard">L</kbd>';
      b.dataset.tip = v === 'off' && why ? why : tips[v];
      // (greyed it still has to say why)
      if (v === 'off' && why) b.setAttribute('aria-disabled', 'true');
      b.addEventListener('click', () => this.switchLocks(v === 'off'));
      seg.appendChild(b);
    }
    return seg;
  }

  /** LOCKS ON / OFF: the decision on screen in the solve, or as it was before
   *  the locks. Nothing is solved and, as both came together, nothing is read. */
  switchLocks(off) {
    if (off === this.locksOff || (off && this.lockSwitch()?.why !== '')) return;
    this.setLocksOff(off);
    if (off && !this.before) { this.refresh({ same: true }); return; } // (it takes long to read, and was left out)
    const back = this.keepPlace();
    this.showPlay();
    back();
  }

  /** The switch alone, for a page that is painted next. */
  setLocksOff(off) {
    if (off === this.locksOff) return;
    this.locksOff = off;
    // these two read the solve
    if (off && (this.mode === 'exploit' || this.mode === 'why')) {
      this.modeOn = this.mode;
      this.mode = 'strategy';
    } else if (!off) {
      if (this.modeOn && this.mode === 'strategy') this.mode = this.modeOn;
      this.modeOn = null;
    }
    document.getElementById('view-browse')?.classList.toggle('locks-off', off);
    const panel = document.getElementById('panel-actions');
    panel?.querySelectorAll('.bs-browse').forEach(el => { el.inert = off; });
    panel?.toggleAttribute('data-tip-follow-pointer', off);
    if (off) panel?.setAttribute('data-tip', 'The play from before your locks. What is greyed here works on the solve itself: switch LOCKS back to ON to use it.');
    else panel?.removeAttribute('data-tip');
  }

  /** L held down: a quick look at the other one. */
  holdKey(key, down) {
    if (key !== 'L' || (down && this.lockSwitch()?.why !== '')) return false;
    if (down) this.peeked = this.locksOff;
    this.switchLocks(down ? !this.peeked : this.peeked);
    return true;
  }

  /** Paint the play the switch stands on. The tools for the solve itself stay
   *  as they are (see renderActions), so that nothing moves. */
  showPlay() {
    this.view = this.locksOff ? this.before : this.solved;
    this.indexHands();
    this.renderLocksBar();
    this.renderActions();
    this.renderPlay();
  }

  /** The same decision before the locks, where `view` shows what the locks
   *  changed: old numbers stand beside the new ones. */
  compared() {
    return this.view === this.before || this.sizes || this.locksPend() ? null : this.before;
  }

  /** A lock changed since what is on screen was solved, or nothing was solved
   *  yet (also once the trust level has moved). */
  locksPend() {
    return neverSolved(this.live?.st) || (this.pendingLockEdits > 0 && !this.subgame?.covers(this.viewPath));
  }

  /** Is the solve on screen older than the locks? True from a lock change
   *  until a solve has finished after it, or until the line on screen was solved
   *  further with them. EXPLOIT is never stale: it is worked out against the
   *  locks as they stand. Nor is a spot without a solve: it is NOT SOLVED. */
  staleSolve() {
    return !!this.view && this.mode !== 'exploit' && this.locksPend() && !neverSolved(this.live?.st);
  }

  /** Say at the grid itself that it shows the solve from before the last
   *  lock change, and which button fixes that. One line above the grid, a tag
   *  on the action panel's title and a mark on the two buttons it names: a
   *  small note at the far end of the LOCKS row was easy to miss, and the old
   *  ranges read as the answer to the lock. */
  renderStaleNote() {
    this.renderLiveNote();
    this.renderSizesNote();
    const note = this.staleNote;
    if (!note) return;
    const on = this.staleSolve();
    const solve = this.solveInfo?.() || { label: 'RE-SOLVE', drift: false, running: false };
    const lockedHere = !!this.view?.locked;
    const key = JSON.stringify([on, solve, lockedHere]);
    if (key === this._staleKey) return;
    this._staleKey = key;
    note.closest('.matrix-panel')?.classList.toggle('stale', on);
    this.els.actionsTitle?.classList.toggle('stale', on && !solve.running);
    this.els.segMode?.querySelector('button[data-v="exploit"]')?.classList.toggle('due', on && !solve.running);
    note.style.display = on ? 'flex' : 'none';
    if (!on) { note.innerHTML = ''; return; }
    let text;
    if (solve.refining) {
      text = `Solving one line further with your locks in place. Press <b>${solve.label}</b> afterwards for the whole spot.`;
    } else if (solve.running) {
      text = 'Solving again with your locks in place. The grid updates as it goes.';
    } else if (solve.drift) {
      text = 'This is from before your last lock change. Setup has changed too, so solving would build a new tree and drop the locks. ' +
        '<b>EXPLOIT</b> still shows the best reply to them now.';
    } else if (lockedHere) {
      text = `The locked play shows here, but the EVs are from before your last lock change. Press <b>${solve.label}</b> to update them.`;
    } else {
      text = `This is how it was solved before your last lock change. Press <b>${solve.label}</b> to solve with the locks, ` +
        'or <b>EXPLOIT</b> to see the best reply now.';
    }
    // (the desktop page has this button in the LOCKS row, close by)
    const again = solve.running || solve.refining ? ''
      : `<button type="button" class="btn sm ${solve.drift ? 'ghost' : 'due'} phone-only" data-tip="${this.solveAgainTip(solve.drift)}">${solve.label}</button>`;
    note.innerHTML = `<b class="sn-tag">${solve.running ? 'SOLVING' : 'OLD SOLVE'}</b><span>${text}</span>${again}`;
  }

  /** Drop a player model's locks when this page does not know which model made them. */
  async clearProfileLocks(player = null) {
    try {
      const out = await api.profileLocksClear(player);
      this.setLockHistory(out.history);
      this.syncVillainLocked(out.history);
      this.noteLockEdit();
      toast('player model removed');
      this.renderVillainLocks();
      await this.refresh();
    } catch (e) { this.fail(e); }
  }

  /** Clear the note once a solve has finished past the edits' baseline. (With
   *  two players for an older server only: see setLockHistory.)
   *  In multiway sessions, the server's `locks_moved` flag is checked on
   *  every refresh so loaded saves, multi-tab edits, stopped solves, and
   *  completed re-solves always stay in sync. */
  clearPendingAfterSolve() {
    if (!this.multiway && (!this.pendingLockEdits || this._pendingBase == null || this.lockHistory?.locks_moved !== undefined)) return;
    const base = this._pendingBase;
    const gen = this._refreshGen;
    api.status().then(st => {
      if (gen !== this._refreshGen) return;
      if (this.multiway && typeof st.locks_moved === 'boolean') {
        if (st.locks_moved) {
          if (!this.pendingLockEdits) {
            this.pendingLockEdits = 1;
            this._pendingBase = solvesEnded(st);
            this.renderLocksBar();
          }
          return;
        }
        if (this.pendingLockEdits && st.state !== 'running') this.locksSolved();
        return;
      }
      if (st.state === 'running' || solvesEnded(st) <= base) return;
      this.locksSolved();
    }).catch(() => {});
  }

  /** A solve has taken in the last lock edit: what it changed can be told. */
  locksSolved() {
    this.pendingLockEdits = 0;
    this._pendingBase = null;
    this.renderLocksBar();
    if (!this.compared()) return;
    this.renderTiles();
    this.renderEqStats();
  }

  // ----- lock composition -----

  /** The spot's root board: view.board includes cards dealt on the way here,
   *  but lock descriptions (like the server's path_description) start from the
   *  board the tree was built on. */
  rootBoard() {
    const dealt = (this.view?.history || []).filter(h => h.kind === 'card' && h.card).length;
    const cards = this.view?.board || [];
    return cards.slice(0, Math.max(0, cards.length - dealt)).join('');
  }

  /** The node's description in the server's own shape (see path_description in
   *  crates/solver): "<flop> root" or "<flop> Check > Bet 3.3". This is the
   *  "at" part the lock labels carry. */
  lockNodeLabel() {
    if (!this.view) return '';
    const board = this.rootBoard();
    return this.pathLabels?.length
      ? `${board} ${this.pathLabels.join(' > ')}`
      : `${board} root`;
  }

  /** Lock labels at the viewed node. GET /api/locks names the node itself (a
   *  manual lock stores its description); the *kind* of lock is only in the
   *  edit history (/api/locks/history), whose labels carry a "Lock …" prefix.
   *  Composed state: per-hand edits stack on an earlier range/solved/fit lock
   *  at the same node, so the history is walked back to that base. */
  lockSummary(at) {
    if (!at) return null;
    const raw = (this.lockLabels || []).filter(l => lockLabelAtNode(l, at));
    if (!raw.length) {
      if (at === this.lockNodeLabel() && this.view?.locked && this.lockHistory?.profile_players?.length) return { kind: 'profile', combos: 0 };
      return null;
    }
    const hist = (this.lockHistory?.undo || []).filter(h => editLabelAtNode(h, at));
    const cur = hist.length ? editKind(hist[0]) : null;
    if (cur && cur.kind !== 'none') {
      if (cur.kind !== 'hands') return cur;
      let combos = cur.combos;
      for (let i = 1; i < hist.length; i++) {
        const k = editKind(hist[i]);
        if (k.kind === 'hands') { combos += k.combos; continue; }
        if (k.kind === 'none') break;
        return { ...k, combos };
      }
      return { kind: 'hands', combos };
    }
    // locks whose kind is written into the label itself
    if (raw.some(l => l.startsWith(`${at} (least exploitable`))) return { kind: 'fit', combos: 0 };
    if (raw.some(l => l.startsWith(`${at} (frozen on the line to `))) return { kind: 'solved', combos: 0 };
    return { kind: 'other', combos: 0 };
  }

  /** Compact lock state for the panel head: "range + 6 combos", "solved", … */
  lockSummaryText(at, viewed = true) {
    const s = this.lockSummary(at);
    if (!s) {
      // `view.locked` describes the node on screen, not an earlier one
      if (!viewed || !this.view?.locked) return '';
      return this.lockHistory?.profile_players?.length ? 'player model' : 'locked';
    }
    const words = { range: 'whole range', solved: 'as solved', fit: 'whole range', profile: 'player model' };
    const base = words[s.kind] || 'locked';
    // hand classes this page set, when it remembers them; else the combo count
    const cells = this.lockedCellsAt(at).size;
    const some = cells ? `${cells} hand${cells === 1 ? '' : 's'}`
      : `${s.combos} combo${s.combos === 1 ? '' : 's'}`;
    if (s.kind === 'hands') return some;
    return s.combos ? `${base} + ${some}` : base;
  }

  /** Cells a per-hand lock covers: remembered from this page's edits, plus
   *  edit labels that name their combo ("Lock AsAh · …"). A class lock's
   *  combos are not in the label, so they are only marked while this page
   *  remembers the edit. */
  lockedCellsAt(at) {
    const out = new Set(at ? this.lockCells.get(at) || [] : []);
    if (!at) return out;
    for (const h of this.lockHistory?.undo || []) {
      if (!editLabelAtNode(h, at)) continue;
      if (editKind(h).kind !== 'hands') break; // an earlier base lock reset the node
      const m = h.match(/^Lock ([2-9TJQKA][cdhs][2-9TJQKA][cdhs]) · /);
      if (!m) continue;
      try {
        out.add(comboCell(cardFromString(m[1].slice(0, 2)), cardFromString(m[1].slice(2))));
      } catch { /* not a combo label */ }
    }
    return out;
  }

  rememberLockedCell([i, j], at = this.lockNodeLabel()) {
    if (!at) return;
    if (!this.lockCells.has(at)) this.lockCells.set(at, new Set());
    this.lockCells.get(at).add(`${i},${j}`);
    this.saveLockCells();
  }

  /** Drop a node's per-hand cell marks (whole-range lock, unlock, re-fit). */
  forgetLockCells(at) {
    if (this.lockCells.delete(at)) this.saveLockCells();
  }

  /** Keep only marks whose node still carries a lock. */
  pruneLockCells() {
    const labels = this.lockLabels || [];
    let changed = false;
    for (const at of [...this.lockCells.keys()]) {
      if (!labels.some(l => lockLabelAtNode(l, at))) { this.lockCells.delete(at); changed = true; }
    }
    if (changed) this.saveLockCells();
  }

  saveLockCells() {
    try {
      sessionStorage.setItem('gtopen.lockCells',
        JSON.stringify([...this.lockCells].map(([at, cells]) => [at, [...cells]])));
    } catch { /* storage off */ }
  }

  /** Repaint the head badge when the lock history (the composition source)
   *  arrives after the panel was first drawn. */
  paintLockBadge() {
    const el = this.els.actionList?.querySelector('[data-lock-summary]');
    if (!el) return;
    const text = this.lockSummaryText(this.lockNodeLabel());
    el.textContent = text;
    el.style.display = text ? '' : 'none';
  }

  /** Route an operation failure to the app's persistent error surface. Short
   *  validation prompts stay toasts (nothing failed yet); a failed request or
   *  lock edit must stay on screen with its retry. */
  fail(e, retry = null) {
    if (this.onError) this.onError(e, retry);
    else toast(e.message, true);
  }

  // ----- a solve that is running -----

  /** Told of every status read: the line over the grid says how accurate the
   *  numbers on it are, and they are read again as the solve gets better. */
  followSolve(st, target) {
    const live = this.live, pct = shownPct(st);
    const running = st.state === 'running';
    if (running && live.st?.state !== 'running') this.switchLocks(false); // what is new shows there
    // what was put aside is of the solve as it stood before this one
    if (running || (live.st && solvesEnded(st) !== solvesEnded(live.st))) this.clearNodeCache();
    Object.assign(live, { st, target });
    if (!st.without_locks?.kept) { // a solve without locks: it is gone
      this.switchLocks(false);
      this.before = null;
    }
    // nothing measured, or far worse than what was read: a lock or the trust
    // level moved, and what is on screen is from before that
    if (running && (pct == null || pct > 1.5 * live.shown)) live.shown = null;
    // (the read that ends a solve can wait, see handsFull)
    if (!running) this.clearPendingAfterSolve();
    this.renderLiveNote();
    const due = { pct, shown: live.shown, now: Date.now(), last: live.last, took: live.took, reading: live.reading, gpu: st.gpu };
    if (running && this.onScreen() && !this.sizes && rereadDue(due)) this.reread();
  }

  renderLiveNote() {
    const el = this.liveNoteEl;
    if (!el) return;
    const { st, target, shown, ended } = this.live;
    const even = neverSolved(st);
    // after a lock change the line about the locks stands there (renderStaleNote)
    const text = !st || !this.view || this.staleSolve() || this.sizes ? ''
      // (with another spot in SETUP the button would solve that one)
      : even ? `This spot is not solved yet: ${this.view.locked ? 'your lock shows here, but without one ' : ''}every action is played equally often.${this.solveInfo?.().drift ? '' : ' Press SOLVE.'}`
        : liveNote(st, target, shown, ended != null && solvesEnded(st) > ended);
    if (el._text === text) return;
    el._text = text;
    el.style.display = text ? 'flex' : 'none';
    el.classList.toggle('live', !even); // no answer yet: the warning's yellow, not the green of a solve
    const tag = even ? 'NOT SOLVED' : { running: 'SOLVING', done: 'SOLVED' }[st?.state] || 'STOPPED';
    el.innerHTML = text ? `<b class="sn-tag">${tag}</b><span>${esc(text)}</span>` : '';
  }

  onScreen() {
    return !!document.getElementById('view-browse')?.classList.contains('active');
  }

  /** In the middle of something a repaint would break: a button held down, a
   *  decision on its way, an open deck, or a box being typed in or a control the
   *  keyboard is on in one of the parts that are drawn anew. */
  handsFull() {
    if (this.loadingNode || this._pickerBusy || this.deckPop || this.dragPick || this._pressed) return true;
    const at = document.activeElement;
    return [this.els.actionList, this.els.cardPicker, this.els.handsContent, this.els.history]
      .some(el => el?.contains?.(at)) && at.matches(':focus-visible');
  }

  /** Read the decision on screen again without moving anything: the line, whose
   *  hands, the picked hand, filters, the tab, sort and scroll all stay. While
   *  the user is in the middle of something it waits. */
  reread() {
    clearTimeout(this.live.timer);
    this.live.timer = null;
    if (!this.onScreen()) return; // opening the tab reads the decision anyway
    // four players, and an older server: no line would say that what is on
    // screen is from before, and with four one read can take minutes
    if (this.live.st && !('shown_pct' in this.live.st)) this.refresh();
    else if (this.handsFull()) this.live.timer = setTimeout(() => this.reread(), 700);
    else this.refresh({ still: true });
  }

  // ----- other bet sizes at a decision (resize.js) -----

  /** Show a decision solved again with other sizes, on this page: the line up
   *  to it stays, and what comes after it is the new tree. `at`: { id, row,
   *  path, name } of the solved menu. The loaded solve is untouched. */
  showSizes(at) {
    this.switchLocks(false);
    const { line, lineHistory } = this.sizes || this;
    this.sizes = { ...at, line, lineHistory };
    this.line = at.path.slice();
    this.lineHistory = null;
    // these two read the loaded solve
    if (this.mode === 'exploit' || this.mode === 'why') this.mode = 'strategy';
    this.lockSel.clear();
    this.navigate(at.path.slice());
  }

  /** The loaded solve again, with the line as it was. What comes after the
   *  decision was the other tree's, so the page is at the decision then. */
  leaveSizes() {
    const at = this.sizes;
    if (!at) return;
    Object.assign(this, { sizes: null, line: at.line, lineHistory: at.lineHistory });
    if (isPrefix(at.path, this.path)) this.path = at.path.slice();
  }

  backToSolve() {
    if (!this.sizes) return;
    this.leaveSizes();
    this.refresh();
  }

  /** Say above the grid that it shows other sizes, with the way back. */
  renderSizesNote() {
    const el = this.sizesNote;
    if (!el) return;
    const text = this.sizes?.name || '';
    if (el._text === text) return;
    el._text = text;
    el.style.display = text ? 'flex' : 'none';
    el.innerHTML = text
      ? `<b class="sn-tag">OTHER SIZES</b><span>${esc(text)}, solved again from that decision with the ranges ${this.threeWay ? 'all three' : 'both'} players bring there.</span>` +
        '<button type="button" class="btn sm">BACK TO THE SOLVE</button>' : '';
    el.querySelector('button')?.addEventListener('click', () => this.backToSolve());
  }

  /** `still`: the same decision again (reread). Nothing the user set is touched,
   *  and the page goes on working on what it shows until the new numbers are
   *  there: only then does `_refreshGen` move, by which a lock that is being
   *  set knows whether the box it was typed in is still the one on screen.
   *  Reads are counted until they are answered, also those nobody waits for any
   *  more: they keep the server busy all the same (see rereadDue).
   *  `same`: the same decision on another card (dealCard). It has the same
   *  actions, so whose hands are shown and which action's stay as they are. */
  async refresh(how) {
    this.live.reading++;
    try { return await this.readNode(how); } finally { this.live.reading--; }
  }

  async readNode({ still = false, same = false } = {}) {
    still = still && !!this.view;
    this.waiting = false;
    same = same || still;
    // a step back to before the decision leaves the other sizes behind
    if (this.sizes && !isPrefix(this.sizes.path, this.path)) this.leaveSizes();
    const sizes = this.sizes;
    const live = this.live, began = Date.now(), era = this._keptEra;
    const fetchPath = this.path.slice();
    if (!still) this.cancelPrefetch();
    const canCache = !still && live.st?.state !== 'running';
    const cacheKey = canCache ? this.nodeCacheKey(fetchPath, sizes) : null;
    const hit = cacheKey ? this._nodeCache?.get(cacheKey) : null;
    const useHit = !!hit && (sizes || !this.locksOff || !(this.serverLevel >= WITHOUT_LOCKS_LEVEL) || !!hit.view.without_locks);
    const inFlight = !useHit && canCache && cacheKey && this._prefetchInFlight?.key === cacheKey
      && (sizes || !this.locksOff || !(this.serverLevel >= WITHOUT_LOCKS_LEVEL) || this._prefetchInFlight.before === 'yes')
      ? this._prefetchInFlight
      : null;
    // what the last status says of the numbers that are read now
    const known = { shown: shownPct(live.st), ended: live.st ? solvesEnded(live.st) : null };
    clearTimeout(live.timer); // whatever is read now is the newest
    live.timer = null;
    // loading feedback: node EV queries can take a couple of seconds on big trees
    if (!still && !useHit) {
      this.hideHandPop(); // stale combo popup would show the previous node
      if (this.els.pot) this.els.pot.textContent = 'computing…';
      if (this.els.matrix) this.els.matrix.style.opacity = '.55';
    } else if (!still && useHit) {
      this.hideHandPop();
    }
    // Serialize overlapping navigations: the ribbon stays clickable during the
    // multi-second fetch, so only the LATEST refresh may apply its response
    // (same staleness idea as loadExploit, generation-counted).
    let gen = still ? this._refreshGen : ++this._refreshGen;
    const read = live.read = {};
    const late = () => gen !== this._refreshGen || read !== live.read;
    if (!still && !useHit) {
      this.loadingNode = true;
      this.subgame?.loading();
      // Prevent stale lock controls from acting while navigation is in flight.
      this.els.actionList?.querySelectorAll?.('.lock-panel button')?.forEach(b => { b.disabled = true; });
    }
    this.renderEmptyState();
    const useLight = !still && !same && !useHit && !inFlight && !sizes && this.np === 3
      && this.mode === 'strategy' && !this.locksOff && !live.st?.without_locks?.kept
      && live.st?.state !== 'running';
    let view, reply = null, lockLabels, locksView, fullP = null;
    if (useHit) {
      this._nodeCache.delete(cacheKey);
      this._nodeCache.set(cacheKey, hit);
      view = hit.view;
      lockLabels = this.lockLabels || [];
      locksView = this.locksView;
    } else {
      const locksP = api.locks().catch(() => this.lockLabels || []);
      const listP = api.locksList().catch(() => null); // an older server has no list
      // The play from before the locks comes along, unless one of the two takes
      // long to read and nobody asked. It is the same all through a solve.
      const keep = still && this.before;
      const before = sizes || keep || !(this.serverLevel >= WITHOUT_LOCKS_LEVEL) ? null : this.locksOff ? 'yes' : 'if_quick';
      try {
        view = inFlight
          ? await inFlight.promise
          : useLight
            ? await api.node(fetchPath, { light: true })
            : await (sizes ? api.resizeNode(sizes.id, sizes.row, fetchPath) : api.node(fetchPath, { before }));
        // EXPLOIT: the best reply comes along, or the grid would go grey for it
        if (still && !late() && this.mode === 'exploit' && !this.exploitUnavailable()) {
          reply = await api.exploit(fetchPath, this.player);
          reply._path = JSON.stringify(fetchPath);
        }
      } catch (e) {
        if (late()) return; // superseded: a newer refresh owns the UI
        if (sizes && e.status === 409) { // a lock or a solve since, or another window
          toast(`${e.detail} This is the solve again.`, true);
          this.backToSolve();
          return;
        }
        if (still) {
          // what is on screen stays; while the solve runs the next status asks again
          live.last = Date.now();
          if (live.st?.state !== 'running') this.fail(e, () => this.reread());
          return;
        }
        this.loadingNode = false;
        this.walk?.forget();
        // GTOpen was restarted and holds nothing: the page says that in its own words
        if (!/spot built yet$/.test(e.message)) this.fail(e, () => this.refresh());
        if (this.path.length) { this.path = []; this.viewPath = []; this.line = []; this.lineHistory = null; return this.refresh(); }
        this.view = this.solved = this.before = null;
        this.viewPath = [];
        this.subgame?.reset();
        this.renderLocksBar();
        if (this.els.matrix) this.els.matrix.style.opacity = '';
        if (this.els.pot) this.els.pot.textContent = '—';
        this.renderEmptyState();
        this.recheck?.();
        return;
      }
      if (late()) return; // stale response: user navigated again mid-flight
      [lockLabels, locksView] = await Promise.all([locksP, listP]);
      if (late()) return; // superseded while waiting for lock metadata
      if (useLight) fullP = api.node(fetchPath, { before });
    }
    if (still) {
      // busy by now, or EXPLOIT wants another best reply than this one: again in a moment
      const other = this.mode === 'exploit' && !this.exploitUnavailable() && reply?.exploiter !== this.player;
      if (this.handsFull() || other) {
        live.timer = setTimeout(() => this.reread(), 700);
        return;
      }
      gen = ++this._refreshGen;
    }
    const keep = still && this.before;
    if (!useHit && !useLight && !still && era === this._keptEra && live.st?.state !== 'running') {
      this.storeNodeCache(fetchPath, sizes, view);
    }
    Object.assign(live, known, { last: Date.now(), took: Date.now() - began });
    this.loadingNode = false;
    this.before = sizes ? null : view.without_locks || keep || null;
    if (!this.before) this.setLocksOff(false);
    this.view = this.solved = view;
    document.getElementById('view-browse')?.classList.remove('unread');
    this.viewPath = fetchPath;
    this.lockLabels = lockLabels; // which nodes hold a lock
    this.locksView = locksView;
    this.pruneLockCells();
    const kept = still ? this.keepPlace() : null;
    // lock undo/redo labels: cheap, and kept off the critical path
    api.lockHistory().then(h => {
      if (gen !== this._refreshGen) return;
      this.setLockHistory(h);
      // a model that was on before a page refresh is still on: the server
      // says whose, so its chip and trust the read come back
      const was = this.villainLocked;
      if (!this.villainLockTask && Array.isArray(h?.profile_players)) this.syncVillainLocked(h);
      if (was !== this.villainLocked) { this.renderLocksBar(); this.renderVillainLocks(); }
    }).catch(() => {});
    this.exploit = reply;       // the old one is stale for the new node/strategy state
    this._exploitGen++;         // ...and so is any BR request still in flight
    this._exploitHands = null;
    this.dropWhy();
    // Maintain the full line: viewing a node ON the line keeps the line intact;
    // a path that isn't a prefix of the line (a new/diverging action) replaces it.
    if (!this.lineHistory || !isPrefix(this.path, this.line)) {
      this.line = this.path.slice();
      this.lineHistory = this.view.history;
    }
    const every = this.everyPlayer();
    // HANDS OF may still point at a third player after a two-player spot loads
    if (this.player >= every.length) this.player = 0;
    this.indexHands();
    // auto-follow actor: matrix shows the player to act when at action node
    if (this.view.node_type === 'action' && !same) this.player = this.view.player;
    // WHY is for two and three players
    if (this.np === 4) {
      if (this.mode === 'why') this.mode = 'strategy';
      if (this.handsTab === 'why') this.handsTab = 'hands';
    }
    if (!still) this.filterPreview = null;
    if (!same) {
      this.blockerSort = null; // action list may differ per node
      this.actionFilter = null; // action set differs per node
    }
    // path labels (for lock descriptions) reconstructed from server history
    this.pathLabels = (this.view.history || [])
      .slice(0, this.path.length)
      .map(h => h.kind === 'card' ? (h.card || '?') : (h.actions[h.chosen]?.label || '?'));
    // hands picked for the lock box belong to one decision
    const lockAt = this.lockNodeLabel();
    if (lockAt !== this.lockSelAt) {
      this.lockSel.clear();
      this.lockSelAt = lockAt;
      this.lockDraft = null;
      this.lockScope = 'range';
    }
    this.renderLocksBar();
    this.renderHistory();
    this.renderVillainLocks();
    this.renderActions();
    if (sizes) this.subgame?.hide(); // the line on screen is not one of the solve
    else this.subgame?.node(view, fetchPath, this.serverLevel, this.currentSpot?.());
    if (!still) this.onNodeChange?.(this.view, this.path); // e.g. Browse "find best size"
    else this.onReread?.(this.view, this.path); // "other bet sizes": a solve may have ended
    if (this.locksOff) this.showPlay(); // (above is what belongs to the solve)
    else this.renderPlay();
    // matrix opacity is owned by renderMatrix(): it clears the loading dim on a
    // normal paint and keeps the .45 dim while EXPLOIT data for this node loads
    this.renderPot(!fullP);
    this.renderEmptyState();
    this.renderLiveNote();
    kept?.();
    this.clearPendingAfterSolve();
    this.walk?.ready();
    if (fullP) {
      const show = full => {
        if (late()) return;
        if (this.handsFull()) { setTimeout(() => show(full), 700); return; }
        const place = this.keepPlace();
        this.before = full.without_locks || null;
        if (!this.before) this.setLocksOff(false);
        this.view = this.solved = full;
        this.indexHands();
        this.renderActions();
        this.subgame?.node(full, fetchPath, this.serverLevel, this.currentSpot?.());
        if (this.locksOff) this.showPlay();
        else this.renderPlay();
        this.renderPot();
        place?.();
        this.schedulePrefetch();
      };
      fullP.then(full => {
        if (era === this._keptEra && live.st?.state !== 'running') this.storeNodeCache(fetchPath, null, full);
        show(full);
      }).catch(e => { if (!late()) this.fail(e, () => this.refresh()); });
    } else if (!still && !sizes && live.st?.state !== 'running') {
      this.schedulePrefetch(useHit ? view : null);
    }
  }

  /** The pot and what each player has in it. A three-player spot too big to
   *  price every hand while browsing says so, unless the EVs are on their way. */
  renderPot(settled = true) {
    this.els.pot.textContent =
      `pot ${fmt(this.view.pot)} · ` + this.everyPlayer().map(p => `${this.posLabel(p)} in ${fmt(this.view.put[p])}`).join(' / ');
    if (!settled || !this.view.ev_skipped) return;
    const dot = document.createElement('button');
    dot.type = 'button';
    dot.className = 'info-dot';
    dot.textContent = '?';
    dot.style.marginLeft = '8px';
    dot.setAttribute('aria-label', 'Why some EVs are missing here');
    dot.setAttribute('data-tip-click', '');
    dot.dataset.tip = this.evSkippedTip();
    this.els.pot.appendChild(dot);
  }

  /** Why a three-player spot has no EVs here. */
  evSkippedTip() {
    return (this.view.ev_skipped === 'all' ? 'No EVs at this point: ' : 'EVs for the player to act only at this point: ') +
      'this spot is too big to work the rest out while you browse. They are all there from the next street on.';
  }

  /** Look up the hands of `view` by combo, and sort them for the FILTERS tab
   *  (cheap, done per node). */
  indexHands() {
    const every = this.everyPlayer(), hands = p => this.view.players[p].hands;
    this.handIdx = every.map(p => new Map(hands(p).map((h, i) => [comboIndex(h.c1, h.c2), i])));
    const boardCards = this.view.board.map(cardFromString);
    // Dead cards remove possible combos just like board cards, but do not change hand ranks.
    this.boardSet = new Set(boardCards);
    if (this.np === 4) for (const card of this.view.dead || []) this.boardSet.add(cardFromString(card));
    this.cats = every.map(p => hands(p).map(h => ({
      ...classify(boardCards, h.c1, h.c2, h.eq),
      suits: suitTags(h.c1, h.c2),
    })));
  }

  /** Everything that shows how `view` is played, but for the action tiles. */
  renderPlay() {
    this.renderMatrix();
    this.renderLegend();
    this.renderHandsPanel();
    this.buildEqCurves();
    this.renderEqStats();
    this.drawEquityChart();
    this.syncSegs();
  }

  /** Where everything that scrolls stands, as a function that puts it back. */
  keepPlace() {
    // (the list of BLOCKERS scrolls by itself, and is another one afterwards)
    const parts = () => [document.scrollingElement, this.els.history, this.els.handsContent, this.els.actionList,
      this.els.handsContent?.querySelector?.('.blocker-body')];
    const at = parts().map(el => [el?.scrollTop, el?.scrollLeft]);
    const pop = this.handPop && !this.handPop.classList.contains('hidden') ? this.hoverCell : null;
    return () => {
      parts().forEach((el, i) => {
        const [top, left] = at[i];
        if (!el || top == null) return;
        if (el.scrollTop !== top) el.scrollTop = top;
        if (el.scrollLeft !== left) el.scrollLeft = left;
      });
      if (pop && this.hoverCell) this.showHandPop(pop[0], pop[1], this.cells[pop[0] * 13 + pop[1]]);
    };
  }

  actionColors() {
    if (!this.view || this.view.node_type !== 'action') return [];
    return computeActionColors(this.view.actions, this.view.pot);
  }

  // ----- action history bar -----

  clearNodeCache() {
    this.cancelPrefetch();
    // a reply still on its way is of before this too: not kept when it comes, and no step waits for it
    this._keptEra = (this._keptEra || 0) + 1;
    this._prefetchInFlight = null;
    this._nodeCache?.clear();
    this._nodeCacheTag = null;
  }

  cancelPrefetch() {
    this._prefetchGen = (this._prefetchGen || 0) + 1;
    clearTimeout(this._prefetchTimer);
    this._prefetchTimer = null;
  }

  /** Build the prioritized list of likely next/alternate action paths to
   *  precompute in the background while the user inspects the current node. */
  prefetchPaths(limit = 8) {
    if (!this.view) return [];
    const paths = [];
    const seen = new Set();
    const add = path => {
      if (paths.length >= limit) return;
      const key = JSON.stringify(path);
      if (seen.has(key)) return;
      seen.add(key);
      const cacheKey = this.nodeCacheKey(path, null);
      if (!cacheKey || this._nodeCache?.has(cacheKey)) return;
      paths.push({ path, key: cacheKey });
    };
    // 1. Actions from the decision currently on screen.
    if (this.view.node_type === 'action' && Array.isArray(this.view.actions)) {
      const base = this.viewPath || this.path || [];
      for (let k = 0; k < this.view.actions.length; k++) {
        add([...base, { type: 'action', index: k }]);
      }
    }
    // 2. Alternate actions along the history bar, closest to the cursor first.
    const hist = this.lineHistory || this.view.history || [];
    const start = Math.min((this.viewPath?.length ?? 0) - 1, hist.length - 1);
    for (let i = start; i >= 0 && paths.length < limit; i--) {
      const h = hist[i];
      if (!h || h.kind !== 'action' || !Array.isArray(h.actions)) continue;
      const prefix = this.line.slice(0, i);
      for (let k = 0; k < h.actions.length; k++) {
        if (k !== h.chosen) add([...prefix, { type: 'action', index: k }]);
      }
    }
    return paths;
  }

  /** Read the likely next decisions ahead. `kept`: what is on screen was put
   *  aside earlier. Another window (a phone beside the PC) may have locked or
   *  solved since, so that is asked first, once the clicks have stopped. */
  schedulePrefetch(kept = null) {
    this.cancelPrefetch();
    if (!this.view || this.loadingNode || this.sizes || this.np === 4 || this.live.st?.state === 'running') return;
    if (this.solved?.solve == null || this.solved?.state == null) return;
    const gen = this._prefetchGen;
    this._prefetchTimer = setTimeout(() => {
      this._prefetchTimer = null;
      this.runPrefetch(gen, kept);
    }, kept ? 400 : 0);
  }

  async runPrefetch(gen, kept) {
    if (this.np === 4) return;
    if (kept) {
      const now = await api.node(this.viewPath, { light: true }).catch(() => null);
      if (!now || gen !== this._prefetchGen) return;
      if (now.solve !== kept.solve || now.state !== kept.state) {
        this.clearNodeCache();
        this.refresh();
        return;
      }
    }
    const queue = this.prefetchPaths();
    if (!queue.length) return;
    const before = !(this.serverLevel >= WITHOUT_LOCKS_LEVEL) ? null : this.locksOff ? 'yes' : 'if_quick';
    const era = this._keptEra;
    for (const item of queue) {
      if (gen !== this._prefetchGen || this.loadingNode || this.sizes || this.live.st?.state === 'running') return;
      if (this._nodeCache?.has(item.key)) continue;
      const promise = api.node(item.path, { before });
      const flight = this._prefetchInFlight = { key: item.key, before, promise };
      try {
        const view = await promise;
        if (era === this._keptEra && this.live.st?.state !== 'running') {
          this.storeNodeCache(item.path, null, view);
        }
      } catch {
        return; // silently stop speculative prefetch on error
      } finally {
        if (this._prefetchInFlight === flight) this._prefetchInFlight = null;
      }
    }
  }

  nodeCacheKey(fetchPath, sizes) {
    if (sizes) return `sizes:${sizes.id}:${sizes.row}:${JSON.stringify(fetchPath)}`;
    if (this.solved?.solve == null || this.solved?.state == null) return null;
    return `solve:${this.solved.solve}:${this.solved.state}:${JSON.stringify(fetchPath)}`;
  }

  storeNodeCache(fetchPath, sizes, view) {
    if (!this._nodeCache || !view) return;
    let key;
    if (sizes) {
      key = `sizes:${sizes.id}:${sizes.row}:${JSON.stringify(fetchPath)}`;
    } else if (view.solve != null && view.state != null) {
      const tag = `${view.solve}:${view.state}`;
      if (this._nodeCacheTag !== tag) {
        this._nodeCache.clear();
        this._nodeCacheTag = tag;
      }
      key = `solve:${tag}:${JSON.stringify(fetchPath)}`;
    } else {
      return;
    }
    this._nodeCache.delete(key);
    this._nodeCache.set(key, { view });
    if (this._nodeCache.size > 64) {
      this._nodeCache.delete(this._nodeCache.keys().next().value);
    }
  }

  /** Show an immediate visual highlight on the clicked history chip while the
   *  new node loads. Replaced cleanly by renderHistory() once the fetch lands. */
  previewHistoryChoice(at, actIndex) {
    const el = this.els.history;
    if (!el?.querySelectorAll) return;
    for (const seg of el.querySelectorAll('.hist-seg[data-hist-idx]')) {
      const idx = Number(seg.dataset.histIdx);
      seg.classList.toggle('current', idx === at);
      seg.classList.toggle('pending', idx > at);
      if (idx === at) {
        for (const chip of seg.querySelectorAll('.hist-chip[data-hist-act]')) {
          chip.classList.toggle('taken', Number(chip.dataset.histAct) === actIndex);
        }
      }
    }
  }

  /** Reset the line + cursor (call when a new spot is built/loaded). */
  reset() {
    this.clearNodeCache();
    this._lastLocksMoved = null;
    this.subgame?.reset();
    this._refreshGen++; // a decision still being read is one of the solve before: its answer is not taken over
    this.loadingNode = false;
    this.setLocksOff(false);
    this.view = this.solved = this.before = null;
    this.sizes = null;
    // what is drawn is of the solve before: out of sight until this one is read
    document.getElementById('view-browse')?.classList.add('unread');
    this.path = [];
    this.viewPath = [];
    this.line = [];
    this.els.actionList?.querySelectorAll?.('.lock-panel button')?.forEach(b => { b.disabled = true; });
    this.lineHistory = null;
    // a session swap (BUILD/LOAD) keeps the root path, so an old session's
    // best response still in flight would pass the path check — retire it
    this.exploit = null;
    this._exploitHands = null;
    this._exploitGen++;
    this.dropWhy();
    this.runouts?.drop();
    this.preflop = null; // build handler re-sets this after reset when applicable
    this.villainLocked = null; // player index whose postflop profile is locked in
    this.villainLockEvidence = null;
    Object.assign(this.live, { st: null, shown: null, ended: null });
    this.lockHistory = null;   // server's lock undo/redo stacks (labels)
    this.lockLabels = [];      // a new session starts with no locks
    this.lockCells.clear();
    this.saveLockCells();
    this.pendingLockEdits = 0; // pending edits described the old session
    this._pendingBase = null;
    this._pendingGen = (this._pendingGen || 0) + 1;
    this.locksView = null;
    this.lockSel.clear();
    this.lockDraft = null;
    this.walk?.forget();
    this.renderLocksBar();
  }

  /** Position label for player p: BB/BTN/… when the spot knows its positions
   *  (from the Preflop Lab or typed in SETUP), else the generic OOP/IP. Used
   *  everywhere the two players are named. */
  posLabel(p) {
    if (this.multiway) return cleanName(this.seats?.[p]) || `P${p + 1}`;
    return positionLabel(this.positions, p);
  }

  /** Take the two-player spot's position names; true when they changed. */
  setPositions(names) {
    const next = cleanPositions(names);
    if (samePositions(next, this.positions)) return false;
    this.positions = next;
    return true;
  }

  /** The loaded seats give the player count before the first node is read. */
  get np() { return this.view?.players?.length || this.seats?.length || 2; }
  everyPlayer() { return Array.from({ length: this.np }, (_, p) => p); }
  get multiway() { return this.np > 2; }
  get threeWay() { return this.np === 3; }
  /** False for a player who has folded on the way to this node. */
  isLive(p) { return !this.view?.live || !!this.view.live[p]; }
  /** Everyone but p who is still in the hand, named for a sentence ("IP",
   *  "CO and BTN"), and the verb form that goes with it. */
  oppLabel(p) {
    const others = this.everyPlayer().filter(q => q !== p && this.isLive(q));
    return joinNames((others.length ? others : this.everyPlayer().filter(q => q !== p)).map(q => this.posLabel(q)));
  }
  oppCount(p) {
    return this.everyPlayer().filter(q => q !== p && this.isLive(q)).length || 1;
  }

  /** Take a step from node depth `d`: follow the line if it matches, else branch. */
  navigate(path) {
    this.path = path;
    return this.refresh();
  }

  /** Go on from the decision on screen with its action `index`. While the next
   *  one is read, `path` is that one's already: a double click went two on. */
  takeAction(index) {
    if (this.view) this.navigate([...(this.viewPath || this.path), { type: 'action', index }]);
  }

  /** Move the view cursor to node `depth` along the line WITHOUT changing the line. */
  viewDepth(depth) {
    return this.navigate(this.line.slice(0, depth));
  }

  /** Deal `card` at step `at` of the line. What the line has after it stays,
   *  and so does the decision on screen when it is one of a later step. */
  dealCard(at, card) {
    // other bet sizes were solved on the cards before them: the solve again
    const left = this.sizes && at < this.sizes.path.length;
    if (left) this.leaveSizes();
    if (this.line.length <= at) return this.navigate([...this.line.slice(0, at), { type: 'card', card }]);
    ({ line: this.line, history: this.lineHistory } = otherCard(this.line, this.lineHistory, at, card));
    const same = !left && this.path.length > at; // (they had other actions)
    this.path = this.line.slice(0, Math.max(this.path.length, at + 1));
    return this.refresh({ same });
  }

  /** The step of the line whose card + and − change: the one to come here, else
   *  the last one that came. -1 before there is any. */
  cardStep() {
    return this.view.node_type === 'chance' ? this.path.length : this.path.findLastIndex(step => step.type === 'card');
  }

  /** What a key does here (line_keys.js), false when it does nothing. The steps
   *  along the line go by `path`: they work while a decision is still read. */
  pressKey(key) {
    const at = this.path.length, { node_type, actions, board, dead } = this.view;
    if (key === 'Backspace' || key === 'ArrowLeft') {
      if (!at) return false;
      this.viewDepth(at - 1);
    } else if (key === 'ArrowRight') {
      if (this.line.length <= at || !isPrefix(this.path, this.line)) return false;
      this.viewDepth(at + 1);
    } else if (key === '+' || key === '-') {
      const i = this.cardStep();
      if (i < 0) return false;
      // (with four players a spot can have dead cards)
      this.dealCard(i, nextCard(this.line[i]?.card, key === '+' ? 1 : -1, [...board, ...(dead || [])]));
    } else {
      const k = node_type === 'action' ? actionKeys(actions).indexOf(key) : -1;
      if (k < 0) return false;
      this.takeAction(k);
    }
    return true;
  }

  renderHistory() {
    const el = this.els.history;
    if (!el) return;
    this.closeDeck();
    el.innerHTML = '';
    // Leading PREFLOP segments from the study setup (read-only — they describe
    // the line that produced this spot, not nodes in the solved postflop tree).
    if (this.preflop && this.preflop.segments) {
      for (const sg of this.preflop.segments) {
        const s = document.createElement('div');
        s.className = 'hist-seg hist-preflop';
        s.dataset.tip = 'Preflop action that produced this spot — not part of the solved postflop tree.';
        const h = document.createElement('div');
        h.className = 'hist-head';
        h.innerHTML = `<span>${esc(sg.pos)}</span>`;
        s.appendChild(h);
        const chip = document.createElement('div');
        chip.className = 'hist-chip taken';
        chip.textContent = sg.label;
        s.appendChild(chip);
        el.appendChild(s);
      }
    }
    // Render the FULL line (so past/future nodes stay visible); the cursor is
    // at depth = this.path.length. Viewing a node never truncates the line.
    const hist = this.lineHistory || this.view.history || [];
    const cursor = this.path.length;
    // every box that holds a lock shows a padlock: labels of the line so far
    // name each box the way the server names its lock
    const board = this.rootBoard();
    const stepLabels = hist.map(h =>
      h.kind === 'card' ? (h.card || '?') : h.kind === 'action' ? (h.actions[h.chosen]?.label || '?') : '?');
    const lockAtStep = i => {
      const before = stepLabels.slice(0, i);
      return this.lockSummaryText(before.length ? `${board} ${before.join(' > ')}` : `${board} root`, false);
    };
    const STREETS = ['FLOP', 'TURN', 'RIVER'];
    const keyCard = this.cardStep();

    const seg = (depth, cls = '') => {
      const d = document.createElement('div');
      d.className = `hist-seg ${cls}`;
      // clicking the segment body views that node (keeps the line intact)
      if (depth != null) {
        d.addEventListener('click', () => { if (depth !== cursor) this.viewDepth(depth); });
      }
      el.appendChild(d);
      return d;
    };
    const head = (parent, left, right, unit) => {
      const h = document.createElement('div');
      h.className = 'hist-head';
      h.innerHTML = `<span>${esc(left)}</span>${right != null ? `<b>${unit ? esc(unit) + ' ' : ''}${esc(right)}</b>` : ''}`;
      parent.appendChild(h);
      return h;
    };

    // Leading board segment: the initial street's cards + starting pot.
    const cardStepsViewed = (this.view.history || []).filter(h => h.kind === 'card' && h.card).length;
    const initLen = this.view.board.length - cardStepsViewed;
    const rootPot = hist.length ? hist[0].pot : this.view.pot;
    {
      const s = seg(null);
      s.classList.add('hist-board');
      head(s, STREETS[Math.max(0, initLen - 3)], fmt(rootPot), 'pot');
      const row = document.createElement('div');
      row.className = 'hist-cards';
      for (let k = 0; k < initLen; k++) {
        row.appendChild(cardChip(this.view.board[k], 'bcard mini'));
      }
      s.appendChild(row);
      s.addEventListener('click', () => { if (cursor !== 0) this.viewDepth(0); });
    }

    hist.forEach((h, i) => {
      const prefix = this.line.slice(0, i);
      const isCursor = i === cursor;
      if (h.kind === 'action') {
        const s = seg(i, isCursor ? 'current' : '');
        s.dataset.histIdx = String(i);
        const hd = head(s, this.posLabel(h.player), fmt(h.stack), 'stack');
        const locked = lockAtStep(i);
        if (locked) {
          const mark = document.createElement('i');
          mark.className = 'hist-lock';
          mark.textContent = '\u{1F512}';
          mark.dataset.tip = `${this.posLabel(h.player)} is locked here (${locked}).`;
          hd.firstChild.after(mark);
        }
        h.actions.forEach((a, k) => {
          const chip = document.createElement('button');
          chip.className = 'hist-chip' + (h.chosen === k ? ' taken' : '');
          chip.dataset.histAct = String(k);
          chip.textContent = a.label;
          chip.dataset.tip = h.chosen === k
            ? ''
            : `Branch the line: take ${a.label.toLowerCase()} from here instead.`;
          chip.addEventListener('click', (e) => {
            e.stopPropagation();
            // taken action on a past node -> just view it (keep the line);
            // a different action (or any action at the frontier) -> branch/advance
            if (h.chosen === k) this.viewDepth(i);
            else {
              this.previewHistoryChoice(i, k);
              this.navigate([...prefix, { type: 'action', index: k }]);
            }
          });
          s.appendChild(chip);
        });
      } else if (h.kind === 'card') {
        const s = seg(null, `hist-deal${isCursor ? ' current' : ''}`);
        s.dataset.histIdx = String(i);
        s.dataset.tip = `Click to pick ${h.card ? 'another' : 'a'} ${STREETS[h.street].toLowerCase()} card.` +
          (h.card ? ' What was played after it stays.' : '') +
          (i === keyCard ? ' The keys + and − put the next higher or lower card here.' : '');
        s.addEventListener('click', () => this.toggleDeck(s, i, h.street));
        head(s, STREETS[h.street], fmt(h.pot), 'pot');
        const row = document.createElement('div');
        row.className = 'hist-cards';
        row.appendChild(h.card ? cardChip(h.card, 'bcard mini') : facedownChip('bcard mini'));
        s.appendChild(row);
      } else {
        const s = seg(i, isCursor ? 'current dim' : 'dim');
        head(s, 'END', null);
        const lbl = document.createElement('div');
        lbl.className = 'hist-chip taken';
        // fold vs showdown: HistoryStep doesn't carry it, so look at the
        // action that led here
        // (with several players a fold ends the hand only when it leaves one)
        const prev = hist[i - 1];
        const folds = hist.slice(0, i).filter(x => x.kind === 'action'
          && x.actions[x.chosen]?.kind === 'fold').length;
        const folded = prev && prev.kind === 'action'
          && prev.actions[prev.chosen]?.kind === 'fold' && folds >= this.np - 1;
        lbl.textContent = folded ? 'Fold — hand over' : 'Showdown';
        s.appendChild(lbl);
      }
    });

    // Trailing hint: next street still to come on the LINE's deepest node.
    const deep = hist[hist.length - 1];
    if (deep && deep.kind === 'action' && deep.street < 2) {
      const s = seg(null, 'dim');
      head(s, STREETS[deep.street + 1], null);
      const row = document.createElement('div');
      row.className = 'hist-cards';
      row.appendChild(facedownChip('bcard mini'));
      s.appendChild(row);
    }

    // keep the viewed node's segment in view, then refresh the scroll arrows
    revealHistoryStep(el);
    this.updateHistNav();
  }

  /** A card for each of the deck, to deal at step `at` of the line: a row for
   *  each suit, from the ace down. The ones that cannot come are greyed. */
  fillDeck(el, at, canCome) {
    el.innerHTML = '';
    for (const s of [3, 2, 1, 0]) {
      for (let r = 12; r >= 0; r--) {
        const card = RANKS[r] + SUITS[s];
        const b = document.createElement('button');
        b.type = 'button';
        b.className = 'pick';
        b.innerHTML = `${RANKS[r]}<span class="suit-${SUITS[s]}">${SUIT_GLYPH[SUITS[s]]}</span>`;
        if (!canCome(card)) { b.classList.add('used'); b.disabled = true; }
        else if (this.line[at]?.card === card) b.classList.add('on', `cbg-${SUITS[s]}`);
        b.addEventListener('click', () => {
          // one pick per fetch: a second card step on the same path is
          // rejected by the server, and refresh()'s recovery would drop the
          // whole navigated line
          if (this._pickerBusy || !this.view) return;
          this._pickerBusy = true;
          el.querySelectorAll('button').forEach(x => { x.disabled = true; });
          this.path = (this.viewPath || this.path).slice(); // (a step clicked just before may still be on its way)
          Promise.resolve(this.dealCard(at, card)).finally(() => { this._pickerBusy = false; });
        });
        el.appendChild(b);
      }
    }
  }

  /** The deck right under a TURN or RIVER box of the line (the owner's choice,
   *  2027-01-02), so a card is changed from any decision. Another click on the
   *  box closes it. What only the deal itself has is a button away. */
  toggleDeck(box, at, street) {
    const close = this.deckPop?.at === at;
    this.closeDeck();
    if (close) return;
    this.hideHandPop();
    const name = ['flop', 'turn', 'river'][street];
    const pop = document.createElement('div'), deck = document.createElement('div');
    pop.id = 'hist-deck';
    pop.setAttribute('role', 'dialog');
    pop.setAttribute('aria-label', `Pick a ${name} card`);
    deck.className = 'deck-picker';
    const before = this.line.slice(0, at);
    const out = [...this.rootBoard().match(/../g), ...(this.view.dead || []), ...before.map(step => step.card)];
    this.fillDeck(deck, at, card => !out.includes(card));
    deck.addEventListener('click', () => this.closeDeck());
    pop.append(deck);
    const here = at === this.path.length;
    if (!here || this.phone) { // (at the deal itself the panel has the report, but a phone has no panel)
      const foot = document.createElement('div');
      foot.className = 'hist-deck-foot';
      if (!this.sizes) foot.append(this.streetReportButton(before, street, 'btn xs'));
      if (!here) {
        const go = document.createElement('button');
        go.type = 'button';
        go.className = 'btn ghost xs';
        go.textContent = `BEFORE THE ${name.toUpperCase()}`;
        go.dataset.tip = `Goes to the point just before the ${name} card and shows the hands that get there.`;
        go.addEventListener('click', () => this.viewDepth(at));
        foot.append(go);
      }
      pop.append(foot);
    }
    const wrap = this.els.history.parentElement;
    pop.style.setProperty('--at', `${box.getBoundingClientRect().left - wrap.getBoundingClientRect().left}px`);
    wrap.append(pop);
    box.classList.add('open');
    this.deckPop = { at, pop, box, tip: box.dataset.tip, slid: this.els.history.scrollLeft };
    box.dataset.tip = ''; // (it would lie over the deck)
  }

  closeDeck() {
    if (!this.deckPop) return;
    const { pop, box, tip } = this.deckPop;
    this.deckPop = null;
    pop.remove();
    box.classList.remove('open');
    box.dataset.tip = tip;
  }

  /** Opens the turn or river report (`street` 1 or 2) of the cards that come
   *  after `path`. It reads the loaded solve. */
  streetReportButton(path, street, cls) {
    const name = street === 1 ? 'turn' : 'river', at = path.slice(); // (the decision on screen, also while the next one is read)
    const rep = document.createElement('button');
    rep.type = 'button';
    rep.className = cls;
    rep.textContent = `${name.toUpperCase()} REPORT`;
    rep.dataset.tip = `Opens POSTFLOP REPORTS with a report of every ${name} card: which hands bet which cards and with what size, hand grids per kind of card${this.threeWay ? ' and who keeps barreling. Read from this solve; a big one takes a little while' : ', who keeps barreling, and why. Read from this solve in a few seconds'}.`;
    rep.addEventListener('click', () => this.onStreetReport?.(at));
    if (this.np === 4 || this.solveInfo?.().running) {
      rep.disabled = true;
      // (a report of a solve that goes on meanwhile is thrown away at its end)
      rep.dataset.tip = this.np === 4 ? `The ${name} report is for two and three players only for now.`
        : `A solve is running. The ${name} report is read from a finished one, so it waits until the solve stops or finishes.`;
    } else if (this.threeWay && (this.serverLevel ?? 0) < THREE_STREET_LEVEL) {
      rep.disabled = true;
      rep.dataset.tip = `Restart GTOpen to get the ${name} report for three players: the GTOpen that is running is older than this page.`;
    }
    return rep;
  }

  /** Show the ribbon scroll arrows only when (and on the side) it overflows. */
  updateHistNav() {
    const el = this.els.history;
    if (!el || !this.els.histLeft) return;
    const max = el.scrollWidth - el.clientWidth;
    const overflow = max > 2;
    this.els.histLeft.classList.toggle('hidden', !overflow || el.scrollLeft <= 1);
    this.els.histRight.classList.toggle('hidden', !overflow || el.scrollLeft >= max - 1);
  }

  // ----- actions panel -----

  renderActions() {
    this.phone?.draw();
    const el = this.els.actionList;
    if (this.locksOff && this.view === this.before) {
      for (const part of el.children) part.inert = !part.matches('.act-tiles, .act-sumbar');
      this.renderTiles();
      return;
    }
    const picker = this.els.cardPicker;
    el.innerHTML = '';
    picker.classList.add('hidden');
    // BROWSE is reachable before any solve (and after a failed root fetch)
    if (!this.view) { this.els.actionsTitle.textContent = ''; return; }
    if (this.mode === 'exploit') this.renderExploitBanner(el);

    if (this.view.node_type === 'action') {
      const colors = this.actionColors();
      this.els.actionsTitle.textContent =
        `${this.posLabel(this.view.player)} to act — street ${['flop','turn','river'][this.view.street]}`;
      el.append(...this.actionTiles(colors));
      this.renderDrill(el);
      if (this.multiway && !this.threeWayLocksSupported()) {
        this.renderTwoOnly(el, ['Node locking', 'Find best size', 'Other bet sizes']);
      } else if (!this.sizes) { // locks belong to the loaded solve
        this.renderLockControls(el, colors);
        if (this.multiway) this.renderTwoOnly(el, canResize(this.np, this.serverLevel)
          ? ['Find best size'] : ['Find best size', 'Other bet sizes']);
      }
    } else if (this.view.node_type === 'chance') {
      this.els.actionsTitle.textContent =
        `dealing ${this.view.street === 1 ? 'turn' : 'river'} — pick a card`;
      picker.classList.remove('hidden');
      picker.innerHTML = '';
      const avail = new Set(this.view.available_cards);
      this.fillDeck(picker, (this.viewPath || this.path).length, card => avail.has(card));
      // the turn or river report: this decision on every card, in REPORTS
      const rep = this.streetReportButton(this.viewPath || this.path, this.view.street, 'btn primary');
      rep.style.marginTop = '12px';
      if (!this.sizes) el.appendChild(rep); // it reads the loaded solve
    } else {
      this.els.actionsTitle.textContent = 'Terminal';
      const banner = document.createElement('div');
      banner.className = 'terminal-banner';
      banner.textContent = this.endWords();
      el.appendChild(banner);
    }
  }

  /** How the hand ended, where nobody acts any more. */
  endWords() {
    const left = this.everyPlayer().filter(p => this.isLive(p)).map(p => this.posLabel(p));
    return this.view.node_type === 'terminal_fold'
      ? (this.multiway ? `everyone else folded — ${left[0] || 'one player'} takes the pot` : 'fold — hand over')
      : (this.multiway ? `showdown — ${joinNames(left)}` : 'showdown');
  }

  /** How often the player to act takes each action in `view`, and with how many
   *  combos and what average EV. */
  actionStats(view, hands) {
    let all = 0;
    const sums = view.actions.map(() => ({ played: 0, combos: 0, ev: 0, of: 0 }));
    for (const h of hands) {
      if (!h.strategy) continue;
      // Combo counts stay in units of hands even when card removal affects play frequencies.
      const mass = playWeight(h, this.np), w = h.reach * (h.valid != null ? h.valid : 1);
      all += mass;
      h.strategy.forEach((s, a) => {
        sums[a].played += s * mass;
        sums[a].combos += s * h.reach;
        if (h.evs && h.evs[a] != null) { sums[a].ev += h.evs[a] * w * s; sums[a].of += w * s; }
      });
    }
    return sums.map(({ played, combos, ev, of }) => (
      { share: all > 0 ? played / all : 0, combos, ev: of > 1e-9 ? ev / of : null }));
  }

  /** A tile for each action, and the bar under them. */
  actionTiles(colors = this.actionColors()) {
    const actor = this.view.player;
    const stats = this.actionStats(this.view, this.handsFor(actor));
    // (EXPLOIT shows the best reply, which was never solved)
    const before = this.mode === 'exploit' ? null : this.compared();
    const old = before && this.actionStats(before, before.players[actor].hands);
    // Navigation lives in the history ribbon;
    // clicking a tile filters the grid to that action's range instead.
    const tiles = document.createElement('div');
    tiles.className = 'act-tiles';
    const evHint = valueTip(this);
    const keys = actionKeys(this.view.actions);
    this.view.actions.forEach((a, k) => {
      const { share, combos, ev } = stats[k];
      const was = old ? wasText(old[k].share, share, percent) : '';
      // in WHY the marked tile is the bet being explained
      const whyOn = this.mode === 'why' && !this.whyBlock();
      const sel = whyOn ? k === this.whyTarget() : this.actionFilter === k;
      const explains = a.kind === 'bet' || a.kind === 'raise';
      // a toggle button: the badge + aria-pressed say the grid is filtered
      const tile = document.createElement('button');
      tile.type = 'button';
      tile.className = 'act-tile' + (sel ? ' sel' : '');
      tile.setAttribute('aria-pressed', sel ? 'true' : 'false');
      tile.style.background = colors[k];
      tile.style.font = 'inherit';
      tile.style.textAlign = 'left';
      tile.dataset.tip = `${a.label}: average EV ${ev != null ? fmt(ev) : '—'}. ` +
        (evHint ? evHint + ' ' : '') +
        (was ? `Taken ${was} of the time before your locks, ${percent(share)} with them. ` : '') +
        (whyOn ? (explains ? 'Click to have WHY explain this one. ' : '')
          : 'Click to show only the hands that take it. ') + `The arrow, or the key ${keys[k]}, goes to what happens after it.`;
      tile.innerHTML = `
        <div class="at-label">${sel ? `<span class="at-badge" aria-hidden="true">${whyOn ? 'why' : 'filter'}</span>` : ''}${esc(a.label)}</div>
        <div class="at-foot">
          <span class="at-pct">${was ? `<small>${was} →</small> ` : ''}${percent(share)}</span>
          <span class="at-combos">${combos.toFixed(1)}<small>combos</small></span>
        </div>`;
      tile.addEventListener('click', () => {
        if (whyOn && !explains) return; // WHY explains bets and raises
        this.actionFilter = this.actionFilter === k ? null : k;
        this.renderActions();
        this.renderMatrix();
        this.renderLegend();
        if (this.handsTab === 'why') this.renderHandsPanel();
      });
      // the tile filters; this arrow follows the action, like its name in the line above
      const go = document.createElement('span');
      go.className = 'at-go';
      go.setAttribute('role', 'button');
      go.tabIndex = 0;
      go.innerHTML = `<kbd>${keys[k]}</kbd>›`;
      go.setAttribute('aria-label', `go to what happens after ${a.label}`);
      go.setAttribute('aria-keyshortcuts', keys[k]);
      go.dataset.tip = `Go to what happens after ${shortAction(a.label)}. Its key is ${keys[k]}.`;
      const follow = e => {
        e.stopPropagation();
        e.preventDefault();
        this.takeAction(k);
      };
      go.addEventListener('click', follow);
      go.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') follow(e); });
      tile.querySelector('.at-label').prepend(go);
      tiles.appendChild(tile);
    });
    // overall split bar
    const sumbar = document.createElement('div');
    sumbar.className = 'act-sumbar';
    sumbar.innerHTML = stats.map(({ share }, k) => `<i style="width:${(share * 100).toFixed(2)}%;background:${colors[k]}"></i>`).join('');
    return [tiles, sumbar];
  }

  /** Only the tiles again: the lock box under them keeps what is typed in it. */
  renderTiles() {
    this.phone?.draw();
    const row = this.els.actionList?.querySelector('.act-tiles');
    if (!row || this.view.node_type !== 'action') return;
    const [tiles, bar] = this.actionTiles();
    // without the old numbers they can be lower, and what is under them would move
    if (this.locksOff) tiles.style.minHeight = `${row.offsetHeight}px`;
    this.els.actionList.querySelector('.act-sumbar').replaceWith(bar);
    row.replaceWith(tiles);
  }

  /** DRILL HERE: PRACTICE deals hands at this decision. Only where it can: the
   *  server says so (`drill`: solved with the locks as they are, and a line the solve takes; never with four players). */
  renderDrill(el) {
    if (!this.view.drill || !this.onDrill || this.solveInfo?.().running) return;
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'btn sm drill-here';
    b.textContent = 'DRILL HERE';
    b.dataset.tip = `Opens PRACTICE at this decision: you play ${this.posLabel(this.view.player)}, get one hand after another here, and play each to its end against the solve${this.multiway ? ', which plays the other two' : ''}.`;
    const path = (this.viewPath || this.path).slice(), { history, solve } = this.view;
    b.addEventListener('click', () => this.onDrill(path, history, solve));
    el.appendChild(b);
  }

  /** Tools that work for two players only for now: kept in view, greyed,
   *  with one tooltip that says so. */
  renderTwoOnly(el, names) {
    const row = document.createElement('div');
    row.className = 'two-only';
    row.innerHTML = names.map(n => `<span>${n}</span>`).join('') +
      '<button type="button" class="info-dot" data-tip-click aria-label="Why these are greyed">?</button>';
    row.querySelector('.info-dot').dataset.tip =
      `${joinNames(names)} ${names.length > 1 ? 'are' : 'is'} for two players only for now. You can still inspect the ranges and best replies of all players.`;
    el.appendChild(row);
  }

  /** Three-way locks arrived at level 44, four-way locks at 48. */
  threeWayLocksSupported() {
    return !this.multiway || (this.serverLevel ?? 0) >= (this.np === 4 ? 48 : 44);
  }

  /** True when a click in the grid picks hands for the lock box: the grid
   *  shows the hands of the player whose decision this is. */
  canPickHands() {
    return !!this.view && !this.sizes && !this.locksOff && this.threeWayLocksSupported() && this.view.node_type === 'action' && this.player === this.view.player
      && this.phone?.picks !== false; // (on a phone only while the lock box is open)
  }

  /** The acting player's combos in a grid cell, as [{ name, hi }], skipping
   *  any combo blocked by cards already on the board. */
  actorCombos(i, j) {
    if (!this.view || this.view.node_type !== 'action') return [];
    const idx = this.handIdx[this.view.player];
    const out = [];
    for (const [a, b] of cellCombos(cellInfo(i, j))) {
      if (this.boardSet?.has(a) || this.boardSet?.has(b)) continue;
      const hi = idx.get(comboIndex(a, b));
      if (hi !== undefined) out.push({ name: cardToString(a) + cardToString(b), hi });
    }
    return out;
  }

  /** What the lock box would set. Null means the whole range. Otherwise the
   *  hands picked in the grid, or the hands the filters show: { kind, cells,
   *  names, combos, filtered }. With filters on, a lock only sets the combos
   *  that match them, which is how one suit or one hand group gets locked. */
  lockTarget() {
    if (!this.canPickHands()) return null;
    const p = this.view.player;
    const filtered = this.filtersActive();
    const keep = c => !filtered || this.handMatches(p, c.hi);
    const gather = (kind, cellList) => {
      const out = { kind, cells: [], names: [], combos: [], filtered };
      for (const [i, j] of cellList) {
        const cs = this.actorCombos(i, j).filter(keep);
        if (!cs.length) continue;
        out.cells.push([i, j]);
        out.names.push(cellInfo(i, j).label);
        out.combos.push(...cs);
      }
      return out;
    };
    if (this.lockSel.size) {
      const picked = [...this.lockSel].map(k => k.split(',').map(Number))
        .sort((a, b) => a[0] - b[0] || a[1] - b[1]);
      return gather('picked', picked);
    }
    if (filtered && this.lockScope === 'filtered') {
      const all = [];
      for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) all.push([i, j]);
      return gather('filtered', all);
    }
    return null;
  }

  /** The lock box. One editor for every kind of lock: with no hand picked the
   *  numbers are for the whole range, with hands picked (or filters applied)
   *  they are exact for those hands. */
  renderLockControls(el, colors) {
    const p = this.view.player;
    const who = this.posLabel(p);
    const acts = this.view.actions;
    const hands = this.view.players[p].hands;
    const locked = this.view.locked;
    const label = this.lockNodeLabel();
    const summary = this.lockSummaryText(label);
    const target = this.lockTarget();
    const filtersOn = this.canPickHands() && this.filtersActive();

    // how a set of hands plays now: weighted by how often each gets here, or
    // evenly when none does (a hand that never arrives still has a play)
    const mixOf = idxs => {
      let tot = 0, n = 0;
      const agg = acts.map(() => 0), flat = acts.map(() => 0);
      for (const hi of idxs) {
        const h = hands[hi];
        if (!h?.strategy) continue;
        n++;
        const mass = playWeight(h, this.np);
        tot += mass;
        h.strategy.forEach((x, k) => { agg[k] += x * mass; flat[k] += x; });
      }
      if (tot > 0) return { mix: agg.map(x => x / tot), reach: tot };
      return { mix: n ? flat.map(x => x / n) : null, reach: 0 };
    };
    const whole = mixOf(hands.map((_, i) => i));
    const cur = target ? mixOf(target.combos.map(c => c.hi)) : whole;

    const wrap = document.createElement('div');
    // folded: only the heading shows. It still says what is locked here and,
    // with hands picked in the grid, that they wait in the box.
    const nPicked = target?.kind === 'picked' ? this.lockSel.size : 0;
    const pickedText = nPicked === 1 && target.names.length === 1 ? `${target.names[0]} picked`
      : `${nPicked} hand${nPicked === 1 ? '' : 's'} picked`;
    const lockTip = this.np === 4
      ? `A lock fixes how ${who} plays on this exact board and line. Other suits stay free. EXPLOIT shows each opponent's best reply, and RE-SOLVE lets all players adjust.`
      : this.multiway
        ? `A lock fixes how ${who} plays at this decision until you remove it. Then EXPLOIT shows each other player's best reply at once, and RE-SOLVE lets all players adjust. On a turn or river, a lock also covers the runouts that differ only by suit.`
        : `A lock fixes how ${who} plays at this decision until you remove it. Then EXPLOIT shows the other player's best reply at once, and RE-SOLVE lets both players adjust. On a turn or river, a lock also covers the runouts that differ only by suit.`;
    wrap.className = 'lock-panel' + (this.lockOpen ? '' : ' collapsed');
    wrap.innerHTML = `
      <div class="lock-head"><button type="button" class="lock-toggle" aria-expanded="${this.lockOpen}" data-tip="Show or hide the lock box."><span class="lock-caret" aria-hidden="true">▸</span>NODE LOCKING</button> <button type="button" class="info-dot" aria-label="How node locking works" data-tip="${esc(lockTip)}">?</button>${summary ? ` <span class="lock-badge" data-lock-summary data-tip="What is locked at this decision now.">${esc(summary)}</span>` : ''}${this.view.fit ? ' <span class="lock-badge">FITTING</span>' : ''}${nPicked ? ` <span class="lock-badge lock-picked" data-tip="Picked in the grid for the lock box. Click to open it.">${esc(pickedText)}</span>` : ''}<span class="lock-history"></span>${locked ? '<button type="button" class="btn ghost xs lock-unlock" data-tip="Remove the lock at this decision. Locks elsewhere stay.">unlock this decision</button>' : ''}</div>
      <div class="lk-for"></div>
      <div class="lock-body"></div>`;
    const body = wrap.querySelector('.lock-body');
    const forEl = wrap.querySelector('.lk-for');
    this.paintLockHistory(wrap.querySelector('.lock-history'));
    // the heading opens and closes the box; its own buttons keep their job
    const toggle = wrap.querySelector('.lock-toggle');
    wrap.querySelector('.lock-head').addEventListener('click', e => {
      if (e.target.closest('button') && !e.target.closest('.lock-toggle')) return;
      this.lockOpen = !this.lockOpen;
      try { localStorage.setItem('gtopen.lockOpen', this.lockOpen ? '1' : '0'); } catch { /* storage off */ }
      wrap.classList.toggle('collapsed', !this.lockOpen);
      toggle.setAttribute('aria-expanded', String(this.lockOpen));
    });
    const nodePath = (this.viewPath || this.path || []).slice();
    const renderGen = this._refreshGen;
    const staleLockClick = () => this.loadingNode || !this.view || this._refreshGen !== renderGen;
    wrap.querySelector('.lock-unlock')?.addEventListener('click', async () => {
      if (staleLockClick()) return;
      try {
        const out = await api.unlock(nodePath);
        this.setLockHistory(out.history);
        this.forgetLockCells(label);
        this.noteLockEdit();
        toast('unlocked');
        this.refresh();
      } catch (e) { this.fail(e); }
    });

    // --- who and which hands the numbers below are for
    const say = html => { const sp = document.createElement('span'); sp.innerHTML = html; forEl.appendChild(sp); return sp; };
    const link = (text, tip, fn) => {
      const b = document.createElement('button');
      b.type = 'button'; b.className = 'btn ghost xs'; b.textContent = text; b.dataset.tip = tip;
      b.addEventListener('click', fn);
      forEl.appendChild(b);
      return b;
    };
    if (target?.kind === 'picked') {
      say(`How <b>${esc(who)}</b> plays <b>${esc(handList(target.names) || 'the picked hands')}</b> here` +
        (target.filtered ? ' <span class="dim">(only the combos your filters show)</span>' : ''));
      link('whole range instead', 'Drop the picked hands. The numbers then apply to the whole range.', () => {
        this.lockSel.clear();
        this.lockDraft = null;
        this.renderMatrix();
        this.renderActions();
      });
    } else if (filtersOn) {
      say(`How <b>${esc(who)}</b> plays here, for`);
      const seg = document.createElement('div');
      seg.className = 'seg lk-method';
      for (const [key, name, tip] of [
        ['range', 'the whole range', 'The numbers are for the whole range, whatever the filters show.'],
        ['filtered', 'the hands your filters show', 'The numbers are exact for the hands the FILTERS tab leaves in the grid, such as every top pair or one suit. The other hands stay as they play now.'],
      ]) {
        const b = document.createElement('button');
        b.type = 'button'; b.textContent = name; b.dataset.tip = tip;
        b.className = this.lockScope === key ? 'active' : '';
        b.addEventListener('click', () => { this.lockScope = key; this.lockDraft = null; this.renderActions(); });
        seg.appendChild(b);
      }
      forEl.appendChild(seg);
    } else if (this.canPickHands()) {
      say(`How <b>${esc(who)}</b> plays here, as a <b>whole range</b>. <span class="dim">Click hands in the grid to lock only those.</span>`);
    } else {
      say(`How <b>${esc(who)}</b> plays here, as a <b>whole range</b>. <span class="dim">The grid is showing ${esc(this.posLabel(this.player))}'s hands.</span>`);
      link(`show ${who}'s hands`, `Show ${who}'s hands in the grid, so you can pick the ones to lock.`, () => {
        this.player = p;
        this.syncSegs(); this.renderActions(); this.renderMatrix(); this.renderLegend();
        this.renderHandsPanel(); this.drawEquityChart();
      });
    }

    // --- one [ %] box per action; what is typed stays until it is locked
    const draft = this.lockDraft && this.lockDraft.at === label && this.lockDraft.vals.length === acts.length
      ? this.lockDraft.vals : null;
    const freqEditor = init => {
      const cont = document.createElement('div');
      cont.className = 'lk-actions';
      const inputs = [];
      const pcts = init ? pctShares(init) : acts.map(() => 0); // integers summing to exactly 100
      const sumRow = document.createElement('div');
      sumRow.className = 'lk-sumrow';
      const sumEl = document.createElement('span'); sumEl.className = 'lk-sum';
      const update = () => {
        const t = inputs.reduce((a, i) => a + (+i.value || 0), 0);
        sumEl.textContent = `total ${Math.round(t)}%`;
        sumEl.classList.toggle('bad', Math.abs(t - 100) > 0.5);
      };
      const typed = () => { this.lockDraft = { at: label, vals: inputs.map(i => i.value) }; update(); };
      acts.forEach((a, k) => {
        const row = document.createElement('label');
        row.className = 'lk-act';
        row.innerHTML = `<i class="lk-sw" style="background:${colors[k]}"></i><span class="lk-lab">${esc(a.label)}</span>`;
        const always = document.createElement('button');
        always.type = 'button'; always.className = 'btn ghost xs lk-always'; always.textContent = 'always';
        always.dataset.tip = `Set ${shortAction(a.label)} to 100% and the rest to 0.`;
        always.addEventListener('click', e => {
          e.preventDefault();
          inputs.forEach((inp, m) => { inp.value = m === k ? '100' : '0'; });
          typed();
        });
        const inp = document.createElement('input');
        inp.type = 'number'; inp.min = '0'; inp.max = '100'; inp.step = '1';
        inp.value = draft ? draft[k] : `${pcts[k]}`;
        inp.className = 'lk-pct';
        inp.setAttribute('aria-label', `${a.label} %`);
        const unit = document.createElement('span'); unit.className = 'lk-unit'; unit.textContent = '%';
        row.append(always, inp, unit);
        cont.appendChild(row);
        inputs.push(inp);
      });
      const norm = document.createElement('button'); norm.type = 'button'; norm.className = 'btn ghost xs'; norm.textContent = 'make it 100%';
      norm.dataset.tip = 'Scale the numbers so they add up to 100%.';
      norm.addEventListener('click', () => {
        const t = inputs.reduce((a, i) => a + (+i.value || 0), 0);
        if (t > 0) {
          const np = pctShares(inputs.map(i => +i.value || 0));
          inputs.forEach((inp, k) => { inp.value = `${np[k]}`; });
          typed();
        }
      });
      inputs.forEach(i => i.addEventListener('input', typed));
      update();
      sumRow.append(sumEl, norm);
      if (draft && init) {
        const back = document.createElement('button'); back.type = 'button'; back.className = 'btn ghost xs'; back.textContent = 'as played now';
        back.dataset.tip = 'Put back how these hands play now.';
        back.addEventListener('click', () => { this.lockDraft = null; this.renderActions(); });
        sumRow.appendChild(back);
      }
      return { cont, inputs, sumRow };
    };
    const readFreqs = ed => {
      const freqs = ed.inputs.map(i => Math.max(0, +i.value || 0));
      if (freqs.reduce((a, b) => a + b, 0) <= 0) { toast('set at least one action above 0%', true); return null; }
      return freqs;
    };
    const done = () => { this.lockSel.clear(); this.lockDraft = null; this.refresh(); };
    const foot = document.createElement('div'); foot.className = 'btn-row';

    if (target) {
      // exact numbers for the picked (or filtered) hands
      if (!target.combos.length) {
        const help = document.createElement('div'); help.className = 'lk-help';
        help.textContent = target.kind === 'picked'
          ? 'Your filters hide every combo of the picked hands. Clear the filters or pick other hands.'
          : `Your filters leave none of ${who}'s hands.`;
        body.appendChild(help);
      } else {
        const ed = freqEditor(cur.mix);
        const n = target.cells.length;
        const what = target.kind === 'filtered' ? 'FILTERED HANDS'
          : n === 1 ? target.names[0] : `${n} HANDS`;
        const note = document.createElement('div'); note.className = 'lk-help';
        note.textContent = `${target.combos.length} combo${target.combos.length === 1 ? '' : 's'}. ${who}'s other hands stay as they play now.`;
        body.append(ed.cont, ed.sumRow, note);
        const lock = document.createElement('button'); lock.type = 'button'; lock.className = 'btn lk-go';
        lock.textContent = `LOCK ${what}`;
        lock.dataset.tip = 'Make these hands play exactly these numbers at this decision.';
        lock.addEventListener('click', async () => {
          if (staleLockClick()) return;
          const freqs = readFreqs(ed);
          if (!freqs) return;
          const edits = target.combos.map(c => ({ combo: c.name, freqs }));
          try {
            const out = await this.lockHere({ kind: 'hands', edits }, label, nodePath);
            for (const c of target.cells) this.rememberLockedCell(c, label);
            toast(`${target.kind === 'filtered' ? 'filtered hands' : handList(target.names, 4)} locked${frozenNote(out)}`);
            done();
          } catch (e) { this.fail(plainLockError(e)); }
        });
        foot.appendChild(lock);
      }
    } else if (whole.reach <= 0) {
      // nothing arrives: there is no range to shift, only single hands to set
      const help = document.createElement('div'); help.className = 'lk-help';
      help.textContent = `None of ${who}'s hands gets here in the solve, so there is no range to shift. Pick hands in the grid to set them one by one.`;
      body.appendChild(help);
    } else {
      const ed = freqEditor(whole.mix);
      body.append(ed.cont, ed.sumRow);
      const fit = this.view.fit;
      if (fit) {
        // a "Least exploitable" lock is steering this decision in the solve
        const st = document.createElement('div');
        st.className = 'lk-help lk-fit';
        const pct = v => Number.isFinite(v) ? `${(v * 100).toFixed(1)}%` : '—';
        st.innerHTML = '<b>Working towards your numbers.</b> ' + acts.map((a, k) =>
          `${esc(a.label)} ${pct(fit.achieved[k])} → ${pct(fit.target[k])}`).join(' · ') +
          '. Locked when the solve ends; one Undo removes it.';
        body.appendChild(st);
      }
      if (this.np !== 4) {
        // which hands move when the range is pushed onto the numbers
        const methods = [
          ['rake', 'Scale', 'Every hand shifts its mix by the same factor until the range hits your numbers. A hand that never takes an action still never takes it.'],
          ['quick', 'Least EV loss', 'The hands that lose the least by switching do the switching. Instant, but a perfect counter can still punish it.'],
        ];
        if (!this.multiway) {
          methods.push(['full', 'Least exploitable', 'Finds the way to hit your numbers that gives the other player the least. It starts a re-solve and locks the result when the solve ends.']);
        }
        if (!methods.some(m => m[0] === this.fitMethod)) {
          let saved = null;
          try { saved = localStorage.getItem('gtopen.fitMethod'); } catch { /* storage off */ }
          // "Least exploitable" starts a solve, so it is never the remembered default
          this.fitMethod = saved === 'quick' ? 'quick' : 'rake';
        }
        const how = document.createElement('div');
        how.className = 'lk-how';
        const cap = document.createElement('span');
        cap.className = 'dim';
        cap.textContent = 'Which hands change:';
        const seg = document.createElement('div');
        seg.className = 'seg lk-method';
        for (const [key, name, tip] of methods) {
          const b = document.createElement('button');
          b.type = 'button';
          b.textContent = name;
          b.dataset.tip = tip;
          b.className = this.fitMethod === key ? 'active' : '';
          b.addEventListener('click', () => {
            this.fitMethod = key;
            try { localStorage.setItem('gtopen.fitMethod', key); } catch { /* storage off */ }
            this.renderActions(); // the typed numbers are kept (lockDraft)
          });
          seg.appendChild(b);
        }
        how.append(cap, seg);
        body.appendChild(how);
      }
      const method = this.np === 4 ? 'range' : this.fitMethod;
      const lock = document.createElement('button'); lock.type = 'button'; lock.className = 'btn lk-go';
      lock.textContent = method === 'full' ? 'LOCK + RE-SOLVE' : 'LOCK WHOLE RANGE';
      lock.dataset.tip = method === 'full'
        ? 'Start a re-solve that steers the range onto your numbers and locks the result when it ends.'
        : `Make ${who}'s range take each action this often at this decision.`;
      lock.addEventListener('click', async () => {
        if (staleLockClick()) return;
        const freqs = readFreqs(ed);
        if (!freqs) return;
        try {
          if (method === 'full') {
            const out = await api.fit(nodePath, freqs, label, this.keepArg(nodePath));
            this.forgetLockCells(label); // a tree fit replaces per-hand marks
            this.setLockHistory(out.history); this.noteLockEdit();
            toast(`solving towards your numbers${frozenNote(out)}; locked when the solve ends`);
            document.getElementById('btn-solve-top')?.click();
          } else {
            const out = await this.lockHere({ kind: method === 'quick' ? 'fit' : 'range', freqs }, label, nodePath);
            toast(`whole range locked${frozenNote(out)}`);
          }
          done();
        } catch (e) { this.fail(e); }
      });
      foot.appendChild(lock);
      if (fit) {
        const cancel = document.createElement('button'); cancel.type = 'button'; cancel.className = 'btn ghost'; cancel.textContent = 'CANCEL';
        cancel.dataset.tip = 'Stop steering this decision. Nothing is locked.';
        cancel.addEventListener('click', async () => {
          if (staleLockClick()) return;
          try { await api.fitCancel(nodePath); toast('cancelled'); this.refresh(); }
          catch (e) { this.fail(e); }
        });
        foot.appendChild(cancel);
      }
    }
    this.appendLockFooter(foot, label, nodePath, renderGen);
    body.appendChild(foot);
    el.appendChild(wrap);
  }

  /** What "also keep the earlier play on this line" sends: nothing when the
   *  box is off or has nothing to keep, else the locked player's own earlier
   *  decisions ('own'; every decision on the line against an older server). */
  keepArg(path = this.viewPath || this.path) {
    if (!this.freezeLine || this.freezeCount(path) <= 0) return false;
    return this.keepsOwnOnly() ? 'own' : 'all';
  }

  /** The server can keep only the locked player's earlier decisions. */
  keepsOwnOnly() {
    return this.multiway || (this.serverLevel ?? 0) >= 4;
  }

  /** Lock the current node with `mode`, keeping the earlier decisions on
   *  the line too when that option is on. Returns the server's reply. */
  async lockHere(mode, label, path = this.viewPath || this.path) {
    const out = await api.lock(path, mode, label, this.keepArg(path));
    // a whole-range/solved lock recomputes every hand: drop per-cell marks
    if (mode.kind !== 'hands') this.forgetLockCells(label);
    this.setLockHistory(out.history); this.noteLockEdit();
    return out;
  }

  /** True when `path` has a decision before it on the line. */
  hasEarlierDecision(path = this.viewPath || this.path) {
    return (path || []).some(step => step.type === 'action');
  }

  /** Earlier decisions the "keep earlier play" box would still hold: action
   *  steps on the line that carry no lock yet. Only the acting player's own
   *  ones when the server can tell them apart (see keepsOwnOnly). */
  freezeCount(path = this.viewPath || this.path) {
    if (!this.view || !this.pathLabels || !this.hasEarlierDecision(path)) return 0;
    const own = this.keepsOwnOnly() && this.view.node_type === 'action';
    const hist = this.view.history || [];
    return freezeableAncestors(path, this.pathLabels, this.rootBoard(), d => !!this.lockSummary(d),
      i => !own || hist[i]?.player === this.view.player);
  }

  setLockHistory(h) {
    if (!h) return;
    if (h.locks_moved != null) {
      if (this._lastLocksMoved != null && h.locks_moved !== this._lastLocksMoved) {
        this.clearNodeCache();
      }
      this._lastLocksMoved = h.locks_moved;
    }
    this.lockHistory = h;
    this.paintLockHistory(this.els.actionList?.querySelector('.lock-history'));
    this.paintLockBadge(); // composition may include a range base from the history
    // Is the solve from before the last lock change? With two players the history
    // says so, also after a page refresh, of a save, and of a lock that was set in
    // another window. (With three the status does: clearPendingAfterSolve.) A solve
    // that runs has taken the locks up: the note stays until it has ended.
    if (h.locks_moved === false && this.pendingLockEdits && !this.solveInfo?.().running) this.locksSolved();
    if (!h.locks_moved || this.pendingLockEdits) return;
    this.pendingLockEdits = 1;
    this.renderLocksBar();
    if (!this.before) return;
    this.renderTiles(); // what the locks changed is not known until they are solved with
    this.renderEqStats();
  }

  /** Undo / redo buttons in the lock panel head, labelled with the edit
   *  each one would step over. */
  paintLockHistory(el) {
    if (!el) return;
    const h = this.lockHistory || { undo: [], redo: [] };
    el.innerHTML = '';
    for (const [dir, glyph, word, list] of [['undo', '↶', 'Undo', h.undo], ['redo', '↷', 'Redo', h.redo]]) {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'btn ghost xs lock-step';
      b.textContent = `${glyph} ${word}`;
      b.disabled = !list.length || !!this.lockStepBusy;
      const key = dir === 'undo' ? 'Ctrl+Z' : 'Ctrl+Shift+Z';
      b.setAttribute('aria-label', list.length ? `${word}: ${list[0]}` : `Nothing to ${word.toLowerCase()}`);
      b.dataset.tip = list.length
        ? `${word}: ${list[0]} (${key}).` + (list.length > 1 ? ` ${list.length - 1} more step${list.length > 2 ? 's' : ''} after this.` : '')
        : `Nothing to ${word.toLowerCase()}.`;
      b.addEventListener('click', e => { e.stopPropagation(); this.stepLockHistory(dir); });
      el.appendChild(b);
    }
  }

  async stepLockHistory(dir) {
    const list = this.lockHistory?.[dir];
    if (this.lockStepBusy || !list?.length) return;
    this.lockStepBusy = true;
    this.setLockHistory(this.lockHistory);
    try {
      const out = await (dir === 'undo' ? api.lockUndo() : api.lockRedo());
      this.lockStepBusy = false;
      this.setLockHistory(out.history); this.noteLockEdit();
      this.lockCells.clear(); // an undo/redo changes the per-hand composition
      this.saveLockCells();
      this.syncVillainLocked(out.history);
      if (out.label) toast(`${dir === 'undo' ? 'undid' : 'redid'}: ${out.label}`);
      await this.refresh();
    } catch (e) {
      this.fail(e);
      // a refused step clears the server's history: show what is left
      api.lockHistory().then(h => this.setLockHistory(h)).catch(() => {});
    } finally {
      this.lockStepBusy = false;
      this.renderVillainLocks();
    }
  }

  /** Undo/redo can add or remove a villain's profile locks: keep the
   *  villain-lock toggle in step with what the server holds. */
  syncVillainLocked(h) {
    if (this.multiway) {
      this.villainLocked = null;
      this.villainLockEvidence = null;
      return;
    }
    const players = h?.profile_players || [];
    if (this.villainLocked !== null && !players.includes(this.villainLocked)) {
      this.villainLocked = null;
      this.villainLockEvidence = null;
    } else if (this.villainLocked === null && players.length) {
      this.villainLocked = players[0];
      this.villainLockEvidence = null;
    }
  }

  /** Shared "lock as solved" + "keep earlier play" controls for the lock box. */
  appendLockFooter(foot, label, nodePath = this.viewPath || this.path, renderGen = this._refreshGen) {
    const keepN = this.freezeCount(nodePath);
    if (keepN > 0) {
      const who = this.posLabel(this.view.player);
      const own = this.keepsOwnOnly();
      const line = document.createElement('label');
      line.className = 'chk lk-line';
      line.dataset.tip = own
        ? `Ticked: how ${who} got here stays the way the solve has it, so a re-solve cannot change ${who}'s earlier play to suit this lock. ${this.oppLabel(this.view.player)}'s earlier play stays free. Unticked: ${this.multiway ? 'everyone' : 'both'} may change.`
        : 'Ticked: every earlier decision on this line stays the way the solve has it when you re-solve.';
      const box = document.createElement('input');
      box.type = 'checkbox';
      box.checked = !!this.freezeLine;
      box.addEventListener('change', () => {
        this.freezeLine = box.checked;
        try { localStorage.setItem('gtopen.freezeLine', box.checked ? '1' : '0'); } catch { /* storage off */ }
      });
      line.append(box, document.createTextNode(own
        ? ` also keep ${who}'s ${keepN === 1 ? 'earlier decision' : `${keepN} earlier decisions`} on this line as solved`
        : ` also keep the ${keepN === 1 ? 'earlier decision' : `${keepN} earlier decisions`} on this line as solved`));
      foot.prepend(line);
    }
    const freeze = document.createElement('button');
    freeze.type = 'button';
    freeze.className = 'btn ghost'; freeze.textContent = 'LOCK AS SOLVED';
    freeze.dataset.tip = 'Lock this decision the way the solve plays it now, so it stays put while you change things elsewhere and re-solve.';
    freeze.addEventListener('click', async () => {
      if (this.loadingNode || !this.view || this._refreshGen !== renderGen) return;
      try {
        const out = await this.lockHere({ kind: 'freeze' }, label, nodePath);
        toast(`locked as solved${frozenNote(out)}`);
        this.lockSel.clear(); this.lockDraft = null;
        this.refresh();
      } catch (e) { this.fail(e); }
    });
    foot.appendChild(freeze);
  }

  // ----- matrix -----

  // ----- filters -----

  filtersActive() {
    return this.filterCats.size > 0 || this.filterSuits.size > 0;
  }

  /** Does hand index hi of player p belong to the filter row or suit button
   *  under the pointer? */
  previewMatches(p, hi) {
    const pv = this.filterPreview;
    const c = this.cats[p][hi];
    return pv.type === 'suit'
      ? c.suits.has(pv.key)
      : (c.made === pv.key || c.draw === pv.key || c.eqs === pv.key || c.eqa === pv.key
        || kindKey(c) === pv.key);
  }

  /** Is this combo one the grid draws? With the pointer on a filter row
   *  (`preview`) that is the row's group alone, whatever filters are on:
   *  the same hands the bar beside the row describes. Otherwise it is the
   *  hands that pass the filters. */
  gridShows(p, hi, preview = false) {
    return preview ? this.previewMatches(p, hi) : this.handMatches(p, hi);
  }

  /** Hover preview: while the pointer is on a filter row the grid shows that
   *  group's combos only (colours and numbers), the other hands dimmed. */
  setFilterPreview(pv) {
    if (this.phone) return; // a finger does not point: the row it taps is on or off
    const same = (pv?.type === this.filterPreview?.type) && (pv?.key === this.filterPreview?.key);
    this.filterPreview = pv;
    if (!same && this.view) this.renderMatrix();
  }

  /** Does hand index hi of player p pass the active filters? */
  handMatches(p, hi) {
    if (!this.filtersActive()) return true;
    const c = this.cats[p][hi];
    let match = true;
    if (this.filterCats.size) {
      match = this.filterCats.has(c.made) || this.filterCats.has(c.draw)
        || this.filterCats.has(c.eqs) || this.filterCats.has(c.eqa)
        || this.filterCats.has(kindKey(c)); // a WHY row
    }
    if (match && this.filterSuits.size) {
      match = [...c.suits].some(t => this.filterSuits.has(t));
    }
    return this.filterMode === 'include' ? match : !match;
  }

  // ----- Exploit (max-exploit / best-response) mode -----

  exploitReady() {
    return !!(this.exploit && this.exploit.exploiter === this.player
      && this.exploit._path === JSON.stringify(this.path));
  }

  /** True when EXPLOIT cannot be computed for the viewed player (a folded
   *  player in a multiway spot has no continuation to best-respond on). */
  exploitUnavailable() {
    return this.multiway && !this.isLive(this.player);
  }

  /** Effective render mode: in EXPLOIT, strategy-style cells when the
   *  exploiter acts here, else each hand's gain from the best reply (grey
   *  for none, green for some: never the red-to-green EV scale, where the
   *  lowest value on the grid is red and "nothing to gain" read as a jam). */
  effMode() {
    if (this.mode === 'why') return this.whyShows() ? 'why' : 'strategy';
    if (this.mode !== 'exploit') return this.mode;
    return this.exploitReady() && this.exploit.player === this.exploit.exploiter
      ? 'strategy' : 'gain';
  }

  /** What "copy range" offers (range_copy.js): the hands of the player on the
   *  grid that get here and, where that player acts, those that take each
   *  action and how often a hand does. Filters count. The play is the one on
   *  the grid: the solve's, or in EXPLOIT the best reply. Nothing while the
   *  first decision, or the best reply, is still on its way. */
  copyRanges() {
    const exploit = this.mode === 'exploit' && !this.exploitUnavailable();
    if (!this.view || (exploit && !this.exploitReady())) return [];
    const p = this.player, who = this.posLabel(p);
    const hands = this.handsFor(p).filter((_, hi) => this.handMatches(p, hi));
    const part = share => hands.map(h => [comboIndex(h.c1, h.c2), h.reach * share(h)]);
    const here = hands.filter(h => h.reach >= 0.0005);
    const acts = this.view.node_type === 'action' && this.view.player === p ? this.view.actions : [];
    return [
      { name: `all of ${who}'s ${this.filtersActive() ? 'filtered ' : ''}hands here`, entries: part(() => 1) },
      ...acts.map((a, k) => ({
        name: `${who}${exploit ? "'s best reply" : ''}: ${a.label}`,
        entries: part(h => h.strategy?.[k] || 0),
        strategy: here.map(h => [comboIndex(h.c1, h.c2), h.strategy?.[k] || 0]),
      })),
    ];
  }

  /** In EXPLOIT the grid shows every hand of the player's range, not only
   *  the ones the solve brings here: the best reply with a hand does not
   *  depend on how often that hand arrives, and the hand under review is
   *  often one the solve plays another way earlier on. */
  showsWholeRange(p) {
    return this.mode === 'exploit' && this.exploitReady() && p === this.player;
  }

  /** How much of a hand counts at this node: how often it gets here, or in
   *  EXPLOIT its weight in the starting range (see showsWholeRange). */
  presence(h, p) {
    return this.showsWholeRange(p) ? (h.weight ?? h.reach) : h.reach;
  }

  /** Hand array driving the matrix: the exploit overlay (strategy = BR
   *  actions, ev = gain vs current) when active, else the solver view. */
  handsFor(p) {
    if (this.mode === 'exploit' && this.exploitReady() && p === this.player) {
      if (!this._exploitHands) {
        this._exploitHands = this.exploit.hands.map(h => ({
          ...h,
          strategy: h.br_strategy || null,
          ev: h.gain != null ? h.gain : null,
          eq: null,
          evs: h.evs || null,
        }));
      }
      return this._exploitHands;
    }
    return this.view.players[p].hands;
  }

  async loadExploit() {
    if (this._exploitLoading || this.exploitUnavailable()) return;
    this._exploitLoading = true;
    const forPath = JSON.stringify(this.path), forPlayer = this.player;
    // Generation guard: path/player alone can't tell a stale response apart
    // when the STRATEGY changed under the same path (a lock, a re-solve, or a
    // session swap that lands on the same root) — refresh()/reset() bump the
    // generation and the old best response is discarded instead of installed
    // over the new state (where its hands wouldn't even index the new tree).
    const gen = this._exploitGen;
    let stale = false;
    try {
      const ex = await api.exploit(this.path, this.player);
      if (gen === this._exploitGen && JSON.stringify(this.path) === forPath
          && this.player === forPlayer && this.mode === 'exploit') {
        ex._path = forPath;
        this.exploit = ex;
        this._exploitHands = null;
        this.renderActions();
        this.renderMatrix();
        this.renderLegend();
        this.renderHandsPanel(); // the combo tiles show the best reply too
      } else {
        stale = true; // user navigated / toggled player / left exploit mid-flight
      }
    } catch (e) {
      this.fail(e);
      this.els.matrix.style.opacity = ''; // un-dim; grid keeps its last paint
    }
    finally { this._exploitLoading = false; }
    // A discarded stale response leaves no request outstanding (the concurrent
    // renderMatrix call early-returned on _exploitLoading), so re-issue for the
    // CURRENT path/player — otherwise the view wedges on the 'computing…'
    // banner with the previous node's dimmed grid until some other interaction.
    if (stale && this.mode === 'exploit' && !this.exploitReady() && !this.exploitUnavailable()) this.loadExploit();
  }

  // ----- WHY: the reasons behind a bet -----

  /** Why WHY has nothing to show at this point, in plain words; null when it has. */
  whyBlock() {
    if (!this.view) return 'No spot loaded.';
    if (this.np === 4) return 'WHY is for two and three players only for now.';
    if (this.sizes) return 'WHY reads the loaded solve. Go back to it to see the reasons.';
    if (this.locksOff) return 'WHY reads the solve with your locks. Switch LOCKS back to ON to see the reasons.';
    if (this.view.node_type !== 'action') return 'Nobody acts here. WHY explains a bet: pick a decision in the line above.';
    if (!this.view.actions.some(a => a.kind === 'bet' || a.kind === 'raise')) {
      return `${this.posLabel(this.view.player)} cannot bet or raise here, so there is no bet to explain.`;
    }
    // the range hardly ever bets here and no size was picked: nothing to explain
    const quiet = this.whyQuiet();
    if (quiet) return quiet;
    // a lock changed and no solve has finished since: the reasons would be
    // read off the old solve, with the locked play pasted on top
    const solve = this.solveInfo?.() || { label: 'RE-SOLVE', running: false };
    if (this.pendingLockEdits > 0) {
      return solve.running ? 'Solving again with your locks in place. WHY shows the reasons when it finishes.'
        : `A lock changed after this was solved, so the reasons would be read off the old solve. Press ${solve.label} first.`;
    }
    // the server gives no reasons off a solve that runs, and the numbers here move
    if (solve.running) return 'A solve is running. WHY shows when it stops or finishes.';
    if (neverSolved(this.live?.st)) return `This spot is not solved yet, so there are no reasons to show. Press ${solve.label} first.`;
    return null;
  }

  /** The grid can show the reasons: there is a bet, and these are the bettor's hands. */
  whyShows() {
    return !this.whyBlock() && this.player === this.view.player;
  }

  /** The bet or raise WHY explains: the one picked on the tiles, else the one used most. */
  whyTarget() {
    const acts = this.view.actions;
    const bets = k => acts[k]?.kind === 'bet' || acts[k]?.kind === 'raise';
    if (this.actionFilter != null && bets(this.actionFilter)) return this.actionFilter;
    const hands = this.view.players[this.view.player].hands;
    let best = -1, most = -1;
    acts.forEach((a, k) => {
      if (!bets(k)) return;
      let m = 0;
      for (const h of hands) if (h.strategy) m += h.reach * h.strategy[k];
      if (m > most) { most = m; best = k; }
    });
    return best;
  }

  whyKey() {
    return `${JSON.stringify(this.path)}|${this.whyTarget()}`;
  }

  whyReady() {
    return !!this.why && !this.whyBlock() && this.why.key === this.whyKey();
  }

  /** The action the bet is compared with: the check, or the call facing a bet
   *  (the server's own default, see reasons_plan). */
  whyBase() {
    return this.view.actions.findIndex(a => a.kind === 'check' || a.kind === 'call');
  }

  /** Which of the two actions compared the range hardly ever takes here. The
   *  solve never learned the play after such an action: the server works it
   *  out on the side before it splits (see sideNote). */
  whyRare() {
    if (!this.view || this.view.node_type !== 'action') return [];
    const key = this.whyKey();
    const c = this._whyRare;
    if (c && c.view === this.view && c.key === key) return c.list;
    const list = rareLines(this.view.players[this.view.player].hands, [this.whyBase(), this.whyTarget()]);
    this._whyRare = { view: this.view, key, list };
    return list;
  }

  /** The range hardly ever makes the bet WHY would explain, and nobody picked
   *  it: the words for that (null otherwise). A size picked on the action
   *  tiles is explained all the same: what the bet would gain and cost. With
   *  three players a bet or a check hardly made cannot be (unsolvedNote). */
  whyQuiet() {
    const acts = this.view.actions, target = this.whyTarget();
    if (this.threeWay) {
      const v = verbsOf(acts[target], acts[this.whyBase()]);
      return unsolvedNote(this.whyRare(), this.whyBase(), this.posLabel(this.view.player), v, this.actionFilter === target);
    }
    if (this.actionFilter === target) return null;
    const rare = this.whyRare().find(r => r.action === target);
    if (!rare) return null;
    const v = verbsOf(acts[target], acts[this.whyBase()]);
    return `${this.posLabel(this.view.player)} ${v.does} ${howRarely(rare.share)} here, so there is no ${v.act} to explain. ` +
      `Click a ${v.act}'s tile to see what it would gain and cost.`;
  }

  /** The node or the strategies changed: a finished answer is stale. A request
   *  still in flight is left alone: the server ends it by itself if anything
   *  it reads has changed, so what it brings back is good when it lands. */
  dropWhy() {
    this.why = null;
    if (this._whyAsk && !this._whyAsk.loading) this._whyAsk = null;
  }

  /** Ask for the reasons when the WHY view or tab is open and they are not in. */
  ensureWhy() {
    if (this.whyBlock() || this.whyReady()) return;
    const key = this.whyKey();
    if (this._whyAsk?.key === key) return; // in flight, or failed: see the retry button
    this.loadWhy(key);
  }

  async loadWhy(key, retried = false) {
    const ask = this._whyAsk = { key, loading: true, done: 0, total: 0, error: null };
    const actor = this.view.player;
    const target = this.whyTarget();
    const labels = this.cats.map(cats => cats.map(storyGroup));
    const groups = this.threeWay ? labels : labels[1 - actor];
    const own = labels[actor];
    const acts = this.view.actions;
    const path = this.path.slice();
    const tick = setInterval(async () => {
      try {
        const p = await api.whyProgress();
        if (this._whyAsk === ask && ask.loading && p.running) {
          const stage = ask.line;
          ask.done = p.done; ask.total = p.total;
          ask.line = !!p.line; ask.rounds = p.line_rounds || 0;
          // the words change when the side solve is over: paint them anew
          if (stage !== ask.line) { this.renderLegend(); this.renderHandsPanel(); }
          else this.paintWhyProgress();
        }
      } catch { /* the answer itself will say what is wrong */ }
    }, 500);
    let again = false;
    try {
      const reply = await api.why(path, target, groups);
      if (this._whyAsk !== ask) return; // a newer question took over
      ask.loading = false;
      // a server from before the side solve reads a hardly played line off
      // the solve as it is: those reasons are guesses, so none are shown
      if (!reply.aside && (reply.base_solved === false || reply.target_solved === false)) {
        throw new Error('WHY needs the newer GTOpen for this decision: restart GTOpen.');
      }
      if (this.view && !this.whyBlock() && this.whyKey() === key) {
        const why = this.threeWay ? readSplit(reply, p => this.posLabel(p)) : readWhy(reply);
        why.key = key;
        why.own = own;
        // what the chart of a hand's popup asks the server with (whyChartHtml)
        why.ask = { path, target, groups };
        why.against = new Map();
        why.verbs = verbsOf(acts[target], acts[why.base]);
        why.verbs.other = this.oppLabel(actor);
        why.verbs.pot = this.view.pot;
        // gains this close count as the same either way: half a percent of the pot
        why.eps = Math.max(0.01, 0.005 * (this.view.pot || 0));
        why.byCombo = new Map(why.hands.map((h, i) => [comboIndex(h.c1, h.c2), i]));
        why.byName = new Map();
        why.hands.forEach(h => {
          why.byName.set(cardToString(h.c1) + cardToString(h.c2), h);
          why.byName.set(cardToString(h.c2) + cardToString(h.c1), h);
        });
        this.why = why;
        this._whyAsk = null;
      } else {
        this._whyAsk = null; // the page moved on meanwhile
      }
    } catch (e) {
      if (this._whyAsk !== ask) return;
      ask.loading = false;
      const msg = String(e?.message || e);
      // a line that was never solved stays unsolved, a big tree stays big:
      // asking again changes nothing
      ask.final = /^(\d+ — )?(Nothing after|This spot is too big)/.test(msg);
      if (/strategies changed/.test(msg) && !retried) again = true;
      else ask.error = /solve is running/.test(msg) ? 'A solve is running. WHY shows when it stops or finishes.'
        : (e?.status === 404 || e?.status === 405) ? 'WHY needs the newer GTOpen: restart GTOpen.'
        : /strategies changed/.test(msg) ? 'The strategies changed while this was being worked out.'
        : msg.replace(/^\d+ — /, '');
    } finally {
      clearInterval(tick);
    }
    if (again) {
      this._whyAsk = null;
      if ((this.mode === 'why' || this.handsTab === 'why') && !this.whyBlock() && this.whyKey() === key) {
        return this.loadWhy(key, true);
      }
      return;
    }
    this.renderActions();
    this.renderMatrix();
    this.renderLegend();
    this.renderHandsPanel();
  }

  /** The why-hands of the combos a grid cell shows. */
  whyCellHands(i, j, preview = false) {
    const p = this.player, idx = this.handIdx[p], out = [];
    for (const [a, b] of cellCombos(cellInfo(i, j))) {
      const hi = idx.get(comboIndex(a, b));
      if (hi === undefined || !this.gridShows(p, hi, preview)) continue;
      const k = this.why.byCombo.get(comboIndex(a, b));
      if (k !== undefined) out.push(this.why.hands[k]);
    }
    return out;
  }

  /** A grid cell's bet in one short word: the kind of bet its hands make. */
  whyCellWord(i, j, story, preview = false) {
    const why = this.why;
    if (this.threeWay) return wayWord(story.main, why);
    const groups = new Set(this.whyCellHands(i, j, preview).map(h => why.own[why.byCombo.get(comboIndex(h.c1, h.c2))]));
    const type = betType(story.parts, { river: why.river, told: why.told, base: why.verbs.base, size: why.verbs.size, sort: sortOfGroups(groups) });
    return { value: 'value', denial: 'eq. denial', stops: 'stops bluffs', bluff: 'bluff', semi: 'semi-bluff', block: 'block', chop: 'chop' }[type?.main] || '';
  }

  /** The letters that a word has room for in a cell of a narrow window. */
  whyRoom() {
    const cell = this.cells?.[0], sub = cell?.querySelector?.('.sub');
    if (!sub || !cell.clientWidth || !matchMedia('(max-width: 1500px)').matches) return Infinity;
    const { fontSize, paddingLeft } = getComputedStyle(sub);
    // 0.48: the width of a letter in the font of these words (app.css)
    return Math.floor((cell.clientWidth - parseFloat(paddingLeft)) / (0.48 * parseFloat(fontSize)));
  }

  /** "working out…" with a bar: under the grid and in the WHY tab. */
  whyProgressHtml() {
    const ask = this._whyAsk;
    const who = this.posLabel(this.view.player);
    const verbs = verbsOf(this.view.actions[this.whyTarget()], null);
    if (ask?.error) {
      return `<span class="why-wait">${esc(ask.error)}${ask.final ? '' : ' <button type="button" class="btn sm why-retry">TRY AGAIN</button>'}</span>`;
    }
    // first the play after a hardly made action, on the side (see sideNote);
    // known from the grid before the server says so
    const acts = this.view.actions, base = this.whyBase();
    const side = (ask?.line || (ask?.loading && !ask.total)) &&
      sideNote(this.whyRare(), base, who, verbsOf(acts[this.whyTarget()], acts[base]));
    if (side) {
      return `<span class="why-wait"><span class="why-prog busy"><i></i></span>` +
        `<span>${esc(side.text)}… <b class="why-rounds">${ask.rounds ? `${ask.rounds} rounds` : ''}</b></span>` +
        `<button type="button" class="info-dot" data-tip-click data-tip="${esc(side.tip)}">?</button></span>`;
    }
    const f = ask?.total ? ask.done / ask.total : 0;
    return `<span class="why-wait"><span class="why-prog"><i style="width:${(f * 100).toFixed(1)}%"></i></span>` +
      `<span>Working out why ${esc(who)} ${esc(verbs.head)}… <b class="why-pct">${ask?.total ? `${Math.round(f * 100)}%` : ''}</b></span>` +
      `<button type="button" class="info-dot" data-tip-click data-tip="${this.threeWay
        ? 'Every card that can come is played out on its own. A big flop can take a minute; turns and rivers take a second or two.'
        : 'Each hand the other player can hold is priced on its own. A flop takes a few seconds; turns and rivers take less.'} ` +
      `Once it is done, coming back to this spot is instant.">?</button></span>`;
  }

  /** Why a hand's popup shows its strategy and not its reasons in the WHY
   *  view, in a line: there is nothing to explain, or the reasons are not in. */
  whyWaitNote() {
    const block = this.whyBlock();
    if (block) return block;
    const actor = this.view.player;
    if (this.player !== actor) return `${this.posLabel(actor)} acts here: WHY explains ${this.posLabel(actor)}'s hands.`;
    if (this.whyReady()) return '';
    const ask = this._whyAsk;
    if (ask?.error) return ask.error;
    // what is being worked out, as the progress line has it
    const acts = this.view.actions, base = this.whyBase();
    const v = verbsOf(acts[this.whyTarget()], acts[base]);
    const who = this.posLabel(actor);
    const side = (ask?.line || !ask?.total) && sideNote(this.whyRare(), base, who, v);
    return `${side ? `${side.text}.` : `WHY is working out why ${who} ${v.head}.`} The reasons show here when it is done.`;
  }

  paintWhyProgress() {
    const ask = this._whyAsk;
    if (ask?.line) {
      document.querySelectorAll('#view-browse .why-rounds').forEach(b => { b.textContent = ask.rounds ? `${ask.rounds} rounds` : ''; });
      return;
    }
    if (!ask?.total) return;
    const f = ask.done / ask.total;
    document.querySelectorAll('#view-browse .why-prog i').forEach(i => { i.style.width = `${(f * 100).toFixed(1)}%`; });
    document.querySelectorAll('#view-browse .why-pct').forEach(b => { b.textContent = `${Math.round(f * 100)}%`; });
  }

  wireWhyRetry(el) {
    el.querySelector('.why-retry')?.addEventListener('click', () => {
      this._whyAsk = null;
      this.ensureWhy();
      this.renderLegend();
      this.renderHandsPanel();
    });
  }

  renderWhyLegend(el) {
    const note = text => {
      const k = document.createElement('span');
      k.className = 'key dim';
      k.textContent = text;
      el.appendChild(k);
    };
    const block = this.whyBlock();
    if (block) { note(block); return; }
    const actor = this.view.player;
    if (this.player !== actor) {
      note(`These are ${this.posLabel(this.player)}'s hands. ${this.posLabel(actor)} acts here: WHY explains ${this.posLabel(actor)}'s bet.`);
      return;
    }
    if (!this.whyReady()) {
      el.innerHTML = this.whyProgressHtml();
      this.wireWhyRetry(el);
      return;
    }
    const rest = this.why.verbs.restKey;
    // the river has no card to come: nothing to draw to, no free card to deny
    const { told, river } = this.why;
    const key = this.threeWay ? waysKey(this.why) : gainsKey({ told, river, base: this.why.verbs.base });
    el.innerHTML = keyHtml(key, { colors: WHY_FILL, rest });
  }

  /** The WHY tab: where the gain of all the bets comes from, then one line
   *  per kind of hand. */
  renderWhyPanel(content) {
    const set = html => {
      // hovering the grid repaints this panel: leave it alone when nothing changed
      if (content.firstElementChild?.classList.contains('why-wrap') && content._why === html) return;
      content.innerHTML = html;
      content._why = html;
      this.wireWhyRetry(content);
      // a previewed row that is gone no longer holds the pointer
      const pv = this.filterPreview;
      if (pv?.type === 'cat' && pv.key.startsWith('kind:') && !content.querySelector(`.why-row[data-key="${pv.key}"]`)) {
        this.setFilterPreview(null);
      }
    };
    const block = this.whyBlock();
    if (block) { set(`<div class="why-wrap"><div class="dim why-msg">${esc(block)}</div></div>`); return; }
    this.ensureWhy();
    if (!this.whyReady()) { set(`<div class="why-wrap"><div class="why-msg">${this.whyProgressHtml()}</div></div>`); return; }
    const why = this.why, v = why.verbs;
    const who = this.posLabel(this.view.player);
    if (!why.rows) {
      const opts = { base: v.base, size: v.size, river: why.river, told: why.told };
      const own = (h, i) => why.own[i];
      why.rows = this.threeWay ? splitRows(why.hands, own, why) : handTypeRows(why.hands, own, opts);
      why.all = this.threeWay ? splitStory(why.hands, why) : rangeStory(why.hands);
    }
    const pct = x => `${Math.round(x * 100)}%`;
    const bar = sh => why.parts.map(n => `<div style="width:${(sh[n] * 100).toFixed(1)}%;background:${WHY_FILL[n]}"></div>`).join('');
    // every row is a filter, as in the FILTERS tab: point to see its hands, click to keep it
    const tip = 'Point at the row and the grid shows these hands only. Click to keep the filter on.';
    const on = key => this.filterCats.has(`kind:${key}`);
    const rows = why.rows.map(r => {
      // the kind of bet first, then where its money comes from (a part that
      // has the kind's own name is not named twice)
      const kind = typeLabel(r.type, v);
      const type = kind ? `<b class="ty">${kind}.</b> ` : '';
      const gains = r.gains.map(g => {
        const label = g.label ?? why.label(g.part, r.own);
        return label === kind ? g.text[0].toUpperCase() + g.text.slice(1)
          : `<em>${esc(label)}:</em> ${esc(g.text)}`;
      }).join('; ');
      const cost = r.cost ? `Cost: ${esc(r.cost.text)}.` : '';
      const text = r.quiet || !gains ? `${v.quiet} ${cost}` : `${type}${gains}. <span class="c">${cost}</span>`;
      return `<div class="why-row${r.quiet ? ' quiet' : ''}${on(r.key) ? ' sel' : ''}" data-key="kind:${r.key}">` +
        `<div class="n" data-tip="${tip}">${r.title}<small>${r.examples.join(' ')}</small></div>` +
        `<div class="f">${pct(r.bet)}<small>${v.count}</small></div><div class="b">${r.quiet ? '' : bar(r.shares)}</div>` +
        `<div class="t">${text}</div></div>`;
    }).join('') +
      // a kind kept on at another decision that has no line here stays in
      // sight, so it can be taken off
      GROUPS.filter(([key]) => on(key) && !why.rows.some(r => r.key === key)).map(([key, title]) =>
        `<div class="why-row quiet sel" data-key="kind:${key}"><div class="n">${title}</div><div class="f"></div><div class="b"></div>` +
        `<div class="t">No line here: fewer than two combos. Click to take the filter off.</div></div>`).join('');
    const a = why.all;
    const allLabel = n => why.label(n);
    // the range hardly ever checks: said once on top, for the range as a whole
    const range = rangeBet(why.hands, why.baseShare, v, why.eps);
    const whoEsc = esc(who);
    const all = a.any
      ? `<div class="why-all">${why.parts.filter(n => a.shares[n] > 0.005).map(n =>
          `<div style="width:${(a.shares[n] * 100).toFixed(1)}%;background:${WHY_FILL[n]}">` +
          `${a.shares[n] > (allLabel(n).length > 8 ? 0.24 : 0.14) ? `${esc(allLabel(n))} ` : ''}${a.shares[n] > 0.04 ? pct(a.shares[n]) : ''}</div>`).join('')}</div>` +
        `<div class="why-sub">All of ${whoEsc}'s ${v.count.toLowerCase()} together: where the gain comes from.${this.threeWay ? ` ${esc(oftenText(a, why, v.act))}` : ''}</div>` +
        (range ? `<div class="why-sub why-range"><b>Range ${v.act}.</b> ${esc(rangeBetText(range, who, v))}</div>` : '')
      : `<div class="why-sub">${whoEsc} hardly ever ${v.does} this size here.</div>`;
    set(`<div class="why-wrap${this.threeWay ? ' three' : ''}"><div class="why-head"><b>WHY ${whoEsc} ${v.head} HERE</b>` +
      // the "?" stays on the line of the last word
      `<span>what each kind of hand gains by ${v.doing} instead of <span class="why-end">${v.basing} ` +
      `<button type="button" class="info-dot" data-tip-click data-tip="` + (this.threeWay ? splitTip(v)
        : `The split is exact: for every hand the gains and costs add up to what ${v.doing} earns it more than ${v.basing}, with the hand playing its best after either.`) +
      // (a lock at the decision itself, a player model's too: no balance there)
      (this.threeWay && this.view.locked ? ` ${lockNote(v)} `
        : ` A hand that does both earns the same either way: balance sets how often it ${v.does}. `) +
      `A kind of hand with fewer than two combos here gets no line.` +
      (why.aside ? ` ${whoEsc} hardly ever ${why.baseSolved && why.baseShare < 0.05 ? `${v.base}s` : `${v.does} this size`} here, so the solve never learned the play after it. ` +
        `WHY worked that play out on the side to get these numbers. Your solve is as it was.` : '') +
      `">?</button></span></span></div>` +
      all + rows + `</div>`);
  }

  /** A combo's two cards with their suits, as the combo tiles write them. */
  comboNameHtml(a, b) {
    const one = c => `<span class="suit-${SUITS[suit(c)]}">${RANKS[rank(c)]}${SUIT_GLYPH[SUITS[suit(c)]]}</span>`;
    return one(a) + one(b);
  }

  whyNum(x) { return this.threeWay ? amount(x) : signed(x); }

  /** What WHY says of some hands together, with the `shares` its bars draw. */
  whyStory(hands) {
    return this.threeWay ? splitStory(hands, this.why) : cellStory(hands);
  }

  /** The rows of a three-player split: how often it goes each way, what the
   *  bet and the check make then and what that adds, with the words below. */
  whyWayRows(story) {
    const v = this.why.verbs;
    const ev = x => amount(x).replace('+', '');
    const row = (label, often, x, gain, bar) => `<b class="l">${esc(label)}</b><span>${often}</span><span>${ev(x.ev)}</span><span>${ev(x.base_ev)}</span>` +
      `<b class="v${gain < 0 ? ' cost' : ''}">${amount(gain)}</b>${bar}`;
    return `<div class="ways"><span class="h l">after the ${v.act}</span><span class="h">happens</span><span class="h">${v.act} makes</span>` +
      `<span class="h">${v.base} makes</span><span class="h">adds</span><span></span>` +
      wayRows(story, this.why.nameOf).map(r => row(r.label, `${Math.round(r.often * 100)}%`, r, r.gain,
        `<span class="bar"><i style="width:${(r.width * 100).toFixed(0)}%;background:${r.gain > 0 ? WHY_FILL[r.part] : WHY_COST}"></i></span>`) +
        `<span class="w">${esc(r.text)}</span>`).join('') +
      `<i class="sum"></i>` + row('Together', '', story, story.net, '') + `</div>`;
  }

  /** The rows of a split (a part, its amount, a bar and the words). */
  whyPartRows(rows) {
    return rows.map(r => {
      const gain = r.amount > 0;
      return `<div class="pr"><span class="l">${r.label}</span>` +
        `<span class="v${gain ? '' : ' cost'}">${this.whyNum(r.amount)}</span>` +
        `<span class="bar"><i style="width:${(r.width * 100).toFixed(0)}%;background:${(gain && WHY_COLORS[r.part]) || WHY_COST}"></i></span>` +
        `<span class="w">${r.only ? `<b class="only">Only ${this.whySubsetHtml(r.only)}:</b> ` : ''}${r.text}</span></div>`;
    }).join('');
  }

  /** Some of a hand's combos in words, the cards in their suit colours:
   *  "Q♠8♠", "with a ♠", "3 of 12 combos". */
  whySubsetHtml(sub) {
    const mark = (c, text) => `<span class="suit-${SUITS[c]}">${text}</span>`;
    return subsetWords(sub, {
      card: c => mark(suit(c), RANKS[rank(c)] + SUIT_GLYPH[SUITS[suit(c)]]),
      suitMark: s => mark(s, SUIT_GLYPH[SUITS[s]]),
    });
  }

  /** The combos of a cell in WHY, each with its own split (nothing averaged). */
  whyComboStories(i, j) {
    const why = this.why, v = why.verbs;
    if (this.threeWay) return splitCombos(this.whyCellHands(i, j), why);
    return comboStories(this.whyCellHands(i, j), {
      base: v.base, size: v.size, river: why.river, told: why.told,
      ownOf: h => why.own[why.byCombo.get(comboIndex(h.c1, h.c2))],
    });
  }

  /** How often some hands together fold where WHY explains a raise. */
  whyFolds(hands) {
    const { player, actions, players } = this.view;
    const k = actions.findIndex(a => a.kind === 'fold');
    if (k < 0) return 0;
    let folds = 0, all = 0;
    for (const h of hands) {
      const { reach, strategy } = players[player].hands[this.handIdx[player].get(comboIndex(h.c1, h.c2))];
      if (!strategy) continue;
      folds += reach * strategy[k];
      all += reach;
    }
    return all > 0 ? folds / all : 0;
  }

  /** The one-hand popup in WHY: what the bet gains and costs this hand, for
   *  its combos together and then combo by combo. */
  whyPopHtml(i, j) {
    const split = this.whySplit(i, j);
    if (!split) return '';
    const { hs, agg, rows, type, net } = split, v = this.why.verbs;
    const name = cellInfo(i, j).label;
    const head = type => `<div class="why-pop"><div class="ph"><b>${name}${type ? ` · ${type}` : ''}</b>` +
      `<span><b>${v.does} ${Math.round(agg.bet * 100)}%</b> · ${v.doing} compared with ${v.basing}</span></div>`;
    const list = this.whyComboList(this.whyComboStories(i, j));
    if (this.threeWay) {
      return head('') + this.whyWayRows(agg) + `<div class="pf">${esc(lastLine(agg, name, v, !!this.view.locked))}</div>` + list + `</div>`;
    }
    const body = this.whyPartRows(rows);
    return head(type) +
      (body || `<div class="pf">Nothing to gain or lose either way.</div>`) +
      (body ? `<div class="pr pr-net"><span class="l">${v.act} − ${v.base}</span><span class="v">${this.whyNum(net)}</span></div>` : '') +
      (body ? `<div class="pf">${esc(popFoot(agg, name, v))}</div>` : '') +
      (body ? this.whyChartHtml(i, j, hs, rows) : '') + list + `</div>`;
  }

  /** What a hand's popup in WHY is made of: its bets in WHY (`hs`), their story
   *  together (`agg`) and, with two players, the reasons (`rows`), the kind of
   *  bet (`type`, markup) and what the bet gains over the check (`net`). Null
   *  for a hand without reasons. */
  whySplit(i, j) {
    const hs = this.whyCellHands(i, j);
    if (!hs.length) return null;
    const why = this.why, v = why.verbs;
    const agg = this.whyStory(hs);
    if (!agg.any) return null;
    agg.fold = this.whyFolds(hs);
    if (this.threeWay) return { hs, agg, rows: wayRows(agg, why.nameOf).map(r => ({ label: esc(r.label), amount: r.gain })), type: '', net: agg.net };
    const groups = new Set(hs.map(h => why.own[why.byCombo.get(comboIndex(h.c1, h.c2))]));
    const own = groups.size === 1 ? [...groups][0] : null, sort = sortOfGroups(groups);
    const ownOf = h => why.own[why.byCombo.get(comboIndex(h.c1, h.c2))];
    // a reason that is only some combos' says so (Q8s on a spade flop: only
    // Q♠8♠, the flush, is called by worse)
    const rows = popRows(agg, { own, sort, base: v.base, river: why.river, told: why.told, hands: hs });
    // the kind of bet: the hand's, or when its combos make different kinds,
    // the kind most of them make and then the others by name
    const kinds = agg.bet > MIXES ? comboKinds(hs, { base: v.base, size: v.size, river: why.river, told: why.told, ownOf }) : null;
    const type = agg.bet <= MIXES ? ''
      : !kinds ? typeLabel(betType(agg.parts, { sort, river: why.river, told: why.told, base: v.base, size: v.size }), v)
      : typeLabel(kinds.main.type, v) + ` <span class="ex">(${kinds.others.length > 2 ? 'the other combos differ'
          : kinds.others.map(k => `${this.whySubsetHtml(k.sub)}: ${typeLabel(k.type, v).toLowerCase()}`).join('; ')})</span>`;
    return { hs, agg, rows, type, net: netOf(agg.parts).net };
  }

  /** A hand's reasons for a phone's sheet, whatever the grid shows. While they
   *  are worked out the progress, and where there are none the words for that. */
  whyHandHtml(i, j) {
    const note = text => `<div class="dim why-msg">${esc(text)}</div>`;
    if (!this.whyShows()) return note(this.whyWaitNote());
    this.ensureWhy();
    if (!this.whyReady()) return `<div class="why-msg">${this.whyProgressHtml()}</div>`;
    return this.whyPopHtml(i, j) || note('No reasons for this hand: it does not get here.');
  }

  /** The popup of a hand has the small chart of the other player's range
   *  (why_against.js): two players, a server that knows the question, and
   *  not a phone, whose screen the popup would fill. */
  whyChartOn() {
    return !this.threeWay && (this.serverLevel ?? 0) >= AGAINST_LEVEL && !this.phone;
  }

  /** The chart under the lines of a hand's popup: which of the other player's
   *  hands each line is about. `hs`: the hand's combos, `rows`: its lines.
   *  The numbers of a combo are asked for once and kept with the split. */
  whyChartHtml(i, j, hs, rows) {
    if (!this.whyChartOn()) return '';
    const why = this.why, who = this.oppLabel(this.view.player);
    const { live, weight } = weighing(hs);
    const got = h => why.against.get(comboIndex(h.c1, h.c2));
    const missing = live.filter(h => got(h) === undefined);
    if (missing.length) {
      this.askWhyAgainst(i, j, missing);
      return chartHtml(null, who, `Working out which of ${who}’s hands each line is about…`);
    }
    const chart = whoChart(live.map(h => ({ ...got(h), weight: weight(h) })), rows);
    return chartHtml(chart, who, 'Which hands these are could not be worked out here.');
  }

  /** Ask the server which hands the lines of some combos are about, and draw
   *  the popup again when the answer is in and the popup still shows them. */
  askWhyAgainst(i, j, hands) {
    const why = this.why, cellEl = this.cells[i * 13 + j];
    clearTimeout(this._againstTimer);
    // the pointer crosses many hands on its way: only the one it rests on is asked about
    this._againstTimer = setTimeout(async () => {
      if (this.why !== why || this.popCell !== cellEl) return;
      let list = null;
      try {
        list = (await api.whyAgainst(why.ask.path, why.ask.target, hands.map(h => [h.c1, h.c2]), why.ask.groups))?.hands;
      } catch { /* the chart says that there is nothing to show */ }
      hands.forEach((h, n) => why.against.set(comboIndex(h.c1, h.c2), list?.[n] ?? null));
      if (this.why === why && this.popCell === cellEl) this.showHandPop(i, j, cellEl);
    }, AGAINST_WAIT);
  }

  /** One line per combo of the popup: how often it bets, where its gain comes
   *  from (the bar), the gains, the costs and what is left. */
  whyComboList(combos) {
    if (combos.length < 2) return '';
    const { parts, verbs: v } = this.why;
    const maxReach = Math.max(...combos.map(c => c.hand.reach), 0);
    return `<div class="pc-list"><div class="pc pc-head"><span>each combo</span>` +
      `<span>${v.does}</span><span></span><span>gains</span><span>costs</span><span>${v.act} − ${v.base}</span></div>` +
      combos.map(c => {
        const segs = parts.map(n => `<i style="width:${(c.width * c.shares[n] * 100).toFixed(1)}%;background:${WHY_FILL[n]}"></i>`).join('');
        const dim = c.hand.reach < maxReach * 0.01;
        return `<div class="pc${dim ? ' dim' : ''}"><span class="n">${this.comboNameHtml(c.hand.c1, c.hand.c2)}</span>` +
          `<span class="f">${Math.round(c.bet * 100)}%</span><span class="bar">${segs}</span>` +
          `<span class="g">${this.whyNum(c.gains)}</span><span class="c">${this.whyNum(c.costs)}</span>` +
          `<span class="net">${this.whyNum(c.net)}</span></div>`;
      }).join('') + `</div>`;
  }

  /** The HANDS tab in the WHY view: every combo of the hand with its own
   *  gains, costs and words. */
  whyCombosHtml(i, j) {
    const v = this.why.verbs;
    const combos = this.whyComboStories(i, j);
    if (!combos.length) return '';
    return `<div class="why-pop why-combos"><div class="pf top">Each combo on its own: what ${v.doing} gains and costs it, compared with ${v.basing}.` +
      (this.threeWay ? ` <button type="button" class="info-dot" data-tip-click data-tip="${splitTip(v)}">?</button>` : '') + `</div>` +
      combos.map(c => {
        const body = this.threeWay ? this.whyWayRows(c) : this.whyPartRows(c.rows);
        const type = typeLabel(c.type, v);
        return `<div class="wc"><div class="ph"><b>${this.comboNameHtml(c.hand.c1, c.hand.c2)}${type ? ` · ${type}` : ''}</b>` +
          `<span><b>${v.does} ${Math.round(c.bet * 100)}%</b> · ${v.act} − ${v.base} <b>${this.whyNum(c.net)}</b></span></div>` +
          (body || `<div class="pf">Nothing to gain or lose either way.</div>`) + `</div>`;
      }).join('') + `</div>`;
  }

  renderExploitBanner(el) {
    const b = document.createElement('div');
    b.className = 'exploit-banner';
    if (this.exploitUnavailable()) {
      b.innerHTML = `<b>EXPLOIT</b> ${esc(this.posLabel(this.player))} has folded on this line, so there is no reply to work out.`;
    } else if (!this.exploitReady()) {
      b.innerHTML = `<b>EXPLOIT</b> working out ${esc(this.posLabel(this.player))}'s best reply…`;
    } else {
      const e = this.exploit;
      const tip = valueTip(this);
      if (tip) b.dataset.tip = tip;
      const nm = esc(this.posLabel(e.exploiter));
      const other = esc(this.oppLabel(e.exploiter));
      const plays = this.oppCount(e.exploiter) > 1 ? 'they play' : `${other} plays`;
      const mine = e.locked && e.player === e.exploiter;
      b.innerHTML = e.avg_gain != null
        ? `<b>EXPLOIT</b> ${nm}'s best reply to ${other} as ${plays} now: ` +
          `<b>${fmt(e.avg_br_ev)}</b> a hand from here instead of ${fmt(e.avg_cur_ev)} ` +
          `(<b>+${fmt(Math.max(0, e.avg_gain))}</b>).` +
          (mine ? ` ${nm} is locked at this decision, so the lock is what shows.` : '')
        : `<b>EXPLOIT</b> ${nm} never gets here in the solve, so there is no average to show.`;
    }
    el.appendChild(b);
  }

  /** Lowest and highest EV among the combos the EV grid shows (in range here
   *  and passing the filters): the two ends of its red-to-green scale. The
   *  combo tiles use the same scale, so a tile has its cell's colour. */
  evRange(p) {
    let min = Infinity, max = -Infinity;
    this.handsFor(p).forEach((h, hi) => {
      if (h.reach > 1e-9 && h.ev != null && this.handMatches(p, hi)) {
        if (h.ev < min) min = h.ev;
        if (h.ev > max) max = h.ev;
      }
    });
    return { min, span: max - min };
  }

  /** Per-combo data for a cell (present + filter-matching, with reach): for the
   *  per-combo EV/EQ columns. `preview`: see gridShows. */
  cellCombosData(i, j, p, preview = false) {
    const idx = this.handIdx[p];
    const hands = this.handsFor(p);
    const out = [];
    for (const [a, b] of cellCombos(cellInfo(i, j))) {
      const hi = idx.get(comboIndex(a, b));
      if (hi === undefined || !this.gridShows(p, hi, preview)) continue;
      const h = hands[hi];
      const reach = this.presence(h, p);
      if (reach <= 1e-9) continue;
      out.push({ reach, ev: h.ev, eq: h.eq, strat: h.strategy,
                 combo: cardToString(a) + cardToString(b) });
    }
    return out;
  }

  cellAgg(i, j, p, preview = false) {
    // Aggregate hands of player p within a cell class: the combos the grid
    // shows only, so a cell's colours and number are theirs alone.
    const combos = cellCombos(cellInfo(i, j));
    const hands = this.handsFor(p);
    const idx = this.handIdx[p];
    let reach = 0, weight = 0, ev = 0, evW = 0, eq = 0, eqW = 0, arrives = 0;
    let strat = null, na = 0, stratWeight = 0;
    if (this.view.node_type === 'action' && this.view.player === p) {
      na = this.view.actions.length;
      strat = new Array(na).fill(0);
    }
    let present = 0, possible = 0;
    for (const [a, b] of combos) {
      // height is normalized over combos the board actually allows, not the
      // theoretical 4/6/12 (a board card removes that suit's combo)
      if (this.boardSet && (this.boardSet.has(a) || this.boardSet.has(b))) continue;
      possible++;
      const hi = idx.get(comboIndex(a, b));
      if (hi === undefined) continue;
      if (!this.gridShows(p, hi, preview)) continue;
      const h = hands[hi];
      const pr = this.presence(h, p);
      present++;
      reach += pr;
      arrives += h.reach;
      weight += h.weight;
      // EV/EQ averages weight by reach x valid (card-removal-adjusted opponent
      // mass, when the server provides it) so aggregates respect blockers
      const w = pr * (h.valid != null ? h.valid : 1);
      if (h.ev != null) { ev += h.ev * w; evW += w; }
      if (h.eq != null) { eq += h.eq * w; eqW += w; }
      const mass = playWeight(h, this.np, pr);
      stratWeight += mass;
      if (strat && h.strategy) h.strategy.forEach((s, k) => strat[k] += s * mass);
    }
    if (strat) {
      if (stratWeight > 0) strat = strat.map(s => s / stratWeight);
      else if (present > 0) {
        let rW = 0, nS = 0;
        const rStrat = new Array(na).fill(0), flat = new Array(na).fill(0);
        for (const [a, b] of combos) {
          if (this.boardSet && (this.boardSet.has(a) || this.boardSet.has(b))) continue;
          const hi = idx.get(comboIndex(a, b));
          if (hi === undefined || !this.gridShows(p, hi, preview)) continue;
          const h = hands[hi];
          if (!h.strategy) continue;
          const pr = this.presence(h, p);
          rW += pr; nS++;
          h.strategy.forEach((s, k) => { rStrat[k] += s * pr; flat[k] += s; });
        }
        if (rW > 0) strat = rStrat.map(s => s / rW);
        else if (nS > 0) strat = flat.map(s => s / nS);
      }
    }
    return { present, total: possible, reach, weight, arrives,
             ev: evW > 0 ? ev / evW : null,
             eq: eqW > 0 ? eq / eqW : null, strat };
  }

  renderMatrix() {
    this.onGrid?.(); // an open "copy range" menu follows the grid
    this.renderStaleNote(); // EXPLOIT hides it, a locked node words it differently
    if (!this.view) { this.renderEmptyState(); return; } // no spot yet: the tab says so
    const p = this.player;
    const colors = this.actionColors();
    if (this.mode === 'exploit' && !this.exploitReady() && !this.exploitUnavailable()) {
      // Don't paint a misleading frame of non-exploit colors while the BR
      // data loads — keep the previous grid, dimmed; loadExploit re-renders.
      this.loadExploit();
      this.els.matrix.style.opacity = '.45';
      return;
    }
    this.els.matrix.style.opacity = '';
    const effMode = this.effMode();
    // WHY: the reason word sits bottom left, under the bar it names
    if (this.els.matrix.classList.contains('why') !== (effMode === 'why')) {
      this.els.matrix.classList.toggle('why', effMode === 'why');
      remeasureGridText(this.els.matrix);
    }
    if (this.mode === 'why') this.ensureWhy();
    const whyOn = effMode === 'why' && this.whyReady();
    const whyAt = effMode === 'why' ? this.whyTarget() : -1;
    const whyLetters = this.whyLetters = effMode === 'why' ? this.whyRoom() : 0;
    // a bet split into its reasons (grey until they are in), then the rest of the hand
    const whySegs = (story, f, dir) => {
      const size = x => `${dir}:${(Math.max(0, x) * 100).toFixed(2)}%`;
      const parts = this.why?.parts || GAINS;
      const known = story && parts.some(n => story.shares[n] > 0);
      const bet = known
        ? parts.map(n => `<div style="${size(f * story.shares[n])};background:${WHY_FILL[n]}"></div>`)
        : [`<div style="${size(f)};background:${WHY_PENDING}"></div>`];
      const rest = `<div style="${size(1 - f)};background:${WHY_REST}"></div>`;
      // across: the bet on the left; in a column: the bet at the bottom
      return dir === 'width' ? bet.join('') + rest : rest + bet.reverse().join('');
    };
    const hands = this.handsFor(p);
    // With the pointer on a filter row, a cell holding hands of that group
    // shows those combos alone (`lit`); every other cell keeps what it showed
    // and is dimmed.
    const previewing = !!this.filterPreview;
    const aggs = [], lit = [];
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const pv = previewing ? this.cellAgg(i, j, p, true) : null;
        const on = !!pv && pv.present > 0 && pv.reach > 1e-9;
        lit.push(on);
        aggs.push(on ? pv : this.cellAgg(i, j, p));
      }
    }
    // lock coverage for this node, painted as a corner dot per cell
    const lockAt = this.lockNodeLabel();
    const lockState = this.lockSummary(lockAt);
    const lockedCells = this.lockedCellsAt(lockAt);
    const wholeLocked = !!lockState && lockState.kind !== 'hands';
    const picking = this.canPickHands(); // the hands the lock box is for
    // Normalize fill height to the busiest hand class in the FULL (unfiltered)
    // range, so applying a filter just blanks non-matching cells instead of
    // rescaling the height of the ones that remain.
    let maxReach = 1e-12;
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const combos = cellCombos(cellInfo(i, j));
        let r = 0, poss = 0;
        for (const [a, b] of combos) {
          if (this.boardSet && (this.boardSet.has(a) || this.boardSet.has(b))) continue;
          poss++;
          const hi = this.handIdx[p].get(comboIndex(a, b));
          if (hi !== undefined) r += hands[hi].reach;
        }
        maxReach = Math.max(maxReach, r / Math.max(poss, 1));
        // (real arrival, also in EXPLOIT: it tells the rare hands apart)
      }
    }
    // Fill mode: how much of a cell/column to fill for a given per-combo reach.
    //  normalized -> relative to the busiest hand class (best use of space)
    //  range      -> the hand's actual weight/reach out of a full combo
    //  full       -> fill completely (ignore reach), just show the colors
    const wholeRange = this.showsWholeRange(p);
    const fillMode = wholeRange ? 'full' : (this.fillMode || 'normalized');
    const fillH = (perCombo) => {
      if (perCombo <= 1e-9) return 0;
      if (fillMode === 'full') return 1;
      if (fillMode === 'range') return Math.min(1, perCombo);
      return Math.min(1, perCombo / maxReach);
    };
    // EV colour ramp range across the displayed (filtered) combos
    const evRange = effMode === 'ev' ? this.evRange(p) : null;
    // EXPLOIT with the other player to act: grey = nothing to gain, greener =
    // more to gain with the best reply from here on
    let gainMax = 0;
    if (effMode === 'gain') {
      hands.forEach((h, hi) => {
        // (not the faded hands: their gain is against a play the solve never settled)
        if (this.presence(h, p) > 1e-9 && h.ev != null && h.reach >= 0.02 * maxReach
            && this.handMatches(p, hi)) gainMax = Math.max(gainMax, h.ev);
      });
    }
    const gainColor = g => {
      if (!(g > 0.005) || gainMax <= 0.005) return '#3d3d3d';
      const t = Math.min(1, g / gainMax);
      return `hsl(130 ${(25 + 40 * t).toFixed(0)}% ${(30 + 16 * t).toFixed(0)}%)`;
    };
    const evColor = (ev) => evHeat(ev, evRange);
    const eqColor = eqHeat;
    // render each combo as its own bottom-anchored vertical column
    const renderCols = (bars, fill, sub, list, colorFn, aggText) => {
      fill.style.opacity = 0;
      if (!list.length) { bars.style.opacity = 0; sub.textContent = ''; return; }
      bars.style.opacity = 1;
      bars.style.height = '100%';
      bars.style.alignItems = 'flex-end';
      const w = (100 / list.length).toFixed(3);
      bars.innerHTML = list.map(c =>
        `<div data-combo="${c.combo}" style="width:${w}%;height:${(fillH(c.reach) * 100).toFixed(1)}%;background:${colorFn(c)}"></div>`
      ).join('');
      sub.textContent = aggText;
    };
    // combined (Horizontal) value cell: one bottom-anchored bar coloured by the
    // cell's aggregate EV/EQ, height = how much of the cell reaches the node
    // (mirrors the STRAT combined bar via the same `intensity`).
    const renderAgg = (bars, fill, sub, color, intensity, aggText, reach) => {
      bars.style.opacity = 0;
      const show = color != null && reach > 1e-9;
      fill.style.height = `${(intensity * 100).toFixed(1)}%`;
      fill.style.background = color || 'transparent';
      fill.style.opacity = show ? 1 : 0;
      sub.textContent = aggText;
    };
    for (let i = 0; i < 13; i++) {
      for (let j = 0; j < 13; j++) {
        const cell = this.cells[i * 13 + j];
        const agg = aggs[i * 13 + j];
        const pv = lit[i * 13 + j];
        cell.classList.toggle('pdim', previewing && !pv);
        const bars = cell.querySelector('.bars');
        const fill = cell.querySelector('.fill');
        const sub = cell.querySelector('.sub');
        bars.innerHTML = '';
        bars.style.height = '';
        bars.style.alignItems = '';
        bars.style.flexDirection = '';
        bars.style.gap = '';
        fill.style.height = '0';
        cell.classList.toggle('empty', agg.present === 0 || agg.reach <= 1e-9);
        cell.classList.toggle('absent', agg.present === 0);
        // EXPLOIT shows every hand; the ones the solve rarely brings here are faded
        cell.classList.toggle('rare', wholeRange && agg.reach > 1e-9
          && agg.arrives / Math.max(agg.total, 1) < 0.02 * maxReach);
        const isSelected = !!(this.selectedCell && this.selectedCell[0] === i && this.selectedCell[1] === j);
        const isPicked = picking && this.lockSel.has(`${i},${j}`);
        cell.classList.toggle('selected', isSelected && !isPicked);
        cell.classList.toggle('picked', isPicked);
        cell.setAttribute('aria-pressed', isSelected || isPicked ? 'true' : 'false');
        // lock dot: bright on cells a per-hand lock names, dim on every cell a
        // whole-range/solved/fit lock constrains
        const mark = cell.querySelector('.lk-mark');
        if (mark) {
          // the lock is the acting player's: no marks on the other player's hands
          const hand = picking && lockedCells.has(`${i},${j}`);
          const whole = picking && wholeLocked && agg.present > 0 && agg.reach > 1e-9;
          mark.style.display = (hand || whole) ? 'block' : 'none';
          mark.style.background = hand ? '#f5c542' : 'rgba(245,197,66,.55)';
        }
        const intensity = fillH(agg.reach / Math.max(agg.total, 1));
        // a faded hand has no solved play here to compare the best reply with
        const faded = cell.classList.contains('rare');
        if (effMode === 'strategy' && agg.strat
            && this.actionFilter != null && this.actionFilter < agg.strat.length) {
          // Action filter: show ONLY the selected action, in its colour. The
          // fill mode AND orientation apply exactly like the unfiltered STRAT
          // view -- the bar is just that action's slice of the hand's reach-fill
          // (Full -> pure frequency, Range/Normalized -> reach-weighted).
          const af = this.actionFilter;
          if (this.comboRows) {
            // Vertical: one column per combo, height = reach-fill x this combo's
            // frequency for the selected action.
            const list = this.cellCombosData(i, j, p, pv).filter(c => c.strat);
            if (!list.length) { bars.style.opacity = 0; sub.textContent = ''; }
            else {
              bars.style.opacity = 1;
              bars.style.height = '100%';
              bars.style.alignItems = 'flex-end';
              const w = (100 / list.length).toFixed(3);
              bars.innerHTML = list.map(c => {
                const colH = fillH(c.reach) * (c.strat[af] || 0) * 100;
                return `<div data-combo="${c.combo}" style="width:${w}%;height:${colH.toFixed(1)}%;background:${colors[af]}"></div>`;
              }).join('');
              sub.textContent = '';
            }
          } else {
            // Horizontal: single bar, height = reach-fill x action frequency.
            const f = agg.strat[af];
            const d = document.createElement('div');
            d.style.width = '100%';
            d.style.background = colors[af];
            bars.appendChild(d);
            const show = agg.reach > 1e-9 && f > 0.002;
            bars.style.opacity = show ? 1 : 0;
            bars.style.height = `${(intensity * f * 100).toFixed(1)}%`;
            sub.textContent = show ? `${Math.round(f * 100)}%` : '';
          }
        } else if (effMode === 'why' && this.comboRows) {
          // one column per combo: the part that bets, by reason, at the bottom
          const list = this.cellCombosData(i, j, p, pv).filter(c => c.strat);
          if (!list.length) { bars.style.opacity = 0; sub.textContent = ''; }
          else {
            bars.style.opacity = 1;
            bars.style.height = '100%';
            bars.style.alignItems = 'flex-end';
            const w = (100 / list.length).toFixed(3);
            bars.innerHTML = list.map(c => {
              const h = whyOn ? this.why.byName.get(c.combo) : null;
              const story = h?.parts ? this.whyStory([h]) : null;
              return `<div data-combo="${c.combo}" style="width:${w}%;height:${(fillH(c.reach) * 100).toFixed(1)}%;` +
                `display:flex;flex-direction:column">${whySegs(story, c.strat[whyAt] || 0, 'height')}</div>`;
            }).join('');
            sub.textContent = '';
          }
        } else if (effMode === 'why') {
          // the part of the hand that bets, coloured by what the bet gains
          const f = agg.strat ? (agg.strat[whyAt] || 0) : 0;
          const story = whyOn ? this.whyStory(this.whyCellHands(i, j, pv)) : null;
          bars.innerHTML = whySegs(story, f, 'width');
          bars.style.opacity = agg.reach > 1e-9 ? 1 : 0;
          bars.style.height = `${(intensity * 100).toFixed(1)}%`;
          // the main reason, where the bar is big enough to carry the word
          // (the kind of bet it is, in a word that fits a cell)
          sub.textContent = story?.main && f >= 0.2 && intensity >= 0.18
            ? cellWord(this.whyCellWord(i, j, story, pv), whyLetters) : '';
        } else if (effMode === 'strategy' && agg.strat && this.comboRows) {
          // one vertical column per combo (cell chopped vertically): column
          // height = its reach, split by that combo's action frequencies with
          // the most aggressive actions (reds) at the bottom
          const list = this.cellCombosData(i, j, p, pv).filter(c => c.strat);
          if (!list.length) { bars.style.opacity = 0; sub.textContent = ''; }
          else {
            bars.style.opacity = 1;
            bars.style.height = '100%';
            bars.style.alignItems = 'flex-end'; // bottom-anchor the columns
            const w = (100 / list.length).toFixed(3);
            bars.innerHTML = list.map(c => {
              const colH = fillH(c.reach) * 100;
              const segs = c.strat.map((s, k) =>
                `<div style="height:${(s * 100).toFixed(2)}%;background:${colors[k]}"></div>`).join('');
              return `<div data-combo="${c.combo}" style="width:${w}%;height:${colH.toFixed(1)}%;display:flex;flex-direction:column">${segs}</div>`;
            }).join('');
            sub.textContent = '';
          }
        } else if (effMode === 'strategy' && agg.strat) {
          // biggest actions on the LEFT (jam / largest raise), fold on the
          // right — the tree lists actions passive-first, so walk it backwards
          for (let k = agg.strat.length - 1; k >= 0; k--) {
            const d = document.createElement('div');
            d.style.width = `${agg.strat[k] * 100}%`;
            d.style.background = colors[k];
            bars.appendChild(d);
          }
          // Discrete action colors at full opacity. How much of this hand
          // reaches the node is shown as vertical fill height ("Range
          // style), bottom-anchored — not by dimming the colors.
          bars.style.opacity = agg.reach > 1e-9 ? 1 : 0;
          bars.style.height = `${(intensity * 100).toFixed(1)}%`;
          // "Strategy + EV" display: the hand's EV in the cell corner
          sub.textContent =
            agg.ev != null && agg.reach > 1e-9 && !faded ? fmt(agg.ev) : '';
        } else if (effMode === 'strategy') {
          // not the actor: range-weight presence as a vertical orange bar
          bars.style.opacity = 0;
          fill.style.height = `${(intensity * 100).toFixed(1)}%`;
          fill.style.background = '#f28c27';
          fill.style.opacity = agg.reach > 1e-9 ? 0.9 : 0;
          sub.textContent = '';
        } else if (effMode === 'ev') {
          // Vertical (comboRows): one column per combo, height = its reach,
          // colour = its EV, natural combo order (same column = same combo as
          // STRAT/EQ). Horizontal: one combined bar coloured by aggregate EV.
          const evText = agg.ev != null && agg.reach > 1e-9 ? fmt(agg.ev) : '';
          if (this.comboRows) {
            const list = this.cellCombosData(i, j, p, pv).filter(c => c.ev != null);
            renderCols(bars, fill, sub, list, c => evColor(c.ev), evText);
          } else {
            renderAgg(bars, fill, sub, agg.ev != null ? evColor(agg.ev) : null,
              intensity, evText, agg.reach);
          }
        } else if (effMode === 'gain') {
          const gainText = agg.ev != null && agg.reach > 1e-9 && !faded ? fmt(agg.ev) : '';
          if (this.comboRows) {
            const list = this.cellCombosData(i, j, p, pv).filter(c => c.ev != null);
            renderCols(bars, fill, sub, list, c => gainColor(faded ? 0 : c.ev), gainText);
          } else {
            renderAgg(bars, fill, sub, agg.ev != null ? gainColor(faded ? 0 : agg.ev) : null,
              intensity, gainText, agg.reach);
          }
        } else if (effMode === 'eq') {
          const eqText = agg.eq != null && agg.reach > 1e-9 ? `${Math.round(agg.eq * 100)}%` : '';
          if (this.comboRows) {
            const list = this.cellCombosData(i, j, p, pv).filter(c => c.eq != null);
            renderCols(bars, fill, sub, list, c => eqColor(c.eq), eqText);
          } else {
            renderAgg(bars, fill, sub, agg.eq != null ? eqColor(agg.eq) : null,
              intensity, eqText, agg.reach);
          }
        }
      }
    }
    // the names and numbers in plain black or white, by what is behind them
    paintGridText(this.els.matrix);
    this.renderFilterState();
  }

  renderLegend() {
    const el = this.els.legend;
    el.innerHTML = '';
    if (!this.view) return; // BROWSE controls are usable before any solve
    if (this.mode === 'why') { this.renderWhyLegend(el); return; }
    if (this.mode === 'exploit') {
      const key = document.createElement('span');
      key.className = 'key';
      const me = this.posLabel(this.player);
      if (this.exploitUnavailable()) {
        key.textContent = `EXPLOIT: ${me} has folded on this line, so there is no reply to work out.`;
        el.appendChild(key);
        return;
      }
      const them = this.oppLabel(this.player);
      const plays = this.oppCount(this.player) > 1 ? 'they play' : `${them} plays`;
      if (this.effMode() === 'strategy') {
        key.textContent = `EXPLOIT: ${me}'s best play with each hand against ${them} as ${plays} now, locks included. ` +
          'The number is what it gains over the solve\'s play.';
      } else if (this.view.node_type === 'action') {
        const meEsc = esc(me);
        key.innerHTML = `EXPLOIT: <b style="color:var(--ink)">${esc(this.posLabel(this.view.player))} acts here</b>, so there is no ${meEsc} play to show. ` +
          `Click one of ${meEsc}'s boxes in the line above. The number is what ${meEsc}'s best reply gains with that hand from here on ` +
          '(grey = nothing).';
      } else {
        key.textContent = `EXPLOIT: what ${me}'s best reply gains with each hand from here on (grey = nothing).`;
      }
      el.appendChild(key);
      const rare = document.createElement('span');
      rare.className = 'key dim';
      rare.textContent = `Every hand in ${me}'s range is shown. Faded = the solve rarely gets here with it, so it has no gain to show.`;
      el.appendChild(rare);
      return;
    }
    if (this.view.node_type === 'action' && this.mode === 'strategy'
        && this.view.player === this.player) {
      const colors = this.actionColors();
      if (this.actionFilter != null && this.actionFilter < this.view.actions.length) {
        const k = this.actionFilter;
        const key = document.createElement('span');
        key.className = 'key';
        key.innerHTML = `<i style="background:${colors[k]}"></i>${esc(this.view.actions[k].label)} frequency (bar height = how often each hand takes it)`;
        el.appendChild(key);
      } else {
        // legend reads left-to-right like the cell bars: biggest action first
        [...this.view.actions.keys()].reverse().forEach(k => {
          const a = this.view.actions[k];
          const key = document.createElement('span');
          key.className = 'key';
          key.innerHTML = `<i style="background:${colors[k]}"></i>${esc(a.label)}`;
          el.appendChild(key);
        });
      }
    } else if (this.mode === 'ev') {
      // per-combo columns exist only in the Vertical orientation; Horizontal
      // paints one combined bar per cell, so the caption would mislead there
      el.innerHTML = `<span class="key"><i style="background:hsl(0 70% 50%)"></i>lowest EV</span>
                      <span class="key"><i style="background:hsl(65 70% 50%)"></i>mid</span>
                      <span class="key"><i style="background:hsl(130 70% 50%)"></i>highest EV</span>` +
        (this.comboRows ? `<span class="key dim">· each column = one combo</span>` : '');
    } else if (this.mode === 'eq') {
      el.innerHTML = `<span class="key"><i style="background:hsl(0 75% 52%)"></i>0%</span>
                      <span class="key"><i style="background:hsl(65 75% 52%)"></i>50%</span>
                      <span class="key"><i style="background:hsl(130 75% 52%)"></i>100%</span>`;
    } else {
      el.innerHTML = `<span class="key"><i style="background:#f28c27"></i>range weight</span>`;
    }
    // the grid can show one player's hands at the other player's decision
    if (this.view.node_type === 'action' && this.view.player !== this.player) {
      const note = document.createElement('span');
      note.className = 'key dim';
      note.textContent = `These are ${this.posLabel(this.player)}'s hands. ${this.posLabel(this.view.player)} acts here.`;
      el.appendChild(note);
    }
  }

  // ----- hands panel (hover-driven) -----

  /** A press on a hand. When the grid shows the hands of the player whose
   *  decision this is, it adds the hand to (or takes it out of) the hands
   *  the lock box is for; the last hand pressed stays pinned in HANDS.
   *  Otherwise it only pins or unpins the hand. */
  selectCell(i, j) {
    const key = `${i},${j}`;
    const same = !!this.selectedCell && this.selectedCell[0] === i && this.selectedCell[1] === j;
    if (this.canPickHands() && this.actorCombos(i, j).length) {
      if (this.lockSel.has(key)) {
        this.lockSel.delete(key);
        if (same) this.selectedCell = null;
      } else {
        this.lockSel.add(key);
        this.selectedCell = [i, j];
      }
    } else {
      this.selectedCell = same ? null : [i, j];
    }
    this.afterPick();
  }

  /** Dragging over the grid: add (or remove) the hand under the pointer. */
  pickCell(i, j, add) {
    const key = `${i},${j}`;
    if (!this.canPickHands() || !this.actorCombos(i, j).length || this.lockSel.has(key) === add) return;
    if (add) { this.lockSel.add(key); this.selectedCell = [i, j]; }
    else this.lockSel.delete(key);
    this.afterPick();
  }

  afterPick() {
    this.renderMatrix();
    this.renderHandsPanel();
    // the lock box follows the picked hands
    if (this.view && this.view.node_type === 'action') this.renderActions();
  }

  /** The player model that the Preflop Lab hand of this spot gives player p. */
  seatModel(p) { return this.preflop?.villains?.[p] || null; }

  /** Whether player p plays as a model. Of two players only one does, and trust
   *  the read is about that one. Of three each can have a model of their own. */
  modelOn(p) {
    return this.multiway ? !!this.locksView?.profile?.[p] : this.villainLocked === p;
  }

  /** Villain-profile locks: when the spot came from the Preflop Lab with a
   *  modeled seat, one click compiles that player's postflop stats into node
   *  locks across his whole tree (equilibrium distortion via Range rakes). */
  renderVillainLocks() {
    this.onVillainLocksChange?.(); // the trust dial follows the villain lock
    const box = document.getElementById('villain-locks');
    if (!box) return;
    box.innerHTML = '';
    const task = this.villainLockTask;
    box.setAttribute('aria-busy', task ? 'true' : 'false');
    // with three players since server level 67
    if (this.multiway && (this.serverLevel ?? 0) < 67) return;
    // a model that is on shows as its chip in LOCKS, with the x that removes
    // it; here are the models that can be turned on (and one that is changing)
    const asChip = p => this._modelChips?.[p] && this.modelOn(p) && task?.player !== p;
    const players = [...Array(this.np).keys()].filter(p => this.seatModel(p) && !asChip(p));
    if (players.length) {
      // a caption says what the buttons are: "LOCK BB TO <name>" on its own
      // read as a second way to do what the lock box does
      const cap = document.createElement('span');
      cap.className = 'seg-cap';
      cap.textContent = 'PLAY AS MODEL';
      cap.dataset.tip = 'Make a player play like a saved player model at every decision after the flop: its bet, fold and raise rates. ' +
        'This is separate from the lock box, which sets one decision. Nothing is locked until you press a button. A model that is on moves into LOCKS' +
        (this.multiway ? '. Each player can have one: the others then find their best play against it when you solve again.'
          : ', where a click on it opens trust the read.');
      box.appendChild(cap);
    }
    for (const p of players) {
      const v = this.seatModel(p);
      const on = this.modelOn(p);
      const who = this.posLabel(p);
      const b = document.createElement('button');
      b.className = 'btn ghost sm vlock' + (on ? ' on' : '');
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
      b.textContent = on
        ? `\u{1F512} ${who} = ${v.name} \u00b7 unlock`
        : `${who} = ${v.name}`;
      b.disabled = !!task;
      if (task?.player === p) b.textContent = `${task.clearing ? 'UNLOCKING' : 'LOCKING'} ${who}…`;
      const bigger = (v.stats.fold_to_pot == null ? 'less to a small one and more to a big one' : `to a pot-size one ${v.stats.fold_to_pot}`) +
        (this.multiway ? ', and more while all three are in' : '');
      const what = hasContextualBetting(v.stats)
        ? `${v.name}'s betting estimates and other postflop tendencies. Where the evidence is thin, ${who} stays closer to the solved play.`
        : `${v.name}'s postflop rates (c-bet ${v.stats.cbet.join('/')} \u00b7 fold to a usual bet ${v.stats.fold_to_bet.join('/')}, ${bigger} \u00b7 raise ${v.stats.raise_bet}%).`;
      b.dataset.tip = on
        ? `Every ${who} decision after the flop is locked to ${v.name}. Press to remove it. Your own locks stay.`
        : `Off. Press to lock every ${who} decision after the flop to ${what} Which hands bet is taken from the solve. ` +
          'This is a whole-game lock, separate from the lock box, which sets one decision.';
      b.addEventListener('click', () => this.toggleVillainLock(p, v));
      box.appendChild(b);
    }
    if (task) {
      const feedback = document.createElement('div');
      feedback.className = 'vlock-progress';
      const stage = document.createElement('span');
      stage.className = 'vlock-stage';
      stage.setAttribute('role', 'status');
      stage.textContent = task.phase;
      const elapsed = document.createElement('span');
      elapsed.className = 'vlock-elapsed mono';
      const bar = document.createElement('progress');
      // No value: the current API provides completion, not intermediate counts.
      bar.setAttribute('aria-label', task.phase);
      feedback.append(stage, elapsed, bar);
      box.appendChild(feedback);
      this.updateVillainLockElapsed();
    }
  }

  /** What the model's first bet rests on, for the trust the read box: one
   *  line and its tooltip, or null when no model is on. */
  modelEvidence() {
    if (!this.villainLockEvidence || this.villainLocked === null) return null;
    return {
      text: rootBettingEvidence(this.villainLockEvidence),
      tip: [this.villainLockEvidence.note, this.villainLockEvidence.source].filter(Boolean).join(' · '),
    };
  }

  updateVillainLockElapsed() {
    if (!this.villainLockTask) return;
    const elapsed = document.querySelector('#villain-locks .vlock-elapsed');
    const seconds = Math.floor((performance.now() - this.villainLockTask.startedAt) / 1000);
    if (elapsed) elapsed.textContent = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')} elapsed`;
  }

  async toggleVillainLock(p, v) {
    if (this.villainLockTask) return; // one tree-wide change at a time
    const clearing = this.modelOn(p);
    this.villainLockTask = {
      player: p, clearing, startedAt: performance.now(),
      phase: clearing ? 'Clearing profile locks…' : `Applying ${v.name} across the tree…`,
    };
    this.renderVillainLocks();
    const timer = setInterval(() => this.updateVillainLockElapsed(), 250);
    try {
      if (clearing) {
        const out = await api.profileLocksClear(this.multiway ? p : null);
        this.setLockHistory(out.history); this.noteLockEdit();
        this.villainLocked = null;
        this.villainLockEvidence = null;
        toast('villain profile locks cleared');
      } else {
        const out = await api.profileLocks(p, v.stats,
          this.preflop ? this.preflop.aggressor : null, this.preflop?.pot_type ?? null, v.name);
        this.setLockHistory(out.history); this.noteLockEdit();
        if (!this.multiway) {
          this.villainLocked = p;
          this.villainLockEvidence = out.root_evidence || null;
        }
        const worst = (out.rows || []).reduce((w, r) =>
          !w || Math.abs(r.achieved - r.target) > Math.abs(w.achieved - w.target) ? r : w, null);
        toast(`${out.locked} nodes locked to ${v.name}` +
          (worst ? ` (worst fit: ${worst.label} ${worst.achieved.toFixed(0)}% vs target ${worst.target.toFixed(0)}%)` : ''));
      }
      this.villainLockTask.phase = 'Refreshing…';
      this.renderVillainLocks();
      await this.refresh(); // keep feedback visible through the EV query too
    } catch (e) { this.fail(e); }
    finally {
      clearInterval(timer);
      this.villainLockTask = null;
      this.renderVillainLocks();
    }
  }

  renderHandsPanel() {
    this.phone?.draw();
    const content = this.els.handsContent;
    const label = this.els.handsLabel;
    if (!content) return;
    if (!this.view) { content.innerHTML = ''; label.textContent = ''; return; }
    // Hovering a hand temporarily flips FILTERS/BLOCKERS to the HANDS view, so
    // you can inspect a combo without leaving your filter; it reverts on exit.
    // It stays put while the panel holds the pointer/keyboard (mid-edit).
    const flip = !this.panelBusy && this.hoverCell
      && (this.handsTab === 'filters' || this.handsTab === 'blockers');
    // RUNOUTS is over once the river is out: the hand's tiles, and the map again on the way back
    const runouts = this.runoutsShow();
    const eff = flip || (this.handsTab === 'runouts' && !runouts) ? 'hands' : this.handsTab;
    if (this.els.handsTabs) {
      this.els.handsTabs.querySelectorAll('.htab').forEach(x => {
        x.classList.toggle('active', x.dataset.v === eff);
        if (x.dataset.v === 'runouts') x.style.display = runouts ? '' : 'none';
      });
    }
    const filtersOn = () => {
      const n = this.filterCats.size + this.filterSuits.size;
      return n ? `${n} active · ${this.filterMode}` : '';
    };
    if (eff === 'filters') {
      label.textContent = filtersOn();
      this.renderFiltersPanel(content);
      return;
    }
    if (eff === 'blockers') {
      label.textContent = '';
      this.renderBlockersPanel(content);
      return;
    }
    if (eff === 'why') {
      label.textContent = filtersOn(); // its rows are filters too
      this.renderWhyPanel(content);
      return;
    }
    if (eff === 'compare') {
      label.textContent = filtersOn(); // so are its equity rows
      this.renderComparePanel(content);
      return;
    }
    if (eff === 'runouts') {
      label.textContent = ''; // its buttons name the hand
      this.renderRunouts(content);
      return;
    }
    const ref = this.hoverCell || this.selectedCell;
    if (!ref) {
      label.textContent = '';
      // a finger does not hover
      const how = matchMedia('(hover: none)').matches ? 'tap a hand of the grid' : 'hover a hand in the matrix — click to pin';
      content.innerHTML = `<div class="dim" style="padding:10px 4px;font-size:11px">${how}</div>`;
      return;
    }
    const [i, j] = ref;
    const info = cellInfo(i, j);
    const pinned = this.selectedCell && !this.hoverCell;
    label.textContent = info.label + (pinned ? ' · pinned' : '');

    const d = this.cellHandData(i, j, { reply: eff === 'hands' });
    if (!d.cand.length) {
      content.innerHTML = '<div class="dim" style="padding:10px 4px;font-size:11px">not in range</div>';
      return;
    }
    if (eff === 'hands' && this.phone) {
      // the sheet of the tapped hand: its reasons, or its numbers and each combo
      content.innerHTML = this.phone.wantsWhy ? this.whyHandHtml(i, j)
        : this.summaryHtml(d.cand.filter(x => x[3]), d.isActor, d.colors, d.acts) + this.handTilesHtml(d);
      this.wireWhyRetry(content);
    } else if (eff === 'hands' && this.mode === 'why' && this.whyShows() && this.whyReady()) {
      // in the WHY view the combos show their reasons, one by one
      content.innerHTML = this.whyCombosHtml(i, j) || this.handTilesHtml(d);
    } else if (eff === 'hands') {
      content.innerHTML = this.handTilesHtml(d);
    } else {
      content.innerHTML = this.summaryHtml(
        d.cand.filter(x => x[3]), d.isActor, d.colors, d.acts);
    }
  }

  /** RUNOUTS is there for a pinned hand, while a turn or a river can come. Not
   *  with other sizes on screen: the map is of the loaded solve, and the line
   *  belongs to another tree then. */
  runoutsShow() { return !!this.selectedCell && !this.sizes && runoutMapShows(this.view, this.serverLevel); }

  /** RUNOUTS: the pinned hand on every turn and river that can still come. */
  renderRunouts(content) {
    const v = this.view, { cand, minReach } = this.cellHandData(...this.selectedCell);
    this.runouts.render(content, {
      hand: cellInfo(...this.selectedCell).label, view: v, path: this.viewPath, player: this.player, actor: v.player,
      street: v.node_type === 'chance' ? v.street - 1 : v.street, // a card node has the street it deals
      combos: cand.filter(([h]) => h.reach > 0)
        .map(([h, a, b]) => ({ name: comboName(a, b), faint: h.reach < minReach })),
    });
  }

  // Shared by the HANDS tab and the grid-hover popup: gather a cell's
  // in-deck combos. ALL of them are shown (dropping combos would skew the
  // SUMMARY stats); combos that barely reach this
  // node — e.g. a suit that folded out on an earlier street keeps a tiny
  // non-zero reach — are dimmed rather than hidden, judged relative to the
  // busiest combo of the SAME hand.
  cellHandData(i, j, { reply = false } = {}) {
    const info = cellInfo(i, j);
    const p = this.player;
    // `reply`: in EXPLOIT the combo tiles show the best reply the grid shows
    // (they used to keep the old solve's mix under the best reply's numbers)
    const best = reply && this.showsWholeRange(p);
    const hands = best ? this.handsFor(p) : this.view.players[p].hands;
    const idx = this.handIdx[p];
    const cand = [];
    let cellMaxReach = 0;
    for (const [a, b] of cellCombos(info)) {
      const hi = idx.get(comboIndex(a, b));
      if (hi === undefined) continue;
      const h = hands[hi];
      if (h.reach > cellMaxReach) cellMaxReach = h.reach;
      cand.push([h, a, b, this.handMatches(p, hi)]);
    }
    // In the EV and EQ views the tiles show what the grid shows: the combo's
    // EV or equity, on the grid's own colour scale.
    let val = null;
    if (this.mode === 'ev') {
      const range = this.evRange(p);
      val = { mode: 'ev', color: ev => evHeat(ev, range) };
    } else if (this.mode === 'eq') {
      val = { mode: 'eq', color: eqHeat };
    }
    return {
      cand,
      best,
      val,
      // a best reply holds for a combo however rarely it gets here: no dimming
      minReach: best ? 0 : Math.max(1e-9, cellMaxReach * 0.01),
      isActor: this.view.node_type === 'action' && this.view.player === p,
      colors: this.actionColors(),
      acts: this.view.actions || [],
    };
  }

  handTilesHtml({ cand, best, val, minReach, isActor, colors, acts }, mini = false) {
    // Layout: 2 columns up to 4 combos, 3 columns beyond.
    const cols3 = cand.length > 4;
    const tiles = cand.map(([h, a, b, m]) =>
      this.handTile(h, a, b, isActor, colors, acts, cols3,
        !m || h.reach < minReach, mini, best, val));
    return `<div class="hand-tiles${cols3 ? ' cols3' : ''}">${tiles.join('')}</div>`;
  }

  // ----- grid-hover popup: the HANDS view in miniature -----

  showHandPop(i, j, cellEl) {
    if (!this.view || this.phone) return; // a phone has the hand's numbers under the grid
    if (!this.handPop) {
      this.handPop = document.createElement('div');
      this.handPop.id = 'hand-pop';
      document.body.appendChild(this.handPop);
      // a finger closes it, and the tap does not go through to the hand below
      this.handPop.addEventListener('touchend', e => {
        if (e.cancelable) e.preventDefault();
        this.hideHandPop();
      });
    }
    const pop = this.handPop;
    // WHY: the hand's gains and costs instead of its combo tiles
    const why = this.mode === 'why' && this.whyShows() && this.whyReady();
    pop.classList.toggle('why', why);
    pop.classList.toggle('vs', why && this.whyChartOn());
    pop.classList.toggle('tapped', !!this.finger);
    if (why) {
      const html = this.whyPopHtml(i, j);
      if (!html) return this.hideHandPop();
      pop.innerHTML = html;
      this.popCell = cellEl;
      pop.classList.remove('hidden', 'side', 'bare');
      placeGridTip(cellEl, pop);
      // a window too short for the chart under the lines: beside them, and
      // where the grid's panel is too narrow for that, no chart
      const r = pop.getBoundingClientRect();
      if (pop.classList.contains('vs') && (r.top < 0 || r.bottom > document.documentElement.clientHeight)) {
        pop.classList.add('side');
        const panel = cellEl.closest('.panel') || cellEl.closest('.matrix');
        if (pop.offsetWidth > panel.clientWidth - 4) pop.classList.replace('side', 'bare');
        placeGridTip(cellEl, pop);
      }
      return;
    }
    const d = this.cellHandData(i, j, { reply: true });
    if (!d.cand.length) return this.hideHandPop();
    // WHY with nothing to show yet: say so, over the hand's strategy
    const wait = this.mode === 'why' ? this.whyWaitNote() : '';
    pop.innerHTML = (wait ? `<div class="pop-note">${esc(wait)}</div>` : '') + this.handTilesHtml(d, true);
    this.popCell = cellEl;
    pop.classList.remove('hidden');
    fitTiles(pop);
    // beside the hovered cell, inside the grid's panel (never over the
    // right-hand side), where it covers the fewest hands of the range
    placeGridTip(cellEl, pop);
  }

  hideHandPop() {
    this.popCell = null;
    if (this.handPop) this.handPop.classList.add('hidden');
  }

  // Popup-compact action label: "BET 75%", "CHECK", "ALL-IN".
  miniLabel(act) {
    return compactAction(act).toUpperCase();
  }

  handTile(h, a, b, isActor, colors, acts, compact, dimmed, mini = false, best = false, val = null) {
    const name =
      `<span class="suit-${SUITS[suit(a)]}">${RANKS[rank(a)]}${SUIT_GLYPH[SUITS[suit(a)]]}</span>` +
      `<span class="suit-${SUITS[suit(b)]}">${RANKS[rank(b)]}${SUIT_GLYPH[SUITS[suit(b)]]}</span>`;
    let meta = best ? 'best reply' : (h.eq != null ? `${(h.eq * 100).toFixed(0)}% eq` : '');
    let body;
    let heads = '';
    if (val) {
      // EV / EQ view: the tile is the grid cell for one combo. Its colour is
      // the cell's colour and the number is the EV or the equity. In EV, the
      // player to act also gets what each action is worth.
      const isEq = val.mode === 'eq';
      const v = isEq ? h.eq : h.ev;
      const lines = [];
      if (!isEq && isActor && h.evs) {
        for (let k = acts.length - 1; k >= 0; k--) {
          lines.push(`<div class="hand-line"><span class="hl-lab">${mini ? esc(this.miniLabel(acts[k])) : tileAction(acts[k])}</span>` +
            `<span class="hl-ev">${h.evs[k] != null ? fmt(h.evs[k]) : '—'}</span></div>`);
        }
      }
      const tip = isEq
        ? 'This hand\'s equity here: the colour and the number the grid shows in EQ.'
        : valueTip(this) || 'What this hand is worth here, in the same units as the pot: the colour and the number the grid shows in EV.' +
          (lines.length ? ' Under it, what each action is worth to this hand.' : '');
      // the top line's small note gives the other number, not the same one twice
      if (isEq) meta = h.ev != null ? `EV ${fmt(h.ev)}` : '';
      // plain black letters on a bright colour, white on the others
      const bg = v != null ? val.color(v) : null;
      const ink = bg && textOn(bg) === BLACK ? ' ink' : '';
      body = `<div class="htb-h val${compact ? ' short' : ''}${ink}"${bg ? ` style="background:${bg}"` : ''} data-tip="${tip}">` +
        `<div class="hand-lines"><div class="hand-line hv-main"><span class="hl-lab">${isEq ? 'Equity' : 'EV'}</span>` +
        `<span class="hv-num">${v == null ? '—' : isEq ? (v * 100).toFixed(1) + '%' : fmt(v)}</span></div>` +
        `${lines.join('')}</div></div>`;
    } else if (isActor && h.strategy) {
      // Horizontal split, aggressive actions on the left; over it a small
      // table, one row per action: name, how often, EV. The two column
      // heads sit right above the numbers (in the popup: in the tile's top
      // line, which is just as close there).
      heads = `<span class="hl-f" data-tip="How often this hand takes each action.">how often</span>` +
        `<span class="hl-ev" data-tip="${valueTip(this) || 'What each action is worth to this hand, in the same units as the pot.'}">EV</span>`;
      const segs = [];
      const lines = [];
      const ev = k => (h.evs && h.evs[k] != null ? fmt(h.evs[k]) : '—');
      // A colour block's tip, laid out like the reports' tips: the action
      // with its colour and the hand, then the two numbers in a small table.
      const combo = [a, b].map(c => RANKS[rank(c)] + SUIT_GLYPH[SUITS[suit(c)]]).join('');
      const segTip = (k, f) => {
        const text = `${acts[k].label} with ${combo}\nHow often ${freqPct(f)}\nEV ${ev(k)}`;
        const html = `<div class="rep-tip-heading"><b><i class="rep-tip-swatch" style="background:${colors[k]}"></i>${esc(acts[k].label)}</b>` +
          `<span class="dim">with ${name}</span></div>` +
          `<div class="tip-rows sr-tipfacts"><span class="dim">How often</span><span>${freqPct(f)}</span>` +
          `<span class="dim">EV</span><span>${ev(k)}</span></div>`;
        return `data-tip="${esc(text)}" data-tip-html="${esc(html)}"`;
      };
      const line = (k, f, off) =>
        `<div class="hand-line${off ? ' off' : ''}"><span class="hl-lab">${mini ? esc(this.miniLabel(acts[k])) : tileAction(acts[k])}</span>` +
        `<span class="hl-f">${freqPct(f)}</span>` +
        `<span class="hl-ev">${ev(k)}</span></div>`;
      for (let k = acts.length - 1; k >= 0; k--) {
        const f = h.strategy[k];
        if (f < 0.001) {
          // a best reply is one action: still list what the others are worth
          if (best) lines.push(line(k, 0, true));
          continue;
        }
        segs.push(`<div style="flex:${f.toFixed(4)};background:${colors[k]}" ${segTip(k, f)}></div>`);
        lines.push(line(k, f, false));
      }
      const headRow = mini ? '' : `<div class="hand-line hl-head"><span class="hl-lab"></span>${heads}</div>`;
      body = `<div class="htb-h${compact ? ' short' : ''}">` +
        `<div class="hseg-row">${segs.join('')}</div>` +
        `<div class="hand-lines">${headRow}${lines.join('')}</div></div>`;
    } else if (best) {
      body = `<div class="htb flat"><span>EV <b>${h.br_ev != null ? fmt(h.br_ev) : '—'}</b></span>` +
        `<span>gain <b>${h.gain != null ? fmt(h.gain) : '—'}</b></span></div>`;
    } else {
      body = `<div class="htb flat"><span>EV <b>${h.ev != null ? fmt(h.ev) : '—'}</b></span>` +
        `<span>EQ <b>${h.eq != null ? (h.eq * 100).toFixed(1) + '%' : '—'}</b></span></div>`;
    }
    const meta_html = mini
      ? (heads ? `<span class="hl-head">${heads}</span>` : '')
      : `<span class="meta">${meta}</span>`;
    const combo = comboName(a, b);
    const samePinned = !this.hoverCell
      || (this.selectedCell && this.hoverCell[0] === this.selectedCell[0] && this.hoverCell[1] === this.selectedCell[1]);
    const map = !mini && samePinned && h.reach > 0 && this.runoutsShow?.()
      ? ` data-combo="${combo}" data-tip="Click to see this hand on every turn and river that can still come."` : '';
    return `<div class="hand-tile${dimmed ? ' fdim' : ''}${!mini && this.runouts?.picked === combo ? ' picked' : ''}"${map}><div class="hth"><span>${name}</span>${meta_html}</div>${body}</div>`;
  }

  // ----- Filters tab -----

  renderFiltersPanel(content) {
    const p = this.player;
    const hands = this.view.players[p].hands;
    const cats = this.cats[p];
    const isActor = this.view.node_type === 'action' && this.view.player === p;
    const colors = this.actionColors();
    const na = (this.view.actions || []).length;
    // the panel is rebuilt on every filter change: keep keyboard focus on the
    // control that was just used
    const ae = content.contains(document.activeElement) ? document.activeElement : null;
    const focusSel = ae?.dataset?.key ? `.filter-row[data-key="${ae.dataset.key}"]`
      : ae?.dataset?.suit ? `.suit-btn[data-suit="${ae.dataset.suit}"]`
      : ae?.dataset?.fmode ? `[data-fmode="${ae.dataset.fmode}"]`
      : ae?.id === 'filter-clear' ? '#filter-clear' : null;

    // reach + strategy mix per category
    const agg = new Map();
    let totalReach = 0;
    hands.forEach((h, i) => {
      const mass = playWeight(h, this.np);
      totalReach += h.reach; // FILTERS and COMPARE share the same bucket percentages
      for (const key of [cats[i].made, cats[i].draw, cats[i].eqs, cats[i].eqa, kindKey(cats[i])]) {
        if (!key) continue;
        let a = agg.get(key);
        if (!a) { a = { reach: 0, mass: 0, strat: new Array(na).fill(0) }; agg.set(key, a); }
        a.reach += h.reach;
        a.mass += mass;
        if (isActor && h.strategy) h.strategy.forEach((s, k) => a.strat[k] += s * mass);
      }
    });

    const row = (key, label) => {
      const a = agg.get(key);
      const sel = this.filterCats.has(key);
      if ((!a || a.reach <= 0) && !sel) return '';
      const pct = a && totalReach > 0 ? (a.reach / totalReach) * 100 : 0;
      let bar = '';
      if (isActor && a && a.mass > 0) {
        bar = a.strat.map((s, k) =>
          `<div style="width:${((s / a.mass) * 100).toFixed(1)}%;background:${colors[k]}"></div>`).join('');
      }
      return `<div class="filter-row${sel ? ' sel' : ''}" data-key="${key}"
        data-tip="The bar shows how these hands play here. Point at the row and the grid shows these hands only. Click to keep the filter on.">
        <span class="fname">${label}</span>
        <span class="fpct">${pct.toFixed(1)}%</span>
        <span class="fbar">${bar}</span></div>`;
    };

    const section = (title, entries) => {
      const rows = entries.map(([k, l]) => row(k, l)).filter(Boolean).join('');
      return rows ? `<div class="filter-sec"><div class="fsec-title">${title}</div>${rows}</div>` : '';
    };

    const suitBtn = (tag, html, tip) =>
      `<button class="suit-btn${this.filterSuits.has(tag) ? ' sel' : ''}" data-suit="${tag}" data-tip="${tip}">${html}</button>`;
    const offsuitBtns = [3, 2, 1, 0].map(s =>
      suitBtn(`o${s}`, `<span class="suit-${SUITS[s]}">${SUIT_GLYPH[SUITS[s]]}</span>`,
        'Offsuit and pocket-pair combos containing this suit.')).join('');
    const suitedBtns = [3, 2, 1, 0].map(s =>
      suitBtn(`s${s}`, `<span class="suit-${SUITS[s]}">${SUIT_GLYPH[SUITS[s]]}${SUIT_GLYPH[SUITS[s]]}</span>`,
        'Suited combos of this suit.')).join('');

    // Draw stats are meaningless on the river (every hand is 'no_draw'), so
    // the section is hidden there — EXCEPT filters still selected from an
    // earlier street, which must stay visible/deselectable: a persisting draw
    // INCLUDE filter matches nothing on the river and would otherwise blank
    // the whole matrix with no way to clear just that filter.
    const drawKeys = this.view.board.length < 5
      ? DRAW_ORDER
      : DRAW_ORDER.filter(k => this.filterCats.has(k));

    // kinds of hand kept on from the WHY tab's rows: shown here while they
    // are on, so this tab accounts for every filter it counts
    const kinds = GROUPS.filter(([k]) => this.filterCats.has(`kind:${k}`)).map(([k, l]) => [`kind:${k}`, l]);

    content.innerHTML = `
      <div class="filter-top">
        <div class="seg">
          <button data-fmode="include" class="${this.filterMode === 'include' ? 'active' : ''}">INCLUDE</button>
          <button data-fmode="exclude" class="${this.filterMode === 'exclude' ? 'active' : ''}">EXCLUDE</button>
        </div>
        <button class="btn ghost" id="filter-clear">clear</button>
      </div>
      <div class="filter-suits">
        <span class="dim">Offsuit</span>${offsuitBtns}
        <span class="dim" style="margin-left:12px">Suited</span>${suitedBtns}
      </div>
      <div class="filter-cols">
        <div>
          ${section('From the WHY tab', kinds)}
          ${section('Hands', MADE_ORDER.map(k => [k, MADE_LABELS[k]]))}
          ${section('EQ buckets — simple', Object.entries(EQS_LABELS))}
        </div>
        <div>
          ${section('Draws', drawKeys.map(k => [k, DRAW_LABELS[k]]))}
          ${section('EQ buckets — advanced', Object.entries(EQA_LABELS))}
        </div>
      </div>`;

    content.querySelectorAll('.filter-row').forEach(r => {
      r.addEventListener('click', () => {
        const k = r.dataset.key;
        if (this.filterCats.has(k)) this.filterCats.delete(k);
        else this.filterCats.add(k);
        this.applyFilters();
      });
    });
    content.querySelectorAll('.suit-btn').forEach(b => {
      b.addEventListener('click', () => {
        const t = b.dataset.suit;
        if (this.filterSuits.has(t)) this.filterSuits.delete(t);
        else this.filterSuits.add(t);
        this.applyFilters();
      });
    });
    content.querySelectorAll('[data-fmode]').forEach(b =>
      b.addEventListener('click', () => {
        this.filterMode = b.dataset.fmode;
        this.applyFilters();
      }));
    content.querySelector('#filter-clear').addEventListener('click', () => {
      this.filterCats.clear();
      this.filterSuits.clear();
      this.applyFilters();
    });
    // the panel was rebuilt: a previewed row that is gone no longer holds the pointer
    const pv = this.filterPreview;
    if (pv && !content.querySelector(pv.type === 'suit'
        ? `.suit-btn[data-suit="${pv.key}"]` : `.filter-row[data-key="${pv.key}"]`)) {
      this.setFilterPreview(null);
    }
    if (focusSel) content.querySelector(focusSel)?.focus();
  }

  applyFilters() {
    this.renderMatrix();
    this.renderHandsPanel();
    // the lock box can be for "the hands your filters show"
    if (this.view?.node_type === 'action') this.renderActions();
  }


  // ----- equity distribution chart -----

  buildEqCurves() {
    this.eqCurves = this.everyPlayer().map(p => {
      const hands = this.view.players[p].hands;
      const items = hands
        .map((h, i) => ({ i, eq: h.eq, reach: h.reach }))
        .filter(x => x.eq != null && x.reach > 1e-9);
      items.sort((a, b) => a.eq - b.eq);
      const total = items.reduce((s, x) => s + x.reach, 0);
      let acc = 0;
      const pts = [];
      const posByHand = new Map();
      for (const x of items) {
        const xc = total > 0 ? (acc + x.reach / 2) / total : 0;
        acc += x.reach;
        pts.push({ x: xc, y: x.eq, i: x.i });
        posByHand.set(x.i, { x: xc, y: x.eq });
      }
      return { pts, posByHand };
    });
  }

  /** The pot that EQR is a share of (null: no EQR with payouts or a side game)
   *  and the tip of a range's numbers. */
  eqrTerms() {
    const ev = valueTip(this);
    return ev ? { pot: null, tip: `${ev} ${NO_EQR}` } : { pot: this.view.pot,
      tip: 'EQR = equity realization: EV as a fraction of (equity × pot). Under 100% this range under-realizes its equity.' };
  }

  renderEqStats() {
    this.phone?.draw();
    const el = this.els.eqStats;
    if (!el) return;
    const { pot, tip } = this.eqrTerms();
    const np = this.np, before = this.compared();
    el.classList.toggle('multi', np > 2);
    el.innerHTML = this.everyPlayer().map(p => {
      // the COMPARE tab shows the same four numbers (range_compare.js)
      const { combos: r, ev: avgEv, eq: avgEq, eqr } = rangeStats(this.view.players[p].hands, pot);
      const was = before ? wasText(rangeStats(before.players[p].hands).ev, avgEv, fmt) : '';
      const evCell = `<span${was ? ` data-tip="${esc(this.posLabel(p))}'s average EV here: ${was} before your locks, ${fmt(avgEv)} with them."` : ''}>` +
        `<label>EV</label><div>${was ? `<small>${was} →</small> ` : ''}${avgEv != null ? fmt(avgEv) : '—'}</div></span>`;
      // Multiway: one row of numbers per player.
      if (np > 2) {
        const out = !this.isLive(p);
        return `<div class="eqstat" data-tip="${out ? 'This player has folded.' : tip}">
        <div class="eqstat-head"><i style="background:${playerColor(p, np)}"></i>${esc(this.posLabel(p))}<small>${out ? 'folded' : r.toFixed(1) + ' combos'}</small></div>
        <div class="eqstat-grid">
          ${evCell}
          <span><label>Equity</label><div>${avgEq != null ? (avgEq * 100).toFixed(1) + '%' : '—'}</div></span>
          <span><label>EQR</label><div>${eqr != null ? `${Math.round(eqr * 100)}%` : '—'}</div></span>
        </div></div>`;
      }
      return `<div class="eqstat" data-tip="${tip}">
        <div class="eqstat-head"><i style="background:${EQ_COLORS[p]}"></i>${esc(this.posLabel(p))}</div>
        <div class="eqstat-grid">
          ${evCell}
          <span><label>Equity</label><div>${avgEq != null ? (avgEq * 100).toFixed(1) + '%' : '—'}</div></span>
          <span><label>EQR</label><div>${eqr != null ? `${Math.round(eqr * 100)}%` : '—'}</div></span>
          <span><label>Combos</label><div>${r.toFixed(1)}</div></span>
        </div></div>`;
    }).join('');
  }

  drawEquityChart() {
    const cv = this.els.eqCanvas;
    if (!cv || !this.view || !this.eqCurves) return;
    // render at the element's CSS size x devicePixelRatio so text stays crisp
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
    const { L, R, T, B } = EQ_M;
    const px = x => L + x * (W - L - R);
    const py = y => H - B - y * (H - T - B);
    ctx.clearRect(0, 0, W, H);

    // grid + tick labels, with the two axis titles so the panel tooltip is not
    // the only place that defines the axes
    ctx.strokeStyle = '#262626';
    ctx.fillStyle = '#8a8a8a';
    ctx.font = '12px IBM Plex Mono';
    ctx.textAlign = 'right';
    for (const v of [0.25, 0.5, 0.75]) {
      ctx.beginPath(); ctx.moveTo(px(0), py(v)); ctx.lineTo(px(1), py(v)); ctx.stroke();
      ctx.fillText(`${v * 100}`, L - 7, py(v) + 4);
      ctx.beginPath(); ctx.moveTo(px(v), py(0)); ctx.lineTo(px(v), py(1)); ctx.stroke();
      ctx.textAlign = 'center';
      ctx.fillText(`${v * 100}`, px(v), H - B + 14);
      ctx.textAlign = 'right';
    }
    // the same line on all four edges of the plot (0 and 100 on both axes)
    ctx.strokeRect(px(0), py(1), px(1) - px(0), py(0) - py(1));
    ctx.font = '11px IBM Plex Sans';
    ctx.textAlign = 'center';
    ctx.fillText('% of range', L + (W - L - R) / 2, H - 6);
    ctx.save();
    ctx.translate(13, T + (H - T - B) / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.fillText('equity', 0, 0);
    ctx.restore();
    ctx.textAlign = 'start';
    ctx.font = '12px IBM Plex Mono';

    // curves
    const np = this.np;
    for (const p of this.everyPlayer().reverse()) {
      const { pts } = this.eqCurves[p];
      if (!pts.length) continue;
      ctx.strokeStyle = playerColor(p, np);
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      ctx.moveTo(px(0), py(pts[0].y));
      for (const pt of pts) ctx.lineTo(px(pt.x), py(pt.y));
      ctx.lineTo(px(1), py(pts[pts.length - 1].y));
      ctx.stroke();
    }
    ctx.lineWidth = 1;

    // legend
    this.everyPlayer().forEach(p => {
      ctx.fillStyle = playerColor(p, np);
      ctx.beginPath(); ctx.arc(L + 14, T + 10 + p * 17, 4, 0, 7); ctx.fill();
      ctx.fillStyle = '#a8a8a8';
      ctx.fillText(this.posLabel(p), L + 24, T + 14 + p * 17);
    });

    // hovered/pinned hand combos as dots, on the viewed player's curve only
    const ref = this.hoverCell || this.selectedCell;
    if (ref) {
      const info = cellInfo(ref[0], ref[1]);
      const p = this.player;
      const { posByHand } = this.eqCurves[p];
      for (const [a, b] of cellCombos(info)) {
        const hi = this.handIdx[p].get(comboIndex(a, b));
        if (hi === undefined) continue;
        const pos = posByHand.get(hi);
        if (!pos) continue;
        ctx.fillStyle = '#f5c542';
        ctx.strokeStyle = '#1a1a1a';
        ctx.beginPath();
        ctx.arc(px(pos.x), py(pos.y), 4, 0, 7);
        ctx.fill(); ctx.stroke();
      }
    }

    // crosshair from chart hover: which hand sits at this percentile
    if (this.eqHoverX != null) {
      const xv = this.eqHoverX;
      ctx.strokeStyle = '#555';
      ctx.setLineDash([4, 3]);
      ctx.beginPath(); ctx.moveTo(px(xv), py(0)); ctx.lineTo(px(xv), py(1)); ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = '#c8c8c8';
      ctx.textAlign = 'center';
      ctx.fillText(`${Math.round(xv * 100)}`, px(xv), H - B + 14);
      ctx.textAlign = 'start';
      const lines = [];
      for (const p of this.everyPlayer()) {
        const { pts } = this.eqCurves[p];
        if (!pts.length) continue;
        let pt = pts[0];
        for (const q of pts) { if (q.x <= xv) pt = q; else break; }
        const h = this.view.players[p].hands[pt.i];
        lines.push({ p, text: `${this.posLabel(p)} ${h.combo} ${(pt.y * 100).toFixed(1)}%`, y: pt.y });
        ctx.fillStyle = playerColor(p, np);
        ctx.beginPath(); ctx.arc(px(pt.x), py(pt.y), 3.5, 0, 7); ctx.fill();
      }
      // label box
      const bw = 168;
      const bx = Math.min(px(xv) + 10, W - bw - 6);
      const by = T + 8;
      ctx.fillStyle = 'rgba(18,18,18,.92)';
      ctx.fillRect(bx, by, bw, 18 * lines.length + 10);
      lines.forEach((l, k) => {
        ctx.fillStyle = playerColor(l.p, np);
        ctx.fillText(l.text, bx + 8, by + 16 + 18 * k);
      });
    }
  }

  // ----- Compare tab -----

  /** The ranges side by side: combos, EV, equity and EQR, then how much of
   *  each range sits in each equity bucket. Two players face each other
   *  across the row's name, bars growing out from the middle; more players get a
   *  column each. The numbers are the whole ranges, whatever filters are on. */
  renderComparePanel(content) {
    const np = this.np;
    const every = this.everyPlayer();
    const ev = valueTip(this);
    const { top, buckets } = compareRows(
      every.map(p => (this.isLive(p) ? this.view.players[p].hands : null)), ev ? null : this.view.pot);
    const pct = (v, d = 1) => `${(v * 100).toFixed(d)}%`;
    const text = {
      combos: v => v.toFixed(1), ev: v => fmt(v), eq: v => pct(v), eqr: v => `${Math.round(v * 100)}%`,
    };
    const names = { combos: 'Combos', ev: 'EV', eq: 'Equity', eqr: 'EQR' };
    const tips = {
      combos: 'How many combos each range holds here.',
      ev: ev || 'What each range is worth here on average, in the same units as the pot. The bar is its share of the pot.',
      eq: 'How often each range wins at showdown if all betting stopped here.',
      eqr: ev ? NO_EQR : 'EQR = equity realization: EV as a fraction of (equity × pot). Under 100% a range under-realizes its equity.',
    };
    const who = esc(this.posLabel(this.player)); // it goes into an attribute
    const bucketTip = `How much of each range has this much equity. Point at the row and the grid shows ${who}'s hands in it. Click to keep the filter on.`;
    const val = (r, p, show) =>
      `<span class="cv${r.top === p ? ' hi' : ''}">${r.vals[p] != null ? show(r.vals[p]) : '—'}</span>`;
    const bar = (r, p) =>
      `<span class="cb"><i style="width:${(r.fill[p] * 100).toFixed(1)}%;background:${playerColor(p, np)}"></i></span>`;
    const line = (r, name, show, tip, key) => {
      const cells = np > 2
        ? every.map(p => `<span class="cc">${bar(r, p)}${val(r, p, show)}</span>`).join('')
        : `${val(r, 0, show)}${bar(r, 0)}<span class="cn">${name}</span>${bar(r, 1)}${val(r, 1, show)}`;
      const sel = key && this.filterCats.has(key) ? ' sel' : '';
      return `<div class="cmp-row${sel}"${key ? ` data-key="${key}"` : ''} data-tip="${tip}">` +
        `${np > 2 ? `<span class="cn">${name}</span>` : ''}${cells}</div>`;
    };
    const head = p =>
      `<span class="cw"><i style="background:${playerColor(p, np)}"></i>${esc(this.posLabel(p))}` +
      `${this.isLive(p) ? '' : '<small>folded</small>'}</span>`;
    content.innerHTML = `<div class="cmp${np === 4 ? ' multi four' : np === 3 ? ' multi' : ''}">
      <div class="cmp-head">${np > 2 ? '<span></span>' : ''}${every.map(head).join('')}</div>
      ${top.map(r => line(r, names[r.key], text[r.key], tips[r.key])).join('')}
      ${buckets.length ? `<div class="fsec-title">Equity buckets</div>
      ${buckets.map(r => line(r, r.label, pct, bucketTip, r.key)).join('')}` : ''}
    </div>`;
    // a row that is gone no longer holds the pointer
    const pv = this.filterPreview;
    if (pv && pv.type === 'cat' && !content.querySelector(`.cmp-row[data-key="${pv.key}"]`)) {
      this.setFilterPreview(null);
    }
  }

  // ----- Blockers tab -----

  renderBlockersPanel(content) {
    const p = this.player;
    const isActor = this.view.node_type === 'action' && this.view.player === p;
    // keep keyboard focus on the sort column across the rebuild
    const focusSort = content.contains(document.activeElement)
      ? document.activeElement.dataset?.sort : null;
    if (!isActor) {
      content.innerHTML = '<div class="dim" style="padding:10px 4px;font-size:11px">' +
        'Blocker effects are shown for the player to act — navigate to one of their decision nodes.</div>';
      return;
    }
    const hands = this.view.players[p].hands;
    const acts = this.view.actions;
    const na = acts.length;
    const colors = this.actionColors();
    const boardSet = new Set(this.view.board.map(cardFromString));

    // overall action mix + per-card mix among hands containing the card
    const overall = new Array(na).fill(0);
    let totalReach = 0;
    const perCard = new Map(); // card -> {reach, strat[]}
    hands.forEach(h => {
      if (!h.strategy || h.reach <= 0) return;
      const mass = playWeight(h, this.np);
      totalReach += mass;
      h.strategy.forEach((s, k) => overall[k] += s * mass);
      for (const c of [h.c1, h.c2]) {
        let e = perCard.get(c);
        if (!e) { e = { reach: 0, strat: new Array(na).fill(0) }; perCard.set(c, e); }
        e.reach += mass;
        h.strategy.forEach((s, k) => e.strat[k] += s * mass);
      }
    });
    if (totalReach <= 0) {
      content.innerHTML = '<div class="dim" style="padding:10px 4px;font-size:11px">no hands reach this node</div>';
      return;
    }
    const overallFreq = overall.map(x => x / totalReach);

    const rows = [];
    for (const [c, e] of perCard) {
      if (boardSet.has(c) || e.reach <= 0) continue;
      const deltas = e.strat.map((x, k) => x / e.reach - overallFreq[k]);
      rows.push({ c, deltas });
    }
    if (this.blockerSort == null || (this.blockerSort.col !== 'card' && this.blockerSort.col >= na)) {
      // default: the most-played aggressive action (its deltas are the
      // meaningful blocker signal), falling back to the most-played action
      let k = 0, best = -1;
      for (let a = 0; a < na; a++) {
        const aggr = acts[a].kind === 'bet' || acts[a].kind === 'raise';
        const score = overallFreq[a] + (aggr ? 1 : 0);
        if (score > best) { best = score; k = a; }
      }
      this.blockerSort = { col: k, dir: -1 }; // desc: strongest positive first
    }
    const { col: sortCol, dir: sortDir } = this.blockerSort;
    const cmp = sortCol === 'card'
      ? (a, b) => a.c - b.c
      : (a, b) => a.deltas[sortCol] - b.deltas[sortCol];
    rows.sort((a, b) => (sortDir === -1 ? cmp(b, a) : cmp(a, b)));
    const maxAbs = rows.reduce((m, r) => Math.max(m, ...r.deltas.map(Math.abs)), 1e-9);

    const arrow = k =>
      k === sortCol ? (sortDir === -1 ? ' ▼' : ' ▲') : '';
    const ariaSort = k =>
      k === sortCol ? (sortDir === -1 ? 'descending' : 'ascending') : 'none';
    // header cells are buttons: focusable, Enter/Space sorts, aria-sort labels
    // the active column (one shared hint above instead of per-column tips)
    const header =
      `<div class="blocker-row head" style="grid-template-columns:52px repeat(${na},1fr)">` +
      `<button type="button" role="columnheader" aria-sort="${ariaSort('card')}" ` +
      `class="bk-head${sortCol === 'card' ? ' sorted' : ''}" data-sort="card" ` +
      `style="background:none;border:0;font:inherit;color:inherit">cards${arrow('card')}</button>` +
      acts.map((a, k) =>
        `<button type="button" role="columnheader" aria-sort="${ariaSort(k)}" ` +
        `class="bk-head${k === sortCol ? ' sorted' : ''}" data-sort="${k}" ` +
        `style="background:none;border:0;font:inherit;color:inherit">` +
        `<i style="background:${colors[k]}"></i>${tileAction(a)}${arrow(k)}</button>`
      ).join('') + `</div>`;

    const body = rows.map(r => {
      const cardHtml =
        `<span class="bk-card"><b>${RANKS[rank(r.c)]}</b><span class="suit-${SUITS[suit(r.c)]}">${SUIT_GLYPH[SUITS[suit(r.c)]]}</span></span>`;
      const cells = r.deltas.map(d => {
        const t = Math.min(1, Math.abs(d) / maxAbs);
        const bg = d >= 0
          ? `hsl(${70 + 50 * t} 50% ${40 - 6 * t}%)`
          : `hsl(${35 - 27 * t} 65% ${46 - 5 * t}%)`;
        return `<span class="bk-cell" style="background:${bg}">${d >= 0 ? '+' : '−'} ${(Math.abs(d) * 100).toFixed(2)}%</span>`;
      }).join('');
      return `<div class="blocker-row" style="grid-template-columns:52px repeat(${na},1fr)">${cardHtml}${cells}</div>`;
    }).join('');

    // delta key: colours run red (holding it folds more) -> green (plays more)
    const key = `<div class="dim" style="display:flex;gap:10px;align-items:center;font-size:10px;margin-bottom:6px">` +
      [['−', 'hsl(8 65% 41%)'], ['0', 'hsl(70 50% 40%)'], ['+', 'hsl(120 50% 34%)']]
        .map(([s, c]) => `<span style="display:flex;align-items:center;gap:3px">` +
          `<i style="width:9px;height:9px;border-radius:2px;background:${c}"></i>${s}</span>`).join('') +
      `</div>`;

    content.innerHTML =
      `<div class="dim" style="font-size:11px;margin-bottom:8px">How holding each card shifts ` +
      `${esc(this.posLabel(p))}'s strategy vs the range average.</div>` + key +
      header + `<div class="blocker-body">${body}</div>`;

    content.querySelectorAll('.bk-head').forEach(h =>
      h.addEventListener('click', () => {
        const col = h.dataset.sort === 'card' ? 'card' : +h.dataset.sort;
        if (this.blockerSort && this.blockerSort.col === col) {
          this.blockerSort.dir *= -1; // same column: flip direction
        } else {
          this.blockerSort = { col, dir: -1 };
        }
        this.renderBlockersPanel(content);
      }));
    if (focusSort != null) content.querySelector(`.bk-head[data-sort="${focusSort}"]`)?.focus();
  }

  summaryHtml(present, isActor, colors, acts) {
    let reach = 0, weight = 0, ev = 0, evW = 0, eq = 0, eqW = 0;
    const freqs = acts.map(() => 0);
    const aev = acts.map(() => ({ n: 0, d: 0 }));
    for (const [h] of present) {
      const mass = playWeight(h, this.np);
      reach += mass; weight += h.weight;
      const w = h.reach * (h.valid != null ? h.valid : 1);
      if (h.ev != null) { ev += h.ev * w; evW += w; }
      if (h.eq != null) { eq += h.eq * w; eqW += w; }
      if (isActor && h.strategy) {
        h.strategy.forEach((s, k) => {
          freqs[k] += s * mass;
          if (h.evs && h.evs[k] != null) { aev[k].n += h.evs[k] * w * s; aev[k].d += w * s; }
        });
      }
    }
    const stats = `<div class="summary-stats">
      <div class="stat"><label>combos</label><div>${present.length}</div></div>
      <div class="stat"><label>weight</label><div>${weight.toFixed(1)}</div></div>
      <div class="stat"><label>avg EQ</label><div>${eqW > 0 ? (eq / eqW * 100).toFixed(1) + '%' : '—'}</div></div>
      <div class="stat"><label>avg EV</label><div>${evW > 0 ? fmt(ev / evW) : '—'}</div></div>
    </div>`;
    if (!isActor || reach <= 0) return stats;
    const bar = `<div class="summary-bar">` + freqs.map((f, k) =>
      `<div style="width:${(f / reach * 100).toFixed(1)}%;background:${colors[k]}"></div>`).join('') + `</div>`;
    const rows = acts.map((a, k) => {
      const f = reach > 0 ? freqs[k] / reach : 0;
      const e = aev[k].d > 0 ? fmt(aev[k].n / aev[k].d) : '—';
      return `<div class="summary-row"><span class="swatch" style="background:${colors[k]}"></span>` +
        `<span class="lab">${esc(a.label)}</span><span class="num"><b>${(f * 100).toFixed(1)}%</b> · EV ${e}</span></div>`;
    }).join('');
    return stats + bar + rows;
  }

  syncSegs() {
    // One HANDS OF button per player.
    const seg = this.els.segPlayer;
    const np = this.np;
    seg.closest?.('#view-browse')?.classList.toggle('players-4', np === 4);
    if (seg.querySelectorAll('button').length !== np) {
      const tip = seg.querySelector('button')?.dataset.tip || '';
      seg.replaceChildren(...this.everyPlayer().map(p => {
        const b = document.createElement('button');
        b.dataset.v = String(p);
        b.dataset.tip = tip;
        return b;
      }));
    }
    seg.querySelectorAll('button').forEach(b => {
      const p = +b.dataset.v;
      b.classList.toggle('active', p === this.player);
      b.classList.toggle('out', !this.isLive(p)); // folded on the way here
      b.textContent = this.posLabel(p); // BB/BTN… when the spot knows them, else OOP/IP
    });
    this.els.handsTabs?.querySelectorAll('.htab[data-v="why"]').forEach(b => {
      b.style.display = np === 4 ? 'none' : ''; // two and three players only
    });
    const tip = valueTip(this);
    this.els.segMode.querySelectorAll('button').forEach(b => {
      b.classList.toggle('active', b.dataset.v === this.mode);
      if (b.dataset.v === 'why') b.style.display = np === 4 ? 'none' : '';
      if (b.dataset.v === 'why' || b.dataset.v === 'exploit') b.disabled = !!this.sizes || this.locksOff; // they read the loaded solve
      // EQ, EXPLOIT and WHY say who the hands are up against
      const tips = MODE_TIPS[b.dataset.v];
      if (tips) b.dataset.tip = tips[np > 2 ? 1 : 0];
      if (b.dataset.v === 'ev') {
        b.dataset.chipTip ??= b.dataset.tip;
        b.dataset.tip = tip ? tip + ' Colors rank the hands shown from lowest to highest EV.' : b.dataset.chipTip;
      } else if (b.dataset.v === 'eq' && tip) {
        b.dataset.tip = 'Showdown equity against the other live ranges if betting stopped here. It measures the cards alone.';
      }
    });
    // the equity chart's tooltip names the opposition too
    const chart = this.els.eqCanvas?.closest('[data-tip]');
    if (chart) {
      chart.dataset.tip = chart.dataset.tip.replace(/equity vs [^)]*\)/,
        np > 2 ? 'equity vs the ranges of the players still in the hand)' : "equity vs the opponent's range)");
    }
  }
}

/** A refused per-hand lock, in plain words. The solver treats suits a board
 *  cannot tell apart as one, so two such combos must be locked alike. */
export function plainLockError(e) {
  const m = /([2-9TJQKA][cdhs][2-9TJQKA][cdhs]) is mirrored by ([2-9TJQKA][cdhs][2-9TJQKA][cdhs])/.exec(e?.message || '');
  if (!m) return e;
  return new Error(`On this board ${m[1]} and ${m[2]} are the same hand apart from the suits, so they have to be locked alike. ` +
    'Include both, or drop the suit filter.');
}

/** Round non-negative shares to integer percentages summing to EXACTLY 100
 *  (largest-remainder method) — independent rounding can produce 99/101%,
 *  making a pristine lock editor flag its own prefill as invalid. */
function pctShares(shares) {
  const clamped = shares.map(x => Math.max(0, x || 0));
  const total = clamped.reduce((a, b) => a + b, 0);
  const exact = clamped.map(x => total > 0 ? (x / total) * 100 : 100 / clamped.length);
  const out = exact.map(Math.floor);
  let left = 100 - out.reduce((a, b) => a + b, 0);
  const order = exact.map((x, k) => [x - out[k], k]).sort((a, b) => b[0] - a[0]);
  for (let i = 0; left > 0 && i < order.length; i++, left--) out[order[i][1]]++;
  return out;
}

/** Is this GET /api/locks label the lock at node `at`? A manual lock stores
 *  the node's own description; freeze-earlier and materialized fits append a
 *  parenthetical. Older sessions labelled the root just "root". */
function lockLabelAtNode(label, at) {
  if (!at) return false;
  if (label === at || label.startsWith(`${at} (`)) return true;
  return at.endsWith(' root') && label === 'root';
}

/** Edit-history labels append the node after " · " (lock_edit_label), then an
 *  optional "(+N earlier decisions frozen)" note. */
function editLabelAtNode(label, at) {
  if (!at) return false;
  return label.endsWith(` · ${at}`) || label.includes(` · ${at} (`);
}

/** What an edit-history label did, by its prefix (lock_edit_label in
 *  crates/server/src/main.rs). "Lock 6 combos" is a per-hand lock. */
function editKind(label) {
  if (label.startsWith('Lock frequencies (least EV loss)')) return { kind: 'fit', combos: 0 };
  if (label.startsWith('Lock frequencies')) return { kind: 'range', combos: 0 };
  if (label.startsWith('Lock as solved')) return { kind: 'solved', combos: 0 };
  if (label.startsWith('Start least-exploitable fit')) return { kind: 'fit', combos: 0 };
  if (label.startsWith('Unlock')) return { kind: 'none', combos: 0 };
  const many = label.match(/^Lock (\d+) combos · /);
  if (many) return { kind: 'hands', combos: +many[1] };
  if (label.startsWith('Lock ')) return { kind: 'hands', combos: 1 };
  return { kind: 'other', combos: 0 };
}

/** Matrix cell ("i,j") holding a two-card combo, matching cellInfo()'s order. */
function comboCell(a, b) {
  const hi = Math.max(rank(a), rank(b));
  const lo = Math.min(rank(a), rank(b));
  if (hi === lo) return `${12 - hi},${12 - hi}`;
  return suit(a) === suit(b) ? `${12 - hi},${12 - lo}` : `${12 - lo},${12 - hi}`;
}

/** How often an action is taken, for the combo tiles: "27.5%", and plain
 *  "100%" / "0%" at the ends (no "100.0%"). */
export function freqPct(f) {
  const p = (f || 0) * 100;
  if (p >= 99.95) return '100%';
  if (p < 0.05) return '0%';
  return `${p.toFixed(1)}%`;
}

/** The EV view's colour for one value: red at the lowest EV on the grid,
 *  green at the highest (`range` from `evRange`). */
function evHeat(ev, range) {
  const t = range && range.span > 1e-6
    ? Math.max(0, Math.min(1, (ev - range.min) / range.span)) : 0.5;
  return `hsl(${(t * 130).toFixed(0)} 70% 50%)`;
}

/** The EQ view's colour: red at 0% equity, green at 100%. */
function eqHeat(eq) {
  return `hsl(${(eq * 130).toFixed(0)} 75% 52%)`;
}

function revealHistoryStep(el) {
  const cur = el.querySelector('.hist-seg.current');
  if (!cur) return;
  const cr = cur.getBoundingClientRect(), er = el.getBoundingClientRect();
  if (cr.left < er.left) el.scrollLeft -= er.left - cr.left + 8;
  else if (cr.right > er.right) el.scrollLeft += cr.right - er.right + 8;
}

// Match the four-seat solver's Range lock. A hand's frequency depends on how
// often the three opponents can all hold compatible cards on this line.
function playWeight(hand, players, reach = hand.reach) {
  return players === 4 ? reach * (hand.valid ?? 1) : reach;
}

const percent = share => `${(share * 100).toFixed(1)}%`;

export function fmt(x) {
  if (x == null || Number.isNaN(x)) return '—';
  if (Math.abs(x) < 0.005) x = 0; // avoid "-0.00"
  const a = Math.abs(x);
  if (a >= 100) return x.toFixed(0);
  if (a >= 10) return x.toFixed(1);
  return x.toFixed(2);
}

function computeActionColors(actions, pot) {
  return actions.map(a => {
    if (a.kind === 'bet' || a.kind === 'raise') {
      return betShade(a.amount, pot);
    }
    return ACTION_COLORS[a.kind] || '#888';
  });
}

export function cardChip(cs, cls = 'bcard') {
  const d = document.createElement('div');
  const r = cs[0], s = cs[1];
  d.className = `${cls} cbg-${s}`;
  d.innerHTML = `<span class="rank">${r}</span><span class="pip">${SUIT_GLYPH[s]}</span>`;
  return d;
}

export function facedownChip(cls = 'bcard') {
  const d = document.createElement('div');
  d.className = `${cls} facedown`;
  return d;
}
