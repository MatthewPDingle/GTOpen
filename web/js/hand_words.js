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

// The other players' actions (and the user's own earlier ones) as words.
function told(steps, hand) {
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
 * - `text` the user's action in words ("Bet 4.1 (75%)").
 */
export function timeline(hand) {
  const out = [];
  let pot = hand.ante * hand.n + hand.posts.reduce((a, b) => a + b, 0);
  const streets = [['pre', hand.pre, []], [0, hand.flop, hand.board.slice(0, 3)], [1, hand.turn, hand.board.slice(3, 4)], [2, hand.river, hand.board.slice(4, 5)]];
  for (const [street, steps, cards] of streets) {
    if (street !== 'pre' && !cards.length) break;
    const put = street === 'pre' ? [...hand.posts] : hand.seats.map(() => 0);
    const start = pot;
    let since = [], first = true;
    for (const s of steps) {
      if (s.p === hand.hero) {
        const top = Math.max(...put);
        const facing = Math.max(0, top - put[s.p]);
        const potNow = start + put.reduce((a, b) => a + b, 0) - (street === 'pre' ? hand.posts.reduce((a, b) => a + b, 0) : 0);
        let text;
        if (s.a === 'fold') text = 'Fold';
        else if (s.a === 'check') text = 'Check';
        else if (s.a === 'call') text = `Call ${num(Math.min(facing, (s.to ?? top) - put[s.p]))}`;
        else if (s.a === 'bet') text = `Bet ${num(s.to)}${street === 'pre' || !(potNow > 0) ? '' : ` (${Math.round(s.to / potNow * 100)}%)`}`;
        else text = `Raise to ${num(s.to)}`;
        if (s.allin && s.a !== 'fold') text += ', all-in';
        out.push({ street, first, cards, pot: start, before: told(since, hand), a: s.a, to: s.to, allin: !!s.allin, facing, potNow, text });
        since = [];
        first = false;
      }
      since.push(s);
      if (s.to != null) put[s.p] = s.to;
    }
    // the pot the next street begins with
    pot = street === 'pre'
      ? hand.ante * hand.n + matched(put)
      : start + matched(put);
  }
  return out;
}
