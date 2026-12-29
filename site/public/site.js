// The solved spot on the first screen, and the Copy buttons.
// demo.json is made by site/make_demo.mjs from a running GTOpen.
{
  const $ = id => document.getElementById(id);
  const RANKS = 'AKQJT98765432';
  // hand i of the grid: pairs on the diagonal, suited above it, offsuit below
  const NAMES = Array.from({ length: 169 }, (_, i) => {
    const row = Math.floor(i / 13), col = i % 13;
    if (row === col) return RANKS[row] + RANKS[row];
    return row < col ? RANKS[row] + RANKS[col] + 's' : RANKS[col] + RANKS[row] + 'o';
  });
  const pct = x => (x > 0 && x < 0.01 ? '<1%' : Math.round(x * 100) + '%');

  function showDemo(data) {
    const grid = $('demo-grid');
    let spot = data.spots[1], why = false, hand = NAMES.indexOf('A5s'), kept = hand;

    grid.innerHTML = NAMES.map((n, i) => `<div data-i="${i}"><i></i><span>${n}</span></div>`).join('');
    const cells = [...grid.children];

    const buttons = (box, items, current, pick) => {
      box.innerHTML = items.map((t, i) => `<button type="button" aria-pressed="${i === current}">${t}</button>`).join('');
      [...box.children].forEach((b, i) => { b.onclick = () => pick(i); });
    };

    // the parts a hand's bar is made of: its actions, the biggest bet first as
    // in the app, or the reasons behind its bet
    const parts = h => (why
      ? data.reasons.map((r, k) => [r.color, h.why ? h.bets * h.why[k] : 0])
      : spot.actions.map((a, k) => [a.color, h.play[k]]).reverse());

    function paintHand() {
      cells.forEach((c, i) => c.classList.toggle('on', i === hand));
      const h = spot.hands[hand], name = NAMES[hand];
      if (!h) {
        $('demo-hand').innerHTML = `<strong>${name}</strong><span>not in the range here</span>`;
        return;
      }
      const items = why
        ? (h.why ? data.reasons.map((r, k) => [r.name, r.color, h.why[k]]).filter(x => x[2] >= 0.005) : [])
        : spot.actions.map((a, k) => [a.name, a.color, h.play[k]]);
      const line = items.map(([n, c, f]) => `<i style="--c:${c}">${n}: ${pct(f)}</i>`).join('');
      const note = why
        ? (h.why ? `${h.kind}. ${spot.bet} ${pct(h.bets)} of the time.` : 'Hardly ever makes the big bet.')
        : `Earns ${h.ev.toFixed(2)} bb on average from here.`;
      $('demo-hand').innerHTML = `<strong>${name}</strong><span>${line || 'no reason to bet big'}</span><p>${note}</p>`;
    }

    function paint() {
      if (!spot.why) why = false;
      buttons($('demo-spots'), data.spots.map(s => s.name), data.spots.indexOf(spot), i => { spot = data.spots[i]; paint(); });
      buttons($('demo-views'), spot.why ? ['Play', 'Why'] : ['Play'], why ? 1 : 0, i => { why = i === 1; paint(); });
      cells.forEach((c, i) => {
        const h = spot.hands[i], bar = c.firstChild;
        c.classList.toggle('out', !h);
        bar.style.height = h ? h.here * 100 + '%' : 0;
        if (!h) return;
        let at = 0;
        const stops = parts(h).filter(p => p[1] > 0).map(([color, f]) => `${color} ${at * 100}% ${(at += f) * 100}%`);
        if (why) stops.push(`#26302a ${at * 100}% 100%`);
        bar.style.background = `linear-gradient(90deg, ${stops.join(', ')})`;
      });
      const all = why ? data.reasons.map((r, k) => [r.name, r.color, spot.why[k]]) : spot.actions.map((a, k) => [a.name, a.color, spot.total[k]]);
      $('demo-total').innerHTML = all.map(([n, c, f]) => `<div style="flex:${f} 1 0;background:${c}" title="${n}: ${pct(f)}">${f > 0.13 ? `<span>${n}</span><b>${pct(f)}</b>` : ''}</div>`).join('');
      paintHand();
    }

    const cellAt = e => e.target.closest('[data-i]');
    grid.addEventListener('pointerover', e => { const c = cellAt(e); if (c) { hand = +c.dataset.i; paintHand(); } });
    grid.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') { hand = kept; paintHand(); } });
    grid.addEventListener('click', e => { const c = cellAt(e); if (c) { hand = kept = +c.dataset.i; paintHand(); } });
    grid.addEventListener('keydown', e => {
      const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -13, ArrowDown: 13 }[e.key];
      if (!step) return;
      e.preventDefault();
      const to = hand + step;
      if (to < 0 || to > 168 || (Math.abs(step) === 1 && Math.floor(to / 13) !== Math.floor(hand / 13))) return;
      hand = kept = to;
      paintHand();
    });
    paint();
  }

  fetch('demo.json').then(r => (r.ok ? r.json() : Promise.reject(r.status))).then(showDemo)
    .catch(() => $('demo').remove());

  document.querySelectorAll('.cmd button').forEach(b => {
    b.onclick = async () => {
      const code = b.previousElementSibling;
      try {
        await navigator.clipboard.writeText(code.textContent);
        b.textContent = 'Copied';
      } catch {
        getSelection().selectAllChildren(code); // no clipboard here: the line is marked, ready for Ctrl+C
        b.textContent = 'Marked';
      }
      setTimeout(() => { b.textContent = 'Copy'; }, 2000);
    };
  });
}
