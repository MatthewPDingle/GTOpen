// The lists of saved solves (SETUP) and saved games (Preflop Lab): what a line
// says of a file, and the words around deleting one. An older server tells the
// names alone, and so do the lines then.

import { shortDay } from './hand_trend.js';

/** The server level that deletes saves. */
export const DELETE_SAVES_LEVEL = 92;

/** '40 kB', '3.2 MB', '412 MB', '1.4 GB'. 1 MB is a million bytes. */
export function sizeText(bytes) {
  if (!Number.isFinite(bytes)) return '';
  if (bytes < 999.5e3) return `${Math.ceil(bytes / 1e3)} kB`;
  if (bytes < 9.95e6) return `${(bytes / 1e6).toFixed(1)} MB`;
  if (bytes < 999.5e6) return `${Math.round(bytes / 1e6)} MB`;
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

/** Unix seconds as '28 Dec' on the user's own clock, with the year when it is another one than now. */
export function savedDay(seconds, now = new Date()) {
  if (!(seconds > 0)) return '';
  const at = new Date(seconds * 1000);
  return shortDay(at.toLocaleString('sv'), at.getFullYear() !== now.getFullYear()); // (Swedes write 2026-12-28 00:01)
}

/** What is known of a save beside its name: '3 players · 412 MB · 28 Dec'. */
export const saveFacts = ({ players, bytes, saved }, now) =>
  [players > 2 ? `${players} players` : '', sizeText(bytes), savedDay(saved, now)].filter(Boolean).join(' · ');

/** Its line in the list. */
export const saveLine = (save, now) => [save.name, saveFacts(save, now)].filter(Boolean).join(' · ');

/** What the page asks first. `what`: 'solve' or 'game'; `open`: the one that is open is this very save. */
export const deleteQuestion = (save, what, open = false) =>
  `Delete “${save.name}”?\n${saveFacts(save)}\n\nPermanently deletes the saved ${what}.` +
  (open ? ' It is open now: it stays open, but is not saved any more.' : '');

export const deletedText = (name, freed) => `Deleted “${name}” · ${sizeText(freed)} freed`;
