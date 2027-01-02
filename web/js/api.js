// Thin API layer.

import { readSeatGame, readSeatLibrary, readSeatScenario, readSeatView } from './seat_names.js';

/** Longest error detail the UI will show. GTOpen's own errors are a sentence
 *  or two and end with what to do, so they are shown whole. Of an HTML error
 *  page only the start of its first line is. */
const MAX_DETAIL = 500;
const MAX_PAGE_DETAIL = 180;

/** Plain text out of an HTML error page. */
function stripMarkup(text) {
  try {
    const doc = new DOMParser().parseFromString(text, 'text/html');
    return doc.body ? (doc.body.textContent || '') : '';
  } catch {
    return text.replace(/<[^>]*>/g, ' ');
  }
}

/** First non-empty line of an error body, whitespace collapsed and clamped. */
function summarize(text) {
  const page = /<[a-z!/]/i.test(text || '');
  const most = page ? MAX_PAGE_DETAIL : MAX_DETAIL;
  const first = (page ? stripMarkup(text) : text || '')
    .split(/\r?\n/)
    .map(line => line.trim())
    .find(Boolean) || '';
  const clean = first.replace(/\s+/g, ' ').trim();
  if (!clean) return '';
  return clean.length > most ? `${clean.slice(0, most - 1).trimEnd()}…` : clean;
}

/** A failed API call: HTTP status (0 = no response) plus a clamped detail. */
export class ApiError extends Error {
  constructor(status, detail, url) {
    super(status ? `${status} — ${detail || 'request failed'}` : (detail || 'server unreachable'));
    this.name = 'ApiError';
    this.detail = detail;
    this.status = status;
    this.url = url;
  }
}

/** Coerce anything thrown into an Error with a presentation-ready message. */
export function normalizeError(e) {
  if (e instanceof Error) return e;
  return new Error(summarize(String(e)) || 'unknown error');
}

async function req(method, url, body, { binary, ...more } = {}) {
  const opts = { method, headers: {}, ...more };
  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  let res;
  try {
    res = await fetch(url, opts);
  } catch {
    throw new ApiError(0, 'server unreachable', url);
  }
  if (!res.ok) {
    const text = await res.text().catch(() => '');
    throw new ApiError(res.status, summarize(text), url);
  }
  try {
    if (binary) return await res.arrayBuffer();
    return await res.json();
  } catch {
    throw new ApiError(res.status, binary ? 'incomplete combo data' : 'invalid JSON response', url);
  }
}

// Never let an old control address the same path in a different game.
function pfEdit(route, expected, body) {
  if (!expected) throw new Error('Refresh the preflop tree before editing locks.');
  return req('POST', `/api/preflop/${route}?expected=${encodeURIComponent(expected)}`, body);
}

/** The request fields for "also keep the earlier play on this line". */
function keepLine(keep) {
  if (keep === 'own') return { lock_path_own: true };
  return { lock_path: !!keep };
}

// The draft in Setup can differ from the loaded spot until a build succeeds.
let players = 2;
let fourSupported = false;
let fourGpuAvailable = false;
export const spotPlayers = () => players;
export const hasFourPlayers = () => fourSupported;
export const hasFourGpu = () => fourGpuAvailable;
export function setSpotPlayers(n) { players = n === 3 || n === 4 ? n : 2; }
export const spotPlayerCount = spot => Array.isArray(spot?.ranges) ? spot.ranges.length : 2;
export const isThreeWay = spot => spotPlayerCount(spot) === 3;
export const isMultiway = spot => spotPlayerCount(spot) > 2;
const postflop = (route, n = players) => (n === 4 ? '/api/mw4/' : n === 3 ? '/api/mw/' : '/api/') + route;

// Early on a four-player flop one decision can take long to price. Going on to
// another one hangs up on it, so the server drops it instead of finishing it first.
let fourAsked = null;
function fourNode(ask) {
  fourAsked?.abort();
  fourAsked = new AbortController();
  return req('POST', postflop('node', 4), ask, { signal: fourAsked.signal });
}

// Three-player spots predate the lock routes. Only those older servers may lack them.
async function readLocks(route, fallback) {
  const n = players;
  try { return await req('GET', postflop(route, n)); }
  catch (e) { if (n === 3 && e?.status === 404) return fallback; throw e; }
}

/** A three-player status from a server older than the merged pages (it used
 *  other field names), read into the names the pages expect. */
function mwStatus(st) {
  if (!st || 'elapsed_secs' in st) return st;
  return {
    ...st,
    elapsed_secs: st.elapsed || 0,
    gpu: st.engine === 'gpu',
    gpu_note: '',
    history: (st.history || []).map(h => Array.isArray(h) ? { iteration: h[0], exploit_pct: h[1] } : h),
    tree: st.tree ? { arena_mb: st.tree.arena_mb_compressed, vram_mb: st.tree.gpu_mb, ...st.tree } : st.tree,
  };
}

/** A request whose reply stays the same: asked once, and again only after it failed. */
function once(ask) {
  let got = null;
  return () => (got ||= ask().catch(e => { got = null; throw e; }));
}

export const api = {
  /** Which kind of spot the server holds right now (asked once, on page load). */
  async detectSpot(level = 48) {
    // Another build may advertise the same level. Check the actual route too.
    const four = level >= 48 ? await req('GET', postflop('status', 4)).catch(() => null) : null;
    fourSupported = !!four?.state || !!four?.tree;
    fourGpuAvailable = !!four?.gpu_available;
    if (four?.tree) setSpotPlayers(4);
    else {
      const three = await req('GET', postflop('status', 3)).catch(() => null);
      setSpotPlayers(three?.tree ? 3 : 2);
    }
    return players;
  },
  estimateFour: cfg => req('POST', postflop('estimate', 4), cfg),
  async buildSpot(cfg) {
    const n = spotPlayerCount(cfg);
    const info = await req('POST', postflop('spot', n), cfg);
    setSpotPlayers(n);
    return info;
  },
  solve: ({ engine, algorithm, ...opts }) => req('POST', postflop('solve'), {
    ...opts,
    ...(players > 2 && engine ? { engine } : {}),
    ...(players > 2 && algorithm ? { algorithm } : {}),
  }),
  stop: () => req('POST', postflop('stop')),
  subgameSolve: opts => req('POST', '/api/subgame/solve', opts),
  /** How far the solve's play from `path` on is from perfect: { pct, hands, state },
   *  `pct` null beside other work. Hanging up ends it. Level 74. */
  subgameLook: (path, signal) => req('POST', '/api/subgame/look', { path }, { signal }),
  subgameStatus: () => req('GET', '/api/subgame/status'),
  subgameStop: () => req('POST', '/api/subgame/stop'),
  subgameUndo: () => req('POST', '/api/subgame/undo'),
  status: () => players === 3 ? req('GET', postflop('status')).then(mwStatus) : req('GET', postflop('status')),
  version: () => req('GET', '/api/version'),
  /** Name the two players of the loaded two-player spot (labels only, no rebuild). */
  setPositions: positions => req('POST', '/api/spot/positions', { positions }),
  // `light`: only the strategy is wanted. A three-player node can then leave
  // out its EVs, which take minutes at the flop of a big solve. `before`: the
  // same decision before the locks comes along as `without_locks`, where there
  // is one ('if_quick': and it does not take long). Level 88.
  node(path, { light = false, before = null } = {}) {
    const ask = { path, ...(before && { also_without_locks: before }) };
    return players === 4 ? fourNode(ask)
      : req('POST', postflop('node'), players === 3 && light ? { ...ask, strategy_only: true } : ask);
  },
  exploit: (path, exploiter) => req('POST', postflop('exploit'), { path, exploiter }),
  /** Why a bet (action `target`) gains over the check, hand by hand; `groups`
   *  labels the other player's hands, with three players every player's. Not for four. */
  why: (path, target, groups) => req('POST', players === 3 ? '/api/mw/why' : '/api/why', { path, target, groups }),
  whyProgress: () => req('GET', players === 3 ? '/api/mw/why/progress' : '/api/why/progress'),
  whyAgainst: (path, target, hands, groups) => req('POST', '/api/why/against', { path, target, hands, groups }),
  /** Solve on from a decision with other sizes, one solve per menu ("33 75"):
   *  { path, solve, menus, by_itself }. By itself only what takes a moment
   *  starts. The solve name identifies the two- or three-player session. */
  resize: ask => req('POST', '/api/resize', ask),
  resizeStatus: () => req('GET', '/api/resize'),
  resizeStop: id => req('POST', '/api/resize/stop', { id }),
  /** A node of one of those solves, in the shape of `node`. */
  resizeNode: (id, row, path) => req('POST', '/api/resize/node', { id, row, path }),
  pfBuild: (cfg, model, expected) => {
    const q = new URLSearchParams();
    if (model) q.set('multiway_model', model);
    if (expected) q.set('expected', expected);
    return req('POST', '/api/preflop/spot' + (q.size ? `?${q}` : ''), cfg);
  },
  pfEstimate: cfg => req('POST', '/api/preflop/estimate', cfg),
  pfSolve: opts => req('POST', '/api/preflop/solve', opts || {}),
  pfStop: expected => expected ? pfEdit('stop', expected) : req('POST', '/api/preflop/stop'),
  pfCapabilities: () => req('GET', '/api/preflop/capabilities'),
  pfLeafNets: () => req('GET', '/api/preflop/leafnets'),
  pfStatus: () => req('GET', '/api/preflop/status'),
  pfSession: () => req('GET', '/api/preflop/session').then(readSeatGame),
  pfNode: path => req('POST', '/api/preflop/node', { path }).then(readSeatView),
  pfLocks: () => req('GET', '/api/preflop/locks'),
  pfLock: (body, expected) => pfEdit('lock', expected, body),
  pfUnlock: (path, expected) => pfEdit('unlock', expected, { path }),
  pfLocksClear: expected => pfEdit('locks/clear', expected),
  pfLockUndo: expected => pfEdit('locks/undo', expected),
  pfLockRedo: expected => pfEdit('locks/redo', expected),
  pfExport: path => req('POST', '/api/preflop/export', { path }),
  pfExport3: path => req('POST', '/api/preflop/export3', { path }),
  // what each action is worth to each hand class (My Hands and Preflop Lab EV)
  pfActionEvs: (path, opts) => req('POST', '/api/preflop/action-evs', opts ? { path, ...opts } : { path }),
  // My Hands: sessions of played hands and the worker that solves their flops
  handsList: () => req('GET', '/api/hands'),
  handsGet: (name, resultsOnly = false) => req('POST', '/api/hands/get', resultsOnly ? { name, results_only: true } : { name }),
  handsSave: (name, doc, fresh = false) => req('POST', '/api/hands/save', { name, doc, fresh }),
  // the user's tag or note on a hand: sent to the end even when the page is being closed
  handsNote: (name, id, change) => req('POST', '/api/hands/note', { name, id, ...change }, { keepalive: true }),
  handsDelete: name => req('POST', '/api/hands/delete', { name }),
  handsRun: (name, jobs, opts = {}) => req('POST', '/api/hands/run', { name, jobs, ...opts }),
  handsStatus: () => req('GET', '/api/hands/status'),
  handsStop: () => req('POST', '/api/hands/stop'),
  // Practice: hands dealt from the open solves, and the rounds played
  practiceRounds: () => req('GET', '/api/practice'),
  practiceKeep: round => req('POST', '/api/practice', { round }),
  // `n`: how many players the solve has that the hand is dealt from (a round on
  // new flops is of two, whatever spot is open)
  practiceDeal: (body, n = 2) => req('POST', postflop('practice/deal', n), body),
  // a hand goes on in the kind of solve it was dealt from
  practiceAct: body => req('POST', postflop('practice/act', body.cards.length), body),
  practiceWhy: ({ hero, cards, ...body }) => req('POST', postflop('practice/why', cards.length), { ...body, cards: cards[hero] }),
  practicePreflop: body => req('POST', '/api/practice/preflop', body),
  /** The two-player flops of the Preflop Lab's game, and rounds with a new flop
   *  every hand: start one, end it, open a hand's flop in Browse (server level 67). */
  practiceLines: () => req('GET', '/api/practice/lines'),
  practiceFlops: spot => req('POST', '/api/practice/flops', { spot }),
  practiceFlopsEnd: round => req('POST', '/api/practice/flops/end', { round }),
  async practiceFlopsOpen(solve) {
    const out = await req('POST', '/api/practice/flops/open', { solve });
    setSpotPlayers(2);
    return out;
  },
  share: () => req('GET', '/api/share'),
  shareSet: body => req('POST', '/api/share', body),
  shareSent: () => req('GET', '/api/share/sent'),
  pfTable: (seats, expected) => req('POST', '/api/preflop/table', { seats, expected }),
  pfGenerate: (seat, stats, name, adaptive_from = 0.25) => req('POST', '/api/preflop/generate', { seat, stats, name, adaptive_from }),
  pfContextualPreview: (version, cfg, seat, context) => req('POST', '/api/preflop/contextual-preview', { version, cfg, seat, context }),
  pfModelEvidence: body => req('POST', '/api/preflop/model-evidence', body),
  // several MB and always the same: one load for the Preflop Lab and Practice
  pfArchetypes: once(() => req('GET', '/api/preflop/archetypes')),
  rangeLab: () => req('GET', '/api/preflop/rangelab').then(readSeatLibrary),
  rangeLabNode: request => req('POST', '/api/preflop/rangelab/node', request).then(readSeatView),
  rangeLabExport: request => req('POST', '/api/preflop/rangelab/export', request),
  pfHero: (seat, expected) => req('POST', '/api/preflop/hero', { seat, expected }),
  pfTrust: (trust, expected) => req('POST', '/api/preflop/trust', { trust, expected }),
  pfProfiles: () => req('GET', '/api/preflop/profiles'),
  pfProfileSave: (name, profile) => req('POST', '/api/preflop/profiles/save', { name, profile }),
  pfProfileGet: name => req('POST', '/api/preflop/profiles/get', { name }),
  pfScenarios: () => req('GET', '/api/preflop/scenarios').then(list => Array.isArray(list) ? list.map(readSeatScenario) : list),
  pfScenarioSave: (name, scenario) => req('POST', '/api/preflop/scenarios/save', { name, scenario }),
  pfScenarioDelete: name => req('POST', '/api/preflop/scenarios/delete', { name }),
  pfSaveGame: (name, expected) => req('POST', '/api/preflop/save', { name, expected }),
  pfLoadGame: (name, expected) => req('POST', '/api/preflop/load', { name, expected }).then(readSeatGame),
  /** The saved games, the newest first. An older server lists the names alone. */
  pfSavedGames: async () => (await req('GET', '/api/preflop/saves')).map(g => (typeof g === 'string' ? { name: g } : g)),
  /** `rev`: of the list, so that a save written over since stays. */
  pfDeleteGame: ({ name, rev }) => req('POST', '/api/preflop/saves/delete', { name, rev }),
  // keep: false = lock this decision only; 'own' = also keep the locked
  // player's earlier decisions on the line as solved; 'all' = all players'
  // (all an older server knows)
  lock: (path, mode, label, keep = false) =>
    req('POST', postflop('lock'), { path, mode, label, ...keepLine(keep) }),
  fit: (path, freqs, label, keep = false) => req('POST', '/api/fit', { path, freqs, label, ...keepLine(keep) }),
  fitCancel: (path = null) => req('POST', '/api/fit/cancel', { path }),
  fits: () => req('GET', '/api/fits'),
  lockHistory: () => readLocks('locks/history', { undo: [], redo: [] }),
  lockUndo: () => req('POST', postflop('locks/undo')),
  lockRedo: () => req('POST', postflop('locks/redo')),
  profileLocks: (player, stats, aggressor, pot_type = null, name = null) =>
    req('POST', postflop('profile_locks'), { player, stats, aggressor, pot_type, name }),
  profileLocksClear: (player = null) =>
    req('DELETE', postflop('profile_locks') + (player != null ? `?player=${player}` : '')),
  trust: trust => req('POST', '/api/trust', { trust }),
  reportsRun: body => req('POST', '/api/reports/run', body),
  // run now, or wait in line while another report runs (server level 14)
  reportsQueue: body => req('POST', '/api/reports/queue', body),
  reportsQueueRemove: id => req('POST', '/api/reports/queue/remove', { id }),
  reportsEstimate: body => req('POST', '/api/reports/estimate', body),
  // what of a run does not fit on the graphics card (server level 57)
  reportsCard: body => req('POST', '/api/reports/card', body),
  reportsStatus: () => req('GET', '/api/reports/status'),
  /** Stops the report of that name, and not one that has begun since. */
  reportsStop: name => req('POST', '/api/reports/stop', { name }),
  reportsList: () => req('GET', '/api/reports'),
  reportsGet: name => req('POST', '/api/reports/get', { name }),
  reportsLines: (name, line) => req('POST', '/api/reports/lines', { name, line }),
  reportsCombos: (name, ids) => req('POST', '/api/reports/combos', { name, ids }, { binary: true }),
  reportsDelete: name => req('POST', '/api/reports/delete', { name }),
  unlock: path => req('POST', postflop('unlock'), { path }),
  locks: () => readLocks('locks', []),
  locksList: () => readLocks('locks/list', { locks: [], profile: [0, 0] }),
  locksClear: () => req('POST', postflop('locks/clear')),
  runouts: path => req('POST', '/api/runouts', { path }),
  /** One hand ("AsKs") on every runout from `path` on (server level 65), in the
   *  solve or as it was `before` the locks. */
  handRunouts: (path, player, hand, before = false) => req('POST', '/api/hand_runouts',
    { path, player, hand, ...(before && { without_locks: true }) }),
  parseRange: text => req('POST', '/api/range/parse', { text }),
  presets: () => req('GET', '/api/presets'),
  save: name => req('POST', postflop('save'), { name }),
  /** Load a saved solve; `n` is how many players it has (from `saves`). */
  async load(name, n = 2) {
    const out = await req('POST', postflop('load', n), { name });
    setSpotPlayers(n);
    return out;
  },
  deleteSave: ({ name, players, rev }) => req('POST', '/api/saves/delete', { name, players, rev }),
  /** Current servers list every format. Older ones list HU and three-way separately. */
  async saves() {
    const files = await req('GET', '/api/saves');
    if (files.length && typeof files[0] !== 'string') return files;
    const three = await req('GET', '/api/mw/saves').catch(() => []);
    return [
      ...files.map(name => ({ name, players: 2 })),
      ...three.map(s => ({ name: s.name, players: 3 })),
    ];
  },
};

let toastTimer = null;
/** A short message at the bottom. It stays for as long as it takes to read. */
export function toast(msg, isError = false) {
  const el = document.getElementById('toast');
  el.textContent = msg;
  el.className = isError ? 'show error' : 'show';
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.className = ''; }, Math.max(isError ? 5000 : 2500, 60 * String(msg).length));
}
