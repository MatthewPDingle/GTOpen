// node tools/test_report_turns.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { TURN_KINDS, turnKinds, poolTurns, turnsShort } from '../web/js/report_turns.js';

// the kinds are the server's, in its order
const rust = fs.readFileSync(new URL('../crates/solver/src/report.rs', import.meta.url), 'utf8');
const list = /pub const TURN_KINDS: \[&str; 6\] = \[([^\]]*)\]/.exec(rust)[1].match(/"(\w+)"/g).map(s => s.slice(1, -1));
assert.deepEqual(TURN_KINDS.map(k => k[0]), list);

// the same cases the server's own test names (turn_cards_are_named_by_what_they_do_to_the_flop)
const cases = [...rust.matchAll(/assert_eq!\(turn\("(\w+)", "(\w+)"\), \[([^\]]*)\]\)/g)]
  .map(m => [m[1], m[2], (m[3].match(/"(\w+)"/g) || []).map(s => s.slice(1, -1))]);
assert.ok(cases.length >= 15, 'the server test still lists its cases');
for (const [flop, card, want] of cases) assert.deepEqual(turnKinds(flop, card), want, `${flop} ${card}`);

// pooling: two flops, the actor is player 0 with [check, bet]
const strat = freqs => ({ actor: 0, actions: ['Check', 'Bet 10 (50%)'], kinds: ['check', 'bet'], freqs });
const players = (w, ev, eq) => [{ w, ev: ev[0], eq: eq[0] }, { w, ev: ev[1], eq: eq[1] }];
const none = { cards: 0, w: [0, 0], ev: [0, 0], eq: [0, 0], freqs: [0, 0] };
const kind = (cards, w, bet, ev0) => ({ cards, w: [w, w], ev: [ev0, 20 - ev0], eq: [0.5, 0.5], freqs: [1 - bet, bet] });
const rows = [
  { weight: 1, strat: strat([0.5, 0.5]), players: players(10, [10, 10], [0.5, 0.5]),
    turns: [kind(12, 3, 0.9, 12), none, kind(6, 2, 0.2, 9), none, none, kind(27, 5, 0.5, 10)] },
  { weight: 3, strat: strat([0.7, 0.3]), players: players(10, [8, 12], [0.4, 0.6]),
    turns: [kind(8, 1, 0.5, 9), none, kind(6, 2, 0.4, 8), kind(9, 2, 0.1, 6), none, kind(24, 5, 0.3, 8)] },
  { weight: 1, strat: strat([1, 0]), players: players(10, [8, 12], [0.4, 0.6]) },   // an older flop file: no split
];
const pool = poolTurns(rows);
assert.equal(pool.flops, 2);
assert.equal(pool.actor, 0);
// any turn card: (1*10*0.5 + 3*10*0.3) / 40 = 0.35
assert.ok(Math.abs(pool.all.bets - 0.35) < 1e-9);
const over = pool.rows.find(r => r.key === 'over');
// overcards: weights 1*3 and 3*1 -> bet (3*0.9 + 3*0.5) / 6 = 0.7, share 6/40
assert.ok(Math.abs(over.bets - 0.7) < 1e-9);
assert.ok(Math.abs(over.share - 0.15) < 1e-9);
assert.ok(Math.abs(over.ev[0] - 10.5) < 1e-9);
// a kind no flop had is left out; a kind one flop had is kept
assert.equal(pool.rows.find(r => r.key === 'pair_top'), undefined);
assert.ok(pool.rows.find(r => r.key === 'flush'));
assert.deepEqual(pool.rows.map(r => r.key), ['over', 'pair_low', 'flush', 'blank']);

// in words
const text = turnsShort(pool, 'BB').map(p => p[1]).join('');
assert.equal(text, 'On the turn BB bets most when it is an overcard (70%) and least when it brings a flush (10%).');
// nothing to say when the kinds play alike, or without a split
const flat = poolTurns(rows.slice(0, 1).map(r => ({ ...r, turns: r.turns.map(t => (t.cards ? { ...t, freqs: [0.5, 0.5] } : t)) })));
assert.equal(turnsShort(flat, 'BB'), null);
assert.equal(poolTurns([rows[2]]), null);
assert.equal(turnsShort(null, 'BB'), null);

// facing a bet the line is about folding
const facing = poolTurns([{ weight: 1, strat: { actor: 1, actions: ['Fold', 'Call', 'Raise'], kinds: ['fold', 'call', 'raise'], freqs: [0.4, 0.5, 0.1] },
  players: players(10, [10, 10], [0.5, 0.5]),
  turns: [{ cards: 5, w: [3, 3], ev: [1, 1], eq: [0.5, 0.5], freqs: [0.6, 0.3, 0.1] }, none, none, none, none,
    { cards: 30, w: [7, 7], ev: [1, 1], eq: [0.5, 0.5], freqs: [0.3, 0.6, 0.1] }] }]);
assert.equal(turnsShort(facing, 'BTN').map(p => p[1]).join(''),
  'On the turn BTN folds most when it is an overcard (60%) and least when it is a blank (30%).');

// three players: a number each, a player who folded counts for nothing
const three = poolTurns([{ weight: 2, strat: { actor: 2, actions: ['Check', 'Bet'], kinds: ['check', 'bet'], freqs: [0.5, 0.5] },
  players: [{ w: 10, ev: 1, eq: 0.2 }, { w: 0, ev: 0, eq: 0, out: true }, { w: 10, ev: 9, eq: 0.8 }],
  turns: [{ cards: 5, w: [3, 0, 3], ev: [2, 0, 8], eq: [0.3, 0, 0.7], freqs: [0.2, 0.8] }, none, none, none, none,
    { cards: 30, w: [7, 0, 7], ev: [0.5, 0, 9.5], eq: [0.1, 0, 0.9], freqs: [0.6, 0.4] }] }]);
assert.deepEqual(three.all.ev, [1, 0, 9]);
assert.deepEqual(three.rows[0].ev, [2, 0, 8]);
assert.ok(Math.abs(three.rows[0].share - 0.3) < 1e-9);

console.log('report_turns ok');
