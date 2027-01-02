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
import { decisionWhys, lacksWhy, whyNote, oldNote, leftOutNote } from './hand_why.js';
import { oddsOf, oddsNote } from './hand_odds.js';
import { WHO_LEVEL, whoAbout, sharePct, oftenPct, bbSigned, replyVerb } from './hand_who.js';
import { sizesOf } from './hand_sizes.js';
import { answerOf } from './hand_answer.js';
import { WHY_COLORS, WHY_COST, WHO_COST } from './why.js';
import { amount, splitTip, waysHtml } from './why_three.js';
import { THREE_TIP, threeAt } from './hand_three.js';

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
/** The same on a flop that three players saw, and for an answer in practice
 *  against a solve of three. */
export const THREE_WHY_LEVEL = 94;
/** The level that works out the WHY a decision lacks (`lacksWhy`). */
export const whyLevel = d => (d.players ? THREE_WHY_LEVEL : WHY_LEVEL);
/** The server level whose check keeps, with each decision after the flop,
 *  the user's equity and how often the other player folds to each bet: what
 *  ODDS in the opened hand shows beside the pot odds. */
export const ODDS_LEVEL = 28;
/** The server level whose WHY names every gain and cost by how it comes
 *  about (`RULES` in hand_why.js). */
export const RULES_LEVEL = 37;

// ------------------------------------------------------------- colours --

const FOLD = '#4a78c9';
/** What a reply to a bet is drawn in, in SIZES: fold, call, raise. */
const REPLY_COLORS = [FOLD, '#4f9a54', '#d9484b'];
/** One colour per size in the chart of SIZES, small to big, and its ends. */
const SIZE_RAMP = ['#f0b98d', '#e9936c', '#df6f55', '#c9423f', '#982b33', '#651d2b'];
const BRIGHT = new Set(SIZE_RAMP.slice(0, 3));
const SIZE_CHECK = '#3f7a45', SIZE_JAM = '#8a4bb5';
const REDS = ['#e8484d', '#c24346', '#a23a3d', '#7c3135'];
/** One colour per action: fold blue, check / call green, bets and raises a
 *  ramp of reds by size, an all-in purple (as in the reports). */
export function actionColors(actions) {
  let k = 0;
  return actions.map(a => {
    if (a.kind === 'fold') return FOLD;
    if (a.kind === 'check' || a.kind === 'call') return '#5ca65f';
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
  if (d.unpriced) notes.push('This spot is too big to work out what each play is worth, or WHY, on its first street while you wait. Your answer is judged by how often the solve makes it with your cards.');
  else if (!d.evs) notes.push('What each action is worth needs the newer GTOpen program: restart GTOpen.');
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
 * line (`{ odds, why, sizes, answer }`, changed by the page's own click handler on
 * `[data-act="fold"]`).
 */
export function handPanel({ level, fold }) {
  /**
   * One checked decision in two parts. `say` goes beside the table: `what`
   * happened (HTML), the verdict, the solve's mix and ODDS; `under` goes
   * under the two, across the whole width: WHY, and on the river SIZES. `f` is the decision's frame,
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
    const d = sizedDecision(e.d, e), loss = counted(d);
    // `unpriced`: an answer nothing has a price for, judged by the solve's mix
    const cls = d.off ? 'sm' : d.unpriced ? (inTheMix(d) ? 'ok' : 'sm') : verdictOf(e);
    const verdict = d.off ? 'THE SOLVE HARDLY DOES THIS' : d.unpriced && cls !== 'ok' ? 'NOT WITH THESE CARDS' : cls === 'ok' ? 'AS THE SOLVE' : `${cls === 'bg' ? 'MISTAKE' : 'SMALL MISTAKE'} · LOST ${d.rough ? '~' : ''}${bbText(loss)} bb`;
    const rows = decisionRows(d).map(x =>
      `<span class="a${x[5] ? ' me' : ''}"><i class="rep-tip-swatch" style="background:${x[4]}"></i>${esc(x[0])}</span>` +
      `<span class="mh-bar"><i style="width:${(x[6] * 100).toFixed(1)}%;background:${x[4]}"></i></span><span class="n">${x[1]}</span><span class="n${x[5] && cls !== 'ok' ? ' ' + cls : ''}">${x[3]}</span>`).join('');
    const odds = oddsOf(h, f.mine, d, spot);
    // the other player still in the hand: the WHY lines' hands are theirs
    const other = h.seats.findIndex((seat, i) => i !== h.hero && f.live[i]);
    const who = h.seats[other]?.pos || 'the other player';
    // (three players: by what the two others do, each named by their seat)
    const three = d.players ? threeAt(h)?.seats : null, named = p => h.seats[three?.[p]]?.pos || 'another player';
    const whys = decisionWhys(d, h.cards, named).map(w => (w.story ? waysBlock(w) : whyBlock(w, who, fix))).join('');
    const m = sizesOf(d, h.cards), sizes = m ? sizesBlock(m, h, who) : '';
    return {
      say: head(`<span class="v ${cls}">${verdict}</span>`) +
        moneyLine(h, e) +
        `<div class="acts" ${decisionTip(h, e)}><b>THE SOLVE WITH ${cards(h.cards)}${d.players ? ` <button type="button" class="info-dot" aria-label="About a solve of three players" data-tip="${esc(THREE_TIP)}">?</button>` : ''}</b><b></b><b></b><b>GIVES UP</b>${rows}</div>` +
        decisionNotes(d).map(note).join('') + (odds ? oddsBlock(odds, h) : '') +
        note(oddsNote(d, odds, { canAdd: can(ODDS_LEVEL), whyToo: lacksWhy(d) && can(whyLevel(d)), spot })) + note(whyNote(d, can(whyLevel(d)))) +
        note(oldNote(d, h.cards, can(RULES_LEVEL))) + note(leftOutNote(d)),
      // SIZES is as tall as two or three WHY blocks: they share a column
      under: whys || sizes ? `<div class="mh-whys">${whys && sizes ? `<div class="col">${whys}</div>` : whys}${sizes}</div>` : '',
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
      : o.free
        ? 'The sums behind this decision, with the hand’s own amounts. There is no bet to call, so they are how often your cards win, what the betting to come makes of that, and how often a bluff has to get a fold. The line on the EQR bar is your equity: a bar past it earns more than the equity alone.'
        : 'The sums behind this decision, with the hand’s own amounts: what a call costs against what your cards are worth, how much of your range has to continue, and how often a bluff has to get a fold. The line on a bar is the number the bar has to reach.';
    return blockHtml('odds', 'ODDS', tip, esc(o.head), '', o.rows.map(r => [r.label, r.value]), `<div class="rows">${rows}</div>`);
  }

  // A block of the opened hand (ODDS, a WHY, SIZES, ANSWER): a band with its name on a tag
  // and what it is about, the rows under it. A click on the band folds the
  // block to the band alone, which then carries the block's main numbers
  // (`sums`: pairs of a name and a number); it stays folded from step to
  // step and hand to hand until it is clicked again (`fold`).
  function blockHtml(kind, name, tip, about, pill, sums, body) {
    const shut = fold[kind];
    const short = shut ? sums.map(([l, v]) => `<span class="s"><em>${esc(l)}</em> ${esc(v)}</span>`).join('') : '';
    return `<div class="mh-why${kind === 'why' ? '' : ` mh-${kind}`}${shut ? ' shut' : ''}">` +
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

  // One comparison with three players: every way it can go after the louder of
  // two actions, as Browse's popup has it for a hand (why_three.js).
  function waysBlock(w) {
    return blockHtml('why', 'WHY', `${splitTip(w.verbs)} In bb, as WHY in Browse.`, esc(w.head), '',
      [[`${w.verbs.act} − ${w.verbs.base}`, amount(w.story.net)]], `${waysHtml(w.story, w.nameOf, w.verbs)}<div class="ways-foot">${esc(w.foot)}</div>`);
  }

  // What each size of bet would have earned on the river (sizesOf): a column
  // per size, the check first. What it brings the user's cards, what the
  // other player folds against it, and what it brings the user's whole range.
  // `who`: the other player's seat name.
  function sizesBlock(m, h, who) {
    const cols = m.cols, bets = cols.slice(1), cards2 = cards(h.cards);
    const pct = x => (x >= 0.995 ? '100' : x < 0.005 ? '0' : String(Math.round(x * 100)));
    const most = Math.max(...cols.map(c => c.over), 0.01);
    const best = c => (c.best ? ' best' : '');
    const about = c => (!c.to ? 'What a check is worth here.'
      : `${c.label === 'All-in' ? 'All-in' : `A bet of ${c.label} of the pot`}, ${num(c.to)} bb.${c.rare ? ' Your range hardly ever bets this size here, even when it is the only one.' : ''}`);
    const head = cols.map(c => `<span class="h${best(c)}${c.rare ? ' rare' : ''}" data-tip="${esc(about(c))}">${c.label}<small>${c.you ? '<span class="yt">YOU</span>' : c.to ? num(c.to) : '&nbsp;'}</small></span>`).join('');
    const over = cols.map((c, i) => `<span class="ev${best(c)}"><span>${i ? `${c.over < -0.05 ? '−' : '+'}${Math.abs(c.over).toFixed(1)}` : '0'}</span><i style="height:${Math.max(2, Math.round(54 * Math.max(0, c.over) / most))}px"></i></span>`).join('');
    const gives = cols.map(c => `<span class="gap${best(c)}">${c.best ? 'BEST' : `−${c.gives.toFixed(1)}`}</span>`).join('');
    const bar = (does, cls = '') => `<span class="rp${cls}" data-tip="${esc(`folds ${pct(does[0])}%, calls ${pct(does[1])}%, raises ${pct(does[2])}%`)}">` +
      does.map((x, k) => `<i style="width:${(x * 100).toFixed(1)}%;background:${REPLY_COLORS[k]}"></i>`).join('') + `<em>${pct(does[0])}%</em></span>`;
    const kinds = m.kinds.map(k => `<span class="l">${esc(k.name)}<small>${sharePct(k.share)}</small></span><span class="gone"></span>${k.does.map(x => bar(x)).join('')}`).join('');
    const key = ['folds', 'calls', 'raises'].map((t, k) => `<span><u style="background:${REPLY_COLORS[k]}"></u>${t}</span>`).join('');
    const all = m.range ? `<span class="sep"></span><span class="cap"><span data-tip="${esc('What your whole range would make here if this were its one bet size, each hand betting it or checking as it likes. A size can be best for your cards and not for your range: bet it only with these cards and the other player can tell.')}">IF YOU BET ONE SIZE WITH YOUR WHOLE RANGE</span>` +
      `<button type="button" class="sz-link" ${chartTip(m.chart)}>which hands like which size</button></span>` +
      `<span class="l">All your hands<em>gives up, bb</em></span><span class="gone"></span>` +
      m.range.map(x => `<span class="pill${best(x)}">${x.best ? 'BEST' : `−${x.gives.toFixed(2)}`}</span>`).join('') : '';
    const tip = 'What every size of bet would have earned here with your cards. Each size is solved on its own: the river again, from the ranges you and the other player bring to this decision, with that one size to bet. Sizes within a fraction of a percent of the pot of the best all read BEST. It does not change what the hand counts as lost.';
    return blockHtml('sizes', 'SIZES', tip, esc(m.head), '', m.sums, `<div class="sz" style="--n:${cols.length}">` +
      `<span class="l top"></span>${head}` +
      `<span class="l" data-tip="${esc('How much more each size is worth with your cards than a check, in bb.')}">${cards2}<em>more than a check, bb</em></span>${over}` +
      `<span class="l dim" data-tip="${esc('How much less it is worth than the best choice here, in bb.')}">gives up</span>${gives}` +
      `<span class="sep"></span><span class="cap"><span>WHAT ${esc(who.toUpperCase())} FOLDS</span><span class="key">${key}</span></span>` +
      `<span class="l"><b>All hands</b></span><span class="gone"></span>${m.all.map(x => bar(x, ' tot')).join('')}${kinds}${all}</div>`);
  }

  // The tip of "which hands like which size": the user's range as a chart,
  // each hand in the colours of what it does when it may bet every size, and
  // what each kind of hand does in words.
  function chartTip(c) {
    const last = c.labels.length - 1, reds = last - 1;
    const color = i => (i === 0 ? SIZE_CHECK : i === last ? SIZE_JAM : SIZE_RAMP[reds < 2 ? 2 : Math.round((i - 1) * (SIZE_RAMP.length - 1) / (reds - 1))]);
    const cell = x => {
      if (!x.mix) return `<i class="no">${x.label}</i>`;
      let at = 0;
      const parts = x.mix.map((v, i) => { const from = at; at += v * 100; return v > 0.004 ? `<s style="left:${from.toFixed(1)}%;width:${(v * 100 + 0.4).toFixed(1)}%;background:${color(i)}"></s>` : ''; });
      // black on the light colours, white on the others, by what most of the
      // cell is; no outline (Pan, 2026-11-29)
      const ink = BRIGHT.has(color(x.mix.indexOf(Math.max(...x.mix))));
      return `<i class="${ink ? 'ink' : ''}${x.me ? ' me' : ''}">${parts.join('')}${x.label}</i>`;
    };
    const html = `<div class="rep-tip-heading"><b>Which of your hands like which size</b><span class="dim">what the solve does with your whole range when it may bet every size</span></div>` +
      `<div class="mh-szmap"><div><div class="g">${c.cells.map(cell).join('')}</div><div class="ky">${c.labels.map((l, i) => `<span><u style="background:${color(i)}"></u>${l}</span>`).join('')}</div></div>` +
      `<div class="kd">${c.rows.map(r => `<span${r.me ? ' class="me"' : ''}>${esc(r.name)}</span><span${r.me ? ' class="me"' : ''}>${esc(r.words)}</span>`).join('')}</div></div>`;
    const text = ['Which of your hands like which size', ...c.rows.map(r => `${r.name}: ${r.words}`)].join('\n');
    return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-click`;
  }

  // What to do against a bet the solve hardly ever makes (answerOf), or ''
  // when it was not asked for: a row for each kind of player who could make
  // it, a column per choice. `who`: the other player's seat name.
  function answerBlock(cut, who) {
    const m = answerOf(cut);
    if (!m) return '';
    const does = /^bet/i.test(cut.action) ? 'bets' : /^all-in/i.test(cut.action) ? 'goes all-in' : 'raises', part = `${Math.round(m.share * 100)}%`;
    const head = m.cols.map(c => `<span class="h" data-tip="${esc(c.label)}">${c.kind === 'fold' ? 'Fold' : c.kind === 'call' ? 'Call' : c.jam ? 'All-in' : 'Raise'}` +
      `<small>${c.you ? '<span class="yt">YOU</span>' : c.kind === 'fold' ? '&nbsp;' : num(c.to)}</small></span>`).join('');
    const KIND = {
      balanced: ['Strong hands and bluffs', `The ${part} of their hands a balanced player would do it with, as the solve picks them. (In the solve itself ${who} ${does} here ${pc(cut.freq)} of the time.)`],
      strong: ['Strong hands only', `The strongest ${part} of their hands, and no bluffs.`],
    };
    const rows = m.rows.map(r => {
      const [name, words] = KIND[r.key];
      const cells = r.over.map((x, i) => `<span class="ov${i === r.best ? ' best' : ''}">${x == null ? `<span data-tip="${esc('The solve hardly ever makes this play here, so it has no value.')}">–</span>` : m.cols[i].kind === 'fold' ? '0' : `${x < -0.05 ? '−' : x > 0.05 ? '+' : ''}${Math.abs(x).toFixed(1)}`}</span>`).join('');
      const note = r.gives ? `you gave up ${r.gives.toFixed(1)} bb` : r.even ? `about even with ${r.even === 'all-in' ? 'an' : 'a'} ${r.even}` : 'your play is fine';
      return `<span class="l"><button type="button" class="sz-link" ${handsTip(r, `${who} ${does} with ${name.toLowerCase()}`, words)}>${name}</button><em>${esc(note)}</em></span>${cells}`;
    }).join('');
    const tip = `What your choices earn with your cards, in bb more than a fold, if ${who} does make this play. The solve hardly ever makes it, so the answer depends on the hands ${who} makes it with: point at a name to see them. Each row is a solve of its own. It does not change what the hand counts as lost.`;
    return blockHtml('answer', 'ANSWER', tip, esc(m.head), '', [], `<div class="sz" style="--n:${m.cols.length}"><span class="l top dim">If ${esc(who)} ${does} with</span>${head}${rows}</div>`);
  }

  // The tip of a row of ANSWER: the hands the bet is made with, as a chart
  // and by kind.
  function handsTip(r, title, words) {
    const m = r.hands, eq = Number.isFinite(r.eq) ? ` Your cards win ${pc(r.eq)} of the time against them.` : '';
    const chart = m.cells.map(c => (c.tall > 0 ? `<i style="--h:${Math.round(14 + 86 * c.tall)};--w:100">${c.label}</i>` : `<i class="no">${c.label}</i>`)).join('');
    const kinds = [...m.kinds.map(k => [k.name, k.share]), ...(m.rest ? [[m.rest.kinds === 1 ? 'One more kind of hand' : `${m.rest.kinds} more kinds of hand`, m.rest.share]] : [])];
    const about = words + eq;
    const html = `<div class="rep-tip-heading"><b>${esc(title)}</b><span class="dim">${esc(about)}</span></div>` +
      `<div class="mh-who" style="--c:${WHO_COST}"><div class="g">${chart}</div><div><div class="k c2"><b></b><b>OF THESE HANDS</b>` +
      kinds.map(([n, x]) => `<span>${esc(n)}</span><span>${sharePct(x)}</span>`).join('') +
      `</div><div class="dim key"><span><i class="on"></i>in these hands (taller: more of it)</span></div></div></div>`;
    const text = [`${title}: ${about}`, ...kinds.map(([n, x]) => `${n}: ${sharePct(x)}`)].join('\n');
    return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-click`;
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

  return { decision, end: endPanel, odds: oddsBlock, why: whyBlock, money: moneyLine, answer: answerBlock };
}
