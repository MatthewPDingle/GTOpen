// My Hands: WHY for one of the user's decisions after the flop, in the opened
// hand. The hands worker splits what the bet (or raise) gains over the check
// (or call) for the user's own two cards, as Browse's WHY does for every
// hand (`crates/solver/src/reasons.rs`), and keeps it on the decision:
//   d.why = { base, target, river, gain, parts: [8, in PARTS' order],
//             who: [per part, [[group, amount], ...]] }
// or d.why = { none: 'range' | 'quiet' } when there is nothing solved to
// compare (see `whyNote`). This file turns that into the rows and words the
// page shows. Pure: `node tools/test_hand_why.mjs`.

import { GAINS, COSTS, popRows, netOf, verbsOf, betType, typeLabel, storyGroup } from './why.js';
import { classify } from './classify.js';
import { cardFromString } from './cards.js';

/** The parts as the server lists them (`PARTS` in reasons.rs). */
export const PARTS = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised'];

/** A difference under this many bb says nothing (the check's `NOISE_BB`). */
const SAME_BB = 0.05;

const cap = s => s[0].toUpperCase() + s.slice(1);

/**
 * A decision's WHY, ready to show, or null when the decision has none.
 * `cards`: the user's two cards (['Qh', 'Qd']).
 *   mine    the user made the bet or raise that is explained (else they
 *           checked or called, and it is the solve's usual bet or raise)
 *   head    what is compared with what, for the heading
 *   type    the kind of bet ("Value bet"), when the bet earns its keep
 *   rows    popRows(): a part, its amount in bb, a bar width and the words
 *   net     bet minus check, in bb
 *   foot    how the gains and costs net out, in a sentence
 */
export function decisionWhy(d, cards) {
  const w = d?.why;
  if (!w || !Array.isArray(w.parts) || !d.actions?.[w.target] || !d.actions?.[w.base]) return null;
  const parts = {}, who = {};
  PARTS.forEach((n, k) => { parts[n] = w.parts[k] || 0; who[n] = w.who?.[k] || []; });
  for (const n of [...GAINS, ...COSTS]) { parts[n] ??= 0; who[n] ??= []; }
  const target = d.actions[w.target], base = d.actions[w.base];
  const verbs = verbsOf(target, base);
  const board = (d.board || []).map(cardFromString);
  const own = cards?.length === 2 ? storyGroup(classify(board, cardFromString(cards[0]), cardFromString(cards[1]))) : null;
  const river = !!w.river;
  const rows = popRows({ parts, who }, { own, base: verbs.base, river });
  const { gains, costs, net } = netOf(parts);
  const mine = d.chosen === w.target;
  const same = Math.abs(net) < Math.max(SAME_BB, 0.06 * gains);
  const type = net > -SAME_BB ? typeLabel(betType(parts, { own, river }), verbs) : '';
  const head = mine ? `your ${verbs.act} compared with a ${verbs.base}` : `${target.label} compared with your ${verbs.base}`;
  const foot = !rows.length ? 'Nothing to gain or lose either way.'
    : same ? `${cap(verbs.doing)} and ${verbs.basing} earn this hand about the same here.`
    : net > 0 ? `The gains are bigger than the costs: ${verbs.doing} earns this hand more.`
    : `The costs are bigger than the gains: ${verbs.basing} earns this hand more.`;
  return { mine, verbs, head, type, rows, gains, costs, net, same, foot };
}

/** A decision after the flop that could have a WHY and was checked before
 *  the check kept one (no `why` at all): the hand's flop has to be solved
 *  again to get it. */
export function lacksWhy(d) {
  if (!d || d.street === 'pre' || d.why) return false;
  const acts = d.actions || [];
  return acts[d.chosen]?.kind !== 'fold' && acts.some(a => a.kind === 'check' || a.kind === 'call') && acts.some(a => a.kind === 'bet' || a.kind === 'raise');
}

/** A sentence for a decision after the flop that has no WHY, or '' when
 *  nothing needs saying (a fold, a spot with no bet to make, a bet the solve
 *  hardly makes). `canWhy`: the running server keeps WHY, so the WHY button
 *  under the hand can get it for a hand checked before. */
export function whyNote(d, canWhy = true) {
  if (!d || d.street === 'pre' || d.why?.parts) return '';
  if (d.why?.none === 'range') return 'WHY: the solve bets its whole range here, so it has no solved check to compare your bet with. OPEN IN BROWSE and press WHY there for this one.';
  return canWhy && lacksWhy(d) ? 'WHY was not kept when this hand was checked. Press WHY under the hand to work it out.' : '';
}
