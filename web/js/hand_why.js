// My Hands: WHY for one of the user's decisions after the flop, in the opened
// hand. The hands worker splits, for the user's own two cards, what one
// action gains over another, as Browse's WHY does for every hand
// (`crates/solver/src/reasons.rs`), and keeps the splits on the decision:
//   d.whys = [ split, ... ]   the user's action against every other choice
//                             the solve has a line for; the louder of the two
//                             is the one explained (`target`), so a fold is
//                             explained by the call it is compared with
//   d.why  = split            the bet (or raise) against the check (or call),
//                             all that was kept before `whys` was
// with split = { base, target, river, closes, gain, parts: [in PARTS' order;
// eight in a check from before a call's split pot was a part], who: [per
// part, [[group, amount], ...]], from: [per part, the hands it comes from,
// see hand_who.js] }, or d.why = { none:
// 'fold' | 'range' | 'quiet' | 'plain' } when there is nothing solved to
// compare (see `whyNote`). This file turns that into the rows and words the
// page shows. Pure: `node tools/test_hand_why.mjs`.

import { GROUPS, PLAYED, popRows, netOf, verbsOf, betType, typeLabel, storyGroup } from './why.js';
import { classify } from './classify.js';
import { cardFromString } from './cards.js';
import { bestAction, counted, mixOf } from './hand_check.js';
import { whoOf } from './hand_who.js';

/** The parts as the server lists them (`PARTS` in reasons.rs). */
export const PARTS = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised', 'split'];

/** A difference under this many bb says nothing (the check's `NOISE_BB`). */
const SAME_BB = 0.05;
/** A bigger difference than this is never "about the same", however big the
 *  gains and costs it is left over from (a raise's run to tens of bb). */
const SAME_MOST = 0.25;

const cap = s => s[0].toUpperCase() + s.slice(1);

/** At most this many comparisons are shown at one decision. */
export const WHYS_SHOWN = 3;

/** A bet or raise is named by its label ("Bet 4.4 (75%)"), any other action
 *  by its kind. */
const sized = a => a?.kind === 'bet' || a?.kind === 'raise';

/**
 * One split of a decision (`w`, by default its `why`), ready to show, or
 * null when there is none. `cards`: the user's two cards (['Qh', 'Qd']).
 *   mine    the user took the action that is explained (else they took the
 *           quieter one it is compared with)
 *   other   the index of the action the user's own is compared with
 *   head    what is compared with what, for the heading
 *   type    the kind of bet or call ("Value bet"), when it earns its keep
 *   kind    the same as betType() gives it ({ main, second }), earning or not
 *   rows    popRows(): a part, its amount in bb, a bar width and the words;
 *           `from`: the other player's hands the row is about (whoOf() in
 *           hand_who.js), null for a hand checked before they were kept
 *   closes  the split is of a call against a fold
 *   net     the explained action minus the other, in bb
 *   foot    how the gains and costs net out, in a sentence
 */
export function decisionWhy(d, cards, w = d?.why) {
  if (!w || !Array.isArray(w.parts) || !d.actions?.[w.target] || !d.actions?.[w.base]) return null;
  const parts = {}, who = {};
  PARTS.forEach((n, k) => { parts[n] = w.parts[k] || 0; who[n] = w.who?.[k] || []; });
  const target = d.actions[w.target], base = d.actions[w.base];
  const verbs = verbsOf(target, base);
  const board = (d.board || []).map(cardFromString);
  const own = cards?.length === 2 ? storyGroup(classify(board, cardFromString(cards[0]), cardFromString(cards[1]))) : null;
  const river = !!w.river, closes = !!w.closes;
  const rows = popRows({ parts, who }, { own, base: verbs.base, river, closes })
    .map(r => ({ ...r, from: whoOf(d, w, PARTS.indexOf(r.part), r.part, { own, closes }) }));
  const { gains, costs, net } = netOf(parts);
  const mine = d.chosen === w.target;
  // close beside what is at stake, and never more than a quarter of a big blind
  const same = Math.abs(net) < Math.max(SAME_BB, Math.min(0.06 * gains, SAME_MOST));
  // what kind of bet or call the action is, whether it earns its keep or not
  const kind = betType(parts, { own, river, closes });
  const type = net > -SAME_BB ? typeLabel(kind, verbs) : '';
  // two bets are told apart by their sizes, anything else by its name
  const both = sized(target) && sized(base);
  const name = mine ? `your ${verbs.act}` : sized(target) ? target.label : cap(verbs.act);
  const against = !mine ? `your ${base.kind || verbs.base}` : both ? base.label : `a ${verbs.base}`;
  const head = `${name} compared with ${against}`;
  const foot = !rows.length ? 'Nothing to gain or lose either way.'
    : same ? `${cap(verbs.doing)} and ${verbs.basing} earn this hand about the same here.`
    : net > 0 ? `The gains are bigger than the costs: ${verbs.doing} earns this hand more.`
    : `The costs are bigger than the gains: ${verbs.basing} earns this hand more.`;
  // kept before the same hand was told apart (see `namesOld`)
  const old = w.parts.length < PARTS.length;
  return { mine, other: mine ? w.base : w.target, verbs, name, against, head, type, kind, rows, gains, costs, net, same, foot, own, old, closes };
}

/** A decision whose WHY was kept before the check told the same hand apart
 *  from better hands of its kind (eight parts, no SAME_HAND in `who`), and
 *  that says of the user's own kind of hand what is most often true of the
 *  same hand only: that it is "behind better ace high" and catches up, or
 *  folds out "better ace high", where AK meets another AK. Checking the
 *  hand's flop again puts the words right (the WHY button under the hand). */
export function namesOld(d, cards) {
  if (!d) return false;
  const splits = Array.isArray(d.whys) ? d.whys : [d.why];
  return splits.some(w => {
    const why = decisionWhy(d, cards, w);
    const kind = GROUPS[why?.own]?.[2];
    return !!kind && why.old && why.rows.some(r => (r.part === 'draw' || r.part === 'bluff') && r.text.includes(`better ${kind}`));
  });
}

/**
 * Every comparison a decision has, ready to show (decisionWhy each), the one
 * that matters most first:
 *   - where the user's action lost chips, the solve's best action against
 *     theirs comes first and says so (`best`: that action's label, and in the
 *     heading), so a call that should have been a fold opens with why the
 *     fold is better;
 *   - then the other choices, the ones the solve takes most with these cards
 *     first; at most WHYS_SHOWN in all.
 * A decision checked before `whys` was kept has its one `why`, or nothing.
 */
export function decisionWhys(d, cards) {
  if (!d) return [];
  if (!Array.isArray(d.whys)) return [decisionWhy(d, cards)].filter(Boolean);
  const all = d.whys.map(w => decisionWhy(d, cards, w)).filter(Boolean);
  const best = counted(d) > 0 ? bestAction(d, PLAYED) : -1;
  // how often the solve takes an action: with these cards, then with the range
  const mix = mixOf(d), often = a => mix?.[a] || 0, range = a => d.freqs?.[a] || 0;
  all.sort((a, b) => (b.other === best) - (a.other === best) || often(b.other) - often(a.other)
    || range(b.other) - range(a.other) || a.other - b.other);
  return all.slice(0, WHYS_SHOWN).map(w => {
    if (w.other !== best) return w;
    const label = d.actions[best].label;
    // "Fold is best: your call compared with a fold", "Raise 9 is best, compared with your call"
    return { ...w, best: label, head: w.mine ? `${label} is best: ${w.head}` : `${w.name} is best, compared with ${w.against}` };
  });
}

/** A decision after the flop with a choice to explain. */
const hasChoice = d => !!d && d.street !== 'pre' && (d.actions || []).length > 1;

/** A decision after the flop that was checked before the check kept WHY for
 *  every choice (no `whys`): the hand's flop has to be solved again to get
 *  them. A fold was not explained at all before that. */
export function lacksWhy(d) {
  return hasChoice(d) && !Array.isArray(d.whys);
}

/** The rules a kept split was made by (`v` on it, `SPLIT_RULES` in hands.rs;
 *  none before 2). Since 2 a better hand's RAISE on the river that the hand
 *  still gains from is a block where the hand folds to it; before, it was
 *  counted as bluff, and a bet that folded to a straight's raise read "folds
 *  out straights" (the user, 2026-12-21: "I don't believe for a second"). */
export const BLUFF_RULES = 2;

/** A river decision that shows a Bluff line made under the older rules: it
 *  may count raises as folds, and only solving the hand's flop again can
 *  tell (the kept split does not say who raised). `cards`: the user's two. */
export function staleBluff(d, cards) {
  if (!hasChoice(d)) return false;
  const old = w => !!w && !!w.river && !w.closes && Array.isArray(w.parts) && !(w.v >= BLUFF_RULES);
  const shows = w => !!decisionWhy(d, cards, w)?.rows.some(r => r.part === 'bluff' && r.amount > 0);
  return (Array.isArray(d.whys) ? d.whys : [d.why]).some(w => old(w) && shows(w));
}

/** The sentence under such a decision. `canFix`: the running server splits
 *  by the new rules, so the WHY button under the hand puts it right. */
export function bluffNote(d, cards, canFix = true) {
  return canFix && staleBluff(d, cards) && !lacksWhy(d)
    ? 'The Bluff line here was worked out before GTOpen 1.56.2 and may count a better hand’s raise as a fold. Press WHY under the hand to work it out again.' : '';
}

/** A sentence for a decision after the flop about the WHY it does not have,
 *  or '' when nothing needs saying. `canWhy`: the running server keeps WHY
 *  for every choice, so the WHY button under the hand can get it for a hand
 *  checked before. */
export function whyNote(d, canWhy = true) {
  if (!hasChoice(d)) return '';
  if (lacksWhy(d)) {
    if (!canWhy) return d.why?.none === 'range' ? RANGE_NOTE : '';
    // the one comparison kept before is shown: say that there is more
    return d.why?.parts ? 'Press WHY under the hand to compare your action with every other choice here.'
      : 'WHY was not kept when this hand was checked. Press WHY under the hand to work it out.';
  }
  if (d.whys.some(w => Array.isArray(w?.parts))) return '';
  return d.why?.none === 'range' ? RANGE_NOTE : '';
}
const RANGE_NOTE = 'WHY: the solve bets its whole range here, so it has no solved check to compare your bet with. OPEN IN BROWSE and press WHY there for this one.';
