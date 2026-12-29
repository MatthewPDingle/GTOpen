// Hand history reader for My Hands: the text a poker site (or a converter)
// writes, turned into plain hands the checker can walk.
//
// It reads the PokerStars-style text that most sites and converters write,
// and CoinPoker's own export, which looks like it but is not the same: the
// game is "NLH", an all-in of any kind is "ALLIN <chips added>", a straddle
// comes after the cards as "STRADDLE <chips>", a returned bet is "RETURN",
// and a hand run twice calls its streets "FIRST FLOP", "SECOND TURN".
// Sites that write in words of their own (Winamax, Betclic, Ignition, Bovada,
// Bodog, 888poker, partypoker, ACR, iPoker) have their readers in
// `hand_sites.js`: they turn a hand into such PokerStars-style lines, and
// `readHand` reads those. One file may hold hands of several sites; the `id`
// of a hand read that way has its site in front ("winamax-..."), since two
// sites may use the same number.
// Pure: no page, no server (`node tools/test_hand_history.mjs`).
//
// What comes out, per hand (amounts in big blinds, seats in the order they
// act before the flop, so the big blind is last):
//   { id, date, bb, n, seats: [{ pos, stack }], hero, cards: ['Ah','Kd'],
//     ante, posts: [..], pre: [..], flop: [..], turn: [..], river: [..],
//     board: ['Qh','8s','4d','2c','Ks'], odd, end }
// An action is { p, a, to?, allin? }: p the seat's index, a one of fold /
// check / call / bet / raise, `to` what the seat has put in on that street
// once the action is made. `odd` says in a few words why a hand cannot be
// checked (a straddle, a dead blind, a bomb pot); such a hand is still
// listed. Hands of another game (Omaha, a bomb pot) are counted and left out.
// `ante` is what every seat paid; where they paid different antes (a big blind
// ante, a dead blind) it is the biggest, and `antes` has each seat's.
// A tournament hand has `tour`, the tournament's number as the file has it
// ('' when it has none): whether it can be checked depends on its stacks and
// the game (`gameFit` in hand_check.js). In a knockout tournament it also has
// `ko`, 'ko' or 'mystery' (where the name says so), and `heads`, each seat's
// bounty counted in starting bounties, when the file has both: PokerStars and
// Betclic write every player's bounty beside their chips, GGPoker writes none.
// `end` is how the hand ended, when the file says: `{ won: { seat: bb },
// shown: { seat: ['Qs','Qc'] }, rank: { seat: 'Three Of A Kind' }, out:
// { seat: bb }, runs: [{ board, won, rank }] }`. `won` is what a seat took
// from the pot, `shown` the cards a seat turned over (a mucked hand is not
// in it), `rank` the file's own words for that hand, `out` what a seat was
// paid for cashing out of an all-in (CoinPoker; the pot share then stays
// with the house). `runs` is only there when the board was run more than
// once: one entry per board, and `won` is the total. Parts with nothing in
// them are left out (`won` is always there), and a file that says nothing
// of the ending gives no `end`.
// Nobody's name is kept: the other players are only their seats.

import { positionsFor } from './seat_names.js';
import { siteOf, siteGame, siteLines, siteNotes, xmlHands, apart } from './hand_sites.js';

const HEADER = /^(?:[A-Za-z0-9.-]+ )*?(?:Hand|Game) #([A-Za-z0-9-]+)\s*:/;
const TOURNAMENT = /Tournament|Tourney|Sit ?& ?Go|Spin/i;
// A tournament with bounties: the site's word for it, or a buy-in in three
// parts ("$4.60+$4.60+$0.80": prize pool, bounty, fee), whose middle is what
// every player's bounty was at the start.
const THREE_PARTS = /\d[\d.,]*\+\D{0,2}(\d[\d.,]*)\+\D{0,2}\d/;
const KNOCKOUT = /Bount(?:y|ies)|Knock-?out|\bP?KO\b/i;
const STREETS = { 'HOLE CARDS': 'pre', FLOP: 'flop', TURN: 'turn', RIVER: 'river' };

/** The game a hand's first line names: 'holdem' (no-limit), 'bomb' (a bomb pot) or 'other'. */
export function gameOf(head) {
  const text = String(head ?? '');
  if (/Bomb ?Pot/i.test(text)) return 'bomb';
  return (/Hold'?em/i.test(text) && /No Limit/i.test(text)) || /\bNLH\b/.test(text) ? 'holdem' : 'other';
}

/** "$1,250.50", "€1,50", "€1.250,50", "₮0.25", "100" as a number; NaN when there is none. */
export function amount(text) {
  const m = String(text ?? '').match(/\d+(?:[.,]\d+)*|\.\d+/);
  if (!m) return NaN;
  let s = m[0];
  const comma = s.lastIndexOf(','), dot = s.lastIndexOf('.');
  if (comma >= 0 && dot >= 0) {
    s = comma > dot ? s.replace(/\./g, '').replace(',', '.') : s.replace(/,/g, '');
  } else if (comma >= 0) {
    s = s.indexOf(',') === comma && s.length - comma - 1 <= 2 ? s.replace(',', '.') : s.replace(/,/g, '');
  } else if (dot >= 0 && s.indexOf('.') !== dot) {
    s = s.replace(/\./g, '');
  }
  return parseFloat(s);
}

/** "Ah", "10h" or "ah" as "Ah"; null for anything else. */
export function readCard(text) {
  const m = String(text ?? '').trim().match(/^(10|[2-9TJQKAtjqka])([shdcSHDC])$/);
  if (!m) return null;
  return (m[1] === '10' ? 'T' : m[1].toUpperCase()) + m[2].toLowerCase();
}

const cardsIn = text => (text.match(/\[([^\]]*)\]/g) || [])
  .flatMap(group => group.slice(1, -1).trim().split(/\s+/)).map(readCard);

/** The file cut into one block of lines per hand. */
export function splitHands(text) {
  const { hands, rest } = xmlHands(String(text ?? '').replace(/^﻿/, ''));
  const lines = apart(rest).split(/\r?\n/);
  let now = null;
  for (const raw of lines) {
    const line = raw.trim();
    if (siteOf(line) || HEADER.test(line)) { now = [line]; hands.push(now); }
    else if (now && line) now.push(line);
  }
  return hands;
}

// A line that starts with a seated player's name and ": ": the longest name
// wins, since a name may hold a colon or be the start of another's.
function speaker(line, names) {
  let best = null;
  for (const name of names) {
    if (line.startsWith(name + ': ') && (!best || name.length > best.length)) best = name;
  }
  return best;
}

const r4 = x => Math.round(x * 1e4) / 1e4;

/** One hand's lines as a hand. Never throws: what cannot be read is `odd`. */
export function readHand(lines) {
  const head = lines[0] || '';
  const hand = {
    id: (head.match(HEADER) || [])[1] || '', date: '', bb: 0, n: 0, seats: [], hero: -1, cards: [],
    ante: 0, posts: [], pre: [], flop: [], turn: [], river: [], board: [], odd: null,
  };
  const odd = why => { if (!hand.odd) hand.odd = why; return hand; };
  // (PokerStars writes the hours before ten with one digit)
  const date = head.match(/(\d{4})[/-](\d{2})[/-](\d{2})(?:[ T](\d{1,2}:\d{2}(?::\d{2})?))?/);
  if (date) hand.date = `${date[1]}-${date[2]}-${date[3]}${date[4] ? ' ' + date[4].replace(/^\d:/, '0$&') : ''}`;
  const tour = TOURNAMENT.test(head);
  if (tour) hand.tour = (head.match(/(?:Tournament|Tourney) #(\w+)/i) || [])[1] || '';
  const game = gameOf(head);
  if (game !== 'holdem') odd(game === 'bomb' ? 'a bomb pot' : 'not no-limit hold’em');

  // seats and stacks, up to the hole cards
  const deal = lines.findIndex(l => /^\*\*\* HOLE CARDS \*\*\*/.test(l));
  if (deal < 0) return odd('no cards were dealt');
  const button = +(lines.slice(0, deal).map(l => l.match(/Seat #(\d+) is the button/)).find(Boolean) || [])[1];
  const seated = [];
  const start = tour ? amount((head.match(THREE_PARTS) || [])[1]) : NaN;
  if (tour && (KNOCKOUT.test(head) || start > 0)) hand.ko = /Mystery/i.test(head) ? 'mystery' : 'ko';
  // a tournament deals in a player who is sitting out: they post and fold
  const plays = name => lines.some(l => l.startsWith(name + ': ') && /^(?:posts|folds|checks|calls|bets|raises)\b/.test(l.slice(name.length + 2)));
  for (const line of lines.slice(1, deal)) {
    // "(1500 in chips)", in a knockout "(1500 in chips, $2.50 bounty)"
    const m = line.match(/^Seat (\d+): (.+) \((\S+) in chips(,[^)]*)?\)(.*)$/);
    if (!m) continue;
    const bounty = /bounty/i.test(m[4] || '') ? amount(m[4].slice(1)) : NaN;
    if (tour && bounty >= 0) hand.ko ||= 'ko';
    if (/out of hand/i.test(m[5]) || (/sitting out/i.test(m[5]) && !(tour && plays(m[2])))) continue;
    seated.push({ seat: +m[1], name: m[2], chips: amount(m[3]), bounty });
  }
  if (seated.length < 2) return odd('fewer than two players');
  if (seated.length > 9) return odd('more than nine players');
  if (new Set(seated.map(s => s.name)).size !== seated.length) return odd('two players share a name');
  const names = seated.map(s => s.name);

  // what was posted
  const posted = new Map(seated.map(s => [s.name, { ante: 0, blind: 0, both: 0, kind: '' }]));
  let bbPoster = null, sbPoster = null, bbChips = 0;
  for (const line of lines.slice(1, deal)) {
    // money the card room puts in the pot before the deal: "SPLASH dropped ₮0.40"
    if (/^(?:[A-Z]+ )?SPLASH dropped\b/i.test(line)) { odd('a splash pot'); continue; }
    const who = speaker(line, names);
    if (!who || !/: posts /.test(line)) continue;
    const rest = line.slice(who.length + 2);
    // the amount is the first word with a digit: "posts auto big blind ₮0.02",
    // "posts small blind ₮0.01 ALLIN"
    const m = rest.match(/^posts (the ante|ante|small blind|big blind|straddle|.+?) (\S*\d\S*)/);
    const p = posted.get(who);
    if (!m) { odd('an unusual blind'); continue; }
    const chips = amount(m[2]);
    if (/ante/.test(m[1])) p.ante += chips;
    else if (m[1] === 'small blind' && !sbPoster && !/\bdead\b/i.test(rest)) { sbPoster = who; p.blind += chips; p.kind = 'sb'; }
    else if (m[1] === 'big blind' && !bbPoster && !/\bdead\b/i.test(rest)) { bbPoster = who; p.blind += chips; p.kind = 'bb'; bbChips = chips; }
    else if (m[1] === 'straddle') { p.blind += chips; odd('a straddle'); }
    else if (/small\s*(?:&|and)\s*big blinds/i.test(m[1])) { p.both += chips; odd('an extra blind was posted'); }
    else if (/dead/i.test(m[1]) || /\bdead\b/i.test(rest)) { p.ante += chips; odd('an extra blind was posted'); }
    else { p.blind += chips; odd('an extra blind was posted'); }
  }
  // the stakes: "(0.50/1.00" in the header, else the big blind that was posted
  const stakes = head.match(/\(\D{0,3}([\d.,]+)\s*\/\s*\D{0,3}([\d.,]+)/);
  const bb = stakes ? amount(stakes[2]) : bbChips;
  if (!(bb > 0)) return odd('no big blind');
  for (const p of posted.values()) {
    if (!(p.both > 0)) continue;
    if (p.both > bb) { p.ante += p.both - bb; p.blind += bb; }
    else p.blind += p.both;
  }
  hand.bb = bb;
  if (!bbPoster) return odd('no big blind was posted');
  if (bbChips < bb - 1e-9) odd('the big blind was short');

  // the order they act in before the flop: after the big blind, round to it
  seated.sort((a, b) => a.seat - b.seat);
  const at = seated.findIndex(s => s.name === bbPoster);
  const order = [...seated.slice(at + 1), ...seated.slice(0, at + 1)];
  const n = order.length;
  hand.n = n;
  const pos = positionsFor(n);
  const index = new Map(order.map((s, i) => [s.name, i]));
  // the small blind sits just before the big blind (the button, heads-up)
  if (sbPoster ? index.get(sbPoster) !== n - 2 : true) odd(sbPoster ? 'the blinds are out of order' : 'no small blind was posted');
  if (Number.isFinite(button)) {
    const btn = order.findIndex(s => s.seat === button);
    if (btn !== (n === 2 ? 0 : n - 3)) odd('the button is not where the blinds say');
  }
  const antes = order.map(s => posted.get(s.name).ante);
  hand.ante = r4(Math.max(...antes) / bb);
  if (antes.some(a => Math.abs(a - antes[0]) > 1e-9)) {
    hand.antes = antes.map(a => r4(a / bb));
    odd('not everyone paid the same ante');
  }
  hand.posts = order.map(s => r4(posted.get(s.name).blind / bb));
  hand.seats = order.map((s, i) => ({ pos: pos[i], stack: r4(s.chips / bb) }));
  if (hand.ko && start > 0 && order.every(s => s.bounty >= 0)) hand.heads = order.map(s => r4(s.bounty / start));

  // the cards and the action
  let street = 'pre';
  const put = order.map(s => posted.get(s.name).blind);   // chips in on this street
  const left = order.map((s, i) => s.chips - antes[i] - put[i]);
  // (a call is the whole big blind where that player was all-in with less)
  let high = Math.max(bb, ...put);
  // how it ended: once the action is over only who showed and who took what
  // is read. `run` is the board those lines belong to (0 the first).
  const runs = [];
  const runAt = k => (runs[k] ||= { board: [], won: {}, rank: {} });
  const out = {}, shown = {};
  let over = false, run = 0;
  for (const line of lines.slice(deal + 1)) {
    const mark = line.match(/^\*\*\* ([A-Z ]+?) \*\*\*(.*)$/);
    if (mark) {
      const name = mark[1].trim();
      if (/SUMMARY/.test(name)) break;
      const nth = RUNS[name.split(' ')[0]] || 0;
      if (/SHOW ?DOWN/.test(name)) { over = true; run = nth; continue; }
      // run more than once: everyone is all-in by the time the boards part, so
      // the first board ("FIRST FLOP") holds every decision; of the others only
      // the cards are kept, for the end of the replay
      if (nth) {
        over = true;
        const cards = cardsIn(mark[2]);
        if (cards.length >= 3 && cards.length <= 5 && !cards.includes(null)) runAt(nth).board = cards;
        continue;
      }
      if (over) continue;
      const next = STREETS[name.replace(/^FIRST /, '')];
      if (!next || next === 'pre') continue;
      const cards = cardsIn(mark[2]);
      const want = { flop: 3, turn: 4, river: 5 }[next];
      if (cards.length !== want || cards.includes(null) || hand.board.length !== (next === 'flop' ? 0 : want - 1)) {
        odd('the board cannot be read');
        break;
      }
      hand.board = cards;
      street = next;
      put.fill(0);
      high = 0;
      continue;
    }
    const dealt = line.match(/^Dealt to (.+) \[([^\]]+)\]/);
    if (dealt) {
      const cards = dealt[2].trim().split(/\s+/).map(readCard);
      if (index.has(dealt[1]) && cards.length === 2 && !cards.includes(null)) {
        hand.hero = index.get(dealt[1]);
        hand.cards = cards;
      }
      continue;
    }
    const who = speaker(line, names);
    const got = taker(line, names);
    if (got && (!who || got.name.length > who.length)) {
      // "<name> collected ₮5.70 from pot" (also "from side pot"), and CoinPoker's
      // "<name> cashed out the hand for ₮0.45 | Cash Out Fee ₮0.01"
      const chips = amount(got.rest.replace(/^\D*/, ''));
      if (Number.isFinite(chips)) {
        const p = index.get(got.name);
        const to = got.cashed ? out : runAt(run).won;
        to[p] = r4((to[p] || 0) + chips / bb);
      }
      continue;
    }
    if (!who) continue;
    const p = index.get(who);
    const rest = line.slice(who.length + 2);
    // "shows [Qs Qc] (Three Of A Kind)": the cards, and the file's words for the hand
    const shows = rest.match(/^shows \[([^\]]+)\](?:\s*\(([^)]*)\))?/);
    if (shows) {
      const cards = shows[1].trim().split(/\s+/).map(readCard);
      if (cards.length === 2 && !cards.includes(null)) {
        shown[p] = cards;
        if (shows[2]) runAt(run).rank[p] = shows[2].trim();
      }
      continue;
    }
    if (over) continue;
    // CoinPoker: a straddle is the first line after the cards, "STRADDLE ₮0.04"
    const straddle = rest.match(/^STRADDLE (\S+)/);
    if (straddle) {
      const chips = amount(straddle[1]);
      if (street !== 'pre' || hand.pre.length || !Number.isFinite(chips)) { odd('an unusual blind'); break; }
      left[p] -= chips;
      put[p] += chips;
      high = Math.max(high, put[p]);
      hand.posts[p] = r4(put[p] / bb);
      odd('a straddle');
      continue;
    }
    // CoinPoker: "ALLIN ₮6.25" is a call, a bet or a raise, by what it faces;
    // the amount is what goes in now
    const shove = rest.match(/^ALLIN (\S+)/);
    let verb = (rest.match(/^(folds|checks|calls|bets|raises)\b/) || [])[1];
    if (shove) verb = put[p] + amount(shove[1]) <= high + 1e-9 ? 'calls' : high > 0 ? 'raises' : 'bets';
    if (!verb) continue;   // shows, mucks, a returned bet, chat, time bank
    const allin = !!shove || /all-in/i.test(rest);
    const step = { p, a: { folds: 'fold', checks: 'check', calls: 'call', bets: 'bet', raises: 'raise' }[verb] };
    if (verb === 'calls' || verb === 'bets' || verb === 'raises') {
      let to;
      if (shove) to = put[p] + amount(shove[1]);
      else if (verb === 'raises') {
        to = amount((rest.match(/\bto\s+(\S+)/) || [])[1]);
        // "raises $98.90 and is all-in", with no "to": everything the player has
        if (!Number.isFinite(to) && allin) to = put[p] + left[p];
      }
      else if (verb === 'bets') to = put[p] + amount(rest.slice(5));
      else to = Math.min(high, put[p] + amount(rest.slice(6)));
      if (!Number.isFinite(to)) { odd('an amount cannot be read'); break; }
      left[p] -= to - put[p];
      put[p] = to;
      high = Math.max(high, to);
      step.to = r4(to / bb);
      if (allin || left[p] < 1e-9) step.allin = true;
    }
    hand[street].push(step);
  }
  if (hand.hero < 0) odd('your cards are not in the hand');
  // null: read, and there is none (sessions from before 1.48 have no word of it)
  hand.end = endOf(runs, shown, out, hand.board) || null;
  return hand;
}

/** One hand in a site's own words (`hand_sites.js`), read by way of the lines above. */
export function readSite(site, lines, notes) {
  const said = siteLines(site, lines, notes);
  const hand = Object.assign(readHand(said.lines), { id: said.id, date: said.date });
  if (said.tour != null) hand.tour = said.tour;
  // what the site's reader found, then what this one did, then the sums
  hand.odd = said.why || hand.odd || said.off || null;
  return hand;
}

const RUNS = { SECOND: 1, THIRD: 2, FOURTH: 3 };
const some = o => Object.keys(o).length > 0;

// A line where a seated player takes money: the longest name wins, as in `speaker`.
function taker(line, names) {
  let best = null;
  for (const name of names) {
    if (best && name.length <= best.name.length) continue;
    for (const [verb, cashed] of [[' collected ', false], [' cashed out ', true]]) {
      if (line.startsWith(name + verb)) best = { name, cashed, rest: line.slice(name.length + verb.length) };
    }
  }
  return best;
}

// What was read of the ending as a hand's `end`, or null when the file named no winner.
function endOf(runs, shown, out, board) {
  const won = {}, rank = {};
  for (const r of runs) {
    if (!r) continue;
    for (const [p, x] of Object.entries(r.won)) won[p] = r4((won[p] || 0) + x);
    for (const [p, x] of Object.entries(r.rank)) rank[p] ??= x;
  }
  if (!some(won) && !some(out) && !some(shown)) return null;
  const end = { won };
  if (some(shown)) end.shown = shown;
  if (some(rank)) end.rank = rank;
  if (some(out)) end.out = out;
  if (runs.length > 1) {
    end.runs = Array.from(runs, (r, k) => ({
      board: k === 0 || !r?.board.length ? (k === 0 ? [...board] : []) : r.board,
      won: r?.won || {},
      ...(r && some(r.rank) ? { rank: r.rank } : {}),
    }));
  }
  return end;
}

/**
 * A whole file: `{ hands, skipped, left }`. Hands of another game are counted
 * in `left` (`{ bomb, other }`) and not kept; a block that cannot be read at
 * all is counted in `skipped`.
 */
export function readHistory(text) {
  const hands = [];
  const left = { bomb: 0, other: 0 };
  let skipped = 0;
  const blocks = splitHands(text), notes = siteNotes(blocks);
  for (const lines of blocks) {
    const site = siteOf(lines[0]);
    const game = site ? siteGame(site, lines) : gameOf(lines[0]);
    if (game !== 'holdem') { left[game]++; continue; }
    const hand = site ? readSite(site, lines, notes) : readHand(lines);
    if (hand.id && hand.n) hands.push(hand);
    else skipped++;
  }
  return { hands, skipped, left };
}

/** The big blind most of the hands were played at. */
export function usualBb(hands) {
  const count = new Map();
  for (const h of hands) if (h.bb > 0) count.set(h.bb, (count.get(h.bb) || 0) + 1);
  return [...count].sort((a, b) => b[1] - a[1])[0]?.[0] || 0;
}

/** Are most of these hands from tournaments? */
export const mostlyTour = hands => hands.filter(h => h.tour != null).length * 2 > hands.length;

/** What a session of these hands is called, before its days: the stakes most
 *  of them were played at, or "Tournament" when most are tournament hands. */
export function sessionLabel(hands) {
  if (!mostlyTour(hands)) return stakesLabel(usualBb(hands.filter(h => h.tour == null)));
  const tours = hands.filter(h => h.tour != null);
  return new Set(tours.map(h => h.tour)).size > 1 ? 'Tournaments' : 'Tournament';
}

/** "NL100" for $0.50/$1, from the big blind a file's hands were played at. */
export function stakesLabel(bb) {
  if (!(bb > 0)) return '';
  const n = bb * 100;
  return `NL${Number.isInteger(n) ? n : Number(n.toPrecision(3))}`;
}
