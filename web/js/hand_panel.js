// The solve's answer to one of the user's decisions, as HTML: the verdict, the
// solve's mix with their cards, ODDS and WHY. The opened hand of My Hands
// (my_hands.js) and practice (practice.js) show the same panel with it.
//
// A decision `d` is what the check keeps (hands.rs): `{ street, actions:
// [{ kind, label, amount or to }], freqs, mine, held, chosen, evs, loss, eq,
// folds, whys, ... }`; an entry `e` is one of `timeline(hand)` (hand_words.js)
// with its decision on it.

import { counted, bestAction, mixOf, inTheMix, STREET_NAME, bbText, NOISE_BB } from './hand_check.js';
import { num, sideWords, sizedDecision } from './hand_words.js';
import { endWords } from './hand_replay.js';
import { cardsHtml as cards } from './hand_table.js';
import { RARE_STEP } from './preflop_reach.js';
import { decisionWhys, lacksWhy, whyNote, oldNote } from './hand_why.js';
import { oddsOf, oddsNote } from './hand_odds.js';
import { WHO_LEVEL, whoAbout, sharePct, oftenPct, bbSigned, replyVerb } from './hand_who.js';
import { WHY_COLORS, WHY_COST, WHO_COST } from './why.js';
import { THREE_TIP } from './hand_three.js';

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pc = x => `${Math.round((x || 0) * 100)}%`;
/** After the flop an action counts as solved from this share of the range
 *  (`PLAYED` in the solver). */
const PLAYED = 0.05;
const played = d => (d.street === 'pre' ? RARE_STEP : PLAYED);
/** How bad a loss is, as the page colours it: fine, small, a mistake. */
export const lossClass = x => (x < NOISE_BB ? 'ok' : x < 1 ? 'sm' : 'bg');
/** The same for an entry's decision, '' when nothing was checked. */
export const verdictOf = e => (!e?.d || !Number.isFinite(e.d.loss) ? '' : lossClass(counted(e.d)));

/** The server level whose check keeps WHY with each decision after the flop:
 *  the user's action against every other choice (26 kept the bet against the
 *  check only, and nothing for a fold). */
export const WHY_LEVEL = 27;
/** The server level whose check keeps, with each decision after the flop,
 *  the user's equity and how often the other player folds to each bet: what
 *  ODDS in the opened hand shows beside the pot odds. */
export const ODDS_LEVEL = 28;
/** The server level whose WHY names every gain and cost by how it comes
 *  about (`RULES` in hand_why.js). */
export const RULES_LEVEL = 37;

// ------------------------------------------------------------- colours --

const REDS = ['#e8484c', '#c24345', '#a23a3c', '#7c3134'];
/** One colour per action: fold blue, check / call green, bets and raises a
 *  ramp of reds by size, an all-in purple (as in the reports). */
export function actionColors(actions) {
  let k = 0;
  return actions.map(a => {
    if (a.kind === 'fold') return '#4a78c8';
    if (a.kind === 'check' || a.kind === 'call') return '#5ca75f';
    if (a.kind === 'jam' || /all-?in/i.test(a.label || '')) return '#7d3ca3';
    return REDS[Math.min(k++, REDS.length - 1)];
  });
}

/** The user's own action as words in its action's colour: fold blue,
 *  check / call green, a bet or raise red, a bet or raise all-in purple. */
export function youHtml(e, cls = '') {
  const act = e.allin && (e.a === 'bet' || e.a === 'raise') ? 'jam' : e.a;
  return `<span class="${cls}${cls ? ' ' : ''}mh-act ${act}">${esc(e.text)}</span>`;
}

const DOES = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises', jam: 'goes all-in' };
const WOULD = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise', jam: 'go all-in' };

/** "calls 92%": what the solve does most with the user's cards. */
export function solveWords(d) {
  const mix = mixOf(d);
  if (!mix) {
    const best = bestAction(d, played(d));
    return best < 0 ? '' : `would ${WOULD[d.actions[best].kind] || 'play'}`;
  }
  const by = {};
  d.actions.forEach((a, i) => { by[a.kind] = (by[a.kind] || 0) + (mix[i] || 0); });
  const [kind, share] = Object.entries(by).sort((x, y) => y[1] - x[1])[0];
  const never = (mix[d.chosen] || 0) < 0.005;
  const did = d.actions[d.chosen].kind;
  // "never calls" says more than "folds 62%" when the user did what the solve never does
  if (never && did !== kind && share < 0.995) return `never ${DOES[did] || did}`;
  return `${DOES[kind] || kind} ${pc(share)}`;
}

// The bar of the solve's mix, the biggest action on the left.
export function barHtml(d) {
  const mix = mixOf(d);
  if (!mix) return '<span class="mh-bar none"></span>';
  const colors = actionColors(d.actions);
  const parts = d.actions.map((_, i) => i).reverse()
    .filter(i => mix[i] > 0.004)
    .map(i => `<i style="width:${(mix[i] * 100).toFixed(1)}%;background:${colors[i]}"></i>`);
  return `<span class="mh-bar">${parts.join('')}</span>`;
}

// One row per action of a decision, the biggest last in the tree first:
// [label, your hand, all hands, gives up, colour, chosen, your hand's share].
export function decisionRows(d) {
  const colors = actionColors(d.actions);
  const mix = mixOf(d);
  const best = bestAction(d, played(d));
  const top = best >= 0 ? d.evs[best] : null;
  return d.actions.map((a, i) => i).reverse().map(i => {
    const a = d.actions[i];
    const solved = (i === d.chosen && !d.off) || a.kind === 'fold' || d.freqs[i] >= played(d);
    const ev = d.evs?.[i];
    const gives = !solved || !Number.isFinite(ev) || top == null ? '—' : top - ev < NOISE_BB ? 'best' : inTheMix(d, i) ? '0.0 bb' : `${(top - ev).toFixed(1)} bb`;
    return [a.label + (i === d.chosen ? ' · you' : ''), mix ? pc(mix[i]) : '—', pc(d.freqs[i]), gives, colors[i], i === d.chosen, mix ? mix[i] || 0 : 0];
  });
}

// What has to be said about a decision's numbers, in sentences.
export function decisionNotes(d) {
  const mix = mixOf(d);
  const notes = [];
  if (inTheMix(d) && d.actions.filter((_, i) => inTheMix(d, i)).length > 1) notes.push('The solve mixes these actions with your hand, so none of them is a mistake.');
  if (d.actions.length === 1) notes.push('The solve had one play here: nobody leads into the player who bet last, as with the standard report sizes.');
  else if (!mix) notes.push('The solve does not get here with these cards, so it has no mix for them.');
  if (d.off) notes.push('The solve hardly ever makes this play here, so nobody was trained on what comes after it and it has no price.');
  if (d.rough) notes.push('The solve never makes this play here, so what it costs is rough.');
  if (d.aside) notes.push('The solve hardly makes this play here. To price it, the flop was solved on with the play allowed.');
  if (!d.evs) notes.push('What each action is worth needs the newer GTOpen program: restart GTOpen.');
  return notes;
}

// The formatted tooltip of one decision: every action with how often the
// solve takes it (the user's cards, all hands) and what it gives up.
export function decisionTip(hand, e) {
  const d = sizedDecision(e.d, e);
  const where = `${STREET_NAME[d.street]}${e.facing > 0 ? `, ${num(e.facing)} bb to call` : ''}`;
  const rows = decisionRows(d);
  const side = sideWords(hand, e);
  // what the percent on a raise is of: the one size that is not plain to read
  const raise = d.actions.some(a => (a.kind === 'raise' || a.kind === 'jam') && /%\)/.test(a.label || ''))
    ? ['The percent on a raise is what it adds on top of the call, as a share of the pot with the call in it.'] : [];
  const notes = [...(side ? [side.tip] : []), ...decisionNotes(d), ...raise];
  const text = [`${where} · pot ${num(e.potNow)} bb`, ...rows.map(r => `${r[0]}: your hand ${r[1]}, all hands ${r[2]}, gives up ${r[3]}`), ...notes].join('\n');
  const html = `<div class="rep-tip-heading"><b>${cards(hand.cards)} ${esc(where)}</b><span class="dim">pot ${num(e.potNow)} bb · how often the solve takes each action, and what it gives up with your hand</span></div>` +
    `<div class="mh-tip"><span></span><b>YOUR HAND</b><b>ALL HANDS</b><b>GIVES UP</b>` +
    rows.map(r => `<span class="${r[5] ? 'me' : ''}"><i class="rep-tip-swatch" style="background:${r[4]}"></i>${esc(r[0])}</span><span>${r[1]}</span><span>${r[2]}</span><span>${r[3]}</span>`).join('') +
    `</div>` + notes.map(n => `<div class="dim sr-tipnote">${esc(n)}</div>`).join('');
  return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-follow-pointer`;
}

// ------------------------------------------------------------- the panel --

/**
 * The blocks of the panel for a page: `level()` is the running server's level
 * (what it can work out again), `fold` which blocks the user folded to one
 * line (`{ odds, why }`, changed by the page's own click handler on
 * `[data-act="fold"]`).
 */
export function handPanel({ level, fold }) {
  /**
   * One checked decision in two parts. `say` goes beside the table: `what`
   * happened (HTML), the verdict, the solve's mix and ODDS; `under` goes
   * under the two, across the whole width: WHY. `f` is the decision's frame,
   * `e` its entry. `fix`: notes may point at the buttons under
   * an opened hand of My Hands that work out what an old check did not keep.
   */
  function decision(h, f, e, { what, fix = true, spot } = {}) {
    const head = v => `<div class="k">${STREET_NAME[f.street].toUpperCase()}</div><div class="wv"><span class="w">${what}</span>${v || ''}</div>`;
    const note = n => (n ? `<div class="dim sm-note">${esc(n)}</div>` : '');
    const can = l => fix && level() >= l;
    // `off`: an answer in practice the solve has no price for
    // every bet and raise with its share of the pot, in the list and in
    // the headings of ODDS and WHY
    const d = sizedDecision(e.d, e), cls = d.off ? 'sm' : verdictOf(e), loss = counted(d);
    const verdict = d.off ? 'THE SOLVE HARDLY DOES THIS' : cls === 'ok' ? 'AS THE SOLVE' : `${cls === 'bg' ? 'MISTAKE' : 'SMALL MISTAKE'} · LOST ${d.rough ? '~' : ''}${bbText(loss)} bb`;
    const rows = decisionRows(d).map(x =>
      `<span class="a${x[5] ? ' me' : ''}"><i class="rep-tip-swatch" style="background:${x[4]}"></i>${esc(x[0])}</span>` +
      `<span class="mh-bar"><i style="width:${(x[6] * 100).toFixed(1)}%;background:${x[4]}"></i></span><span class="n">${x[1]}</span><span class="n${x[5] && cls !== 'ok' ? ' ' + cls : ''}">${x[3]}</span>`).join('');
    const odds = oddsOf(h, f.mine, d, spot);
    // the other player still in the hand: the WHY lines' hands are theirs
    const other = h.seats.findIndex((seat, i) => i !== h.hero && f.live[i]);
    const whys = decisionWhys(d, h.cards).map(w => whyBlock(w, h.seats[other]?.pos || 'the other player', fix)).join('');
    return {
      say: head(`<span class="v ${cls}">${verdict}</span>`) +
        moneyLine(h, e) +
        `<div class="acts" ${decisionTip(h, e)}><b>THE SOLVE WITH ${cards(h.cards)}${d.players ? ` <button type="button" class="info-dot" aria-label="About a solve of three players" data-tip="${esc(THREE_TIP)}">?</button>` : ''}</b><b></b><b></b><b>GIVES UP</b>${rows}</div>` +
        decisionNotes(d).map(note).join('') + (odds ? oddsBlock(odds, h) : '') +
        note(oddsNote(d, odds, { canAdd: can(ODDS_LEVEL), whyToo: lacksWhy(d) && can(WHY_LEVEL) })) + note(whyNote(d, can(WHY_LEVEL))) +
        note(oldNote(d, h.cards, can(RULES_LEVEL))),
      under: whys ? `<div class="mh-whys">${whys}</div>` : '',
    };
  }

  // The pot and the price at a decision, in one quiet line.
  function moneyLine(h, e) {
    return `<div class="dim sm-note">pot ${num(e.potNow)} bb${e.facing > 0 ? ` · ${num(e.facing)} bb to call` : ''}${sideHtml(h, e)}</div>`;
  }

  // A bet the user had too few chips to call in full: the pot and the call
  // beside this are counted as far as they could call it, and a few words say
  // where the rest went (the sentence behind them on a "?").
  function sideHtml(h, e) {
    const w = sideWords(h, e);
    return w ? ` · ${esc(w.text)} <button type="button" class="info-dot" aria-label="Why the pot and the call are smaller than the bet" data-tip="${esc(w.tip)}">?</button>` : '';
  }

  // The sums of a decision, one row each: the name, the number, a bar with
  // a line at what the number is read against, and the sum written out.
  function oddsBlock(o, h) {
    // the user's cards in their suit colours, as everywhere on the page
    const text = t => (o.held ? esc(t).split(esc(o.held)).join(cards(h.cards)) : esc(t));
    const at = x => `${(Math.max(0, Math.min(1, x)) * 100).toFixed(1)}%`;
    // three sums in one block: the call (closed by its net row), MDF, the
    // bluffs. A line parts one from the next.
    const part = r => (r.key === 'mdf' ? 'mdf' : r.key === 'bluff' ? 'bluff' : 'call');
    const rows = o.rows.map((r, i) => {
      const cls = r.key === 'net' ? ' net' : '';
      const sep = i > 0 && part(r) !== part(o.rows[i - 1]) ? '<span class="sep"></span>' : '';
      const bar = r.key === 'net' ? '' : `<span class="bar${r.over === true ? ' over' : ''}">${r.fill != null ? `<i style="width:${at(r.fill)}"></i>` : ''}${r.mark != null ? `<u style="left:${at(r.mark)}"></u>` : ''}</span>`;
      return `${sep}<span class="l${cls}" data-tip="${esc(r.tip)}">${esc(r.label)}</span><span class="n${cls}">${esc(r.value)}</span>${bar}<span class="t${cls}">${text(r.text)}</span>`;
    }).join('');
    const tip = o.bare
      ? 'This decision was not solved, so these are the sums that need no solve, with the hand’s own amounts: what a call costs, and how much of your range has to continue. The line on a bar is the number the bar has to reach.'
      : 'The sums behind this decision, with the hand’s own amounts: what a call costs against what your cards are worth, how much of your range has to continue, and how often a bluff has to get a fold. The line on a bar is the number the bar has to reach.';
    return blockHtml('odds', 'ODDS', tip, esc(o.head), '', o.rows.map(r => [r.label, r.value]), `<div class="rows">${rows}</div>`);
  }

  // A block of the opened hand (ODDS, a WHY): a band with its name on a tag
  // and what it is about, the rows under it. A click on the band folds the
  // block to the band alone, which then carries the block's main numbers
  // (`sums`: pairs of a name and a number); it stays folded from step to
  // step and hand to hand until it is clicked again (`fold`).
  function blockHtml(kind, name, tip, about, pill, sums, body) {
    const shut = fold[kind];
    const short = shut ? sums.map(([l, v]) => `<span class="s"><em>${esc(l)}</em> ${esc(v)}</span>`).join('') : '';
    return `<div class="mh-why${kind === 'odds' ? ' mh-odds' : ''}${shut ? ' shut' : ''}">` +
      `<button type="button" class="bh" data-act="fold" data-v="${kind}" aria-expanded="${!shut}">` +
      `<span class="cv" data-tip="${shut ? `Show ${name} in full.` : `Fold ${name} to one line. It stays folded until you open it again.`}">${shut ? '▸' : '▾'}</span>` +
      `<b data-tip="${esc(tip)}">${name}</b><span class="ab">${about}</span>${short ? `<span class="sum">${short}</span>` : ''}${pill ? `<i>${esc(pill)}</i>` : ''}</button>` +
      (shut ? '' : body) + `</div>`;
  }

  const signed = x => `${x > 0 ? '+' : x < 0 ? '−' : ''}${Math.abs(x).toFixed(2)}`;

  // The tip of one WHY line: which of the other player's hands the line
  // means (whoOf in hand_who.js). A small chart of their range with the
  // hands of the line lit, and beside it the kinds of hand, the ones with a
  // draw apart from those without: what each brings, how much of the range
  // it is, and how many of that kind give the reply the line is about.
  // `who`: the other player's seat name.
  function whoTip(w, r, who, fix) {
    if (r.part === 'rest') return `data-tip="${esc(r.parts.map(x => `${x.label} ${signed(x.amount)}`).join('\n'))}" data-tip-click`;
    const m = r.from;
    if (!m) {
      // a hand checked before the hands of a line were kept
      return fix && level() >= WHO_LEVEL
        ? 'data-tip="Which hands this line means was not kept when this hand was checked. Press WHICH HANDS under the hand to work it out." data-tip-click' : '';
    }
    // a gain's hands are lit in the gain's colour; a cost's bar is grey, and
    // grey on the range's own grey could not be told apart (WHO_COST)
    const cost = !(r.amount > 0);
    const color = cost ? WHO_COST : WHY_COLORS[r.part];
    const about = whoAbout(r.part, { who, base: w.verbs.base, closes: w.closes, reply: m.reply, told: w.told, cost: r.cost });
    const share = `${sharePct(m.share)} of ${who}’s range here`;
    const cols = m.reply ? 4 : 3;
    const line = (x, name, sub) => [name, bbSigned(x.amount), sharePct(x.share), ...(m.reply ? [oftenPct(x.often)] : [])]
      .map(v => `<span${sub ? ' class="sub"' : ''}>${esc(v)}</span>`).join('');
    const lines = m.rows.map(x => line(x, x.name, false) + x.subs.map(y => line(y, y.name, true)).join('')).join('') +
      (m.rest ? line({ ...m.rest, often: null }, m.rest.kinds === 1 ? 'One more kind of hand' : `${m.rest.kinds} more kinds of hand`, false) : '');
    const head = ['', r.amount > 0 ? 'GAIN, BB' : 'COST, BB', `OF ${who.toUpperCase()}’S RANGE`, ...(m.reply ? [m.reply.toUpperCase()] : [])].map(t => `<b>${esc(t)}</b>`).join('');
    const chart = m.cells.map(c => (c.held > 0
      ? `<i style="--h:${Math.round(14 + 86 * c.tall)};--w:${Math.round(100 * c.part / c.held)}">${c.label}</i>`
      : `<i class="no">${c.label}</i>`)).join('');
    const html = `<div class="rep-tip-heading"><b><i class="rep-tip-swatch" style="background:${color}"></i>${esc(r.label)} ${signed(r.amount)} bb</b>` +
      `<span class="dim">${esc(about)} · ${esc(share)}</span></div>` +
      `<div class="mh-who" style="--c:${color}"><div class="g">${chart}</div>` +
      `<div><div class="k c${cols}">${head}${lines}</div>` +
      `<div class="dim key"><span><i class="in"></i>in ${esc(who)}’s range (taller: more of it)</span><span><i class="on"></i>in this line (wider: more of that hand)</span></div></div></div>`;
    const text = [`${r.label} ${signed(r.amount)} bb: ${about}, ${share}`,
      ...m.rows.flatMap(x => [x, ...x.subs.map(y => ({ ...y, name: `  ${y.name}` }))])
        .map(x => `${x.name}: ${bbSigned(x.amount)} bb, ${sharePct(x.share)} of the range${m.reply && x.often != null ? `, ${oftenPct(x.often)} of them ${replyVerb(m.reply)}` : ''}`)].join('\n');
    return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-click`;
  }

  // One comparison: what the louder of two actions gains and costs the user's
  // own cards, compared with the other.
  function whyBlock(w, who, fix = true) {
    const rows = w.rows.map(r =>
      `<span class="wr" ${whoTip(w, r, who, fix)}><span class="l">${esc(r.label)}</span><span class="n${r.amount > 0 ? '' : ' cost'}">${signed(r.amount)}</span>` +
      `<span class="bar"><i style="width:${(r.width * 100).toFixed(0)}%;background:${r.amount > 0 ? WHY_COLORS[r.part] || WHY_COST : WHY_COST}"></i></span>` +
      `<span class="t">${esc(r.text)}</span></span>`).join('');
    const tip = `What the ${w.verbs.act} gains and what it costs with your cards, in bb, against everything the other player holds here. The parts add up to the ${w.verbs.act}’s value less the ${w.verbs.base}’s. The same split as WHY in Browse.`;
    const net = `${w.verbs.act} − ${w.verbs.base}`;
    return blockHtml('why', 'WHY', tip, esc(w.head), w.type || '', rows ? [[net, signed(w.net)]] : [],
      rows ? `<div class="rows">${rows}<span class="sep"></span><span class="l net">${net}</span><span class="n net">${signed(w.net)}</span><span class="t net">${esc(w.foot)}</span></div>`
        : `<div class="dim sm-note">${esc(w.foot)}</div>`);
  }

  // The last step: who took the pot, the cards that were shown, what the user made.
  function endPanel(h, f) {
    const w = endWords(h, f);
    const rows = w.lines.map(x =>
      `<span class="a${x.me ? ' me' : ''}">${esc(x.name)}</span><span>${x.cards ? cards(x.cards) : '<span class="dim">did not show</span>'}</span>` +
      `<span class="dim">${esc(x.rank)}</span><span class="n">${x.won > 0 ? `wins ${num(x.won)}` : x.out > 0 ? `cashed out ${num(x.out)}` : ''}</span>`).join('');
    const boards = w.boards.map((b, k) =>
      `<span class="dim">Board ${k + 1}</span><span>${cards(b.board)}</span><span>${b.who ? `${esc(b.who)}${b.rank ? ` <span class="dim">${esc(b.rank)}</span>` : ''}` : ''}</span>`).join('');
    const out = w.lines.some(x => x.out > 0);
    return `<div class="k">${esc(w.head.toUpperCase())}</div><div class="wv"><span class="w">${esc(w.title)}</span>` +
      (w.net ? `<span class="v none" data-tip="What this hand did to your stack: what you took from the pot less what you put in.">YOUR RESULT · ${esc(w.net.toUpperCase())}</span>` : '') + `</div>` +
      (rows ? `<div class="ends">${rows}</div>` : '') +
      (boards ? `<div class="ends runs">${boards}</div>` : '') +
      `<div class="dim sm-note">pot ${num(f.pot)} bb${w.rake ? ` · ${num(w.rake)} bb of it went to rake and fees` : ''}` +
      `${out ? ' · a cash-out is paid by the site, not from the pot' : ''}</div>`;
  }

  return { decision, end: endPanel, odds: oddsBlock, why: whyBlock, money: moneyLine };
}
