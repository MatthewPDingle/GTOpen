// Browse on a phone: the line, the hand grid, the hand that was tapped and the
// actions stand on one screen, and nothing scrolls (the owner's pick,
// 2027-01-02, from three layouts). Everything else of Browse opens over it
// from the button with the three dots, one thing at a time.
//
// It is the same Browse: browse.js reads and paints the decision, and the parts
// of the desktop page are used as they are. css/phone.css lays them out, and
// this file
//  - fills what only a phone has: the board and the pot in the bar, the hand
//    under the grid and the actions (`paint`, after anything was painted);
//  - shows one part of the page at a time as a sheet (`open`). One that changes
//    the grid (SPLIT) stands under it, the others lie over it;
//  - puts a few elements in another place while the phone's page is on (`moved`).
// Test: node tools/test_phone_browse.mjs

import { cellInfo } from './cards.js';
import { cardChip, compactAction, fmt, shortAction } from './browse.js';
import { rangeStats } from './range_compare.js';
import { wasText } from './without_locks.js';

const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** A share in the room under the grid: 76%, and never 0% or 100% for what happens. */
export const roughPct = x => (x > 0 && x < 0.005 ? '<1%' : x < 1 && x >= 0.995 ? '>99%' : `${Math.round(x * 100)}%`);

/** The sheets that change what the grid shows: they leave it in sight. */
const SPLIT = new Set(['filters', 'why', 'compare', 'lock']);

/** What the button with the three dots offers: the sheet, its name and what it
 *  is for. `off` says why it has nothing to show here, '' when it has. */
export const TOOLS = [
  { part: 'graph', name: 'Equity graph', says: 'how strong each range is' },
  { part: 'filters', name: 'Filters', says: 'pairs, draws, suits, one action' },
  { part: 'why', name: 'Why', says: 'the reasons, by kind of hand', off: b => (b.np === 4 ? 'not with four players' : '') },
  { part: 'compare', name: 'Compare', says: 'the ranges side by side' },
  { part: 'blockers', name: 'Blockers', says: 'what each card changes' },
  { part: 'runouts', name: 'Runouts', says: 'one hand on every card',
    off: b => (b.runoutsShow() ? '' : b.np > 2 ? 'two players only' : b.view.board.length === 5 ? 'no card to come' : !b.selectedCell ? 'tap a hand first' : 'not here') },
  { part: 'lock', name: 'Node locking', says: 'change how someone plays', needs: '.lock-panel, .lb-chip' },
  { part: 'further', name: 'Solve further', says: 'this line, more exactly', needs: '#subgame-browse:not(.hidden)', now: '.sg-summary' },
  { part: 'best', name: 'Find best size', says: 'for the bet here', needs: '#bestsize-browse:not(.hidden)', two: true },
  { part: 'sizes', name: 'Other bet sizes', says: 'compare them here', needs: '#resize-browse:not(.hidden)' },
  { part: 'drill', name: 'Drill here', says: 'practice this spot', needs: '.drill-here' },
];

/** The words under a tool's name, and whether it can be opened. */
export function toolState(tool, browser, find) {
  const off = tool.off?.(browser) ||
    (tool.needs && !find(tool.needs) ? (tool.two && browser.np > 2 ? 'two players only' : 'not at this point') : '');
  return { off: !!off, says: off || (tool.now && find(tool.now)?.textContent) || tool.says };
}

/** The buttons of the actions: [{ name, size, share, was, color, tip }]. With
 *  more than three there is no room for the size, so a bet is named by it. */
export function actionButtons(actions, stats, colors, old = null) {
  const few = actions.length <= 3, percent = x => `${(x * 100).toFixed(1)}%`;
  return actions.map((a, k) => {
    const { share, ev } = stats[k], size = /\((\d+(?:\.\d+)?%)\)\s*$/.exec(a.label)?.[1] || '';
    return {
      name: few ? shortAction(a.label) : compactAction(a), size: few ? size : '',
      share: percent(share).slice(0, -1), was: old ? wasText(old[k].share, share, percent) : '', color: colors[k],
      tip: `${a.label}: taken ${percent(share)} of the time here, average EV ${ev != null ? fmt(ev) : '—'}. A tap goes to what happens after it.`,
    };
  });
}

export function initPhoneBrowse(browser, { onPhone }) {
  const $ = id => document.getElementById(id);
  const view = $('view-browse'), sheet = view.querySelector('.browse-right'), head = $('phone-head'), tools = $('phone-tools');
  const hand = $('phone-hand'), now = $('phone-hand-now'), dock = $('phone-acts'), line = $('history-bar');
  tools.innerHTML = '<div class="pt-list"></div><div class="pt-foot"></div>';
  const [list, foot] = tools.children;

  let on = false, part = null, fromTools = false, wantsWhy = false, due = false, seen = null;

  // ---- elements that stand somewhere else on a phone ----

  const moved = [
    ...[...view.querySelectorAll('.view-menu-wrap')].map(el => [el, foot]),
    ...[browser.locksBar, $('villain-locks'), $('trust-panel')].map(el => [el, $('action-list'), 'before']),
    [browser.els.legend, now, 'after'],
  ].map(([el, at, how = 'append']) => ({ el, at, how, home: document.createComment('') }));
  // tips that speak of the mouse or of a part that is elsewhere here
  const tips = [
    [line, 'Each box is one decision, and the name on it is the player who acts there. Tap one to go back to it. Tap a turn or river card to change it. A padlock marks a locked decision. Slide it sideways when it is long.'],
    [browser.els.legend, 'What the colors of the grid mean. Tap a hand for its numbers.'],
  ].map(([el, tip]) => [el, [el.dataset.tip, tip]]);

  // ---- painting ----

  /** Writes `html` only when it changed: a place that scrolls stays put. */
  const write = (el, html) => {
    if (el._html === html) return false;
    el._html = html;
    el.innerHTML = html;
    return true;
  };

  function paintBar(v) {
    const board = v?.board || [];
    if ($('phone-board').dataset.cards !== board.join('')) {
      $('phone-board').dataset.cards = board.join('');
      $('phone-board').setAttribute('aria-label', `Board ${board.join(' ')}`);
      $('phone-board').replaceChildren(...board.map(c => cardChip(c, 'bcard mini')));
    }
    write($('phone-pot'), v ? `<span>pot </span><b>${fmt(v.pot)}</b>` : '');
  }

  /** What limits the hands on show, with the button that ends it. */
  function limitHtml() {
    const one = browser.mode !== 'why' && browser.actionFilter != null ? browser.view.actions?.[browser.actionFilter] : null;
    const share = browser.filterShare()?.share;
    const says = browser.locksOff ? 'The play from before your locks.'
      : [one && `Only ${shortAction(one.label).toLowerCase()}.`, share != null && `Filters leave ${(share * 100).toFixed(share < 0.1 ? 1 : 0)}% of the range.`].filter(Boolean).join(' ');
    return says ? `<div class="ph-limit"><span>${esc(says)}</span><button type="button" class="btn ghost xs" data-clear>${browser.locksOff ? 'LOCKS ON' : 'SHOW ALL'}</button></div>` : '';
  }

  /** No hand tapped: both ranges in numbers. */
  function rangesHtml() {
    const v = browser.view, { tip, pots } = browser.eqrTerms();
    const dot = v.ev_skipped ? `<button type="button" class="info-dot" aria-label="Why some EVs are missing here" data-tip="${esc(browser.evSkippedTip())}">?</button>` : '';
    return `<table class="ph-ranges" data-tip="${esc(tip)}"><tr><th></th><th>EV${dot}</th><th>equity</th><th>EQR</th><th>combos</th></tr>` +
      browser.everyPlayer().map(p => {
        const { ev, eq, eqr, combos } = rangeStats(v.players[p].hands, pots[p]);
        return `<tr${browser.isLive(p) ? '' : ' class="out"'}><th>${esc(browser.posLabel(p))}</th><td>${ev != null ? fmt(ev) : '—'}</td>` +
          `<td>${eq != null ? `${(eq * 100).toFixed(1)}%` : '—'}</td><td>${eqr != null ? `${Math.round(eqr * 100)}%` : '—'}</td>` +
          `<td>${browser.isLive(p) ? combos.toFixed(1) : 'folded'}</td></tr>`;
      }).join('') + '</table><p class="ph-hint">Tap a hand for its numbers.</p>';
  }

  /** The reasons of the tapped hand in one line each, in WHY. */
  function reasonsHtml(i, j) {
    const wait = browser.whyWaitNote();
    if (wait) return `<div class="ph-wait">${esc(wait)}</div>`;
    const split = browser.whySplit(i, j);
    if (!split) return '';
    const { rows, type, net } = split, v = browser.why.verbs;
    return `<div class="ph-why">${type ? `<b class="ty">${type}</b>` : ''}` +
      rows.map(r => `<span class="${r.amount > 0 ? '' : 'cost'}">${r.label} <b>${browser.whyNum(r.amount)}</b></span>`).join('') +
      `<span class="net">${esc(v.act)} − ${esc(v.base)} <b>${browser.whyNum(net)}</b></span></div>`;
  }

  /** The tapped hand: how often it takes each action, its EV and equity, and
   *  under that each combo (in WHY its reasons). */
  function handHtml(i, j) {
    const name = `<b class="ph-name">${cellInfo(i, j).label}</b>`;
    const all = browser.cellHandData(i, j, { reply: true }), agg = browser.cellAgg(i, j, browser.player);
    if (!(agg.reach > 1e-9)) {
      const hidden = all.cand.some(([h]) => h.reach > 1e-9);
      return `<div class="ph-row">${name}<span class="ph-wait">${hidden ? 'Your filters leave this hand out.' : 'This hand does not get here.'}</span></div>`;
    }
    const num = (text, says, color = '') => `<span class="ph-num"><b>${text}</b><small>${color && `<i style="background:${color}"></i>`}${esc(says)}</small></span>`;
    const taken = strat => strat.map((f, k) => [f, k]).reverse().filter(([f]) => f >= 0.0005);
    // there is room for three actions: the ones it takes most (the sheet has them all)
    const least = [...agg.strat || []].sort((a, b) => b - a)[2] ?? 0;
    const mix = agg.strat ? taken(agg.strat).filter(([f]) => f >= least).slice(0, 3)
      .map(([f, k]) => num(roughPct(f), compactAction(all.acts[k]), all.colors[k])).join('') : '';
    const worth = (agg.ev != null ? num(fmt(agg.ev), all.best ? 'gain' : 'EV') : '') +
      (agg.eq != null ? num(roughPct(agg.eq), 'equity') : '');
    const bars = all.isActor && !all.val;
    const combos = all.cand.filter(([h]) => h.reach > 1e-9).map(([h, a, b, match]) =>
      `<span class="ph-combo${!match || h.reach < all.minReach ? ' fdim' : ''}">${browser.comboNameHtml(a, b)}` +
      (bars && h.strategy ? `<i class="bar">${taken(h.strategy).map(([f, k]) => `<i style="flex:${f};background:${all.colors[k]}"></i>`).join('')}</i>`
        : `<b>${browser.mode === 'eq' ? (h.eq != null ? `${(h.eq * 100).toFixed(1)}%` : '—') : h.ev != null ? fmt(h.ev) : '—'}</b>`) + '</span>');
    return `<div class="ph-row">${name}<span class="ph-nums">${mix}</span>${worth}<button type="button" class="ph-up" data-open aria-label="More about ${cellInfo(i, j).label}">▲</button></div>` +
      (browser.mode === 'why' ? reasonsHtml(i, j) : `<div class="ph-combos${combos.length > 6 ? ' cols3' : ''}">${combos.join('')}</div>`);
  }

  function paintHand(v) {
    const cell = v && browser.selectedCell, exploit = browser.mode === 'exploit';
    hand.classList.toggle('picked', !!cell);
    // the key of the colours, where the action buttons are not the key already
    hand.classList.toggle('key', !!v && !cell && (browser.mode !== 'strategy' || v.player !== browser.player) && !browser.locksOff);
    if (!v) { write(now, ''); return; }
    let body = '';
    if (cell) body = handHtml(...cell);
    else if (exploit) {
      const box = document.createElement('div');
      browser.renderExploitBanner(box);
      body = box.innerHTML;
    } else if (browser.mode !== 'why') body = rangesHtml();
    if (write(now, limitHtml() + body)) hand.scrollTop = 0;
  }

  function paintActions(v) {
    if (!v || v.node_type !== 'action') {
      const street = v?.node_type === 'chance' ? ['flop', 'turn', 'river'][v.street] : null;
      dock.style.removeProperty('--n');
      write(dock, !v ? '' : street ? `<button type="button" class="ph-deal" data-deal>Pick the ${street} card</button>` : `<div class="ph-end">${esc(browser.endWords())}</div>`);
      return;
    }
    const p = v.player, before = browser.mode === 'exploit' ? null : browser.compared();
    const buttons = actionButtons(v.actions, browser.actionStats(v, browser.handsFor(p)), browser.actionColors(),
      before && browser.actionStats(before, before.players[p].hands));
    const taken = browser.line[browser.path.length], why = browser.mode === 'why' && !browser.whyBlock() ? browser.whyTarget() : -1;
    dock.style.setProperty('--n', buttons.length > 4 ? Math.ceil(buttons.length / 2) : buttons.length);
    write(dock, buttons.map((a, k) =>
      `<button type="button" class="ph-act${taken?.type === 'action' && taken.index === k ? ' taken' : ''}" data-act="${k}" style="background:${a.color}" data-tip="${esc(a.tip)}">` +
      `<span>${esc(a.name)}${a.size ? ` <small>${a.size}</small>` : ''}</span>` +
      `<b>${a.was ? `<small>${a.was} → </small>` : ''}${a.share}<small>%</small>${k === why ? '<em>why</em>' : ''}</b></button>`).join(''));
  }

  /** At the deal the cards open from the line by themselves, once. */
  function paintDeal(v) {
    const at = v ? JSON.stringify(browser.viewPath) : null;
    if (at === seen) return;
    seen = at;
    // what was open over the grid was about the decision before
    if (part && !SPLIT.has(part)) close();
    if (v?.node_type === 'chance' && !part && browser.onScreen()) pickCard();
  }

  function pickCard() {
    const box = line.querySelector('.hist-deal.current');
    if (box && !browser.deckPop) browser.toggleDeck(box, browser.path.length, browser.view.street);
  }

  function paint() {
    const v = browser.view;
    paintBar(v);
    paintHand(v);
    paintActions(v);
    $('phone-more').classList.toggle('on', browser.lockCount() > 0 || browser.filtersActive());
    if (part) { if (part === 'hand' && !browser.selectedCell) close(); else paintHead(); }
    paintDeal(v);
  }

  // ---- the sheets ----

  function paintHead() {
    const tool = TOOLS.find(t => t.part === part), tab = sheet.querySelector(`.htab[data-v="${part}"]`);
    const name = part === 'hand' ? cellInfo(...browser.selectedCell).label : tool ? tool.name : 'More for this decision';
    const views = part === 'hand' && browser.whyShows() ? `<div class="seg">${[['', 'EACH COMBO'], ['1', 'WHY']]
      .map(([v, text]) => `<button type="button" data-why="${v}" class="${wantsWhy === !!v ? 'active' : ''}">${text}</button>`).join('')}</div>` : '';
    write(head, (fromTools && part !== 'tools' ? '<button type="button" class="ph-back" data-back aria-label="Back to the list">‹</button>' : '') +
      `<b>${esc(name)}</b>${tab ? `<button type="button" class="info-dot" aria-label="About ${esc(name)}" data-tip="${esc(tab.dataset.tip)}">?</button>` : ''}` +
      `${views}<button type="button" class="ph-x" data-close aria-label="Close">✕</button>`);
  }

  function paintTools() {
    list.innerHTML = TOOLS.map(tool => {
      const { off, says } = toolState(tool, browser, s => sheet.querySelector(s));
      return `<button type="button" data-tool="${tool.part}"${off ? ' disabled' : ''}>${esc(tool.name)}<small>${esc(says)}</small></button>`;
    }).join('');
  }

  /** The lock box takes the taps on the grid while it is open. */
  function lockBox(opened) {
    if (browser.lockOpen === opened && !browser.lockSel.size) return;
    browser.lockOpen = opened;
    browser.lockSel.clear();
    browser.lockDraft = null;
    if (!browser.view) return;
    browser.renderMatrix();
    browser.renderActions();
  }

  function open(which) {
    if (!browser.view) return;
    browser.closeDeck();
    if (which === 'drill') { close(); sheet.querySelector('.drill-here')?.click(); return; }
    part = which;
    if (which === 'tools' || which === 'hand') fromTools = which === 'tools';
    view.dataset.part = which;
    view.classList.toggle('split', SPLIT.has(which));
    sheet.scrollTop = 0;
    lockBox(which === 'lock');
    if (which === 'tools') paintTools();
    else if (which === 'graph') browser.drawEquityChart(); // it had no size before
    else if (which === 'sizes') $('rz-toggle')?.getAttribute('aria-expanded') === 'false' && $('rz-toggle').click();
    else if (sheet.querySelector(`.htab[data-v="${which}"]`) || which === 'hand') {
      browser.handsTab = which === 'hand' ? 'hands' : which;
      browser.renderHandsPanel();
    }
    paintHead();
  }

  function close() {
    if (!part) return;
    part = null;
    fromTools = false;
    delete view.dataset.part;
    view.classList.remove('split');
    browser.panelBusy = false; // the finger left the panel with it
    lockBox(false);
  }

  // ---- taps ----

  $('phone-more').addEventListener('click', () => open('tools'));
  $('phone-shade').addEventListener('click', close);
  head.addEventListener('click', e => {
    const b = e.target.closest('button');
    if (!b) return;
    if ('close' in b.dataset) close();
    else if ('back' in b.dataset) open('tools');
    else if ('why' in b.dataset) { wantsWhy = !!b.dataset.why; open('hand'); }
  });
  list.addEventListener('click', e => {
    const b = e.target.closest('[data-tool]');
    if (b) open(b.dataset.tool);
  });
  hand.addEventListener('click', e => {
    if (e.target.closest('[data-clear]')) {
      if (browser.locksOff) { browser.switchLocks(false); return; }
      browser.actionFilter = null;
      browser.filterCats.clear();
      browser.filterSuits.clear();
      browser.applyFilters();
      browser.renderActions();
      browser.renderLegend();
    } else if (browser.selectedCell && !e.target.closest('[data-tip]')) {
      wantsWhy = browser.mode === 'why' && browser.whyShows();
      open('hand');
    }
  });
  dock.addEventListener('click', e => {
    const b = e.target.closest('button');
    if (!b) return;
    if ('deal' in b.dataset) pickCard();
    else browser.takeAction(+b.dataset.act);
  });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') close(); });

  // ---- on and off ----

  const phone = {
    /** Something was painted: the phone's places follow once all of it is. */
    draw() {
      if (due) return;
      due = true;
      queueMicrotask(() => { due = false; if (on) paint(); });
    },
    get picks() { return part === 'lock'; },
    get wantsWhy() { return wantsWhy; },
  };
  onPhone(is => {
    if (is === on) return;
    close();
    on = is;
    browser.phone = is ? phone : null;
    browser.hoverCell = null;
    browser.hideHandPop();
    browser.closeDeck();
    for (const [el, tip] of tips) el.dataset.tip = tip[+is];
    for (const { el, at, how, home } of moved) {
      if (is) { el.replaceWith(home); at[how](el); } else home.replaceWith(el);
    }
    if (is) lockBox(false);
    phone.draw();
  });
}
