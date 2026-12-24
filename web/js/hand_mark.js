// The user's own tag and note on a hand of My Hands.
//
// Pure: no page, no server (`node tools/test_hand_mark.mjs`). A marked hand
// carries `mark: { tag, note }` in its session's document, each part only when
// it is set; a hand with neither has no `mark`.

/** The tags. Green, yellow and red are left out on purpose: in My Hands those
 *  say how a decision compares with the solve. The colours are in app.css. */
export const TAGS = [['blue', 'Blue'], ['purple', 'Purple'], ['pink', 'Pink'], ['teal', 'Teal'], ['white', 'White']];
/** The longest note, in characters. */
export const NOTE_MAX = 2000;

const known = new Set(TAGS.map(([k]) => k));

/** A hand's tag and note, '' for what it does not have. */
export function markOf(hand) {
  const m = hand?.mark;
  return { tag: known.has(m?.tag) ? m.tag : '', note: typeof m?.note === 'string' ? m.note : '' };
}

/** Changes a hand's tag, its note or both; a part not named stays. */
export function setMark(hand, change) {
  const m = { ...markOf(hand), ...change };
  const tag = known.has(m.tag) ? m.tag : '';
  const note = String(m.note ?? '').slice(0, NOTE_MAX);
  if (!tag && !note.trim()) delete hand.mark;
  else hand.mark = { ...(tag ? { tag } : {}), ...(note.trim() ? { note } : {}) };
}

/**
 * Puts changes (`Map` of hand id to `{ tag?, note? }`) on a session's hands.
 * Returns how many of the hands are there: one that another window has
 * deleted is not brought back.
 */
export function applyMarks(doc, changes) {
  let n = 0;
  for (const hand of doc?.hands || []) {
    const change = changes.get(hand.id);
    if (change) { setMark(hand, change); n++; }
  }
  return n;
}
