// TRUST THE READ in Preflop Lab hero mode.
//
// In hero mode every other seat is frozen, and a seat with a profile plays
// it (the "read"). The dial sets how sure the hero is of those reads: each
// profiled seat plays its profile with probability p and otherwise adapts
// to the hero like a solver seat, independently per seat (Restricted Nash
// Response, crates/solver/src/preflop/rnr.rs). 100% is the max exploit,
// lower levels give up some exploit EV for safety when a read is wrong.
//
// After each accuracy check the server reports (status.trust_readout) the
// hero's EV against the reads, against the mix he solved for, and against
// seats that adapt to him (the "if the reads are wrong" number; with 3+
// players an adapting seat maximizes its own EV, so it is not a strict
// worst case).

const esc = s => String(s).replace(/[&<>"']/g, c =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pct = t => `${Math.round(t * 100)}%`;
const bb = x => (x == null ? '—' : `${x >= 0 ? '+' : ''}${(+x).toFixed(3)}`);

const TIP = 'How far to trust your reads on the other players. At 100% you exploit them fully. '
  + 'Lower it to play safer in case a read is wrong; you win a little less when the read is right.';

/**
 * @param {HTMLElement} panel  the #pfl-trust container
 * @param {object} o
 * @param {(msg: string, err?: boolean) => void} o.toast
 * @param {() => string[]} o.positions  seat names
 * @param {(trust: number, requiredStamp?: string|null) => Promise<void>} o.applyTrust  guarded write for this game
 */
export function initPreflopTrust(panel, { toast, positions, applyTrust }) {
  const S = { st: null, busy: false, stamp: '', draft: null, draftCtx: '' };

  const ctxKey = st => (st
    ? JSON.stringify([st.session_id ?? null, st.revision ?? null, st.hero ?? null,
      Array.isArray(st.trust_seats) ? st.trust_seats : []])
    : '');
  const stateStamp = st => (st && st.session_id != null && st.revision != null
    ? `${st.session_id}.${st.revision}` : null);

  async function setTrust(t, expectedCtx, requiredStamp) {
    if (S.busy) return;
    if (ctxKey(S.st) !== expectedCtx) {
      S.draft = null;
      S.draftCtx = '';
      render(true);
      return;
    }
    S.busy = true;
    try {
      await applyTrust(t, requiredStamp);
      if (S.st) { S.st.trust = t; S.st.trust_readout = null; }
      toast(`trust the read: ${pct(t)} — RE-SOLVE to adapt`);
    } catch (e) {
      toast(e.message, true);
    } finally {
      S.busy = false;
      S.draft = null;
      S.draftCtx = '';
      render(true);
    }
  }

  function readoutHtml(st) {
    const r = st.trust_readout;
    if (!r) {
      if (st.state === 'running') return 'solving…';
      // no readout yet: only the max-exploit level is already a finished answer
      return (st.trust == null || st.trust >= 1)
        ? 'the hero plays the max exploit — RE-SOLVE to see what this level buys and costs'
        : 'RE-SOLVE to see what this level buys and costs';
    }
    return `EV vs the reads <b>${bb(r.hero_ev_vs_read)}</b> · vs the mix <b>${bb(r.hero_ev_vs_mixture)}</b>`
      + ` · if they adapt <b>${bb(r.hero_ev_vs_adapting)}</b> <span class="dim">bb/hand at ${pct(r.trust)}</span>`;
  }

  function render(force = false) {
    const st = S.st;
    const seats = st && Array.isArray(st.trust_seats) ? st.trust_seats : [];
    if (!st || st.hero == null || !seats.length) {
      panel.classList.add('hidden');
      panel.innerHTML = '';
      S.stamp = '';
      S.draft = null;
      S.draftCtx = '';
      return;
    }
    const ctx = ctxKey(st);
    if (S.draft != null && S.draftCtx !== ctx) {
      // HERO, revision, session, or trust seats changed mid-drag: discard stale draft.
      S.draft = null;
      S.draftCtx = '';
      force = true;
    }
    const running = st.state === 'running';
    if (!force && S.draft != null) return; // mid-drag in same context: keep the slider
    // a null level is the max exploit, shown as 100% on the slider
    const t = st.trust == null ? 1 : st.trust;
    const stamp = JSON.stringify([ctx, st.trust, running, st.trust_readout, S.busy]);
    if (!force && stamp === S.stamp) return;
    S.stamp = stamp;
    panel.classList.remove('hidden');
    const names = seats.map(i => esc(positions()[i] ?? i)).join(', ');
    panel.innerHTML = `
      <div class="trust-row">
        <span class="trust-head">TRUST THE READ<button type="button" class="info-dot"
          aria-label="How the trust level works" data-tip="${esc(TIP)}">?</button></span>
        <input type="range" class="trust-slider" min="0" max="100" step="5" value="${Math.round(t * 100)}"
          aria-label="Trust the read, percent" ${running || S.busy ? 'disabled' : ''}>
        <span class="trust-val">${pct(t)}</span>
        <span class="dim">applies to ${names}</span>
      </div>
      <div class="trust-row"><span class="trust-readout">${readoutHtml(st)}</span></div>`;
    const slider = panel.querySelector('.trust-slider');
    const val = panel.querySelector('.trust-val');
    const startStamp = stateStamp(st);
    slider.addEventListener('input', () => { S.draft = +slider.value / 100; S.draftCtx = ctx; val.textContent = pct(S.draft); });
    slider.addEventListener('change', () => {
      if (panel.contains(slider) && !slider.disabled) setTrust(+slider.value / 100, ctx, startStamp);
    });
  }

  return {
    /** Feed every /api/preflop/status response. */
    update(st) {
      S.st = st;
      render();
    },
  };
}
