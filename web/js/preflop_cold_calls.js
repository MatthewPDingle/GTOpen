// Who may cold call in the Preflop Lab: call a raise before having acted (a
// blind that calls a raise counts). A seat that may not raises or folds there.
//
// The list has the usual answers (everyone, the big blind only, nobody) and
// "pick seats", which shows a button for each seat. A scenario keeps it as
//   coldCalls   '' (everyone, like a scenario from before the list existed)
//               | 'bb' | 'none' | 'pick'
//   noColdCall  with 'pick', the names of the seats that may not
// The engine takes the seats that may not as `no_cold_call_seats`, and leaves
// them the call where they have nothing else: against an all-in, or a raise
// nobody can raise again. A game where everyone may has no such key.

import { preflopOrder, straddleConfig } from './preflop_straddle.js';
import { seatButtons } from './seat_buttons.js';

const choiceOf = value => (['bb', 'none', 'pick'].includes(value) ? value : '');

/** The seats that can meet a raise before they act: all but the first to act. */
function coldSeats(config) {
  const first = preflopOrder(config)[0];
  return config.positions.filter((_, i) => i !== first);
}

/** Those of `seats` a scenario leaves without a cold call. */
function barred(seats, scenario) {
  switch (choiceOf(scenario.coldCalls)) {
    case 'bb': return seats.filter(p => p !== 'BB');
    case 'none': return seats;
    case 'pick': return seats.filter(p => scenario.noColdCall?.includes(p));
    default: return [];
  }
}

/** Engine fields: nothing at all when everyone may cold call. */
export function coldCallConfig(positions, scenario) {
  const off = barred(coldSeats({ positions, ...straddleConfig(positions, scenario) }), scenario);
  return off.length ? { no_cold_call_seats: off.map(p => positions.indexOf(p)) } : {};
}

/** Whether a game needs a GTOpen program that knows the setting. */
export const usesColdCalls = cfg => !!cfg?.no_cold_call_seats?.length;

/** The scenario fields for a loaded game. */
export function coldCallsFromConfig(cfg) {
  const seats = coldSeats(cfg);
  const off = seats.filter(p => cfg.no_cold_call_seats?.includes(cfg.positions.indexOf(p)));
  const same = coldCalls => String(barred(seats, { coldCalls })) === String(off);
  const coldCalls = ['', 'none', 'bb'].find(same) ?? 'pick';
  return { coldCalls, noColdCall: coldCalls === 'pick' ? off : [] };
}

/** The form's list and, under it, the seats to pick. `table()` gives the
 *  form's {positions, scenario}: a straddle changes who acts first. */
export function createColdCalls({ select, box, players }, table, changed) {
  let off = [];    // the seats without a cold call while picking
  let before = ''; // the choice before this one
  const seats = () => {
    const { positions, scenario } = table();
    return coldSeats({ positions, ...straddleConfig(positions, scenario) });
  };

  function render() {
    box.hidden = select.value !== 'pick';
    if (box.hidden) return;
    box.replaceChildren(seatButtons('Seats that may cold call', seats(), {
      isOn: p => !off.includes(p),
      tip: (p, may) => (may ? `${p} may cold call. Click for raise or fold only.` : `${p} raises or folds against a raise. Click to let ${p} cold call.`),
      flip: p => {
        off = off.includes(p) ? off.filter(x => x !== p) : [...off, p];
        changed();
      },
    }));
  }
  function show({ coldCalls, noColdCall }) {
    select.value = before = choiceOf(coldCalls);
    off = [...(noColdCall || [])];
    render();
  }

  select.addEventListener('change', () => {
    // the seats start as the choice before left them
    if (select.value === 'pick') off = barred(seats(), { coldCalls: before });
    before = select.value;
    render();
    changed();
  });
  players.addEventListener('change', render);

  return {
    /** The scenario fields the form holds now. */
    scenario: () => ({ coldCalls: select.value, noColdCall: select.value === 'pick' ? seats().filter(p => off.includes(p)) : [] }),
    restore: show,
    load: cfg => show(coldCallsFromConfig(cfg)),
    /** After a change of who acts first. */
    render,
  };
}
