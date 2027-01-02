// Setup for the exact four-player solver. Keep estimates separate from
// the status of the loaded solve. A draft can be too large while it runs.
const smaller = 'Try a turn or river, shorter stacks or fewer bet and raise sizes.';
const mb = n => n >= 1000 ? `${(n / 1000).toFixed(2)} GB`
  : n > 0 && n < 0.01 ? `${+(n * 1000).toFixed(1)} kB` : `${+n.toFixed(2)} MB`;

/** The first server that solves four players on a card (SERVER_LEVEL in version.rs). */
export const FOUR_ENGINE_SERVER_LEVEL = 85;

/** Older servers and machines without a supported card solve on the CPU quietly. */
export function enableFourEngine(select, level, available = true) {
  if (!select) return; // the tab can still have the previous Setup markup
  select.disabled = !(level >= FOUR_ENGINE_SERVER_LEVEL && available);
  select.closest?.('label')?.classList.toggle('hidden', select.disabled);
}

/** A CPU solve is ordinary on machines without a supported card. */
export function fourComputeText(st) {
  if (!st.solves) return '';
  if (st.state === 'stopped') return st.gpu ? 'stopped on GPU' : 'stopped on CPU';
  const running = st.state === 'running';
  if (st.gpu) return running ? '⚡ computing on GPU' : '⚡ solved on GPU';
  // An older server may send a build hint even when no card is available.
  if ((st.gpu_available ?? st.tree?.gpu_available) && st.gpu_note) return st.gpu_note;
  return running ? 'computing on CPU' : 'solved on CPU';
}

function graphicsMemory(info) {
  // The run's fallback note already explains why this one uses the CPU.
  // Stay quiet on machines without a card that can take four players.
  if (!(info.gpu_mb > 0) || info.gpu_note || !info.gpu_available) return '';
  const need = mb(info.gpu_mb);
  return info.gpu_fits === false ? ` · ${need} exceeds available GPU memory` : ` · ${need} of GPU memory`;
}

/** The tree that is open. The method PCFR+ takes more once it has started. */
export function fourTreeText(info) {
  const size = mb(info.arena_mb + (info.tree_mb || 0));
  return `Current tree · ${info.action_nodes.toLocaleString()} decisions · hands ${info.hands.join('/')} · ` +
    `about ${size} of memory` + graphicsMemory(info);
}

// Match the solver's card syntax. Leave invalid tokens visible for validation.
export function fourDeadCards(value) {
  return value.replace(/[\s,]/g, '').replace(/([2-9tjqka])([cdhs])/gi,
    (_, rank, suit) => rank.toUpperCase() + suit.toLowerCase());
}

/** The bet sizes of three or four players (`n`): the same menu for all by
 *  default. A native checkpoint may already give every seat its own sizes.
 *  Keep both drafts when switching modes. */
export function createSeatSizing(body, toggle, names, n) {
  const menu = rows => ({ rows, fields: rows.flatMap(r => [...r.querySelectorAll('input')]) });
  const shared = menu([...body.querySelectorAll(`tr.only-${n}`)]);
  const seats = Array.from({ length: n }, (_, i) => {
    const rows = shared.rows.map(row => {
      const copy = row.cloneNode(true);
      copy.classList.add('own-size-row');
      body.appendChild(copy);
      return copy;
    });
    const m = menu(rows);
    for (const field of m.fields) field.dataset.who = `seat-${i}-of-${n}`;
    return m;
  });
  const read = m => {
    const rows = [{}, {}, {}];
    for (const input of m.fields) rows[input.dataset.street][input.dataset.kind] = input.value.trim();
    return rows;
  };
  const write = (m, rows) => {
    for (const input of m.fields) input.value = rows[input.dataset.street]?.[input.dataset.kind] ?? '';
  };
  function showNames() {
    const labels = names();
    seats.forEach((m, i) => {
      m.rows.forEach((row, k) => {
        const cell = row.firstElementChild;
        cell.textContent = labels[i] + (k === 0 ? ' bet' : ' raise');
        // the tip of the shared row is about "any player"
        const tip = shared.rows[k].firstElementChild.dataset?.tip;
        if (tip) cell.dataset.tip = tip.replace('any player', labels[i]);
      });
      for (const field of m.fields) {
        const street = ['Flop', 'Turn', 'River'][field.dataset.street];
        field.setAttribute('aria-label', `${street} ${labels[i]} ${field.dataset.kind}`);
      }
    });
  }
  let copied;
  function show() {
    const separate = toggle.checked;
    for (const row of shared.rows) row.classList.toggle('hidden', separate);
    for (const m of seats) for (const row of m.rows) row.classList.toggle('hidden', !separate);
    if (!separate) return;
    const common = read(shared);
    if (JSON.stringify(common) !== copied) {
      seats.forEach(m => write(m, common));
      copied = JSON.stringify(common);
    }
    showNames();
  }
  toggle.addEventListener('change', show);
  show();
  return {
    showNames,
    read: () => toggle.checked ? seats.map(read) : read(shared),
    set(rows) {
      toggle.checked = Array.isArray(rows[0]);
      write(shared, toggle.checked ? rows[0] : rows);
      copied = null;
      show();
      if (toggle.checked) seats.forEach((m, i) => write(m, rows[i]));
    },
  };
}

export function fourEstimateText(info, flop) {
  const compressed = info.recommended_storage === 'Compressed';
  const arena = compressed ? info.arena_bytes_compressed : info.arena_bytes_f32;
  const total = (arena + (info.tree_bytes || 0)) / 1e6;
  const limit = mb(info.mem_cap_mb);
  if (!info.fits_memory) {
    return `Too big for this computer: this ${flop ? 'flop' : 'spot'} needs about ${mb(total)} of memory (limit ${limit}). ${smaller}`;
  }
  const note = flop ? ' A flop can take a long time. Try a turn or river first.' : '';
  return `Needs about ${mb(total)} of memory (limit ${limit})${graphicsMemory(info)}.${note}`;
}

/** One request at a time. When the draft changes mid-request, skip directly
 *  to the newest one. Repeated status polls must not keep building trees.
 *  A spot that was too big is asked about again after `again` ms: memory may
 *  have come free, and SOLVE stays off until the answer changes. */
export function watchFourEstimate(estimate, show, delay = 180, again = 5000) {
  let signature, pending, timer;
  let expires = Infinity;
  let busy = false;
  async function run() {
    timer = null;
    if (busy || !pending) return;
    busy = true;
    const job = pending;
    pending = null;
    try {
      const info = await estimate(job.cfg);
      if (signature === job.key) {
        show(fourEstimateText(info, job.cfg.board.length === 6), !info.fits_memory);
        if (!info.fits_memory) expires = Date.now() + again;
      }
    } catch (e) {
      // The server checks again on BUILD even if the estimate was unavailable.
      if (signature === job.key) {
        const invalid = e.status === 400 || e.status === 422;
        show(invalid ? e.detail || e.message : 'No memory estimate now. SOLVE checks the limit.', invalid);
      }
    } finally {
      busy = false;
      if (pending && !timer) run();
    }
  }
  return (active, cfg) => {
    const key = active ? JSON.stringify(cfg) : '';
    if (signature === key && Date.now() < expires) return;
    signature = key;
    expires = Infinity;
    clearTimeout(timer);
    pending = null;
    if (!active || !cfg) {
      show(active ? 'Complete the board and the settings to see how much memory it needs.' : '', false);
      return;
    }
    const empty = cfg.ranges.findIndex(r => !r);
    if (empty >= 0) {
      show(`Give ${cfg.seats[empty]} a range to see how much memory it needs.`, true);
      return;
    }
    show('Checking how much memory it needs…', false);
    pending = { key, cfg };
    timer = setTimeout(run, delay);
  };
}

/** Values from the last accuracy check, in chips or tournament units. */
export function renderFourResults(el, st, names) {
  const measured = names?.length === 4 && st.evs?.length === 4 && st.gaps?.length === 4
    && st.history?.length && !st.locks_moved;
  el.classList.toggle('hidden', !measured);
  if (!measured) return;
  const heading = document.createElement('div');
  heading.textContent = `Last check · iteration ${st.history.at(-1).iteration.toLocaleString()}`;
  if (st.partial_round) heading.textContent += st.error ? ' · before the error' : ' · before STOP';
  const tournament = !!st.spot_request?.icm;
  heading.dataset.tip = tournament
    ? 'Values include tournament payouts and bounties, in chip equivalents.'
    : 'Net EV subtracts each player’s quarter of the starting pot. Browse shows each hand’s share of the pot.';
  const rows = [['', ...names], [tournament ? 'ICM EV' : 'Net EV', ...st.evs], ['Gap', ...st.gaps]];
  el.replaceChildren(heading, ...rows.flatMap((row, i) => row.map((v, j) => {
    const cell = document.createElement('span');
    cell.textContent = typeof v === 'number' ? v.toFixed(2) : v;
    if (i === 2 && j === 0) {
      cell.dataset.tip = 'Gain from the best response against the other three players. Exploitability is the average gain as a percentage of the starting pot.';
    }
    return cell;
  })));
}
