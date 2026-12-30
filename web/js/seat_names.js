// Seat names at a table, first to act before the flop first.
//
// The seat just before the hijack is the lojack (LJ). Up to version 1.14.3
// that seat was "MP" at 7 and 8 players, and games, saves and scenarios made
// then still say so. The page speaks the names below; a name from an older
// game is read as today's on the way in (`readSeatView`, `readSeatGame`,
// `readSeatRows`), so nothing saved has to change. Nine players already had
// an LJ: MP there is the seat before it and keeps its name.
//
// A seat's name is also how the page tells seats apart, so the mark on a
// straddling seat ("UTG (str)", "BTN (str)") is put on only where a name is shown
// (`straddleLabel`), never into the names themselves.

import { noBlinds } from './preflop_blinds.js';

const OLD = 'MP', NOW = 'LJ', AFTER = 'HJ';

/** The seats of a table. Without blinds (`blinds` false: everyone antes) the
 *  button is the last of them, and the others are named by their distance to it. */
export function positionsFor(nPlayers, blinds = true) {
  if (!blinds) {
    const before = ['UTG', 'UTG1', 'UTG2', 'UTG3', 'MP', 'LJ', 'HJ', 'CO', 'BTN'];
    return nPlayers > 7 ? [...before.slice(0, nPlayers - 5), ...before.slice(4)] : positionsFor(nPlayers + 2).slice(0, -2);
  }
  const NAMED = {
    2: ['SB', 'BB'], // HU: SB is the button, acts first pre
    3: ['BTN', 'SB', 'BB'],
    6: ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
    7: ['UTG', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
    8: ['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
    9: ['UTG', 'UTG1', 'MP', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'],
  };
  if (NAMED[nPlayers]) return NAMED[nPlayers];
  const all = ['UTG', 'UTG1', 'MP', 'LJ', 'HJ', 'CO', 'BTN'];
  return [...all.slice(7 - (nPlayers - 2)), 'SB', 'BB'];
}

/** True for a whole table's seat list that still calls the lojack MP. */
export const hasOldSeatName = table =>
  Array.isArray(table) && table.some((p, i) => p === OLD && table[i + 1] === AFTER);

/** A whole table's seat list in today's names. Only a full table can tell:
 *  among the few seats that reach a flop, MP beside HJ may be nine-handed. */
export const seatNames = table => hasOldSeatName(table) ? table.map(p => p === OLD ? NOW : p) : table;

/** One seat's name at a table whose list is already in today's names. */
export const seatNameAt = (table, name) =>
  name === OLD && Array.isArray(table) && !table.includes(OLD) && table.includes(NOW) ? NOW : name;

/**
 * A node view (`/api/preflop/node`, the pre-solved charts' node) in today's
 * names: its seat list, who acts, each step of the line, the side pots and
 * the sentences that name a seat. Views of other tables come back untouched.
 */
export function readSeatView(view) {
  if (!view || !hasOldSeatName(view.positions)) return view;
  const word = new RegExp(`\\b${OLD}\\b`, 'g');
  const read = value =>
    typeof value === 'string' ? value.replace(word, NOW)
    // strategies and ranges are long lists of numbers: nothing to read there
    : Array.isArray(value) ? (typeof value[0] === 'number' ? value : value.map(read))
    : value && typeof value === 'object' ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, read(v)]))
    : value;
  return read(view);
}

/** A loaded game or the running session (`{config, …}`) in today's names. */
export function readSeatGame(game) {
  const table = game?.config?.positions;
  return hasOldSeatName(table) ? { ...game, config: { ...game.config, positions: seatNames(table) } } : game;
}

/** The pre-solved charts' list of games, each game's seats in today's names. */
export function readSeatLibrary(summary) {
  if (!Array.isArray(summary?.games)) return summary;
  return { ...summary, games: summary.games.map(g => hasOldSeatName(g.positions) ? { ...g, positions: seatNames(g.positions) } : g) };
}

/**
 * Settings kept by seat name (a scenario's sizes by seat and stacks by seat)
 * for a table of `nPlayers`: what was typed for MP belongs to LJ when the
 * table has no MP now. The order of the seats is kept.
 */
export function readSeatRows(rows, nPlayers, blinds = true) {
  const table = positionsFor(nPlayers, blinds);
  if (!rows || typeof rows !== 'object' || !(OLD in rows) || NOW in rows || seatNameAt(table, OLD) !== NOW) return rows;
  return Object.fromEntries(Object.entries(rows).map(([seat, value]) => [seat === OLD ? NOW : seat, value]));
}

/** A saved scenario with its by-seat settings under today's names. */
export function readSeatScenario(scenario) {
  if (!scenario || typeof scenario !== 'object') return scenario;
  const out = { ...scenario };
  for (const key of ['positionSizes', 'seatStacks', 'seatBounties']) {
    if (out[key]) out[key] = readSeatRows(out[key], +out.players, !noBlinds(out));
  }
  return out;
}

/** How the page shows a seat: a straddler reads "UTG (str)". `straddler`
 *  is one seat's name or the list of every straddling seat's name. */
export const straddleLabel = (name, straddler) =>
  name && (Array.isArray(straddler) ? straddler.includes(name) : name === straddler) ? `${name} (str)` : name;
