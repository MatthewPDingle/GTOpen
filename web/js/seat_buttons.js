// A row of buttons, one per seat, lit while it is on. For choices that each
// player of a table has or has not (still standing, may cold call).

/** `isOn(seat)` reads the choice, `flip(seat)` changes it, `tip(seat, on)` says
 *  what a click does. A seat without the choice shows a dash in its place:
 *  `gap(seat)` gives the reason, and nothing for the others. */
export function seatButtons(name, seats, { isOn, flip, tip, gap }) {
  const row = document.createElement('div');
  row.className = 'pfl-seats';
  row.setAttribute('role', 'group');
  row.setAttribute('aria-label', name);
  for (const seat of seats) {
    const reason = gap?.(seat);
    if (reason) {
      const dash = document.createElement('span');
      dash.textContent = '–';
      dash.dataset.tip = reason;
      row.append(dash);
      continue;
    }
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = seat;
    const paint = () => {
      const on = isOn(seat);
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', String(on));
      b.dataset.tip = tip(seat, on);
    };
    b.addEventListener('click', () => { flip(seat); paint(); });
    paint();
    row.append(b);
  }
  return row;
}
