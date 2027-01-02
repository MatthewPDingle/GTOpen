// Practice: what is dealt, how an answer is graded, and how a round went.
//
// Pure, no page (`node tools/test_practice.mjs`). Whatever a hand comes from
// (one of the user's own, the postflop solve that is open, the game in the
// Preflop Lab), it is here a My Hands hand (hand_history.js) cut off at a
// decision of the user's, plus that decision as the check keeps one (`d`, see
// hand_panel.js). So the table, ODDS and WHY of My Hands draw it as they are.
//
//  - `leadTo(hand, k)`: the hand up to the user's k-th decision;
//  - `answered(lead, d, i)`: the same with the user's answer as its last step;
//  - `graded(d, i)`: the decision as if the user had taken action i;
//  - `leakRound(rows, leak)` / `mixRound(rows, leaks)`: which played decisions
//    a round deals; `solveHand` / `preflopHand`: a server's deal as a hand;
//  - `roundSum(items)`: the end of a round in numbers and words.

import { inTheMix, lossOf, counted, NOISE_BB } from './hand_check.js';
import { factsOf, contexts, leakKey } from './hand_leaks.js';
import { inChips, mdfOf, moneyAt, needs } from './hand_odds.js';
import { evMode } from './postflop_ev.js';
import { replayFrames, rankWords } from './hand_replay.js';
import { told, num, timeline } from './hand_words.js';
import { placeOf } from './hand_sizes.js';
import { RARE_STEP } from './preflop_reach.js';
import { gameHand } from './practice_flops.js';
import { seatNames } from './seat_names.js';

/** Hands in a round. */
export const ROUND = 20;
/** A postflop solve that is further from done than this (% of the pot) gets a
 *  tag: Setup calls 0.5% a quick look. */
export const ROUGH_PCT = 1;
/** After the flop an action counts as solved from this share of the range. */
const PLAYED = 0.05;
const playedOf = d => (d.street === 'pre' ? RARE_STEP : PLAYED);
const STREETS = ['pre', 'flop', 'turn', 'river'];
const KEY = { pre: 'pre', 0: 'flop', 1: 'turn', 2: 'river' };

/** The tag of a postflop solve that is far from done ('' for one that is
 *  close, or that was not measured). `pct`: what a perfect opponent could still
 *  win from it, in % of the pot. */
export function roughSolve(pct) {
  if (!(pct > ROUGH_PCT)) return '';
  return ` <span class="mh-tag warn" data-tip="This spot is only roughly solved: a perfect opponent could still win ${pct.toFixed(1)}% of the pot, and for study it should be 0.3% or less. So its answers are rough. Solve this spot again in Setup with a target of 0.3%, then practice against it.">rough solve</span>`;
}

// --------------------------------------------------------------- the hand --

/** The hand up to the user's `k`-th decision (`timeline`'s order), without
 *  it and without what came after, or null when there is no such decision. */
export function leadTo(hand, k) {
  let mine = 0;
  const out = { ...hand, pre: [], flop: [], turn: [], river: [], board: [], end: null };
  for (const key of STREETS) {
    const need = { pre: 0, flop: 3, turn: 4, river: 5 }[key];
    if (hand.board.length < need) return null;
    out.board = hand.board.slice(0, need);
    for (const s of hand[key] || []) {
      if (s.p === hand.hero && mine++ === k) return out;
      out[key].push(s);
    }
  }
  return null;
}

/** The street a decision is on, as the hand names it. */
export const streetKey = d => KEY[d.street];

/** The hand with the user's answer as its last step. `step`: the step to
 *  put there instead (what the user did at the table, with its own amount). */
export function answered(lead, d, i, step = null) {
  const key = streetKey(d), a = d.actions[i];
  const f = replayFrames(lead).at(-1), me = lead.hero;
  const top = Math.max(...f.put), cap = f.put[me] + f.stacks[me];
  let s = step;
  if (!s) {
    if (a.kind === 'fold' || a.kind === 'check') s = { p: me, a: a.kind };
    else if (a.kind === 'call') s = { p: me, a: 'call', to: Math.min(top, cap) };
    else {
      const to = Math.min(d.street === 'pre' ? a.to : a.amount, cap);
      s = { p: me, a: key === 'pre' || top > 0 ? 'raise' : 'bet', to };
    }
    if (s.to >= cap - 0.005) s.allin = true;
  }
  return { ...lead, [key]: [...lead[key], s] };
}

/** An action nobody acts behind has its price however seldom the solve takes
 *  it: a fold, a call that ends the betting (`ends`, when the solve says so;
 *  with three players a call on the river may have a player behind it). */
const closes = (d, i) => (d.ends ? !!d.ends[i] : d.street === 2 && d.actions[i].kind === 'call') || d.actions[i].kind === 'fold';

/**
 * The decision as if the user had taken action `i`: `chosen`, `loss`, and of
 * the WHY splits the ones about that action. `off`: the solve hardly ever
 * takes it here, so nothing behind it is solved and it has no price. The
 * action the user took at the table was solved on by the check, so it always
 * has one.
 */
export function graded(d, i) {
  const same = i === d.chosen;
  const off = !same && !closes(d, i) && !((d.freqs[i] || 0) >= playedOf(d)) && !inTheMix(d, i);
  const out = {
    ...d, chosen: i, off,
    loss: off ? null : lossOf(d.evs, d.freqs, i, playedOf(d), d.actions),
    rough: same && !!d.rough, aside: same && !!d.aside,
  };
  // (three players: `why` is null, and only a hand checked before WHY was kept has none)
  if (!same && !d.players) delete out.why;
  if (!same && d.sizes?.rows) out.sizes = { ...d.sizes, you: placeOf(d.sizes, d.actions[i]) };
  if (Array.isArray(d.whys)) out.whys = d.whys.filter(w => w.base === i || w.target === i);
  return out;
}

/** How an answer did: 'ok', 'sm' (a small mistake, or a play with no price)
 *  or 'bg'. */
export function gradeOf(g) {
  if (g.off) return 'sm';
  // a spot too big to price its first street: the solve's own play is right
  if (g.unpriced) return inTheMix(g) ? 'ok' : 'sm';
  const loss = counted(g);
  return loss < NOISE_BB ? 'ok' : loss < 1 ? 'sm' : 'bg';
}
const RANK = { ok: 0, sm: 1, bg: 2 };
/** The worst of several grades ('' for none). */
export const worstOf = list => list.reduce((a, b) => (a === '' || RANK[b] > RANK[a] ? b : a), '');

/**
 * The buttons of a decision, the quietest first: `{ i, kind, word, amount,
 * tag, key }`. `kind` colours it ('fold', 'call' for a check or call, 'raise',
 * 'jam'); `key` is the key on the keyboard: F, C, A for all-in, R for the one
 * raise there is or 1, 2, 3 for several.
 */
export function buttonsOf(lead, d) {
  const f = replayFrames(lead).at(-1), me = lead.hero;
  const top = Math.max(...f.put), cap = f.put[me] + f.stacks[me];
  const pot = f.pot + f.put.reduce((a, b) => a + b, 0);
  const out = d.actions.map((a, i) => {
    if (a.kind === 'fold') return { i, kind: 'fold', word: 'FOLD', amount: '', tag: '', key: 'F' };
    if (a.kind === 'check') return { i, kind: 'call', word: 'CHECK', amount: '', tag: '', key: 'C' };
    if (a.kind === 'call') {
      const all = top >= cap - 0.005;
      return { i, kind: 'call', word: all ? 'CALL ALL-IN' : 'CALL', amount: num(Math.min(top, cap) - f.put[me]), tag: '', key: 'C' };
    }
    const to = Math.min(d.street === 'pre' ? a.to : a.amount, cap);
    if (a.kind === 'jam' || to >= cap - 0.005) return { i, kind: 'jam', word: 'ALL-IN', amount: num(to), tag: '', key: 'A' };
    const first = d.street !== 'pre' && !(top > 0);
    return {
      i, kind: 'raise', word: first ? 'BET' : 'RAISE TO', amount: num(to), key: '',
      tag: first && pot > 0 ? `${Math.round(to / pot * 100)}%` : top > 0 ? `${num(to / top)}×` : '',
    };
  });
  const sizes = out.filter(b => b.kind === 'raise');
  sizes.forEach((b, n) => { b.key = sizes.length === 1 ? 'R' : String(n + 1); });
  return out;
}

/** "BTN vs BB", three players in the order they act: "SB vs BB vs BTN". */
export const versus = names => (names.length === 3 ? names : [names[1], names[0]]).join(' vs ');

/** The name of a round dealt at one decision of the open solve: "BTN vs BB,
 *  facing a bet of 5 (50%)". `history`: Browse's steps up to that decision. */
export function drillTitle(names, history) {
  if (names.length === 3) return `${versus(names)}, ${facedByThree(names, history)}`;
  const now = history.at(-1), before = history.at(-2);
  const spot = `${names[1]} vs ${names[0]}, `;
  const a = before?.kind === 'action' && before.street === now.street ? before.actions[before.chosen] : null;
  if (!a) return `${spot}first to act on the ${['flop', 'turn', 'river'][now.street]}`;
  if (a.kind === 'check') return `${spot}after a check`;
  if (/^all-in/i.test(a.label)) return `${spot}facing an all-in`;
  return `${spot}facing ${a.kind === 'raise' ? 'a raise to' : 'a bet of'} ${a.label.replace(/^\D+/, '')}`;
}

// The same with three players: two may have acted since the user did. The last
// bet or raise names the spot, then what the player after it did.
function facedByThree(names, history) {
  const now = history.at(-1), steps = history.slice(0, -1).filter(h => h.kind === 'action' && h.street === now.street);
  const did = h => h.actions[h.chosen];
  const since = steps.slice(steps.findLastIndex(h => h.player === now.player) + 1);
  if (!since.length) return `first to act on the ${['flop', 'turn', 'river'][now.street]}`;
  const at = since.findLastIndex(h => /^(bet|raise)$/.test(did(h).kind));
  if (at < 0) return since.length > 1 ? 'after two checks' : 'after a check';
  const a = did(since[at]), who = names[since[at].player];
  const bet = /^all-in/i.test(a.label) ? 'an all-in' : `${a.kind === 'raise' ? 'a raise to' : 'a bet of'} ${a.label.replace(/^\D+/, '')}`;
  const then = since.slice(at + 1).map(h => `, ${names[h.player]} ${did(h).kind === 'fold' ? 'folded' : 'called'}`).join('');
  return `facing ${bet} from ${who}${then}`;
}

/** Where a decision was, for a list: "3-bet pot, BB bets 20.3 into 30.7".
 *  `hand` ends with the user's answer. */
export function spotWords(hand) {
  const e = timeline(hand).at(-1);
  if (e.street === 'pre') return question(leadTo(hand, timeline(hand).length - 1)).replace(/\.? ?Your move\.$/, '') || 'First to act';
  const raises = hand.pre.filter(s => s.a === 'raise' || s.a === 'bet').length;
  const pot = raises >= 2 ? `${raises + 1}-bet pot, ` : '';
  // the pot the bet was made into, while nothing else was bet on the street
  const steps = hand[KEY[e.street]], bets = steps.slice(0, -1).filter(s => s.a === 'bet' || s.a === 'raise');
  const into = e.facing > 0 && bets.length === 1 && steps.at(-2) === bets[0] && !e.side ? ` into ${num(e.potNow - e.facing)}` : '';
  const said = e.plain ? `${e.plain}${into}` : e.first ? 'first to act' : 'your move';
  const text = `${pot}${said}`;
  return text[0].toUpperCase() + text.slice(1);
}

const DONE = { fold: 'folded', check: 'checked', call: 'called', bet: 'bet', raise: 'raised to' };
/** What the user did at the table, as words: "called", "raised to 9". */
export const didThen = s => (s.allin && s.a !== 'call' ? 'went all-in' : `${DONE[s.a]}${s.a === 'bet' || s.a === 'raise' ? ` ${num(s.to)}` : ''}`);
/** The user's `k`-th step of a played hand. */
export const stepOf = (hand, k) => STREETS.flatMap(key => hand[key] || []).filter(s => s.p === hand.hero)[k] || null;

/** What the user is asked, in words: "BB bets 20.3. Your move." */
export function question(lead) {
  const f = replayFrames(lead).at(-1), s = f.step;
  const pos = p => lead.seats[p]?.pos || 'The other player';
  // two players acted since the user did (or since the street began)
  if (f.street !== 'pre') {
    const steps = lead[KEY[f.street]], since = steps.slice(steps.findLastIndex(x => x.p === lead.hero) + 1);
    if (since.length > 1) return `${told(since, lead)}. Your move.`;
  }
  if (s && s.a !== 'fold') {
    const did = { check: 'checks', call: 'calls', bet: `bets ${num(s.to)}`, raise: `raises to ${num(s.to)}` }[s.a];
    return `${pos(s.p)} ${did}${s.allin ? ', all-in' : ''}. Your move.`;
  }
  if (f.street === 'pre' && s && !lead.pre.some(x => x.a !== 'fold')) return 'Folded to you. Your move.';
  if (f.street === 'pre' && s) {
    const last = lead.pre.filter(x => x.a !== 'fold' && x.p !== lead.hero).at(-1);
    if (last) return question({ ...lead, pre: lead.pre.slice(0, lead.pre.indexOf(last) + 1) });
  }
  return 'Your move.';
}

/** The hand so far, a line per street: `{ street, cards, pot, words, now }`. */
export function storyOf(lead) {
  const frames = replayFrames(lead), last = frames.at(-1).street;
  return [['pre', lead.pre, []], [0, lead.flop, lead.board.slice(0, 3)], [1, lead.turn, lead.board.slice(3, 4)], [2, lead.river, lead.board.slice(4, 5)]]
    .filter(([street, , cards]) => street === 'pre' || cards.length)
    .map(([street, steps, cards]) => ({
      street, cards, now: street === last,
      pot: street === 'pre' ? null : frames.find(f => f.deal && f.street === street).pot,
      words: told(steps, lead),
    }))
    // a hand dealt from a postflop solve has nothing to say before the flop
    .filter(x => x.street !== 'pre' || x.words || x.now);
}

/** The pot odds before the answer, without a hint of what the solve does:
 *  sentences, or [] where there is nothing to work out. `spot`: what the
 *  decision was solved as. With payouts or a side game what a call or a bluff
 *  needs is counted with them (`d.prices`, hand_odds.js); where that was not
 *  kept the sums say that they are in chips. */
export function plainOdds(lead, d, spot) {
  const f = replayFrames(lead).at(-1), me = lead.hero;
  const top = Math.max(...f.put), cap = f.put[me] + f.stacks[me];
  const call = Math.min(top, cap) - f.put[me];
  const pot = f.pot + f.put.reduce((a, b) => a + Math.min(b, cap), 0);
  const pct = x => `${Math.round(x * 100)}%`;
  const asked = answered(lead, d, 0), m = moneyAt(asked, timeline(asked).length - 1);
  const mode = evMode(spot), inChipsOnly = mode && !d.prices ? ' in chips' : '';
  const needed = i => (mode ? needs(d.prices?.actions?.[i]) : null);
  if (call > 0.005) {
    const sum = `${num(call)} to call ÷ ${num(pot + call)}, the pot after your call`, chips = call / (pot + call);
    const need = needed(d.actions.findIndex(a => a.kind === 'call'));
    const out = [need == null ? `Pot odds ${pct(chips)}${inChipsOnly}: ${sum}.` : `A call has to win ${pct(need)}: ${sum}, is ${inChips(chips, need, mode)}.`];
    // as ODDS has it after the answer: a raise counts whole, and a bet into two players has none
    const range = mdfOf(d, m);
    if (range) out.push(`MDF ${pct(range.mdf)}${mode && !range.paid ? ' in chips' : ''}: how much of your range has to go on${range.paid ? ` (${inChips(range.chips, range.mdf, mode)})` : ''}.`);
    return out;
  }
  if (d.street === 'pre' || m.stuck) return [];
  const folds = m.players > 2 ? 'needs both players to fold' : 'has to get a fold';
  return buttonsOf(lead, d).filter(b => b.kind === 'raise' || b.kind === 'jam').map(b => {
    const risk = Math.min(b.kind === 'jam' ? cap : d.actions[b.i].amount, cap), chips = risk / (risk + pot), need = needed(b.i);
    const times = need == null ? `of the time${inChipsOnly && `,${inChipsOnly}`}` : `of the time (${inChips(chips, need, mode)})`;
    return `${b.kind === 'jam' ? 'All-in' : 'Bet'} ${num(risk)}: a bluff ${folds} ${pct(need ?? chips)} ${times}.`;
  });
}

// ------------------------------------------------- hands from the solves --

const CARDS = text => text.match(/../g) || [];

/** What the players of a solve are called, first to act after the flop first. */
export const solveNames = (positions, n) => {
  const usual = n === 3 ? ['P1', 'P2', 'P3'] : ['OOP', 'IP'];
  return seatNames(usual.map((x, p) => String(positions?.[p] || '').trim() || x));
};

/**
 * A hand dealt from the postflop solve (`/api/practice/deal`, and `/act` with
 * what it added): two or three seats, the pot of the spot paid in equal parts.
 * The seat that acts last after the flop is seat 0, then the others as they
 * act: round the table, and as in a hand between two players.
 * `deal`: `{ hero, cards, positions, stack (three players: stacks), start }`;
 * `steps`: the solver's history of the line; `board`: all the cards on the table.
 */
export function solveHand(deal, steps, board) {
  const n = deal.cards.length, seat = p => (p + 1) % n, part = deal.start / n;
  const names = solveNames(deal.positions, n), order = names.map((_, i) => (i + n - 1) % n);
  const stacks = deal.stacks || names.map(() => deal.stack);
  const btn = names.indexOf('BTN');
  const hand = {
    id: '', n, hero: seat(deal.hero), cards: CARDS(deal.cards[deal.hero]), bb: 1,
    seats: order.map(p => ({ pos: names[p], stack: stacks[p] + part })),
    button: btn < 0 ? -1 : seat(btn),
    ante: part, posts: names.map(() => 0), board: [...board], pre: [], flop: [], turn: [], river: [], end: null,
  };
  const left = [...stacks], put = names.map(() => 0);
  let street = null;
  for (const h of steps) {
    if (h.kind !== 'action' || h.chosen == null) continue;
    if (h.street !== street) {
      // what the last street put in has left the stacks (an uncalled part never comes to a new street)
      put.forEach((x, i) => { left[i] -= x; put[i] = 0; });
      street = h.street;
    }
    const a = h.actions[h.chosen], p = h.player, top = Math.max(...put);
    const s = { p: seat(p), a: a.kind };
    if (a.kind === 'call' || a.kind === 'bet' || a.kind === 'raise') {
      s.to = Math.min(a.kind === 'call' ? top : a.amount, left[p]);
      put[p] = s.to;
      if (s.to >= left[p] - 0.005) s.allin = true;
    }
    hand[KEY[h.street]].push(s);
  }
  return hand;
}

/**
 * What the user is dealt to decide, `{ lead, d }`: the hand so far and the
 * decision. A three-player solve gives a call as the chips it adds, a
 * two-player one as what the player then has in on the street; the page's
 * sums go by the second, so a call is turned into that here.
 */
export function solveTurn(deal, steps, d) {
  const lead = solveHand(deal, steps, d.board);
  if (lead.n !== 3) return { lead, d };
  const put = replayFrames(lead).at(-1).put[lead.hero];
  return { lead, d: { ...d, actions: d.actions.map(a => (a.kind === 'call' ? { ...a, amount: a.amount + put } : a)) } };
}

/** A decision before the flop dealt from the game in the Preflop Lab
 *  (`/api/practice/preflop`), as a hand cut off at it. */
export function preflopHand(deal) {
  const cfg = deal.config;
  const steps = deal.history.filter(h => h.kind === 'action' && h.chosen != null)
    .map(h => ({ seat: cfg.positions.indexOf(h.actor_pos), ...h.actions[h.chosen] }));
  return { ...gameHand(cfg, steps), hero: deal.seat, cards: CARDS(deal.cards) };
}

/**
 * How a dealt hand went on after the user's last answer, when it is over:
 * `{ text, cards, rank, hand }`. `text` ends where the other player's `cards`
 * follow (and `rank`, what they made); `hand` has its ending on it, so the
 * table shows both. `hand`: the whole hand (`solveHand`); `answer`: the hand
 * up to the answer; `reply`: what `/api/practice/act` said.
 */
export function endingOf(hand, deal, answer, reply) {
  const { end } = reply;
  if (deal.cards.length === 3) return endingOfThree(hand, deal, answer, end);
  if (end.kind === 'off') return { text: 'Nothing is solved behind a play the solve hardly ever makes, so this hand ends here.', cards: [], rank: '', hand: null };
  const them = 1 - hand.hero, who = hand.seats[them].pos, seat = p => (p === deal.hero ? hand.hero : them);
  const last = replayFrames(hand).at(-1);
  const pot = last.pot + 2 * Math.min(...last.put) - (reply.rake || 0);
  const cards = CARDS(deal.cards[1 - deal.hero]);
  const won = [0, 0];
  if (end.winner == null) won[0] = won[1] = pot / 2;
  else won[seat(end.winner)] = pot;
  const ended = { ...hand, end: { shown: them === 0 ? [cards, null] : [null, cards], won, runs: [] } };
  if (end.kind === 'fold') {
    const mine = end.who === deal.hero;
    return { text: mine ? `${who} takes the pot, ${num(pot)} bb. ${who} had` : `${who} folds and you win ${num(pot)} bb. ${who} had`, cards, rank: '', hand: ended };
  }
  // what the other player did after the answer: "BB calls."
  const said = STREETS.flatMap(key => hand[key].slice((answer[key] || []).length)).filter(s => s.p === them);
  const more = said.length ? `${told(said, hand)}. ` : '';
  const result = end.winner == null ? `You share the pot of ${num(pot)} bb` : end.winner === deal.hero ? `You win ${num(pot)} bb` : `${who} wins ${num(pot)} bb`;
  return { text: `${more}${result}. ${who} had`, cards, rank: rankWords(end.ranks?.[1 - deal.hero]), hand: ended };
}

// The same with three players: `more` is the other opponent's cards, `{ who,
// cards, rank }`. Who takes what comes from the solve (`won`, by the order
// they act), as there can be side pots.
function endingOfThree(hand, deal, answer, end) {
  const none = text => ({ text, cards: [], rank: '', hand: null });
  if (end.kind === 'off') return none('Nothing is solved behind a play the solve hardly ever makes, so this hand ends here.');
  if (end.kind === 'blind') return none('The solve never gets here with your cards, and this spot is too big to work out what each play is worth while you wait. So there is nothing to judge your next play by, and this hand ends here.');
  const seat = p => (p + 1) % 3, others = [0, 1, 2].filter(p => p !== deal.hero);
  const name = p => (p === deal.hero ? 'You' : hand.seats[seat(p)].pos);
  const hold = others.map(p => ({ who: name(p), cards: CARDS(deal.cards[p]), rank: rankWords(end.ranks?.[p]) }));
  const won = [0, 0, 0], shown = [null, null, null];
  (end.won || []).forEach((x, p) => { won[seat(p)] = x; });
  others.forEach(p => { shown[seat(p)] = CARDS(deal.cards[p]); });
  // what the two others did after the answer: "BB calls, BTN folds."
  const said = STREETS.flatMap(key => hand[key].slice((answer[key] || []).length)).filter(s => s.p !== hand.hero);
  const takes = [deal.hero, ...others].filter(p => end.won?.[p] > 0.005);
  const what = p => `${name(p)} ${p === deal.hero ? 'win' : 'wins'} ${num(end.won[p])} bb`;
  const even = takes.length > 1 && takes.every(p => Math.abs(end.won[p] - end.won[takes[0]]) < 0.005);
  const result = end.kind === 'out' ? `You are out, and ${others.map(name).join(' and ')} play on`
    : even ? `${takes.map(name).join(' and ')} share the pot of ${num(takes.reduce((a, p) => a + end.won[p], 0))} bb`
      : takes.map(what).join(', ');
  return {
    text: `${said.length ? `${told(said, hand)}. ` : ''}${result}. ${hold[0].who} had`,
    cards: hold[0].cards, rank: hold[0].rank, more: hold[1],
    hand: { ...hand, end: { shown, won, runs: [] } },
  };
}

// --------------------------------------------------------------- the round --

const shuffle = (list, rnd) => {
  const out = [...list];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(rnd() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
};

const itemOf = (row, f) => ({ id: `${row.session || ''}|${f.id}|${f.k}`, row, k: f.k, f });

/** A played decision that can be asked again: more than one action, and what
 *  each is worth (an old check may lack it). */
const asks = (row, f) => {
  const d = row.entries[f.k]?.d;
  return row.hand.cards?.length === 2 && d?.actions?.length > 1 && Array.isArray(d.evs) && d.evs.some(Number.isFinite);
};

// `n` of these played decisions: the ones that cost chips for a little more
// than half, the rest ones the user got right in the same spots; what was
// dealt lately (`seen`) only when the others run out.
function draw(bad, good, n, seen, rnd) {
  const some = (list, old) => shuffle(list.filter(x => seen.has(x.id) === old), rnd);
  const missed = some(bad, false), right = some(good, false);
  const out = missed.splice(0, Math.ceil(n * 0.6));
  out.push(...right.splice(0, n - out.length));
  for (const list of [missed, some(bad, true), some(good, true)]) out.push(...list.slice(0, n - out.length));
  return shuffle(out, rnd);
}

/** A round for one leak: decisions of its spot, the leak's own mistakes
 *  mixed with ones the user got right there. */
export function leakRound(rows, leak, { n = ROUND, seen = new Set(), rnd = Math.random } = {}) {
  const bad = [], good = [];
  for (const row of rows) {
    if (!row.any) continue;
    for (const f of factsOf(row)) {
      if (f.where.spot !== leak.where || !f.kinds.has(leak.kind) || !asks(row, f)) continue;
      if (f.loss > 0) { if (leakKey(f) === leak.key) bad.push(itemOf(row, f)); }
      else if (f.mix) good.push(itemOf(row, f));
    }
  }
  return draw(bad, good, n, seen, rnd);
}

/** A round out of all the leaks, the costly mistakes more likely. */
export function mixRound(rows, leaks, { n = ROUND, seen = new Set(), rnd = Math.random } = {}) {
  const spots = new Set(leaks.map(l => l.where)), bad = [], good = [];
  for (const row of rows) {
    if (!row.any) continue;
    for (const f of factsOf(row)) {
      if (!spots.has(f.where.spot) || !asks(row, f)) continue;
      if (f.loss > 0) bad.push(itemOf(row, f));
      else if (f.mix) good.push(itemOf(row, f));
    }
  }
  // the costliest three rounds' worth of mistakes, so small ones do not crowd them out
  bad.sort((a, b) => b.f.loss - a.f.loss);
  const top = bad.filter(x => !seen.has(x.id)).slice(0, n * 3);
  return draw(top.length ? top : bad, good, n, seen, rnd);
}

const DID = { fold: ['fold', 'folds'], check: ['check', 'checks'], call: ['call', 'calls'], bet: ['bet', 'bets'], raise: ['raise', 'raises'], jam: ['all-in', 'all-ins'] };

/**
 * A round in numbers: `items` with their answers, each `{ grade, answers:
 * [{ g, hand, k }] , was }` (`g` the graded decision, `was` what the same
 * hand cost at the table, null for a dealt one).
 * `{ done, right, small, big, lost, was, off, bare, misses, pattern }` (`off`:
 * answers the solve has no price for, `bare`: ones in a spot too big to price); `pattern` is a
 * sentence about what most misses have in common, or ''.
 */
export function roundSum(items) {
  const done = items.filter(x => x.answers?.length);
  const misses = [];
  let lost = 0, was = null, off = 0, bare = 0;
  for (const x of done) {
    if (Number.isFinite(x.was)) was = (was || 0) + x.was;
    for (const a of x.answers) {
      lost += counted(a.g);
      if (a.g.off) off++;
      else if (a.g.unpriced) bare++;
      if (gradeOf(a.g) !== 'ok') misses.push({ item: x, ...a, loss: counted(a.g) });
    }
  }
  misses.sort((a, b) => b.loss - a.loss);
  const count = g => done.filter(x => x.grade === g).length;
  return { done: done.length, off, bare, right: count('ok'), small: count('sm'), big: count('bg'), lost, was, misses, pattern: patternOf(misses) };
}

function patternOf(misses) {
  if (misses.length < 3) return '';
  const most = list => {
    const by = new Map();
    list.forEach(x => by.set(x, (by.get(x) || 0) + 1));
    return [...by].sort((a, b) => b[1] - a[1])[0];
  };
  const did = m => m.g.actions[m.g.chosen].kind;
  const [kind, n] = most(misses.map(did));
  if (n < 3 || n / misses.length < 0.6 || !DID[kind]) return '';
  const held = m => (contexts(m.hand)[m.k]?.held || '').split(', with ')[1] || '';
  const [what, h] = most(misses.filter(m => did(m) === kind).map(held));
  const same = what && h / n >= 0.6 && h >= 3;
  const count = same ? h : n;
  return `${count === misses.length ? `All ${count} of` : `${count} of`} your ${count === misses.length ? '' : `${misses.length} `}misses were ${DID[kind][1]}${same ? ` with ${what}` : ''}.`;
}

/** The line a finished round leaves in LATELY. */
export function roundRecord(round, sum) {
  return {
    id: round.id, at: round.at, kind: round.kind, title: round.title, board: round.board || [], who: round.who || '',
    hands: sum.done, right: sum.right, small: sum.small, big: sum.big,
    lost: Math.round(sum.lost * 1000) / 1000, was: sum.was == null ? null : Math.round(sum.was * 1000) / 1000,
  };
}
