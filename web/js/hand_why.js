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
// with split = { v: the rules it was made by (RULES), base, target, river,
// closes, gain, parts: [in PARTS' order; the last ones missing in an older
// check], who: [per part, [[group, amount], ...]], how: [per part, its amount
// by how the pot ends, see HOW in why.js], from: [per part, the hands it
// comes from, see hand_who.js] }, or d.why = { none:
// 'fold' | 'range' | 'quiet' | 'plain' } when there is nothing solved to
// compare (see `whyNote`).
// On a flop that three players saw a split goes by what the two others do, as
// in Browse (why_three.js): { base, target, groups, hands: [the user's] }, and
// d.why is null. Such a decision has `players`, and no d.why at all when it was
// checked before WHY was kept for it (THREE_WHY_LEVEL in hand_panel.js).
// This file turns that into the rows and words the page shows. Pure:
// `node tools/test_hand_why.mjs`, three players: `tools/test_hand_three.mjs`.

import { GROUPS, PLAYED, POT_PARTS, popRows, netOf, verbsOf, betType, typeLabel, sideShares, factsText, storyGroup, listOf } from './why.js';
import { readSplit, splitStory } from './why_three.js';
import { classify } from './classify.js';
import { cardFromString } from './cards.js';
import { bestAction, counted, mixOf } from './hand_check.js';
import { whoOf } from './hand_who.js';

/** The parts as the server lists them (`PARTS` in reasons.rs). */
export const PARTS = ['value', 'denial', 'bluff', 'draw', 'lost', 'pays', 'bloat', 'raised', 'split', 'later', 'block'];
/** Where the numbers behind a row of a split are in the server's lists: a
 *  raise against a fold has its folds in one row ('pot'). */
export const partIndexes = part => (part === 'pot' ? POT_PARTS : [part]).map(n => PARTS.indexOf(n));

/** The rules the running server splits by (`v` on a kept split, `SPLIT_RULES`
 *  in hands.rs). Since 3 a kind of the other player's hands is ahead or
 *  behind by the board as it lies, its gain or cost is named by how it comes
 *  about, and each goes to one line whole. Before, "Improves" and "Block"
 *  were any gain from a better hand that stayed in: a bet with A4 on T55
 *  read "called by quads, with a bigger pot for when it improves" (Matt,
 *  2026-12-23: "no matter how the board runs out"). */
export const RULES = 3;

/** A difference under this many bb says nothing (the check's `NOISE_BB`). */
const SAME_BB = 0.05;
/** A bigger difference than this is never "about the same", however big the
 *  gains and costs it is left over from (a raise's run to tens of bb). */
const SAME_MOST = 0.25;
/** Up to this share of the pot a difference that the solve plays against is
 *  no difference (it stops at a fraction of a percent of the pot). */
const OFF_POT = 0.02;

const cap = s => s[0].toUpperCase() + s.slice(1);

/** At most this many comparisons are shown at one decision. */
export const WHYS_SHOWN = 3;

/** A bet or raise is named by its label ("Bet 4.4 (75%)"), any other action
 *  by its kind. */
const sized = a => a?.kind === 'bet' || a?.kind === 'raise';

/**
 * The two actions a split `w` compares, in words, and which of them earns
 * more. `net`: the explained one less the other, `gains`: what it gains in
 * all, in bb.
 *   mine    the user took the action that is explained (else they took the
 *           quieter one it is compared with)
 *   other   the index of the action the user's own is compared with
 *   head    what is compared with what, for the heading
 *   verdict which of the two earns more; `same`: neither, to speak of
 */
function compared(d, w, { gains, net }) {
  const target = d.actions[w.target], base = d.actions[w.base];
  const verbs = verbsOf(target, base), mine = d.chosen === w.target;
  // close beside what is at stake, and never more than a quarter of a big blind
  // (or when the solve all but always takes the one that seems to earn less:
  // the difference is then what the solve is still off by)
  const [does, not] = [w.target, w.base].map(k => d.mine?.[k] || 0);
  const odd = net > 0 ? not > 9 * does : does > 9 * not;
  const same = Math.abs(net) < Math.max(SAME_BB, Math.min(0.06 * gains, SAME_MOST), odd ? OFF_POT * (d.pot || 0) : 0);
  // two bets are told apart by their sizes, anything else by its name
  const both = sized(target) && sized(base);
  const name = mine ? `your ${verbs.act}` : sized(target) ? target.label : cap(verbs.act);
  const against = !mine ? `your ${base.kind || verbs.base}` : both ? base.label : `a ${verbs.base}`;
  const better = !both ? (net > 0 ? cap(verbs.doing) : cap(verbs.basing)) : `The ${net > 0 ? 'bigger' : 'smaller'} ${verbs.act}`;
  const verdict = same ? `Close: ${both ? 'the two sizes' : `${verbs.doing} and ${verbs.basing}`} earn about the same` : `${better} is better`;
  return { mine, other: mine ? w.base : w.target, verbs, name, against, head: `${name} compared with ${against}`, same, verdict };
}

/**
 * One split of a decision (`w`, by default its `why`), ready to show, or
 * null when there is none. `cards`: the user's two cards (['Qh', 'Qd']).
 *   mine, other, head  as compared() gives them
 *   type    the kind of bet or call ("Value bet"), unless it costs chips
 *   kind    the same as betType() gives it ({ main, second }), earning or not
 *   rows    popRows(): a part, its amount in bb, a bar width and the words;
 *           `from`: the other player's hands the row is about (whoOf() in
 *           hand_who.js), null for a hand checked before they were kept
 *   closes  the split is of a call against a fold
 *   net     the explained action minus the other, in bb
 *   foot    which of the two earns more, and what the other player does
 */
export function decisionWhy(d, cards, w = d?.why) {
  if (!w || !Array.isArray(w.parts) || !d.actions?.[w.target] || !d.actions?.[w.base]) return null;
  const parts = {}, who = {}, how = {};
  PARTS.forEach((n, k) => { parts[n] = w.parts[k] || 0; who[n] = w.who?.[k] || []; how[n] = w.how?.[k] || []; });
  const { gains, costs, net } = netOf(parts);
  const { verdict, ...two } = compared(d, w, { gains, net }), { verbs, same } = two;
  const board = (d.board || []).map(cardFromString);
  const own = cards?.length === 2 ? storyGroup(classify(board, cardFromString(cards[0]), cardFromString(cards[1]))) : null;
  const river = !!w.river, closes = !!w.closes, told = w.v >= RULES;
  const kinds = w.kinds || [];
  const rows = popRows({ parts, who, how, kinds }, { own, base: verbs.base, river, closes, told, pot: d.pot })
    .map(r => ({ ...r, from: r.part === 'rest' ? null : whoOf(d, w, partIndexes(r.part), r.part, { own, closes }) }));
  // what kind of bet or call the action is, whether it earns its keep or not
  const kind = betType(parts, { own, river, closes, told, base: verbs.base, size: verbs.size, kinds });
  const type = same || net > 0 ? typeLabel(kind, verbs) : '';
  const facts = factsText(kinds, { closes });
  // ahead of most of what bets and still a fold: said as the surprise it is
  const though = closes && !same && net < 0 && sideShares(kinds, [0, 1, 2])?.ahead >= 0.5;
  const foot = !rows.length ? 'Nothing to gain or lose either way.'
    : though ? `${verdict}, though y${facts.slice(1)}` : facts ? `${verdict}. ${facts}` : `${verdict}.`;
  return { ...two, type, kind, rows, gains, costs, net, foot, own, closes, told };
}

/** One split of a decision with three players: compared(), with the `story`
 *  waysHtml() draws, and `nameOf(p)`, the seat of the solve's player `p`. */
function threeWhy(d, w, nameOf) {
  const why = readSplit(w, nameOf);
  // (however seldom the solve gets here with these cards)
  const story = splitStory(why.hands.map(h => ({ ...h, reach: 1 })), why);
  const { verdict, ...two } = compared(d, w, story);
  const alone = why.ways.length === 1 ? ` Nobody is left to act behind you, so a ${two.verbs.act} always goes this way.` : '';
  return { ...two, nameOf, story, foot: `${verdict}.${alone}` };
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
 * `nameOf`: see threeWhy().
 */
export function decisionWhys(d, cards, nameOf) {
  if (!d) return [];
  if (!Array.isArray(d.whys)) return [decisionWhy(d, cards)].filter(Boolean);
  const all = d.whys.map(w => (w.groups ? threeWhy(d, w, nameOf) : decisionWhy(d, cards, w))).filter(Boolean);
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
 *  every choice (no `whys`; with three players empty ones and no `why`): the
 *  hand's flop has to be solved again to get them. A fold was not explained at
 *  all before that. */
export function lacksWhy(d) {
  return hasChoice(d) && (!Array.isArray(d.whys) || (!!d.players && d.why === undefined));
}

/** The splits of a decision kept under older rules than RULES: solving the
 *  hand's flop again (the WHY button under it) puts their words right. */
const older = d => (hasChoice(d) ? (Array.isArray(d.whys) ? d.whys : [d.why]) : []).filter(w => Array.isArray(w?.parts) && !(w.v >= RULES));

/** A decision with a WHY kept under older rules. */
export const oldRules = d => older(d).length > 0;

/** The sentence under a decision whose older WHY shows a line that may not
 *  mean what it says: a gain from better hands that stay in, whose reason
 *  was not kept, or a river Bluff line that can count a raise as a fold.
 *  `cards`: the user's two; `canFix`: the running server splits by RULES, so
 *  the WHY button under the hand puts it right. */
export function oldNote(d, cards, canFix = true) {
  const loose = w => decisionWhy(d, cards, w)?.rows.some(r => r.part === 'draw' || (r.part === 'bluff' && w.river && !(w.v >= 2)));
  return canFix && !lacksWhy(d) && older(d).some(loose)
    ? 'WHY has better rules since this hand was checked. Press WHY under the hand to work it out again.' : '';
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

/** With three players: a sentence for the choices WHY leaves out, which
 *  Browse refuses too, or ''. */
export function leftOutNote(d) {
  if (!hasChoice(d) || !d.players || lacksWhy(d) || d.off || d.unpriced) return '';
  // (practice: what the user did at the table was solved on, so it is there)
  const there = i => d.whys.some(w => w.base === i || w.target === i);
  const rare = d.actions.filter((a, i) => i !== d.chosen && a.kind !== 'fold' && d.freqs[i] < PLAYED && !there(i)).map(a => a.label);
  const [play, it] = rare.length > 1 ? ['these plays', 'them'] : ['this play', 'it'];
  return rare.length ? `WHY leaves out ${listOf(rare)}: the solve hardly ever makes ${play} here, so nobody was trained on what comes after ${it}.` : '';
}
const RANGE_NOTE = 'WHY: the solve bets its whole range here, so it has no solved check to compare your bet with. OPEN IN BROWSE and press WHY there for this one.';
