// A line on the Preflop Lab's form that says which seats may do something (limp,
// call a raise cold): a tick box for everyone or nobody, and a button for each
// seat, lit while that seat may. The answer is kept as {choice, off}:
//   choice   '' (everyone) | one of the line's own answers | 'pick'
//   off      with 'pick', the names of the seats that may not
// A line's own answers are its `usual`: { choice: seat => whether it may }. They
// still hold when the table gets other seats: only the small blind limps, with
// six players or with nine.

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

/** `all` is the tick box, `box` takes the seats. `table()` gives every seat at
 *  the form's table, `seats()` those the line is about; the others show a dash,
 *  and `why(seat)` says why. `name` names the row, `tip(seat, may)` says what a
 *  click does. */
export function createSeatList({ all, box, players }, { usual, table, seats, name, tip, why }, changed) {
  let answer = { choice: '', off: [] };

  /** Ticked for everyone, a dash for some, off when there is nobody to choose. */
  function paintAll() {
    const can = seats(), may = can.length - barredSeats(usual, can, answer).length;
    all.disabled = !can.length;
    all.checked = may > 0 && may === can.length;
    all.indeterminate = may > 0 && may < can.length;
  }

  function flip(seat) {
    const can = seats(), off = barredSeats(usual, can, answer);
    // a seat this table does not have keeps what was picked for it
    const away = answer.choice === 'pick' ? answer.off.filter(p => !can.includes(p)) : [];
    answer = answerFor(usual, can, can.filter(p => off.includes(p) !== (p === seat)));
    if (answer.choice === 'pick') answer.off = [...answer.off, ...away];
    paintAll();
    changed();
  }

  function render() {
    const can = seats();
    paintAll();
    box.replaceChildren(seatButtons(name, table(), {
      isOn: p => !barredSeats(usual, can, answer).includes(p),
      gap: p => (can.includes(p) ? '' : why(p)),
      tip,
      flip,
    }));
  }

  all.addEventListener('change', () => {
    answer = { choice: all.checked ? '' : 'none', off: [] };
    render();
    changed();
  });
  players.addEventListener('change', render);

  return {
    answer: () => ({ choice: answer.choice, off: answer.choice === 'pick' ? seats().filter(p => answer.off.includes(p)) : [] }),
    show({ choice, off }) {
      answer = { choice: choice === 'pick' || Object.hasOwn(usual, choice || '') ? choice : '', off: [...(off || [])] };
      render();
    },
    /** After a change of the seats the line is about. */
    render,
  };
}
