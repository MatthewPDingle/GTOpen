// Per-seat starting stacks for the Preflop Lab. Blank seats use the table
// stack; when every seat is blank (or equal) the config has no `stacks` and
// the game is the ordinary equal-stack tree. In a bounty tournament the same
// table takes each player's bounty (preflop_bounties.js), blank for the
// average one.

import { bountiesFromConfig } from './preflop_bounties.js';

const parseStack = text => {
  const t = String(text ?? '').trim();
  if (!t) return null;
  const v = Number(t);
  if (!Number.isFinite(v) || v <= 0) throw new Error('Seat stacks must be positive bb amounts.');
  return v;
};

/** {stack, stacks?} for the engine from the table stack and per-seat text. */
export function stacksConfig(positions, rows, tableStack) {
  const stacks = positions.map(p => parseStack(rows[p]) ?? tableStack);
  if (stacks.every(s => s === stacks[0])) return { stack: stacks[0] };
  return { stack: Math.max(...stacks), stacks };
}

/** Per-seat text rows from a saved config (empty when stacks are equal). */
export function stacksFromConfig(cfg) {
  const rows = {};
  if (cfg.stacks) cfg.positions.forEach((p, i) => { rows[p] = String(cfg.stacks[i]); });
  return rows;
}

export function createSeatStacks(els, positionsFor, changed) {
  let rows = {};
  let bounties = {}; // per seat, in starting bounties
  let average = null; // the bounty of a blank seat; null outside bounty tournaments
  const details = document.createElement('details');
  details.className = 'pfl-position-sizes pfl-seat-stacks';
  const summary = document.createElement('summary');
  summary.textContent = 'Stacks by seat';
  details.append(summary);
  const note = document.createElement('p');
  details.append(note);
  const table = document.createElement('table');
  table.innerHTML = '<thead></thead><tbody></tbody>';
  details.append(table);
  els.stack.closest('.pfl-grid2')?.after(details);
  function field(p, held, { min, step, placeholder, label }) {
    const td = document.createElement('td');
    const input = document.createElement('input');
    input.type = 'number'; input.min = min; input.step = step;
    input.value = held[p] || ''; input.placeholder = placeholder;
    input.setAttribute('aria-label', label);
    input.addEventListener('input', () => { held[p] = input.value; changed(); });
    td.append(input);
    return td;
  }
  function render() {
    const heads = average != null;
    const what = heads ? 'Stacks and bounties by seat' : 'Stacks by seat';
    note.textContent = heads
      ? 'Stacks in bb, antes on top. Bounty: 1 is what everyone started with.'
      : 'Stacks in bb. Antes are paid on top.';
    table.querySelector('thead').innerHTML = `<tr><th>Seat</th><th>Stack · bb</th>${heads ? '<th>Bounty · x start</th>' : ''}</tr>`;
    const body = table.querySelector('tbody');
    body.replaceChildren();
    const seats = positionsFor(+els.players.value);
    for (const p of seats) {
      const tr = document.createElement('tr');
      const th = document.createElement('th');
      th.textContent = p;
      tr.append(th, field(p, rows, {
        min: '0.5', step: '0.5', placeholder: els.stack.value || 'Stack', label: `${p} starting stack in bb`,
      }));
      if (heads) {
        tr.append(field(p, bounties, {
          min: '0', step: '0.1', placeholder: average, label: `${p} bounty, in starting bounties`,
        }));
      }
      body.append(tr);
    }
    // only the seats on screen count: a leftover entry for a seat this table
    // no longer has must not claim the game uses custom stacks
    const custom = seats.some(p => String(rows[p] ?? '').trim() || (heads && String(bounties[p] ?? '').trim()));
    summary.textContent = custom ? `${what} (custom)` : what;
    if (custom) details.open = true;
  }
  els.players.addEventListener('change', render);
  els.stack.addEventListener('input', () => {
    table.querySelectorAll('td:nth-child(2) input').forEach(i => { i.placeholder = els.stack.value || 'Stack'; });
  });
  render();
  return {
    config: () => stacksConfig(positionsFor(+els.players.value), rows, +els.stack.value || 100),
    scenario: () => ({
      seatStacks: JSON.parse(JSON.stringify(rows)),
      ...(average != null ? { seatBounties: JSON.parse(JSON.stringify(bounties)) } : {}),
    }),
    restore: value => {
      rows = JSON.parse(JSON.stringify(value?.seatStacks || {}));
      bounties = JSON.parse(JSON.stringify(value?.seatBounties || {}));
      render();
    },
    load: cfg => { rows = stacksFromConfig(cfg); bounties = bountiesFromConfig(cfg).rows; render(); },
    /** The bounties typed per seat. */
    bounties: () => bounties,
    /** Show the bounty column, `usual` being a blank seat's; null hides it. */
    showBounties: usual => {
      const next = usual == null ? null : String(usual);
      if (next === average) return;
      average = next;
      render();
    },
  };
}
