// A list on the Preflop Lab's form that says which seats may do something (limp,
// call a raise cold). It has the usual answers and "pick seats", which shows a
// button for each seat. An answer is {choice, off}:
//   choice   '' (everyone) | one of the list's own answers | 'pick'
//   off      with 'pick', the names of the seats that may not
// A list's own answers are its `usual`: { choice: seat => whether it may }.

import { seatButtons } from './seat_buttons.js';

/** Those of `seats` that may not. An unknown answer is everyone. */
export function barredSeats(usual, seats, { choice, off }) {
  if (choice === 'pick') return seats.filter(p => off?.includes(p));
  return Object.hasOwn(usual, choice || '') ? seats.filter(p => !usual[choice](p)) : [];
}

/** The answer that bars just the seats `off`: a usual one where it fits. */
export function answerFor(usual, seats, off) {
  const same = choice => String(barredSeats(usual, seats, { choice })) === String(off);
  const choice = ['', ...Object.keys(usual)].find(same) ?? 'pick';
  return { choice, off: choice === 'pick' ? off : [] };
}

/** The list and, under it, the seats to pick. `seats()` gives those it is about
 *  at the form's table, `name` names the row, `tip(seat, may)` says what a click does. */
export function createSeatList({ select, box, players }, { usual, seats, name, tip }, changed) {
  let off = [];    // the seats that may not while picking
  let before = ''; // the choice before this one

  function render() {
    box.hidden = select.value !== 'pick' || select.disabled;
    if (box.hidden) return;
    box.replaceChildren(seatButtons(name, seats(), {
      isOn: p => !off.includes(p),
      tip,
      flip: p => {
        off = off.includes(p) ? off.filter(x => x !== p) : [...off, p];
        changed();
      },
    }));
  }

  select.addEventListener('change', () => {
    // the seats start as the choice before left them
    if (select.value === 'pick') off = barredSeats(usual, seats(), { choice: before });
    before = select.value;
    render();
    changed();
  });
  players.addEventListener('change', render);

  return {
    answer: () => ({ choice: select.value, off: select.value === 'pick' ? seats().filter(p => off.includes(p)) : [] }),
    show(answer) {
      select.value = before = answer.choice === 'pick' || Object.hasOwn(usual, answer.choice || '') ? answer.choice : '';
      off = [...(answer.off || [])];
      render();
    },
    /** After a change of the seats the list is about. */
    render,
  };
}
