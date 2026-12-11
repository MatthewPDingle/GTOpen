// SHARE SOLVES: the top bar's switch that gives the flops a user studies to
// the public pool of training data (crates/server/src/share.rs). It is off
// until the user turns it on, and the panel says beside the switch what is
// sent and what never is.
//
// The top-bar item is on every tab. It opens the panel; the switch itself is
// in the panel, next to those two lines, so nobody turns it on without
// having them in front of them. While the server solves a shared flop for
// the pool (only while nothing else wants the solver) the item says so, on
// every tab, so a busy graphics card is never a riddle.
//
// The pure parts (`itemView`, `countsText`, `nameProblem`, `sentRows`) are
// tested by tools/test_share.mjs.

/** The server level that has /api/share (SERVER_LEVEL in version.rs). */
export const SHARE_LEVEL = 19;

const count = n => Math.max(0, Math.round(+n || 0)).toLocaleString('en-US');
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** What the top-bar item shows for a status of GET /api/share. */
export function itemView(st) {
  if (!st?.on) {
    return {
      on: false, busy: false, label: 'Share solves', note: '',
      tip: 'Off. Turn it on to give the flops you solve to the public training data behind the Preflop Lab’s flop values. Click to read what is sent and what never is.',
    };
  }
  const waiting = +st.waiting || 0;
  const busy = !!st.solving;
  let note, tip;
  if (busy) {
    note = waiting > 1 ? `solving · ${count(waiting)} to go` : 'solving 1 flop';
    tip = `GTOpen is solving ${waiting > 1 ? `${count(waiting)} flops` : 'a flop'} for the public pool, now ${st.solving}. It only does this while nothing else is solving, and stops the moment you solve something. Click to see more or to turn it off.`;
  } else if (waiting > 0) {
    note = `${count(waiting)} waiting`;
    tip = `${count(waiting)} ${waiting === 1 ? 'flop waits' : 'flops wait'} to be solved for the public pool. That starts when nothing else is solving. Click to see more or to turn it off.`;
  } else {
    note = `${count(st.sent_examples)} sent`;
    tip = 'On: the flops you solve with ranges from a Preflop Lab solve are given to the public pool. Click to see what is sent, or to turn it off.';
  }
  if (st.error) tip += `\nThe last send did not go through (${st.error}). It is tried again by itself.`;
  return { on: true, busy, label: 'Sharing solves', note, tip, error: !!st.error };
}

/** The panel's line of counts, as pieces `[text, stressed?]`. */
export function countsText(st) {
  const parts = [[count(st?.sent_examples), true], [' sent']];
  const waiting = (+st?.waiting || 0) + (+st?.ready || 0);
  if (waiting) parts.push([' · '], [count(waiting), true], [' waiting']);
  return parts;
}

/** The tooltip of the counts: what "waiting" is made of, and what was left out. */
export function countsTip(st) {
  const lines = [];
  const w = +st?.waiting || 0, r = +st?.ready || 0;
  if (w) lines.push(`${count(w)} ${w === 1 ? 'flop' : 'flops'} still to solve on the pool’s bet sizes (while nothing else is solving).`);
  if (r) lines.push(`${count(r)} solved, sent with the next file (a file goes out when it holds 25 flops, or after 20 minutes).`);
  if (+st?.too_big) lines.push(`${count(st.too_big)} left out: too big to solve on this PC.`);
  if (st?.elsewhere) lines.push('The other GTOpen window on this PC does the solving and sending.');
  if (st?.sender) lines.push(`Your solves go into the folder ${st.sender} of the public data.`);
  return lines.join('\n');
}

/** What is wrong with a public name ('' when it can be used; empty = anonymous). */
export function nameProblem(name) {
  const n = String(name ?? '').trim();
  if (n.length > 32) return 'A name has 32 characters at most.';
  if (!/^[A-Za-z0-9_-]*$/.test(n)) return 'Letters, digits, - and _ only (no spaces).';
  return '';
}

/** The list of sent files as HTML rows (newest first, as the server lists them). */
export function sentRows(list) {
  const files = list?.files || [];
  if (!files.length) return '<div class="sh-none">Nothing has been sent yet.</div>';
  return files.map(f =>
    `<a class="sh-file" href="/api/share/sent/file?name=${encodeURIComponent(f.name)}" target="_blank" rel="noopener">` +
    `<span>${esc(f.name)}</span><span>${count(f.examples)} ${f.examples === 1 ? 'flop' : 'flops'}</span></a>`).join('');
}

/**
 * Wire the top-bar item and its panel. `els`: item, label, light, note,
 * panel, toggle, word, name, nameNote, postflop, reports, hands, counts,
 * warn, sentOpen, sent. `level` resolves to the running server's level.
 */
export function initShare({ els, api, toast, level }) {
  let st = null;
  let timer = null;
  let sentOpen = false;

  const open = () => !els.panel.classList.contains('hidden');

  function paint() {
    const v = itemView(st);
    els.item.classList.toggle('on', v.on);
    els.item.classList.toggle('busy', v.busy);
    els.item.classList.toggle('warn', !!v.error);
    els.label.textContent = v.label;
    els.light.classList.toggle('on', v.on);
    els.note.textContent = v.note;
    els.item.dataset.tip = v.tip;

    els.toggle.setAttribute('aria-checked', v.on ? 'true' : 'false');
    els.toggle.classList.toggle('on', v.on);
    els.word.textContent = v.on ? 'ON' : 'OFF';
    for (const k of ['postflop', 'reports', 'hands']) els[k].checked = st ? !!st[k] : true;
    // never write into the box while the user is typing in it
    if (document.activeElement !== els.name) els.name.value = st?.name || '';
    els.counts.innerHTML = countsText(st).map(([t, b]) => (b ? `<b>${esc(t)}</b>` : esc(t))).join('');
    const tip = countsTip(st);
    if (tip) els.counts.dataset.tip = tip; else delete els.counts.dataset.tip;
    els.warn.classList.toggle('hidden', !st?.error);
    if (st?.error) els.warn.dataset.tip = `The last send did not go through: ${st.error}\nNothing is lost: it is tried again by itself.`;
  }

  async function refresh() {
    try { st = await api.share(); } catch { return; }
    paint();
    if (sentOpen && open()) showSent();
  }

  function schedule() {
    clearTimeout(timer);
    // often while there is something to watch, seldom otherwise (the other
    // GTOpen window may have flipped the switch)
    const soon = open() || (st?.on && (st.solving || st.waiting));
    timer = setTimeout(async () => { await refresh(); schedule(); }, soon ? 4000 : 30000);
  }

  async function change(body) {
    try {
      st = await api.shareSet(body);
      paint();
    } catch (e) {
      toast(e?.message || 'That could not be saved.', true);
      await refresh();
    }
    schedule();
  }

  async function showSent() {
    let list = null;
    try { list = await api.shareSent(); } catch { /* shown as nothing sent */ }
    els.sent.innerHTML = sentRows(list) +
      (list?.folder && list.files?.length ? `<div class="sh-folder">The same files are on this PC in ${esc(list.folder)}</div>` : '');
  }

  function setOpen(want) {
    els.panel.classList.toggle('hidden', !want);
    els.item.setAttribute('aria-expanded', want ? 'true' : 'false');
    if (want) { refresh(); els.toggle.focus({ preventScroll: true }); }
    schedule();
  }

  els.item.addEventListener('click', () => setOpen(!open()));
  document.addEventListener('pointerdown', e => {
    if (open() && !els.panel.contains(e.target) && !els.item.contains(e.target)) setOpen(false);
  });
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && open()) { setOpen(false); els.item.focus({ preventScroll: true }); }
  });
  els.toggle.addEventListener('click', () => change({ on: !st?.on }));
  for (const k of ['postflop', 'reports', 'hands']) {
    els[k].addEventListener('change', () => change({ [k]: els[k].checked }));
  }
  const saveName = () => {
    const name = els.name.value.trim();
    const bad = nameProblem(name);
    els.nameNote.textContent = bad;
    if (!bad && name !== (st?.name || '')) change({ name });
  };
  els.name.addEventListener('input', () => { els.nameNote.textContent = nameProblem(els.name.value); });
  els.name.addEventListener('change', saveName);
  els.name.addEventListener('keydown', e => { if (e.key === 'Enter') els.name.blur(); });
  els.sentOpen.addEventListener('click', () => {
    sentOpen = !sentOpen;
    els.sent.classList.toggle('hidden', !sentOpen);
    els.sentOpen.setAttribute('aria-expanded', sentOpen ? 'true' : 'false');
    if (sentOpen) showSent();
  });

  // a server from before the switch has nothing to ask: the item stays away
  // (the header already asks for a restart)
  Promise.resolve(level).then(async lv => {
    if (!((lv ?? 0) >= SHARE_LEVEL)) return;
    await refresh();
    if (!st) return;
    els.item.classList.remove('hidden');
    schedule();
  });

  return { status: () => st, refresh };
}
