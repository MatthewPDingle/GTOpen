// The user's own tag and note on a hand of My Hands.
//
// Pure: no page, no server (`node tools/test_hand_mark.mjs`). The server keeps
// a session's marks by hand id in a file of their own (`notes` in the reply of
// /api/hands/get), each part only when it is set; a row of the list carries
// its hand's as `mark: { tag, note }`.

/** The tags. Green, yellow and red are left out on purpose: in My Hands those
 *  say how a decision compares with the solve. The colours are in app.css. */
export const TAGS = [['blue', 'Blue'], ['purple', 'Purple'], ['pink', 'Pink'], ['teal', 'Teal'], ['white', 'White']];
/** The longest note, in characters (the server's `NOTE_MAX`). */
export const NOTE_MAX = 2000;

const known = new Set(TAGS.map(([k]) => k));

/** A mark in full, '' for what it does not have (or what the page does not know). */
export function markOf(m) {
  return { tag: known.has(m?.tag) ? m.tag : '', note: typeof m?.note === 'string' && m.note.trim() ? m.note : '' };
}

/** A mark with a change on it: a part the change does not name stays. */
export const changed = (m, change) => markOf({ ...markOf(m), ...change });

/** Is there anything on the hand? */
export const isMarked = m => !!(m?.tag || m?.note);

/** A mark in words, for its tooltip and for screen readers ('' for none). */
export function markWords(m) {
  const label = TAGS.find(([k]) => k === m?.tag)?.[1];
  return [m?.note || '', label ? `Your tag: ${label.toLowerCase()}.` : ''].filter(Boolean).join('\n\n');
}
