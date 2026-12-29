// The EV view of the Preflop Lab's hand grid: what each hand makes at the
// decision on screen, beside the Strategy view.
//
// The numbers come from POST /api/preflop/action-evs (preflop/ev_view.rs) and
// are asked for only while EV is on, so walking the strategy costs nothing
// extra. The server counts them from the start of the hand, like the seats' EVs
// and like My Hands. The grid counts them from a fold here, as Browse does
// after the flop: a fold is 0, above 0 beats folding, and the money already in
// the pot is gone either way (`foldEvs`).
//
// `createEvGrid` draws over a grid the page has just painted with the strategy
// (it keeps the bar heights and which hands are out of the range); the
// functions above it have no page and are tested by
// tools/test_preflop_ev_grid.mjs.

import { actionText } from './preflop_actions.js';
import { classAt, lockStamp } from './preflop_locks.js';
import { evMode } from './postflop_ev.js';
import { paintGridText } from './cell_text.js';

/** The first server that sends the hands' EVs (SERVER_LEVEL in version.rs). */
export const EV_SERVER_LEVEL = 56;
/** The first one whose EVs give way to whatever else wants the game, and that
 *  says what giving a hand up is worth (`zero`). */
export const GIVES_WAY_LEVEL = 80;

const HANDS = 169;
/** Answers kept, so that going back along a line does not ask again. */
const KEEP = 60;
/** After giving way, the pause before the EVs are asked for again (ms). */
const ASK_AGAIN = 250;
/** The color scale never ends below this many bb: where every hand is worth
 *  next to nothing, next to nothing must not look like a lot. */
const LEAST_BOUND = 0.5;

const esc = s => String(s).replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

// ----- numbers -----

/** An EV in full: "+1.42", "-0.30", "0.00"; "" for none. */
export function evExact(ev) {
  if (!Number.isFinite(ev)) return '';
  if (Math.abs(ev) < 0.005) return '0.00'; // never "-0.00"
  return (ev > 0 ? '+' : '') + ev.toFixed(2);
}

/** An EV short enough for a cell of a phone's grid: "+2.4", "-0.3", "0.0", "+13". */
export function evText(ev) {
  if (!Number.isFinite(ev)) return '';
  if (Math.abs(ev) < 0.05) return '0.0';
  return (ev > 0 ? '+' : '') + ev.toFixed(Math.abs(ev) < 9.95 ? 1 : 0);
}

/** What the game's EVs count, from its settings: chips, prize money, or chips
 *  and what a side game pays. */
export function evUnit(cfg) {
  if (!evMode({ icm: cfg?.icm, side_gains: cfg?.side_game })) return 'bb';
  return cfg.side_game ? 'bb incl. side game' : 'ICM bb';
}

// ----- colors -----

/** The EV at both ends of the color scale: the largest win or loss among the
 *  hands shown. The two sides share it, so +1 and -1 are equally strong. */
export function evBound(evs) {
  return evs.reduce((most, ev) => (Number.isFinite(ev) ? Math.max(most, Math.abs(ev)) : most), LEAST_BOUND);
}

/** Where an EV stands on the scale, from -1 to 1. By its square root: next to
 *  aces the many hands worth a fraction of a blind would all be grey. */
const place = (ev, bound) => Math.sign(ev) * Math.sqrt(Math.min(1, Math.abs(ev) / bound));
const evAt = (t, bound) => Math.sign(t) * t * t * bound;

/** Red below 0, grey at 0, green above. The ends are the red and green of
 *  Browse's EV view, the grey is the one its EXPLOIT view has for nothing.
 *  "" where there is no EV: such a hand gets no color at all. */
export function evColor(ev, bound) {
  if (!Number.isFinite(ev) || !(bound > 0)) return '';
  const t = place(ev, bound), a = Math.abs(t);
  return `hsl(${t < 0 ? 0 : 130} ${(70 * a).toFixed(0)}% ${(24 + 26 * a).toFixed(0)}%)`;
}

// ----- words -----

/** What folding here is worth to each hand, in the server's count from the deal:
 *  the grid's 0, for a server too old to send it (`zero`). A seat that can check
 *  for free loses what it has in when it gives up, in a game for chips. With
 *  prizes or a side game that also depends on who wins the pot, which only the
 *  server can say: null, and the EVs stay counted from the deal. */
export function foldEvs(view, evs, unit) {
  const k = view.actions.findIndex(a => a.kind === 'fold');
  if (k >= 0) return evs.slice(k * HANDS, (k + 1) * HANDS);
  const put = view.invested?.[view.actor];
  return unit === 'bb' && Number.isFinite(put) ? Array(HANDS).fill(-put) : null;
}

/** What the scale's 0 is, for the eye and for a screen reader. */
const ZEROS = {
  fold: ['the hand\'s EV against folding: a fold is 0', 'Red is worse than folding, grey is a fold, green is better'],
  'give up': ['the hand\'s EV against giving it up: here checking is free', 'Red is worse than giving the hand up, grey is the same, green is better'],
  deal: ['the hand\'s EV counted from the deal, with the blinds and antes it paid', 'Red loses, grey is 0, green wins'],
};

/** The scale under the grid: its colors, its marks and what they count. */
export function evLegend(bound, unit, zero = 'fold') {
  const marks = [-1, -0.5, 0, 0.5, 1];
  const say = t => (t ? (bound < 1 ? evExact : evText)(evAt(t, bound)) : '0');
  const colors = Array.from({ length: 17 }, (_, i) => evColor(evAt(i / 8 - 1, bound), bound));
  return `<span class="key pfl-ev-key"><span class="pfl-ev-scale" role="img"
      aria-label="${ZEROS[zero][1]}. The ends are ${say(-1)} and ${say(1)} ${esc(unit)}.">
      <i style="background:linear-gradient(90deg,${colors.join(',')})"></i>${
      marks.map(t => `<b style="left:${(t + 1) * 50}%">${say(t)}</b>`).join('')}</span>${esc(unit)}</span>` +
    `<span class="key dim">\u00b7 number = ${ZEROS[zero][0]} \u00b7 bar height = how much of the hand is still in the range</span>`;
}

/** A hand's tip: its EV, then how often it takes each action and what that is
 *  worth. `{ tip, html }`: plain text, and the aligned table for tooltip.js. */
export function evTip({ label, hand, reach, actions, freqs, evs, unit }) {
  const bb = unit === 'ICM bb' ? unit : 'bb'; // the scale says the rest once
  const worth = ev => (Number.isFinite(ev) ? `${evExact(ev)} ${bb}` : '\u2014');
  const own = Number.isFinite(hand) ? worth(hand) : 'no EV here';
  const part = reach < 0.995 ? `${(reach * 100).toFixed(0)}% of combos still in range` : '';
  const rows = actions.map((a, k) => [actionText(a), `${(freqs[k] * 100).toFixed(1)}%`, worth(evs[k])]);
  const cue = Number.isFinite(hand) && evs.some(Number.isFinite) ? 'Action EVs assume best play after.' : '';
  return {
    tip: `${label}: ${own}${part ? ` \u2014 ${part}` : ''}\n` +
      rows.map(([what, often, ev]) => `${what}: ${ev}  (${often})`).join('\n') +
      (cue ? `\n${cue}` : ''),
    html: `<b>${esc(label)}</b> ${esc(own)}${part ? ` <span class="dim">${part}</span>` : ''}` +
      `<div class="tip-rows ev">${rows.flat().map(x => `<span>${esc(x)}</span>`).join('')}</div>` +
      (cue ? `<div class="dim">${cue}</div>` : ''),
  };
}

// ----- whose EVs they are -----

/** The line that leads to a view, as the server takes it. */
export const pathOf = view => view.history.slice(0, -1).map(step => step.chosen);

/** Names the strategy a reply belongs to: the game, its edits and its round. */
const strategyOf = p => `${lockStamp(p)}/${p?.published_iteration}`;

// ----- the page -----

/**
 * `seg` holds the Strategy and EV buttons (`data-v`), `note` the words beside
 * them for when there are no EVs, `cells` the grid's 169 cells. `context()`
 * gives what the page knows now: the server's `level`, `charts` (the pre-solved
 * charts are on screen, which have no EVs), `running` and the built game's
 * `cfg`. `repaint` paints the strategy, its legend and then calls `show` again;
 * `resync` reads the decision again when an answer turns out to be about
 * another strategy, or there is none.
 */
export function createEvGrid({ seg, note, grid, legend, cells, api, context, repaint, resync }) {
  let on = false;
  let shown = null;    // the decision on screen that can have EVs
  let asking = false;
  let failed = null;   // { key, text }: the last question without an answer
  const kept = new Map();
  const buttons = [...(seg?.querySelectorAll('button') || [])];
  const keyOf = view => `${strategyOf(view.publication)}/${pathOf(view).join('.')}`;

  /** Called when the page has painted a view's strategy (null: no grid). */
  function show(view) {
    const { level, charts } = context();
    const can = view?.kind === 'action' && !!view.strategy && !charts && level >= EV_SERVER_LEVEL;
    shown = can ? view : null;
    seg?.classList.toggle('hidden', !can);
    for (const b of buttons) {
      const active = (b.dataset.v === 'ev') === on;
      b.classList.toggle('active', active);
      b.setAttribute('aria-pressed', String(active));
    }
    note.textContent = '';
    if (can && on) paint();
  }

  function paint() {
    const view = shown, key = keyOf(view), got = kept.get(key), { running, cfg } = context();
    // a hand the strategy view leaves out of the range stays as it is there
    const here = cells.map((cell, i) => (cell.classList.contains('empty') ? -1 : classAt(Math.floor(i / 13), i % 13)));
    const unit = evUnit(cfg), folds = got && (got.zero ?? foldEvs(view, got.evs, unit));
    const from = (ev, h) => (folds && Number.isFinite(ev) ? ev - folds[h] : ev);
    const evs = here.map(h => from(got?.hand[h], h));
    const bound = evBound(evs);
    cells.forEach((cell, i) => {
      const h = here[i], color = evColor(evs[i], bound), bars = cell.querySelector('.bars');
      bars.innerHTML = color ? `<div style="width:100%;background:${color}"></div>` : '';
      bars.style.opacity = color ? 1 : 0;
      cell.querySelector('.sub').textContent = evText(evs[i]);
      if (h < 0 || !got || got.note) return;
      const each = row => view.actions.map((_, k) => row[k * HANDS + h]);
      const { tip, html } = evTip({ label: cell.querySelector('.tag').textContent, hand: evs[i], reach: view.reach[h],
        actions: view.actions, freqs: each(view.strategy), evs: each(got.evs).map(ev => from(ev, h)), unit });
      cell.dataset.tip = tip;
      cell.dataset.tipHtml = html;
    });
    paintGridText(grid);
    const priced = evs.some(Number.isFinite), stuck = failed?.key === key;
    const zero = !folds ? 'deal' : view.actions.some(a => a.kind === 'fold') ? 'fold' : 'give up';
    legend.innerHTML = priced ? evLegend(bound, unit, zero) : '';
    note.textContent = priced ? '' : got ? got.note || 'No EVs here: the other players almost never take this line.'
      : running ? 'EVs come when the solve stops.'
        : stuck ? failed.text : 'Working out the EVs\u2026';
    if (!got && !running && !stuck) ask();
  }

  // One question at a time. Each holds the solver while it is worked out, and
  // the page's own reads would wait behind a queue of them. The answer is for
  // the decision that was asked about; the one on screen by then is next. No
  // answer and no error: the server gave way to a click, a solve or another
  // window. That is no failure, so the decision is asked about again, now or
  // when the player comes back to it.
  async function ask() {
    if (asking) return;
    asking = true;
    const view = shown, key = keyOf(view);
    let out = null, error = null;
    try { out = await api.pfActionEvs(pathOf(view), context().level >= GIVES_WAY_LEVEL ? { give_way: true } : undefined); } catch (e) { error = e; }
    asking = false;
    const gaveWay = !out && !error;
    const same = !!out && strategyOf(out.publication) === strategyOf(view.publication);
    if (same && Array.isArray(out.hand)) {
      if (kept.size >= KEEP) kept.delete(kept.keys().next().value);
      kept.set(key, { hand: out.hand, evs: out.evs, zero: out.zero, note: out.note });
    } else if (!gaveWay) {
      failed = { key, text: `Could not work out the EVs${error ? ` (${error.detail || error.message})` : ''}. Click EV to try again.` };
    }
    if (!shown || !on) return;
    // no answer, or one about another strategy: the page may be behind the game
    if (same || keyOf(shown) !== key) paint();
    else if (gaveWay) setTimeout(() => { if (shown && on) paint(); }, ASK_AGAIN);
    else resync();
  }

  function set(next) {
    if (on === next && !failed) return;
    on = next;
    failed = null;
    if (shown) repaint();
  }
  for (const b of buttons) b.addEventListener('click', () => set(b.dataset.v === 'ev'));

  return { show, leave: () => set(false) };
}
