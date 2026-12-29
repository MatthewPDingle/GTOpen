// Read the player, the page: a stranger's hands, who is this, the answer and how
// the round went. It is one of the picks of PRACTICE (practice.js) and needs
// neither a solve nor the server beyond the list of the player types. How the
// hands are dealt and judged is in reads_deck.js.

import { cardToString } from './cards.js';
import { cardsHtml as cards } from './hand_table.js';
import {
  TYPES, SAY, WATCH, WATCH_USUAL, PLAYERS_A_ROUND, typesOf, tableFor, dealPlayer, evidence, judge, verdict, costWords,
  cuesFor, against, handWords, madeWords, foldedWords, readsSum, readsRecord, mixedWords, wholeCost,
} from './reads_deck.js';

const WATCH_KEY = 'gtopen-reads-watch';
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const dot = (label, tip) => `<button type="button" class="info-dot" data-tip-click aria-label="${esc(label)}" data-tip="${esc(tip)}">?</button>`;
// a sentence with its "?": the mark stays with the last word when the line breaks
const asked = (text, label, tip) => { const i = text.lastIndexOf(' ') + 1; return `${esc(text.slice(0, i))}<span class="nw">${esc(text.slice(i))}${dot(label, tip)}</span>`; };
// how likely a type is: never 0 or 100%, because hands never rule a type out
const pc = x => (x < 0.005 ? '&lt;1%' : x >= 0.995 ? '&gt;99%' : `${Math.round(x * 100)}%`);

const TIPS = {
  watch: 'More hands say more. Going by the hands alone, the best guess is right 55% of the time after 12 hands, 71% after 25 and 87% after 60.',
  chance: 'Worked out from these hands alone, with every type as likely as the next before the first one: that is how they are dealt here. At a real table some are far more common than others, a fish more than a maniac.',
  cues: 'How often each type does what comes from real players (25 to 50NL online, 2009). How weak or strong the shown cards are for a type is worked out from that, so take it as a rule of thumb.',
  cost: 'From the study of these types: eight players, 200 bb deep, $2/$5. It is what the wrong plan loses on the button in 100 hands when everybody else is of this player’s type. At a mixed table it is less.',
};

/**
 * `list()` asks for the player types, `sentence(e)` says what went wrong with
 * it. `pick()` draws the picks again if they are on screen, `draw(top)` the tab,
 * `go(on)` opens this round or goes back to the picks, `active()`: it is on
 * screen. `keep(record)` keeps the round.
 */
export function initReads({ el, list, sentence, pick, draw, go, active, keep }) {
  const store = (() => { try { return window.localStorage; } catch { return null; } })();
  const kept = (() => { try { return +store?.getItem(WATCH_KEY); } catch { return 0; } })();
  const S = { watch: WATCH.some(w => w[0] === kept) ? kept : WATCH_USUAL, types: null, table: null, why: 'Reading the player types…', R: null };

  /** The tab was opened: the types are read once, and again after an error. */
  async function load() {
    if (S.table) return;
    try {
      const got = typesOf(await list());
      S.why = got.why; S.types = got.types;
      S.table = got.types && tableFor(got.types);
    } catch (e) { S.why = sentence(e); }
    pick();
  }

  // --------------------------------------------------------------- the round --

  // `players`: who was dealt, with the guess once it is made; `look`: one of
  // them is being looked at again; `end`: how it went is on screen
  function start() {
    if (!S.table) return;
    S.R = { id: `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`, at: new Date().toISOString(), watch: S.watch, players: [], look: -1, end: false };
    deal();
    go(true);
  }
  function deal() {
    const sheet = dealPlayer(S.table, { hands: S.R.watch });
    S.R.players.push({ sheet, ev: evidence(S.table, sheet), j: null, cues: [] });
  }
  const now = () => (S.R.look >= 0 ? S.R.players[S.R.look] : S.R.end ? null : S.R.players.at(-1));
  const sumOf = R => readsSum(R.players.filter(p => p.j).map(p => p.j));

  function guess(i) {
    const p = now();
    if (!p || p.j || !TYPES[i]) return;
    p.j = judge(p.ev.chance, TYPES[i], p.sheet.is);
    p.cues = cuesFor(S.table, p.sheet, p.ev, p.j);
    keep(readsRecord(S.R, sumOf(S.R)));   // after every answer: closing the page loses nothing
    draw(true);
  }
  function on() {
    if (S.R.look >= 0) S.R.look = -1;
    else if (S.R.players.length < PLAYERS_A_ROUND) deal();
    else S.R.end = true;
    draw(true);
  }
  function stop() {
    if (!S.R.players.some(p => p.j)) return leave();
    S.R.end = true;
    draw(true);
  }
  function leave() { S.R = null; go(false); }

  // ----------------------------------------------------------------- the pick --

  function boxHtml() {
    const head = '<h3>Read the player</h3><p>Watch a stranger for a while and say what type of player they are. Then see what gave them away and what to do against them. It needs no solve.</p>';
    if (!S.table) return `${head}<p class="no">${esc(S.why)}</p>`;
    const seg = `<div class="seg" role="group">${WATCH.map(([n, label]) => `<button type="button" class="${n === S.watch ? 'active' : ''}" data-rd="watch" data-v="${n}">${label}</button>`).join('')}</div>`;
    return `${head}<div class="f"><span>Hands</span>${seg}</div>` +
      `<p>${asked(`${S.watch} hands, ${WATCH.find(w => w[0] === S.watch)[2]} at a live table.`, 'How many hands to watch', TIPS.watch)}</p><div class="go"><button type="button" class="btn primary" data-rd="start">DEAL</button></div>`;
  }

  // -------------------------------------------------------------- the player --

  const headHtml = (sub, right) => `<div class="pr-head"><div class="t"><h1>Read the player</h1><div class="sub">${sub}</div></div><div class="r">${right}</div></div>`;
  const dotsHtml = R => `<div class="pr-dots" aria-hidden="true">${Array.from({ length: PLAYERS_A_ROUND }, (_, i) =>
    `<i class="${R.players[i]?.j?.grade || ''}${i === R.players.length - 1 ? ' on' : ''}"></i>`).join('')}</div>`;

  const line = steps => steps.map(s => `${esc(s.before)}${s.a ? `<b class="mh-act ${s.a}">${esc(s.does)}</b>` : ''}${esc(s.after)}`).join(', ');
  function handHtml(h) {
    const [pre, ...post] = handWords(h, S.table.names);
    const shown = h.cards ? `<span class="c">shows <span class="nw">${cards(h.cards.map(cardToString))}</span> <b>${esc(madeWords(h))}</b> on <span class="nw">${cards(h.board.map(cardToString))}</span></span>` : '';
    return `<li><span class="s">${esc(S.table.names[h.seat])}</span><span class="p">${line(pre.steps)}</span>` +
      `<span class="f">${post.map(x => `<span><span class="k">${x.street}</span><span>${line(x.steps)}</span></span>`).join('')}${shown}</span></li>`;
  }
  function sheetHtml({ sheet }) {
    const { folded, watched, hands } = sheet, n = folded.first + folded.over + folded.cold;
    return `<section class="rd-sheet"><div class="rd-fold"><b>${n}</b><span>of ${watched} hands folded at once<small>${esc(foldedWords(folded))}</small></span></div>` +
      (hands.length ? `<div class="k">${hands.length === 1 ? 'THE OTHER ONE' : `THE OTHER ${hands.length}`}</div><ul>${hands.map(handHtml).join('')}</ul>` : '<p>This player did nothing else.</p>') + '</section>';
  }

  const askHtml = () => `<div class="rd-ask"><div class="q">Who is this?</div><div class="rd-types">${TYPES.map((t, i) =>
    `<div><button type="button" class="rd-b" data-rd="guess" data-v="${i}"><kbd>${i + 1}</kbd><b>${SAY[t].button}</b><span>${esc(SAY[t].is)}</span></button>${dot(`What ${SAY[t].a} is`, SAY[t].is)}</div>`).join('')}</div></div>`;

  function barsHtml({ ev, j }) {
    return `<div class="rd-bars">${TYPES.map((t, i) => {
      const mark = t === j.is ? 'the answer' : t === j.said ? 'you said' : '';
      return `<span class="a${mark ? ' on' : ''}">${SAY[t].button}</span><span class="b"><i class="${t === j.is ? 'is' : t === j.said ? (j.fair ? 'ok' : j.grade) : ''}" style="width:${(100 * ev.chance[i]).toFixed(1)}%"></i></span>` +
        `<span class="n">${pc(ev.chance[i])}</span><span class="m">${mark}</span>`;
    }).join('')}</div>`;
  }
  function sayHtml(p) {
    const { j, cues } = p, v = verdict(j), cost = costWords(j);
    const lines = list => `<ul>${list.join('')}</ul>`;
    // the shown cards stand for {cards}, and the full stop behind them stays with the last one
    const words = c => esc(c.words).replace(/\{cards\}(\.?)/, (_, stop) => `<span class="nw">${cards(c.cards || [])}${stop}</span>`);
    const why = cues.length ? lines(cues.map(c => `<li class="${c.forIs ? '' : 'other'}">${words(c)}</li>`))
      : '<p>Nothing much: these hands say little about who this is.</p>';
    return `<div class="mh-say rd-say"><div class="wv"><span class="v ${j.grade}">${v.label}</span></div><p class="w">${esc(v.text)}</p>` +
      `${cost ? `<p>${asked(cost, 'Where the cost comes from', TIPS.cost)}</p>` : `<p>${esc(SAY[j.is].is)}</p>`}` +
      `<div class="k">HOW LIKELY EACH TYPE IS${dot('How likely each type is', TIPS.chance)}</div>${barsHtml(p)}` +
      `<div class="k">${asked(j.fair || j.lucky ? 'WHAT THE HANDS SAY' : j.right ? 'WHAT GAVE IT AWAY' : `WHAT DOES NOT FIT ${SAY[j.said].a.toUpperCase()}`, 'Where the numbers come from', TIPS.cues)}</div>${why}` +
      `<div class="k">AGAINST ${esc(SAY[j.is].a.toUpperCase())}${j.right ? dot('Where the advice comes from', TIPS.cost) : ''}</div>${lines(against(S.types, j.is).map(x => `<li>${esc(x)}</li>`))}</div>`;
  }

  const nextHtml = label => `<div class="pr-go"><button type="button" class="pr-next" data-rd="on">${label}<kbd>space</kbd></button></div>`;
  function playHtml() {
    const { R } = S, p = now(), again = R.look >= 0, i = again ? R.look : R.players.length - 1;
    const right = again ? '<button type="button" class="btn sm" data-rd="on">BACK</button>' : `${dotsHtml(R)}<button type="button" class="btn sm" data-rd="stop">END</button>`;
    const side = p.j ? sayHtml(p) + nextHtml(again ? 'BACK TO THE LIST' : R.players.length < PLAYERS_A_ROUND ? 'NEXT PLAYER' : 'HOW IT WENT') : askHtml();
    return `${headHtml(`Player ${i + 1} of ${again ? R.players.filter(x => x.j).length : PLAYERS_A_ROUND} · ${R.watch} hands watched`, right)}` +
      `<div class="rd${p.j ? ' said' : ''}"><div class="rd-side">${side}</div>${sheetHtml(p)}</div>`;
  }

  // ------------------------------------------------------------- how it went --

  function endHtml() {
    const { R } = S, sum = sumOf(R), cost = wholeCost(sum.lost), wrong = sum.small + sum.big, mixed = mixedWords(sum);
    const right = sum.right === sum.done && sum.done > 1 ? `You read <b>all ${sum.done}</b> players right.`
      : `You read <b>${sum.right} of ${sum.done}</b> ${sum.done === 1 ? 'player' : 'players'} right${sum.fair ? `, and ${sum.fair === 1 ? 'one' : sum.fair} more as well as the hands allowed` : ''}.`;
    const short = `${right} ${wrong ? `Your reads cost <b>${cost === '<1' ? 'under 1' : cost}&nbsp;bb/100</b> on average.` : 'Your reads cost you nothing.'}${mixed ? ` <span class="bad">${esc(mixed)}</span>` : ''}`;
    const tile = (label, n, unit = '') => `<div><small>${label}</small><b>${n}${unit ? `<em>${unit}</em>` : ''}</b></div>`;
    const tiles = tile('Right', sum.right, `of ${sum.done}`) + tile('As good as right', sum.fair) +
      tile('Mistakes', wrong, !sum.big ? '' : wrong === 1 ? 'a costly one' : `${sum.big} of them costly`) + tile('Cost per player', esc(cost), 'bb/100');
    const rows = R.players.map((p, i) => {
      const { j } = p;
      if (!j) return '';
      const cost = j.right ? 'right' : j.fair ? 'as good as right' : `${j.cost} bb/100`;
      return `<button type="button" class="rd-row" data-rd="look" data-v="${i}"><span class="n">${i + 1}</span><span class="is">${esc(SAY[j.is].a)}</span><span class="said">${j.right ? '' : `you said ${esc(SAY[j.said].a)}`}</span>` +
        `<span class="at">${pc(j.at.is)} likely${j.right ? '' : `, your guess ${pc(j.at.said)}`}</span><span class="cost ${j.grade}">${cost}</span><span class="look">LOOK</span></button>`;
    }).join('');
    return headHtml(`${sum.done} ${sum.done === 1 ? 'player' : 'players'} · ${R.watch} hands watched`, '') +
      `<div class="mh-short"><div class="k">IN SHORT</div><p>${short}</p></div><div class="mh-tiles">${tiles}</div>` +
      `<div class="pr-btns"><button type="button" class="btn primary" data-rd="start">MORE PLAYERS</button><button type="button" class="btn" data-rd="leave">PICK ANOTHER</button></div>` +
      `<h2>Who they were</h2><div class="rd-rows">${rows}</div>`;
  }

  // ---------------------------------------------------------------- the page --

  const DO = {
    watch: v => { S.watch = +v; try { store?.setItem(WATCH_KEY, v); } catch { /* kept for this visit only */ } pick(); },
    start, stop, on, leave,
    guess: v => guess(+v),
    look: v => { S.R.look = +v; draw(true); },
  };
  el.addEventListener('click', e => {
    const b = e.target.closest('[data-rd]');
    if (b) DO[b.dataset.rd]?.(b.dataset.v);
  });
  document.addEventListener('keydown', e => {
    if (!active() || !S.R || e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
    if (e.target.closest?.('input, select, textarea')) return;
    const p = now();
    if (p && !p.j && /^[1-7]$/.test(e.key)) { e.preventDefault(); guess(+e.key - 1); }
    if (p?.j && (e.key === ' ' || e.key === 'Enter') && !e.target.closest?.('button, a')) { e.preventDefault(); on(); }
  });

  return {
    load, boxHtml,
    /** A player is on screen, not how the round went: a phone gives it the whole screen. */
    whole: () => !!S.R && !!now(),
    html: () => (!S.R ? '' : now() ? playHtml() : endHtml()),
  };
}
