// OTHER BET SIZES — Browse's box at a decision: solve on from here with other
// sizes for the player to act, compare them with the loaded solve, and show
// one of them on the same page (browse.js `showSizes`), with one step back.
//
// CLOSER FROM HERE, above it, does the same with the sizes the solve has. A
// solve works on a line as often as it is played, so on a rare one its play
// can be rough. After a short rest at a decision the row says how rough, and
// only its button starts a solve.
//
// The ranges that get to the decision stay as in the solve, so this compares
// sizes at this decision. It says nothing about how exploitable the whole
// game would be with them, and the box says so.
//
// On the turn and the river an open box compares the usual sizes by itself
// when a decision takes only a moment (the server knows: `by_itself`).
//
// What was found out is kept by decision until the solve or a lock changes, so
// a step away and back loses nothing. The server holds the solves of its
// newest request only: SHOW has one it let go of solved again.

import { api } from './api.js';

const esc = s => String(s).replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** The first server that compares sizes, and the first that solves closer (see version.js). */
export const SIZES_LEVEL = 61, CLOSER_LEVEL = 74;
/** What the box compares until something else is typed, % of the pot. */
export const USUAL = '25 33 50 75 125';
/** Rest on a decision this long before anything starts by itself, and ask this
 *  often how far a solve is (ms). */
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

/** The loaded play is called rough over the first and fine up to the second
 *  (% of the pot here): Setup's accuracy for a quick look and for study. Up
 *  to the last there is nothing left to solve closer. */
const ROUGH = 0.5, FINE = 0.3, CLOSE = 0.1;
const percent = x => (x < 0.01 ? 'under 0.01%' : `${x.toFixed(x < 1 ? 2 : 1)}%`);
const off = (st, gap) => 100 * gap / st.pot;

/** How close the loaded solve plays from here on. */
export function closeness(st) {
  const pct = off(st, st.gap);
  const word = pct > ROUGH ? 'rough: ' : pct <= FINE ? 'fine: ' : '';
  return `The play here is ${word}${percent(pct)} of the pot from perfect play.`;
}

/** What a closer solve came to, beside the loaded one: its EV too, where the
 *  loaded one is off by more than the closer solve still can be. */
export function closer(st, who) {
  const row = st.rows[0];
  const ev = Math.abs(row.ev - st.ev) > row.gap ? ` ${who}'s EV here is ${chips(row.ev)}, was ${chips(st.ev)}.` : '';
  return `Now ${percent(off(st, row.gap))} of the pot from perfect play, was ${percent(off(st, st.gap))}.${ev}`;
}

export const CLOSER_TIP = 'A solve works on a line as often as it is played. So where a line is hardly ever played, the play in it can be rough, even in a solve that is close as a whole. ' +
  'This solves on from this decision with the same bet sizes, until the play here is within about 0.05% of the pot of perfect play. That is what a player could still gain from here on against the other\'s play. ' +
  'Both players keep the ranges they bring here in the solve, and your solve stays as it is. On the flop it can take some minutes. STOP ends it, and so does a step to another decision.';

export const FIXED_TIP = 'Solves on from this decision with other sizes for the player to act, one solve per size. ' +
  'Put a plus between sizes to give both at once (33+75), "a" is all-in, 3x is a raise to three times the bet. ' +
  'Both players keep the ranges they bring here in the solve, and everything after this decision keeps the sizes from Setup. ' +
  'So it compares sizes at this decision. It does not say how good the whole game would be with them: ' +
  'if a player used another size here, both would get here with other hands. Your solve stays as it is.';

/** The box for the loaded two-player solve. `ctx`: posLabel(p); running(), the
 *  solve itself runs; closes(), the server can solve closer; onScreen();
 *  show(at) and back(), what was solved on the page and the solve again;
 *  reread(), the decision on screen once more. */
export function initResize(el, ctx) {
  // the decision on screen; how close the solve plays it (`play`), what was
  // compared there (`st`) and what a closer solve came to (`near`), each the
  // server's answer so far; a row that is being solved again to be shown
  // (`again`); the row on the page (`shown`, or 'closer'), and whether the page
  // has gone on from it (`away`). `asked` counts the requests: an older one
  // finds another number and ends. `due`: what has yet to start by itself.
  const S = { key: '', view: null, path: null, play: null, st: null, near: null, again: null, error: '', wrong: '', shown: null, away: false,
    text: USUAL, open: false, itself: false, asked: 0, rest: null, due: null, look: null, was: false, html: '' };
  const kept = new Map(); // { play, st, near } by decision
  try { S.open = localStorage.getItem(STORE) === '1'; } catch { /* storage off */ }

  const raises = view => view.actions.some(a => a.kind === 'fold');
  const sizable = view => view?.node_type === 'action' &&
    (view.players[view.player].hands || []).some(h => h.reach > 1e-9);
  /** The request that is worked on, as far as its last answer. */
  const runs = () => S.again || [S.st, S.near].find(st => st?.running) || null;
  /** Numbers of the solve as `view` was read from it: no solve and no lock
   *  since (the server names both, `state`). */
  const fits = (st, view) => !!st && st.state === view.state;

  /** Browse shows a decision of the solve (null: nothing to size there). */
  function update(view, path) {
    const key = view && sizable(view) ? `${view.solve}${JSON.stringify(path)}` : '';
    // the same one read again: work goes on, the server ends it when it has to
    const stands = st => !st || st.running || fits(st, view);
    if (key && key === S.key && stands(S.st) && stands(S.near) && (runs() || stands(S.play))) {
      S.view = view;
      paint();
      if (S.due) byItself(S.due.only);
      return;
    }
    leave();
    const { play, st, near } = kept.get(key) || {}, now = st => (fits(st, view) ? st : null);
    Object.assign(S, { key, view: key ? view : null, path: key ? path.slice() : null, play: now(play), st: now(st), near: now(near) });
    paint();
    byItself();
  }

  /** Away from the decision: the work there ends and what is done is kept. Of
   *  a comparison nobody pressed for only a whole one: it starts again. */
  function leave() {
    noRest();
    S.asked++;
    S.look?.abort();
    const id = runs()?.id;
    if (id) api.resizeStop(id).catch(() => {});
    const done = st => (st?.rows.length ? { ...st, running: false } : null);
    if (S.key) kept.set(S.key, { play: S.play, st: S.st?.running && S.itself ? null : done(S.st), near: done(S.near) });
    Object.assign(S, { play: null, st: null, near: null, again: null, look: null, error: '', wrong: '', shown: null, away: false });
  }

  /** After a rest here, once somebody can see it: on the turn and river the
   *  sizes of the open box, and how close the solve plays. `only` the second
   *  while sizes are typed, and after something that was pressed for. */
  function byItself(only = false) {
    noRest();
    if (!S.key || ctx.running()) return;
    const sizes = !only && S.open && S.view.street !== 0 && !S.st && !S.near;
    if (!sizes && (S.play || S.look || !closes())) return;
    S.due = { only };
    S.rest = setTimeout(async () => {
      if (document.hidden || !ctx.onScreen()) return;
      S.due = null;
      const { key } = S, menus = sizes && readMenus(S.text);
      if (menus) await compare(menus, true); // (says how close it is, too, if it starts)
      if (key === S.key && !S.play && !S.look && !runs() && closes()) look();
    }, REST);
  }
  const noRest = () => { clearTimeout(S.rest); S.due = null; };
  document.addEventListener('visibilitychange', () => { if (S.due) byItself(S.due.only); });

  /** Closer from here is for a line of the solve: at its start it is the solve
   *  itself that goes on. */
  const closes = () => S.path.length > 0 && ctx.closes();

  /** Ask how close the solve plays from here on; a step away hangs up. */
  async function look() {
    S.look?.abort();
    const one = S.look = new AbortController();
    const st = await api.resizeLoaded({ path: S.path, solve: S.view.solve }, one.signal).catch(() => null); // the button says why not
    if (one !== S.look) return;
    S.look = null;
    if (!st?.pot || !fits(st, S.view)) return; // (other work runs, or a solve has ended since)
    S.play = st;
    paint();
  }

  /** Compare `menus` here; `itself`: nobody pressed for it. */
  async function compare(menus, itself = false) {
    if (!menus) {
      S.error = 'Give sizes in percent of the pot, like 33 75 or 33+75.';
      paint();
      return;
    }
    S.itself = itself;
    await ask({ menus }, st => { S.st = st; }, itself);
  }

  /** Solve on from here with the solve's own sizes. The server works on one
   *  thing at a time, so what is being compared ends. */
  function solveCloser() {
    if (S.st?.running) S.st = S.st.rows.length && !S.itself ? { ...S.st, running: false } : null;
    S.again = null;
    return ask({ closer: true }, st => { S.near = st; });
  }

  /** Have `what` solved: { menus }, or { closer: true }. `put` gets each answer
   *  until it is over (null: there is nothing); the last one comes back when
   *  all of it was solved. */
  async function ask(what, put, itself = false) {
    noRest();
    const mine = ++S.asked;
    S.error = S.wrong = '';
    if (!itself) {
      put({ running: true, rows: [], ...what });
      if (S.shown != null) { S.shown = null; ctx.back(); } // the server lets go of what is on the page
      paint();
    }
    let st = null, why = '';
    try {
      const { id } = st = await api.resize({ path: S.path, solve: S.view.solve, ...what, by_itself: itself });
      // the grid is from before a solve or a lock that this page has not seen
      if (id && mine === S.asked && !fits(st, S.view)) ctx.reread();
      while (id && mine === S.asked) {
        put(st);
        S.play = { ...st, running: false }; // how close the solve plays is in it, too
        paint();
        if (!st.running) break;
        await new Promise(r => setTimeout(r, POLL));
        const now = await api.resizeStatus().catch(() => st); // (busy: ask again)
        if (now.id !== id) {
          why = now.id ? 'Another window asked for something else, so this ended.' : 'The solve has changed, so this ended.';
          st = now.id ? { ...st, running: false } : null;
          if (!st) S.play = null;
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
    S[what.closer ? 'wrong' : 'error'] = itself ? '' : why;
    paint();
    if (!itself) byItself(true); // refused, it has not said how close the play is
    return any && !why ? st : null;
  }

  async function stop() {
    const run = runs(), id = run?.id, mine = ++S.asked;
    if (S.again) S.again = null;
    else if (run === S.near) S.near = null; // one solve: done or nothing
    else S.st = S.st.rows.length ? { ...S.st, running: false } : null;
    paint();
    byItself(true); // (as in `ask`)
    if (!id) return; // still being read: `ask` ends it when its number comes
    const st = await api.resizeStop(id).catch(() => null);
    if (mine !== S.asked || st?.id !== id) return;
    // what was done since the last answer
    if (run.closer) S.near = st.rows.length ? st : null;
    else if (S.st ? S.st.id === id : st.rows.length) S.st = st;
    paint();
  }

  /** The one thing to press for a closer solve: what it does goes with what it
   *  says. */
  async function pressCloser() {
    if (S.near?.running) { stop(); return; }
    let st = S.near;
    if (!st) { solveCloser(); return; }
    const mine = S.asked, held = (await api.resizeStatus().catch(() => null))?.id;
    if (mine !== S.asked || runs()) return;
    if (held !== st.id) st = await solveCloser(); // the server let go of it
    if (st) ctx.show({ id: st.id, row: 0, i: 'closer', path: S.path, closer: true, name: 'The same sizes' });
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
      const st = await ask({ menus: [row.menu] }, now => { S.again = now?.running ? { ...now, i } : null; });
      if (!st) return;
      row.again = st.id;
      at = { id: st.id, row: 0 };
    }
    if (at) ctx.show({ ...at, i, path: S.path, name: `${ctx.posLabel(S.view.player)} ${raises(S.view) ? 'raises' : 'bets'} ${menuName(row.menu)}` });
  }

  /** The page shows row `i` (or 'closer'), at this decision or (`away`) further
   *  down its tree; null: the loaded solve again. */
  function showing(i, away = false) { S.shown = i; S.away = away; paint(); }

  const nearing = run => (run.exploit_pct == null ? 'Solving.'
    : `Solving: ${percent(run.exploit_pct)} of the pot from perfect play, going to ${percent(run.target_pct)}.`);

  function progressHtml(run) {
    const n = run.menus.length, k = Math.min((run.at ?? 0) + 1, n);
    const how = run.exploit_pct != null ? `: accurate to ${run.exploit_pct.toFixed(2)}% of the pot, going to ${run.target_pct}%` : '';
    return `solving ${esc(menuName(run.menus[k - 1]))}${n > 1 ? ` (${k}/${n})` : ''}${how}` +
      (n > 1 ? `<div class="bsb-bar" role="progressbar" aria-label="Sizes solved" aria-valuemin="0" aria-valuemax="${n}" aria-valuenow="${k - 1}"><i style="width:${(100 * (k - 1) / n).toFixed(1)}%"></i></div>` : '');
  }

  /** Closer from here: one line on how close the play is, one thing to press. */
  function closerHtml(who) {
    // with other sizes on the page the loaded play is not what is on screen
    if (!closes() || (S.shown != null && S.shown !== 'closer')) return '';
    const { near, play } = S, line = says => (says ? `<div class="rz-says">${esc(says)}</div>` : '');
    const button = (name, kind, idle) => `<button type="button" class="btn ${kind} xs" id="rz-closer" ${idle ? 'disabled' : ''}>${name}</button>`;
    const waits = ctx.running(); // the solve itself
    let says = line(waits ? 'A solve is running. Solve closer when it stops or finishes.' : play && closeness(play));
    let press = button('SOLVE CLOSER', '', waits);
    if (near?.running) {
      says = '<div class="rz-says" id="rz-near"></div>'; // (written in `paint`)
      press = button('STOP', 'danger');
    } else if (near) {
      says = line(closer(near, who));
      press = S.shown === 'closer' ? '<span class="dim">shown</span>' : button('SHOW', 'ghost', runs());
    } else if (play && off(play, play.gap) <= CLOSE) press = '';
    return '<div class="rz-closer"><div class="bs-browse-head"><b>Closer from here</b>' +
      ` <button type="button" class="info-dot" aria-label="What closer from here does" data-tip="${esc(CLOSER_TIP)}">?</button> ${press}</div>${says}` +
      (S.wrong ? `<div class="bs-error" role="alert">${esc(S.wrong)}</div>` : '') +
      (play?.hands ? `<div class="dim rz-note">${esc(play.hands)}</div>` : '') + '</div>';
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
      const idle = busy && !(r.kept && busy === st);
      html += line(`<span${tip(r)}>${esc(rowName(r))}</span>${same}${note}`, r, chips(r.ev),
        vs.level ? `<span class="dim">${vs.text}</span>` : vs.text,
        S.shown === i ? '<span class="dim">shown</span>' : S.again?.i === i ? '<span class="dim">solving</span>'
          : `<button type="button" class="btn ghost xs" data-show="${i}" ${idle ? 'disabled' : ''} aria-label="show ${esc(rowName(r))} on the page">SHOW</button>`,
        best ? 'rz-top' : '');
    });
    return `${html}</tbody></table>`;
  }

  function paint() {
    if (!S.key || S.away) { el.innerHTML = ''; el.classList.add('hidden'); S.html = ''; return; }
    el.classList.remove('hidden');
    const st = S.st, near = S.near?.running ? S.near : null, run = near ? null : runs();
    const who = ctx.posLabel(S.view.player), solving = ctx.running();
    let body = '';
    if (S.open) {
      body = `<div class="bs-browse-row"><label>sizes % pot <input type="text" id="rz-sizes" value="${esc(S.text)}" inputmode="text" autocomplete="off" spellcheck="false"></label>` +
        (run ? '<button type="button" class="btn danger xs" id="rz-go">STOP</button>'
          : `<button type="button" class="btn xs" id="rz-go" ${solving || near ? 'disabled' : ''}>COMPARE</button>`) + '</div>';
      if (solving) body += '<div class="dim rz-note">A solve is running. Other bet sizes can be compared when it stops or finishes.</div>';
      if (run) body += '<div class="mono dim rz-note" id="rz-run"></div>';
      if (S.error) body += `<div class="bs-error" role="alert">${esc(S.error)}</div>`;
      if (st?.rows.length) {
        const says = verdict(st, who);
        body += rowsHtml() + (says ? `<div class="rz-says">${esc(says)}</div>` : '');
      }
    }
    const html = closerHtml(who) + `<div class="bs-browse-head"><button type="button" class="lock-toggle rz-toggle" id="rz-toggle" aria-expanded="${S.open}"><span class="lock-caret" aria-hidden="true">▸</span><b>Other bet sizes</b></button>` +
      ` <span class="dim">${esc(who)}'s ${raises(S.view) ? 'raise' : 'bet'} here</span>` +
      ` <button type="button" class="info-dot" data-tip-click aria-label="How other bet sizes are compared" data-tip="${esc(FIXED_TIP)}">?</button></div>${body}`;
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
      input?.addEventListener('input', () => { S.text = input.value; byItself(true); });
      input?.addEventListener('keydown', e => { if (e.key === 'Enter' && !runs() && !ctx.running()) compare(readMenus(S.text)); });
      get('#rz-closer')?.addEventListener('click', pressCloser);
      get('#rz-go')?.addEventListener('click', () => (runs() ? stop() : compare(readMenus(S.text))));
      el.querySelectorAll('[data-show]').forEach(b => b.addEventListener('click', () => show(+b.dataset.show)));
      get('#rz-toggle').addEventListener('click', toggle);
    }
    const line = get(near ? '#rz-near' : '#rz-run');
    if (near && line) line.textContent = nearing(near);
    else if (run && line) line.innerHTML = progressHtml(run);
  }

  function toggle() {
    S.open = !S.open;
    try { localStorage.setItem(STORE, S.open ? '1' : '0'); } catch { /* storage off */ }
    if (!S.open && runs() && !S.near?.running) stop();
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
