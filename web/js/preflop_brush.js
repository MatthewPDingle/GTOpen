// The brush of the player-model range editor (Preflop Lab, "The ranges this
// player plays"). A brush is a mix: how often a painted hand calls, raises and
// goes all-in, in whole percent. Whatever is left folds, or checks where
// checking is free. A click or drag gives each hand exactly this mix.
//
// The profile already stores a hand that way (`call`, `raise` and `jam` per
// hand class, fold is the remainder), so the brush changes nothing in the file
// format or the engine.

export const BRUSH_ACTIONS = ['call', 'raise', 'jam'];
/** The order a grid cell draws its bars in, left to right. */
export const DRAW_ORDER = ['raise', 'jam', 'call', 'fold'];

const pct = value => {
  const v = Math.round(Number(value));
  return Number.isFinite(v) ? Math.max(0, Math.min(100, v)) : 0;
};

/** A brush that does one thing every time: "fold", "call", "raise" or "jam". */
export function pureBrush(action) {
  const brush = { call: 0, raise: 0, jam: 0, recent: [] };
  if (BRUSH_ACTIONS.includes(action)) { brush[action] = 100; brush.recent = [action]; }
  return brush;
}

/** Sets one action's share. The number just typed stays: when the three add
 *  up to more than 100, the other two give way, the one changed longest ago
 *  first. Room that is left over is the fold share. */
export function setShare(brush, action, value) {
  if (!BRUSH_ACTIONS.includes(action)) return brush;
  const next = { call: pct(brush.call), raise: pct(brush.raise), jam: pct(brush.jam) };
  next[action] = pct(value);
  const recent = (brush.recent || []).filter(a => a !== action && BRUSH_ACTIONS.includes(a));
  let excess = next.call + next.raise + next.jam - 100;
  const others = BRUSH_ACTIONS.filter(a => a !== action)
    .sort((a, b) => recent.indexOf(a) - recent.indexOf(b));
  for (const other of others) {
    if (excess <= 0) break;
    const cut = Math.min(next[other], excess);
    next[other] -= cut;
    excess -= cut;
  }
  return { ...next, recent: [...recent, action] };
}

/** What the brush paints, as shares of 1. Where checking is free nothing
 *  folds: the remainder checks (it is stored as the call share). */
export function brushParts(brush, freeCheck = false) {
  const raise = pct(brush.raise) / 100, jam = pct(brush.jam) / 100;
  let call = pct(brush.call) / 100;
  const over = raise + jam + call;
  if (over > 1) call = Math.max(0, 1 - raise - jam);
  const rest = Math.max(0, 1 - raise - jam - call);
  return freeCheck ? { raise, jam, call: call + rest, fold: 0 } : { raise, jam, call, fold: rest };
}

/** The brush that repaints a hand as it is now (shares of 1 in, whole percent out). */
export function handBrush(call, raise, jam) {
  const raw = { call: Number(call) || 0, raise: Number(raise) || 0, jam: Number(jam) || 0 };
  const sum = raw.call + raw.raise + raw.jam;
  const scale = sum > 1 ? 1 / sum : 1; // the engine reads an over-full hand the same way
  const next = Object.fromEntries(BRUSH_ACTIONS.map(a => [a, pct(Math.max(0, raw[a]) * scale * 100)]));
  // rounding can leave 101: the biggest share gives the point back
  while (next.call + next.raise + next.jam > 100) {
    const top = BRUSH_ACTIONS.reduce((a, b) => (next[b] > next[a] ? b : a));
    next[top] -= 1;
  }
  // nothing was typed yet: the biggest share is the first to give way
  return { ...next, recent: BRUSH_ACTIONS.filter(a => next[a] > 0).sort((a, b) => next[b] - next[a]) };
}

/** "raise 40% · call 60%": the brush in words, nothing listed at 0. */
export function brushText(brush, freeCheck = false) {
  const parts = brushParts(brush, freeCheck);
  const name = action => (action === 'call' && freeCheck ? 'check' : action);
  return DRAW_ORDER.filter(a => parts[a] > 0.0005)
    .map(a => `${name(a)} ${Math.round(parts[a] * 100)}%`).join(' · ');
}

/** How many of the 1,326 starting hands a class holds. Index = hi*13+lo for
 *  suited, lo*13+hi for offsuit, rank*14 for pairs. */
export function classCombos(index) {
  const a = Math.floor(index / 13), b = index % 13;
  return a === b ? 6 : a > b ? 4 : 12;
}

/** What a whole grid adds up to: the share of all hands dealt that raises,
 *  goes all-in, calls and folds, in percent. */
export function rangeTotals(policy, freeCheck = false) {
  const totals = { raise: 0, jam: 0, call: 0, fold: 0 };
  if (!policy) return totals;
  for (let index = 0; index < 169; index++) {
    let raise = Math.max(0, policy.raise?.[index] || 0);
    let jam = Math.max(0, policy.jam?.[index] || 0);
    let call = Math.max(0, policy.call?.[index] || 0);
    const sum = raise + jam + call;
    if (sum > 1) { raise /= sum; jam /= sum; call /= sum; }
    const rest = Math.max(0, 1 - raise - jam - call);
    const weight = classCombos(index) / 1326 * 100;
    totals.raise += raise * weight;
    totals.jam += jam * weight;
    totals.call += (freeCheck ? call + rest : call) * weight;
    totals.fold += (freeCheck ? 0 : rest) * weight;
  }
  return totals;
}

/** A copy of a whole chart: every hand's call, raise and all-in share. An
 *  over-full hand is scaled to 1, as the engine reads it. Null without a chart. */
export function copyChart(policy) {
  if (!policy) return null;
  const chart = { call: [], raise: [], jam: [] };
  for (let index = 0; index < 169; index++) {
    const raw = BRUSH_ACTIONS.map(a => Math.max(0, Number(policy[a]?.[index]) || 0));
    const sum = raw[0] + raw[1] + raw[2];
    BRUSH_ACTIONS.forEach((a, k) => chart[a].push(sum > 1 ? raw[k] / sum : raw[k]));
  }
  return chart;
}

/** A copied chart as another grid stores it. Where checking is free nothing
 *  folds: what does not raise or go all-in checks (stored as the call share). */
export function pasteChart(chart, freeCheck = false) {
  const out = copyChart(chart);
  if (out && freeCheck) {
    for (let index = 0; index < 169; index++) out.call[index] = Math.max(0, 1 - out.raise[index] - out.jam[index]);
  }
  return out;
}

/** The engine moves a model's answer to a raise with the size of the raise
 *  (`response.usual_prices`, by situation). Hands changed by hand are kept out
 *  of that: they do what was painted against every size. */
export function holdHands(response, situation, hands) {
  if (!response?.usual_prices?.[situation]) return;
  const held = new Set([...(response.painted_hands?.[situation] || []), ...hands]);
  setHeldHands(response, situation, [...held].sort((a, b) => a - b));
}
/** The hands held in one situation become `hands`, or none (undo). */
export function setHeldHands(response, situation, hands) {
  if (!response || !situation) return;
  const { [situation]: _, ...rest } = response.painted_hands || {};
  if (hands?.length) rest[situation] = hands;
  if (Object.keys(rest).length) response.painted_hands = rest;
  else delete response.painted_hands;
}

// ----- the mouse wheel on a hand, and the row of recent mixes -----

const PARTS = ['raise', 'jam', 'call', 'fold'];

/** A hand as shares of 1 that add up to 1: raise, jam, call and fold. An
 *  over-full hand is scaled to 1; where checking is free nothing folds. */
function handParts(hand, freeCheck) {
  let raise = Math.max(0, Number(hand?.raise) || 0);
  let jam = Math.max(0, Number(hand?.jam) || 0);
  let call = Math.max(0, Number(hand?.call) || 0);
  const sum = raise + jam + call;
  if (sum > 1) { raise /= sum; jam /= sum; call /= sum; }
  const rest = Math.max(0, 1 - raise - jam - call);
  return freeCheck ? { raise, jam, call: call + rest, fold: 0 } : { raise, jam, call, fold: rest };
}

/** The two actions the wheel moves share between on `hand`: `main` is the
 *  brush's biggest action (wheel up gives the hand more of it), `other` is the
 *  brush's second action. A brush that does one thing trades with whatever
 *  else the hand does most: a hand that raises or calls trades those two, a
 *  hand that raises or folds trades with folding (the choice when the hand
 *  does nothing else; checking, where that is free). */
export function wheelActions(brush, freeCheck = false, hand = null) {
  const parts = brushParts(brush, freeCheck);
  const order = PARTS.filter(a => parts[a] > 0.0005).sort((a, b) => parts[b] - parts[a]);
  const main = order[0] || (freeCheck ? 'call' : 'fold');
  if (order[1]) return { main, other: order[1] };
  const mine = handParts(hand, freeCheck);
  const rest = freeCheck ? 'call' : 'fold';
  const others = [rest, ...PARTS].filter((a, k, all) => a !== main && !(freeCheck && a === 'fold') && all.indexOf(a) === k);
  return { main, other: others.reduce((a, b) => (mine[b] > mine[a] + 1e-9 ? b : a)) };
}

/** One step of the wheel on a hand. Up (`direction` > 0) gives the hand more
 *  of the brush's main action, down gives it less, and the share comes from or
 *  goes to the brush's other action. The main action lands on a whole step
 *  (10%, 20% ...), so an odd share such as 37% becomes 40% or 30%. When the
 *  other action has nothing left to give, folding gives first, then the rest.
 *  Returns the hand as the profile stores it: call, raise and jam shares of 1. */
export function nudgeHand(hand, brush, direction, freeCheck = false, step = 0.1) {
  const parts = handParts(hand, freeCheck);
  const { main, other } = wheelActions(brush, freeCheck, hand);
  const units = parts[main] / step;
  const near = Math.round(units);
  const onStep = Math.abs(units - near) < 1e-6;
  const target = Math.max(0, Math.min(1, (direction > 0
    ? (onStep ? near + 1 : Math.ceil(units))
    : (onStep ? near - 1 : Math.floor(units))) * step));
  let move = target - parts[main];
  if (move > 0) {
    for (const from of [other, ...['fold', 'call', 'raise', 'jam'].filter(a => a !== main && a !== other)]) {
      const take = Math.min(move, parts[from]);
      parts[from] -= take;
      parts[main] += take;
      move -= take;
      if (move <= 1e-9) break;
    }
  } else if (move < 0) {
    parts[main] += move;
    parts[other] -= move;
  }
  const tidy = v => Math.round(Math.max(0, Math.min(1, v)) * 1e4) / 1e4;
  const out = { call: tidy(parts.call), raise: tidy(parts.raise), jam: tidy(parts.jam) };
  if (freeCheck) out.call = tidy(1 - out.raise - out.jam);
  return out;
}

/** A brush that mixes: more than one of call, raise, jam and fold. The plain
 *  brushes are a click on a name already, so only these are kept as recent. */
export function isMixedBrush(brush) {
  const parts = brushParts(brush);
  return PARTS.filter(a => parts[a] > 0.0005).length > 1;
}

const sameMix = (a, b) => BRUSH_ACTIONS.every(k => pct(a?.[k]) === pct(b?.[k]));

/** The recent mixes with `brush` added in front: each mix once, at most `max`,
 *  the oldest drops out. A brush that does one thing leaves the list as it is. */
export function rememberMix(recent, brush, max = 8) {
  const list = Array.isArray(recent) ? recent.filter(m => m && isMixedBrush(m)) : [];
  if (!brush || !isMixedBrush(brush)) return list.slice(0, max);
  const mix = { call: pct(brush.call), raise: pct(brush.raise), jam: pct(brush.jam) };
  // a mix already in the row keeps its place, so the swatches do not jump about
  if (list.some(m => sameMix(m, mix))) return list.slice(0, max);
  return [mix, ...list].slice(0, max);
}

/** The brush a recent mix gives back when it is clicked. */
export function mixBrush(mix) {
  return handBrush(pct(mix?.call) / 100, pct(mix?.raise) / 100, pct(mix?.jam) / 100);
}

export { sameMix };
