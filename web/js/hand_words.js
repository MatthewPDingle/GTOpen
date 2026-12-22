// My Hands: a played hand told in words, for the list and the open hand.
//
// Pure (`node tools/test_hand_check.mjs`). A hand is what `hand_history.js`
// reads: seats in the order they act before the flop, amounts in big blinds.
//  - `preWords(hand)`: the play before the flop in a few words, from the
//    user's side ("Called BTN's open", "Opened, BB called").
//  - `timeline(hand)`: one entry per decision the user made, in order, with
//    what happened before it on that street. The checker's decisions line up
//    with these entries one to one, before the flop and after it apart.

/** An amount in bb, short: "2.5", "17", "0.4". */
export function num(x) {
  if (!Number.isFinite(x)) return '';
  const r = Math.abs(x) >= 100 ? Math.round(x) : Math.round(x * 10) / 10;
  return String(r);
}

const RAISE_NAME = ['limp', 'open', '3-bet', '4-bet', '5-bet', '6-bet'];
const raiseName = level => RAISE_NAME[Math.min(level, RAISE_NAME.length - 1)];
const lower1 = s => s.charAt(0).toLowerCase() + s.slice(1);

/** The play before the flop in a few words, from the user's side. */
export function preWords(hand) {
  const pos = p => hand.seats[p]?.pos || 'a player';
  let level = 0, raiser = null, limpers = 0;
  const mine = [];
  let lastMine = -1;
  hand.pre.forEach((s, i) => {
    const raise = s.a === 'raise' || s.a === 'bet';
    if (s.p === hand.hero) {
      mine.push({ a: raise ? 'raise' : s.a, level, raiser, limpers });
      lastMine = i;
    }
    if (raise) { level++; raiser = s.p; }
    else if (s.a === 'call' && level === 0) limpers++;
  });
  if (!mine.length) return level ? `${pos(raiser)} raised, you were not in the hand` : 'Everyone folded to you';
  const say = m => {
    if (m.a === 'raise') {
      if (m.level === 0) return m.limpers ? 'Raised the limpers' : 'Opened';
      return `${raiseName(m.level + 1)[0].toUpperCase()}${raiseName(m.level + 1).slice(1)} ${pos(m.raiser)}'s ${raiseName(m.level)}`;
    }
    if (m.a === 'call') return m.level === 0 ? 'Limped' : `Called ${pos(m.raiser)}'s ${raiseName(m.level)}`;
    if (m.a === 'check') return 'Checked the big blind';
    if (m.level === 0) return m.limpers ? 'Folded behind the limpers' : 'Folded first in';
    return `Folded to ${pos(m.raiser)}'s ${raiseName(m.level)}`;
  };
  const first = mine[0], last = mine[mine.length - 1];
  let text = say(first);
  if (mine.length > 1) text += `, ${lower1(say(last))}`;
  // after the user's last raise: who came along
  if (last.a === 'raise') {
    const callers = hand.pre.slice(lastMine + 1).filter(s => s.a === 'call').map(s => pos(s.p));
    text += callers.length === 0 ? ', everyone folded' : callers.length <= 2 ? `, ${callers.join(' and ')} called` : `, ${callers.length} called`;
  }
  return text;
}

// What each player's chips on a street come to once the part nobody called
// has gone back.
function matched(put) {
  const sorted = [...put].sort((a, b) => b - a);
  const cap = sorted[1] ?? sorted[0] ?? 0;
  return put.reduce((sum, x) => sum + Math.min(x, cap), 0);
}

const VERB = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises to' };
const MY_VERB = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise to' };
/** Under this many bb a difference of two amounts is rounding, not chips. */
const EPS = 0.005;

/** The other players' actions (and the user's own earlier ones) as words. */
export function told(steps, hand) {
  const out = [];
  let folds = [];
  const flush = () => {
    if (!folds.length) return;
    out.push(folds.length > 2 ? `${folds.length} players fold` : `${folds.join(', ')} fold${folds.length === 1 ? 's' : ''}`);
    folds = [];
  };
  for (const s of steps) {
    const me = s.p === hand.hero;
    if (s.a === 'fold' && !me) { folds.push(hand.seats[s.p].pos); continue; }
    flush();
    const who = me ? 'you' : hand.seats[s.p].pos;
    const verb = me ? MY_VERB[s.a] : VERB[s.a];
    const amount = s.a === 'bet' || s.a === 'raise' ? ` ${num(s.to)}` : '';
    out.push(`${who} ${verb}${amount}${s.allin ? ' (all-in)' : ''}`);
  }
  flush();
  return out.join(', ');
}

/**
 * One entry per decision the user made:
 * `{ street, first, cards, pot, before, a, to, allin, facing, potNow, text }`
 * - `street` 'pre' or 0 / 1 / 2; `first` on the user's first entry of a street;
 * - `cards` the board cards that street brought; `pot` the pot when it began;
 * - `before` what happened since the user's last decision on the street;
 * - `potNow` the pot when the user acted, `facing` what there was to call;
 * - `side` the chips in front of the other players that the user had too few
 *   chips to call (0 as a rule). They are in neither `potNow` nor `facing`:
 *   the user plays for the pot without them. `sideOf` is the seat they are
 *   in front of (-1 when more than one), `back` true when no other player
 *   can call them either, so they go back to that seat whatever happens;
 *   `sideA` how that seat put them in ('bet', 'raise' or null); `putNow` what
 *   the user had in front of them on the street;
 * - `text` the user's action in words ("Bet 4.1 (75%)").
 */
export function timeline(hand) {
  const out = [];
  let pot = hand.ante * hand.n + hand.posts.reduce((a, b) => a + b, 0);
  // what each seat has behind (a seat with no stack read counts as deep), and who still has cards
  const stacks = hand.seats.map((s, i) => (Number.isFinite(s?.stack) ? Math.max(0, s.stack - (hand.ante || 0) - (hand.posts[i] || 0)) : Infinity));
  const live = hand.seats.map(() => true);
  const streets = [['pre', hand.pre, []], [0, hand.flop, hand.board.slice(0, 3)], [1, hand.turn, hand.board.slice(3, 4)], [2, hand.river, hand.board.slice(4, 5)]];
  for (const [street, steps, cards] of streets) {
    if (street !== 'pre' && !cards.length) break;
    const put = street === 'pre' ? [...hand.posts] : hand.seats.map(() => 0);
    const start = pot;
    let since = [], first = true;
    for (const s of steps) {
      if (s.p === hand.hero) {
        const top = Math.max(...put);
        // the most the user can have in front of them: a bet over that
        // counts as far as they can call it
        const cap = put[s.p] + stacks[s.p];
        const facing = Math.max(0, Math.min(top, cap) - put[s.p]);
        const potNow = start + put.reduce((a, b) => a + Math.min(b, cap), 0) - (street === 'pre' ? hand.posts.reduce((a, b) => a + b, 0) : 0);
        const over = put.map((x, i) => (i !== s.p && x - cap > EPS ? x - cap : 0));
        const side = over.reduce((a, b) => a + b, 0);
        const sideOf = over.filter(x => x > 0).length === 1 ? over.findIndex(x => x > 0) : -1;
        // how that seat's chips went in: its last bet or raise of the street
        const sideA = sideOf < 0 ? null : steps.slice(0, steps.indexOf(s)).filter(x => x.p === sideOf && (x.a === 'bet' || x.a === 'raise')).at(-1)?.a || null;
        const back = sideOf >= 0 && live.every((on, i) => !on || i === s.p || i === sideOf || put[i] + stacks[i] <= cap + EPS);
        let text;
        if (s.a === 'fold') text = 'Fold';
        else if (s.a === 'check') text = 'Check';
        else if (s.a === 'call') text = `Call ${num(Math.min(facing, (s.to ?? top) - put[s.p]))}`;
        else if (s.a === 'bet') text = `Bet ${num(s.to)}${street === 'pre' || !(potNow > 0) ? '' : ` (${Math.round(s.to / potNow * 100)}%)`}`;
        else text = `Raise to ${num(s.to)}`;
        if (s.allin && s.a !== 'fold') text += ', all-in';
        out.push({ street, first, cards, pot: start, before: told(since, hand), a: s.a, to: s.to, allin: !!s.allin, facing, potNow, side, sideOf, back, sideA, putNow: put[s.p], text });
        since = [];
        first = false;
      }
      since.push(s);
      if (s.a === 'fold') live[s.p] = false;
      else if (s.to != null) {
        stacks[s.p] = Math.max(0, stacks[s.p] - Math.max(0, s.to - put[s.p]));
        put[s.p] = s.to;
      }
    }
    // the part of a bet nobody called goes back to its stack
    const second = [...put].sort((a, b) => b - a)[1] ?? 0;
    put.forEach((x, i) => { stacks[i] += Math.max(0, x - second); });
    // the pot the next street begins with
    pot = street === 'pre'
      ? hand.ante * hand.n + matched(put)
      : start + matched(put);
  }
  return out;
}

/**
 * The words for a decision where the user had too few chips to call all of
 * a bet (`e.side` > 0, an entry of `timeline(hand)`), or null:
 * `{ text, tip }`, a few words for the line with the pot and the call
 * ("11.6 bb of CO's raise goes back") and a sentence or two behind them.
 */
export function sideWords(hand, e) {
  if (!(e?.side > 0)) return null;
  const side = num(e.side);
  const done = 'so the pot and the call here are counted without it';
  if (e.sideOf < 0 || !e.back) {
    return {
      text: `${side} bb is in a side pot`,
      tip: `The bets in front of you are ${side} bb more than you can match with all your chips. Only the other players play for that part, ${done}.`,
    };
  }
  const who = hand.seats[e.sideOf]?.pos || 'the other player';
  const top = e.facing + e.side + (e.putNow || 0);
  const what = e.sideA === 'raise' ? 'raise' : e.sideA === 'bet' ? 'bet' : 'chips';
  const made = e.sideA === 'raise' ? `raised to ${num(top)} bb` : e.sideA === 'bet' ? `bet ${num(top)} bb` : `has ${num(top)} bb in`;
  return {
    text: `${side} bb of ${who}'s ${what} ${what === 'chips' ? 'go' : 'goes'} back`,
    tip: `${who} ${made}, ${side} bb more than you can match with all your chips. Nobody can call that part: it goes back to ${who} whatever you do, ${done}.`,
  };
}
