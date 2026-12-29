// REPORTS "Turn cards": a turn decision by what the turn card did to the flop.
//
// A report keeps, at the turn's first decision and the replies to it, the
// same numbers once more per kind of turn card (crates/solver/src/report.rs,
// `turns` on a line summary, indexed like TURN_KINDS there). This file pools
// them over flops. A card can be two kinds at once (an overcard that also
// brings a third suit), so the kinds do not add up to the whole. No DOM here;
// tools/test_report_turns.mjs.

import { rank, suit, cardFromString } from './cards.js';

/** [key, title, note], in the server's order (TURN_KINDS in report.rs). */
export const TURN_KINDS = [
  ['over', 'Overcard', 'higher than every flop card'],
  ['pair_top', 'Pairs the top card', ''],
  ['pair_low', 'Pairs a lower card', ''],
  ['flush', 'Flush card', 'the third or fourth of a suit'],
  ['straight', 'Straight card', 'a straight becomes possible'],
  ['blank', 'Blank', 'none of these'],
];
/** The same kinds inside a sentence: "when the turn …". */
const IN_WORDS = {
  over: 'is an overcard', pair_top: 'pairs the top card', pair_low: 'pairs a lower card',
  flush: 'brings a flush', straight: 'brings a straight', blank: 'is a blank',
};

/** Which kinds the turn `card` is on `flop` ("Ks7h2d", "Ac"): the server's
 *  rule (turn_kinds in report.rs), kept here so a test holds the two together. */
export function turnKinds(flop, card) {
  const cs = (flop.match(/../g) || []).map(cardFromString);
  const c = cardFromString(card);
  const r = rank(c);
  const top = Math.max(...cs.map(rank));
  const paired = cs.some(x => rank(x) === r);
  const over = r > top;
  const flush = cs.filter(x => suit(x) === suit(c)).length >= 2;
  const ranks = new Set();
  for (const x of cs) { ranks.add(rank(x)); if (rank(x) === 12) ranks.add(-1); }
  const runs = at => {
    for (let lo = at - 4; lo <= at; lo++) {
      let n = 0;
      for (const x of ranks) if (x !== at && x >= lo && x <= lo + 4) n++;
      if (n >= 2) return true;
    }
    return false;
  };
  const straight = !paired && (runs(r) || (r === 12 && runs(-1)));
  const is = { over, pair_top: paired && r === top, pair_low: paired && r !== top, flush, straight };
  const out = TURN_KINDS.map(k => k[0]).filter(k => is[k]);
  return out.length ? out : ['blank'];
}

/** A kind needs this share of the turn cards to get a line or a mention. */
export const MIN_TURN_SHARE = 0.02;

/**
 * The flops' turn-card splits as one. `rows`: the report's flops at a turn
 * decision ({weight, strat: {actor, actions, kinds, freqs}, players: [{w, ev,
 * eq}], turns: [{cards, w: [], ev: [], eq: [], freqs}]}), a number per player. Returns null
 * when no flop has a split here (an older report, or not a turn decision).
 */
export function poolTurns(rows) {
  const live = rows.filter(r => r.strat && Array.isArray(r.turns) && r.turns.length === TURN_KINDS.length);
  if (!live.length) return null;
  const st0 = live[0].strat, actor = st0.actor, na = st0.freqs.length;
  const seats = live[0].players.map((_, p) => p);   // two or three
  const zeros = () => seats.map(() => 0);
  const blank = () => ({ w: zeros(), wev: zeros(), weq: zeros(), f: new Array(na).fill(0) });
  const all = blank();
  const kinds = TURN_KINDS.map(() => blank());
  const add = (acc, weight, w, ev, eq, freqs) => {
    for (const p of seats) {
      const x = weight * (w[p] || 0);
      acc.w[p] += x; acc.wev[p] += x * (ev[p] || 0); acc.weq[p] += x * (eq[p] || 0);
    }
    const x = weight * (w[actor] || 0);
    for (let a = 0; a < na; a++) acc.f[a] += x * (freqs[a] || 0);
  };
  for (const r of live) {
    if (r.strat.freqs.length !== na) continue;
    const weight = r.weight || 1;
    add(all, weight, r.players.map(p => p.w), r.players.map(p => p.ev), r.players.map(p => p.eq), r.strat.freqs);
    r.turns.forEach((t, k) => { if (t.cards > 0) add(kinds[k], weight, t.w, t.ev, t.eq, t.freqs); });
  }
  const done = acc => ({
    freqs: acc.f.map(x => (acc.w[actor] > 0 ? x / acc.w[actor] : 0)),
    ev: seats.map(p => (acc.w[p] > 0 ? acc.wev[p] / acc.w[p] : 0)),
    eq: seats.map(p => (acc.w[p] > 0 ? acc.weq[p] / acc.w[p] : 0)),
  });
  const whole = done(all);
  const aggr = f => f.reduce((s, x, a) => s + (st0.kinds[a] === 'bet' || st0.kinds[a] === 'raise' ? x : 0), 0);
  return {
    actor, actions: st0.actions, kinds: st0.kinds, flops: live.length,
    all: { ...whole, bets: aggr(whole.freqs), share: 1 },
    rows: TURN_KINDS.map(([key, title, note], k) => {
      const d = done(kinds[k]);
      return { key, title, note, ...d, bets: aggr(d.freqs), share: all.w[actor] > 0 ? kinds[k].w[actor] / all.w[actor] : 0 };
    }).filter(r => r.share >= MIN_TURN_SHARE),
  };
}

const pct = x => `${Math.round(100 * x)}%`;

/**
 * The In short line for a turn decision: on which turn cards the player bets
 * most and least. Pieces as in report_short.js; null when the kinds differ by
 * less than `spread`, or there is no bet here.
 */
export function turnsShort(pool, who, spread = 0.08) {
  if (!pool || pool.rows.length < 2) return null;
  const check = pool.kinds.indexOf('check');
  const hasBet = pool.kinds.some(k => k === 'bet' || k === 'raise');
  // facing a bet the telling number is the fold; first to act it is the bet
  const fold = pool.kinds.indexOf('fold');
  const value = hasBet && check >= 0 ? r => r.bets : fold >= 0 ? r => r.freqs[fold] : null;
  if (!value) return null;
  const verb = hasBet && check >= 0 ? 'bets' : 'folds';
  const by = pool.rows.slice().sort((a, b) => value(b) - value(a));
  const top = by[0], low = by[by.length - 1];
  if (value(top) - value(low) < spread) return null;
  return [
    ['t', `On the turn ${who} ${verb} most when it `], ['b', IN_WORDS[top.key]], ['t', ` (${pct(value(top))}) and least when it `],
    ['b', IN_WORDS[low.key]], ['t', ` (${pct(value(low))}).`],
  ];
}
