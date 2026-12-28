// Setup for the exact four-player CPU solver. Keep estimates separate from
// the status of the loaded solve. A draft can be too large while it runs.
const smaller = 'Try a turn or river, shorter stacks or fewer bet and raise sizes.';
const mb = n => n >= 1000 ? `${(n / 1000).toFixed(2)} GB`
  : n > 0 && n < 0.01 ? `${+(n * 1000).toFixed(1)} kB` : `${+n.toFixed(2)} MB`;
const precision = storage => storage === 'Compressed' ? 'compressed' : 'full precision';

/** A save retains its storage even if building it now would use another
 *  format. The prediction store for PCFR+ is added on the first round. */
export function fourTreeText(info) {
  const size = mb(info.arena_mb + (info.tree_mb || 0));
  return `Current tree · ${info.action_nodes.toLocaleString()} decisions · hands ${info.hands.join('/')} · ` +
    `about ${size} RAM · ${precision(info.storage)}`;
}

// Match the solver's card syntax. Leave invalid tokens visible for validation.
export function fourDeadCards(value) {
  return value.replace(/[\s,]/g, '').replace(/([2-9tjqka])([cdhs])/gi,
    (_, rank, suit) => rank.toUpperCase() + suit.toLowerCase());
}

/** The same menu for all four by default. A native checkpoint may already
 *  give every seat its own sizes. Keep both drafts when switching modes. */
export function createFourSizing(body, toggle, names) {
  const menu = rows => ({ rows, fields: rows.flatMap(r => [...r.querySelectorAll('input')]) });
  const shared = menu([...body.querySelectorAll('tr.only-4')]);
  const seats = Array.from({ length: 4 }, (_, i) => {
    const rows = shared.rows.map(row => {
      const copy = row.cloneNode(true);
      copy.classList.add('four-seat-row');
      body.appendChild(copy);
      return copy;
    });
    const m = menu(rows);
    for (const field of m.fields) field.dataset.who = `four-${i}`;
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
        row.firstElementChild.textContent = labels[i] + (k === 0 ? ' bet' : ' raise');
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
    const subject = compressed ? 'Even compressed, this' : 'This';
    return `Too large for RAM. ${subject} ${flop ? 'flop' : 'tree'} needs about ${mb(total)} (limit ${limit}). ${smaller}`;
  }
  const plan = precision(info.recommended_storage);
  const note = flop ? ' Deep flops can take a long time. Try a turn or river first.' : '';
  return `Build estimate · ${info.nodes.toLocaleString()} nodes · about ${mb(total)} RAM (limit ${limit}) · ${plan}.${note}`;
}

/** One request at a time. When the draft changes mid-request, skip directly
 *  to the newest one. Repeated status polls must not keep building trees. */
export function watchFourEstimate(estimate, show, delay = 180) {
  let signature, pending, timer;
  let busy = false;
  async function run() {
    timer = null;
    if (busy || !pending) return;
    busy = true;
    const job = pending;
    pending = null;
    try {
      const info = await estimate(job.cfg);
      if (signature === job.key) show(fourEstimateText(info, job.cfg.board.length === 6), !info.fits_memory);
    } catch (e) {
      // The server checks again on BUILD even if the estimate was unavailable.
      if (signature === job.key) {
        const invalid = e.status === 400 || e.status === 422;
        show(invalid ? e.detail || e.message : 'RAM estimate unavailable. Build will check the limit.', invalid);
      }
    } finally {
      busy = false;
      if (pending && !timer) run();
    }
  }
  return (active, cfg) => {
    const key = active ? JSON.stringify(cfg) : '';
    if (signature === key) return;
    signature = key;
    clearTimeout(timer);
    pending = null;
    if (!active || !cfg) {
      show(active ? 'Complete the board and spot settings to check RAM.' : '', false);
      return;
    }
    const empty = cfg.ranges.findIndex(r => !r);
    if (empty >= 0) {
      show(`Give ${cfg.seats[empty]} a range to check RAM.`, true);
      return;
    }
    show('Checking tree size and RAM…', false);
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
