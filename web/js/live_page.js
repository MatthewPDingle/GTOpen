// ENTER A LIVE HAND, the page: a hand from a real table typed in on the My
// Hands table, by clicks, taps or keys. The rules are live_hand.js; this file
// draws the draft and changes it. What to do with the finished hand is the
// caller's (`save`, my_hands.js).
//
// One place takes every answer (the DOCK, under the table): your seat, your
// cards, what the seat to act did, the board, a stack, who won. `stage()`
// says which. The hand so far stands beside it (under the table on a phone),
// and a click on any step goes back to that moment to change it.
//
// The draft is kept in the browser as it grows, so a page that is refreshed
// or a phone that went to sleep loses nothing.

import {
  FIRST_GAME, newDraft, nextDraft, play, choices, act, deal, skipTo, canSkipTo, restFold, setGame, setHero, setStack, stackOf,
  ready, missing, toHand, draftOf, readDraft, readAmount, moneyText, story, storyWords, usedCards, contenders,
} from './live_hand.js';
import { tableHtml, cardHtml, cardsHtml, EMPTY_CARD } from './hand_table.js';
import { positionsFor } from './seat_names.js';
import { SUIT_GLYPH } from './cards.js';
import { pressed } from './line_keys.js';

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const KEEP = 'gtopen-live-hand', KEEP_GAME = 'gtopen-live-game';
/** Under this width the page is laid out for a phone (the same line as in app.css). */
export const PHONE = '(max-width: 760px)';
/** How long after its last hand a session is still the one being played. */
const SAME_NIGHT = 10 * 3600e3;
const RANKS = 'AKQJT98765432', SUITS = 'shdc';
const SUIT_NAME = { s: 'spades', h: 'hearts', d: 'diamonds', c: 'clubs' };
const STREET = { pre: 'PREFLOP', 0: 'FLOP', 1: 'TURN', 2: 'RIVER' };
const CARD_ASK = { flop: ['The flop', 3], turn: ['The turn card', 1], river: ['The river card', 1] };

const today = () => { const d = new Date(), p = x => String(x).padStart(2, '0'); return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`; };

/**
 * `root` is the section the page draws in. `save(entry)` keeps a finished
 * hand: `{ hand, session, title, live, check, replaces }`, and answers
 * `{ session, title }`, where the next hand goes. `sessions()` lists the
 * typed sessions `[{ name, title, last, live }]`, newest first, with the time
 * of the last hand and the table it was played at; `status(hand)` says what a
 * check would run against, `{ ok, text, html }`; `close()` leaves the page.
 */
export function initLivePage({ root, save, sessions, status, dayText, close }) {
  const store = typeof localStorage === 'undefined' ? null : localStorage;
  const phone = typeof matchMedia === 'function' ? matchMedia(PHONE) : { matches: false };
  const S = {
    on: false, d: null, unit: '$',
    // where the hand is kept: a session's name, or a title for a new one
    session: null, title: '', replaces: null,
    // the event being changed, the cards picked so far, whose stack or shown cards are asked for
    edit: null, pick: [], rank: null, ask: null, amount: '', saving: false, note: '', form: false, more: false,
    // when the session was last added to: long after that it is another session
    at: 0,
  };
  // a hand being changed is not kept: it is safe in its session, and the hand
  // that was being typed in stays as it was
  const keep = () => {
    if (S.replaces) return;
    try {
      if (S.d) store?.setItem(KEEP, JSON.stringify({ d: S.d, unit: S.unit, session: S.session, title: S.title, at: S.at }));
      else store?.removeItem(KEEP);
      if (S.d) store?.setItem(KEEP_GAME, JSON.stringify({ game: S.d.game, unit: S.unit }));
    } catch { /* kept for this visit only */ }
  };
  const kept = key => { try { return JSON.parse(store?.getItem(key) || 'null'); } catch { return null; } };

  // ---------------------------------------------------------- amounts --

  const money = x => moneyText(x, S.unit, S.d.game.bb);
  const unit = () => (S.unit === 'bb' ? ' bb' : '');
  const withUnit = x => money(x) + unit();
  const typed = text => { const x = readAmount(text); return S.unit === 'bb' ? x * S.d.game.bb : x; };
  const names = () => positionsFor(S.d.game.seats);
  const who = i => (i === S.d.hero ? 'You' : names()[i]);

  // ------------------------------------------------------------ stage --

  // The hand as the page shows it: up to the step being changed, or all of it.
  const now = () => play(S.d, S.edit ?? S.d.events.length);
  function stage(s = now()) {
    if (S.ask?.k === 'stack') return 'stack';
    if (S.d.hero == null || S.ask?.k === 'seat') return 'seat';
    if (S.d.cards.length < 2 || S.ask?.k === 'cards') return 'cards';
    if (S.ask?.k === 'shown') return 'shown';
    if (S.edit != null && S.d.events[S.edit]?.k === 'cards') return 'board';
    if (s.need) return 'board';
    return s.over ? 'end' : 'act';
  }
  const wants = (g = stage(), s = now()) => (g === 'cards' || g === 'shown' ? 2 : g === 'board' ? CARD_ASK[s.need]?.[1] || 0 : 0);

  function reset() { S.edit = null; S.pick = []; S.rank = null; S.ask = null; S.amount = ''; }
  function change(d) {
    reset();
    S.note = '';
    S.d = d;
    keep();
    draw();
  }

  // ------------------------------------------------------------ steps --

  function doAct(a, to) {
    const next = act(S.d, a, to, S.edit);
    if (next === S.d) return flash('That is not possible here.');
    change(next);
  }
  function doRaise(text) {
    const s = now(), c = choices(S.d.events.length === (S.edit ?? S.d.events.length) ? S.d : { ...S.d, events: S.d.events.slice(0, S.edit) }, s);
    const to = typed(text);
    if (!c || !Number.isFinite(to)) return flash('Type the amount first.');
    if (!(to > s.high)) return flash(`That is not more than the ${withUnit(s.high)} to match.`);
    doAct(c.bet ? 'bet' : 'raise', Math.min(to, c.maxTo));
  }
  function pickCard(c) {
    const g = stage(), n = wants(g);
    if (!n) return;
    if (S.pick.includes(c)) S.pick = S.pick.filter(x => x !== c);
    else if (!blocked().has(c)) S.pick = [...S.pick, c];
    S.rank = null;
    if (S.pick.length < n) return draw();
    const list = S.pick;
    if (g === 'cards') change({ ...S.d, cards: list });
    else if (g === 'shown') change({ ...S.d, shown: { ...S.d.shown, [S.ask.seat]: list } });
    else change(deal(S.d, list, S.edit));
  }
  // the cards that cannot be picked now
  function blocked() {
    const g = stage();
    if (g === 'cards') { const out = usedCards({ ...S.d, cards: [] }); return out; }
    if (g === 'shown') { const { [S.ask.seat]: mine, ...others } = S.d.shown; return usedCards({ ...S.d, shown: others }); }
    return usedCards(S.d, S.edit);
  }
  function undo() {
    if (S.pick.length || S.rank) { S.pick = S.pick.slice(0, -1); S.rank = null; return draw(); }
    if (S.ask || S.edit != null) { reset(); return draw(); }
    if (S.d.events.length) return change({ ...S.d, events: S.d.events.slice(0, -lastMove()) });
    if (S.d.cards.length) return change({ ...S.d, cards: [] });
    if (S.d.hero != null) change(setHero(S.d, null));
  }
  // one UNDO takes back one click: folds that were made together go together
  function lastMove() {
    const ev = S.d.events;
    let k = 1;
    const fold = e => e?.k === 'act' && e.a === 'fold' && e.p !== S.d.hero;
    while (fold(ev[ev.length - k]) && fold(ev[ev.length - k - 1])) k++;
    return k;
  }

  let flashing = null;
  function flash(text) {
    S.note = text;
    const box = root.querySelector('.lh-note');
    if (box) box.textContent = text;
    clearTimeout(flashing);
    flashing = setTimeout(() => { if (S.note === text) { S.note = ''; const b = root.querySelector('.lh-note'); if (b) b.textContent = ''; } }, 3500);
  }

  // ------------------------------------------------------------- draw --

  const btn = (act, label, cls = '', attrs = '') => `<button type="button" class="${cls}" data-l="${act}" ${attrs}>${label}</button>`;

  function gameForm() {
    const g = S.d.game, list = sessions();
    const bbs = x => (S.unit === 'bb' ? Math.round(x / g.bb * 10) / 10 : x);
    const field = (label, body, tip = '') => `<label class="lh-f" ${tip ? `data-tip="${esc(tip)}"` : ''}><span>${label}</span>${body}</label>`;
    const input = (key, value, cls = '', label = '') => `<input type="text" inputmode="decimal" autocomplete="off" class="${cls}" data-g="${key}" size="4" value="${esc(value)}" ${label ? `aria-label="${label}"` : ''}>`;
    const pre = S.unit === 'bb' ? '' : '<em>$</em>', post = S.unit === 'bb' ? '<em>bb</em>' : '';
    // a hand being changed stays in its session
    const place = S.replaces ? '' : field('Session', `<select data-g="session"><option value="">New session</option>${list.map(x => `<option value="${esc(x.name)}" ${x.name === S.session ? 'selected' : ''}>${esc(x.title)}</option>`).join('')}</select>`) +
      (S.session ? '' : field('Name', `<input type="text" class="wide" data-g="title" maxlength="60" value="${esc(S.title)}" aria-label="Name of the new session">`));
    return place + field('Seats', `<select data-g="seats">${[2, 3, 4, 5, 6, 7, 8, 9].map(n => `<option ${n === g.seats ? 'selected' : ''}>${n}</option>`).join('')}</select>`, 'How many players were dealt in. Another number starts the hand again.') +
      field('Your seat', `<select data-g="hero"><option value="" ${S.d.hero == null ? 'selected' : ''} disabled>pick</option>${names().map((x, i) => `<option value="${i}" ${i === S.d.hero ? 'selected' : ''}>${x}</option>`).join('')}</select>`) +
      field('Blinds', `<em>$</em>${input('sb', g.sb, 'num', 'Small blind')}<em>/ $</em>${input('bb', g.bb, 'num', 'Big blind')}`) +
      (g.seats > 3 ? field('Straddle', `<select data-g="straddle">${[['', 'none'], ['utg', 'UTG'], ['btn', 'Button']].map(([v, t]) => `<option value="${v}" ${v === g.straddle ? 'selected' : ''}>${t}</option>`).join('')}</select>` +
        (g.straddle ? `<em>$</em>${input('straddleTo', g.straddleTo, 'num', 'Straddle amount')}` : ''), 'A button straddle has the small blind act first. A hand with a straddle is checked only against a Preflop Lab game with the same one.') : '') +
      field('Usual stack', `${pre}${input('stack', bbs(g.stack), 'num', 'Usual stack')}${post}`, 'What a player has unless you say otherwise. Click a stack on the table to change that seat alone.') +
      (S.more || g.ante ? field('Ante', `<em>$</em>${input('ante', g.ante || 0, 'num', 'Ante, from each player')}`, 'What every player puts in before the deal. For a big blind ante, type each player’s share: $1,000 at 8 seats is $125.') : btn('more', '+ ante', 'lh-more')) +
      `<span class="seg lh-unit" role="group" aria-label="Amounts in dollars or big blinds">${btn('unit', '$', S.unit === '$' ? 'active' : '', `data-v="$" aria-pressed="${S.unit === '$'}"`)}${btn('unit', 'BB', S.unit === 'bb' ? 'active' : '', `data-v="bb" aria-pressed="${S.unit === 'bb'}"`)}</span>`;
  }

  // The last action as the label on its seat.
  function badgeOf(step) {
    if (!step) return '';
    if (step.a === 'fold' || step.a === 'check') return step.a.toUpperCase();
    const word = step.allin ? 'ALL-IN' : { call: 'CALL', bet: 'BET', raise: 'RAISE TO' }[step.a];
    return `${word} ${money(step.a === 'call' ? step.added : step.to)}`;
  }

  function table(s, g) {
    const d = S.d, n = d.game.seats, hero = d.hero ?? n - 1;
    const end = s.over && S.edit == null ? toHand(d).end : null;
    const seats = names().map(pos => ({ pos }));
    const frame = {
      board: s.board, pot: s.pot, put: s.put, stacks: s.stacks, live: s.live, step: s.step,
      ...(end ? { end: true, step: null, won: seats.map((_, i) => (end.won[i] || 0) * d.game.bb), out: seats.map(() => 0), shown: seats.map((_, i) => d.shown[i] || null) } : {}),
    };
    const mine = g === 'cards' ? S.pick : d.cards;
    const heroCards = d.hero == null ? (g === 'seat' ? '<i class="bk"></i><i class="bk"></i>' : '') : `<button type="button" class="lh-cds" data-l="mycards" aria-label="Change your cards">${mine.map(cardHtml).join('')}${EMPTY_CARD.repeat(Math.max(0, 2 - mine.length))}</button>`;
    const open = g === 'board' ? wants(g, s) : 0;
    const board = cardsHtml(s.board) + S.pick.map(open ? cardHtml : () => '').join('') + EMPTY_CARD.repeat(Math.max(0, open - (open ? S.pick.length : 0)));
    const seat = i => (g === 'seat' ? `data-l="sit" data-v="${i}" data-tip="You sat here"`
      : g === 'act' && S.edit == null && canSkipTo(d, i) ? `data-l="skip" data-v="${i}" data-tip="On to ${esc(who(i) === 'You' ? 'your move' : who(i))}: everyone before ${choices(d, s)?.fold ? 'folds' : 'checks'}"` : '');
    return tableHtml({
      hand: { n, hero, cards: [], seats }, frame, shape: phone.matches ? 'tall' : 'wide', money, unit: unit(),
      turn: g === 'act' ? s.turn : -1, turnBadge: s.turn === d.hero ? 'YOUR MOVE' : 'TO ACT', badge: end ? '' : badgeOf(s.step),
      heroCards, board, act: seat, chipsAct: i => (g === 'seat' ? '' : `data-l="stack" data-v="${i}" data-tip="${esc(who(i))} had ${esc(withUnit(stackOf(d, i)))} when the hand began. Click to change it."`),
    });
  }

  // One action as a button: what it is over how much it is.
  const move = (cls, act, label, amount = '', attrs = '', key = '') =>
    `<button type="button" class="lh-act ${cls}" data-l="${act}" ${attrs}><span>${label}</span>${amount ? `<b>${amount}</b>` : ''}${key ? `<kbd>${key}</kbd>` : ''}</button>`;

  function actDock(s) {
    const base = S.edit == null ? S.d : { ...S.d, events: S.d.events.slice(0, S.edit) };
    const c = choices(base, s);
    if (!c) return '';
    const me = s.turn === S.d.hero, raise = c.bet ? 'BET' : 'RAISE TO';
    const rest = !me && S.edit == null && restFold(S.d);
    const toMe = !!rest && play(rest).turn === S.d.hero, folds = c.fold ? 'FOLD' : 'CHECK';
    const gone = S.d.hero != null && !s.live[S.d.hero];
    return `<div class="lh-q"><b>${me ? 'Your move' : `${esc(who(s.turn))} to act`}</b><span>${c.call ? `${withUnit(c.call)} to call, pot ${withUnit(c.pot)}` : `pot ${withUnit(c.pot)}`}</span></div>` +
      `<div class="lh-row main">` +
      (c.fold ? move('fold', 'fold', 'FOLD', '', '', 'F') : '') +
      (c.check ? move('call', 'check', 'CHECK', '', '', 'C') : move('call', 'call', c.callAllin ? 'CALL ALL-IN' : 'CALL', withUnit(c.call), '', 'C')) +
      (c.raise ? move('jam', 'raise', 'ALL-IN', withUnit(c.maxTo), `data-to="${c.maxTo}"`, 'A') : '') + `</div>` +
      `<div class="lh-row sizes">` + (c.raise ? `<span class="k">${raise}</span>` +
        c.sizes.map(x => `<button type="button" class="lh-act raise sm" data-l="raise" data-to="${x.to}"><b>${withUnit(x.to)}</b>${x.tag ? `<span>${x.tag}</span>` : ''}</button>`).join('') +
        `<form class="lh-amt" data-l="amount"><em>${S.unit === 'bb' ? '' : '$'}</em><input type="text" inputmode="decimal" enterkeyhint="done" autocomplete="off" placeholder="${phone.matches ? 'other' : 'amount'}" aria-label="${c.bet ? 'Bet' : 'Raise to'}, another amount" value="${esc(S.amount)}"><button type="submit" class="btn sm">OK</button></form>` : '') +
      (rest ? btn('rest', phone.matches ? (toMe ? `${folds}S TO YOU` : `THE REST ${folds}`) : toMe ? `EVERYONE ${folds}S TO YOU` : `THE REST ${folds}`, 'btn sm lh-rest') : '') + `</div>` +
      (gone ? `<div class="lh-hint">You folded, so this hand can be checked now. Go on only if you want the rest of it kept.</div>` : '');
  }

  // Cards: the whole deck to click on a wide page; on a phone a rank, then its suit.
  function cardDock(title, hint, extra = '') {
    const no = blocked(), on = new Set(S.pick);
    if (phone.matches) {
      const left = r => [...SUITS].filter(x => !no.has(r + x) && !on.has(r + x)).length;
      const slots = wants(), chosen = S.pick.map(c => btn('card', cardHtml(c), 'lh-slot', `data-v="${c}" aria-label="Take back ${c}"`)).join('') + `<span class="lh-slot">${EMPTY_CARD}</span>`.repeat(Math.max(0, slots - S.pick.length));
      // what is picked so far sits beside the question, so the suits stay above the buttons
      return `<div class="lh-q"><b>${title}</b>${extra}<span class="lh-slots">${chosen}</span></div>` +
        `<div class="lh-ranks">${[...RANKS].map(r => btn('rank', r, S.rank === r ? 'on' : '', `data-v="${r}" ${left(r) ? '' : 'disabled'} aria-pressed="${S.rank === r}"`)).join('')}${btn('unpick', '⌫', 'lh-back', `aria-label="Take back the last card" ${S.pick.length || S.rank ? '' : 'disabled'}`)}</div>` +
        `<div class="lh-suits">${[...SUITS].map(x => btn('suit', `${S.rank || ''}${SUIT_GLYPH[x]}`, `suit-${x}`, `data-v="${x}" aria-label="${SUIT_NAME[x]}" ${S.rank && !no.has(S.rank + x) && !on.has(S.rank + x) ? '' : 'disabled'}`)).join('')}</div>`;
    }
    const deck = [...SUITS].map(x => [...RANKS].map(r => {
      const c = r + x;
      return `<button type="button" class="pick${on.has(c) ? ` on cbg-${x}` : no.has(c) ? ' used' : ''}" data-l="card" data-v="${c}" ${no.has(c) ? 'disabled' : ''} aria-label="${r} of ${SUIT_NAME[x]}">${r}<span class="suit-${x}">${SUIT_GLYPH[x]}</span></button>`;
    }).join('')).join('');
    return `<div class="lh-q"><b>${title}</b><span>${hint}</span>${extra}</div><div class="deck-picker">${deck}</div>`;
  }

  function endDock(s) {
    if (s.over === 'fold') {
      const i = contenders(s)[0];
      return `<div class="lh-q"><b>${i === S.d.hero ? 'You win' : `${esc(who(i))} wins`} ${withUnit(s.pot)}</b><span>everyone else folded</span></div>` +
        (ready(S.d, s) ? '' : `<div class="lh-hint">You had no decision in this hand, so there is nothing to check.</div><div class="lh-row">${btn('next', 'ON TO THE NEXT HAND', 'btn sm')}</div>`);
    }
    const list = contenders(s), others = list.filter(i => i !== S.d.hero);
    return `<div class="lh-q"><b>Who won the pot?</b><span>pick both for a split pot</span></div><div class="lh-row main">` +
      list.map(i => `<button type="button" class="lh-act win${S.d.win.includes(i) ? ' on' : ''}" data-l="won" data-v="${i}" aria-pressed="${S.d.win.includes(i)}"><span>${esc(who(i)).toUpperCase()}</span></button>`).join('') + `</div>` +
      `<div class="lh-row shown">${others.map(i => `<button type="button" class="lh-show" data-l="showed" data-v="${i}"><span class="k">${esc(who(i))} SHOWED</span><span class="c">${S.d.shown[i] ? cardsHtml(S.d.shown[i]) : EMPTY_CARD.repeat(2)}</span></button>`).join('')}</div>` +
      `<div class="lh-hint">Neither changes what the check says. They fill the RESULT column and the end of the replay.</div>`;
  }

  function stackDock() {
    const i = S.ask.seat, x = stackOf(S.d, i);
    return `<div class="lh-q"><b>${i === S.d.hero ? 'Your stack' : `${esc(who(i))}’s stack`}</b><span>when the hand began</span></div>` +
      `<form class="lh-row lh-amt big" data-l="setstack"><em>${S.unit === 'bb' ? '' : '$'}</em><input type="text" inputmode="decimal" enterkeyhint="done" autocomplete="off" aria-label="Stack when the hand began" value="${S.unit === 'bb' ? Math.round(x / S.d.game.bb * 10) / 10 : x}">${S.unit === 'bb' ? '<em>bb</em>' : ''}<button type="submit" class="btn primary sm">SET</button>${btn('cancel', 'CANCEL', 'btn sm')}</form>`;
  }

  function dock(s, g) {
    const back = S.edit != null ? btn('cancel', phone.matches ? 'KEEP IT' : 'KEEP IT AS IT WAS', 'btn xs') : '';
    const keys = ', or type it: ';
    if (g === 'stack') return stackDock();
    if (g === 'seat') return `<div class="lh-q"><b>Where did you sit?</b><span>${phone.matches ? 'tap' : 'click'} your seat on the table</span></div>`;
    if (g === 'cards') return cardDock('Your cards', `click them${keys}ahjh`);
    if (g === 'shown') return cardDock(`${esc(who(S.ask.seat))} showed`, `click them${keys}qsqc`, btn('noshow', 'DID NOT SHOW', 'btn xs'));
    if (g === 'board') {
      const [title, n] = CARD_ASK[s.need] || ['The board', 1];
      return cardDock(title, `click ${n === 1 ? 'it' : 'them'}${keys}${n === 1 ? '5d' : 'jc7h2s'}`, back);
    }
    if (g === 'end') return endDock(s);
    return (back ? `<div class="lh-q edit"><span>Changing what ${esc(who(s.turn) === 'You' ? 'you' : who(s.turn))} did.${phone.matches ? '' : ' What came after stays if it still fits.'}</span>${back}</div>` : '') + actDock(s);
  }

  function storyHtml(s, g) {
    const groups = story(S.d), last = groups.length - 1;
    const steps = (x, k) => x.steps.map(y => btn('edit', esc(storyWords(y, withUnit)), `lh-step${y.me ? ' me' : ''}${y.folds ? ' folds' : ''}${S.edit === y.at ? ' now' : ''}`, `data-v="${y.at}"`)).join('') +
      (k === last && S.edit == null && g === 'act' ? `<span class="lh-step now">${s.turn === S.d.hero ? 'you?' : `${esc(who(s.turn))}?`}</span>` : '');
    return groups.map((x, k) => {
      const street = STREET[x.street];
      const board = x.cards.length ? btn('edit', cardsHtml(x.cards), `lh-bd${S.edit === x.at ? ' now' : ''}`, `data-v="${x.at}" aria-label="Change the ${street.toLowerCase()}"`) : '';
      return `<div class="lh-st${k === last && S.edit == null && !s.over ? ' now' : ''}"><span class="k">${street}</span><span class="b">${board}${x.pot != null ? `<span class="dim pot">pot ${withUnit(x.pot)}</span>` : ''}${steps(x, k)}${x.at === null ? `<span class="dim">pick the card${s.need === 'flop' ? 's' : ''}</span>` : ''}</span></div>`;
    }).join('');
  }

  function foot(s) {
    const st = status(S.d.hero == null ? null : toHand(S.d)), ok = ready(S.d, play(S.d)) && !S.saving, why = missing(S.d, play(S.d));
    const can = ok && st.ok;
    const wrap = (html, tip) => (tip ? `<span class="lh-tip" data-tip="${esc(tip)}">${html}</span>` : html);
    return `<div class="lh-btns">` +
      wrap(btn('checkhand', S.saving ? 'SAVING…' : phone.matches ? 'CHECK HAND' : 'CHECK THIS HAND', 'btn primary', can ? '' : 'disabled'), ok && !st.ok ? st.text : why) +
      wrap(btn('save', S.replaces ? 'SAVE' : phone.matches ? 'SAVE, NEXT' : 'SAVE, NEXT HAND', 'btn', ok ? '' : 'disabled'), why) +
      btn('undo', phone.matches ? '↶' : 'UNDO', 'btn', `${S.d.hero == null ? 'disabled' : ''} aria-label="Undo"`) + `</div>` +
      `<div class="lh-note" role="status">${esc(S.note)}</div>` +
      `<div class="lh-game">${st.html}</div>`;
  }

  function draw() {
    if (!S.on || !S.d) return;
    const s = now(), g = stage(s), g0 = S.d.game;
    const title = S.replaces ? 'Change a live hand' : 'Enter a live hand';
    const where = S.session ? sessions().find(x => x.name === S.session)?.title || S.session : S.title;
    root.classList.toggle('changing', S.edit != null);
    root.innerHTML =
      `<header class="lh-head"><button type="button" class="lh-x" data-l="close" aria-label="Back to the hands" data-tip="Back to the hands. What you typed is kept.">✕</button>` +
      `<div class="t"><h1>${title}</h1><div class="sub">${esc(where)}</div></div>` +
      `<button type="button" class="lh-gamebtn" data-l="form" aria-expanded="${S.form}">$${g0.sb}/$${g0.bb} · ${g0.seats} seats <i>${S.form ? '▴' : '▾'}</i></button></header>` +
      `<div class="lh-form${S.form ? ' open' : ''}">${gameForm()}</div>` +
      `<div class="lh-body"><div class="lh-table">${table(s, g)}</div>` +
      `<div class="lh-dock ${g}">${dock(s, g)}</div>` +
      `<div class="lh-right"><div class="lh-side"><div class="lh-mine"><span class="k">YOU</span>${S.d.hero == null ? '<span class="dim">pick your seat</span>' : btn('reseat', esc(names()[S.d.hero]), 'lh-step me', 'data-tip="Change your seat"')}` +
      `${S.d.cards.length === 2 ? btn('mycards', cardsHtml(S.d.cards), 'lh-bd', 'data-tip="Change your cards"') : ''}</div>` +
      `<div class="k lh-sofar">THE HAND SO FAR</div><div class="lh-story">${storyHtml(s, g)}</div>` +
      `<div class="lh-keys dim">Click any step to change it. Keys work too: F fold, C check or call, a number and Enter for a bet or raise, A all-in, Backspace undo.</div></div>` +
      `<div class="lh-foot">${foot(s)}</div></div></div>`;
    // on a phone the hand so far is one line: keep its end in view
    const line = root.querySelector('.lh-story');
    if (line && phone.matches) line.scrollLeft = S.edit != null ? Math.max(0, (line.querySelector('.now')?.offsetLeft || 0) - 40) : line.scrollWidth;
    const field = g === 'stack' ? root.querySelector('[data-l="setstack"] input') : null;
    if (field) { field.focus(); field.select(); }
  }
  // Only the part that says whether a check can run (the Lab's game was read again).
  function drawFoot() {
    const box = root.querySelector('.lh-foot');
    if (S.on && S.d && box) box.innerHTML = foot(now());
  }

  // ----------------------------------------------------------- finish --

  async function finish(check) {
    if (S.saving || !ready(S.d)) return;
    S.saving = true; drawFoot();
    const id = `live-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}`;
    const hand = toHand(S.d, { id, date: S.d.date || today() });
    try {
      const at = await save({
        hand, session: S.session, title: S.title, check, replaces: S.replaces,
        live: { game: S.d.game, unit: S.unit },
      });
      if (S.replaces) { S.saving = false; return leave(); }
      const next = nextDraft(S.d);
      Object.assign(S, { session: at.session, title: at.title, saving: false, at: Date.now() });
      reset();
      S.d = next;
      keep();
      if (check) return leave();
      draw();
      flash('Saved. The button has moved on one seat for the next hand.');
    } catch (e) {
      S.saving = false;
      // its session was deleted on another page: the hand stays here, for a new one
      if (e?.gone) { Object.assign(S, { session: null, replaces: null, title: titleFor(S.d.game) }); keep(); draw(); }
      else drawFoot();
      flash(`${e?.message || 'The hand could not be saved.'}${e?.gone ? ' Save the hand once more and it goes into a new one.' : ''}`);
    }
  }

  function leave() {
    if (!S.on) return;
    S.on = false;
    root.classList.add('hidden');
    root.innerHTML = '';
    document.body.classList.remove('lh-open');
    close();
  }

  // ----------------------------------------------------------- events --

  root.addEventListener('click', e => {
    const el = e.target.closest('[data-l]');
    if (!el || el.tagName === 'FORM' || el.disabled) return;
    const v = el.dataset.v;
    switch (el.dataset.l) {
      case 'close': return void leave();
      case 'form': S.form = !S.form; return draw();
      case 'more': S.more = true; return draw();
      case 'unit': S.unit = v; keep(); return draw();
      case 'sit': return change(setHero(S.d, +v));
      case 'reseat': reset(); S.ask = { k: 'seat' }; return draw();
      case 'mycards': reset(); S.ask = { k: 'cards' }; return draw();
      case 'stack': reset(); S.ask = { k: 'stack', seat: +v }; return draw();
      case 'skip': { const d = skipTo(S.d, +v); return d ? change(d) : undefined; }
      case 'rest': { const d = restFold(S.d); return d ? change(d) : undefined; }
      case 'fold': case 'check': case 'call': return doAct(el.dataset.l);
      case 'checkhand': return void finish(true);
      case 'raise': return doRaiseTo(+el.dataset.to);
      case 'rank': S.rank = S.rank === v ? null : v; return draw();
      case 'suit': return S.rank ? pickCard(S.rank + v) : undefined;
      case 'card': return pickCard(v);
      case 'edit': {
        const at = +v;
        if (S.edit === at) { reset(); return draw(); }
        reset(); S.edit = at; return draw();
      }
      case 'cancel': reset(); return draw();
      case 'won': { const i = +v, win = S.d.win.includes(i) ? S.d.win.filter(x => x !== i) : [...S.d.win, i]; return change({ ...S.d, win }); }
      case 'showed': reset(); S.ask = { k: 'shown', seat: +v }; return draw();
      case 'noshow': { const { [S.ask.seat]: gone, ...shown } = S.d.shown; return change({ ...S.d, shown }); }
      case 'undo': case 'unpick': return undo();
      case 'next': return change(nextDraft(S.d));
      case 'save': return void finish(false);
      default:
    }
  });
  function doRaiseTo(to) {
    const s = now();
    doAct(s.high > 0 ? 'raise' : 'bet', to);
  }
  root.addEventListener('submit', e => {
    e.preventDefault();
    const kind = e.target.dataset.l, text = e.target.querySelector('input')?.value || '';
    if (kind === 'amount') return doRaise(text);
    if (kind === 'setstack') {
      const x = typed(text);
      if (!(x > 0)) return flash('Type the stack first.');
      change(setStack(S.d, S.ask.seat, x));
    }
  });
  root.addEventListener('input', e => { if (e.target.closest('[data-l="amount"]')) S.amount = e.target.value; });
  root.addEventListener('change', e => {
    const key = e.target.dataset?.g;
    if (!key) return;
    const v = e.target.value;
    if (key === 'session') {
      S.session = v || null;
      if (!v) S.title = titleFor(S.d.game);
      keep();
      return draw();
    }
    if (key === 'hero') return change(setHero(S.d, +v));
    if (key === 'title') { S.title = v.trim() || titleFor(S.d.game); keep(); return draw(); }
    const was = titleFor(S.d.game);
    const x = key === 'seats' || key === 'straddle' ? v : key === 'stack' ? typed(v) : readAmount(v);
    if (typeof x === 'number' && !(x > 0) && key !== 'ante') { draw(); return flash('Type an amount first.'); }
    const more = key === 'bb' && !(S.d.game.straddleTo >= 2 * x) ? { straddleTo: 2 * x } : {};
    // a name nobody typed goes with the blinds
    const d = setGame(S.d, { [key]: x || (key === 'straddle' ? '' : 0), ...more });
    if (!S.session && S.title === was) S.title = titleFor(d.game);
    change(d);
  });

  // The keys: a letter for an action, a number for an amount, cards by name.
  document.addEventListener('keydown', e => {
    if (!S.on || !root.getClientRects().length) return;
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    if (/^(INPUT|TEXTAREA|SELECT)$/.test(e.target?.tagName || '')) {
      if (e.key === 'Escape') { e.target.blur(); if (S.ask) { reset(); draw(); } }
      return;
    }
    const s = now(), g = stage(s), k = pressed(e).toLowerCase();
    if (e.key === 'Backspace') { e.preventDefault(); return undo(); }
    if (e.key === 'Escape') { if (S.ask || S.edit != null || S.pick.length) { reset(); draw(); } return; }
    if (wants(g, s)) {
      const r = k === '1' || k === '0' ? 'T' : k.toUpperCase();
      if (S.rank && SUITS.includes(k)) { e.preventDefault(); return pickCard(S.rank + k); }
      if (r.length === 1 && RANKS.includes(r)) { e.preventDefault(); S.rank = r; return flash(`${r}… now the suit: S, H, D or C`); }
      return;
    }
    if (g !== 'act') return;
    const base = S.edit == null ? S.d : { ...S.d, events: S.d.events.slice(0, S.edit) }, c = choices(base, s);
    if (k === 'f' && c.fold) { e.preventDefault(); doAct('fold'); }
    else if (k === 'c' || k === 'x') { e.preventDefault(); doAct(c.check ? 'check' : 'call'); }
    else if (k === 'a' && c.raise) { e.preventDefault(); doRaiseTo(c.maxTo); }
    else if (/^[\d.]$/.test(e.key) && c.raise) { // (as it is written: the field takes the rest of it)
      const field = root.querySelector('[data-l="amount"] input');
      if (field) { e.preventDefault(); field.focus(); field.value = e.key; S.amount = e.key; }
    }
  });
  phone.addEventListener?.('change', () => draw());

  // ------------------------------------------------------------ start --

  const titleFor = g => `Live ${g.sb}/${g.bb} · ${dayText(today())}`;

  /** Opens the page: on the hand that was being typed, or on a new one at
   *  the table of the last. `edit` is a typed hand to change, `{ hand, session, live }`. */
  function open(edit = null) {
    reset();
    S.note = ''; S.form = false; S.more = false; S.saving = false;
    if (edit) {
      S.d = draftOf(edit.hand, edit.live?.game?.stack);
      Object.assign(S, { session: edit.session, replaces: edit.hand.id, unit: edit.live?.unit || S.unit, title: '' });
    } else {
      const was = kept(KEEP), d = was ? readDraft(JSON.stringify(was.d)) : null;
      const list = sessions(), here = was?.session && list.some(x => x.name === was.session) ? was.session : null;
      const last = kept(KEEP_GAME);
      S.unit = (was || last)?.unit === 'bb' ? 'bb' : '$';
      S.replaces = null;
      S.d = d || newDraft(last?.game || FIRST_GAME);
      S.session = here;
      // nothing typed in this browser yet: the table another one was typing at tonight
      const other = was ? null : list.find(x => x.live && Date.now() - new Date(String(x.last).replace(' ', 'T')).getTime() < SAME_NIGHT);
      if (other) {
        S.session = other.name; S.at = Date.now(); S.unit = other.live.unit === 'bb' ? 'bb' : '$';
        S.d = newDraft(other.live.game);
      }
      S.title = !here && was?.title && !was.session ? was.title : titleFor(S.d.game);
      // yesterday's table is not today's, but a night can go past midnight
      S.at = other ? S.at : +was?.at || 0;
      if (here && !S.d.events.length && Date.now() - S.at > SAME_NIGHT) { S.session = null; S.title = titleFor(S.d.game); }
    }
    S.on = true;
    root.classList.remove('hidden');
    document.body.classList.add('lh-open');
    draw();
  }

  return { open, isOpen: () => S.on, redraw: drawFoot, leave };
}
