// WHY's rules (`part_of` in crates/solver/src/reasons.rs) on the numbers of a
// why_check run, so a change of rules or words can be read over all its spots
// without solving anything again. The engine is the one that counts: a run
// made with the same rules must give the same split (`node
// tools/why_check/check.mjs OUT` says so).
import { PARTS, RULES } from '../../web/js/hand_why.js';
import { SAME_HAND, storyGroup } from '../../web/js/why.js';
import { MADE_ORDER, DRAW_ORDER } from '../../web/js/classify.js';

const sum = xs => xs.reduce((s, x) => s + x, 0);

/** `side`: 1 ahead now, -1 behind now, 0 level; `by`: the unit's amount by
 *  how the pot ends [wins, takes, splits, folds, loses]. */
export function partOf(reply, side, by, closes) {
  if (!(sum(by) > 0)) return reply === 'fold' ? 'lost' : reply === 'raise' ? 'raised' : side > 0 || (!side && !closes) ? 'bloat' : 'pays';
  if (reply === 'fold') return side > 0 ? 'denial' : side < 0 ? 'bluff' : 'split';
  if (side > 0) return 'value';
  const less = by[3] + by[4], takes = by[1], shows = by[0] + by[2];
  if (less >= takes && less >= shows) return 'block';
  return takes > shows ? 'later' : closes && !side ? 'split' : 'draw';
}

/** Every unit of a comparison: what one kind of the other player's hands, on
 *  one side of the hand, brings by one reply. `x`: facts() of it. */
export function units(x, closes) {
  const out = new Map();
  for (const p of x.pieces) {
    const all = sum(p.base.map(e => e.often));
    if (!(all > 0)) continue;
    const group = p.now ? storyGroup({ made: MADE_ORDER[p.kind >> 3], draw: DRAW_ORDER[p.kind & 7] }) : SAME_HAND;
    x.replies.forEach((reply, k) => {
      const does = sum(p.after[k].map(e => e.often)) / all;
      const key = `${k} ${p.now} ${group}`;
      if (!out.has(key)) out.set(key, { reply, side: p.now, group, by: [0, 0, 0, 0, 0], share: 0, givesUp: 0, pieces: [] });
      const u = out.get(key);
      // a fold is one ending (the pot, now), so it is told by the endings it
      // saves the hand from, or costs it: each counted from winning that pot
      const won = reply === 'fold' ? sum(p.after[k].map(e => e.bb)) / all : null;
      p.after[k].forEach((e, n) => { u.by[n] += (won === null ? e.bb : won * p.base[n].often) - does * p.base[n].bb; });
      u.share += does * p.share;
      u.givesUp += won === null ? p.after[k][3].often : does * p.base[3].often;
      u.pieces.push(p);
    });
  }
  const list = [...out.values()];
  for (const u of list) { u.amount = sum(u.by); u.part = partOf(u.reply, u.side, u.by, closes); }
  return list;
}

/** A kept split `w` made again by the rules here, as the check would keep it. */
export function resplit(w, x) {
  const parts = PARTS.map(() => 0), who = PARTS.map(() => new Map()), how = PARTS.map(() => [0, 0, 0, 0, 0, 0, 0, 0]), kinds = new Map();
  for (const u of units(x, w.closes)) {
    const k = PARTS.indexOf(u.part);
    parts[k] += u.amount;
    who[k].set(u.group, (who[k].get(u.group) || 0) + u.amount);
    u.by.forEach((v, n) => { how[k][n] += v; });
    if (u.reply === 'raise') how[k][5] += u.amount;
    how[k][6] += u.share;
    how[k][7] += u.givesUp;
    const key = `${u.group} ${u.side}`;
    if (!kinds.has(key)) kinds.set(key, [u.group, u.side, [0, 0, 0]]);
    kinds.get(key)[2][w.closes ? 1 : ['fold', 'call', 'raise'].indexOf(u.reply)] += u.share;
  }
  return { ...w, v: RULES, parts, who: who.map(m => [...m]), how, kinds: [...kinds.values()], from: undefined };
}
