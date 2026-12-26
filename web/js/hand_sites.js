// Site readers for My Hands: the hand histories poker sites write in their own
// words, turned into the PokerStars-style lines `hand_history.js` reads.
//
// A reader here takes one hand's lines and hands on what happened (`Deal`: the
// seats, every chip put in, the cards, who took the pot). `writeOut` walks that
// once with the chips counted and writes it down again. So the rules of a hand
// (who is the small blind, what makes a hand odd) stand in one place, and every
// site is held to the same sums: nobody puts in more than they have, a call is
// what it had to be, nobody's turn is passed over, and what the winners took,
// with the rake where the file names it, is what went in. A hand that fails
// keeps its cards and moves, but it is not checked (`SUMS`).
//
// Names go no further than this file: the lines it writes call the players P1,
// P2 and so on.
// Pure: no page, no server (`node tools/test_hand_sites.mjs`).

const SUMS = 'the amounts do not add up';
const MISSING = 'a move is missing';
const BOARD = 'the board cannot be read';
const NO_SEAT = 'a player has no seat in the file';
const EPS = 0.006;   // two amounts rounded to the cent may differ by half of one

/** "$1,728.25", "0,05€", "1 234,50 €", "3.243 $" (three thousand) as a number; NaN when there is none. */
export function chipsOf(text) {
  // "Â" is what is left of a space the file's writer could not spell
  const m = String(text ?? '').replace(/[\sÂ'’]/g, '').match(/[.,]?\d[\d.,]*/);
  if (!m) return NaN;
  const t = m[0].replace(/[.,]+$/, '');
  const last = Math.max(t.lastIndexOf('.'), t.lastIndexOf(','));
  if (last < 0) return +t;
  const mark = t[last], whole = t.slice(0, last).replace(/[.,]/g, ''), part = t.slice(last + 1);
  // both marks: the last one is the decimal point. The same mark twice, or one
  // with three digits after it, parts the thousands ("0.125" does not)
  const twice = t.indexOf(mark) !== last, other = t.includes(mark === '.' ? ',' : '.');
  if (twice || (!other && part.length === 3 && !/^0*$/.test(whole))) return +(whole + part);
  return +`${whole || 0}.${part}`;
}

/** A card list as the file writes it ("Ah, Kd", "10h Kd") with single spaces. */
const cardList = text => String(text ?? '').replace(/,/g, ' ').trim().split(/\s+/).filter(Boolean);
const plain = x => String(Math.round(x * 1e6) / 1e6);
const near = (a, b, eps = EPS) => Math.abs(a - b) <= eps;

/** One hand as a site's reader hands it on. */
class Deal {
  constructor(id) {
    Object.assign(this, {
      id, date: '', tour: null, ko: '', bb: 0, button: NaN,
      seats: [], moves: [], board: [], hero: null, cards: [],
      won: [], shows: [], boards: [], out: [],
      bets: [],         // all a player put in by the file, with what nobody called, to check against
      rake: NaN,        // what the house took, NaN when the file does not say
      pot: NaN,         // what went in as the file counts it, NaN likewise
      withBack: null,   // whether `won` holds the part of a bet nobody called; null: work it out
      start: NaN,       // what a bounty was at the start; a player's own is `seat.bounty`
      why: '',          // what the reader itself found wrong
    });
  }
  odd(why) { this.why ||= why; }
  sit(no, name, chips) {
    const seat = { no, name, chips, plays: false };
    this.seats.push(seat);
    this.names = null;
    return seat;
  }
  /** The player a line starts with, and the rest of the line behind `mark`: the longest name that fits. */
  who(line, mark = ' ') {
    this.names ||= [...this.seats].sort((a, b) => b.name.length - a.name.length);
    for (const seat of this.names) {
      if (line.startsWith(seat.name + mark)) return [seat, line.slice(seat.name.length + mark.length).trim()];
    }
    return [null, ''];
  }
  /** `x` the chips a move adds, `to` what the player then has in on the street; a raise may have both. */
  move(seat, a, x = NaN, to = NaN, allin = false) {
    seat.plays = true;
    this.moves.push({ seat, a, x, to, allin });
  }
  /** The cards of a street: the whole board as the line has it, or only the new ones. */
  street(name, cards) {
    const want = { flop: 3, turn: 4, river: 5 }[name], had = this.board;
    const board = cards.length === want ? cards : [...had, ...cards];
    if (board.length !== want || had.length !== (want === 3 ? 0 : want - 1) || had.some((c, i) => c !== board[i])) this.odd(BOARD);
    this.board = board;
    this.moves.push({ street: name, board });
  }
  /** `cards` only for the user's own. */
  dealt(seat, cards) { seat.plays = true; if (cards) { this.hero = seat; this.cards = cards; } }
  /** The players who never folded. */
  stayed() {
    const gone = new Set(this.moves.filter(m => m.a === 'fold').map(m => m.seat));
    return this.seats.filter(s => s.plays && !gone.has(s));
  }
}

/**
 * The hand as PokerStars-style lines: `{ id, date, lines, why, off }`. `why` is
 * what the reader found wrong with the hand, `off` what the sums did.
 */
function writeOut(d) {
  // who posts, acts or is dealt cards is in the hand; the other seats sit out
  const seats = d.seats.filter(s => s.plays).sort((a, b) => a.no - b.no);
  // without the big blind no amount means anything
  if (!(d.bb > 0)) return { id: '', date: '', lines: [''], why: d.why, off: '' };
  // (a buy-in in three parts with the bounty in the middle, as PokerStars writes it)
  const tour = d.tour == null ? '' : `Tournament ${d.ko ? `${d.ko} ` : ''}${d.start > 0 ? `0+${plain(d.start)}+0 ` : ''}`;
  const lines = [`Hand #1: ${tour}Hold'em No Limit (0/${plain(d.bb)})`];
  if (Number.isFinite(d.button)) lines.push(`Seat #${d.button} is the button`);
  if (new Set(seats.map(s => s.name)).size < seats.length) d.odd('two players share a name');
  seats.forEach((s, i) => {
    Object.assign(s, { p: `P${i + 1}`, left: s.chips, put: 0, all: 0, back: 0, folded: false });
    if (!(s.chips > 0)) d.odd('a stack cannot be read');
    lines.push(`Seat ${s.no}: ${s.p} (${plain(s.chips || 0)} in chips${s.bounty >= 0 ? `, ${plain(s.bounty)} bounty` : ''})`);
  });

  let off = '', high = 0, low = NaN, dealt = false, waits = [];
  // late in a tournament a site's own chip counts are a few chips out; what is
  // less than the last digit the page shows is let go
  const eps = d.eps = Math.max(EPS, 5e-5 * d.bb);
  const bad = why => { off ||= why; };
  const pay = (s, x) => {
    s.left -= x; s.put += x; s.all += x;
    if (!(x >= 0) || s.left < -eps) bad(SUMS);
    if (s.put > high) high = s.put;
  };
  const from = no => [...seats.filter(s => s.no > no), ...seats.filter(s => s.no <= no)];
  // after the flop the seat after the button is first; with the button at an
  // empty seat, or not named, the blinds say where that is
  const blind = { sb: null, bb: null, last: null };
  const afterFlop = () => {
    const btn = seats.find(s => s.no === d.button) || (seats.length === 2 ? blind.sb : null);
    if (btn) return from(btn.no);
    const b = blind.sb || blind.bb;
    return b ? [b, ...from(b.no).slice(0, -1)] : [];
  };
  const canAct = s => !s.folded && s.left > eps;
  // an all-in big blind may be short. The price of a call is not, but with
  // nobody else left in it is only what they had (`low`)
  const covers = s => s.put >= Math.min(high, low || high) - eps;
  // whoever still has a move to make when the street ends was passed over; a
  // player with nobody left to bet against is not asked
  const closeStreet = () => {
    if (waits.some(s => canAct(s) && (!covers(s) || seats.some(o => o !== s && canAct(o)))) && seats.filter(s => !s.folded).length > 1) bad(MISSING);
    // the part of a bet nobody called goes back to the player who made it
    const puts = seats.map(s => s.put).sort((a, b) => b - a), back = puts[0] - puts[1];
    if (back > eps) {
      const s = seats.find(o => o.put === puts[0]);
      s.back += back; s.all -= back; s.left += back;
    }
    for (const s of seats) s.put = 0;
    high = 0;
    low = NaN;
  };
  const deal = () => {
    dealt = true;
    lines.push('*** HOLE CARDS ***');
    if (d.hero && d.cards.length) lines.push(`Dealt to ${d.hero.p} [${d.cards.join(' ')}]`);
    if (high < d.bb - eps) { low = high; high = d.bb; }
    waits = blind.bb ? from(blind.last.no) : [];
  };

  for (const m of d.moves) {
    const s = m.seat;
    if (m.street) {
      if (!dealt) deal();
      closeStreet();
      lines.push(`*** ${m.street.toUpperCase()} *** [${m.board.join(' ')}]`);
      waits = afterFlop().filter(canAct);
      continue;
    }
    if (POSTS[m.a]) {
      // (a blind of 0 is one from a player whose ante was all they had)
      if (dealt || !(m.x >= 0)) { d.odd('an unusual blind'); continue; }
      if (m.a === 'ante' || m.a === 'dead') { s.left -= m.x; s.all += m.x; if (s.left < -eps) bad(SUMS); }
      else {
        pay(s, m.x);
        if (m.a === 'straddle' || (m.a === 'bb' && !blind.bb)) blind.last = s;
        if (m.a === 'sb' || m.a === 'bb') {
          blind[m.a] ||= s;
          if (m.x > d.bb + eps) bad(SUMS);   // (less than it is an all-in, more is nothing)
        }
      }
      lines.push(`${s.p}: posts ${POSTS[m.a]} ${plain(m.x)}`);
      continue;
    }
    if (!dealt) deal();
    if (s.folded) { bad(SUMS); continue; }
    // whose turn it is: a player with chips and cards who is passed over is a line gone missing
    if (waits.length) {
      while (waits.length && waits[0] !== s && !canAct(waits[0])) waits.shift();
      if (waits[0] !== s) bad(MISSING);
      waits = waits.filter(o => o !== s);
    }
    if (m.a === 'fold') { s.folded = true; lines.push(`${s.p}: folds`); continue; }
    if (m.a === 'check') {
      if (!covers(s)) bad(SUMS);
      lines.push(`${s.p}: checks`);
      continue;
    }
    // "raises to 6" or chips added; an all-in with no amount is everything left
    let x = Number.isFinite(m.to) ? m.to - s.put : m.x;
    if (!Number.isFinite(x) && m.a === 'shove') x = s.left;
    if (!Number.isFinite(x)) { d.odd('an amount cannot be read'); break; }
    const was = high, to = s.put + x;
    // "raises 1.50 to 2.25": the first is what goes in now or, as PokerStars has
    // it, what it is over the bet before. One of the two has to be true
    if (Number.isFinite(m.to) && Number.isFinite(m.x) && ![s.put, was, low].some(from => near(to - from, m.x, eps))) bad(SUMS);
    const a = to <= was + eps ? 'call' : was > 0 ? 'raise' : 'bet';
    // a call is what it takes, or everything the player has
    if (a === 'call' && ![was, low].some(price => near(x, Math.min(price - s.put, s.left), eps))) bad(SUMS);
    if (m.a !== 'shove' && (m.a === 'call') !== (a === 'call')) bad(SUMS);
    pay(s, x);
    const allin = s.left < eps;
    if (m.allin && !allin) bad(SUMS);
    lines.push(`${s.p}: ${a === 'raise' ? `raises ${plain(to - was)} to ${plain(to)}` : `${a}s ${plain(x)}`}${allin ? ' and is all-in' : ''}`);
    if (a !== 'call') { low = NaN; waits = from(s.no).filter(o => o !== s && canAct(o)); }
  }
  if (!dealt) deal();
  // with two players left there are five cards on the board
  const cut = seats.filter(s => !s.folded).length > 1 && d.board.length < 5;
  if (cut) bad('the end of the hand is missing');
  closeStreet();
  // (who sits out has a 0 there, and no chips counted)
  if (d.bets.some(({ seat, x }) => !near((seat.all || 0) + (seat.back || 0), x, Math.max(0.011, eps)))) bad(SUMS);
  settle(d, seats, bad);

  // how it ended, unless the file broke off or its sums do not add up
  if (off !== SUMS && !cut) {
    const runs = Math.max(0, ...[...d.won, ...d.shows].map(w => w.run || 0), d.boards.length - 1);
    for (let k = 0; k <= runs; k++) {
      if (k && d.boards[k]?.length) lines.push(`*** ${NTH[k]} RIVER *** [${d.boards[k].join(' ')}]`);
      lines.push(`*** ${k ? `${NTH[k]} ` : ''}SHOWDOWN ***`);
      for (const w of d.shows) if ((w.run || 0) === k) lines.push(`${w.seat.p}: shows [${w.cards.join(' ')}]${w.rank ? ` (${w.rank.replace(/[()]/g, '')})` : ''}`);
      for (const w of d.won) if ((w.run || 0) === k && +plain(w.x)) lines.push(`${w.seat.p} collected ${plain(w.x)} from pot`);
    }
    for (const o of d.out) lines.push(`${o.seat.p} cashed out the hand for ${plain(o.x)}`);
  }
  return { id: d.id, date: d.date, tour: d.tour, lines, why: d.why, off };
}
const POSTS = { ante: 'the ante', sb: 'small blind', bb: 'big blind', extra: 'extra blind', dead: 'dead blind', straddle: 'straddle' };
const NTH = ['', 'SECOND', 'THIRD', 'FOURTH'];

// What the winners took against what went in. Some sites count the part of a
// bet nobody called into the pot and into what its player collected; it is
// taken out again here, since it was never won. Whether it is in there is told by
// the site, by the pot the file names, or by what was collected.
function settle(d, seats, bad) {
  // tournament chips are whole numbers where a pot is paid out, not always where it is bet
  const eps = Math.max(d.eps, d.tour != null ? 0.51 * Math.max(1, d.won.length) : 0.011);
  const pot = seats.reduce((a, s) => a + s.all, 0);
  const back = seats.reduce((a, s) => a + s.back, 0);
  const took = () => d.won.reduce((a, w) => a + w.x, 0);
  const withBack = back > d.eps && (d.withBack ?? (Number.isFinite(d.pot) ? d.pot > pot + back / 2 : took() > pot + eps));
  if (Number.isFinite(d.pot) && !near(d.pot, withBack ? pot + back : pot, eps)) bad(SUMS);
  if (!d.won.length) return;
  if (d.won.some(w => w.seat.folded || !(w.x >= 0))) bad(SUMS);
  if (withBack) {
    for (const s of seats) {
      let rest = s.back;
      for (const w of d.won) if (w.seat === s && rest > 0) { const x = Math.min(rest, w.x); w.x -= x; rest -= x; }
      if (rest > eps) bad(SUMS);
    }
  }
  const gone = pot - took();
  // the house keeps what a player who was paid out before the last cards would have won
  if (d.out.length && gone > eps) return;
  if (Number.isFinite(d.rake) ? !near(gone, d.rake, eps) : gone < -eps || gone > (d.tour != null ? eps : 0.1 * pot + eps)) bad(SUMS);
}

// ------------------------------------------------------------- Winamax --

// "Winamax Poker - CashGame - HandId: #a-b-c - Holdem no limit (0.02€/0.05€) -
// 2010/10/02 10:00:00 UTC". No colon after a name; there is no line for the part
// of a bet nobody called, it is in "collected" and in "Total pot".
function winamax(lines) {
  const head = lines[0];
  const d = new Deal(`winamax-${(head.match(/HandId: #([\w-]+)/) || [])[1] || ''}`);
  d.date = dateOf(head.slice(head.lastIndexOf(' - ')));
  d.withBack = true;
  // three stakes are the ante and the blinds, "(50/200/400)": the big blind is the largest
  const stakes = (head.match(/no limit \(([^)]*\/[^)]*)\)/i) || [])[1];
  if (stakes) d.bb = Math.max(...stakes.split('/').map(chipsOf));
  const tour = head.match(/ - Tournament "(.*)" buyIn: /);
  if (tour) {
    d.tour = (lines[1]?.match(/\((\d+)\)#\d+'/) || [])[1] || '';
    d.ko = koOf(tour[1]);
  }
  let said = NaN;
  for (const line of lines.slice(1)) {
    let m;
    if ((m = line.match(/^\*\*\* (FLOP|TURN|RIVER) \*\*\*(.*)$/))) { d.street(m[1].toLowerCase(), bracketed(m[2])); continue; }
    if ((m = line.match(/^Total pot (\S+?)(k?)€? \| (?:Rake (\S+)|No rake)/i))) {
      if (!m[2]) said = chipsOf(m[1]);
      d.rake = m[3] ? chipsOf(m[3]) : 0;
      break;
    }
    if ((m = line.match(/^Table:? .*Seat #(\d+) is the button/))) { d.button = +m[1]; continue; }
    if ((m = line.match(/^Seat (\d+): (.+) \(([^()]*)\)$/))) {
      // "(18694, 9€ bounty)": what a bounty was at the start is nowhere, so only that there are any
      const [chips, bounty] = m[3].split(/, /);
      d.sit(+m[1], m[2], chipsOf(chips));
      if (bounty) d.ko ||= 'Bounty';
      continue;
    }
    if (/^Escape to Pot/i.test(line)) { d.odd('a splash pot'); continue; }
    if ((m = line.match(/^Dealt to (.+) \[([^\]]+)\]$/))) {
      const seat = d.seats.find(s => s.name === m[1]);
      if (seat) d.dealt(seat, cardList(m[2]));
      continue;
    }
    const [seat, rest] = d.who(line);
    if (!seat) continue;
    if ((m = rest.match(/^posts (ante|small blind|big blind) (\S+)( out of position)?/))) {
      const x = chipsOf(m[2]);
      if (m[3] && x === 0) continue;   // "posts big blind 0€ out of position", after a line with both
      d.move(seat, m[1] === 'ante' ? 'ante' : m[3] ? 'extra' : m[1] === 'small blind' ? 'sb' : 'bb', x);
    }
    else if (/^folds/.test(rest)) d.move(seat, 'fold');
    else if (/^checks/.test(rest)) d.move(seat, 'check');
    else if ((m = rest.match(/^(calls|bets) (\S+)/))) d.move(seat, m[1].slice(0, -1), chipsOf(m[2]), NaN, /all-in/.test(rest));
    else if ((m = rest.match(/^raises (\S+) to (\S+)/))) d.move(seat, 'raise', chipsOf(m[1]), chipsOf(m[2]), /all-in/.test(rest));
    else if ((m = rest.match(/^shows \[([^\]]+)\](?: \((.*)\))?/))) d.shows.push({ seat, cards: cardList(m[1]), rank: (m[2] || '').replace(' : ', ': ') });
    else if ((m = rest.match(/^collected (\S+) from /))) d.won.push({ seat, x: chipsOf(m[1]) });
  }
  if (Number.isFinite(said) && !near(said, d.won.reduce((a, w) => a + w.x, 0), 0.011)) d.odd(SUMS);
  return d;
}

// A tournament with bounties, by its name (an "SKO" is one: a progressive
// knockout that draws lots for how much of a bounty is paid, on average all of
// it). How large they are only PokerStars and Betclic write so that it can be used.
const koOf = text => (!/Bount(?:y|ies)|Knock-?out|\b[PS]?KO\b/i.test(text) ? '' : /Mystery/i.test(text) ? 'Mystery Bounty' : 'Bounty');

// -------------------------------------------- Ignition, Bovada and Bodog --

// "Ignition Hand #N TBL#n HOLDEM No Limit - 2016-08-09 12:41:32", a tournament's
// "Hand #N: HOLDEM Tournament #N TBL#n, Turbo- Level 7 (75/150) - ...". Nobody has
// a name: a player is their seat ("UTG+1"), the user has "[ME]" behind it. The
// cards of every player are in the file; what is kept is the user's, and at a
// showdown those of the players still in.
const IGN_SEAT = '(Small Blind|Big Blind|Dealer|UTG(?:\\+\\d+)?)\\s*(\\[ME\\])?\\s*';
const IGN_SITS = new RegExp(`^Seat \\d+: ?${IGN_SEAT}\\(([^()]*) in chips\\)`);
const IGN_SAYS = new RegExp(`^${IGN_SEAT}: *(.*)$`);
const ignTable = head => (head.match(/(?:TBL|Zone Poker ID)#\d+/) || [''])[0];

function ignition(lines, notes) {
  const head = lines[0];
  const d = new Deal(`ignition-${(head.match(/Hand #([\w-]+)/) || [])[1]}`);
  d.date = dateOf(head.slice(head.lastIndexOf(' - ')));
  d.button = 0;   // the seat called "Dealer"; with none it is at an empty seat
  const tour = head.match(/Tournament #(\S+)/);
  if (tour) {
    d.tour = tour[1];
    if (notes.ko.has(d.tour)) d.ko = 'Bounty';
    d.bb = chipsOf((head.match(/ \([^()/]*\/([^()/]*)\)/) || [])[1]);
  }
  const antes = lines.some(l => /: Ante chip /.test(l));
  const cards = new Map(), ranks = new Map(), paid = new Set();
  let part = 'blinds', returned = false;
  const again = [];
  for (const [i, line] of lines.entries()) {
    // some files have a move three or four times over; nobody moves twice in a row
    const same = line === lines[i - 1];
    if (!i || (same && !/: *Hand result/.test(line))) continue;
    let m;
    if ((m = line.match(/^\*\*\* ([A-Z ]+?) \*\*\*(.*)$/))) {
      if (m[1] === 'SUMMARY') part = 'end';
      else if (m[1] === 'HOLE CARDS') part = 'play';
      else if (/^(FLOP|TURN|RIVER)$/.test(m[1])) d.street(m[1].toLowerCase(), bracketed(m[2]));
      continue;
    }
    if (part === 'end') {
      // the lines after this one are the seats again, once with another hand run into them
      if (!(m = line.match(/^Total Pot\(([^)]*)\)(?: \| Rake \(([^)]*)\))?/i))) continue;
      d.pot = chipsOf(m[1]);
      if (m[2]) d.rake = chipsOf(m[2]);
      break;
    }
    // the first months wrote the board as cards dealt to the table
    if ((m = line.match(/^Card (?:dealt )?to (?:the )?table (.*)$/i))) {
      const now = bracketed(m[1]);
      d.street(['flop', 'turn', 'river'][Math.max(0, d.board.length - 2)] || 'river', now);
      continue;
    }
    if ((m = line.match(IGN_SITS))) {
      // a tournament's seat numbers are not in the order of the table, its lines are
      const seat = d.sit(d.seats.length + 1, m[1], chipsOf(m[3]));
      if (m[1] === 'Dealer') d.button = seat.no;
      continue;
    }
    if (!(m = line.match(IGN_SAYS))) continue;
    const seat = d.seats.find(s => s.name === m[1]), me = !!m[2], said = m[3];
    if (!seat) { if (/^(?:Folds?|Checks?|Calls?|Bets?|Raises?|All-in|Posts)\b/.test(said)) d.odd(NO_SEAT); continue; }
    if ((m = said.match(/^Card dealt to a spot (.*)$/))) {
      const own = bracketed(m[1]);
      cards.set(seat, own);
      d.dealt(seat, me ? own : null);
    }
    else if (part === 'blinds') {
      let a = null;
      if ((m = said.match(/^(?:Ante\/)?Small blind (\S+)/i))) a = 'sb';
      else if ((m = said.match(/^Big blind(?:\/Bring in)? (\S+)/i))) a = 'bb';
      else if ((m = said.match(/^Ante chip (\S+)/i))) { a = 'ante'; paid.add(seat); }
      else if ((m = said.match(/^Posts dead chip (\S+)/i))) a = 'dead';
      else if ((m = said.match(/^Posts chip (\S+)/i))) a = 'extra';
      // everything a player had: their ante where the others pay one and they have not, else their blind
      else if ((m = said.match(/^All-in (\S+)/i))) a = antes && !paid.has(seat) ? 'ante' : seat.name === 'Big Blind' ? 'bb' : seat.name === 'UTG' || seat.name.includes('+') ? 'extra' : 'sb';
      if (!a) continue;
      const x = chipsOf(m[1]);
      d.move(seat, a, x);
      // a cash game's stakes are in no other place than its blinds
      if (a === 'bb' && !tour) d.bb = /^All-in/i.test(said) ? notes.bb.get(ignTable(head)) || 0 : x;
    }
    else if (/^Folds?\b/.test(said)) d.move(seat, 'fold');
    else if (/^Checks?\b/.test(said)) d.move(seat, 'check');
    // "(timeout)" and the like may stand between the word and the amount
    else if ((m = said.match(/^Calls?(?:\([^)]*\))? (\S+)/))) d.move(seat, 'call', chipsOf(m[1]));
    else if ((m = said.match(/^Bets?(?: chip info)?(?:\([^)]*\))? (\S+)/))) d.move(seat, 'bet', chipsOf(m[1]));
    else if ((m = said.match(/^(?:Raises?|All-in\(raise[^)]*\))(?:\([^)]*\))? (\S+)(?: to (\S+))?/))) {
      // until August 2012 there is one amount: what the raise comes to, for an all-in the whole stack
      if (m[2]) d.move(seat, 'raise', chipsOf(m[1]), chipsOf(m[2]));
      else if (/^All-in/.test(said)) d.move(seat, 'shove');
      else d.move(seat, 'raise', NaN, chipsOf(m[1]));
    }
    else if ((m = said.match(/^All-in(?:\([^)]*\))? (\S+)/))) d.move(seat, 'shove', chipsOf(m[1]));
    else if (/^Return uncalled/.test(said)) returned = true;
    else if ((m = said.match(/^Hand result(?:-Side pot)? (\S+)/i))) (same ? again : d.won).push({ seat, x: chipsOf(m[1]) });
    else if ((m = said.match(/^(?:Showdown|Mucks|Does not show)\b.*\(([^()]*)\)$/))) ranks.set(seat, m[1]);
  }
  // but two side pots of one size are two equal lines: both count when the pot has room for them
  if ([...d.won, ...again].reduce((a, w) => a + w.x, 0) < d.pot + 0.011) d.won.push(...again);
  // a big blind nobody plays against has no "Return" line, it is in the result
  d.withBack = !returned;
  const live = d.stayed();
  if (live.length > 1) for (const seat of live) if (cards.has(seat)) d.shows.push({ seat, cards: cards.get(seat), rank: ranks.get(seat) || '' });
  return d;
}
/** The text with a hand's first line never behind something else: "Dealer : RaisBovada Hand #N: ..." is one hand broken off and the next. */
export const apart = text => text.replace(/(\S)((?:Ignition|Bovada|Bodog(?:\.\w+| UK)?) Hand #\d)/g, '$1\n$2');
// A hand says it is of a knockout tournament only when a bounty is won in it,
// and a big blind who is all-in does not say what the full blind is.
function ignitionNotes(lines, notes) {
  const tour = (lines[0].match(/Tournament #(\S+)/) || [])[1];
  if (tour) { if (lines.some(l => /BOUNTY (?:PRIZE|awarded)/i.test(l))) notes.ko.add(tour); return; }
  // (what a player says, not "Seat 5: Big Blind ($25.35 in chips)")
  for (const l of lines) {
    const m = l.match(IGN_SAYS)?.[3].match(/^Big blind(?:\/Bring in)? (\S+)/i);
    if (m) { notes.bb.set(ignTable(lines[0]), chipsOf(m[1])); return; }
  }
}

// ------------------------------------------------------------- 888poker --

// "***** 888poker Hand History for Game N *****" and then "$0.50/$1 Blinds No
// Limit Holdem - *** 30 03 2023 22:18:24", the day first. "raises [$4]" is what
// goes in now, not what it comes to; nothing says all-in; amounts are written
// the way of the player's own country ("1.728,25 $", "15 788,50 $").
function eightEightEight(lines, notes) {
  const d = new Deal(`888-${(lines[0].match(/for Game (\S+)/i) || [])[1]}`);
  const head = lines.slice(1, 4).find(l => / Blinds /.test(l)) || '';
  const m0 = head.match(/^(.*?)\/(.*?) Blinds .*\*\*\*\s*(?:(\d{1,2}) (\d{1,2}) (\d{4})(?: (\d{1,2}:\d{2}(?::\d{2})?))?)?/);
  if (m0) {
    d.bb = chipsOf(m0[2]);
    if (m0[5]) d.date = stamp(m0[5], m0[4], m0[3], m0[6]);
  }
  if (notes.suits) d.odd(FOREIGN);
  for (const line of lines.slice(1)) {
    let m;
    if ((m = line.match(/^Seat (\d+): (.*?)\s*\(\s*([^()]*?)\s*\)$/))) {
      if (!m[2]) d.odd('a player has no name in the file');
      d.sit(+m[1], m[2], chipsOf(m[3]));
      continue;
    }
    if ((m = line.match(/^Seat (\d+) is the button/))) { d.button = +m[1]; continue; }
    if ((m = line.match(/^Tournament #(\d+) ?(.*?)(?: - Table|$)/))) { d.tour = m[1]; d.ko = koOf(m[2]); continue; }
    if ((m = line.match(/^\*\* Dealing (flop|turn|river) \*\* (.*)$/i))) { d.street(m[1].toLowerCase(), foreign(d, bracketed(m[2]))); continue; }
    if ((m = line.match(/^Dealt to (.*?) ?\[(.*)\]$/))) {
      const seat = d.seats.find(s => s.name === m[1]);
      if (seat) d.dealt(seat, foreign(d, cardList(m[2])));
      continue;
    }
    // no hand of hold'em run more than once has been seen
    if (/^\w+ runout /i.test(line)) { d.odd('the board was run more than once'); continue; }
    const [seat, said] = d.who(line);
    if (!seat) continue;
    if ((m = said.match(/^posts (ante|small blind|big blind) \[(.*)\]/))) d.move(seat, { ante: 'ante', 'small blind': 'sb', 'big blind': 'bb' }[m[1]], chipsOf(m[2]));
    else if ((m = said.match(/^posts dead blind \[(.*)\]/))) {
      // "[$0.01 + $0.02]": the small blind is dead, the big blind is a bet
      const [a, b] = m[1].split('+').map(chipsOf);
      d.move(seat, 'extra', b > a ? b : a);
      if (b > 0) d.move(seat, 'dead', Math.min(a, b));
    }
    else if (/^folds/.test(said)) d.move(seat, 'fold');
    else if (/^checks/.test(said)) d.move(seat, 'check');
    else if ((m = said.match(/^(calls|bets|raises) \[(.*)\]/))) d.move(seat, m[1].slice(0, -1), chipsOf(m[2]));
    else if ((m = said.match(/^shows \[(.*)\]/))) d.shows.push({ seat, cards: foreign(d, cardList(m[1])), rank: '' });
    else if ((m = said.match(/^collected \[(.*)\]/))) d.won.push({ seat, x: chipsOf(m[1]) });
  }
  return d;
}
// The cards are in the letters of the client's language: a Spanish "c" is a
// heart. One strange suit makes the file's other hands uncertain too.
const FOREIGN = 'the cards are not in English';
const CARD = /^(?:10|[2-9TJQKA])[shdc]$/;
const foreign = (d, cards) => { if (!cards.every(c => CARD.test(c))) d.odd(FOREIGN); return cards; };
function eightNotes(lines, notes) {
  if (lines.some(l => /^(?:Dealt to|\*\* Dealing|.* (?:shows|mucks) \[)/.test(l) && bracketed(l).some(c => /^(?:10|[2-9TJQKA])[^shdc]/.test(c)))) notes.suits = true;
}

// ---------------------------------------------------------- partypoker --

// "***** Hand History for Game N *****" with two ways of writing what follows.
// The old client: "$4 USD NL Texas Hold'em - Thursday, May 17, ..." (what the
// table lets you bring, not the stakes), amounts in "[$0.25 USD]", a raise by
// what goes in now, an all-in as "is all-In  [$4.90 USD]". Its tournament hands
// mostly do not say who posted the blinds. The histories sent by mail and
// today's client: "0.10/0.25 Texas Holdem Game Table (NL) - ...", amounts in
// "(0.25)", "raises 0.60 to 0.85", and what everybody put in and took in the
// summary. Both count the part of a bet nobody called into what was won.
function party(lines, notes) {
  const d = new Deal(`party-${(lines[0].match(/for Game (\S+)/i) || [])[1]}`);
  const head = lines[1] || '', mail = / Game Table \(/.test(head);
  d.withBack = true;
  // "Sunday, January 05, 19:24:07 EST 2014", "Mon May 13 18:34:59 EDT 2020"
  const day = head.match(/\b([A-Z][a-z]{2})[a-z]* (\d{1,2}),? +(\d{1,2}:\d{2}:\d{2}) +(?:\S+ +)?(\d{4})/);
  if (day) d.date = stamp(day[4], monthNo(day[1]), day[2], day[3]);
  const tour = head.match(/(?:Trny: ?|Tournament #)(\d+)/);
  if (tour || /Buy-in|Tourney/i.test(head)) d.tour = tour ? tour[1] : '';
  if (d.tour != null) { d.rake = 0; d.ko = koOf(`${head} ${lines[2]}`); }
  let level = partyStakes(head), ended = false;
  // the Mac client ran some lines together: "... Aces and Queens.paperboat wins $12,40 USD"
  const each = mail ? lines : lines.flatMap(l => l.replace(/( is sitting out| does not show cards\.| pot with [^.]*\.)(?=[^\s.])/g, '$1\n').split('\n'));
  for (const line of each.slice(2)) {
    let m;
    if ((m = line.match(/^seat (\d+): (.+?) ?\(\s*([^()]*?)\s*\)(?: - .*)?$/i))) { d.sit(+m[1], m[2], chipsOf(m[3])); continue; }
    if ((m = line.match(/^(?:Table .*-- )?Seat (\d+) is the button/))) { d.button = +m[1]; continue; }
    // the level again after the seats: this one is the hand's
    if (d.tour != null && (m = levelOf(line))) { level = m; continue; }
    if ((m = line.match(/^\*\* Dealing (flop|turn|river) \*\*[ :]*(.*)$/i))) { d.street(m[1].toLowerCase(), bracketed(m[2])); continue; }
    if (/^\*\* Summary \*\*/.test(line)) { ended = true; continue; }
    if (ended && (m = line.match(/\bRake: ?(\S+)/))) { d.rake = chipsOf(m[1]); continue; }
    if ((m = line.match(/^Dealt to (.+?) \[(.*)\]$/))) {
      const seat = d.seats.find(s => s.name === m[1]);
      if (seat) d.dealt(seat, cardList(m[2]));
      continue;
    }
    const [seat, said] = d.who(line);
    // somebody who sat down as the hand began: their chips are not in the file
    if (!seat) { if (/ (?:folds|checks|(?:posts [a-z +]+|calls|bets|raises|is all-In) *[[(].*)\.?$/.test(line)) d.odd(NO_SEAT); continue; }
    if ((m = said.match(/^(Cashed out +)?balance [^,]+, (?:bet (\S+), collected (\S+), \w+ \S+?|lost \S+?)?(?:\s*\[ (.*?) \] \[ (.*?) -- .*)?$/))) {
      if (m[2]) {
        d.bets.push({ seat, x: chipsOf(m[2]) });
        (m[1] ? d.out : d.won).push({ seat, x: chipsOf(m[3]) });
      }
      if (m[4]) d.shows.push({ seat, cards: cardList(m[4]), rank: m[5] });
      continue;
    }
    if (ended) continue;
    if ((m = said.match(/^posts (ante|small blind|big blind)( \+ dead)?(?: of)? [[(](.*?)[\])]/))) d.move(seat, m[2] ? 'both' : { ante: 'ante', 'small blind': 'sb', 'big blind': 'bb' }[m[1]], chipsOf(m[3]));
    // (a fold clicked ahead of time is "Forward Folds", and "folds" when it is made)
    else if (/^folds/.test(said)) d.move(seat, 'fold');
    else if (/^checks/.test(said)) d.move(seat, 'check');
    else if ((m = said.match(/^(calls|bets|raises|is all-In) *[[(](.*?)[\])]/))) d.move(seat, m[1] === 'is all-In' ? 'shove' : m[1].slice(0, -1), chipsOf(m[2]));
    else if ((m = said.match(/^raises (\S+) to (\S+)/))) d.move(seat, 'raise', chipsOf(m[1]), chipsOf(m[2]));
    else if (/^is all-In/.test(said)) { const last = d.moves.findLast(o => o.seat === seat); if (last) last.allin = true; }
    else if ((m = said.match(/^shows \[(.*?)\](.*)$/))) d.shows.push({ seat, cards: cardList(m[1]), rank: m[2].trim().replace(/\.$/, '') });
    else if ((m = said.match(/^wins (\S+)/))) { seat.plays = true; d.won.push({ seat, x: chipsOf(m[1]) }); }
  }
  d.bb = level ? chipsOf(level[2]) : notes.bb.get(lines[2]) || 0;
  for (const o of [...d.moves]) {
    if (o.a !== 'both') continue;
    // "big blind + dead": one bet of the big blind, the rest is dead
    const live = Math.min(o.x, d.bb);
    d.moves.splice(d.moves.indexOf(o), 1, { ...o, a: 'extra', x: live }, ...(o.x - live > EPS / 2 ? [{ ...o, a: 'dead', x: o.x - live }] : []));
  }
  if (d.tour != null && level && !d.moves.some(o => o.a === 'sb' || o.a === 'bb')) blindsFromButton(d, chipsOf(level[1]), d.bb);
  return d;
}
const levelOf = text => text.match(/\bBlinds(?:-Antes)?\(([\d.,]+)\/([\d.,]+)/);
const partyStakes = head => levelOf(head) || head.match(/^\D?([\d.,]+)\/\D?([\d.,]+) /);
// Where the first line has no stakes the big blind is the one posted at that
// table, by a player who had more than that.
function partyNotes(lines, notes) {
  if (partyStakes(lines[1] || '') || notes.bb.has(lines[2])) return;
  const m = lines.map(l => l.match(/^(.+) posts big blind [[(](.*?)[\])]/)).find(Boolean);
  const chips = m && lines.map(l => l.match(/^seat \d+: (.+?) ?\(\s*([^()]*?)\s*\)/i)).find(s => s?.[1] === m[1]);
  if (chips && chipsOf(chips[2]) > chipsOf(m[2])) notes.bb.set(lines[2], chipsOf(m[2]));
}
// Who had the blinds of a tournament hand that does not say: the two seats after
// the button. A blind who is left out of the file (all-in from the blind, so
// with no move to write down) makes this wrong, and then the sums say so.
function blindsFromButton(d, sb, bb) {
  const seats = d.seats.filter(s => s.plays).sort((a, b) => a.no - b.no);
  if (seats.length < 2 || !Number.isFinite(d.button)) return;
  const from = [...seats.filter(s => s.no > d.button), ...seats.filter(s => s.no <= d.button)];
  if (seats.length === 2) from.reverse();
  const paid = s => d.moves.reduce((a, o) => a + (o.seat === s && o.a === 'ante' ? o.x : 0), 0);
  const at = d.moves.findIndex(o => !POSTS[o.a]);
  d.moves.splice(at < 0 ? d.moves.length : at, 0, ...[['sb', sb], ['bb', bb]].map(([a, x], i) => ({ seat: from[i], a, x: Math.min(x, from[i].chips - paid(from[i])), to: NaN })));
}

// ------------------------------------- ACR and the Winning Poker Network --

// Until 2019: "Game started at: 2016/8/8 16:39:21", then "Game ID: N 0.01/0.02
// (PRR) Bahamut (Short) - 2 (Hold'em)". Every amount is what goes in
// now ("raises (0.06)", "allin (64.07)"), the user's cards come one to a line,
// and the summary has what each player put in and took. Only the table's name
// and a pot without a rake tell a tournament.
function acrOld(lines) {
  const head = lines[1] || '';
  const d = new Deal(`acr-${(head.match(/^Game ID: (\d+)/) || [])[1] || ''}`);
  d.date = dateOf(lines[0]);
  d.withBack = false;
  d.bb = chipsOf((head.match(ACR_STAKES) || [])[2]);
  if (ACR_CAP.test(head)) d.odd(CAPPED);
  const returned = new Map();
  for (const line of lines.slice(2)) {
    let m;
    if ((m = line.match(/^Seat (\d+): (.+) \(([^()]*)\)/))) { d.sit(+m[1], m[2], chipsOf(m[3])); continue; }
    if ((m = line.match(/^Seat (\d+) is the button/))) { d.button = +m[1]; continue; }
    if ((m = line.match(/^\*\*\* (FLOP|TURN|RIVER) \*\*\*:?(.*)$/))) { d.street(m[1].toLowerCase(), bracketed(m[2])); continue; }
    if ((m = line.match(/^Pot: (\S+)(?: Rake (\S+))?(?: JP fee (\S+))?/))) { potAfter(d, m); if (!m[2]) d.tour = ''; continue; }
    if ((m = line.match(/^Uncalled bet \((.*?)\) returned to (.*)$/))) { returned.set(m[2], chipsOf(m[1])); continue; }
    if (!(m = line.match(/^\*?Player (.*)$/))) continue;
    const [seat, said] = d.who(m[1]);
    // a player the file has no name for has no seat in it either
    if (!seat) { if (/ (?:folds|checks|(?:has (?:small|big) blind|posts|ante|straddle|calls|bets|raises|caps|allin) \()/.test(m[1])) d.odd(NO_SEAT); continue; }
    if ((m = said.match(/^received card: (.*)$/))) d.dealt(seat, [...(d.hero === seat ? d.cards : []), ...bracketed(m[1])]);
    else if (/^received a card/.test(said)) d.dealt(seat);
    else if ((m = said.match(/^has (small|big) blind \((.*)\)/))) d.move(seat, m[1] === 'big' ? 'bb' : 'sb', chipsOf(m[2]));
    else if ((m = said.match(/^(posts ante|ante|posts|straddle) \((.*?)\)( as a dead bet)?/))) d.move(seat, m[3] ? 'dead' : m[1] === 'posts' ? 'extra' : m[1].replace('posts ', ''), chipsOf(m[2]));
    else if (/^folds/.test(said)) d.move(seat, 'fold');
    else if (/^checks/.test(said)) d.move(seat, 'check');
    else if ((m = said.match(/^(calls|bets|raises) \((.*)\)/))) d.move(seat, m[1].slice(0, -1), chipsOf(m[2]));
    else if ((m = said.match(/^(allin|caps) \((.*)\)/))) { d.move(seat, 'shove', chipsOf(m[2])); if (m[1] === 'caps') d.odd(CAPPED); }
    // no amount: they lost the connection and play for what is in the pot
    else if (/^allin/.test(said)) d.odd('a player lost the connection');
    else if ((m = said.match(/Bets: (\S+) Collects: (\S+)/))) {
      d.bets.push({ seat, x: chipsOf(m[1]) + (returned.get(seat.name) || 0) });
      if (chipsOf(m[2]) > 0) d.won.push({ seat, x: chipsOf(m[2]) });
      if ((m = said.match(/^shows: (.*?)\.? ?\[([^\]]*)\]/))) d.shows.push({ seat, cards: cardList(m[2]), rank: m[1] });
    }
  }
  if (/, Table \d+ \(/.test(head)) d.tour = '';
  if (d.tour != null) { d.rake = 0; d.ko = koOf(head); }
  // before it had a word of its own, $0.25 for the jackpot was gone from the pot
  const sum = xs => xs.reduce((a, x) => a + x, 0);
  if (/\bJP\b/.test(head) && near(sum(d.bets.map(b => b.x)) - sum([...returned.values()]) - d.pot, 0.25)) { d.pot += 0.25; d.rake += 0.25; }
  return d;
}
const ACR_STAKES = /^Game ID: \d+ ([\d.,]+)\/([\d.,]+) /;
// a table where nobody can put in more than so many big blinds
const ACR_CAP = /\(Cap\)|- CAP -/i, CAPPED = 'a cap game';
// The pot is written with the house's part taken out already.
function potAfter(d, [, pot, rake, fee]) {
  d.rake = (chipsOf(rake) || 0) + (chipsOf(fee) || 0);
  d.pot = chipsOf(pot) + d.rake;
}
// "(Hold'em)" stands for limit hold'em too, where the first stake is the big blind.
function acrOldHoldem(lines) {
  if (!/\(Hold'em\)/.test(lines[1] || '')) return false;
  const post = who => chipsOf((lines.map(l => l.match(who)).find(Boolean) || [])[1]);
  const low = chipsOf((lines[1].match(ACR_STAKES) || [])[1]);
  return !(post(/ has big blind \((.*)\)/) === low && post(/ has small blind \((.*)\)/) < low);
}

// Since 2019: "Hand #N - Holdem(No Limit) - $0.02/$0.05 - 2021/04/20
// 18:33:50 UTC" and "Game Hand #N - $5,000 GTD Tournament #N - Holdem(No Limit)
// - Level 10 (3000.00/6000.00)- ...". Close to PokerStars, without the colon
// after a name. Without a showdown only the summary has the winner.
function acrNew(lines, notes) {
  const head = lines[0];
  const d = new Deal(`acr-${(head.match(/Hand #(\d+)/) || [])[1]}`);
  d.date = dateOf(head.slice(-28));
  const tour = head.match(/Tournament #(\d+)/);
  if (tour) { d.tour = tour[1]; d.ko = koOf(head) || (notes.ko.has(d.tour) ? 'Bounty' : ''); }
  d.bb = chipsOf((head.match(tour ? / Level \d+ \(([^()/]*)\/([^()/]*)\)/ : / - ([^ /]*)\/([^ /]*) - /) || [])[2]);
  let run = 0, ended = false, returned = false;
  const last = [];
  for (const line of lines.slice(1)) {
    let m;
    if ((m = line.match(/^\*\*\* (FLOP|TURN|RIVER)(?: (\d))? \*\*\*(.*)$/))) {
      // run twice: "*** RIVER 2 *** [6c 9s Jh 8c] [6s]"
      if (m[2] > 1) d.boards[m[2] - 1] = bracketed(m[3]);
      else d.street(m[1].toLowerCase(), bracketed(m[3]));
      continue;
    }
    if ((m = line.match(/^\*\*\* SHOW DOWN(?: (\d))? \*\*\*/))) { run = (m[1] || 1) - 1; continue; }
    if (/^\*\*\* SUMMARY \*\*\*/.test(line)) { ended = true; continue; }
    if (ended) {
      if ((m = line.match(/^Total pot (\S+)(?: \| Rake (\S+))?(?: \| JP Fee (\S+))?/))) potAfter(d, m);
      else if ((m = line.match(/^Seat (\d+): .*? won (\S+)/))) last.push({ seat: d.seats.find(s => s.no === +m[1]), x: chipsOf(m[2]) });
      continue;
    }
    if ((m = line.match(/ Seat #(\d+) is the button$/))) { d.button = +m[1]; if (ACR_CAP.test(line)) d.odd(CAPPED); continue; }
    if ((m = line.match(/^Seat (\d+): (.+) \(([^()]*)\)(?: is sitting out)?$/))) { d.sit(+m[1], m[2], chipsOf(m[3])); continue; }
    if ((m = line.match(/^Dealt to (.+) \[([^\]]+)\]$/))) {
      const seat = d.seats.find(s => s.name === m[1]);
      if (seat) d.dealt(seat, cardList(m[2]));
      continue;
    }
    if (/^Uncalled bet \(/.test(line)) { returned = true; continue; }
    const [seat, said] = d.who(line);
    if (!seat) continue;
    if ((m = said.match(/^posts (ante|the small blind|the big blind|dead) (\S+)/))) {
      // "posts dead $0.07" is a big blind to come in with and a small blind for the pot
      const x = chipsOf(m[2]), live = m[1] === 'dead' && x >= d.bb ? d.bb : 0;
      if (live) d.move(seat, 'extra', live);
      if (!live || x - live > EPS / 2) d.move(seat, { ante: 'ante', 'the small blind': 'sb', 'the big blind': 'bb', dead: 'dead' }[m[1]], x - live);
    }
    else if (/^posts /.test(said)) d.odd('an unusual blind');
    else if (/^folds/.test(said)) d.move(seat, 'fold');
    else if (/^checks/.test(said)) d.move(seat, 'check');
    else if ((m = said.match(/^(calls|bets) (\S+)/))) d.move(seat, m[1].slice(0, -1), chipsOf(m[2]), NaN, /all-in/.test(said));
    else if ((m = said.match(/^raises (\S+) to (\S+)/))) d.move(seat, 'raise', chipsOf(m[1]), chipsOf(m[2]), /all-in/.test(said));
    else if ((m = said.match(/^caps (\S+)/))) { d.move(seat, 'shove', chipsOf(m[1])); d.odd(CAPPED); }
    else if ((m = said.match(/^shows \[([^\]]+)\](?: \(([^\[)]*))?/))) d.shows.push({ seat, cards: cardList(m[1]), rank: (m[2] || '').trim(), run });
    else if ((m = said.match(/^collected (\S+) from /))) d.won.push({ seat, x: chipsOf(m[1]), run });
  }
  if (!d.won.length) d.won = last.filter(w => w.seat);
  // a big blind nobody plays against has no "Uncalled bet" line, it is in the pot
  d.withBack = !returned;
  return d;
}
// A bounty that was won is the only word of a knockout tournament.
function acrNotes(lines, notes) {
  const tour = (lines[0].match(/Tournament #(\d+)/) || [])[1];
  if (tour && lines.some(l => / wins \S+ bounty /.test(l))) notes.ko.add(tour);
}

// ------------------------------------------------------------- iPoker --

// XML: a <session> with the stakes and the user's name, then a <game> for every
// hand. An action is a number: 0 fold, 1 and 2 the blinds, 3 call, 4 check, 5
// bet, 7 all-in, 15 ante, 23 raise, 8 and 9 for who sits the hand out. A raise
// is what it comes to, the others what goes in now. A card has its suit first
// ("S10"). `bet` is all a player put in, `win` what they took; until the clients
// that write their version, cash games counted what nobody called into `win`.
function ipoker([first, session, game], notes) {
  const d = new Deal(`ipoker-${attrs(first).gamecode}`);
  const tag = name => (session.match(new RegExp(`<${name}>([^<]*)`)) || ['', ''])[1].trim();
  d.date = xmlDate((game.match(/<startdate>([^<]*)/) || [])[1]);
  const players = tagsIn(game, 'player').filter(p => p.name), named = new Map();
  // the currency stands before a number or behind it: "€0.05/€0.10", "0,01€/0,02€"
  const stakes = tag('gametype').match(/(\d[\d.,]*)\D*\/\D*(\d[\d.,]*)/);
  if (!stakes) {
    // no stakes: a tournament, if its chips are not money. Its number ends the
    // table's name, "Twister $1 SNG, 500123"
    if (players.some(p => /[^\d.,\s]/.test(p.chips))) return d;
    d.tour = tag('tournamentcode') || (tag('tablename').match(/(\d{5,})\D*$/) || [])[1] || '';
    d.ko = koOf(tag('tournamentname'));
    d.rake = 0;
  } else if (!/<client_version>/.test(session)) d.withBack = true;
  for (const p of players) {
    named.set(p.name, d.sit(+p.seat, p.name, chipsOf(p.chips)));
    if (p.dealer === '1') d.button = +p.seat;
    if (p.rakeamount) d.rake = (d.rake || 0) + chipsOf(p.rakeamount);
  }

  const me = tag('nickname'), acts = [[], [], [], [], []], board = [[], [], [], [], []], cards = new Map();
  for (const round of game.split(/(?=<round\b)/).slice(1)) {
    const n = Math.max(1, +attrs(round.slice(0, round.indexOf('>'))).no);
    acts[n]?.push(...tagsIn(round, 'action'));
    for (const m of round.matchAll(/<cards\b([^>]*)>([^<]*)</g)) {
      const { type, player } = attrs(m[1]);
      const list = m[2].trim().split(/\s+/).filter(c => /^[shdc](?:10|[2-9tjqka])$/i.test(c)).map(c => c.slice(1).toUpperCase() + c[0].toLowerCase());
      if (type !== 'Pocket') board[n]?.push(...list);
      else if (named.has(player)) {
        const seat = named.get(player);
        if (list.length === 2) cards.set(seat, list);
        d.dealt(seat, player === me && list.length === 2 ? list : null);
      }
    }
  }

  // in a tournament the big blind is what was posted, unless that was all the
  // player had: then it is what goes with that small blind elsewhere in the file
  const posts = acts[1].sort((a, b) => a.no - b.no), chips = p => named.get(p.player)?.chips - posts.reduce((a, o) => a + (o.type === '15' && o.player === p.player ? chipsOf(o.sum) : 0), 0);
  const [small, big] = ['1', '2'].map(type => posts.find(a => a.type === type && chips(a) > chipsOf(a.sum)));
  const level = small && `${attrs(session).sessioncode} ${chipsOf(small.sum)}`;
  if (stakes) d.bb = chipsOf(stakes[2]);
  else if (big) { d.bb = chipsOf(big.sum); if (level) notes.bb.set(level, d.bb); }
  else d.bb = notes.bb.get(level) || 0;

  const posted = {};
  for (let n = 1; n <= 4; n++) {
    if (n > 1) {
      if (!board[n].length && !acts[n].length) continue;
      d.street(['flop', 'turn', 'river'][n - 2], board[n]);
    }
    for (const a of acts[n].sort((x, y) => x.no - y.no)) {
      const seat = named.get(a.player), x = chipsOf(a.sum), type = +a.type;
      if (type === 8 || type === 9) { if (seat?.plays && d.moves.some(o => o.seat === seat)) d.move(seat, 'fold'); continue; }
      if (!seat) { d.odd(NO_SEAT); continue; }
      if (type === 1 || type === 2) {
        // a second one is posted to come in, what is more than the big blind is dead
        const live = Math.min(x, d.bb);
        d.move(seat, posted[type] ? 'extra' : type === 1 ? 'sb' : 'bb', live);
        if (x - live > EPS / 2) d.move(seat, 'dead', x - live);
        posted[type] = true;
      }
      else if (type === 23) d.move(seat, 'raise', NaN, x);
      else if (IPOKER_MOVE[type]) d.move(seat, IPOKER_MOVE[type], x);
      else d.odd('a move that cannot be read');
    }
  }
  for (const p of players) {
    const seat = named.get(p.name);
    // (in a tournament with antes `bet` can be an ante too high, and `win` alone has to fit)
    if (stakes && (seat.plays || chipsOf(p.bet) > 0)) d.bets.push({ seat, x: chipsOf(p.bet) });
    if (chipsOf(p.win) > 0) d.won.push({ seat, x: chipsOf(p.win) });
  }
  const live = d.stayed();
  if (live.length > 1) for (const seat of live) if (cards.has(seat)) d.shows.push({ seat, cards: cards.get(seat), rank: '' });
  return d;
}
const IPOKER_MOVE = { 0: 'fold', 3: 'call', 4: 'check', 5: 'bet', 7: 'shove', 15: 'ante' };
const attrs = tag => {
  const all = {};
  for (const m of tag.matchAll(/(\w+)="([^"]*)"/g)) all[m[1]] = m[2];
  return all;
};
const tagsIn = (xml, name) => Array.from(xml.matchAll(new RegExp(`<${name}\\b([^>]*)>`, 'g')), m => attrs(m[1]));
// "2017/01/23 22:27:48", "07-Apr-2014 00:57:23", "30/01/2012 02:30"
function xmlDate(text) {
  const m = String(text ?? '').match(/^\s*(\d{1,2})([/-])(\w+)\2(\d{4})(?: +(\d{1,2}:\d{2}(?::\d{2})?))?/);
  return m ? stamp(m[4], /\d/.test(m[3]) ? m[3] : monthNo(m[3]), m[1], m[5]) : dateOf(text);
}

/** iPoker's hands taken out of a text: `[<game ..>, the session's head, the hand]` each, and the text that is left. */
export function xmlHands(text) {
  if (!/<game\s[^>]*gamecode=/.test(text)) return { hands: [], rest: text };
  const hands = [];
  let rest = '';
  for (const part of text.split(/(?=<session\b)/)) {
    const [session, ...games] = part.split(/(?=<game\s)/);
    if (!session.startsWith('<session') || !games.length) { rest += part; continue; }
    for (const game of games) hands.push([game.slice(0, game.indexOf('>') + 1), session, game]);
    const last = games[games.length - 1], end = last.indexOf('</game>');
    if (end >= 0) { rest += last.slice(end + 7); hands[hands.length - 1][2] = last.slice(0, end); }
  }
  return { hands, rest };
}

// ------------------------------------------------------------- Betclic --

// Betclic's own program, since December 2024 (the files before that are iPoker's).
// A hand opens with "*** HEADER ***" and a line for each fact: "Game Mode: Spin",
// "Blinds: 15/30", "Total Pot: 395". A player's place stands behind their chips,
// "Seat 1: name (680) [BTN SB Hero]", where "Hero" is the user, and a move has the
// clock in front, "22:53:09 - name: Raises to 680 and is all-in". The newest hand
// comes first. "Total Pot" is before the rake. The part of a bet nobody called is
// in it, and in what its player took, when nobody was left to call it, but not when
// an all-in was called for less.
function betclic(lines, notes) {
  const head = betclicHead(lines), d = new Deal(`betclic-${head['Hand ID'] || ''}`), at = {};
  d.date = dateOf(head['Date & Time']);
  d.bb = chipsOf((head.Blinds || '').split('/')[1]);
  d.pot = chipsOf(head['Total Pot']);
  d.rake = chipsOf(head.Rake);
  if (!/^Cash/i.test(head['Game Mode'])) {
    d.tour = head['Game ID'] || '';
    d.ko = koOf([head['Tournament Type'], head['Game Name']].join(' '));
    const least = notes.least.get(d.tour);   // (see `betclicNotes`)
    if (near(least, chipsOf(head['Buy In']) / 2)) d.start = least;
  }
  let part = '';
  for (const line of lines.slice(1)) {
    let m;
    if ((m = line.match(/^\*{3} (.+?) \*{3}(.*)$/))) {
      part = m[1];
      if (/^(?:FLOP|TURN|RIVER)$/.test(part)) d.street(part.toLowerCase(), bracketed(m[2]));
      // (no board run more than once has been seen)
      else if (!/^(?:PLAYERS|HOLE CARDS|PRE-FLOP|SHOWDOWN|SUMMARY)$/.test(part)) d.odd('a part of the hand cannot be read');
      continue;
    }
    if (part === 'PLAYERS') {
      if (!(m = line.match(/^Seat (\d+): (.+) \(([^()]*)\)(?: \[([^\]]*)\])?$/))) continue;
      const [chips, bounty] = m[3].split(', '), seat = d.sit(+m[1], m[2], chipsOf(chips));
      if (bounty) seat.bounty = chipsOf(bounty);
      for (const place of (m[4] || '').split(' ')) at[place] = seat;
      if (at.BTN === seat) d.button = seat.no;
    }
    else if (part === 'HOLE CARDS') {
      // the user's, and those of everybody who showed at the end
      const [seat, said] = d.who(line, ': ');
      if (seat) d.dealt(seat, seat === at.Hero ? bracketed(said) : null);
    }
    else if (part === 'SHOWDOWN') {
      const [seat, said] = d.who(line);
      if (seat && (m = said.match(/^shows \[([^\]]+)\](?: \(([^()]*)\))?/))) d.shows.push({ seat, cards: cardList(m[1]), rank: (m[2] || '').toLowerCase() });
    }
    else if (part === 'SUMMARY') {
      // "wins main pot of 63", "wins 1st side pot of 78", and no other "wins": a bounty and a prize are not from the pot
      const [seat, said] = d.who(line);
      if (seat && (m = said.match(/^wins (?:main|\S+ side) pot of (.+)$/))) d.won.push({ seat, x: chipsOf(m[1]) });
    }
    else if (part) {
      const [seat, said] = d.who(line.replace(/^\d+:\d+:\d+ - /, ''), ': ');
      if (!seat) { if (/: (?:Posts|Folds|Checks|Calls|Bets|Raises)\b/.test(line)) d.odd(NO_SEAT); continue; }
      const allin = / and is all-in$/.test(said);
      // a blind from a player whose place it is not is posted to come in: a small one is dead
      if ((m = said.match(/^Posts (Ante|SB|BB) (.+)$/))) d.move(seat, m[1] === 'Ante' ? 'ante' : at[m[1]] === seat ? m[1].toLowerCase() : m[1] === 'SB' ? 'dead' : 'extra', chipsOf(m[2]));
      else if (/^Posts\b/.test(said)) d.odd('an unusual blind');
      else if (/^Folds/.test(said)) d.move(seat, 'fold');
      else if (/^Checks/.test(said)) d.move(seat, 'check');
      else if ((m = said.match(/^(Calls|Bets) (.+)$/))) d.move(seat, m[1] === 'Calls' ? 'call' : 'bet', chipsOf(m[2]), NaN, allin);
      else if ((m = said.match(/^Raises to (.+)$/))) d.move(seat, 'raise', NaN, chipsOf(m[1]), allin);
      // the rest moves no chips: "Sits out" (a fold follows in a line of its own), "Disconnected"
    }
  }
  return d;
}
/** What stands above the players, "Hand ID: 01KE..." as { 'Hand ID': '01KE...' }. */
const betclicHead = lines => Object.fromEntries(lines.slice(1, lines.findIndex(l => /^\*{3} PLAYERS/.test(l))).map(l => l.split(/: (.*)/).slice(0, 2)));
// A knockout has every player's bounty beside their chips, "(79307, €0.60
// bounty)", and no line for what it was at the start. In an SKO that is half of the
// buy-in. A bounty only grows, so the smallest one of the tournament in this file
// has to be just that; where it is not, nobody's bounty is handed on.
function betclicNotes(lines, notes) {
  const tour = betclicHead(lines)['Game ID'];
  for (const line of lines) {
    const m = line.match(/^Seat \d+: .+ \([^(),]+, ([^()]+) bounty\)/);
    if (m) notes.least.set(tour, Math.min(notes.least.get(tour) ?? Infinity, chipsOf(m[1])));
  }
}

const dateOf = text => {
  const m = String(text ?? '').match(/(\d{4})[/-](\d{1,2})[/-](\d{1,2})(?:[ T]+(\d{1,2}:\d{1,2}(?::\d{1,2})?))?/);
  return m ? stamp(m[1], m[2], m[3], m[4]) : '';
};
const monthNo = name => 'JanFebMarAprMayJunJulAugSepOctNovDec'.indexOf(name) / 3 + 1;
const two = x => String(x).padStart(2, '0');
const stamp = (y, m, d, time) => (Number.isInteger(+m) ? `${y}-${two(m)}-${two(d)}${time ? ` ${time.split(':').map(two).join(':')}` : ''}` : '');
const bracketed = text => (String(text).match(/\[([^\]]*)\]/g) || []).flatMap(g => cardList(g.slice(1, -1)));

// ------------------------------------------------------- which site, which game --

const SITES = [
  { site: 'ignition', first: /^(?:Ignition|Bovada|Bodog(?:\.\w+| UK)?) Hand #/, read: ignition, note: ignitionNotes, holdem: h => /\bHOLDEM/.test(h[0]) && !/Fixed Limit|Pot Limit/.test(h[0]) },
  { site: '888', first: /^\*{5} (?!Hand History).*Hand History for Game \S+ \*{5}/i, read: eightEightEight, note: eightNotes, holdem: h => h.slice(1, 4).some(l => / Blinds No Limit Holdem\b/.test(l)) },
  { site: 'party', first: /^\*{5} Hand History for Game \S+ \*{5}/i, read: party, note: partyNotes, holdem: h => /\bNL\s+(?:Texas\s+)?Hold'?em|Texas Hold'?em Game Table \(NL\)/.test(h[1]) },
  { site: 'acr', first: /^Game started at: \d/, read: acrOld, holdem: acrOldHoldem },
  { site: 'acr', first: /^(?:Game )?Hand #\d+ - /, read: acrNew, note: acrNotes, holdem: h => /- Holdem ?\(No Limit\) -/.test(h[0]) },
  { site: 'ipoker', first: /^<game\s[^>]*gamecode=/, read: ipoker, holdem: h => /<gametype>\s*Holdem (?:NL|SL|БЛ|No ?limit)(?=[\s<])/i.test(h[1]) },
  { site: 'winamax', first: /^Winamax Poker - (?!Tournament summary)/, read: winamax, holdem: h => /- Holdem no limit \(/i.test(h[0]) },
  { site: 'betclic', first: /^\*{3} HEADER \*{3}/, read: betclic, note: betclicNotes, holdem: h => /^NL (?:Texas )?Hold.?em$/i.test(betclicHead(h)['Game Type']) },
];
// (888's first line has the site's name in it, partypoker's has not)
const FIRST = /^(?:Ignition|Bovada|Bodog|Winamax Poker - |\*{5} |\*{3} HEADER |Game started at: |(?:Game )?Hand #\d+ - |<game )/;

/** The reader for a hand whose first line this is, or null. */
export const siteOf = line => (FIRST.test(line) && SITES.find(s => s.first.test(line))) || null;
/** 'holdem' (no-limit), or 'other' for the games left out. */
export const siteGame = (site, lines) => (site.holdem(lines) ? 'holdem' : 'other');
/** What only the file as a whole says about its hands, for `siteLines`. */
export function siteNotes(blocks) {
  const notes = { ko: new Set(), bb: new Map(), least: new Map(), suits: false };
  for (const lines of blocks) siteOf(lines[0])?.note?.(lines, notes);
  return notes;
}
/** A hand's number as its site has it: a reader here puts the site in front, since two sites may use the same number. */
export const siteNumber = id => String(id ?? '').replace(/^(?:winamax|ignition|888|party|acr|ipoker|betclic)-/, '');
/** One hand of a site as PokerStars-style lines (see `writeOut`). */
export const siteLines = (site, lines, notes = siteNotes([lines])) => writeOut(site.read(lines, notes));

/**
 * A file's bytes as text. Most files are UTF-8; ACR's are often UTF-16, and
 * older ones are in the letters of the user's own Windows.
 */
export function textOf(bytes) {
  const b = new Uint8Array(bytes), as = code => new TextDecoder(code).decode(b);
  // UTF-16 has a mark in front, or a 0 beside every plain letter
  const wide = (b[0] === 0xff && b[1] === 0xfe) || (b[0] && !b[1] && b[2] && !b[3]) ? 'utf-16le'
    : (b[0] === 0xfe && b[1] === 0xff) || (!b[0] && b[1] && !b[2] && b[3]) ? 'utf-16be' : '';
  let text = as(wide || 'utf-8');
  // bytes that are no UTF-8, and not one letter that only UTF-8 has
  if (!wide && text.includes('\ufffd') && !/[\u00a0-\ufffc]/.test(text)) text = as('windows-1252');
  return text.replace(/\0/g, '');
}
