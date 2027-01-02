// My Hands: the ODDS of one of the user's decisions after the flop, in the
// opened hand. Four known numbers and the sums behind them:
//   facing a bet
//     pot odds   call ÷ (pot + call): the share of the pot with the call in
//                it that the call has to get back; beside the sum the same
//                price as betting odds, pot ÷ call to 1
//     equity     how often the user's cards win against what the other
//                player bets with, if no more chips went in (`d.eq`)
//     EQR        the share of that equity the call turns into chips. The
//                call is worth  got × (pot + call) − call  to the cards, so
//                got = (call − fold + call) ÷ (pot + call)  and EQR = got ÷
//                equity. Written this way the three numbers close: the call
//                beats the fold by (got − pot odds) × (pot + call), exactly.
//                On the river or when the call is all-in no betting is left,
//                so it is 100% less rake, and the row and its tip say that.
//     MDF        pot before the bet ÷ (that pot + the bet): how much of the
//                RANGE has to continue so that a bet with any two cards does
//                not profit, beside how much of it the solve continues
//   a bet or raise that is a bluff (the user's own, or one the solve makes
//   with their cards)
//     folds needed   risk ÷ (risk + pot): how often it has to get a fold to
//                    break even with no chance when called, beside how often
//                    the solve's other player folds to it (`d.folds`)
//   no bet to call (checked to, or first to act)
//     equity     the user's cards against what the other player brings here
//     EQR        what the cards earn from the pot by the solve's best play,
//                as a share of what the equity alone would be worth:
//                EV ÷ (equity × pot). Browse's EQR for one hand, and the
//                call's EQR above with nothing to call (`freeOdds`)
// The amounts come from the hand as it was played (`replayFrames`), the
// values from the decision the hands worker kept (`evs`, `freqs`, `eq`,
// `folds`; hands.rs). A hand checked before the worker kept `eq` and `folds`
// (server level 28) shows the sums that need neither. After the flop. While
// three players are in there is no MDF (two share the defending), the
// equity is against both, and a bluff has to get two folds. A decision the check did not reach still faces a bet with a price:
// `bareOdds` gives the sums that need no solve, and where the check ended at
// a bet the solve hardly makes, the user's equity against everything the
// other player held before it (the cut's `eq`, server level 40).
// With tournament payouts or a side game (`evMode` of `spot`, what the flop was
// solved as) a pot is worth more or less than the chips in it, and the values
// know that. The worker then keeps what chips are worth at the decision
// (`d.prices`, in the units of the values): for the chips of each action what
// they cost when they are lost, and what the pot they are in is worth; `faced`
// the same for the bet faced, to the player who made it; `pot` what the pot is
// worth now. What a call, a bluff or a range needs is the one over the other,
// as in chips it is the call over the pot, so the numbers close as they do
// there. Each sum says what it is in chips as well. A hand checked before they
// were kept (`PRICES_LEVEL`), and a game with a prize for 7-2, shows the sums
// in chips, under that name and without the line they would be read against.
// Pure: `node tools/test_hand_odds.mjs`.

import { replayFrames } from './hand_replay.js';
import { evMode, evTip, NO_EQR } from './postflop_ev.js';
import { num } from './hand_words.js';
import { bestAction, mixOf, inTheMix, MIXED } from './hand_check.js';
import { decisionWhy } from './hand_why.js';
import { PLAYED, storyGroup, sortOf } from './why.js';
import { classify } from './classify.js';
import { SUIT_GLYPH, cardFromString } from './cards.js';

const LOUD = a => a?.kind === 'bet' || a?.kind === 'raise';
/** A whole percent: "29%". */
export const pct = x => `${Math.round(x * 100)}%`;
/** A percent with one decimal, for a difference of two: "2.3%". */
const pct1 = x => `${(x * 100).toFixed(1)}%`;
const r1 = x => Math.round(x * 10) / 10;
const signed = (x, digits = 1) => `${x > 0 ? '+' : x < 0 ? '−' : ''}${Math.abs(x).toFixed(digits)}`;

/**
 * The money at the user's `k`-th decision of a hand (the k-th entry of
 * `timeline(hand)`), as it stood when they acted, or null when the hand has
 * no such decision:
 *   pot      everything in the middle and in front of the players
 *   call     what there is to call (0 when nothing is bet)
 *   bet      the chips the other player put in with the bet or raise faced
 *   before   the pot before that bet
 *   mine     what the user has in front of them on this street
 *   room     the most the user can put in on top of that and still be called
 *   who      the seat that bet, -1 when nothing is faced; `other` the
 *            other player still in, whoever bet (of several the one that
 *            bet); `others` all of them, `behind` whether one of them still
 *            has to answer the bet when the user has called it; `sidePot` one
 *            of them is all-in for less than the user has to match, so part of
 *            the pot is played for without them
 *   raise    that bet was a raise, `to` what it raised to
 *   into     how many players that bet had to get past, the user among them
 *   share    that bet or raise as a share of the pot, as it was made
 *            (`potShare`; null when nothing is faced)
 *   did      the chips the user's own bet or raise put in at this decision
 *            (0 for a fold, check or call)
 *   over     the part of that bet the user has too few chips to call; it
 *            is in none of the amounts above (`to` + `over` is what the
 *            other player really raised to)
 *   checked  with nothing to call: the other players who checked to the
 *            user on this street, in the order they did; `last` nobody acts
 *            after the user on this street (a check by them ends its betting)
 *   street   the street of the decision; `players` how many are still in,
 *            the user among them; `stuck` one of three or more is all-in, so
 *            no bet can win the whole pot at once
 * A bet bigger than the user can call counts as far as they can call it: the
 * rest goes back whatever they do (or, with a third player in who can call
 * it, is played for without the user).
 */
export function moneyAt(hand, k) {
  const frames = replayFrames(hand);
  const at = frames.findIndex(f => f.mine === k);
  if (at < 1) return null;
  const f = frames[at - 1], me = hand.hero;
  const mine = f.put[me];
  const top = Math.max(...f.put);
  const cap = mine + f.stacks[me];
  const call = Math.min(top - mine, f.stacks[me]);
  const over = top - mine - call;
  // the bet faced: the last bet or raise of the street by someone else
  let who = -1, bet = 0, raise = false, to = 0, share = null, into = 0;
  const acted = [];
  for (let i = at - 1; i > 0 && frames[i].street === f.street && !frames[i].deal; i--) {
    const s = frames[i].step;
    if (s && (s.a === 'bet' || s.a === 'raise')) {
      if (s.p !== me && call > 0) { who = s.p; bet = frames[i].added - over; raise = s.a === 'raise'; to = s.to - over; share = frames[i].share; into = frames[i - 1].live.filter(Boolean).length - 1; }
      break;
    }
    if (s && s.p !== me && f.live[s.p]) acted.unshift(s.p);
  }
  const quiet = !(call > 0);
  const pot = f.pot + f.put.reduce((a, b) => a + Math.min(b, cap), 0);
  // the other players still in, and what the deepest of them can call
  const others = f.live.map((on, i) => (on && i !== me ? f.put[i] + f.stacks[i] : -1));
  const room = Math.max(0, Math.min(f.stacks[me], Math.max(...others) - mine));
  const other = who >= 0 ? who : f.live.findIndex((on, i) => on && i !== me);
  const own = frames[at].step;
  const did = own && (own.a === 'bet' || own.a === 'raise') ? frames[at].added : 0;
  return {
    pot, call, bet, before: pot - bet, mine, room, who, other, raise, to, did, share, into, over: who >= 0 && over > 0.005 ? over : 0,
    street: f.street, players: f.live.filter(Boolean).length,
    others: f.live.map((on, i) => (on && i !== me ? i : -1)).filter(i => i >= 0),
    behind: call > 0 && f.live.some((on, i) => on && i !== me && f.stacks[i] > 0.005 && f.put[i] < top - 0.005),
    sidePot: call > 0 && f.live.some((on, i) => on && i !== me && f.stacks[i] <= 0.005 && f.put[i] < Math.min(top, cap) - 0.005),
    stuck: f.live.filter(Boolean).length > 2 && f.live.some((on, i) => on && i !== me && !(f.stacks[i] > 0.005)),
    checked: quiet ? acted : [],
    last: quiet && f.live.every((on, i) => !on || i === me || acted.includes(i) || !(f.stacks[i] > 0.005)),
  };
}

/** A decision after the flop that the worker priced. */
const priced = d => !!d && d.street !== 'pre' && Array.isArray(d.actions) && d.actions.length > 1;

/** The server level whose check keeps, with each decision after the flop,
 *  the user's equity and how often the other player folds to each bet. */
export const ODDS_LEVEL = 28;
/** The server level whose check keeps what chips are worth at a decision of a
 *  tournament hand or a side game (`d.prices`). */
export const PRICES_LEVEL = 95;

/** Such a decision, checked before the worker kept the user's equity and the
 *  other player's folds, or what chips are worth (`spot`, with payouts or a
 *  side game): the hand's flop has to be solved again for them. */
export function lacksOdds(d, spot) {
  return priced(d) && (!('eq' in d) || (!('prices' in d) && !!evMode(spot) && !spot.seven_deuce));
}

/** The level of the server that keeps what `lacksOdds` finds missing. */
export const oddsLevel = d => ('eq' in d ? PRICES_LEVEL : ODDS_LEVEL);

/** How often chips put in have to win, by what they are worth: what they cost
 *  when they are lost ÷ what the pot they are in is worth. null without it. */
export const needs = price => (price?.[0] > 0 && price[1] > 0 ? price[0] / price[1] : null);

/** What a sum comes to in chips, and what the prizes or the side game make of
 *  it: "25% in chips, +6% for the prizes". The difference is that of the two
 *  numbers as they are read. */
export const inChips = (chips, real, mode) => {
  const by = Math.round(real * 100) - Math.round(chips * 100);
  return `${pct(chips)} in chips, ${by ? `${by > 0 ? '+' : '−'}${Math.abs(by)}% for` : 'the same with'} ${mode?.adds ?? 'the prizes'}`;
};

/** An action whose line the solve was trained on: the range takes it often
 *  enough, or it is the user's own (solved on by the worker). A fold has no
 *  line. */
const solved = (d, a) => a === d.chosen || d.actions[a]?.kind === 'fold' || (d.freqs?.[a] || 0) >= PLAYED;

/**
 * Pot odds, equity and EQR of the call the user faces, or null when they
 * face no bet:
 *   pot, call   the pot with the bet in it, and the price
 *   chips       call ÷ (pot + call)
 *   odds        how often the call has to win: the same, or with payouts or a
 *               side game what it costs ÷ what the pot is worth (`price`)
 *   eq          the cards' equity (null: not kept, see lacksOdds)
 *   gain        what the call earns the cards more than the fold, in bb
 *               (null when the solve has no value for the call)
 *   got         the share of the pot with the call in it that the call
 *               brings back: (gain + call) ÷ (pot + call), or by the price
 *               (gain + cost) ÷ worth; null where there is none and the pot
 *               is not worth its chips
 *   eqr         got ÷ eq
 */
export function callOdds(d, m, spot) {
  if (!priced(d) || !m || !(m.call > 0)) return null;
  const call = d.actions.findIndex(a => a.kind === 'call'), fold = d.actions.findIndex(a => a.kind === 'fold');
  if (call < 0) return null;
  const total = m.pot + m.call;
  const eq = Number.isFinite(d.eq) ? d.eq : null;
  const ev = a => (a >= 0 && Number.isFinite(d.evs?.[a]) ? d.evs[a] : null);
  const gain = solved(d, call) && ev(call) != null && ev(fold) != null ? ev(call) - ev(fold) : null;
  const chips = m.call / total, need = needs(d.prices?.actions?.[call]), price = need == null ? null : d.prices.actions[call];
  const got = gain == null ? null : price ? (gain + price[0]) / price[1] : evMode(spot) ? null : (gain + m.call) / total;
  return {
    pot: m.pot, call: m.call, total, chips, odds: need ?? chips, price, eq, gain, got,
    eqr: got != null && eq > 0.005 ? got / eq : null,
  };
}

/**
 * Equity and EQR where the user has no bet to call, or null when they face
 * one or the cards' equity was not kept (`lacksOdds`):
 *   pot     the pot
 *   eq      the cards' equity against what the other player brings here
 *   best    the action the solve likes best with these cards (the user's own
 *           when the solve takes it with them as well), `ev` what it earns
 *           them from the pot in bb (a fold now is 0; null when the solve
 *           has no value, or the pot is not worth its chips and nobody
 *           kept what it is worth)
 *   worth   what the pot is worth, where that is not its chips (else null)
 *   got     `ev` as a share of that or of the pot, by the solve's own pot (the
 *           played one can be a little off it)
 *   eqr     got ÷ eq: Browse's EQR (EV ÷ (equity × pot)) for this one hand,
 *           and `callOdds`' with nothing to call
 */
export function freeOdds(d, m, spot) {
  // (a tree with no bet for the user here has the check alone: the cards are
  // worth what that check earns, so it counts though nothing is compared)
  if (!d || d.street === 'pre' || !m || m.call > 0 || !Number.isFinite(d.eq)) return null;
  if (!Array.isArray(d.actions) || !d.actions.some(a => a.kind === 'check')) return null;
  // the solve's best action with these cards; the user's own where the solve
  // takes it with them too (the two are then worth the same, to its accuracy)
  const worth = d.prices?.pot > 0 ? d.prices.pot : null;
  const top = evMode(spot) && !worth ? -1 : bestAction(d, PLAYED);
  const best = top >= 0 && inTheMix(d) && Number.isFinite(d.evs?.[d.chosen]) ? d.chosen : top;
  const ev = best >= 0 && Number.isFinite(d.evs?.[best]) ? d.evs[best] : null;
  const pot = worth ?? (d.pot > 0 ? d.pot : m.pot);
  const got = ev != null && pot > 0 ? ev / pot : null;
  return { pot: m.pot, eq: d.eq, best, ev, worth, got, eqr: got != null && d.eq > 0.005 ? got / d.eq : null };
}

/**
 * MDF against the bet the user faces, or null when they face none or it was
 * made into another player too, folded by now or not: the two defend together:
 *   chips      before ÷ (before + bet)
 *   mdf        the same, or by what the bet costs the player who made it and
 *              what the pot is worth to them (`paid`)
 *   defends    how much of the user's range the solve continues with here
 *              (`calls` + `raises`)
 */
export function mdfOf(d, m) {
  if (!priced(d) || !m || m.into > 1 || !(m.call > 0) || !(m.bet > 0) || !(m.before > 0)) return null;
  const share = kinds => d.actions.reduce((s, a, i) => s + (kinds.includes(a.kind) ? d.freqs?.[i] || 0 : 0), 0);
  const calls = share(['call']), raises = share(['raise', 'bet']);
  const chips = m.before / (m.before + m.bet), need = needs(d.prices?.faced);
  return { bet: m.bet, before: m.before, chips, mdf: need == null ? chips : 1 - need, paid: need != null, defends: calls + raises, calls, raises };
}

/** Under this equity a hand with no pair is behind the range it bets into:
 *  an even share of the pot. */
const weak = players => 1 / Math.max(2, players || 2);
// The kind of a bet that has no WHY split to read it from: by what the cards
// are on the board and how they stand against the other player's range.
function plainKind(d, cards, players) {
  if (cards?.length !== 2 || !Array.isArray(d.board)) return null;
  const sort = sortOf(storyGroup(classify(d.board.map(cardFromString), cardFromString(cards[0]), cardFromString(cards[1]))));
  if (sort === 'made' || (Number.isFinite(d.eq) && d.eq >= weak(players))) return null;
  return { main: sort === 'draw' && d.board.length < 5 ? 'semi' : 'bluff', second: null };
}

const isBluff = kind => !!kind && [kind.main, kind.second].some(k => k === 'bluff' || k === 'semi');

/**
 * The bets and raises at a decision that are bluffs with the user's cards:
 * their own when they made one, and each one the solve makes with those
 * cards (the best action, or 5% of the mix and more). What kind of bet an
 * action is comes from its WHY split against the check, call or fold (`why`,
 * `whys`); for a size that has no split of its own, from the user's own bet.
 * Where the solve bets its whole range there is no split at all (no solved
 * check to compare with): a bet with no pair or better that is behind the
 * other player's range (equity under an even share) is a bluff then, a draw's a
 * semi-bluff.
 * Two at most, the user's own first:
 *   a, label   the action
 *   mine       the user made it
 *   risk       the chips it puts in now
 *   pot        what it wins when the other player folds
 *   chips      risk ÷ (risk + pot)
 *   needs      how often that has to happen: the same, or by what the bet costs
 *              and what the pot is worth (`paid`)
 *   folds      how often the solve's other player folds to it (of two, both)
 *              against these cards (null: not kept, or nobody was trained on the reply)
 *   semi       the hand can still win when called, so it needs less
 */
export function bluffsOf(d, m, cards) {
  if (!priced(d) || !m || m.stuck) return [];
  const splits = [...(Array.isArray(d.whys) ? d.whys : []), d.why].filter(w => Array.isArray(w?.parts) && LOUD(d.actions[w.target]));
  const kindOf = a => {
    const mine = splits.filter(w => w.target === a && !LOUD(d.actions[w.base]));
    // the check or call it is compared with says most; a fold will do
    const w = mine.find(x => d.actions[x.base].kind !== 'fold') || mine[0];
    return w ? decisionWhy(d, cards, w)?.kind : null;
  };
  const own = (LOUD(d.actions[d.chosen]) ? kindOf(d.chosen) : null) || (splits.some(w => !LOUD(d.actions[w.base])) ? null : plainKind(d, cards, m.players));
  const mix = mixOf(d), best = bestAction(d, PLAYED);
  const out = [];
  d.actions.forEach((a, i) => {
    if (!LOUD(a) || !solved(d, i)) return;
    const mine = i === d.chosen;
    if (!mine && i !== best && !((mix?.[i] || 0) >= MIXED)) return;
    const kind = kindOf(i) || own;
    if (!isBluff(kind)) return;
    // the user's own bet is the chips they really put in: the solve's size
    // for it is the nearest one its tree has, a little off (a bet of 36.4% of
    // the pot is solved as 36%, and the raise over it moves with it)
    const risk = Math.min(mine && m.did > 0 ? m.did : a.amount - m.mine, m.room);
    if (!(risk > 0) || !(m.pot > 0)) return;
    const folds = Number.isFinite(d.folds?.[i]) ? d.folds[i] : null;
    const chips = risk / (risk + m.pot), need = needs(d.prices?.actions?.[i]);
    out.push({ a: i, label: a.label, mine, best: i === best, risk, pot: m.pot, chips, needs: need ?? chips, paid: need != null, folds, semi: kind.main === 'semi' || (kind.main !== 'bluff' && kind.second === 'semi') });
  });
  out.sort((x, y) => y.mine - x.mine || y.best - x.best || (mix?.[y.a] || 0) - (mix?.[x.a] || 0));
  return out.slice(0, 2);
}

/** The same price as betting odds: the pot to the call, as "4:1". */
const toOne = x => `${Math.round(x * 10) / 10}:1`;

/** The bet or raise the user faces, as the block's heading: "HJ bets 9 into
 *  15 (60%)". A bet for more than the user has is told as it was made, with
 *  its share of the pot as it was made and the part that counts: "(400%, 60
 *  effective)". */
function facedHead(m, they) {
  const notes = [Number.isFinite(m.share) ? `${Math.round(m.share * 100)}%` : '', m.over > 0 ? `${num(m.raise ? m.to : m.bet)} effective` : ''].filter(Boolean);
  const counts = notes.length ? ` (${notes.join(', ')})` : '';
  return (m.raise ? `${they} raises to ${num(m.to + m.over)}` : `${they} bets ${num(m.bet + m.over)} into ${num(m.before)}`) + counts;
}

/** The server level whose check keeps, where it ends at a bet of the other
 *  player that the solve hardly makes, the user's equity against everything
 *  that player held before it (the cut's `eq`). */
export const CUT_EQ_LEVEL = 40;

/** The check ended at the bet this entry answers, before the worker kept the
 *  user's equity there: solving the hand's flop again adds it. `e`: the k-th
 *  entry of `timeline(hand)`, with the cut on it (`rowsOf`). */
export function lacksCutEq(hand, k, e) {
  if (!e || e.d || !e.cut || 'eq' in e.cut) return false;
  const m = moneyAt(hand, k);
  return !!m && m.call > 0 && m.who >= 0 && m.street === e.cut.street;
}

const TIPS = {
  eqAll: 'The solve hardly ever makes this bet, so it cannot say which hands make it. This is how often your two cards win against every hand the solve’s other player gets to this point with, before the bet, if the rest of the board were dealt with no more betting. A tie counts as half. Against a player who only bets like this with strong hands you have less than this. Against one who also does it with draws and bluffs you can have more.',
  mdfBare: 'Minimum defence frequency. If your whole range folded more often than this allows, the other player would profit by betting any two cards. It is about your range, not this one hand, and it is only the sum: this decision was not solved, so there is no solve to compare it with.',
  odds: 'What the call costs as a share of the pot with your call in it. The call pays when it gets you back more than this share of that pot. At the end of the line the same price as betting odds, the pot to your call: at 4:1 you win 4 for each 1 you put in.',
  eq: 'How often your two cards win against every hand the solve’s other player has here, if the rest of the board were dealt with no more betting. A tie counts as half.',
  eqMore: 'How often your two cards win against everything the solve’s other players have here, if the rest of the board were dealt with no more betting. A tie counts for your share of it.',
  eqAllMore: 'The solve hardly ever makes this bet, so it cannot say which hands make it. This is how often your two cards beat everything the solve’s other players get to this point with, before the bet, if the rest of the board were dealt with no more betting. Against a player who only bets like this with strong hands you have less than this.',
  bluffMore: 'A bet with no chance when called breaks even when everybody folds this often: it risks the bet to win the pot. A hand that can still win when called, such as a draw, needs fewer folds. Beside it, how often all of the solve’s other players fold to this bet when you hold these cards.',
  eqr: 'Equity realization. The betting still to come changes what your equity is worth: you can be bet off the best hand, and you can win more when you hit. EQR is the share of your equity that calling turns into chips, by the solve’s play from here on. All-in or on the river after your call nothing is left to come, and it is 100% less rake.',
  eqrMore: 'Equity realization. The betting still to come changes what your equity is worth: you can be bet off the best hand, and you can win more when you hit or when another player calls behind you. EQR is the share of your equity that calling turns into chips, by the solve’s play from here on.',
  eqrClosed: 'Equity realization: the share of your equity that calling turns into chips. No betting is left after this call, so you get all of your equity: 100%, less rake in a game that takes it.',
  eqrRake: (rake, pot) => `Equity realization: the share of your equity that calling turns into chips. No betting is left after this call, so you get all of your equity. It is under 100% here only because of rake: about ${num(rake)} bb of the ${num(pot)} bb pot goes to rake.`,
  eqrSide: 'Equity realization: the share of your equity that calling turns into chips. No betting is left after this call, but one player is all-in for less than the bet. Your equity is against both of them and decides the main pot. The side pot is between you and the other player, and you can win it even when you lose the main pot. So before rake EQR can be over 100%.',
  eqrFree: rake => 'Equity realization. With no bet to call, this is what your cards earn from the pot by the solve’s best play, as a share of what their equity alone is worth: EV ÷ (equity × pot), the same EQR as in Browse. Over 100%: the betting to come earns them more than their equity, by getting paid, by folds, or by acting last. Under 100%: it costs them, because they can be bet off the best hand or pay off a better one.' + (rake ? ' Rake comes off it too.' : '') + ' Facing a bet, ODDS measures the same for the call, with the call counted into the pot.',
  eqrFreeClosed: 'Equity realization: what your cards earn from the pot as a share of what their equity alone would be worth. The solve checks these cards, and the check ends the hand, so you get all of your equity: 100%, less rake in a game that takes it.',
  eqrFreeRake: (rake, pot) => `Equity realization: what your cards earn from the pot as a share of what their equity alone would be worth. The solve checks these cards, and the check ends the hand, so you get all of your equity. It is under 100% here only because of rake: about ${num(rake)} bb of the ${num(pot)} bb pot goes to rake.`,
  net: 'What you get less what you need, as a share of the pot with your call in it, is what the call earns more than the fold. The same difference as in the list above.',
  mdf: 'Minimum defence frequency. If your whole range folded more often than this allows, the other player would profit by betting any two cards. It is about your range, not this one hand. A solve can defend less (the bettor’s range is strong, or rake) or more (a bluff that is called still has outs).',
  bluff: 'A bet with no chance when called breaks even when it gets a fold this often: it risks the bet to win the pot. A hand that can still win when called, such as a draw, needs fewer folds. Beside it, how often the solve’s other player folds to this bet when you hold these cards.',
  needs: mode => 'How often the call has to win to earn as much as the fold: what losing these chips costs you, as a share of what winning the pot is worth over giving it up. ' + (mode.adds === 'the prizes'
    ? 'The line has the pot odds in chips and what the prizes add to them. Tournament players call that the risk premium: chips you lose are worth more than chips you win. A bounty you can win takes it down.'
    : 'The line has the pot odds in chips and what the side game makes of them: winning the pot also decides what you win or pay in it.'),
  paid: mode => `Counted with ${mode.adds} here: by what the chips cost when they are lost and what the pot is worth when it is won. The line has the sum in chips as well.`,
  eqrPaid: mode => `Equity realization, counted with ${mode.adds}. The betting still to come changes what your equity is worth: you can be bet off the best hand, and you can win more when you hit. EQR is the share of your equity that this play turns into what the pot is worth, by the solve’s play from here on. ${mode.adds === 'the prizes'
    ? 'With no betting left it is about 100%, unless you often split the pot: getting half of it is worth more than half of winning it all. Where the winner takes a bounty too it can be worth less.'
    : 'With no betting left it is about 100%, less rake in a game that takes it. Where you often split the pot it can be over or under that, because a split is not half a win in the side game.'}`,
  netPaid: 'What you get less what you need, as a share of what the pot is worth, is what the call earns more than the fold. The same difference as in the list above.',
};

/** What a pot is worth, in words: "a pot worth 15 ICM bb". */
const worthWords = (x, mode) => (mode.adds === 'the prizes' ? `a pot worth ${num(x)} ICM bb` : `a pot worth ${num(x)} bb with the side game`);

// Without what chips are worth (`d.prices`) the chip odds remain useful with
// prizes or a side game, but a marker at that price would suggest it was also
// the break-even point in EV.
function chipBenchmarks(rows) {
  for (const r of rows) {
    if (r.paid) continue;
    if (r.key === 'odds') {
      r.label = 'Chip odds';
      r.tip = 'What the call costs as a share of the chips in the pot after calling. ' + NO_EQR;
    } else if (r.key === 'eq') {
      r.mark = null;
    } else if (r.key === 'mdf' || r.key === 'bluff') {
      r.label = r.key === 'mdf' ? 'Chip MDF' : 'Bluff (chips)';
      r.tip = 'A chip benchmark only. Payouts or side payments can change the break-even point.';
      r.mark = r.over = null;
    }
  }
}

/** The row of what a call has to win: the pot odds, or where chips have a
 *  price of their own (`need`) what it takes by that. */
function callRow(m, chips, need, mode) {
  const sum = `${num(m.call)} to call ÷ (${num(m.pot)} pot + ${num(m.call)} call)`;
  const row = { key: 'odds', label: 'Pot odds', value: pct(need ?? chips), fill: need ?? chips, mark: null, over: null, paid: need != null };
  return need == null ? { ...row, tip: TIPS.odds, text: `${sum} · ${toOne(m.pot / m.call)}` }
    : { ...row, label: 'Call needs', tip: TIPS.needs(mode), text: `${sum} = ${inChips(chips, need, mode)}` };
}

/** How much of a range has to go on against the bet faced, as a sum in chips. */
const mdfSum = m => `${num(m.before)} pot ÷ (${num(m.before)} + ${num(m.bet)} ${m.raise ? 'raise' : 'bet'})`;

/**
 * Everything the ODDS block of a decision shows, or null when there is
 * nothing to show: `{ head, rows, held, free }` (`held`: the user's cards as
 * the texts write them, for a page that draws cards its own way; `free`: no
 * bet to call, the equity and EQR rows are `freeOdds`') with rows of
 *   key     'odds' | 'eq' | 'eqr' | 'net' | 'mdf' | 'bluff'
 *   label   the row's name, `value` its number as text
 *   fill    0..1, the bar; `mark` 0..1, the line on it the bar is read against
 *   over    the bar clears the mark (null: nothing to clear)
 *   text    the sum behind the number, `tip` the name in plain words
 *   paid    counted with the prizes or the side game, not in chips
 * `hand`: the played hand, `k` the decision's place in `timeline(hand)`, `d`
 * the checked decision.
 */
export function oddsOf(hand, k, d, spot) {
  const mode = evMode(spot);
  // (what chips are worth is said of a spot with payouts or a side game only)
  if (!mode && d?.prices) d = { ...d, prices: null };
  const m = moneyAt(hand, k);
  if (!m || !(priced(d) || freeOdds(d, m, spot))) return null;
  const pos = p => hand.seats[p]?.pos || 'the other player';
  const they = pos(m.other), more = m.players > 2;
  // of several other players: the ones beside the bettor, and all of them
  const beside = m.others.filter(p => p !== m.other).map(pos).join(' and ');
  const all = m.others.map(pos).join(' and ');
  const held = (hand.cards || []).map(x => x[0] + (SUIT_GLYPH[x[1]] || x[1])).join('');
  const rows = [];
  let head = '';
  const c = callOdds(d, m, spot);
  if (c) {
    head = facedHead(m, they);
    const paid = !!c.price;
    rows.push(callRow(m, c.chips, paid ? c.odds : null, mode));
    if (c.eq != null) {
      rows.push({ key: 'eq', label: 'Equity', value: pct(c.eq), fill: c.eq, mark: c.odds, over: null, paid, tip: more ? TIPS.eqMore : TIPS.eq,
        text: `${held} against what ${they} ${m.raise ? 'raises' : 'bets'} with${more ? ` and what ${beside} ${m.others.length > 2 ? 'have' : 'has'}` : ''}, if no more chips went in` });
    }
    // between two players no betting is left on the river, or when the call puts the last chips in
    const done = !more && (m.street === 2 || m.call >= m.room - 0.005);
    if (c.eqr != null && paid) {
      // Equity counts a tie as half, but half the pot is not worth half of
      // winning it. With no betting left and no rake that is all that moves
      // EQR off 100%, and the row says so.
      const split = done && !(+spot?.rake_pct > 0) ? Math.round(c.eqr * 100) - 100 : 0;
      rows.push({ key: 'eqr', label: 'EQR', value: pct(c.eqr), fill: Math.max(0, Math.min(1, c.got)), mark: c.odds, over: c.got >= c.odds, paid, tip: TIPS.eqrPaid(mode),
        text: `${pct(c.eq)} equity × ${pct(c.eqr)} = ${pct(c.got)} of the pot’s worth${split ? `, as a split is worth ${split > 0 ? 'more' : 'less'} than half` : ' is what the call gets you'}` });
    } else if (c.eqr != null) {
      // On the river, or when the call puts the last chips in, no betting is
      // left that could change what the equity is worth: what is missing from
      // 100% is the rake, and the row says so (Matt, 2026-12-28).
      // (a third player may still answer the bet, or bet on beside an all-in;
      // one who is all-in for less leaves a side pot, which the equity against
      // both does not price)
      const last = m.street === 2 && !m.behind, sidePot = more && last && m.sidePot;
      const closed = done || (more && last && !sidePot);
      const raked = closed && +spot?.rake_pct > 0 && Math.round(c.eqr * 100) < 100;
      rows.push({ key: 'eqr', label: 'EQR', value: pct(c.eqr), fill: Math.max(0, Math.min(1, c.got)), mark: c.odds, over: c.got >= c.odds,
        tip: raked ? TIPS.eqrRake((1 - c.eqr) * c.total, c.total) : closed ? TIPS.eqrClosed : sidePot ? TIPS.eqrSide : more ? TIPS.eqrMore : TIPS.eqr,
        text: `${pct(c.eq)} equity × ${pct(c.eqr)}${raked ? ' after rake' : ''} = ${pct(c.got)} of the pot is what the call gets you` });
    }
    if (c.gain != null) {
      const more = Math.abs(c.gain) < (mode ? 0.005 : 0.05) ? 'calling and folding earn the same' : c.gain > 0 ? 'calling earns more' : 'folding earns more';
      const of = paid ? worthWords(c.price[1], mode) : `the ${num(c.total)} bb pot`;
      rows.push({ key: 'net', label: 'call − fold', value: signed(c.gain, mode ? 2 : 1), fill: null, mark: null, over: c.gain >= 0, tip: paid ? TIPS.netPaid : mode ? evTip(mode) : TIPS.net,
        // the difference of the two numbers as they are written, so the line adds up as read
        text: c.got == null ? `${more} · ${mode.units}` : `you get ${pct1(c.got)}, you need ${pct1(c.odds)}: ${signed(r1(c.got * 100) - r1(c.odds * 100))}% of ${of}, so ${more}` });
    }
    const f = mdfOf(d, m);
    if (f) {
      rows.push({ key: 'mdf', label: 'MDF', value: pct(f.mdf), fill: f.defends, mark: f.mdf, over: f.defends >= f.mdf, paid: f.paid, tip: f.paid ? `${TIPS.mdf} ${TIPS.paid(mode)}` : TIPS.mdf,
        text: `${mdfSum(m)}${f.paid ? ` = ${inChips(f.chips, f.mdf, mode)}` : ''} · the solve continues ${pct(f.defends)} of your range` });
    }
  }
  const w = c ? null : freeOdds(d, m, spot);
  if (w) {
    // who checked to the user, or nobody yet
    const quiet = m.checked.map(pos);
    head = `${quiet.length ? `${quiet.join(' and ')} ${quiet.length > 1 ? 'check' : 'checks'} to you` : 'you are first to act'}, pot ${num(w.pot)}`;
    const whole = quiet.length === m.others.length;
    rows.push({ key: 'eq', label: 'Equity', value: pct(w.eq), fill: w.eq, mark: null, over: null, tip: more ? TIPS.eqMore : TIPS.eq,
      text: `${held} against ${whole ? `what ${all} ${more ? 'check' : 'checks'} with` : `every hand ${all} ${more ? 'have' : 'has'} here`}, if no more chips went in` });
    if (w.eqr != null && w.worth) {
      const play = d.actions[w.best].kind === 'check' ? 'checking' : w.best === d.chosen ? `your ${d.actions[w.best].kind}` : d.actions[w.best].label;
      rows.push({ key: 'eqr', label: 'EQR', value: pct(w.eqr), fill: Math.max(0, Math.min(1, w.got)), mark: w.eq, over: w.got >= w.eq, paid: true, tip: TIPS.eqrPaid(mode),
        text: `${pct(w.eq)} equity × ${pct(w.eqr)} = ${pct(w.got)} of ${worthWords(w.worth, mode)}: ${play} earns ${num(w.ev)}` });
    } else if (w.eqr != null) {
      // A check that ends the hand leaves no betting that could change what
      // the equity is worth: what is missing from 100% is the rake, as after
      // a river call (one of three all-in leaves a side pot the equity
      // against both does not price, so nothing is claimed there)
      const closed = m.street === 2 && m.last && d.actions[w.best].kind === 'check' && !m.stuck;
      const raked = closed && +spot?.rake_pct > 0 && Math.round(w.eqr * 100) < 100;
      const play = d.actions[w.best].kind === 'check' ? 'checking' : w.best === d.chosen ? `your ${d.actions[w.best].kind}` : d.actions[w.best].label;
      rows.push({ key: 'eqr', label: 'EQR', value: pct(w.eqr), fill: Math.max(0, Math.min(1, w.got)), mark: w.eq, over: w.got >= w.eq,
        tip: raked ? TIPS.eqrFreeRake((1 - w.eqr) * w.pot, w.pot) : closed ? TIPS.eqrFreeClosed : TIPS.eqrFree(+spot?.rake_pct > 0),
        text: `${pct(w.eq)} equity × ${pct(w.eqr)}${raked ? ' after rake' : ''} = ${pct(w.got)} of the ${num(w.pot)} pot: ${play} earns ${num(w.got * w.pot)} bb` });
    }
  }
  for (const b of bluffsOf(d, m, hand.cards)) {
    const what = b.mine ? `your ${d.actions[b.a].kind}` : b.label;
    const reply = b.folds != null ? ` · the solve’s ${more ? `${all} ${m.others.length > 2 ? 'all' : 'both'} fold` : `${they} folds`} ${pct(b.folds)}` : '';
    const tip = more ? TIPS.bluffMore : TIPS.bluff;
    rows.push({ key: 'bluff', label: 'Bluff needs', value: pct(b.needs), fill: b.folds, mark: b.needs, over: b.folds != null ? b.folds >= b.needs : null, paid: b.paid, tip: b.paid ? `${tip} ${TIPS.paid(mode)}` : tip,
      text: `${what}: ${num(b.risk)} ÷ (${num(b.risk)} + ${num(b.pot)} pot)${b.paid ? ` = ${inChips(b.chips, b.needs, mode)}` : ' folds'}${reply}${b.semi ? ' · less with a draw' : ''}` });
  }
  if (!rows.length) return null;
  if (!head) head = mode && !rows.some(r => r.paid) ? `bluffing against ${all}` : `how often a bluff has to get ${more ? 'folds' : 'a fold'} from ${all}`;
  if (mode) chipBenchmarks(rows);
  return { head, rows, held, free: !!w };
}

/**
 * ODDS of a decision after the flop that was NOT checked, or null when the
 * user faces no bet there: the sums that need no solve, in the same shape as
 * `oddsOf`. The pot odds always; MDF against a bet into the user alone; and the equity
 * only where the check ended at the very bet faced (`e.cut`, the other
 * player's bet that the solve hardly makes): the user's cards against the
 * whole range that player had BEFORE the bet, which the row says, since no
 * solved range makes the bet. No EQR and no "call − fold": they need a solve
 * of what comes after. What chips are worth there is kept at that bet, too
 * (`e.cut.prices`); elsewhere a tournament's sums are in chips. `e`: the k-th
 * entry of `timeline(hand)`.
 */
export function bareOdds(hand, k, e, spot) {
  if (!e || e.d || e.street === 'pre') return null;
  const m = moneyAt(hand, k);
  if (!m || !(m.call > 0) || m.who < 0) return null;
  const they = hand.seats[m.who]?.pos || 'the other player';
  const held = (hand.cards || []).map(x => x[0] + (SUIT_GLYPH[x[1]] || x[1])).join('');
  const head = facedHead(m, they);
  // (`seat`: the flop was solved for its three players)
  const cut = e.cut && e.cut.street === m.street && (m.players === 2 || e.cut.seat != null) ? e.cut : null;
  const mode = evMode(spot), prices = mode && cut?.prices;
  // (the call is the first action that puts chips in)
  const chips = m.call / (m.pot + m.call), need = needs(prices?.actions?.find(Boolean)), paid = need != null;
  const rows = [callRow(m, chips, need, mode)];
  const all = m.others.map(p => hand.seats[p]?.pos || 'the other player').join(' and '), more = m.players > 2;
  if (cut && Number.isFinite(cut.eq)) {
    rows.push({ key: 'eq', label: 'Equity', value: pct(cut.eq), fill: cut.eq, mark: need ?? chips, over: null, paid, tip: more ? TIPS.eqAllMore : TIPS.eqAll,
      text: `${held} against every hand ${more ? `${all} have` : `${they} has`} here, not only those that ${m.raise ? 'raise' : 'bet'}` });
  }
  if (m.into === 1 && m.bet > 0 && m.before > 0) {
    const plain = m.before / (m.before + m.bet), lost = needs(prices?.faced), mdf = lost == null ? plain : 1 - lost;
    rows.push({ key: 'mdf', label: 'MDF', value: pct(mdf), fill: mdf, mark: null, over: null, paid: lost != null, tip: lost == null ? TIPS.mdfBare : `${TIPS.mdfBare} ${TIPS.paid(mode)}`,
      text: `${mdfSum(m)}${lost == null ? '' : ` = ${inChips(plain, mdf, mode)}`}` });
  }
  if (mode) chipBenchmarks(rows);
  return { head, rows, held, bare: true };
}

/** A sentence for a decision whose ODDS lack numbers the worker keeps now
 *  (`lacksOdds`), or ''. `canAdd`: the running server keeps them, so the
 *  button under the hand can get them; `whyToo`: the hand lacks WHY as well,
 *  and the note about that already says to press the button. `odds` is null
 *  where there is no bet to call and no bluff: the whole block is missing
 *  then. `spot`: what the flop was solved as. */
export function oddsNote(d, odds, { canAdd = true, whyToo = false, spot = null } = {}) {
  if (!lacksOdds(d, spot) || !canAdd || whyToo) return '';
  const free = !odds && d.actions.some(a => a.kind === 'check');
  if (!odds && !free) return '';
  if ('eq' in d) return `ODDS does not count ${evMode(spot).adds} yet: this hand was checked before it could. Press ODDS under the hand to work it out.`;
  const bluff = !!odds && odds.rows.some(r => r.key === 'bluff'), call = !!odds && odds.rows.some(r => r.key === 'odds');
  // (with a prize for 7-2 there is no EQR: what it adds to a pot hangs on the cards that win)
  const eqr = !spot?.seven_deuce;
  // with no bet to call the equity and EQR are missing beside a bluff row too
  const mine = call || free || d.actions.some(a => a.kind === 'check');
  if (mine && !eqr && !bluff) return 'ODDS: your equity was not kept when this hand was checked. Press ODDS under the hand to add it.';
  const what = [mine ? (eqr ? 'your equity and EQR' : 'your equity') : '', bluff ? 'how often the other player folds' : ''].filter(Boolean).join(' and ');
  return `ODDS: ${what} were not kept when this hand was checked. Press ODDS under the hand to add them.`;
}
