// My Hands: ANSWER, what to do about a bet the solve hardly ever makes.
//
// The check ends at such a bet: nobody was trained on the hands it is made
// with, so the user's reply is "not checked". CHECK IT ANYWAY asks the hands
// worker what the reply should be against two kinds of player, each with a
// solve of its own (crates/server/src/hands_answer.rs), and the check's `cut`
// then keeps
//   cut.answer = { share, pot, actions, chosen, balanced, strong }
//     share     how much of their hands the other player makes the bet with
//     actions, chosen   the user's decision and what they did, as in a
//               checked decision
//     balanced  { freqs, evs, eq, opp }: against a player whose bets are
//               strong hands and bluffs, as the solve mixes them: how often
//               the user's range takes each action, what each is worth to
//               their cards, how often they win against the hands the bet is
//               made with, and which hands those are ({ kinds, cells }, as
//               the worker writes them for WHY, hand_who.js)
//     strong    the same against one who bets only their strongest hands
// or { failed: why }. This file turns that into what the block shows. Pure:
// `node tools/test_hand_answer.mjs`.

import { GROUPS } from './why.js';
import { NOISE_BB } from './hand_check.js';
import { chartOf, pairs, readKind } from './hand_who.js';

/** The server level whose worker answers such a decision. */
export const ANSWER_LEVEL = 87;
/** An action counts as solved from this share of the range (`PLAYED`). */
const PLAYED = 0.05;
/** A choice within this share of the pot of the best is no mistake here: two
 *  solves of the same hand differ by about as much (28 hands, 2027-01-01). */
const CLOSE = 0.02;
/** At most this many kinds of hand are listed, none under this share: the
 *  rest goes in one last row. */
const KINDS = 8, KIND_MIN = 0.01;
/** A cell of the chart is lit from this share of the fullest one. */
const CELL_MIN = 0.05;

/** The user's reply that CHECK IT ANYWAY can answer: the check ended at the
 *  bet or raise before it (`e.cut`, `rowsOf`), and two players saw the flop. */
export const canAnswer = e => !!e && !e.d && !!e.cut && e.cut.seat == null && /^(bet|raise|all-in)/i.test(e.cut.action || '');

const isJam = a => /^all-in/i.test(a.label || '');
const noun = a => (isJam(a) ? 'all-in' : a.kind);
const verb = a => (isJam(a) ? 'go all-in' : a.kind);

/** Which hands the bet is made with: the kinds of hand, most of them first,
 *  and the chart. */
function handsOf(opp) {
  const by = new Map();
  for (const [kind, share] of pairs(opp.kinds, 2)) {
    const { story } = readKind(kind);
    by.set(story, (by.get(story) || 0) + share / 1e4);
  }
  const all = [...by].sort((a, b) => b[1] - a[1]).map(([story, share]) => ({ name: GROUPS[story]?.[1] || 'Other hands', share }));
  const shown = all.filter((k, i) => i < KINDS && k.share >= KIND_MIN), rest = all.slice(shown.length);
  return {
    kinds: shown,
    rest: rest.length ? { kinds: rest.length, share: rest.reduce((s, k) => s + k.share, 0) } : null,
    cells: chartOf(opp.cells).map(c => ({ label: c.label, tall: c.tall >= CELL_MIN ? c.tall : 0 })),
  };
}

/**
 * The block of a decision, or null when it has no answer.
 *   head   what to do, in a few words
 *   cols   the choices: { kind, jam, to, you }
 *   rows   against each player: { key, over: bb more than a fold per choice
 *          (null: the solve hardly makes it), best: the best choice's place,
 *          gives: what the user's choice gives up, 0 when it is no mistake,
 *          even: the best choice when the two are about as good (or null), eq,
 *          hands }
 */
export function answerOf(cut) {
  const a = cut?.answer;
  if (!a || a.failed || !a.actions) return null;
  const { actions, chosen } = a, fold = actions.findIndex(x => x.kind === 'fold');
  const near = Math.max(NOISE_BB, CLOSE * a.pot);
  const rows = ['balanced', 'strong'].map(key => {
    const d = a[key];
    // (the worker has a call and the user's own choice made in any case)
    const known = i => i === chosen || i === fold || actions[i].kind === 'call' || d.freqs[i] >= PLAYED;
    const best = actions.reduce((b, _, i) => (known(i) && d.evs[i] > d.evs[b] ? i : b), fold);
    const off = d.evs[best] - d.evs[chosen];
    return {
      key, best,
      over: actions.map((_, i) => (known(i) ? d.evs[i] - d.evs[fold] : null)),
      gives: off <= near ? 0 : off,
      even: off > NOISE_BB && off <= near ? noun(actions[best]) : null,
      eq: d.eq,
      hands: handsOf(d.opp),
    };
  });
  const [one, two] = rows;
  const plan = r => verb(actions[r.gives ? r.best : chosen]);
  const head = plan(one) !== plan(two) ? `${plan(one)} if they bluff too, ${plan(two)} if they only have strong hands`
    : one.gives || two.gives ? `${plan(one)} either way` : `your ${noun(actions[chosen])} is fine either way`;
  return {
    head,
    share: a.share,
    cols: actions.map((x, i) => ({ kind: x.kind, jam: isJam(x), to: x.amount, label: x.label, you: i === chosen })),
    rows,
  };
}
