// My Hands: a played hand as a replay, one frame per action.
//
// Pure arithmetic and words, no page (`node tools/test_hand_replay.mjs`). A
// hand is what `hand_history.js` reads: seats in the order they act before
// the flop (so clockwise round the table), amounts in big blinds.
//  - `replayFrames(hand)`: the table after each action. Frame 0 is the deal,
//    and each later street starts with a frame for its cards. A frame of the
//    user's own action carries `mine`, the index of that decision in
//    `timeline(hand)` (hand_words.js), where the checker's verdict sits.
//    A hand whose ending the reader kept (`hand.end`) gets one last frame,
//    `end: true`: the pot paid out, the shown cards, what the user made.
//  - `endWords(hand, frame)`: that last frame in words, for the panel.
//  - `handNet(hand)`: what the hand did to the user's stack, for the list.
//  - `uncalled(frames, i)`: the part of a bet in a frame that nobody has the
//    chips to call.
//  - `seatSpots(n, hero)`: where each seat sits round the table, the user at
//    the bottom, the others clockwise from there.
//  - `stepWords(hand, frame)`: the frame in a few words ("BTN raises to 2.5").

import { num, potShare, shareText } from './hand_words.js';

const r4 = x => Math.round(x * 1e4) / 1e4;

/**
 * The frames of a hand:
 * `{ street, board, pot, put, stacks, live, step, deal, mine }`
 * - `street` 'pre' or 0 / 1 / 2; `board` the cards on the table;
 * - `pot` the money in the middle (antes and the streets before), `put` what
 *   each seat has in front of it on this street, `stacks` what it has behind;
 * - `live` who still has cards; `step` the action just made (`{ p, a, to,
 *   allin }`), null on a frame that only deals; `deal` true on such a frame;
 *   `added` the chips that action put in, `share` a bet or raise as a
 *   share of the pot (`potShare`, else null);
 * - `mine` the user's decision this frame shows, or -1.
 * The last frame of a hand with an ending has `end: true` and, by seat, `won`
 * (taken from the pot), `out` (paid for a cash-out), `back` (the part of a bet
 * nobody called) and `shown` (the cards turned over, else null); `net` is what the
 * user made in the hand, `rake` what the pot lost on the way (null when it
 * cannot be told). Its `stacks` are the ones the hand ended with.
 */
export function replayFrames(hand) {
  const anteOf = i => (hand.antes ? (hand.antes[i] || 0) : (hand.ante || 0));
  const stacks = hand.seats.map((s, i) => Math.max(0, s.stack - anteOf(i) - (hand.posts[i] || 0)));
  const live = hand.seats.map(() => true);
  let put = hand.seats.map((_, i) => hand.posts[i] || 0);
  let pot = hand.seats.reduce((s, _, i) => s + anteOf(i), 0);
  const frames = [];
  const keep = extra => frames.push({
    pot: r4(pot), put: put.map(r4), stacks: stacks.map(r4), live: [...live], step: null, deal: false, mine: -1, ...extra,
  });
  keep({ street: 'pre', board: [], deal: true });
  let mine = 0;
  const streets = [['pre', hand.pre], [0, hand.flop], [1, hand.turn], [2, hand.river]];
  for (const [street, steps] of streets) {
    if (street !== 'pre') {
      const board = hand.board.slice(0, 3 + street);
      if (board.length < 3 + street) break;
      // the part of a bet nobody called goes back, the rest goes to the middle
      const sorted = [...put].sort((a, b) => b - a);
      const cap = sorted[1] ?? sorted[0] ?? 0;
      put.forEach((x, i) => { stacks[i] += Math.max(0, x - cap); pot += Math.min(x, cap); });
      put = put.map(() => 0);
      keep({ street, board, deal: true });
    }
    const board = street === 'pre' ? [] : hand.board.slice(0, 3 + street);
    for (const s of steps) {
      let added = 0;
      const share = s.a === 'bet' || s.a === 'raise'
        ? potShare(s.to, Math.max(...put), put[s.p], pot + put.reduce((a, b) => a + b, 0)) : null;
      if (s.a === 'fold') live[s.p] = false;
      else if (s.to != null) {
        added = Math.max(0, s.to - put[s.p]);
        stacks[s.p] = Math.max(0, stacks[s.p] - added);
        put[s.p] = s.to;
      }
      keep({ street, board, step: s, added: r4(added), share, mine: s.p === hand.hero ? mine++ : -1 });
    }
  }
  const end = hand.end;
  if (end) {
    const last = frames.at(-1);
    // the part of a bet nobody called goes back, the rest is the pot
    const sorted = [...put].sort((a, b) => b - a);
    const cap = sorted[1] ?? sorted[0] ?? 0;
    const back = put.map(x => r4(Math.max(0, x - cap)));
    put.forEach((x, i) => { stacks[i] += Math.max(0, x - cap); pot += Math.min(x, cap); });
    put = put.map(() => 0);
    const won = hand.seats.map((_, i) => r4(end.won?.[i] || 0));
    const out = hand.seats.map((_, i) => r4(end.out?.[i] || 0));
    won.forEach((x, i) => { stacks[i] += x + out[i]; });
    const paid = won.some(x => x > 0);
    const settled = paid || out.some(x => x > 0);
    // what the pot lost on the way (rake and fees); a cash-out is paid by the
    // house, not from the pot, so with one the difference says nothing
    const rake = paid && !end.out ? r4(pot - won.reduce((a, b) => a + b, 0)) : null;
    keep({
      street: last.street, board: last.board, end: true, won, out, back,
      shown: hand.seats.map((_, i) => end.shown?.[i] || null),
      // a player who folded has made what they put in, whoever took the pot
      net: hand.hero >= 0 && (settled || !live[hand.hero]) ? r4(stacks[hand.hero] - hand.seats[hand.hero].stack) : null,
      // a few files leave part of a pot unexplained (30 of 16,290 hands in one
      // real export): more than rake can be is not called rake
      rake: rake != null && rake > 0.005 && rake <= Math.max(1, 0.15 * pot) ? rake : null,
    });
  }
  return frames;
}

/**
 * The part of a bet in frame `i` that nobody can call: `{ back, who }`, the
 * chips and the seat they are in front of (`back` 0 and `who` -1 when every
 * chip can be called). A seat that shoves more than any other player still in
 * has gets the rest back whatever happens, so those chips are not in the pot
 * anyone plays for. A player who folds in this very frame still counts as in:
 * the frame shows the bet as it stood when they made up their mind.
 */
export function uncalled(frames, i) {
  const f = frames[i];
  if (!f || f.end) return { back: 0, who: -1 };
  const was = frames[i - 1]?.live || f.live;
  const top = Math.max(...f.put), who = f.put.indexOf(top);
  // what every other seat has in, or could still put in
  const reach = f.put.map((x, j) => (j === who ? 0 : was[j] ? x + f.stacks[j] : x));
  const back = r4(top - Math.max(...reach));
  return back > 0.005 && f.put.length > 1 ? { back, who } : { back: 0, who: -1 };
}

// one answer per ending: a list of many thousand hands is drawn again and
// again, and an ending added later (a file dropped again) is a new object
const NETS = new WeakMap();
/**
 * What the hand did to the user's stack, in bb: what they took from the pot
 * (or were paid for a cash-out) less what they put in. 0 for a hand folded
 * with nothing in; null when the hand has no ending kept (read in before
 * 1.48) or its file names no winner.
 */
export function handNet(hand) {
  const end = hand?.end;
  if (!end || typeof end !== 'object') return null;
  if (!NETS.has(end)) NETS.set(end, replayFrames(hand).at(-1).net);
  return NETS.get(end);
}
/** That amount as the list writes it: "+6.8", "−31.2", "0.0" ('' for none). */
export function netText(x) {
  if (!Number.isFinite(x)) return '';
  const r = Math.round(Math.abs(x) * 10) / 10;   // as `num` writes it in the opened hand
  return r === 0 ? '0.0' : `${x > 0 ? '+' : '−'}${r.toFixed(1)}`;
}

/**
 * Where each seat sits, in percent of the table's box: `[{ x, y }]` by seat.
 * The user is at the bottom; the seats that act after them follow clockwise
 * (bottom, left, top, right), as at a real table.
 */
export function seatSpots(n, hero = 0, { rx = 42, ry = 37 } = {}) {
  return Array.from({ length: n }, (_, i) => {
    const k = ((i - Math.max(0, hero)) % n + n) % n;
    const t = Math.PI / 2 + k * 2 * Math.PI / n;
    return { x: r4(50 + rx * Math.cos(t)), y: r4(50 + ry * Math.sin(t)) };
  });
}

/** The seat with the dealer button: the one before the blinds (the small blind, heads-up). */
export const buttonSeat = n => (n === 2 ? 0 : n - 3);

const VERB = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises to' };
const MY_VERB = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise to' };
const DEALT = { pre: 'The cards are dealt', 0: 'The flop', 1: 'The turn', 2: 'The river' };

const list = names => (names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`);
/** "three of a kind" for the file's "Three Of A Kind"; PokerStars' "a pair of Tens" stays. */
export const rankWords = text => (/^[A-Z][a-z]*( [A-Z][a-z]*)*$/.test(text || '') ? text.toLowerCase() : text || '');

/**
 * The last frame in words:
 * `{ head, title, net, lines: [{ p, name, me, cards, rank, won, out }], boards: [{ board, who, rank }], rake }`
 * - `head` "Showdown" when cards were turned over, else "End of the hand";
 * - `title` who took the pot ("CO wins the pot, 59.2 bb", "You and CO share the pot");
 * - `net` what the hand did to the user's stack ("+6.8 bb", "−31.2 bb"; '' when
 *   they folded without a chip in, or the file names no winner);
 * - `lines`, only after a showdown: the seats still in, winners first, with
 *   the cards they showed (`cards` null: they did not show), the file's words
 *   for the hand (`rank`; '' when the board was run more than once, where it
 *   differs by board), `won` from the pot and `out` paid for a cash-out;
 * - `boards` only for a hand run more than once: each board, who won it and
 *   with what.
 */
export function endWords(hand, frame) {
  const name = i => (i === hand.hero ? 'You' : hand.seats[i]?.pos || 'A player');
  const end = hand.end || {};
  const seats = hand.seats.map((_, i) => i);
  const got = i => frame.won[i] + frame.out[i];
  const winners = seats.filter(i => frame.won[i] > 0).sort((a, b) => frame.won[b] - frame.won[a]);
  const title = !winners.length ? 'The hand is over'
    : winners.length === 1 ? `${name(winners[0])} ${winners[0] === hand.hero ? 'win' : 'wins'} the pot, ${num(frame.won[winners[0]])} bb`
      : `${list(winners.map(name))} share the pot`;
  const n = frame.net;
  // a hand the user folded without a chip in says nothing about them
  const net = n == null || (Math.abs(n) < 0.005 && !got(hand.hero)) ? ''
    : Math.abs(n) < 0.005 ? '0 bb' : `${n > 0 ? '+' : '−'}${num(Math.abs(n))} bb`;
  const showdown = frame.shown.some(Boolean);
  const known = i => !!frame.shown[i] || i === hand.hero;   // the user's own cards are always known
  const runs = end.runs || [];
  const lines = !showdown ? [] : seats.filter(i => frame.live[i] || frame.shown[i])
    .sort((a, b) => got(b) - got(a) || known(b) - known(a) || a - b)
    .map(i => ({
      p: i, me: i === hand.hero, name: name(i),
      cards: frame.shown[i] || (i === hand.hero ? hand.cards : null),
      rank: runs.length ? '' : rankWords(end.rank?.[i]),
      won: frame.won[i], out: frame.out[i],
    }));
  const boards = runs.map(r => {
    const who = Object.keys(r.won).map(Number);
    return { board: r.board, who: list(who.map(name)), rank: who.length === 1 ? rankWords(r.rank?.[who[0]]) : '' };
  });
  return { head: showdown ? 'Showdown' : 'End of the hand', title, net, lines, boards, rake: frame.rake };
}

/** A frame in a few words: "BTN raises to 2.5", "You call 1.8", "The flop". */
export function stepWords(hand, frame) {
  if (frame.end) return 'How the hand ended';
  const s = frame.step;
  if (!s) return DEALT[frame.street];
  const me = s.p === hand.hero;
  const who = me ? 'You' : hand.seats[s.p]?.pos || 'A player';
  const verb = (me ? MY_VERB : VERB)[s.a] || s.a;
  const amount = s.a === 'bet' || s.a === 'raise' || s.a === 'call' ? ` ${num(s.a === 'call' ? frame.added : s.to)}` : '';
  const share = s.a === 'bet' || s.a === 'raise' ? shareText(frame.share) : '';
  return `${who} ${verb}${amount}${share}${s.allin && s.a !== 'fold' ? ', all-in' : ''}`;
}

/** The short label on a seat for the action it just made: "RAISE 2.5", "FOLD". */
export function stepBadge(frame) {
  if (frame.end) return '';
  const s = frame.step;
  if (!s) return '';
  if (s.a === 'fold') return 'FOLD';
  if (s.a === 'check') return 'CHECK';
  const word = s.allin ? 'ALL-IN' : s.a === 'call' ? 'CALL' : s.a === 'bet' ? 'BET' : 'RAISE TO';
  return `${word} ${num(s.a === 'call' ? frame.added : s.to)}`;
}

/** The frame that shows the user's decision `k` (its index in the timeline), or -1. */
export const frameOfMine = (frames, k) => frames.findIndex(f => f.mine === k);
