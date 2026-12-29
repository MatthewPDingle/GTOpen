// OTHER BET SIZES — Browse's box at a decision: solve on from here with other
// sizes for the player to act, compare them with the loaded solve, and show
// one of them on the same page (browse.js `showSizes`), with one step back.
//
// The ranges that get to the decision stay as in the solve, so this compares
// sizes at this decision. It says nothing about how exploitable the whole
// game would be with them, and the box says so.
//
// On the turn and the river an open box compares the usual sizes by itself
// when a decision takes only a moment (the server knows: `by_itself`).
//
// What was compared is kept by decision until the solve or a lock changes, so
// a step away and back loses nothing. The server holds the solves of its
// newest request only: SHOW has a size it let go of solved again.

import { api } from './api.js';

const esc = s => String(s).replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** The first server that compares sizes (see version.js). */
export const SIZES_LEVEL = 61;
export const THREE_SIZES_LEVEL = 76;
/** With three players and a player model on. */
export const THREE_MODELS_LEVEL = 81;
export const canResize = (players, level) =>
  (players === 2 && level >= SIZES_LEVEL) || (players === 3 && level >= THREE_SIZES_LEVEL);
/** What the box compares until something else is typed, % of the pot. */
export const USUAL = '25 33 50 75 125';
/** Rest on a decision this long before the box starts by itself, and ask this
 *  often how far it is (ms). */
const REST = 700, POLL = 400;
const STORE = 'gtopen.sizesOpen';

/** What was typed as menus, one solve each: a space or a comma parts them, a
 *  plus puts sizes into one menu ("33+75"). null when it cannot be read. */
export function readMenus(text) {
  const out = [];
  for (const word of String(text).toLowerCase().replace(/%/g, '').replace(/\s*\+\s*/g, '+').split(/[\s,;]+/).filter(Boolean)) {
    const sizes = word.split('+');
    if (!sizes.every(s => /^(a|all-?in|\d+(\.\d+)?x?)$/.test(s) && !/^0+(\.0*)?x?$/.test(s))) return null;
    const menu = sizes.join(' ');
    if (!out.includes(menu)) out.push(menu);
  }
  return out.length ? out : null;
}

/** "33 75" as "33% + 75%", "a" as "all-in", "2.5x" as it is. */
export function menuName(menu) {
  return menu.split(' ').map(s => /^a/.test(s) ? 'all-in' : /x$/.test(s) ? s : `${s}%`).join(' + ');
}

/** A row's name: menus that come to the same bet here share one row. */
const rowName = row => [row.menu, ...(row.same || [])].map(menuName).join(' / ');

const chips = x => (Math.abs(x) >= 100 ? x.toFixed(1) : x.toFixed(2));
const signed = x => `${x >= 0 ? '+' : '\u2212'}${chips(Math.abs(x))}`;

/** Against the loaded solve: { text, level }. `level` when the two are closer
 *  than their solves can tell. */
export function against(st, row) {
  const d = row.ev - st.ev;
  const level = Math.abs(d) <= row.gap + st.gap;
  return { text: level ? 'about the same' : signed(d), level };
}

/** One sentence on what the comparison says; '' while there is too little. */
export function verdict(st, who) {
  const rows = st.rows || [];
  if (st.running || st.best == null || !rows.length) return '';
  const best = rows[st.best], ties = rows.filter(r => r.tie);
  const vs = against(st, best);
  const over = vs.level ? 'no better than the sizes in the solve'
    : best.ev > st.ev ? `${chips(best.ev - st.ev)} better for ${who} than the sizes in the solve`
      : `${chips(st.ev - best.ev)} worse for ${who} than the sizes in the solve`;
  if (rows.length === 1) return `${rowName(best)} is ${over}.`;
  if (ties.length === rows.length - 1) return `These sizes are too close to tell apart. ${rowName(best)} came out highest: ${over}.`;
  const also = ties.length ? ` (${ties.map(rowName).join(', ')} too close to tell apart from it)` : '';
  return `Best here: ${rowName(best)}${also}, ${over}.`;
}

function sizesTip(three, level) {
  const more = level >= THREE_SIZES_LEVEL;
  return 'Solves on from this decision with other sizes for the player to act, one solve per menu. ' +
    'Put a plus between sizes to give both at once (33+75), "a" is all-in, 3x is a raise to three times the bet. ' +
    `${three ? 'All three players' : 'Both players'} keep the ranges they bring here, and later decisions keep the sizes from Setup. ` +
    'So it compares sizes at this decision, not the whole game with them. Your solve stays as it is.' +
    (more ? ' Locks stay as you set them: keep the bet that leads to a locked decision in every menu.' : '') +
    (level >= (three ? THREE_MODELS_LEVEL : THREE_SIZES_LEVEL) ? ' A player model answers each size at its price. The sizes in the solve are then solved here again in the same way, so their EV can differ from the one in Browse.' : '');
}

/** The box for the loaded solve. `ctx`: posLabel(p); running(), the
 *  solve itself runs; onScreen(); show(at) and back(), a solved menu on the
 *  page and the solve again; reread(), the decision on screen once more. */
export function initResize(el, ctx) {
  // the decision on screen; what was compared there (`st`, the server's answer
  // so far); a row that is being solved again to be shown (`again`); the row
  // on the page (`shown`), and whether the page has gone on from it (`away`).
  // `asked` counts the requests: an older one finds another number and ends.
  // `due`: it has yet to start by itself here.
  const S = { key: '', view: null, path: null, st: null, again: null, error: '', shown: null, away: false,
    text: USUAL, open: false, itself: false, asked: 0, rest: null, due: false, was: false, html: '' };
  const kept = new Map(); // what was compared, by decision
  try { S.open = localStorage.getItem(STORE) === '1'; } catch { /* storage off */ }

  const raises = view => view.actions.some(a => a.kind === 'fold');
  const sizable = view => view?.node_type === 'action' &&
    (view.players.length === 2 || (view.players.length === 3 && view.solve && view.state)) &&
    (view.players[view.player].hands || []).some(h => h.reach > 1e-9);
  /** The request that is worked on, as far as its last answer. */
  const runs = () => S.again || (S.st?.running ? S.st : null);
  /** Numbers of the solve as `view` was read from it: no solve and no lock
   *  since (the server names both, `state`). */
  const fits = (st, view) => !!st && st.state === view.state;

  /** Browse shows a decision of the solve (null: nothing to size there). */
  function update(view, path) {
    const key = view && sizable(view) ? `${view.solve}${JSON.stringify(path)}` : '';
    // the same one read again: work goes on, the server ends it when it has to
    if (key && key === S.key && (!S.st || S.st.running || fits(S.st, view))) {
      S.view = view;
      paint();
      if (S.due) byItself();
      return;
    }
    leave();
    const st = kept.get(key);
    Object.assign(S, { key, view: key ? view : null, path: key ? path.slice() : null, st: key && fits(st, view) ? st : null });
    paint();
    byItself();
  }

  /** Away from the decision: the work there ends and what is done is kept. Of
   *  a comparison nobody pressed for only a whole one: it starts again. */
  function leave() {
    noRest();
    S.asked++;
    const id = runs()?.id;
    if (id) api.resizeStop(id).catch(() => {});
    if (S.st?.rows.length && !(S.st.running && S.itself)) kept.set(S.key, { ...S.st, running: false });
    Object.assign(S, { st: null, again: null, error: '', shown: null, away: false });
  }

  /** On the turn and river the open box starts by itself after a rest, once
   *  somebody can see it. */
  function byItself() {
    noRest();
    if (!S.open || !S.key || S.st || S.view.street === 0 || ctx.running()) return;
    S.due = true;
    S.rest = setTimeout(() => {
      const menus = readMenus(S.text);
      if (menus && !document.hidden && ctx.onScreen()) compare(menus, true);
    }, REST);
  }
  const noRest = () => { clearTimeout(S.rest); S.due = false; };
  document.addEventListener('visibilitychange', () => { if (S.due) byItself(); });

  /** Compare `menus` here; `itself`: nobody pressed for it. */
  function compare(menus, itself = false) {
    if (!menus) {
      S.error = 'Give sizes in percent of the pot, like 33 75 or 33+75.';
      paint();
      return;
    }
    S.itself = itself;
    ask(menus, st => { S.st = st; }, itself);
  }

  /** Have `menus` solved. `put` gets each answer until it is over (null: there
   *  is nothing); the last one comes back when all of it was solved. */
  async function ask(menus, put, itself = false) {
    noRest();
    const mine = ++S.asked;
    S.error = '';
    if (!itself) {
      put({ running: true, rows: [], menus });
      if (S.shown != null) { S.shown = null; ctx.back(); } // the server lets go of what is on the page
      paint();
    }
    let st = null, why = '';
    try {
      const { id } = st = await api.resize({ path: S.path, solve: S.view.solve, menus, by_itself: itself });
      // the grid is from before a solve or a lock that this page has not seen
      if (id && mine === S.asked && !fits(st, S.view)) ctx.reread();
      while (id && mine === S.asked) {
        put(st);
        paint();
        if (!st.running) break;
        await new Promise(r => setTimeout(r, POLL));
        const now = await api.resizeStatus().catch(() => st); // (busy: ask again)
        if (now.id !== id) {
          why = now.id ? 'Another window asked for something else, so this ended.' : 'The solve has changed, so this ended.';
          st = now.id ? { ...st, running: false } : null;
          break;
        }
        st = now;
      }
      if (mine !== S.asked) {
        if (id) api.resizeStop(id).catch(() => {});
        return null;
      }
      why ||= st?.error || '';
    } catch (e) {
      if (mine !== S.asked) return null;
      why = e.detail || e.message;
      st = null;
    }
    // unasked it came to nothing (too much to start, or it had to make way):
    // the button is there
    const any = !!st?.rows.length && !(why && itself);
    put(any ? st : null);
    S.error = itself ? '' : why;
    paint();
    return any && !why ? st : null;
  }

  async function stop() {
    const id = runs()?.id, mine = ++S.asked;
    if (S.again) S.again = null;
    else S.st = S.st.rows.length ? { ...S.st, running: false } : null;
    paint();
    if (!id) return; // still being read: `ask` ends it when its number comes
    const st = await api.resizeStop(id).catch(() => null);
    // a size that was done since the last answer
    if (mine === S.asked && st?.id === id && (S.st ? S.st.id === id : st.rows.length)) { S.st = st; paint(); }
  }

  /** Put a solved menu on the page; one the server let go of is solved again. */
  async function show(i) {
    const row = S.st.rows[i], mine = S.asked;
    const held = (await api.resizeStatus().catch(() => null))?.id;
    if (mine !== S.asked) return;
    let at = null;
    if (held && held === row.again) at = { id: held, row: 0 };
    else if (held && held === S.st.id && row.kept) at = { id: held, row: i };
    else if (!runs()) {
      const st = await ask([row.menu], now => { S.again = now?.running ? { ...now, i } : null; });
      if (!st) return;
      row.again = st.id;
      at = { id: st.id, row: 0 };
    }
    if (at) ctx.show({ ...at, i, path: S.path, name: `${ctx.posLabel(S.view.player)} ${raises(S.view) ? 'raises' : 'bets'} ${menuName(row.menu)}` });
  }

  /** The page shows row `i`, at this decision or (`away`) further down its
   *  tree; null: the loaded solve again. */
  function showing(i, away = false) { S.shown = i; S.away = away; paint(); }

  function progressHtml(run) {
    const n = run.menus.length, k = Math.min((run.at ?? 0) + 1, n);
    const how = run.exploit_pct != null ? `: accurate to ${run.exploit_pct.toFixed(2)}% of the pot, going to ${run.target_pct}%` : '';
    const doing = run.answering ? 'answering the model at' : 'solving';
    const what = run.own_again ? 'the sizes in the solve, to compare with' : `${esc(menuName(run.menus[k - 1]))}${n > 1 ? ` (${k}/${n})` : ''}`;
    return `${doing} ${what}${how}` +
      (n > 1 ? `<div class="bsb-bar" role="progressbar" aria-label="Sizes solved" aria-valuemin="0" aria-valuemax="${n}" aria-valuenow="${k - 1}"><i style="width:${(100 * (k - 1) / n).toFixed(1)}%"></i></div>` : '');
  }

  function rowsHtml() {
    const st = S.st, busy = runs();
    const share = freqs => freqs.map(f => `${(f * 100).toFixed(0)}%`).join(' + ') || '0%';
    const line = (name, bets, ev, vs, button, cls = '') =>
      `<tr class="${cls}"><th scope="row">${name}</th><td>${ev}</td><td>${vs}</td><td>${share(bets.freqs)}</td><td>${button}</td></tr>`;
    const tip = bets => (bets.actions.length ? ` data-tip="${esc(bets.actions.join(', '))}"` : '');
    let html = '<table class="rz-table"><thead><tr><th scope="col">size</th><th scope="col">EV</th><th scope="col">vs solve</th>' +
      `<th scope="col">${raises(S.view) ? 'raises' : 'bets'}</th><th></th></tr></thead><tbody>` +
      line(`<span${tip(st.own)}>in the solve</span>`, st.own, chips(st.ev), '', '', 'rz-own');
    const parted = !st.running && st.rows.some((r, i) => i !== st.best && !r.tie); // else none is the best
    st.rows.forEach((r, i) => {
      const vs = against(st, r);
      const best = parted && i === st.best;
      const note = best ? ' <b class="rz-best">best</b>' : r.tie && parted ? ' <span class="dim">level</span>' : '';
      const same = r.same?.length ? ' <span class="dim">same bet</span>' : '';
      // one that is held can be looked at while the next is solved
      const off = busy && !(r.kept && !S.again);
      html += line(`<span${tip(r)}>${esc(rowName(r))}</span>${same}${note}`, r, chips(r.ev),
        vs.level ? `<span class="dim">${vs.text}</span>` : vs.text,
        S.shown === i ? '<span class="dim">shown</span>' : S.again?.i === i ? '<span class="dim">solving</span>'
          : `<button type="button" class="btn ghost xs" data-show="${i}" ${off ? 'disabled' : ''} aria-label="show ${esc(rowName(r))} on the page">SHOW</button>`,
        best ? 'rz-top' : '');
    });
    return `${html}</tbody></table>`;
  }

  function paint() {
    if (!S.key || S.away) { el.innerHTML = ''; el.classList.add('hidden'); S.html = ''; return; }
    el.classList.remove('hidden');
    const st = S.st, run = runs(), who = ctx.posLabel(S.view.player), solving = ctx.running();
    let body = '';
    if (S.open) {
      body = `<div class="bs-browse-row"><label>sizes % pot <input type="text" id="rz-sizes" value="${esc(S.text)}" inputmode="text" autocomplete="off" spellcheck="false"></label>` +
        (run ? '<button type="button" class="btn danger xs" id="rz-go">STOP</button>'
          : `<button type="button" class="btn xs" id="rz-go" ${solving ? 'disabled' : ''}>COMPARE</button>`) + '</div>';
      if (solving) body += '<div class="dim rz-note">A solve is running. Other bet sizes can be compared when it stops or finishes.</div>';
      if (run) body += '<div class="mono dim rz-note" id="rz-run"></div>';
      if (S.error) body += `<div class="bs-error" role="alert">${esc(S.error)}</div>`;
      if (st?.rows.length) {
        const says = verdict(st, who);
        body += rowsHtml() + (says ? `<div class="rz-says">${esc(says)}</div>` : '');
      }
    }
    const html = `<div class="bs-browse-head"><button type="button" class="lock-toggle rz-toggle" id="rz-toggle" aria-expanded="${S.open}"><span class="lock-caret" aria-hidden="true">▸</span><b>Other bet sizes</b></button>` +
      ` <span class="dim">${esc(who)}'s ${raises(S.view) ? 'raise' : 'bet'} here${st?.model ? ' with the player model' : ''}</span>` +
      ` <button type="button" class="info-dot" data-tip-click aria-label="How other bet sizes are compared" data-tip="${esc(sizesTip(S.view.players.length === 3, ctx.level?.()))}">?</button></div>${body}`;
    const get = q => el.querySelector(q);
    // asked again and again while it runs: only what is new is drawn, so the
    // cursor, the control the keyboard is on and an open tip stay
    if (html !== S.html) {
      const on = document.activeElement, typing = on?.id === 'rz-sizes' ? [on.selectionStart, on.selectionEnd] : null;
      const focus = /^rz-/.test(on?.id || '') ? `#${on.id}` : on?.dataset?.show ? `[data-show="${on.dataset.show}"]` : null;
      S.html = html;
      el.innerHTML = html;
      el.classList.toggle('open', S.open);
      if (focus) get(focus)?.focus({ preventScroll: true });
      const input = get('#rz-sizes');
      if (typing && input) input.setSelectionRange(...typing);
      input?.addEventListener('input', () => { S.text = input.value; noRest(); });
      input?.addEventListener('keydown', e => { if (e.key === 'Enter' && !runs() && !ctx.running()) compare(readMenus(S.text)); });
      get('#rz-go')?.addEventListener('click', () => (runs() ? stop() : compare(readMenus(S.text))));
      el.querySelectorAll('[data-show]').forEach(b => b.addEventListener('click', () => show(+b.dataset.show)));
      get('#rz-toggle').addEventListener('click', toggle);
    }
    const line = get('#rz-run');
    if (run && line) line.innerHTML = progressHtml(run);
  }

  function toggle() {
    S.open = !S.open;
    try { localStorage.setItem(STORE, S.open ? '1' : '0'); } catch { /* storage off */ }
    if (!S.open && runs()) stop();
    paint();
    byItself();
  }

  /** The solve itself started or ended. */
  function sync() {
    const now = ctx.running();
    if (now === S.was) return;
    S.was = now;
    if (now) {
      // what was compared, and what is on the page, is of the solve before
      const back = S.shown != null;
      leave();
      kept.clear();
      if (back) ctx.back();
    } else byItself();
    paint();
  }

  return { update, showing, sync };
}
