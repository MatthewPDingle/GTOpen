// Thin API layer.

import { readSeatGame, readSeatLibrary, readSeatScenario, readSeatView } from './seat_names.js';

/** Longest error detail the UI will show — the first line of an error body,
 *  clamped, never a whole HTML response. */
const MAX_DETAIL = 180;

/** Plain text out of a body that may be an HTML error page. */
function stripMarkup(text) {
  if (!text) return '';
  if (!/<[a-z!/]/i.test(text)) return text;
  try {
    const doc = new DOMParser().parseFromString(text, 'text/html');
    return doc.body ? (doc.body.textContent || '') : '';
  } catch {
    return text.replace(/<[^>]*>/g, ' ');
  }
}

/** First non-empty line of an error body, whitespace collapsed and clamped. */
function summarize(text) {
  const first = stripMarkup(text)
    .split(/\r?\n/)
    .map(line => line.trim())
    .find(Boolean) || '';
  const clean = first.replace(/\s+/g, ' ').trim();
  if (!clean) return '';
  return clean.length > MAX_DETAIL ? `${clean.slice(0, MAX_DETAIL - 1).trimEnd()}…` : clean;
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

async function req(method, url, body, more = {}) {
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
    return await res.json();
  } catch {
    throw new ApiError(res.status, 'invalid JSON response', url);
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

// One postflop spot is loaded at a time: a heads-up one (/api/*) or a
// three-player one (/api/mw/*). The Setup/Solve Postflop and Browse Postflop pages call the
// same functions for both; this is the number of players of the loaded spot.
let players = 2;
export const spotPlayers = () => players;
export function setSpotPlayers(n) { players = n === 3 ? 3 : 2; }
const mw = () => players === 3;
/** A spot request for three players carries `ranges`, a heads-up one
 *  `range_oop` / `range_ip`. */
export const isThreeWay = spot => Array.isArray(spot?.ranges);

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

export const api = {
  /** Which kind of spot the server holds right now (asked once, on page load). */
  async detectSpot() {
    try {
      const st = await req('GET', '/api/mw/status');
      setSpotPlayers(st?.tree ? 3 : 2);
    } catch { setSpotPlayers(2); }
    return players;
  },
  async buildSpot(cfg) {
    const three = isThreeWay(cfg);
    const info = await req('POST', three ? '/api/mw/spot' : '/api/spot', cfg);
    setSpotPlayers(three ? 3 : 2);
    return info;
  },
  // engine and algorithm are choices of the three-player solve only
  solve: ({ engine, algorithm, ...opts }) => mw()
    ? req('POST', '/api/mw/solve', { ...opts, ...(engine ? { engine } : {}), ...(algorithm ? { algorithm } : {}) })
    : req('POST', '/api/solve', opts),
  stop: () => req('POST', mw() ? '/api/mw/stop' : '/api/stop'),
  status: () => mw() ? req('GET', '/api/mw/status').then(mwStatus) : req('GET', '/api/status'),
  version: () => req('GET', '/api/version'),
  /** Name the two players of the loaded two-player spot (labels only, no rebuild). */
  setPositions: positions => req('POST', '/api/spot/positions', { positions }),
  node: path => req('POST', mw() ? '/api/mw/node' : '/api/node', { path }),
  exploit: (path, exploiter) => req('POST', mw() ? '/api/mw/exploit' : '/api/exploit', { path, exploiter }),
  /** Why a bet (action `target`) gains over the check, hand by hand; `groups`
   *  labels the other player's hands. Two-player spots only. */
  why: (path, target, groups) => req('POST', '/api/why', { path, target, groups }),
  whyProgress: () => req('GET', '/api/why/progress'),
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
  // what each action is worth to each hand class (My Hands)
  pfActionEvs: path => req('POST', '/api/preflop/action-evs', { path }),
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
  practiceDeal: body => req('POST', '/api/practice/deal', body),
  practiceAct: body => req('POST', '/api/practice/act', body),
  practiceWhy: body => req('POST', '/api/practice/why', body),
  practicePreflop: body => req('POST', '/api/practice/preflop', body),
  share: () => req('GET', '/api/share'),
  shareSet: body => req('POST', '/api/share', body),
  shareSent: () => req('GET', '/api/share/sent'),
  pfTable: (seats, expected) => req('POST', '/api/preflop/table', { seats, expected }),
  pfGenerate: (seat, stats, name, adaptive_from = 0.25) => req('POST', '/api/preflop/generate', { seat, stats, name, adaptive_from }),
  pfContextualPreview: (version, cfg, seat, context) => req('POST', '/api/preflop/contextual-preview', { version, cfg, seat, context }),
  pfModelEvidence: body => req('POST', '/api/preflop/model-evidence', body),
  pfArchetypes: () => req('GET', '/api/preflop/archetypes'),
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
  pfSavedGames: () => req('GET', '/api/preflop/saves'),
  // keep: false = lock this decision only; 'own' = also keep the locked
  // player's earlier decisions on the line as solved; 'all' = all players'
  // (all an older server knows)
  lock: (path, mode, label, keep = false) =>
    req('POST', mw() ? '/api/mw/lock' : '/api/lock', { path, mode, label, ...keepLine(keep) }),
  fit: (path, freqs, label, keep = false) => req('POST', '/api/fit', { path, freqs, label, ...keepLine(keep) }),
  fitCancel: (path = null) => req('POST', '/api/fit/cancel', { path }),
  fits: () => req('GET', '/api/fits'),
  lockHistory: () => mw()
    ? req('GET', '/api/mw/locks/history').catch(e => { if (e?.status === 404) return { undo: [], redo: [] }; throw e; })
    : req('GET', '/api/locks/history'),
  lockUndo: () => req('POST', mw() ? '/api/mw/locks/undo' : '/api/locks/undo'),
  lockRedo: () => req('POST', mw() ? '/api/mw/locks/redo' : '/api/locks/redo'),
  profileLocks: (player, stats, aggressor, pot_type = null, name = null) =>
    req('POST', '/api/profile_locks', { player, stats, aggressor, pot_type, name }),
  profileLocksClear: () => req('DELETE', '/api/profile_locks'),
  trust: trust => req('POST', '/api/trust', { trust }),
  reportsRun: body => req('POST', '/api/reports/run', body),
  // run now, or wait in line while another report runs (server level 14)
  reportsQueue: body => req('POST', '/api/reports/queue', body),
  reportsQueueRemove: id => req('POST', '/api/reports/queue/remove', { id }),
  reportsEstimate: body => req('POST', '/api/reports/estimate', body),
  reportsStatus: () => req('GET', '/api/reports/status'),
  /** Stops the report of that name, and not one that has begun since. */
  reportsStop: name => req('POST', '/api/reports/stop', { name }),
  reportsList: () => req('GET', '/api/reports'),
  reportsGet: name => req('POST', '/api/reports/get', { name }),
  reportsLines: (name, line) => req('POST', '/api/reports/lines', { name, line }),
  reportsDelete: name => req('POST', '/api/reports/delete', { name }),
  unlock: path => req('POST', mw() ? '/api/mw/unlock' : '/api/unlock', { path }),
  locks: () => mw()
    ? req('GET', '/api/mw/locks').catch(e => { if (e?.status === 404) return []; throw e; })
    : req('GET', '/api/locks'),
  locksList: () => mw()
    ? req('GET', '/api/mw/locks/list').catch(e => { if (e?.status === 404) return { locks: [], profile: [0, 0] }; throw e; })
    : req('GET', '/api/locks/list'),
  locksClear: () => req('POST', mw() ? '/api/mw/locks/clear' : '/api/locks/clear'),
  runouts: path => req('POST', '/api/runouts', { path }),
  parseRange: text => req('POST', '/api/range/parse', { text }),
  presets: () => req('GET', '/api/presets'),
  save: name => req('POST', mw() ? '/api/mw/save' : '/api/save', { name }),
  /** Load a saved solve; `n` is how many players it has (from `saves`). */
  async load(name, n = 2) {
    const out = await req('POST', n === 3 ? '/api/mw/load' : '/api/load', { name });
    setSpotPlayers(n);
    return out;
  },
  /** Every saved solve, both kinds: [{ name, players }]. */
  async saves() {
    const [two, three] = await Promise.all([
      req('GET', '/api/saves'),
      req('GET', '/api/mw/saves').catch(() => []),
    ]);
    return [
      ...two.map(name => ({ name, players: 2 })),
      ...three.map(s => ({ name: s.name, players: 3 })),
    ];
  },
};

let toastTimer = null;
export function toast(msg, isError = false) {
  const el = document.getElementById('toast');
  el.textContent = msg;
  el.className = isError ? 'show error' : 'show';
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.className = ''; }, isError ? 5000 : 2500);
}
