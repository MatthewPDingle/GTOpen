// The two players' position names on a two-player postflop spot (BB, BTN, …).
//
// A spot always has a player who acts first (OOP) and one who acts last (IP).
// When the spot also knows the seats they sit in, the page shows those names
// instead: in Browse's action ribbon, the HANDS OF switch and every sentence
// that names a player. The names come from a Preflop Lab export or are typed
// in SETUP, travel with the spot request (`positions: [first, last]`), and the
// server keeps them with the loaded spot and in its saves. They are labels
// only: no number depends on them.

export const SIDES = ['OOP', 'IP'];

/** Longest name kept (the server caps at the same length). */
export const MAX_NAME = 12;

/** One name as it is kept: no markup characters, trimmed, capped. */
export function cleanName(name) {
  return String(name ?? '').replace(/[<>&"'`]/g, '').trim().slice(0, MAX_NAME).trim();
}

/** `[first to act, last to act]` cleaned, or null when neither is named. */
export function cleanPositions(names) {
  if (!Array.isArray(names)) return null;
  const out = [cleanName(names[0]), cleanName(names[1])];
  return out[0] || out[1] ? out : null;
}

/** What to call player p (0 acts first): the seat name, else OOP / IP. */
export function positionLabel(positions, p) {
  return cleanName(positions?.[p]) || SIDES[p] || `P${p + 1}`;
}

/** The three seats of a three-player spot that names none, first to act first. */
export const THREE_SEATS = ['BB', 'CO', 'BTN'];

/** What the players of a spot request are called, in the order they act: three
 *  names for a three-player spot, `positions` (or null) for two players. */
export function spotSeats(spot) {
  if (!Array.isArray(spot?.ranges)) return spot?.positions || null;
  return THREE_SEATS.map((seat, p) => cleanName(spot.seats?.[p]) || seat);
}

/** The SETUP range tab of player p: "BB · OOP" when named, else "OOP". */
export function tabLabel(positions, p) {
  const name = cleanName(positions?.[p]);
  return name ? `${name} · ${SIDES[p]}` : SIDES[p];
}

/** Both players on the SPOT line: "OOP BB · IP BTN", or "OOP · IP" without names. */
export const sidesText = positions =>
  SIDES.map((side, p) => [side, cleanName(positions?.[p])].filter(Boolean).join(' ')).join(' · ');

export function samePositions(a, b) {
  const x = cleanPositions(a), y = cleanPositions(b);
  return (x?.[0] || '') === (y?.[0] || '') && (x?.[1] || '') === (y?.[1] || '');
}

/** A spot request with the names put in (or taken out when there are none). */
export function withPositions(spot, names) {
  const { positions: _old, ...rest } = spot || {};
  const clean = cleanPositions(names);
  return clean ? { ...rest, positions: clean } : rest;
}
