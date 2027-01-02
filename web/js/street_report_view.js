// POSTFLOP REPORTS: the turn report and the river report (the page side).
//
// A report is built from the solve open in Browse: Browse's TURN REPORT /
// RIVER REPORT button at the card picker hands its line here, and this file
// reads one decision on every card that can come (/api/node, a few seconds)
// and shows it as Chart, Grids, Barrel paths, Best size, Table and Compare.
// The numbers and words are street_report.js. Reports are kept in this
// browser (IndexedDB): the server has no file for them, so a refresh keeps
// them and nothing needs a new server. Parts that are read on demand (another
// line, WHY, the rivers) need the same solve to be open still.

import { api } from './api.js';
import { eqrTip, evMode, evTip, noEqr, potWorth } from './postflop_ev.js';
import { RANKS, SUIT_GLYPH, cardFromString, cardToString, cardHtml, cardsHtml } from './cards.js';
import { positionLabel, spotSeats } from './positions.js';
import { classify } from './classify.js';
import { GAINS, WHY_COLORS, WHY_REST, gainsKey, keyHtml as whyKeyHtml, partLabel, storyGroup } from './why.js';
import { typedSizes } from './best_size.js';
import * as SR from './street_report.js';
import { reportTimestamp } from './report_labels.js';

const STREET_UP = ['FLOP', 'TURN', 'RIVER'];
const TABS = [['chart', 'Chart'], ['grids', 'Grids'], ['paths', 'Barrel paths'], ['sizes', 'Best size'], ['table', 'Table'], ['compare', 'Compare']];
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pc = x => Math.round(100 * x) + '%';
const upper1 = t => t[0].toUpperCase() + t.slice(1);
const bb = x => (x >= 0 ? '+' : '−') + Math.abs(x).toFixed(2);
const SHORT_KEY = 'gtopen.reports.short';
const BY_OPTIONS = [['kind', 'KIND OF CARD', 'What the card does to the board: high card, blank, straight card, flush card, pairs the board.'], ['rank', 'RANK'], ['suit', 'SUIT']];
const boardHtml = cards => cards.map(cardHtml).join(' ');
// The small words beside a group's name. A rank on a board with a flush draw
// says what most of its cards are and names the one that brings the flush
// ("Overcard · A♠ flush"), in words for a tooltip and in suit colours on the page.
const subText = g => g.sub + (g.flush?.length ? ` · ${g.flush.map(c => c[0] + SUIT_GLYPH[c[1]]).join(' ')} flush` : '');
const subHtml = g => esc(g.sub) + (g.flush?.length ? ` · ${g.flush.map(cardHtml).join(' ')} flush` : '');
const act = index => ({ type: 'action', index });

/** "locked play" and "player model" beside a report's players. */
export const tagsHtml = (tags = []) => tags.map(t => ` <span class="mh-tag" data-tip="${esc(t.tip)}">${esc(t.word)}</span>`).join('');

// ------------------------------------------------------------ storage ----

/** Reports live in this browser: one small row for the library and one big
 *  row with the numbers. Without IndexedDB they last until the page closes. */
function openStore() {
  const mem = { meta: new Map(), data: new Map() };
  let db = null;
  const ready = new Promise(resolve => {
    try {
      const r = indexedDB.open('gtopen-street-reports', 1);
      r.onupgradeneeded = () => { r.result.createObjectStore('meta', { keyPath: 'name' }); r.result.createObjectStore('data', { keyPath: 'name' }); };
      r.onsuccess = () => { db = r.result; resolve(); };
      r.onerror = () => resolve();
      r.onblocked = () => resolve();
    } catch { resolve(); }
  });
  const run = (store, mode, fn) => new Promise((resolve, reject) => {
    const tx = db.transaction(store, mode), q = fn(tx.objectStore(store));
    tx.oncomplete = () => resolve(q?.result);
    tx.onerror = tx.onabort = () => reject(tx.error);
  });
  return {
    async metas() { await ready; return db ? run('meta', 'readonly', s => s.getAll()).catch(() => [...mem.meta.values()]) : [...mem.meta.values()]; },
    async get(name) { await ready; return db ? run('data', 'readonly', s => s.get(name)).catch(() => mem.data.get(name)) : mem.data.get(name); },
    async put(meta, rep) {
      await ready;
      mem.meta.set(meta.name, meta); mem.data.set(rep.name, rep);
      if (!db) return;
      try { await run('meta', 'readwrite', s => s.put(meta)); await run('data', 'readwrite', s => s.put(rep)); } catch { /* kept in memory */ }
    },
    async remove(name) {
      await ready;
      mem.meta.delete(name); mem.data.delete(name);
      if (!db) return;
      try { await run('meta', 'readwrite', s => s.delete(name)); await run('data', 'readwrite', s => s.delete(name)); } catch { /* gone from memory */ }
    },
  };
}

// --------------------------------------------------------------- view ----

/**
 * `el`: the viewer panel. `ctx`: { toast, onChange() the library list should
 * be drawn again, openInBrowse(path), openReport(name), refreshReports() }.
 */
export function initStreetReports(el, ctx) {
  const store = openStore();
  let metas = [];
  const S = fresh();
  function fresh() {
    return { rep: null, line: [], tab: 'chart', show: 'strategy', by: 'kind', gridView: 'all', gridKey: null, listSort: null, chartCols: 'card', mode: 'strategy', hands: [], handsMode: 'include', handAt: 'before',
      target: null, follow: null, handPop: false, followKind: null, followBet: null, followWay: null, cmpA: null, cmpB: null, cmpHand: null, sizeGroup: null, sizeCard: null,
      sort: { key: 'card', dir: 1 }, pathSort: { turn: { col: 'nat', dir: 1 }, river: { col: 'nat', dir: 1 } }, busy: '', error: '', seq: 0, sweep: null };
  }
  // the hand picker of Barrel paths closes on a click outside it or on Escape
  // (it is only taken off the page: a redraw would swallow that click)
  const closeHandPop = () => { S.handPop = false; el.querySelector('#sr-handpop')?.remove(); el.querySelector('#sr-fhandbtn')?.setAttribute('aria-expanded', 'false'); };
  document.addEventListener('mousedown', e => { if (S.handPop && !(e.target instanceof Element && e.target.closest('.sr-handpick'))) closeHandPop(); });
  document.addEventListener('keydown', e => { if (e.key === 'Escape' && S.handPop) closeHandPop(); });
  // The card picker (Best size): the app's own box of cards in suit colours.
  // A phone draws a plain menu itself and ignores the colours given to it.
  const closeCardPop = () => { el.querySelector('#sr-cardpop')?.remove(); el.querySelector('#sr-cardbtn')?.setAttribute('aria-expanded', 'false'); };
  document.addEventListener('mousedown', e => { if (!(e.target instanceof Element && e.target.closest('#sr-cardpick'))) closeCardPop(); });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') closeCardPop(); });
  /** Keep a picker box inside the window (it opens under its button, to the right). */
  const fitPop = pop => {
    if (!pop) return;
    const over = pop.getBoundingClientRect().right - (document.documentElement.clientWidth - 8);
    if (over > 0) pop.style.left = -Math.min(over, pop.getBoundingClientRect().left - 8) + 'px';
  };
  const loaded = store.metas().then(list => { metas = list.sort((a, b) => b.created - a.created); ctx.onChange?.(); });

  const rep = () => S.rep;
  const pos = p => positionLabel(S.rep?.positions, p);
  /** A report of a three-player solve. What needs the two-player solver (WHY
   *  in a report, other bet sizes) is left out of it, and `twoOnly` says so,
   *  with `more` where there is another way to it. */
  const three = () => S.rep?.positions?.length === 3;
  const everyone = () => three() ? [0, 1, 2] : [0, 1];
  const inBrowse = ' For one hand on one card, open the spot in Browse and press WHY.';
  const twoOnly = (names, more = '') => `<div class="two-only"><span>${esc(names)}</span><button type="button" class="info-dot" data-tip-click aria-label="Why this is greyed" ` +
    `data-tip="${esc(names)} is for two players only for now. Everything else in this report works with three.${more}">?</button></div>`;
  const lineKey = (line = S.line) => line.join(',');
  const level = (line = S.line) => {
    const l = S.rep?.levels[lineKey(line)] || null;
    if (l) SR.nameAllIn(l.actions, l.pot);   // "All-in 94.86 (879%)"
    return l;
  };
  const pathOf = (card, line = S.line) => [...S.rep.path, { type: 'card', card }, ...line.map(act)];
  const streetAt = () => S.rep.street === 'turn' ? 1 : 2;
  const beforeName = () => S.rep.street === 'turn' ? 'flop' : 'turn';
  const boardInts = () => S.rep.board.map(cardFromString);

  const metaOf = r => ({ name: r.name, kind: 'street', street: r.street, board: r.board, cards: r.cards.length,
    positions: r.positions, created: r.created, title: titleOf(r), pot: r.spot?.starting_pot, tags: tagsOf(r) });
  const tagsOf = r => SR.settledTags(r.settled, p => positionLabel(r.positions, p), r.locksRemoved);
  const titleOf = r => `${r.board.join(' ')} · ${r.street} cards`;
  let saveTimer = null;
  function save() {
    clearTimeout(saveTimer);
    const r = S.rep;
    if (!r) return;
    // in the list from its first save on: one that is left while it is still
    // being read is not kept, and could not be opened from there
    if (!metas.some(m => m.name === r.name && m.created === r.created)) {
      metas = [metaOf(r), ...metas.filter(m => m.name !== r.name)];
      ctx.onChange?.();
    }
    saveTimer = setTimeout(() => store.put(metaOf(r), r), 300);
  }

  // hand kinds: as held before the new card (one answer per hand) or with it
  const groupMemo = new Map();
  function groupOf(c1, c2, card, at = S.handAt) {
    const key = (at === 'now' ? card : '') + '|' + c1 + '|' + c2;
    let g = groupMemo.get(key);
    if (g === undefined) {
      const b = boardInts();
      if (at === 'now') b.push(cardFromString(card));
      g = SR.handGroup(b, c1, c2);
      groupMemo.set(key, g);
    }
    return g;
  }
  /** The kinds of hand the range holds. `min`: the share of the range a kind
   *  needs to be listed (the filters list the rare ones too). */
  function heldGroups(at = S.handAt, min = 0.005) {
    const lvl = level(), hands = [];
    for (const card of S.rep.cards) for (const h of lvl.cards[card]?.h || []) hands.push([h[0], h[1], h[2], card]);
    return SR.groupsHeld(hands, (c1, c2, card) => groupOf(c1, c2, card, at), min);
  }
  const pickHand = (key, at = S.handAt) => !key || key === 'all' ? null : (c1, c2, card) => groupOf(c1, c2, card, at) === key;

  // ---------------------------------------------------------- reading ----

  /** What is being read now, and how far along it is (`part`, 0 to 1). */
  function setBusy(text, part = null) {
    S.busy = text;
    S.busyPart = text ? part : null;
    if (!text) S.busyAt = null;
    paintBusy();
  }
  /** Progress shows beside the control that started the work where the open
   *  tab has a place for it (`busyHere`), and under the ribbon otherwise. */
  function paintBusy() {
    const here = el.querySelector('#sr-busy-here'), top = el.querySelector('#sr-busy');
    if (here) {
      here.classList.toggle('hidden', !S.busy);
      here.querySelector('span').textContent = S.busy;
      const bar = here.querySelector('.bsb-bar'), pct = Math.round(100 * (S.busyPart ?? 0));
      bar.classList.toggle('hidden', S.busyPart == null);
      bar.setAttribute('aria-valuenow', pct);
      bar.firstElementChild.style.width = pct + '%';
    }
    if (top) { top.textContent = S.busy; top.classList.toggle('hidden', !S.busy || !!here); }
  }
  const busyHere = (at, otherwise = '') => S.busy && S.busyAt === at
    ? `<div class="sr-here" id="sr-busy-here" role="status"><span></span><div class="bsb-bar" role="progressbar" aria-valuemin="0" aria-valuemax="100"><i></i></div></div>`
    : otherwise + (S.error && S.errorAt === at ? `<div class="sr-here sr-error" id="sr-error-here" role="alert">${esc(S.error)}</div>` : '');

  /** Run `job(item)` over `items`, four at a time. */
  // A read is tried again when the connection drops or cuts a reply (a phone
  // on a tunnel does that now and then), so one bad reply in a thousand does
  // not throw the whole read away.
  // `light`: the strategy is all that is wanted (three players: no EVs then,
  // which can take minutes at the flop of a big solve)
  const readNode = (path, light = false) => SR.retry(() => api.node(path, { light }));
  const readWhy = (...args) => SR.retry(() => api.why(...args), { tries: 2 });
  /** Keep an error to show, beside the control at `at` when the tab has one. */
  const fail = (e, at = null) => {
    S.error = SR.errorWords(e) + (at === 'rivers' && SR.passing(e) ? ' The rivers already read are kept, so only the rest is read.' : '');
    S.errorAt = at;
  };

  async function inParallel(items, job, n = 4) {
    let i = 0, failed = false;
    const worker = async () => {
      while (i < items.length && !failed) { try { await job(items[i++]); } catch (e) { failed = true; throw e; } }
    };
    // after a failure the others finish the read they are on and stop, and
    // only then is it reported: nothing is still running behind the error
    const ends = await Promise.allSettled(Array.from({ length: Math.min(n, items.length) }, worker));
    const bad = ends.find(x => x.status === 'rejected');
    if (bad) throw bad.reason;
  }

  /** The solve that is open, and what the user settled in it. A lost reply is
   *  an error here: a report of locked play must not pass for GTO. */
  async function openSolve() {
    const old = e => { if (e?.status === 404) return null; throw e; };   // an older server has no list
    const [st, locks, edits] = await Promise.all([api.status(), api.locksList().catch(old), api.lockHistory().catch(old)]);
    return [st, SR.settledOf(locks, st.trust, edits, SR.historySeats(st.spot_request))];
  }
  /** What of it goes into a report's key: read once, when the report is made. */
  async function keyOf(settled) {
    if (!settled) return null;
    const plays = [];
    await inParallel(settled.locks.map((l, i) => [l, i]), async ([l, i]) => { if (l.path) plays[i] = SR.playAt(await readNode(l.path, true)); });
    const labels = settled.models.length ? await SR.retry(() => api.locks()) : [];
    return SR.settledKey(settled, plays, labels.filter(l => l.startsWith('profile:')));
  }
  /** The solve the report was read from is still the one that is open. Asked
   *  before something is read, and again before it is kept: another spot opened
   *  meanwhile answers the same line with hands of its own. */
  async function stillOpen(r = S.rep) {
    try { const [st, settled] = await SR.retry(openSolve, { tries: 2 }); return SR.sameSolve(r, st, settled); } catch { return false; }
  }
  const GONE = 'This part is read from the solve itself, and that solve has changed or is no longer open. Open it in Browse and press the report button again.';

  /** A card of the report in Browse, while its spot is the one that is open. */
  async function toBrowse(card) {
    const r = S.rep, path = pathOf(card);
    try {
      if (!SR.sameSpot(r, await SR.retry(() => api.status(), { tries: 2 }))) throw new Error('Another spot is open now, and this line means something else in it. Load or solve the spot of this report first.');
      ctx.openInBrowse?.(path);
    } catch (e) { ctx.toast?.(SR.errorWords(e), true); }
  }

  async function readLevel(line, what, seq) {
    const r = S.rep, out = {};
    let meta = null, done = 0;
    await inParallel(r.cards, async card => {
      const v = await readNode(pathOf(card, line));
      if (v.node_type !== 'action') throw new Error('The hand has no decision there.');
      meta = meta || { actor: v.player, actions: v.actions, pot: v.pot, ...(v.worth ? { worth: v.worth } : {}), ...(r.positions?.length === 3 ? { next: v.next, able: SR.ableOf(v, r.spot) } : {}) };
      out[card] = SR.packNode(v);
      done += 1;
      if (seq === S.seq) setBusy(`${what} ${done} of ${r.cards.length}`, done / r.cards.length);   // else the user went on
    });
    return { ...meta, cards: out };
  }

  async function ensureLevel(line) {
    const key = lineKey(line), r = S.rep, seq = S.seq;
    if (!r.levels[key]) {
      if (Object.keys(r.levels).length && !await stillOpen(r)) throw new Error(GONE);
      const lvl = await readLevel(line, `Reading the ${r.street} cards…`, seq);
      if (!await stillOpen(r)) throw new Error(GONE);
      r.levels[key] = lvl;
      if (r === S.rep) save();
    }
    return r.levels[key];
  }

  /** Go to a decision of the street; `auto` walks past a step with no choice
   *  in it (one action only, or a first check the range nearly always makes;
   *  with three players the second one's check too). */
  async function setLine(line, auto = false) {
    const seq = ++S.seq;
    S.error = '';
    try {
      for (;;) {
        const lvl = await ensureLevel(line);
        if (seq !== S.seq) return;
        if (!auto) break;
        const f = SR.pool(lvl, S.rep.cards).f;
        const k = f.indexOf(Math.max(...f));
        const forced = lvl.actions.length === 1 || (lvl.actions[k].kind === 'check' && f[k] >= 0.95);
        if (!forced || line.length > (three() ? 1 : 0) || lvl.actions[k].kind !== 'check' || !goesOn(lvl, k, line.length)) break;
        try { await ensureLevel([...line, k]); } catch { break; }
        line = [...line, k];
      }
      S.line = line;
      S.rep.line = line;      // where the report opens next time
      save();
      S.target = null; S.followBet = null; S.sweep = null;
    } catch (e) { if (seq === S.seq) fail(e); }
    setBusy('');
    render();
  }

  /** Build (or rebuild) the report of the card step at `path` of the open solve. */
  async function build({ path, unsolved = false }) {
    const seq = ++S.seq;
    Object.assign(S, fresh(), { seq });
    S.busy = 'Reading the solve…';
    render();
    try {
      const [[st, settled], view] = await Promise.all([SR.retry(openSolve), readNode(path, true)]);
      if (view.node_type !== 'chance') throw new Error('Pick the report where the next card is dealt.');
      const street = view.street === 1 ? 'turn' : 'river', key = await keyOf(settled);
      const seats = spotSeats(st.spot_request);
      const locksRemoved = unsolved && !settled;
      // v 2: three players (a page from before that would show two of them)
      const r = { kind: 'street', v: seats?.length === 3 ? 2 : 1, street, board: view.board, path, locksRemoved,
        name: SR.reportName(view.board, path, street, st.spot_request, key, locksRemoved),
        settled: settled && unsolved ? { ...settled, unsolved } : settled,
        history: (view.history || []).slice(0, path.length), cards: SR.sortCards(view.available_cards),
        positions: seats, spot: st.spot_request || null, iteration: st.iteration ?? 0,
        created: Date.now(), levels: {}, why: {}, rivers: {}, prior: {} };
      if (seq !== S.seq) return;
      S.rep = r;
      groupMemo.clear();
      render();
      await setLine([], true);
    } catch (e) {
      if (seq !== S.seq) return;
      S.busy = ''; fail(e);
      render();
    }
  }

  async function open(name) {
    const seq = ++S.seq;
    const r = await store.get(name);
    if (seq !== S.seq) return false;
    if (!r) { ctx.toast?.('That report is no longer in this browser.', true); return false; }
    if (r.v !== 1 && r.v !== 2) { ctx.toast?.('That report was made by another version of GTOpen. Build it again from Browse.', true); return false; }
    Object.assign(S, fresh(), { seq, rep: r });
    groupMemo.clear();
    S.line = Array.isArray(r.line) && r.levels[r.line.join(',')] ? r.line : [];
    render();
    return true;
  }
  function close() { ++S.seq; Object.assign(S, fresh(), { seq: S.seq }); render(); }
  async function remove(name) {
    await store.remove(name);
    metas = metas.filter(m => m.name !== name);
    if (S.rep?.name === name) close();
    ctx.onChange?.();
  }

  /** WHY of bet `target` against the check on `cards`: kept per card. */
  async function ensureWhy(target, cards) {
    const seq = S.seq, r = S.rep, lvl = level(), key = lineKey() + '|' + target;
    const kept = r.why[key] || (r.why[key] = {});
    const todo = cards.filter(c => !(c in kept));
    if (!todo.length) return kept;
    if (!await stillOpen()) throw new Error(GONE);
    const base = lvl.actions.findIndex(a => a.kind === 'check' || a.kind === 'call');
    let done = 0;
    for (const card of todo) {
      if (seq !== S.seq) return kept;   // the user went on: `pathOf` is another decision's now. The rest is worked out later
      setBusy(`Working out why… ${done} of ${todo.length} cards`, done++ / todo.length);
      if (!SR.whyAsk(lvl, card, base, target)) { kept[card] = { skip: true }; continue; }
      const path = pathOf(card);
      const v = await readNode(path);
      const b = v.board.map(cardFromString);
      const groups = v.players[1 - v.player].hands.map(h => storyGroup(classify(b, h.c1, h.c2, h.eq)));
      const why = SR.packWhy(await readWhy(path, target, groups));
      if (!await stillOpen(r)) throw new Error(GONE);
      kept[card] = why;
    }
    save();
    return kept;
  }

  /** The acting player's last decision on each earlier street, for the paths. */
  async function ensurePrior() {
    const r = S.rep, actor = level().actor;
    if (r.prior[actor]) return r.prior[actor];
    const last = new Map();
    r.history.forEach((h, i) => { if (h.kind === 'action' && h.player === actor && h.chosen != null) last.set(h.street, i); });
    const out = [];
    if (last.size && !await stillOpen()) throw new Error(GONE);
    for (const [street, i] of [...last].sort((a, b) => a[0] - b[0])) {
      const v = await readNode(r.path.slice(0, i), true);
      const k = r.history[i].chosen;
      const hands = [];
      for (const h of v.players[actor].hands) {
        if (!h.strategy || !(h.reach > 1e-4)) continue;
        hands.push([h.c1, h.c2, +(h.reach * (h.valid ?? 1)).toPrecision(5), +(h.strategy[k] || 0).toFixed(4)]);
      }
      out.push({ street, board: v.board, label: SR.nameAllIn(v.actions, v.pot)[k].label, kind: v.actions[k].kind, hands });
    }
    if (last.size && !await stillOpen(r)) throw new Error(GONE);
    r.prior[actor] = out;
    if (r === S.rep) save();
    return out;
  }

  // River sums per exact combo ("12-47" → sums): too many to store with the
  // report, so they live for the visit and are read again when asked for.
  const comboRivers = new Map();
  const comboKey = (c1, c2) => Math.min(c1, c2) + '-' + Math.max(c1, c2);
  const riverKey = (group, bet, way) => [lineKey(), group.key, bet, ...(way ? [way.key] : [])].join('|');
  // A river read that stopped part way (the connection went): what it had
  // read is kept for the visit, so pressing READ THE RIVERS again reads only
  // the rest.
  const riverWork = new Map();

  /** The rivers after bet `bet` and a call on the turn cards of one group,
   *  kept by kind of hand and kind of river card. `way`: with three players,
   *  who calls (one of SR.callLines). */
  async function ensureRivers(group, bet, withCombos = false, way = null) {
    const key = riverKey(group, bet, way);
    if (S.rep.rivers[key]?.v === 4 && (!withCombos || comboRivers.has(S.rep.name + '|' + key))) return S.rep.rivers[key];
    if (!await stillOpen()) throw new Error(GONE);
    const seq = S.seq, r = S.rep, lvl = level(), actor = lvl.actor;
    const ours = async () => { if (!await stillOpen(r)) throw new Error(GONE); };
    // the answers to the bet: a call, or what each of two players does
    const calls = [];
    let label = way ? SR.callWords(way, pos) : '';
    for (const { kind } of way ? way.steps : [{ kind: 'call' }]) {
      const reply = await readNode([...pathOf(group.cards[0]), act(bet), ...calls], true);
      const k = reply.node_type === 'action' ? reply.actions.findIndex(a => a.kind === kind) : -1;
      if (k < 0) { calls.length = 0; break; }
      calls.push(act(k));
      label = label || reply.actions[k].label;
    }
    // v 4 (v 3 before the kinds of hand were split finer): one sum per river card and its kind ("over|Ks"), grouped when drawn,
    // for every kind of hand (`groups`) and for every hand of the grid (`hands`)
    const workKey = r.name + '|' + key;
    const work = riverWork.get(workKey) || { out: { v: 4, none: true }, acc: {}, hacc: {}, cacc: {}, read: new Set(), via: null, first: null };
    riverWork.set(workKey, work);
    const out = work.out;
    if (calls.length) {
      const deck = [];
      for (let r = 12; r >= 0; r--) for (const s of 'shdc') deck.push(RANKS[r] + s);
      const jobs = [];
      for (const card of group.cards) for (const rv of deck) if (rv !== card && !r.board.includes(rv)) jobs.push([card, rv]);
      // who acts first on the river, and the checks that bring the bettor up
      let { via, first } = work;
      const { acc, hacc, cacc, read } = work;
      const all = jobs.length;
      let done = read.size;
      const left = jobs.filter(([card, rv]) => !read.has(card + rv));
      const readOne = async ([card, rv]) => {
        if (seq !== S.seq) throw new Error('The user went on: `pathOf` is another decision\'s now.');   // `loadThen` says nothing of it
        const p = [...pathOf(card), act(bet), ...calls, { type: 'card', card: rv }];
        let v = await readNode([...p, ...(via || [])], true);
        if (first == null) {
          first = v;
          const checks = [];
          while (v.node_type === 'action' && v.player !== actor) {
            const k = v.actions.findIndex(a => a.kind === 'check');
            if (k < 0) break;
            checks.push(act(k));
            v = await readNode([...p, ...checks], true);
          }
          if (checks.length) via = checks;
          work.via = via; work.first = first;
        }
        if (read.has(card + rv)) return;
        read.add(card + rv);                  // from here to the end nothing waits, so a card is in whole or not at all
        done += 1;
        if (seq === S.seq) setBusy(`Reading the rivers… ${done} of ${all}`, done / all);
        if (v.node_type !== 'action' || v.player !== actor) return;
        out.actions = out.actions || v.actions; out.pot = out.pot || v.pot; out.none = false;
        const rk = SR.cardKind([...r.board, card], rv) + '|' + rv;
        for (const h of v.players[actor].hands) {
          if (!h.strategy || !(h.reach > 1e-4)) continue;
          const w = h.reach * (h.valid ?? 1);
          for (const [into, g] of [[acc, 'all'], [acc, groupOf(h.c1, h.c2, card, 'before')], [hacc, SR.handName(h.c1, h.c2)], [cacc, comboKey(h.c1, h.c2)]]) {
            const a = ((into[g] = into[g] || {})[rk] = into[g][rk] || { w: 0, f: new Array(v.actions.length).fill(0) });
            a.w += w;
            h.strategy.forEach((s, k) => { a.f[k] += w * s; });
          }
        }
      };
      try {
        if (left.length) await readOne(left[0]);   // settles `via` before the rest run side by side
        await inParallel(left.slice(1), readOne);
        await ours();
      } catch (e) {
        // rivers of another spot are not kept for the next press
        if (!SR.passing(e) && !await stillOpen(r)) riverWork.delete(workKey);
        throw e;
      }
      for (const sums of [acc, hacc, cacc]) for (const g in sums) for (const rk in sums[g]) { const a = sums[g][rk]; a.f = a.f.map(x => +(x / a.w).toFixed(4)); a.w = +a.w.toPrecision(5); }
      out.groups = acc; out.hands = hacc; out.via = !!via; out.checks = via?.length || 0; out.call = label;
      comboRivers.set(r.name + '|' + key, cacc);
    } else {
      await ours();
      comboRivers.set(r.name + '|' + key, {});
    }
    riverWork.delete(workKey);
    r.rivers[key] = out;
    if (r === S.rep) save();
    return out;
  }

  // --------------------------------------------------------- rendering ----

  const colorsOf = lvl => SR.actionColors(lvl.actions);
  /** A stacked bar, biggest bet first and the quiet action last (as Browse draws a hand). */
  function barHtml(f, colors, { h = 12, cls = '' } = {}) {
    const order = f.map((x, k) => k).reverse();
    return `<div class="sr-bar ${cls}" style="height:${h}px">` + order.map(k => f[k] > 0.001
      ? `<i style="width:${(100 * f[k]).toFixed(1)}%;background:${colors[k]}"></i>` : '').join('') + `</div>`;
  }
  const keyHtml = (lvl, f = null) => `<div class="sr-key">` + lvl.actions.map((a, k) => k).reverse().map(k =>
    `<span><i style="background:${colorsOf(lvl)[k]}"></i>${esc(lvl.actions[k].label)}${f ? ` <b>${pc(f[k])}</b>` : ''}</span>`).join('') + `</div>`;
  const seg = (id, options, on) => `<div class="seg sr-seg" id="${id}">` + options.map(([k, label, tip]) =>
    `<button type="button" data-k="${esc(k)}" class="${k === on ? 'active' : ''}"${tip ? ` data-tip="${esc(tip)}"` : ''}>${esc(label)}</button>`).join('') + `</div>`;
  // An option may carry a colour as its third part (a card in its suit's
  // colour); the closed menu then shows the picked option's colour too.
  const select = (id, options, on, tip = '') => {
    const flat = options.flatMap(o => o.group ? o.options : [o]);
    const tinted = flat.some(o => o[2]), picked = flat.find(o => o[0] === on);
    const opt = ([k, l, color]) => `<option value="${esc(k)}"${k === on ? ' selected' : ''}${tinted ? ` style="color:${color || 'var(--ink)'}"` : ''}>${esc(l)}</option>`;
    return `<select id="${id}"${tip ? ` data-tip="${esc(tip)}"` : ''}${tinted ? ` class="sr-tinted" style="color:${picked?.[2] || 'var(--ink)'}"` : ''}>` + options.map(o => o.group
      ? `<optgroup label="${esc(o.group)}" style="color:var(--ink-dim)">${o.options.map(opt).join('')}</optgroup>` : opt(o)).join('') + `</select>`;
  };
  const bind = (id, fn, ev = 'click') => {
    const node = el.querySelector('#' + id);
    if (!node) return;
    if (node.tagName === 'SELECT') node.addEventListener('change', () => fn(node.value));
    else node.querySelectorAll('button[data-k]').forEach(b => b.addEventListener(ev, () => fn(b.dataset.k)));
  };
  const lineWords = (line = S.line) => line.map((k, d) => {
    const lvl = level(line.slice(0, d)), a = lvl.actions[k];
    const verb = a.kind === 'check' ? 'checks' : a.kind === 'call' ? 'calls' : a.kind === 'fold' ? 'folds'
      : (a.kind === 'raise' ? 'raises ' : 'bets ') + SR.sizeLabel(a, lvl.pot);
    return `${pos(lvl.actor)} ${verb}`;
  }).join(', ');
  const betActions = lvl => lvl.actions.map((a, k) => k).filter(k => ['bet', 'raise'].includes(lvl.actions[k].kind));
  /** The bet WHY explains by default: the one the range makes most. */
  function mostUsedBet(lvl, cards = S.rep.cards, pick = null) {
    const f = SR.pool(lvl, cards, pick).f;
    return betActions(lvl).reduce((best, k) => best < 0 || f[k] > f[best] ? k : best, -1);
  }
  const targetOptions = lvl => betActions(lvl).map(k => [String(k), `${lvl.actions[k].label} against a ${lvl.actions.some(a => a.kind === 'check') ? 'check' : 'call'}`]);
  const groupsBy = by => SR.cardGroups(S.rep.board, S.rep.cards, by);

  /** A tooltip laid out like the flop reports': a heading, one row per action
   *  with its colour, a few plain numbers, a small table with a column per
   *  seat, and a closing note. `text` is the plain version (data-tip), `html`
   *  the markup (data-tip-html). rows: [label, value, colour], facts: [label,
   *  value], seats: [label, a value per seat]. */
  function richTip({ title, titleHtml = '', sub = '', rows = [], facts = [], seats = null, note = '' }) {
    const text = [title + (sub ? ` · ${sub}` : ''), ...rows.map(([l, v]) => `${l} ${v}`), ...facts.map(([l, v]) => `${l} ${v}`),
      ...(seats || []).map(([l, ...xs]) => `${l}: ${xs.map((x, p) => `${pos(p)} ${x}`).join(' · ')}`), ...(note ? [note] : [])].join('\n');
    const html = `<div class="rep-tip-heading"><b>${titleHtml || esc(title)}</b>${sub ? `<span class="dim">${esc(sub)}</span>` : ''}</div>` +
      (rows.length ? `<div class="tip-rows">` + rows.map(([l, v, c]) =>
        `<span>${c ? `<i class="rep-tip-swatch" style="background:${c}"></i>` : ''}${esc(l)}</span><span>${esc(v)}</span>`).join('') + `</div>` : '') +
      (facts.length ? `<div class="tip-rows sr-tipfacts">` + facts.map(([l, v]) => `<span class="dim">${esc(l)}</span><span>${esc(v)}</span>`).join('') + `</div>` : '') +
      (seats ? `<div class="rep-tip-metrics${three() ? ' three' : ''}"><span></span>${everyone().map(p => `<b>${esc(pos(p))}</b>`).join('')}` +
        seats.map(([l, ...xs]) => `<span class="dim">${esc(l)}</span>${xs.map(x => `<span>${esc(x)}</span>`).join('')}`).join('') + `</div>` : '') +
      (note ? `<div class="dim sr-tipnote">${esc(note)}</div>` : '');
    return { text, html };
  }
  /** The attributes of a formatted tooltip that opens at the pointer. */
  const tipAttrs = tip => `data-tip="${esc(tip.text)}" data-tip-html="${esc(tip.html)}" data-tip-follow-pointer`;
  /** The EQR of player `p`, `x` its numbers, at a decision of the report. A
   *  report from before server level 99 does not know what the pot is worth
   *  with payouts or a side game: then it has none (`hasEqr`). */
  const eqr = (x, lvl, p) => SR.eqr(x.ev, x.eq, potWorth(lvl, S.rep.spot, p));
  const hasEqr = lvl => potWorth(lvl, S.rep.spot, 0) != null;
  /** EV, equity and EQR of every seat as rows of a tooltip's table. */
  const seatRows = (pp, lvl) => {
    const mode = evMode(S.rep.spot);
    const rows = [[mode ? mode.label + ' (bb)' : 'EV', ...pp.map(p => p.out ? 'folded' : p.ev.toFixed(2))],
      ['Equity', ...pp.map(p => p.out ? '—' : pc(p.eq))]];
    if (hasEqr(lvl)) rows.push(['EQR', ...pp.map((n, p) => { const x = eqr(n, lvl, p); return x == null ? '—' : pc(x); })]);
    return rows;
  };
  const groupOptions = () => [
    { group: 'Kinds of card', options: groupsBy('kind').map(g => [g.key, `${g.label} (${g.sub})`]) },
    { group: 'One rank', options: groupsBy('rank').map(g => [g.key, g.label]) },
    { group: 'One suit', options: groupsBy('suit').map(g => [g.key, g.label]) }];
  const findGroup = key => [...groupsBy('kind'), ...groupsBy('rank'), ...groupsBy('suit')].find(g => g.key === key);
  /** A river read (one sum per river card and its kind) in groups by kind
   *  of card, rank or suit: [{key, label, w, f}], empty groups left out. */
  function riverGroups(sums, by) {
    const order = by === 'rank' ? RANKS.slice().reverse().map(x => [x, x])
      : by === 'suit' ? ['s', 'h', 'd', 'c'].map(x => [x, SR.suitTitle(x)]) : SR.CARD_KINDS.map(([k, label]) => [k, label]);
    const acc = {};
    for (const k in sums) {
      const [kind, card] = k.split('|'), key = by === 'rank' ? card[0] : by === 'suit' ? card[1] : kind, a = sums[k];
      const o = acc[key] = acc[key] || { w: 0, f: a.f.map(() => 0) };
      o.w += a.w;
      a.f.forEach((x, i) => { o.f[i] += a.w * x; });
    }
    return order.filter(([k]) => acc[k]?.w > 0).map(([key, label]) => ({ key, label, w: acc[key].w, f: acc[key].f.map(x => x / acc[key].w) }));
  }

  function render() {
    const r = S.rep;
    el.classList.toggle('hidden', !r && !S.busy && !S.error);
    if (!r) {
      el.innerHTML = S.busy || S.error ? `<div class="sr-busy${S.error ? ' sr-error' : ''}" id="sr-busy">${esc(S.error || S.busy)}</div>` : '';
      return;
    }
    const lvl = level();
    const when = reportTimestamp(r.created / 1000); // as the library writes it beside the report
    el.innerHTML = `<div class="pfl-nodehead"><h1 class="sr-title">${boardHtml(r.board)} · ${r.street} cards <span class="sr-badge">${r.street.toUpperCase()}</span></h1></div>` +
      `<div class="sr-context">${esc(three() ? r.positions.join(' · ') : `${pos(1)} vs ${pos(0)}`)}${r.spot?.starting_pot ? ` · pot ${esc(r.spot.starting_pot)}` : ''}${tagsHtml(tagsOf(r))} · ${r.cards.length} ${r.street} cards · read from the solve open in Browse, ${esc(when)}</div>` +
      `<div class="sr-ribbon" id="sr-ribbon"></div>` +
      `<div class="sr-busy${S.busy ? '' : ' hidden'}" id="sr-busy">${esc(S.busy)}</div>` +
      (S.error ? `<div class="sr-busy sr-error" id="sr-error-top">${esc(S.error)}</div>` : '') +
      (lvl ? `<div id="sr-short"></div>` + seg('sr-tabs', TABS, S.tab).replace('sr-seg', 'sr-seg rep-display') + `<div id="sr-body"></div>` : '');
    renderRibbon();
    if (!lvl) return;
    renderShort();
    bind('sr-tabs', k => { S.tab = k; S.error = ''; render(); });
    const body = el.querySelector('#sr-body');
    ({ chart: renderChart, grids: renderGrids, paths: renderPaths, sizes: renderSizes, table: renderTable, compare: renderCompare })[S.tab](body, lvl);
    // an error with a place beside its control shows there, not under the ribbon
    el.querySelector('#sr-error-top')?.classList.toggle('hidden', !!el.querySelector('#sr-error-here'));
    paintBusy();
  }

  /** Action `k` of the street's decision number `d` leads to another decision
   *  of the street. (With three players the server says so: a fold or a call
   *  does too while someone is still to act.) */
  function goesOn(lvl, k, d) {
    if (lvl.next) return lvl.next[k] === 'action';
    const kind = lvl.actions[k].kind;
    return kind === 'bet' || kind === 'raise' || (kind === 'check' && d === 0 && lvl.actor === 0);
  }

  function renderRibbon() {
    const r = S.rep, box = el.querySelector('#sr-ribbon');
    const segEl = (head, pot, cur = false) => {
      const d = document.createElement('div');
      d.className = 'hist-seg' + (cur ? ' current' : '');
      d.innerHTML = `<div class="hist-head"><span>${esc(head)}</span>${pot != null ? `<b>${(+pot).toFixed(1)}</b>` : ''}</div>`;
      box.appendChild(d);
      return d;
    };
    const chip = (parent, label, { taken = false, freq = null, tip = '', click = null } = {}) => {
      const c = document.createElement(click ? 'button' : 'span');
      if (click) { c.type = 'button'; c.addEventListener('click', click); } else c.style.cursor = 'default';
      c.className = 'hist-chip' + (taken ? ' taken' : '') + (freq != null ? ' has-frequency' : '');
      c.innerHTML = `<span>${label}</span>` + (freq != null ? `<span class="hist-frequency">${pc(freq)}</span>` : '');
      if (tip) c.dataset.tip = tip;
      parent.appendChild(c);
    };
    for (const h of r.history) {
      if (h.kind === 'action') chip(segEl(`${pos(h.player)} · ${STREET_UP[h.street]}`, h.pot), esc(h.actions[h.chosen]?.label || ''), { taken: true });
      else if (h.card) chip(segEl(`${STREET_UP[h.street]} CARD`, h.pot), cardHtml(h.card), { taken: true });
    }
    chip(segEl(`${r.street.toUpperCase()} CARD · ${r.cards.length}`, null), `any ${r.street} ▸`, { taken: true,
      tip: `Every ${r.street} card that can come, each counted as often as it comes with these ${three() ? 'three' : 'two'} ranges.` });
    for (let d = 0; d <= S.line.length; d++) {
      const lvl = level(S.line.slice(0, d));
      if (!lvl) break;
      const cur = d === S.line.length;
      const s = segEl(`${pos(lvl.actor)} · ${r.street.toUpperCase()}`, lvl.pot, cur);
      const f = SR.pool(lvl, r.cards).f;
      lvl.actions.forEach((a, k) => {
        // a step leads to another decision of this street unless it ends the betting
        const on = goesOn(lvl, k, d);
        const taken = !cur && S.line[d] === k;
        chip(s, esc(a.label), { taken, freq: f[k],
          tip: `${(100 * f[k]).toFixed(1)}% of the time over all ${r.street} cards.` + (on ? ' Click to read the report after this action.' : ''),
          click: on && !taken ? () => setLine([...S.line.slice(0, d), k]) : (!cur && taken ? () => setLine(S.line.slice(0, d)) : null) });
      });
      if (!cur) s.dataset.tip = 'An earlier decision of this street. Click the picked action to read the report here.';
    }
    box.querySelector('.hist-seg.current')?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }

  function renderShort() {
    const lvl = level(), box = el.querySelector('#sr-short');
    const lines = SR.streetShort({ level: lvl, board: S.rep.board, cards: S.rep.cards, who: pos(lvl.actor), street: S.rep.street,
      groupOf: (c1, c2) => groupOf(c1, c2, null, 'before'), groupNow: (c1, c2, card) => groupOf(c1, c2, card, 'now'), held: heldGroups('before') });
    if (!lines.length) { box.innerHTML = ''; return; }
    const piece = p => p[0] === 'b' ? `<b>${esc(p[1])}</b>` : esc(p[1]);
    const words = lineWords();
    // folds away, and stays as it was left (the flop reports' In short shares the memory)
    let shut = false; try { shut = localStorage.getItem(SHORT_KEY) === 'closed'; } catch { /* private window */ }
    box.innerHTML = `<details class="rep-short"${shut ? '' : ' open'}><summary data-tip="Click to fold In short away or open it again."><span class="rep-short-title">In short</span>` +
      `<span class="dim">${esc(pos(lvl.actor))} to act on the ${S.rep.street}${words ? ' after ' + esc(words) : ''} · all ${S.rep.cards.length} cards</span></summary><ul>` +
      lines.map((l, i) => `<li>${l.parts.map(piece).join('')}` +
        (l.view ? ` <button type="button" class="rep-short-link" data-i="${i}">${l.view === 'grids' ? 'grids' : 'chart'}</button>` : '') + `</li>`).join('') + `</ul></details>`;
    box.querySelector('details').addEventListener('toggle', e => { try { localStorage.setItem(SHORT_KEY, e.target.open ? 'open' : 'closed'); } catch { /* private window */ } });
    box.querySelectorAll('[data-i]').forEach(b => b.addEventListener('click', () => {
      const l = lines[+b.dataset.i];
      S.tab = l.view;
      if (l.hand) { S.hands = [l.hand]; S.handsMode = 'include'; S.handAt = 'before'; S.mode = 'strategy'; S.by = 'kind'; }
      render();
    }));
  }

  // ---- Chart: one column per card, in groups by kind of card ----
  function renderChart(body, lvl) {
    const r = S.rep, colors = colorsOf(lvl), lead = SR.leadOf(lvl.actions), a = lvl.actor;
    const mode = evMode(r.spot);
    if (!hasEqr(lvl) && S.show === 'eqr') S.show = 'ev';
    const scale = values => {
      if (mode && S.show === 'ev') return SR.evScale(values);
      const max = Math.max(1e-9, ...values);
      return v => Math.max(0, v / max);
    };
    const value = card => {
      const p = lvl.cards[card].p[a];
      return S.show === 'ev' ? p.ev : S.show === 'eq' ? p.eq : eqr(p, lvl, a) ?? 0;
    };
    const height = S.show === 'strategy' ? null : scale(r.cards.map(value));
    // EV, EQUITY and EQR bars are shaded as in Browse's EV view: red at the
    // lowest value among the bars shown, green at the highest
    const heatOf = vals => {
      const lo = Math.min(...vals), span = Math.max(...vals) - lo;
      return v => `hsl(${(130 * (span > 1e-9 ? Math.max(0, Math.min(1, (v - lo) / span)) : 0.5)).toFixed(0)} 70% 50%)`;
    };
    const heatKey = `<div class="sr-key"><span><i style="background:hsl(0 70% 50%)"></i>lowest</span><span><i style="background:hsl(65 70% 50%)"></i>mid</span>` +
      `<span><i style="background:hsl(130 70% 50%)"></i>highest</span></div>`;
    // an EV keeps to four characters so the numbers over the columns never touch
    const bb = x => x.toFixed(Math.abs(x) >= 100 ? 0 : Math.abs(x) >= 10 ? 1 : 2);
    const fmt = x => S.show === 'ev' ? bb(x) : pc(x);
    const heat = S.show === 'strategy' ? null : heatOf(r.cards.map(value));
    const groups = groupsBy(S.by), tight = groups.length > 6;
    const what = S.show === 'strategy' ? lead.verb : S.show === 'ev' ? 'EV' : S.show === 'eq' ? 'equity' : 'EQR';
    const ctl = `<div class="sr-ctl"><span>Group by</span>` + seg('sr-by', BY_OPTIONS, S.by) +
      seg('sr-cols', [['card', 'EVERY CARD', 'One column per card, side by side in its group.'], ['group', 'TOTALS', 'One bar per group: all its cards added up.']], S.chartCols) + `<span>Show</span>` +
      seg('sr-show', [['strategy', 'STRATEGY'], ['ev', mode ? mode.label + ' (bb)' : 'EV', evTip(mode, everyone().length)], ['eq', 'EQUITY'],
        ...(hasEqr(lvl) ? [['eqr', 'EQR', eqrTip(r.spot)]] : [])], S.show);
    const bindCtl = () => {
      bind('sr-by', k => { S.by = k; render(); });
      bind('sr-cols', k => { S.chartCols = k; render(); });
      bind('sr-show', k => { S.show = k; render(); });
    };
    const actRows = f => lvl.actions.map((x, k) => [x.label, pc(f[k]), colors[k]]);
    const groupTip = (g, all, note = '') => richTip({ title: g.label, sub: `${g.sub ? subText(g) + ' · ' : ''}${g.cards.length} ${r.street} card${g.cards.length === 1 ? '' : 's'} added up`,
      rows: actRows(all.f), seats: seatRows(SR.poolPlayers(lvl, g.cards), lvl), note });
    const kinds = S.by === 'kind' ? groups : groupsBy('kind');
    if (S.chartCols === 'group') {
      // totals: one bar per group, its cards added up
      const rows = groups.map(g => {
        const all = SR.pool(lvl, g.cards), pp = SR.poolPlayers(lvl, g.cards)[a];
        const v = S.show === 'strategy' ? SR.leadShare(all.f, lead) : S.show === 'ev' ? pp.ev : S.show === 'eq' ? pp.eq : eqr(pp, lvl, a) ?? 0;
        return { g, all, pp, v };
      });
      const groupHeight = scale(rows.map(x => x.v));
      const gheat = heatOf(rows.map(x => x.v));
      const cols = rows.map(({ g, all, pp, v }) => {
        const tip = groupTip(g, all, 'Click to see the hand grid for these cards.');
        const stack = S.show === 'strategy'
          ? all.f.map((x, k) => `<i style="height:${(100 * x).toFixed(1)}%;background:${colors[k]}"></i>`).join('')
          : `<i style="height:${(100 * (1 - groupHeight(v))).toFixed(1)}%;background:none"></i><i style="height:${(100 * groupHeight(v)).toFixed(1)}%;background:${gheat(v)}"></i>`;
        return `<button type="button" class="sr-col" data-g="${g.key}" ${tipAttrs(tip)}><span class="sr-val">${fmt(v)}</span>` +
          `<span class="sr-stack">${stack}</span><span class="sr-lab"><b>${esc(S.by === 'rank' ? g.label : g.label.toUpperCase())}</b><small>${esc(S.by === 'kind' ? g.sub : S.by === 'rank' ? '' : g.sub)}</small></span></button>`;
      }).join('');
      body.innerHTML = ctl + `<span class="dim">One bar per group, its ${r.street} cards added up. The number on top is ${esc(pos(a))}'s ${S.show === 'strategy' ? `share that ${lead.verb}` : what}.</span></div>` +
        `<div class="sr-chart sr-totals${tight ? ' sr-tight' : ''}" style="grid-template-columns:repeat(${groups.length}, minmax(${tight ? 30 : 60}px, ${tight ? 90 : 150}px))">${cols}</div>` +
        (S.show === 'strategy' ? keyHtml(lvl, SR.pool(lvl, r.cards).f) : heatKey);
      bindCtl();
      body.querySelectorAll('.sr-col').forEach(b => b.addEventListener('click', () => { S.tab = 'grids'; S.gridView = 'one'; S.gridKey = b.dataset.g; render(); }));
      return;
    }
    // One grid track per card, all the same width, and a narrow empty track
    // between groups: the columns can shrink to fit the page but never overlap.
    const tracks = [];
    let heads = '', cols = '', at = 1;
    groups.forEach((g, gi) => {
      if (gi) { tracks.push(tight ? '4px' : '12px'); at++; }
      tracks.push(`repeat(${g.cards.length}, minmax(14px, 34px))`);
      const all = SR.pool(lvl, g.cards), pp = SR.poolPlayers(lvl, g.cards)[a];
      const number = S.show === 'strategy' ? pc(SR.leadShare(all.f, lead)) : S.show === 'ev' ? bb(pp.ev)
        : S.show === 'eq' ? pc(pp.eq) : pc(eqr(pp, lvl, a) ?? 0);
      const label = S.by === 'rank' ? g.label : g.label.toUpperCase();
      heads += `<div class="sr-gl" style="grid-column:${at} / span ${g.cards.length}" ${tipAttrs(groupTip(g, all))}><span>${esc(label)}</span>` +
        `<small>${tight ? '' : esc(what) + ' '}${number}</small></div>`;
      for (const card of g.cards) {
        const f = SR.pool(lvl, [card]).f, p = lvl.cards[card].p;
        const ctip = richTip({ title: card[0] + SUIT_GLYPH[card[1]], titleHtml: cardHtml(card), sub: kinds.find(k => k.cards.includes(card))?.label || '',
          rows: actRows(f), seats: seatRows(p, lvl), note: 'Click to open this card in Browse.' });
        const stack = S.show === 'strategy'
          ? f.map((x, k) => `<i style="height:${(100 * x).toFixed(1)}%;background:${colors[k]}"></i>`).join('')
          : `<i style="height:${(100 * (1 - height(value(card)))).toFixed(1)}%;background:none"></i><i style="height:${(100 * height(value(card))).toFixed(1)}%;background:${heat(value(card))}"></i>`;
        cols += `<button type="button" class="sr-col" style="grid-column:${at++}" data-card="${card}" ${tipAttrs(ctip)}>` +
          (S.show === 'strategy' ? '' : `<span class="sr-val">${fmt(value(card))}</span>`) +
          `<span class="sr-stack">${stack}</span><span class="sr-lab">${cardHtml(card)}</span></button>`;
      }
    });
    body.innerHTML = ctl + `<span class="dim">One column per ${r.street} card. The numbers are ${esc(pos(a))}'s.</span></div>` +
      `<div class="sr-chart${S.show === 'strategy' ? '' : ' sr-values'}${tight ? ' sr-tight' : ''}" style="grid-template-columns:${tracks.join(' ')}">${heads}${cols}</div>` +
      (S.show === 'strategy' ? keyHtml(lvl, SR.pool(lvl, r.cards).f) : heatKey);
    bindCtl();
    body.querySelectorAll('.sr-col').forEach(b => b.addEventListener('click', () => toBrowse(b.dataset.card)));
  }

  // ---- Grids: a hand grid per kind of card ----
  /** The hand filter of the Grids: the kinds of hand kept on (or left out). */
  const handFilter = (keys = S.hands, mode = S.handsMode, at = S.handAt) => !keys.length ? null
    : (c1, c2, card) => keys.includes(groupOf(c1, c2, card, at)) === (mode === 'include');

  /** The FILTERS panel beside the grids, built like Browse's: a row per kind
   *  of hand with its share of the range and a bar of how it plays over all
   *  the cards. Point at a row to see those hands alone, click to keep it. */
  function filtersPanel(lvl, held, colors) {
    const tip = `As held on the ${beforeName()}: a hand keeps the name it had before the card, so 55 that makes a set on a 5 still counts with the low pairs. As held on the ${S.rep.street}: by what the hand is with the new card.`;
    const rows = held.map(g => {
      const a = SR.pool(lvl, S.rep.cards, pickHand(g.key));
      const bar = a.w > 0 ? a.f.map((x, k) => k).reverse().map(k => `<div style="width:${(100 * a.f[k]).toFixed(1)}%;background:${colors[k]}"></div>`).join('') : '';
      return `<div class="filter-row${S.hands.includes(g.key) ? ' sel' : ''}" data-key="${g.key}" tabindex="0" role="button" ` +
        `data-tip="The bar shows how these hands play over all ${S.rep.cards.length} ${S.rep.street} cards. Point at the row and the grids show these hands only. Click to keep the filter on.">` +
        `<span class="fname">${esc(g.label)}</span><span class="fpct">${(100 * g.share).toFixed(1)}%</span><span class="fbar">${bar}</span></div>`;
    }).join('');
    const n = S.hands.length;
    return `<aside class="sr-filters" id="sr-filters"><div class="sr-ftitle"><span>FILTERS</span><small>${n ? `${n} active · ${S.handsMode}` : ''}</small></div>` +
      `<div class="filter-top"><div class="seg"><button type="button" data-fmode="include" class="${S.handsMode === 'include' ? 'active' : ''}" data-tip="Show only the kinds of hand that are clicked on.">INCLUDE</button>` +
      `<button type="button" data-fmode="exclude" class="${S.handsMode === 'exclude' ? 'active' : ''}" data-tip="Show every hand but the kinds that are clicked on.">EXCLUDE</button></div>` +
      `<button type="button" class="btn ghost" id="sr-fclear"${n ? '' : ' disabled'}>clear</button></div>` +
      `<div class="filter-sec"><div class="fsec-title">Hands <button type="button" class="info-dot" data-tip-click data-tip="${esc(tip)}">?</button></div>` +
      select('sr-handat', [['before', `as held on the ${beforeName()}`], ['now', `as held on the ${S.rep.street}`]], S.handAt) + rows + `</div></aside>`;
  }

  function renderGrids(body, lvl) {
    const r = S.rep, colors = colorsOf(lvl), lead = SR.leadOf(lvl.actions), board = boardInts();
    const bets = betActions(lvl);
    if (S.mode === 'why' && (!bets.length || three())) S.mode = 'strategy';
    if (S.target == null || !bets.includes(S.target)) S.target = mostUsedBet(lvl);
    const groups = groupsBy(S.by);
    const heldAll = heldGroups(S.handAt, 0.0005);   // the filters list the rare kinds too (a straight flush)
    S.hands = S.hands.filter(k => heldAll.some(g => g.key === k));
    const why = S.mode === 'why' ? S.rep.why[lineKey() + '|' + S.target] : null;
    const whyReady = why && r.cards.every(c => c in why);
    const left = whyReady ? r.cards.filter(c => why[c].skip).length : 0;
    // a report from before the gains from better hands that stay in were told apart
    const told = !whyReady || r.cards.some(c => why[c].parts?.includes('block'));
    const gainName = n => partLabel(n, { told, river: boardInts().length === 4 });
    // Everything that follows the hand filter. `preview` is the row under the
    // pointer in FILTERS: those hands alone, whatever filters are on.
    const build = preview => {
    const keys = preview ? [preview] : S.hands, fmode = preview ? 'include' : S.handsMode;
    const pick = handFilter(keys, fmode);
    const words = !keys.length ? null : fmode === 'exclude' ? 'the other hands'
      : keys.length === 1 ? heldAll.find(g => g.key === keys[0])?.words || 'these hands' : 'these hands';
    const held = words ? { words } : null;
    const ALL = S.mode === 'change' ? SR.gridOf(lvl, r.cards, board, pick) : null;
    // one group's box: {html (title, number, grid, bar), head (the number line), foot (the bar)}
    // the formatted tooltip of a cell is made when the pointer reaches it
    const tips = [];
    const lazy = (text, make) => `data-tip="${esc(text)}" data-t="${tips.push(make) - 1}"`;
    const cardOf = g => {
      const a = SR.pool(lvl, g.cards, pick);
      const on = `on ${g.words || g.label}`;
      let cells = '', foot = '', headRight = '', num = '', val = -1;
      const tipOf = (name, o) => `${name} · ` + lvl.actions.map((x, k) => `${x.label} ${pc(o.f[k])}`).join(' · ');
      if (S.mode === 'why') {
        if (!whyReady) cells = null;
        else {
          const usable = g.cards.filter(c => !why[c].skip);
          const { g: wg, tot } = SR.whyGrid(why, lvl, usable, pick);
          for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) {
            const o = wg[i][j], name = SR.cellName(i, j);
            if (!(o.w > 0)) { cells += `<div class="sr-cell off"><span>${name}</span></div>`; continue; }
            const tip = `${name} · makes this bet ${pc(o.bet)}` + (o.bet > 0.005 ? ' · ' + GAINS.filter(n => o.sh[n] > 0.05).map(n => `${gainName(n).toLowerCase()} ${pc(o.sh[n])}`).join(', ') : '');
            const rich = () => richTip({ title: name, sub: on, facts: [['Makes this bet', pc(o.bet)]],
              rows: o.bet > 0.005 ? GAINS.filter(n => o.sh[n] > 0.005).map(n => [gainName(n), pc(o.sh[n]), WHY_COLORS[n]]) : [] });
            cells += `<div class="sr-cell" style="background:${WHY_REST}" ${lazy(tip, rich)}><div class="sr-fill">` +
              GAINS.map(n => `<i style="width:${(100 * o.bet * o.sh[n]).toFixed(1)}%;background:${WHY_COLORS[n]}"></i>`).join('') + `</div><span>${name}</span></div>`;
          }
          headRight = usable.length ? `${held ? esc(held.words) + ' make' : 'makes'} this bet <b>${pc(tot.bet)}</b>` : 'hardly ever bet here';
          num = usable.length ? pc(tot.bet) : '—';
          val = usable.length ? tot.bet : -1;
          foot = `<div class="sr-bar" style="height:8px">` + GAINS.map(n => `<i style="width:${(100 * tot.sh[n]).toFixed(1)}%;background:${WHY_COLORS[n]}"></i>`).join('') + `</div>`;
        }
      } else {
        const grid = SR.gridOf(lvl, g.cards, board, pick);
        // A cell shows from 1% of its combos up. Under a filter for a rare
        // kind of hand (a flush is one suit in four) every cell can fall
        // below that, so there the cut follows the fullest cell of the grid.
        const cut = pick ? Math.min(0.01, 0.05 * Math.max(...grid.flat().map(o => o.fill))) : 0.01;
        const mode = evMode(r.spot);
        const scale = mode && S.mode === 'ev'
          ? SR.evScale(grid.flat().filter(o => o.w > 0 && o.fill >= cut).map(o => o.ev)) : null;
        for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) {
          const o = grid[i][j], full = SR.cellName(i, j), name = full;
          if (!(o.w > 0) || o.fill < cut) { cells += `<div class="sr-cell off${o.all >= 0.01 ? ' other' : ''}"><span>${name}</span></div>`; continue; }
          const ht = Math.max(12, Math.round(100 * o.fill));
          if (S.mode === 'strategy') {
            const rich = () => richTip({ title: full, sub: on, rows: lvl.actions.map((x, k) => [x.label, pc(o.f[k]), colors[k]]).reverse(),
              facts: [['EV', `${o.ev.toFixed(2)} bb`]] });
            cells += `<div class="sr-cell" ${lazy(tipOf(full, o), rich)}><div class="sr-fill" style="height:${ht}%">` +
              o.f.map((x, k) => k).reverse().map(k => `<i style="width:${(100 * o.f[k]).toFixed(1)}%;background:${colors[k]}"></i>`).join('') + `</div><span>${name}</span></div>`;
          } else if (S.mode === 'change') {
            const base = ALL[i][j];
            const d = base.w > 0 ? SR.leadShare(o.f, lead) - SR.leadShare(base.f, lead) : 0;
            const al = (0.18 + 0.82 * Math.min(1, Math.abs(d) / 0.35)).toFixed(2);
            const bg = Math.abs(d) < 0.04 ? '#2a2a2a' : d > 0 ? `rgba(232,72,77,${al})` : `rgba(74,120,201,${al})`;
            const tip = `${full} · ${lead.verb} ${pc(SR.leadShare(o.f, lead))} here, ${pc(SR.leadShare(base.f, lead))} on the average card`;
            const rich = () => richTip({ title: full, sub: on, facts: [[`${upper1(lead.verb)} here`, pc(SR.leadShare(o.f, lead))],
              [`${upper1(lead.verb)} on the average card`, pc(SR.leadShare(base.f, lead))], ['Change', `${d >= 0 ? '+' : '−'}${Math.round(100 * Math.abs(d))} points`]] });
            cells += `<div class="sr-cell" ${lazy(tip, rich)}><div class="sr-fill" style="height:100%;background:${bg}"></div><span>${name}</span>` +
              (Math.abs(d) >= 0.15 ? `<em>${d > 0 ? '+' : '−'}${Math.round(100 * Math.abs(d))}</em>` : '') + `</div>`;
          } else {
            const t = scale ? scale(o.ev) : Math.max(0, Math.min(1, o.ev / (lvl.pot || 1)));
            const share = scale ? null : pc(o.ev / (lvl.pot || 1));
            const label = mode?.label || 'EV';
            const rich = () => richTip({ title: full, sub: on, facts: [[label, `${o.ev.toFixed(2)} bb`], ...(share ? [['Share of the pot', share]] : [])] });
            cells += `<div class="sr-cell" ${lazy(`${full} · ${label} ${o.ev.toFixed(2)} bb` + (share ? ` (${share} of the pot)` : ''), rich)}>` +
              `<div class="sr-fill" style="height:100%;background:hsl(${(t * 130).toFixed(0)} 60% 34%)"></div><span>${name}</span><em>${o.ev.toFixed(o.ev >= 10 ? 0 : 1)}</em></div>`;
          }
        }
        const x = pc(SR.leadShare(a.f, lead));
        headRight = !(a.w > 0) ? 'none in range' : S.mode === 'ev' ? `EV ${a.ev.toFixed(2)}`
          : held ? `${esc(held.words)} ${lead.verbs} <b>${x}</b>` : `${lead.verb} <b>${x}</b>`;
        foot = a.w > 0 ? barHtml(a.f, colors, { h: 8 }) : '';
        num = !(a.w > 0) ? '—' : S.mode === 'ev' ? a.ev.toFixed(2) : x;
        val = !(a.w > 0) ? (scale ? -Infinity : -1) : S.mode === 'ev' ? a.ev : SR.leadShare(a.f, lead);
      }
      // every grid is the same box whatever it shows: a title line, one line
      // with the number, the 13 by 13 grid across the full width, the bar
      const html = `<div class="sr-gcard"><div class="sr-gt"><span>${esc(g.label.toUpperCase())}</span>` +
        `<small>${subHtml(g)} · ${g.cards.length} card${g.cards.length === 1 ? '' : 's'}</small></div>` +
        `<div class="sr-gs">${headRight || '&nbsp;'}</div>` +
        (cells == null ? `<div class="sr-grid sr-wait"></div>` : `<div class="sr-grid">${cells}</div>`) +
        `<div class="sr-gfoot">${foot}</div></div>`;
      return { html, foot, num, val };
    };
    const made = new Map(groups.map(g => [g.key, cardOf(g)]));
    let main;
    if (S.gridView === 'one') {
      // a row per group with its bar and number; the grid of the row under
      // the pointer (or the clicked one) stands beside the list
      if (!groups.some(g => g.key === S.gridKey)) S.gridKey = groups[0]?.key;
      const cap = S.mode === 'why' ? `${held ? held.words + ' make' : 'makes'} this bet` : S.mode === 'ev' ? `EV${held ? ' of ' + held.words : ''}, bb` : `${held ? held.words + ' ' + lead.verbs : lead.verb}`;
      // the list sorts by any column: a click on a heading, a second click turns it round
      const so = S.listSort, order = groups.slice();
      if (so?.col === 'num') order.sort((x, y) => so.dir * (made.get(x.key).val - made.get(y.key).val));
      else if (so?.col === 'sub') order.sort((x, y) => so.dir * x.sub.localeCompare(y.sub));
      else if (so?.col === 'nm' && so.dir < 0) order.reverse();
      const hd = (col, label, cls = '') => `<button type="button" class="sr-sort ${cls}${so?.col === col ? ' on' : ''}" data-sort="${col}" data-tip="Sort the list by this column. Click again to turn the order round.">` +
        `${esc(label)}${so?.col === col ? (so.dir < 0 ? ' ▾' : ' ▴') : ''}</button>`;
      main = `<div class="sr-onewrap"><div class="sr-list${S.by === 'rank' ? ' rank' : ''}${groups.some(g => g.flush?.length) ? ' fl' : ''}"><div class="sr-row sr-listhead">` +
        hd('nm', S.by === 'rank' ? 'rank' : S.by === 'suit' ? 'suit' : 'kind of card') + hd('sub', S.by === 'rank' ? 'kind of card' : S.by === 'suit' ? 'on the board' : 'ranks') + hd('num', cap, 'num') + `</div>` +
        order.map(g =>
        `<button type="button" class="sr-row${g.key === S.gridKey ? ' on' : ''}" data-g="${g.key}"><span class="nm">${esc(S.by === 'rank' ? g.label : g.label.toUpperCase())}</span>` +
        `<span class="sub">${subHtml(g)}</span><span class="bar">${made.get(g.key).foot}</span><span class="num"><b>${made.get(g.key).num}</b></span></button>`).join('') +
        `</div><div class="sr-one" id="sr-one">${made.get(S.gridKey)?.html || ''}</div></div>`;
    } else main = `<div class="sr-grids">${groups.map(g => made.get(g.key).html).join('')}</div>`;
    return { main, made, tips };
    };
    const key = S.mode === 'strategy' ? keyHtml(lvl)
      : S.mode === 'change' ? `<div class="sr-key"><span><i style="background:rgba(232,72,77,.9)"></i>${lead.verb} more than on the average card</span><span><i style="background:rgba(74,120,201,.9)"></i>${lead.verb} less</span><span><i style="background:#2a2a2a"></i>about the same</span><span>the number is the change in points</span></div>`
      : S.mode === 'why' ? `<div class="sr-key">` + whyKeyHtml(gainsKey({ told, river: board.length === 4 }), { rest: 'does not make this bet' }) +
        (left ? `<span>${left} card${left === 1 ? '' : 's'} left out <button type="button" class="info-dot" data-tip-click data-tip="On those cards ${esc(pos(lvl.actor))} makes this bet (or the check) less than 5% of the time, so the solve has too little there to say why.">?</button></span>` : '') + `</div>`
      : evMode(r.spot) ? `<div class="sr-key"><span>${evTip(evMode(r.spot), everyone().length)} Greener hands have higher EV in this grid.</span></div>`
      : `<div class="sr-key"><span>${esc(pos(lvl.actor))}'s EV of each hand in bb, pooled over the cards of the grid; greener is more of the pot</span></div>`;
    body.innerHTML = `<div class="sr-ctl"><span>One grid per</span>` + seg('sr-by', BY_OPTIONS, S.by) +
      seg('sr-gview', [['all', 'ALL GRIDS', 'Every grid at once, four to a row.'], ['one', 'ONE AT A TIME', 'A list with one row per group. Point at a row to see its grid beside the list; click to keep it.']], S.gridView) + `<span>Show</span>` +
      seg('sr-mode', [['strategy', 'STRATEGY'], ['change', 'CHANGE FROM AVERAGE', `How much more or less each hand ${lead.verb} on these cards than over all ${r.street} cards.`],
        ...(bets.length && !three() ? [['why', 'KIND OF BET', 'What each hand\'s bet is for: the WHY split of Browse, on every card.']] : []), ['ev', 'EV']], S.mode) +
      (S.mode === 'why' ? select('sr-target', targetOptions(lvl), String(S.target)) + busyHere('kind') : '') + `</div>` +
      `<div class="sr-gwrap"><div id="sr-gmain"></div>${filtersPanel(lvl, heldAll, colors)}</div>` + key + (three() && bets.length ? twoOnly('Kind of bet', inBrowse) : '');
    bind('sr-by', k => { S.by = k; render(); });
    bind('sr-gview', k => { S.gridView = k; render(); });
    const gmain = body.querySelector('#sr-gmain');
    // a cell's formatted tooltip is made when the pointer first reaches it
    let cellTips = [];
    gmain.addEventListener('mouseover', e => {
      const c = e.target instanceof Element ? e.target.closest('.sr-cell[data-t]') : null;
      if (c && !c.dataset.tipHtml) c.dataset.tipHtml = cellTips[+c.dataset.t]?.().html || '';
    });
    const draw = preview => {
    const { main, made, tips } = build(preview);
    cellTips = tips;
    gmain.innerHTML = main;
    const one = gmain.querySelector('#sr-one'), list = gmain.querySelector('.sr-list');
    if (one && list) {
      const show = key => { one.innerHTML = made.get(key)?.html || ''; };
      list.querySelectorAll('.sr-sort').forEach(b => b.addEventListener('click', () => {
        const col = b.dataset.sort, was = S.listSort;
        // first click: biggest number first, names in their usual order
        S.listSort = was?.col === col ? { col, dir: -was.dir } : { col, dir: col === 'num' ? -1 : 1 };
        render();
      }));
      list.querySelectorAll('button.sr-row').forEach(b => {
        b.addEventListener('mouseenter', () => show(b.dataset.g));
        b.addEventListener('focus', () => show(b.dataset.g));
        b.addEventListener('click', () => {
          S.gridKey = b.dataset.g;
          list.querySelectorAll('button.sr-row').forEach(x => x.classList.toggle('on', x === b));
          show(S.gridKey);
        });
      });
      list.addEventListener('mouseleave', () => show(S.gridKey));
    }
    };
    draw(null);
    // FILTERS: listened for on the panel, not per row (a click redraws the rows)
    const panel = body.querySelector('#sr-filters');
    let shown = null;
    const preview = key => { if (key !== shown) { shown = key; draw(key); } };
    panel.addEventListener('mouseover', e => preview(e.target.closest('.filter-row')?.dataset.key || null));
    panel.addEventListener('mouseleave', () => preview(null));
    const toggle = key => {
      S.hands = S.hands.includes(key) ? S.hands.filter(k => k !== key) : [...S.hands, key];
      render();
      el.querySelector(`#sr-filters .filter-row[data-key="${key}"]`)?.focus();
    };
    panel.querySelectorAll('.filter-row').forEach(row => {
      row.addEventListener('click', () => toggle(row.dataset.key));
      row.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(row.dataset.key); } });
    });
    panel.querySelectorAll('[data-fmode]').forEach(b => b.addEventListener('click', () => { S.handsMode = b.dataset.fmode; render(); }));
    panel.querySelector('#sr-fclear').addEventListener('click', () => { S.hands = []; S.handsMode = 'include'; render(); });
    bind('sr-handat', v => { S.handAt = v; render(); });
    bind('sr-mode', k => { S.mode = k; render(); });
    bind('sr-target', v => { S.target = +v; render(); });
    if (S.mode === 'why' && !whyReady && !S.busy && !S.error) loadThen(() => ensureWhy(S.target, r.cards), 'kind');
  }

  /** Read something the open tab needs, then draw it. */
  async function loadThen(job, at = null) {
    const seq = S.seq;
    setBusy('Reading…');
    if (at) { S.busyAt = at; render(); }   // the progress takes the button's place
    S.error = '';
    try { await job(); } catch (e) { if (seq === S.seq) fail(e, at); }
    if (seq !== S.seq) return;
    setBusy('');
    render();
  }

  // ---- Barrel paths: one kind of hand, street by street ----
  function renderPaths(body, lvl) {
    const r = S.rep, colors = colorsOf(lvl), lead = SR.leadOf(lvl.actions), actor = lvl.actor;
    const held = heldGroups('before');
    // one hand in place of a kind of hand: a hand of the grid ("hand:A5s") or
    // one exact combo of it ("combo:Ac5c")
    const one = S.follow?.startsWith('hand:') ? SR.parseHand(S.follow.slice(5)) : null;
    let cc = null;
    if (S.follow?.startsWith('combo:')) { try { cc = [S.follow.slice(6, 8), S.follow.slice(8, 10)].map(cardFromString); } catch { S.follow = null; } }
    const glyphs = c => { const t = cardToString(c); return t[0] + SUIT_GLYPH[t[1]]; };
    const oneText = one ? SR.handText(one) : cc ? cc.map(glyphs).join('') : '';
    const oneHtml = cc ? cc.map(c => cardHtml(cardToString(c))).join('') : esc(oneText);
    if (!one && !cc && S.follow !== 'all' && !held.some(g => g.key === S.follow)) {
      // start on the kind of hand whose play turns most on the card
      const short = SR.streetShort({ level: lvl, board: r.board, cards: r.cards, who: '', street: r.street,
        groupOf: (c1, c2) => groupOf(c1, c2, null, 'before'), groupNow: (c1, c2, card) => groupOf(c1, c2, card, 'now'), held });
      S.follow = short.find(l => l.hand)?.hand || held[0]?.key || 'all';
    }
    const pick = cc ? (c1, c2) => (c1 === cc[0] && c2 === cc[1]) || (c1 === cc[1] && c2 === cc[0])
      : one ? (c1, c2) => one.includes(SR.handName(c1, c2)) : pickHand(S.follow, 'before');
    const hg = one || cc ? { words: oneText, label: oneText } : held.find(g => g.key === S.follow);
    const prior = r.prior[actor];
    if (!prior) { body.innerHTML = ''; if (!S.busy && !S.error) loadThen(ensurePrior); return; }
    const kinds = groupsBy(S.by).map(g => ({ g, a: SR.pool(lvl, g.cards, pick) })).filter(k => k.a.w > 0);
    const tight = kinds.length > 6;
    if (!kinds.some(k => k.g.key === S.followKind)) S.followKind = kinds.slice().sort((x, y) => SR.leadShare(y.a.f, lead) - SR.leadShare(x.a.f, lead))[0]?.g.key;
    const cur = kinds.find(k => k.g.key === S.followKind);
    const bets = betActions(lvl);
    const again = prior.some(p => p.kind === 'bet' || p.kind === 'raise');
    // earlier streets
    const first = prior.map(p => {
      let w = 0, x = 0;
      for (const [c1, c2, hw, s] of p.hands) {
        if (pick && !pick(c1, c2, null)) continue;
        w += hw; x += hw * s;
      }
      const share = w ? x / w : 0;
      return `<div class="sr-ph">${STREET_UP[p.street]} · ${boardHtml(p.board)}</div><div class="sr-pbox"><div class="sr-pt"><span>${esc(p.label)}</span><small>${w ? pc(share) : 'none'}</small></div>` +
        `<div class="sr-bar" style="height:12px"><i style="width:${(100 * share).toFixed(1)}%;background:${SR.actionColors([{ kind: p.kind, amount: 1 }])[0]}"></i></div></div>`;
    }).join('');
    const words = lineWords();
    // many rows (ranks): each is one slim line, name, bar and number side by
    // side, and the words that go with the number move up to the heading.
    // Either list sorts by its own order (rank, kind, suit) or by any action;
    // the number on a row is then that action's share.
    const natural = S.by === 'rank' ? 'rank' : S.by === 'suit' ? 'suit' : 'kind of card';
    // the heading whose number stands on the rows is white: the sorted action, or all bets together
    const sortBar = (id, st, actions, cols, words, pot) => `<div class="sr-psort" data-sortfor="${id}">` +
      [['nat', natural], ...actions.map((x, k) => [String(k), SR.sizeLabel(x, pot), cols[k]]).reverse(), ['lead', words]].map(([col, label, c]) =>
        `<button type="button" class="sr-sort${st.col === col ? ' on' : ''}${(st.col === 'nat' ? 'lead' : st.col) === col ? ' shown' : ''}" data-col="${col}" ` +
        `data-tip="Sort this list by ${col === 'nat' ? 'its usual order' : col === 'lead' ? 'all bets together' : 'how often this is played'}. Click again to turn the order round.${col === 'nat' ? '' : ' The number on each row is then this share.'}">` +
        `${c ? `<i style="background:${c}"></i>` : ''}${esc(label)}${st.col === col ? (st.dir < 0 ? ' ▾' : ' ▴') : ''}</button>`).join('') + `</div>`;
    const shown = (st, actions, ld, words, pot, slim) => { const k = /^\d+$/.test(st.col) ? +st.col : -1; return k >= 0 && actions[k] ? { words: slim ? SR.sizeLabel(actions[k], pot) : actions[k].label, val: f => f[k] || 0 } : { words, val: f => SR.leadShare(f, ld) }; };
    const midLead = `${lead.verb}${again && lead.verb === 'bets' ? ' again' : ''}`;
    const ts = S.pathSort.turn, tshow = shown(ts, lvl.actions, lead, midLead, lvl.pot, tight), midWords = tshow.words;
    const follows = r.street === 'turn' && bets.length ? ' data-tip="Click to follow these cards to the river."' : '';
    const mid = SR.sortRows(kinds, ts, k => k.a.f, k => SR.leadShare(k.a.f, lead)).map(({ g, a }) => `<button type="button" class="sr-pbox${tight ? ' sr-prow' : ''}${tight && kinds.some(k => k.g.flush?.length) ? ' fl' : ''}${g.key === S.followKind ? ' on' : ''}" data-kind="${g.key}"${follows}>` +
      (tight ? `<span class="nm">${esc(g.label)} <small>${subHtml(g)}</small></span>${barHtml(a.f, colors, { h: 10 })}<b class="num">${pc(tshow.val(a.f))}</b>`
        : `<div class="sr-pt"><span>${esc(g.label)} <small>${subHtml(g)}</small></span><small>${esc(midWords)} ${pc(tshow.val(a.f))}</small></div>${barHtml(a.f, colors)}`) + `</button>`).join('');
    // the next street
    let last = '', way = null;
    if (r.street === 'turn' && bets.length && cur) {
      if (S.followBet == null || !bets.includes(S.followBet)) S.followBet = mostUsedBet(lvl, cur.g.cards, pick);
      const ways = three() ? SR.callLines(lvl.able || [], actor) : [];
      way = ways.find(w => w.key === S.followWay) || ways[0] || null;
      const rkey = riverKey(cur.g, S.followBet, way), read = r.rivers[rkey];
      // an exact combo needs the sums per combo, which are kept for the visit only
      const perCombo = cc ? comboRivers.get(r.name + '|' + rkey) : null;
      const rv = read?.v === 4 && (!cc || perCombo) ? read : null;
      // the sums to draw: a kind of hand's, the followed hand's cells added up, or one combo's
      let rsums = rv && !rv.none ? (cc ? perCombo[comboKey(...cc)] || null : one ? null : rv.groups?.[S.follow]) : null;
      if (rv && !rv.none && one) {
        for (const name of one) for (const rk in rv.hands?.[name] || {}) {
          const a = rv.hands[name][rk], o = (rsums = rsums || {})[rk] = rsums[rk] || { w: 0, f: a.f.map(() => 0) };
          a.f.forEach((x, k) => { o.f[k] = (o.f[k] * o.w + x * a.w) / (o.w + a.w); });
          o.w += a.w;
        }
      }
      const betSel = select('sr-fbet', bets.map(k => [String(k), lvl.actions[k].label]), String(S.followBet), `The bet to follow to the river.`);
      // "and a call", or with three players who of the others calls
      const whoCalls = !way ? '' : ways.length > 1 ? select('sr-fway', ways.map(w => [w.key, SR.callWords(w, pos)]), way.key,
        `Who of the others calls the bet and sees the river. Each choice is a pot of its own, and its rivers are read separately.`) : esc(SR.callWords(way, pos));
      const andCall = three() ? way && ` and ${whoCalls}` : ' and a call';
      if (three() && !way) {
        last = `<div class="sr-ph">RIVER</div><div class="sr-pbox"><div class="sr-pn">The others are all-in, so nobody bets on the river.</div></div>`;
      } else if (!rv) {
        last = `<div class="sr-ph">RIVER</div><div class="sr-pbox"><div class="sr-pt"><span>After ${betSel}${andCall}</span></div>` +
          `<div class="sr-pn">Reads every river after each of these ${cur.g.cards.length} turn cards (${cur.g.cards.length * 48} spots, well under a minute on most solves).</div>` +
          busyHere('rivers', `<button type="button" class="btn xs" id="sr-rivers" style="margin-top:8px">READ THE RIVERS</button>`) + `</div>`;
      } else if (rv.none || !rsums) {
        last = `<div class="sr-ph">RIVER</div><div class="sr-pbox"><div class="sr-pt"><span>After ${betSel}${andCall}</span></div><div class="sr-pn">${rv.none ? 'No river decision follows this bet (it is all-in, or never called).' : 'These hands do not get to the river this way.'}</div></div>`;
      } else {
        SR.nameAllIn(rv.actions, rv.pot);
        const rcol = SR.actionColors(rv.actions), rlead = SR.leadOf(rv.actions);
        const rs = S.pathSort.river;
        const rgs = SR.sortRows(riverGroups(rsums, S.by), rs, a => a.f, a => SR.leadShare(a.f, rlead)), slim = rgs.length > 6;
        const rshow = shown(rs, rv.actions, rlead, rlead.verb === 'bets' ? 'fires again' : rlead.verb, rv.pot, slim), rwords = rshow.words;
        const boxes = rgs.map(a => slim
          ? `<div class="sr-pbox sr-prow bare"><span class="nm">${esc(a.label)}</span>${barHtml(a.f, rcol, { h: 10 })}<b class="num">${pc(rshow.val(a.f))}</b></div>`
          : `<div class="sr-pbox"><div class="sr-pt"><span>${esc(a.label)}</span><small>${esc(rwords)} ${pc(rshow.val(a.f))}</small></div>${barHtml(a.f, rcol)}</div>`).join('');
        last = `<div class="sr-ph">RIVER · AFTER ${betSel}${ways.length > 1 ? ' ' + whoCalls : ', ' + esc(rv.call.toUpperCase())}${rv.checks > 1 ? ' AND TWO CHECKS' : rv.via ? ` AND A CHECK` : ''}</div>` +
          sortBar('river', rs, rv.actions, rcol, rlead.verb === 'bets' ? 'fires again' : rlead.verb, rv.pot) + boxes +
          `<div class="sr-key" style="margin-top:4px">` + rv.actions.map((x, k) => k).reverse().map(k => `<span><i style="background:${rcol[k]}"></i>${esc(rv.actions[k].label)}</span>`).join('') + `</div>`;
      }
    }
    // The hand picker: the 13 by 13 grid with the hands the player holds here
    // lit, and under it the exact combos of the hand that is picked.
    const handPicker = () => {
      const byHand = new Map();
      for (const card of r.cards) for (const h of lvl.cards[card]?.h || []) {
        if (!(h[SR.H.W] > 0)) continue;
        const name = SR.handName(h[SR.H.C1], h[SR.H.C2]), hi = Math.max(h[SR.H.C1], h[SR.H.C2]), lo = Math.min(h[SR.H.C1], h[SR.H.C2]);
        if (!byHand.has(name)) byHand.set(name, new Map());
        byHand.get(name).set(hi * 64 + lo, [hi, lo]);
      }
      const at = cc ? SR.handName(...cc) : one?.length === 1 ? one[0] : null;
      let grid = '';
      for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) {
        const name = SR.cellName(i, j), has = byHand.has(name);
        grid += `<button type="button" class="sr-hp-cell${has ? ' held' : ''}${name === at ? ' on' : ''}" data-hand="${name}"${has ? '' : ' disabled'}>${name}</button>`;
      }
      const combos = at && byHand.has(at) ? [...byHand.get(at).entries()].sort((x, y) => y[0] - x[0]).map(x => x[1]) : [];
      const chosen = cc ? Math.max(...cc) * 64 + Math.min(...cc) : -1;
      const strip = !at ? `<span class="dim">Click a hand. Then keep all its combos, or pick one.</span>`
        : `<button type="button" class="sr-hp-combo${cc ? '' : ' on'}" data-combo="">all ${combos.length} combo${combos.length === 1 ? '' : 's'} of ${at}</button>` +
          combos.map(([hi, lo]) => `<button type="button" class="sr-hp-combo${hi * 64 + lo === chosen ? ' on' : ''}" data-combo="${cardToString(hi)}${cardToString(lo)}">${cardHtml(cardToString(hi))}${cardHtml(cardToString(lo))}</button>`).join('');
      return `<div class="sr-handpop" id="sr-handpop" role="dialog" aria-label="Pick a hand to follow"><div class="sr-hp-title">Follow one of ${esc(pos(actor))}'s hands</div>` +
        `<div class="sr-hp-grid">${grid}</div><div class="sr-hp-combos">${strip}</div></div>`;
    };
    body.innerHTML = `<div class="sr-ctl"><span>Follow</span>` + select('sr-follow', [['all', 'Every hand'], ...held.map(g => [g.key, g.label]), ...(one || cc ? [[S.follow, `${oneText} (one hand)`]] : [])], S.follow) +
      `<span>or</span><span class="sr-handpick"><button type="button" class="sr-handbtn${one || cc ? ' on' : ''}" id="sr-fhandbtn" aria-haspopup="dialog" aria-expanded="${S.handPop}">${one || cc ? oneHtml : 'one hand'} ▾</button>` +
      (S.handPop ? handPicker() : '') + `</span>` +
      `<span>on cards by</span>` + seg('sr-by', BY_OPTIONS, S.by) +
      `<button type="button" class="info-dot" data-tip-click data-tip="A hand keeps the name it had on the ${beforeName()} all the way, so 55 that makes a set on a 5 still counts with the low pairs.">?</button>` +
      `<span class="dim">How often ${esc(pos(actor))} keeps betting with ${esc(hg ? hg.words : 'the whole range')}${hg && !one && !cc ? ` (as held on the ${beforeName()})` : ''}, street by street.</span></div>` +
      `<div class="sr-path${last ? '' : ' two'}${tight ? ' sr-tightpath' : ''}"><div class="sr-pcol">${first || `<div class="sr-ph">EARLIER</div><div class="sr-pbox"><div class="sr-pn">${esc(pos(actor))} has not acted before this card.</div></div>`}</div><div class="sr-arrow">→</div>` +
      `<div class="sr-pcol"><div class="sr-ph">${r.street.toUpperCase()}${words ? ' · AFTER ' + esc(words.toUpperCase()) : ''}</div>${sortBar('turn', ts, lvl.actions, colors, midLead, lvl.pot)}${mid ||
        `<div class="sr-pbox"><div class="sr-pn">${esc(pos(actor))} does not hold ${esc(hg ? hg.words : 'these hands')} at this point of the hand.</div></div>`}</div>` +
      (last ? `<div class="sr-arrow">→</div><div class="sr-pcol">${last}</div>` : '') + `</div>` + keyHtml(lvl);
    bind('sr-follow', v => { S.follow = v; S.handPop = false; S.followBet = null; render(); });
    body.querySelector('#sr-fhandbtn').addEventListener('click', () => { S.handPop = !S.handPop; render(); });
    // the picker: a hand of the grid follows all its combos and offers them one by one
    body.querySelectorAll('#sr-handpop [data-hand]').forEach(b => b.addEventListener('click', () => { S.follow = 'hand:' + b.dataset.hand; S.followBet = null; render(); }));
    body.querySelectorAll('#sr-handpop [data-combo]').forEach(b => b.addEventListener('click', () => {
      if (b.dataset.combo) S.follow = 'combo:' + b.dataset.combo;
      S.handPop = false; S.followBet = null; render();
    }));
    bind('sr-by', k => { S.by = k; S.followKind = null; S.followBet = null; render(); });
    bind('sr-fbet', v => { S.followBet = +v; render(); });
    bind('sr-fway', v => { S.followWay = v; render(); });
    body.querySelectorAll('[data-kind]').forEach(b => b.addEventListener('click', () => { S.followKind = b.dataset.kind; S.followBet = null; render(); }));
    body.querySelectorAll('.sr-psort .sr-sort').forEach(b => b.addEventListener('click', () => {
      const id = b.parentElement.dataset.sortfor, col = b.dataset.col, was = S.pathSort[id];
      // first click: the usual order as it is, a number biggest first
      S.pathSort[id] = was.col === col ? { col, dir: -was.dir } : { col, dir: col === 'nat' ? 1 : -1 };
      render();
    }));
    body.querySelector('#sr-rivers')?.addEventListener('click', () => loadThen(() => ensureRivers(cur.g, S.followBet, !!cc, way), 'rivers'));
  }

  // ---- Best size: which size on which card, and other sizes to try ----
  function renderSizes(body, lvl) {
    const r = S.rep, colors = colorsOf(lvl), bets = betActions(lvl), who = pos(lvl.actor);
    if (!bets.length) { body.innerHTML = `<p class="rep-empty dim">${esc(who)} has no bet at this decision.</p>`; return; }
    // a row: the name, how often the player bets at all, and those bets split
    // by size; the sizes in numbers are in the tooltip
    const row = (label, cards, pick = null, on = '') => {
      const a = SR.pool(lvl, cards, pick);
      if (!(a.w > 0)) return '';
      const sp = SR.sizeSplit(a.f, lvl.actions, lvl.pot);
      const tip = richTip({ title: label, sub: `${on ? on + ' · ' : ''}${who} bets ${pc(sp.bet)} of the time` + (sp.bet >= 0.005 ? '. Of those bets:' : ''),
        rows: sp.bet >= 0.005 ? sp.sizes.slice().reverse().map(x => [lvl.actions[x.a].label, pc(x.share), colors[x.a]]) : [],
        note: sp.bet < 0.1 ? 'So few bets that the split says little.' : '' });
      return `<tr ${tipAttrs(tip)}><td class="nm">${esc(label)}</td><td class="num">${pc(sp.bet)}</td><td class="bar"><div class="sr-bar" style="height:16px;opacity:${sp.bet < 0.1 ? 0.35 : 1}">` +
        sp.sizes.map(s => `<i style="width:${(100 * s.share).toFixed(1)}%;background:${colors[s.a]}"></i>`).join('') + `</div></td></tr>`;
    };
    const betsHead = `<th class="n" data-tip="How often ${esc(who)} bets at all here, any size. The bar splits those bets by size.">BETS, ANY SIZE</th><th class="l">THOSE BETS BY SIZE</th>`;
    let left = `<table class="sr-map"><tr><th class="l">${r.street.toUpperCase()} CARD</th>${betsHead}</tr>`;
    for (const g of groupsBy('kind')) {
      left += `<tr><th class="kh" colspan="3">${esc(g.label.toUpperCase())}</th></tr>`;
      for (const rk of SR.cardGroups(r.board, g.cards, 'rank')) left += row(rk.label, rk.cards, null, g.label);
    }
    left += '</table>';
    if (!S.sizeGroup || !findGroup(S.sizeGroup)) S.sizeGroup = groupsBy('kind').slice().sort((x, y) =>
      SR.sizeSplit(SR.pool(lvl, y.cards).f, lvl.actions, lvl.pot).bet - SR.sizeSplit(SR.pool(lvl, x.cards).f, lvl.actions, lvl.pot).bet)[0].key;
    const sg = findGroup(S.sizeGroup);
    let right = `<div class="sr-ctl"><span>Which hands pick which size on</span>${select('sr-sizegroup', groupOptions(), S.sizeGroup)}</div>` +
      `<table class="sr-map narrow"><tr><th class="l">HELD ON THE ${beforeName().toUpperCase()}</th>${betsHead}</tr>`;
    for (const hg of heldGroups('before')) right += row(hg.label, sg.cards, pickHand(hg.key, 'before'), `on ${sg.words || sg.label}`);
    right += '</table>';
    // other sizes: the street as a spot of its own, one solve per size
    const player = SR.sweepPlayer(lvl, S.line, r.levels['']?.actions);
    if (!S.sizeCard || !r.cards.includes(S.sizeCard)) S.sizeCard = sg.cards[0];
    const sw = S.sweep;
    let tryBox = `<div class="sr-pbox sr-try"><div class="sr-pt"><span>Try sizes that are not in the solve</span>` +
      `<button type="button" class="info-dot" data-tip-click data-tip="Takes the ${r.street} after one card as a spot of its own: both ranges as they arrive there, the same pot, stack and other sizes. It is solved once per size with ${esc(who)} betting only that size, and the sizes are ranked by ${esc(who)}'s EV. The solves run in the background like a report; the open solve is not touched.">?</button></div>`;
    if (player == null || !r.spot) tryBox += `<div class="sr-pn">Only for the first bet of the street (the first to act, or after one check).</div>`;
    else {
      tryBox += `<div class="sr-ctl" style="margin:0 0 8px"><span>On the</span>` + `<span class="sr-handpick" id="sr-cardpick"><button type="button" class="sr-handbtn on" id="sr-cardbtn" aria-haspopup="dialog" aria-expanded="false">${cardHtml(S.sizeCard)} ▾</button></span>` +
        `<span>sizes, % pot</span><input type="text" id="sr-sizes" value="${esc(sw?.sizesText || '33 50 75 100 125 150 200')}" style="width:170px">` +
        (sw?.running ? `<button type="button" class="btn danger xs" id="sr-sweep-stop">STOP</button>` : `<button type="button" class="btn xs" id="sr-sweep">FIND BEST SIZE</button>`) + `</div>`;
      if (sw?.running) tryBox += `<div class="sr-pn" id="sr-sweep-status">${esc(sw.status || 'starting…')}</div>`;
      else if (sw?.error) tryBox += `<div class="sr-pn sr-error">${esc(sw.error)}</div>`;
      else if (sw?.row) {
        const pts = sw.row.points.slice().sort((x, y) => x.size - y.size), v = sw.row.verdict || {};
        const evOf = p => p.ev?.[player] ?? 0;
        const best = pts.find(p => Math.abs(p.size - v.best) < 0.01) || pts[0];
        const lo = Math.min(...pts.map(evOf)), hi = Math.max(...pts.map(evOf));
        const ties = (v.ties || []).filter(x => Math.abs(x - v.best) > 0.01).map(x => +(+x).toFixed(1) + '%');
        const edge = v.edge && pts.length > 1 ? (best === pts[0] ? 'smallest' : 'biggest') : '';
        tryBox += `<div class="sr-pn"><b>Best: ${+(+v.best).toFixed(1)}% pot</b> on the ${cardHtml(sw.card)} for ${esc(who)}` +
          (ties.length ? ` · just as good within the solves' accuracy: ${ties.join(', ')}` : '') + `</div>` +
          `<table class="sr-map narrow" style="margin-top:6px">` + pts.map(p => `<tr><td class="nm">${+(+p.size).toFixed(1)}%</td>` +
            `<td class="bar"><div class="sr-bar" style="height:12px"><i style="width:${(8 + 92 * (hi > lo ? (evOf(p) - lo) / (hi - lo) : 1)).toFixed(1)}%;background:${p === best ? 'var(--accent)' : '#6a6a6a'}"></i></div></td>` +
            `<td class="word">EV ${evOf(p).toFixed(2)} bb</td><td class="dim">${p === best ? 'best' : bb(evOf(p) - evOf(best)) + ' bb'}</td>` +
            `<td class="dim">bets ${pc(p.bet_freq ?? 0)}</td></tr>`).join('') + `</table>` +
          (edge ? `<div class="sr-pn">The best size is the ${edge} one tried, so the real best may lie beyond it.</div>` : '') +
          `<div class="sr-pn">Saved in the library as <button type="button" class="rep-short-link" id="sr-sweep-open">${cardsHtml(sw.name)}</button></div>`;
      } else tryBox += `<div class="sr-pn">Solves the ${r.street} again once per size and names the best one, with what each size earns. Seconds per size with a graphics card, longer without.</div>`;
    }
    tryBox += `</div>`;
    body.innerHTML = `<div class="sr-ctl"><span>Sizes in this solve</span>` + bets.map(k => `<span class="sr-sizechip"><i style="background:${colors[k]}"></i>${esc(SR.sizeLabel(lvl.actions[k], lvl.pot))}</span>`).join('') +
      `<span class="dim">Which size ${esc(who)} picks on each card, and which hands pick it.</span></div>` +
      `<div class="sr-two"><div>${left}</div><div>${right}${three() ? twoOnly('Trying sizes that are not in the solve') : tryBox}</div></div>`;
    bind('sr-sizegroup', v => { S.sizeGroup = v; S.sizeCard = null; render(); });
    // The card picker opens and picks without drawing the tab again, so sizes
    // being typed beside it are not lost. One row per suit, ace to two.
    const cardPick = body.querySelector('#sr-cardpick');
    cardPick?.addEventListener('click', e => {
      const cell = e.target.closest('.sr-hp-cell[data-card]'), btn = cardPick.querySelector('#sr-cardbtn');
      if (cell) {
        S.sizeCard = cell.dataset.card;
        btn.innerHTML = `${cardHtml(S.sizeCard)} ▾`;
        closeCardPop();
      } else if (e.target.closest('#sr-cardbtn')) {
        if (cardPick.querySelector('#sr-cardpop')) { closeCardPop(); return; }
        const kindOf = new Map(groupsBy('kind').flatMap(g => g.cards.map(c => [c, g.label])));
        let grid = '';
        for (const su of 'shdc') for (let i = 12; i >= 0; i--) {
          const c = RANKS[i] + su, has = r.cards.includes(c);
          grid += has ? `<button type="button" class="sr-hp-cell held${c === S.sizeCard ? ' on' : ''}" data-card="${c}" data-tip="${esc(kindOf.get(c) || '')}">${cardHtml(c)}</button>`
            : `<span class="sr-hp-cell"></span>`;
        }
        btn.insertAdjacentHTML('afterend', `<div class="sr-handpop sr-cardpop" id="sr-cardpop" role="dialog" aria-label="Pick a ${r.street} card">` +
          `<div class="sr-hp-title">${r.street} card</div><div class="sr-hp-grid">${grid}</div></div>`);
        btn.setAttribute('aria-expanded', 'true');
        fitPop(cardPick.querySelector('#sr-cardpop'));
      }
    });
    body.querySelector('#sr-sweep')?.addEventListener('click', () => runSweep(player, body.querySelector('#sr-sizes').value));
    body.querySelector('#sr-sweep-stop')?.addEventListener('click', () => { if (S.sweep.name) api.reportsStop(S.sweep.name).catch(() => {}); });
    body.querySelector('#sr-sweep-open')?.addEventListener('click', () => ctx.openReport?.(S.sweep.name));
  }

  async function runSweep(player, sizesText) {
    const r = S.rep, card = S.sizeCard;
    const { sizes, odd } = typedSizes(sizesText);
    if (!sizes.length) return ctx.toast?.(odd || 'Give at least one size, in % of the pot.', true);
    const seq = S.seq;
    S.sweep = { running: true, status: 'starting…', sizesText, card };
    render();
    try {
      if (!await stillOpen()) throw new Error(GONE);
      const view = await readNode([...r.path, { type: 'card', card }]);
      const spot = SR.streetSpot(r.spot, view);
      const name = await SR.freeName(`Best size ${spot.board} ${pos(player)}, pot ${+spot.starting_pot.toFixed(2)}`, spot, api.reportsGet);
      await api.reportsRun({ name, spot, boards: [spot.board], sweep: { player, sizes, keep_variants: false } });
      if (seq === S.seq && S.sweep) S.sweep.name = name;
      const t0 = Date.now();
      for (;;) {
        await new Promise(res => setTimeout(res, 1500));
        const st = await api.reportsStatus();
        if (!st.running || st.name !== name) {
          if (st.error && st.name === name) throw new Error(st.error);
          break;
        }
        if (seq === S.seq && S.sweep) {
          S.sweep.status = `${st.step || 'starting'} · ${((Date.now() - t0) / 60000).toFixed(1)} min`;
          const s = el.querySelector('#sr-sweep-status');
          if (s) s.textContent = S.sweep.status;
        }
      }
      const out = await api.reportsGet(name);
      if (!out.flops?.length) throw new Error(out.error || 'Stopped before the sizes were solved.');
      if (seq === S.seq) S.sweep = { name, card, sizesText, row: out.flops[0] };
      ctx.refreshReports?.();
    } catch (e) { if (seq === S.seq) S.sweep = { sizesText, card, error: e.message || String(e) }; }
    if (seq === S.seq && S.tab === 'sizes') render();
  }

  // ---- Table: every card, every player ----
  function renderTable(body, lvl) {
    const r = S.rep, a = lvl.actor;
    const mode = evMode(r.spot), realized = hasEqr(lvl);
    if (!realized && S.sort.key.startsWith('eqr')) S.sort = { key: 'card', dir: 1 };
    const rows = r.cards.map(card => {
      const f = SR.pool(lvl, [card]).f, p = lvl.cards[card].p;
      return { card, kind: SR.cardKind(r.board, card), f, p, eqr: p.map((x, i) => eqr(x, lvl, i)) };
    });
    const keyFn = {
      card: x => -(RANKS.indexOf(x.card[0]) * 4 + 'cdhs'.indexOf(x.card[1])), kind: x => SR.CARD_KINDS.findIndex(k => k[0] === x.kind),
    };
    for (const i of everyone()) Object.assign(keyFn, { ['ev' + i]: x => x.p[i].ev, ['eq' + i]: x => x.p[i].eq, ['eqr' + i]: x => x.eqr[i] ?? 0 });
    lvl.actions.forEach((x, k) => { keyFn['a' + k] = y => y.f[k]; });
    // the decision before may have had an action more, and the table was sorted by it
    if (!keyFn[S.sort.key]) S.sort = { key: 'card', dir: 1 };
    rows.sort((x, y) => S.sort.dir * (keyFn[S.sort.key](x) - keyFn[S.sort.key](y)));
    const th = (key, label, tip = '', cls = '') => `<th data-sort="${key}" class="${cls}${S.sort.key === key ? ' on' : ''}"${tip ? ` data-tip="${esc(tip)}"` : ''}>${esc(label)}${S.sort.key === key ? (S.sort.dir > 0 ? ' ▴' : ' ▾') : ''}</th>`;
    const colors = colorsOf(lvl);
    body.innerHTML = `<div class="sr-tablewrap"><table class="sr-table"><tr>${th('card', 'CARD', '', 'l')}${th('kind', 'KIND', '', 'l')}<th class="l">${esc(pos(a))}'S PLAY</th>` +
      lvl.actions.map((x, k) => th('a' + k, x.label.toUpperCase())).join('') +
      everyone().map(i => th('ev' + i, `${pos(i)} ${mode?.label || 'EV'}`, evTip(mode, everyone().length)) + th('eq' + i, 'EQUITY') +
        (realized ? th('eqr' + i, 'EQR', eqrTip(r.spot)) : '')).join('') + `</tr>` +
      rows.map(x => `<tr data-card="${x.card}"><td class="card">${cardHtml(x.card)}</td><td class="l dim">${esc(SR.kindTitle(x.kind))}</td><td class="bar">${barHtml(x.f, colors, { h: 10 })}</td>` +
        x.f.map(v => `<td>${pc(v)}</td>`).join('') +
        everyone().map(i => x.p[i].out ? `<td class="dim" colspan="${realized ? 3 : 2}" style="text-align:center">folded</td>`
          : `<td class="${i === a ? '' : 'dim'}">${x.p[i].ev.toFixed(2)}</td><td class="${i === a ? '' : 'dim'}">${pc(x.p[i].eq)}</td>` +
          (realized ? `<td class="${i === a ? '' : 'dim'}">${x.eqr[i] == null ? '—' : pc(x.eqr[i])}</td>` : '')).join('') + `</tr>`).join('') +
      `</table></div><div class="sr-key"><span>Click a column to sort, a row to open that card in Browse.${realized ? '' : ' ' + noEqr(r.spot)}</span></div>`;
    body.querySelectorAll('th[data-sort]').forEach(h => h.addEventListener('click', () => {
      S.sort = { key: h.dataset.sort, dir: S.sort.key === h.dataset.sort ? -S.sort.dir : (h.dataset.sort === 'card' || h.dataset.sort === 'kind' ? 1 : -1) };
      render();
    }));
    body.querySelectorAll('tr[data-card]').forEach(t => t.addEventListener('click', () => toBrowse(t.dataset.card)));
  }

  // ---- Compare: two kinds of card for one kind of hand, and why ----
  function renderCompare(body, lvl) {
    const r = S.rep, colors = colorsOf(lvl), lead = SR.leadOf(lvl.actions), bets = betActions(lvl), who = pos(lvl.actor);
    const kinds = groupsBy('kind'), held = heldGroups('before');
    if (!findGroup(S.cmpA) || !findGroup(S.cmpB)) {
      const by = kinds.map(g => ({ g, x: SR.leadShare(SR.pool(lvl, g.cards).f, lead) })).sort((x, y) => y.x - x.x);
      S.cmpA = by[0].g.key; S.cmpB = (by.find(k => k.g.key === 'blank' && k.g.key !== S.cmpA) || by[by.length - 1]).g.key;
    }
    if (S.cmpHand == null || (S.cmpHand !== 'all' && !held.some(g => g.key === S.cmpHand))) {
      const short = SR.streetShort({ level: lvl, board: r.board, cards: r.cards, who: '', street: r.street, groupOf: (c1, c2) => groupOf(c1, c2, null, 'before'), groupNow: (c1, c2, card) => groupOf(c1, c2, card, 'now'), held });
      S.cmpHand = short.find(l => l.hand)?.hand || 'all';
    }
    const A = findGroup(S.cmpA), B = findGroup(S.cmpB), pick = pickHand(S.cmpHand, 'before');
    const hg = held.find(g => g.key === S.cmpHand), hand = hg ? hg.words : 'the whole range';
    if (bets.length && (S.target == null || !bets.includes(S.target))) S.target = mostUsedBet(lvl, [...A.cards, ...B.cards], pick);
    const side = (g, w) => {
      const a = SR.pool(lvl, g.cards, pick);
      return `<div class="sr-pbox"><div class="sr-pt"><span>${esc(g.label)} <small>${subHtml(g)}</small></span><small>${esc(hand)}: ${lead.verb} <b>${a.w > 0 ? pc(SR.leadShare(a.f, lead)) : '—'}</b></small></div>` +
        (a.w > 0 ? barHtml(a.f, colors) : '') +
        (w && w.cards ? `<div class="sr-pn" data-tip="What the bet earns over a check, averaged over all of these hands, the ones that check here too. Below zero means betting them all would lose, which is why only some bet.">${esc(SR.sizeLabel(lvl.actions[S.target], lvl.pot))} bet with every one of them, against checking: <b>${bb(w.gain)} bb</b> a hand</div>` : '') + `</div>`;
    };
    let why = '';
    const explain = bets.length > 0 && !three();
    const kept = explain ? r.why[lineKey() + '|' + S.target] : null;
    const need = [...new Set([...A.cards, ...B.cards])];
    const ready = kept && need.every(c => c in kept);
    let wa = null, wb = null;
    if (ready) {
      wa = SR.poolWhy(kept, lvl, A.cards.filter(c => !kept[c].skip), pick);
      wb = SR.poolWhy(kept, lvl, B.cards.filter(c => !kept[c].skip), pick);
      if (!wa.cards || !wb.cards || !(wa.w > 0) || !(wb.w > 0)) {
        const g = !wa.cards || !(wa.w > 0) ? A : B;
        why = `<div class="sr-pn" style="margin-top:14px">${esc(who)} hardly ever makes this bet with ${esc(hand)} on ${esc(g.words)}, so there is nothing to explain there. Pick another bet or another kind of card.</div>`;
      } else {
        const moved = SR.whatMoved(wa, wb, pos(1 - lvl.actor));
        const max = Math.max(1e-9, ...moved.rows.map(x => Math.abs(x.d)), Math.abs(moved.total));
        const drow = (label, d, strong) => `<tr><td class="nm${strong ? ' strong' : ''}">${esc(label)}</td><td class="wide"><div class="sr-diff"><u></u>` +
          `<i style="${d >= 0 ? 'left:50%' : 'right:50%'};width:${(48 * Math.abs(d) / max).toFixed(1)}%;background:${d >= 0 ? '#2fc26e' : '#c24346'}"></i></div></td><td class="word">${bb(d)} bb</td></tr>`;
        why = `<div class="sr-ph accent">WHY HERE AND NOT THERE<span>what the bet earns on ${esc(A.words)}, minus what it earns on ${esc(B.words)}</span></div>` +
          `<table class="sr-map">${moved.rows.map(x => drow(x.label, x.d)).join('')}${drow('All together', moved.total, true)}</table>` +
          `<div class="sr-note">${esc(SR.movedText(moved, { hand, a: A.words, b: B.words, bet: SR.sizeLabel(lvl.actions[S.target], lvl.pot) + ' bet' }))}</div>`;
      }
    } else if (three() && bets.length) {
      why = twoOnly('Why here and not there', inBrowse);
    } else if (explain) {
      why = `<div class="sr-pbox sr-try" style="margin-top:14px"><div class="sr-pt"><span>Why here and not there</span></div>` +
        `<div class="sr-pn">Works out the WHY of this bet on the ${need.length} cards of the two sides and shows only the reasons that change between them.</div>` +
        busyHere('why', `<button type="button" class="btn xs" id="sr-why" style="margin-top:8px">WORK OUT WHY</button>`) + `</div>`;
    }
    body.innerHTML = `<div class="sr-ctl"><span>Compare</span>${select('sr-a', groupOptions(), S.cmpA)}<span>with</span>${select('sr-b', groupOptions(), S.cmpB)}<span>for</span>` +
      select('sr-chand', [['all', 'every hand'], ...held.map(g => [g.key, g.label])], S.cmpHand) +
      (explain ? select('sr-target', targetOptions(lvl), String(S.target)) : '') + `</div>` +
      `<div class="sr-sides">${side(A, wa)}${side(B, wb)}</div>${why}` + keyHtml(lvl);
    bind('sr-a', v => { S.cmpA = v; render(); });
    bind('sr-b', v => { S.cmpB = v; render(); });
    bind('sr-chand', v => { S.cmpHand = v; render(); });
    bind('sr-target', v => { S.target = +v; render(); });
    body.querySelector('#sr-why')?.addEventListener('click', () => loadThen(() => ensureWhy(S.target, need), 'why'));
  }

  return {
    get name() { return S.rep?.name || null; },
    get busy() { return !!S.busy && !S.rep; },
    list: () => metas,
    loaded, build, open, close, remove,
  };
}
