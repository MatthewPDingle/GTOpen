// A Preflop Lab lock belongs to one action path in one game. The server
// prices a range and keeps the full matrix and Undo history. The page owns
// only the picks, the numbers being typed, and the strip's before/after.
import { cellInfo } from './cards.js';
import { frequencyText, frequencyDetail } from './preflop_reach.js';
import { publicationLabel } from './preflop_preview.js';
import { OLD_VALUES } from './preflop_status.js';
import { pressed as pressedKey } from './line_keys.js';

const CLASSES = 169;
export const LOCK_SERVER_LEVEL = 43;
const key = path => path.join('/');
const same = (a, b) => key(a) === key(b);
export const classAt = (row, col) => (12 - row) * 13 + 12 - col;
const hand = h => cellInfo(12 - Math.floor(h / 13), 12 - h % 13);
const combos = h => h % 14 === 0 ? 6 : Math.floor(h / 13) > h % 13 ? 4 : 12;
const names = hands => hands.slice(0, 4).map(h => hand(h).label).join(', ')
  + (hands.length > 4 ? ` + ${hands.length - 4} more` : '');

export function lockStamp(meta) {
  return meta?.session_id && Number.isSafeInteger(meta.revision) ? `${meta.session_id}.${meta.revision}` : null;
}

export const supportsLocks = (level, meta) => level >= LOCK_SERVER_LEVEL && !!lockStamp(meta);
export const canLock = v => v?.kind === 'action' && !v.strategy_note && !!v.actions?.length
  && v.strategy?.length === v.actions.length * CLASSES && v.reach?.length === CLASSES;

export function pickedMix(view, picks) {
  if (!picks.size) return view.actions.map(a => a.freq);
  // A class's reach is a fraction of its 6, 4 or 12 combos. Hands that
  // never get here can still be edited together, using starting weights.
  const total = [...picks].reduce((s, h) => s + combos(h) * view.reach[h], 0);
  const weights = [...picks].map(h => [h, combos(h) * (total > 0 ? view.reach[h] : 1)]);
  const sum = weights.reduce((s, [, w]) => s + w, 0);
  return view.actions.map((_, a) => weights.reduce((s, [h, w]) =>
    s + w * view.strategy[a * CLASSES + h], 0) / sum);
}

// Round together, so even thirds come back to exactly 100%.
export function percentages(mix) {
  const total = mix.reduce((s, f) => s + f, 0);
  if (!(total > 0)) return mix.map(() => 0);
  const tenths = mix.map(f => f * 1000 / total);
  const base = tenths.map(Math.floor);
  const order = tenths.map((_, i) => i).sort((a, b) => (tenths[b] - base[b]) - (tenths[a] - base[a]));
  const left = 1000 - base.reduce((s, f) => s + f, 0);
  for (let i = 0; i < left; i++) base[order[i]]++;
  return base.map(n => n / 10);
}

export function lockRequest(path, values, picks, method) {
  if (picks.size ? [...picks].some(h => !Number.isInteger(h) || h < 0 || h >= CLASSES)
    : method !== 'scale' && method !== 'least_loss') return null;
  if (!values.length || values.some(x => x == null || String(x).trim() === '' || !Number.isFinite(+x) || +x < 0 || +x > 100)
    || Math.abs(values.reduce((s, x) => s + +x, 0) - 100) > 1e-6) return null;
  const freqs = values.map(x => x / 100);
  const target = picks.size ? { method: 'hands', hands: [...picks], freqs } : { method, freqs };
  return { path: [...path], target };
}

export function discardMessage(doing, { running, unsaved, count }) {
  const losses = [];
  if (running) losses.push('stop the running solve');
  else if (unsaved) losses.push('discard the unsaved solve');
  if (count) losses.push(`replace ${count === 1 ? 'the current node lock' : `all ${count} current node locks`}`);
  return losses.length ? `${doing} will ${losses.join(' and ')}. Continue?` : '';
}

export function staleText(meta, running, hero) {
  if (!meta?.locks_moved) return '';
  if (meta.old_values) {
    if (running) return 'Solving again with what hands are worth now. The chart updates as the solve runs.';
    return `${OLD_VALUES} ${hero ? `Re-solving updates ${hero} alone: turn HERO off to update everyone.` : 'Re-solve to update it.'}`;
  }
  if (running) return 'Solving again with your changes. The chart updates as the solve runs.';
  if (meta.rnr_active) return 'Re-solve to update HERO and the adapting opponents under Trust the read.';
  return hero ? `Only ${hero} adjusts in HERO mode. Re-solve to update that seat.`
    : 'The other decisions are from before your last lock change. Re-solve to update them.';
}

function describe(lock, seat) {
  const who = seat(lock.actor, lock.actor_pos);
  const steps = lock.line.filter(s => s.kind !== 'fold');
  // A cold caller doesn't replace the raiser in the name of the spot.
  const raised = steps.findLastIndex(s => s.kind === 'raise' || s.kind === 'jam');
  const last = steps[raised];
  const callers = steps.slice(raised + 1).map(s => seat(s.actor, s.actor_pos)).join(', ');
  const where = last ? ` vs ${seat(last.actor, last.actor_pos)} ${last.to} bb${callers ? ' + ' + callers : ''}`
    : callers ? ` vs ${callers} · unraised` : ' first in';
  const label = a => a.kind === 'raise' || a.kind === 'jam'
    ? a.label.replace(/( bb)?$/, ' bb') : a.label.split(' ')[0];
  const mix = freqs => {
    const rounded = percentages(freqs);
    return lock.actions.map((a, i) => freqs[i] > 0
      ? `${freqs[i] < .001 ? frequencyText(freqs[i]) : rounded[i] + '%'} ${label(a)}`
      : '').filter(Boolean).join(', ');
  };
  const range = mix(lock.actions.map(a => a.freq));
  const line = lock.line.map(s => `${seat(s.actor, s.actor_pos)} ${s.label}`).join(' › ');
  const what = lock.hands?.length
    ? `${names([...lock.hands].reverse())} · ${lock.hand_freqs ? mix(lock.hand_freqs) : 'different mixes'}`
    : range;
  return {
    text: `${who}${where} · ${what}${lock.reachable ? '' : ' · unreachable'}`,
    tip: `${line ? line + ' › ' : ''}${who}. Whole range here: ${range}. Click to go there.`,
  };
}

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
}

function button(label, cls, tip, click) {
  const b = el('button', cls, label);
  b.type = 'button';
  b.dataset.tip = tip;
  b.addEventListener('click', click);
  return b;
}

const small = 'btn ghost xs';

// The button above the chart opens and closes the box. Narrower than this the
// box does not fit beside a full-size chart, so it opens above it (the same
// width is in app.css) and starts closed. The player's own choice wins and is
// remembered, as in Browse.
export const BESIDE_WIDTH = 1200;
const OPEN_KEY = 'gtopen.pflLockOpen';
function savedOpen() {
  try { return { 1: true, 0: false }[localStorage.getItem(OPEN_KEY)]; } catch { return undefined; }
}

export function createPreflopLocks({ els, cells, api, toast, context, go, onEdit, solve }) {
  const { grid, locks: bar, lockPanel: panel, lockOpen: toggle, stale } = els;
  // One element for good, so that its tip stays up while a solve redraws the rest.
  const oldTag = el('span', 'pfl-state old');
  oldTag.setAttribute('role', 'status');
  oldTag.tabIndex = 0;
  stale.replaceChildren(oldTag);
  let meta = null, locks = [], listStamp = null, drawn = null, busy = false, pressed;
  const listCurrent = () => !!listStamp && listStamp === lockStamp(meta);
  let picked = new Set(), draft = null, draftAt = null, focusCell = 0;
  let method = 'least_loss', choice = savedOpen();
  const chart = panel.parentElement;
  let beside = chart.clientWidth >= BESIDE_WIDTH, open = choice ?? beside;
  let before = new Map();
  const here = path => listCurrent() ? locks.find(l => same(l.path, path)) : undefined;
  const live = at => at && drawn === at && !busy && same(at.path, context().path)
    && listCurrent() && at.stamp === lockStamp(meta) && !context().blocked && !context().running;
  const resetDraft = () => { picked.clear(); draft = null; };

  // Invalidate callbacks immediately, including detached buttons whose
  // click arrives after navigating away and back to the same decision.
  function suspend() {
    drawn = null;
    bar.inert = panel.inert = true;
    const again = stale.querySelector('.btn'); // (inert, the tag beside it would lose its tip)
    if (again) again.inert = true;
    grid.classList.remove('pfl-pickable');
  }

  function hide() {
    suspend();
    for (const n of [bar, panel, stale, toggle]) n.classList.add('hidden');
    resetDraft();
    paintPicks();
  }

  function reset(game) {
    hide();
    meta = game?.lock_state ?? null;
    locks = game?.locks || [];
    listStamp = Array.isArray(game?.locks) || meta?.lock_count === 0 ? lockStamp(meta) : null;
    before.clear();
    draftAt = null;
  }

  function sync(st) {
    if (!lockStamp(st) || !meta) return;
    if (st.session_id !== meta.session_id || st.revision < meta.revision) return;
    if (st.revision !== meta.revision) {
      // Another solve or a model change should not keep attributing new
      // differences to an edit whose answer was already on screen.
      if (!meta.locks_moved) before.clear();
      suspend();
    }
    meta = st;
  }

  function paintPicks() {
    const allowed = live(drawn) && canLock(drawn.view);
    const marked = new Set(drawn ? here(drawn.path)?.hands : []);
    grid.classList.toggle('pfl-pickable', !!allowed);
    cells.forEach((cell, i) => {
      const h = CLASSES - 1 - i;
      const selected = !!allowed && picked.has(h);
      cell.classList.toggle('picked', selected);
      cell.classList.toggle('pfl-hand-locked', marked.has(h));
      if (allowed) {
        cell.tabIndex = focusCell === i ? 0 : -1;
        cell.setAttribute('role', 'button');
        cell.setAttribute('aria-label', hand(h).label + (marked.has(h) ? ', locked' : ''));
        cell.setAttribute('aria-pressed', String(selected));
      } else {
        for (const attr of ['tabindex', 'role', 'aria-label', 'aria-pressed']) cell.removeAttribute(attr);
      }
    });
  }

  async function edit(at, send) {
    if (!live(at)) return;
    busy = true;
    suspend();
    panel.setAttribute('aria-busy', 'true');
    let reply;
    try {
      reply = await send(at.stamp);
      if (reply.lock_state.session_id !== meta?.session_id || reply.lock_state.revision < meta.revision) return;
      if (reply.changed && !meta.locks_moved) {
        before = new Map(at.history.filter(h => !h.strategy_note && h.kind === 'action')
          .map(h => [key(h.path), h.actions.map(a => a.freq)]));
      }
      locks = reply.locks;
      meta = reply.lock_state;
      listStamp = lockStamp(meta);
      resetDraft();
    } catch (e) {
      toast(e.message, true);
    } finally {
      busy = false;
      panel.removeAttribute('aria-busy');
      onEdit(!!reply?.changed);
    }
  }

  function pick(at, i) {
    if (!live(at) || !canLock(at.view) || i < 0) return;
    const h = CLASSES - 1 - i;
    if (!picked.delete(h)) picked.add(h);
    focusCell = i;
    draft = null;
    // A closed box stays closed: opening it could move the chart from under
    // the pointer. Its button says what is picked.
    paintPicks();
    editor(at);
  }

  // The cells are reused across views. A press that began before a new
  // view arrived must not pick a hand in the new view on release.
  grid.addEventListener('pointerdown', () => { pressed = drawn; grid.classList.remove('keys'); });
  grid.addEventListener('pointercancel', () => { pressed = undefined; });
  grid.addEventListener('click', e => {
    const at = e.detail && pressed !== undefined ? pressed : drawn;
    pressed = undefined;
    pick(at, cells.indexOf(e.target.closest('.cell')));
  });
  // As in Browse: the ring round the hand the keyboard is on (class `keys`) says who has ← and →. After a
  // click on a hand there is none, and they go along the line.
  grid.addEventListener('keyup', e => { if (e.key === 'Tab') grid.classList.add('keys'); });
  grid.addEventListener('keydown', e => {
    const i = cells.indexOf(e.target);
    if (i < 0 || !live(drawn) || !canLock(drawn.view)) return;
    const move = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
    if (move?.[1] && !grid.classList.contains('keys')) return;
    if (move || e.key === 'Enter' || e.key === ' ') grid.classList.add('keys');
    if (move) {
      e.preventDefault();
      const clamp = n => Math.max(0, Math.min(12, n));
      focusCell = 13 * clamp(Math.floor(i / 13) + move[0]) + clamp(i % 13 + move[1]);
      cells[i].tabIndex = -1;
      cells[focusCell].tabIndex = 0;
      cells[focusCell].focus();
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (!e.repeat) pick(drawn, i);
    }
  });

  document.addEventListener('keydown', e => {
    if (!live(drawn) || !document.getElementById('view-preflop')?.classList.contains('active')
      || e.defaultPrevented || e.altKey || e.target.isContentEditable
      || e.target.closest?.('input, textarea, select, dialog, [role="dialog"]')) return;
    const k = pressedKey(e);
    if ((e.ctrlKey || e.metaKey) && (k === 'Z' || k === 'Y')) {
      const redo = k === 'Y' || e.shiftKey;
      if (redo ? !meta.can_redo : !meta.can_undo) return;
      e.preventDefault();
      edit(drawn, redo ? api.pfLockRedo : api.pfLockUndo);
    } else if (e.key === 'Escape' && picked.size) {
      resetDraft();
      paintPicks();
      editor(drawn);
    }
  });

  // Amber means out of date here, as everywhere in the app.
  function solveButton(at) {
    const b = button('RE-SOLVE', meta.locks_moved ? 'btn due' : 'btn', `Solve this game again with ${meta.old_values ? 'what hands are worth now' : 'the locks in place'}. Changes to setup are kept for the next build.`, () => {
      if (live(at)) solve(at.stamp);
    });
    b.disabled = !live(at);
    return b;
  }

  function renderBar(at) {
    const { seat, running, hero } = context();
    bar.replaceChildren();
    const current = listCurrent() ? locks : [];
    bar.classList.toggle('hidden', !listCurrent() || !(current.length || meta.can_undo || meta.can_redo));
    bar.append(el('span', 'lb-head', 'LOCKS'));
    if (!current.length) bar.append(el('span', 'lb-note', 'none'));
    for (const lock of current) {
      const { text, tip } = describe(lock, seat);
      const chip = el('span', 'lb-chip' + (same(at.path, lock.path) ? ' current' : ''));
      const jump = button(text, 'lb-go', tip, () => {
        if (drawn === at && listCurrent() && !busy && !context().blocked) go([...lock.path]);
      });
      const remove = button('×', 'lb-x', 'Remove just this lock.', () => edit(at, stamp => api.pfUnlock(lock.path, stamp)));
      remove.setAttribute('aria-label', `Remove ${text}`);
      remove.disabled = !live(at);
      chip.append(jump, remove);
      bar.append(chip);
    }
    const add = (name, tip, enabled, fn) => {
      const b = button(name, small, tip, () => edit(at, fn));
      b.disabled = !enabled || !live(at);
      bar.append(b);
    };
    if (meta.can_undo || meta.can_redo) {
      add('undo', 'Undo the last lock edit (Ctrl/Cmd+Z).', meta.can_undo, api.pfLockUndo);
      add('redo', 'Redo a lock edit (Ctrl/Cmd+Shift+Z or Ctrl+Y).', meta.can_redo, api.pfLockRedo);
    }
    if (current.length) add('clear all', 'Remove every node lock. One Undo brings them all back.', true, api.pfLocksClear);

    const message = staleText(meta, running, hero);
    stale.classList.toggle('hidden', !message);
    stale.querySelector('.btn')?.remove();
    if (!message) return;
    oldTag.textContent = running ? 'RE-SOLVING' : 'OLD SOLVE';
    oldTag.dataset.tip = running ? `${message}\n${publicationLabel(meta)}.` : message;
    if (!running && (!canLock(at.view) || !open)) stale.append(solveButton(at));
  }

  toggle.addEventListener('click', () => {
    choice = !open;
    try { localStorage.setItem(OPEN_KEY, choice ? '1' : '0'); } catch { /* storage off */ }
    fold(choice);
  });
  function fold(next) {
    open = next;
    if (!drawn) return;
    editor(drawn);
    renderBar(drawn);
  }
  // Nobody chose yet: follow the room, but only when the box really moves
  // (the chart also changes height, and has no width on a hidden tab).
  new ResizeObserver(() => {
    const room = chart.clientWidth >= BESIDE_WIDTH;
    if (!chart.clientWidth || room === beside) return;
    beside = room;
    if (choice == null) fold(room);
  }).observe(chart);

  function editor(at) {
    const v = at.view, locked = here(at.path);
    const can = canLock(v);
    panel.replaceChildren();
    panel.classList.toggle('hidden', !can || !open);
    toggle.classList.toggle('hidden', !can);
    if (!can) return;
    toggle.classList.toggle('open', open);
    toggle.setAttribute('aria-expanded', String(open));
    toggle.replaceChildren('node locking');
    if (!open && picked.size) {
      toggle.append(el('span', 'lock-badge lock-picked', `${picked.size > 1 ? `${picked.size} hands` : names([...picked])} picked`));
    } else if (locked) toggle.append(el('span', 'lock-badge', 'locked'));
    toggle.append(el('i', 'lock-caret'));
    if (!open) return;
    const who = context().seat(v.actor, v.actor_pos);
    const head = el('div', 'lock-head');
    const help = button('?', 'info-dot', 'A lock fixes this decision. Pick hands to change just those, or leave all hands unpicked to set the range. Re-solve lets the other decisions adjust. If the hands reaching this spot change, the range percentages can change too.', () => {});
    help.setAttribute('aria-label', 'How node locking works');
    help.dataset.tipClick = '';
    head.append('NODE LOCKING', help);
    panel.append(head);
    if (context().running) {
      panel.append(el('div', 'lk-for', 'Wait for the solve to finish or press STOP to edit locks.'));
      return;
    }
    const desc = el('div', 'lk-for');
    const intro = el('span');
    intro.append('How ', el('b', '', who), ' plays ', el('b', '', picked.size ? names([...picked]) : 'the whole range'), ' here.');
    desc.append(intro);
    if (picked.size) {
      desc.append(button('whole range', small, 'Drop the picked hands (Esc).', () => {
        if (!live(at)) return;
        resetDraft();
        paintPicks();
        editor(at);
      }));
    } else {
      intro.append(' Click hands in the chart to change just those.');
    }
    const rnr = !!meta.rnr_active;
    let selected = rnr ? 'scale' : method;
    const body = el('div', 'lock-body');
    const inputs = [], original = percentages(pickedMix(v, picked));
    const rows = el('div', 'lk-actions');
    const sum = el('div', 'lk-sumrow');
    const total = el('span', 'lk-sum');
    const set = vals => { inputs.forEach((input, i) => { input.value = vals[i]; }); typed(); };
    const normalize = button('make it 100%', small, 'Scale the numbers to add up to 100%.', () => set(percentages(inputs.map(i => +i.value))));
    const revert = button('as played now', small, 'Restore the current frequencies.', () => set(original));
    sum.append(total, normalize, revert);
    const action = picked.size > 1 ? `${picked.size} HANDS` : picked.size ? names([...picked]) : 'RANGE';
    const lock = button(`LOCK ${action}`, 'btn lk-go', 'Fix these frequencies at this decision.', () => {
      const request = lockRequest(at.path, inputs.map(i => i.value), picked, selected);
      if (request && panel.contains(lock)) edit(at, stamp => api.pfLock(request, stamp));
    });
    const update = () => {
      const values = inputs.map(i => i.value);
      const n = values.reduce((s, x) => s + +x, 0);
      const valid = !!lockRequest(at.path, values, picked, selected);
      lock.disabled = !valid || !live(at);
      total.textContent = `total ${+n.toFixed(5)}%`;
      total.classList.toggle('bad', !valid);
      normalize.classList.toggle('hidden', valid);
      normalize.disabled = n <= 0 || values.some(x => x === '' || +x < 0 || +x > 100);
      revert.disabled = values.every((x, i) => x !== '' && +x === original[i]);
    };
    const typed = () => {
      if (!live(at) || !panel.contains(rows)) return;
      draft = inputs.map(i => i.value);
      update();
    };
    for (const k of [...v.actions.keys()].reverse()) {
      const a = v.actions[k];
      const row = el('div', 'lk-act');
      const swatch = el('i', 'lk-sw');
      swatch.style.background = at.colors[k];
      const label = el('span', 'lk-lab', a.label);
      label.dataset.tip = a.sizingHint || a.label;
      const always = button('always', small + ' lk-always', `Set ${a.label} to 100%.`, () => set(inputs.map((_, i) => i === k ? 100 : 0)));
      const input = el('input', 'lk-pct');
      input.type = 'number';
      input.min = '0'; input.max = '100'; input.step = 'any';
      input.value = (draft || original)[k];
      input.setAttribute('aria-label', `${a.label} %`);
      input.addEventListener('input', typed);
      inputs[k] = input;
      row.append(swatch, label, always, input, el('span', 'lk-unit', '%'));
      rows.append(row);
    }
    update();
    body.append(rows, sum);
    const how = el('div', 'lk-how');
    if (picked.size) {
      const n = [...picked].reduce((s, h) => s + combos(h), 0);
      how.append(`${n} combos. Each picked hand gets this mix. Other hands here keep their current play.`);
    } else {
      const seg = el('div', 'seg lk-method');
      for (const [id, label, tip] of [
        ['scale', 'Scale', 'Scale each action across the range. If mixed hands cannot cover the change, pure hands share the rest.'],
        ['least_loss', 'Least EV loss', 'Move the hands that give up the least EV at the current prices. This may take a moment on large trees.'],
      ]) {
        const unavailable = rnr && id === 'least_loss';
        const b = button(label, id === selected ? 'active' : '', unavailable ? 'Unavailable with Trust the read (RNR).' : tip, () => {
          if (unavailable || !live(at)) return;
          selected = method = id;
          for (const option of seg.children) {
            option.classList.toggle('active', option === b);
            option.setAttribute('aria-pressed', String(option === b));
          }
        });
        b.disabled = unavailable;
        b.setAttribute('aria-pressed', String(selected === id));
        seg.append(b);
      }
      how.append(seg);
      if (rnr) how.append('Least EV loss is unavailable with Trust the read (RNR).');
    }
    if (locked) how.append(button('unlock here', small, 'Remove the lock at this decision.', () => edit(at, stamp => api.pfUnlock(at.path, stamp))));
    else if (!picked.size) how.append(button('Freeze', small, 'Keep the exact current strategy of every hand, without rounding.', () => edit(at, stamp => api.pfLock({ path: at.path }, stamp))));
    const foot = el('div', 'btn-row');
    foot.append(lock, solveButton(at));
    body.append(how, foot);
    panel.append(desc, body);
  }

  function show(view, line, history, colors, list) {
    const { path, level, running, blocked } = context();
    if (blocked || !supportsLocks(level, meta)) { hide(); return; }
    const pub = view?.publication;
    if (view && (!lockStamp(pub) || pub.session_id !== meta.session_id || pub.revision < meta.revision
      || (list && lockStamp(list.lock_state) !== lockStamp(pub)))) {
      hide();
      return;
    }
    if (pub) sync(pub);
    const stamp = lockStamp(meta);
    if (list && lockStamp(list.lock_state) === stamp && Array.isArray(list.locks)) {
      locks = list.locks;
      listStamp = stamp;
    }
    if (!running && !listCurrent()) { hide(); return; }
    const id = stamp + '/' + key(path);
    if (draftAt !== id || running) resetDraft();
    draftAt = id;
    drawn = { view, path: [...path], stamp, colors,
      history: history.map((h, d) => ({ ...h, path: line.slice(0, d) })) };
    bar.inert = panel.inert = false;
    paintPicks();
    renderBar(drawn);
    editor(drawn);
  }

  function compare(frequency, path, k, action) {
    if (!drawn || meta.locks_moved || context().running || here(path)) return;
    const old = before.get(key(path))?.[k];
    if (old == null || frequencyText(old) === frequencyText(action.freq)) return;
    frequency.replaceChildren(el('span', 'dim', frequencyText(old) + ' → '), el('b', '', frequencyText(action.freq)));
    frequency.dataset.tip = `Before the lock edit: ${frequencyDetail(old)}. After re-solving: ${frequencyDetail(action.freq)}.`;
  }

  return { suspend, reset, hide, show, sync, compare,
    /** Open the box for a player who was sent to it; not remembered. False: this decision has none. */
    unfold() {
      if (!drawn || !canLock(drawn.view)) return false;
      if (!open) fold(true);
      return true;
    },
    isLocked: path => !!drawn && !!here(path),
    get busy() { return busy; },
    get listCurrent() { return listCurrent(); },
    get rnrActive() { return !!meta?.rnr_active; },
    get count() { return meta?.lock_count ?? locks.length; },
    get stamp() { return lockStamp(meta); },
    get revision() { return meta?.revision; },
    get session() { return meta?.session_id; },
    get enabled() { return supportsLocks(context().level, meta); },
  };
}
