// Straddles in the Preflop Lab's scenario form.
//
// One list picks the usual set-ups (none, the first seat, two or three
// straddles from the first seat, the button with either order of action,
// another seat). The line under it says who posts what and who acts first;
// it opens to the three settings the list fills in: who posts, who acts
// first, and the amounts.
//
// A scenario keeps the straddle as
//   straddle         the first straddle in bb (0 = none), as it always has
//   straddleType     '' (one straddle on the first seat) | 'utg2' | 'utg3' | 'btn' | 'seat'
//   straddleSeat     the seat's name, with 'seat'
//   straddleFirst    'utg' when the first seat starts the action and the
//                    straddler acts after the blinds; '' = the seat after
//                    the straddle starts
//   straddleAmounts  'a,b,c' when the later straddles are not plain doubles
//
// The engine takes one straddle on the first seat as `utg_straddle: true`
// (unchanged since it was added, so those games and their saves stay what
// they were) and everything else as `straddle: {seats, utg_first}`, with the
// amounts in `posts` either way.

const COUNT = { utg: 1, utg2: 2, utg3: 3 };

/** Seats that can straddle: everyone but the blinds (nobody heads-up, nor at
 *  a table without blinds, where the button is the last seat). */
const straddleSeatsOf = positions => positions.length < 3 || positions.at(-1) === 'BTN' ? [] : positions.slice(0, -2);

const doubles = (first, count) => Array.from({ length: count }, (_, i) => first * 2 ** i);

const parseAmounts = text => String(text ?? '').split(',').map(x => parseFloat(x)).filter(x => Number.isFinite(x) && x > 0);

/** A scenario's straddle as {type, seat, first, amounts}, type 'none' when off. */
export function readStraddle(scenario = {}) {
  const first = Number(scenario.straddle ?? 0);
  if (!(first > 0)) return { type: 'none', seat: '', first: '', amounts: [] };
  const type = ['utg2', 'utg3', 'btn', 'seat'].includes(scenario.straddleType) ? scenario.straddleType : 'utg';
  const count = COUNT[type] || 1;
  const typed = parseAmounts(scenario.straddleAmounts);
  return {
    type,
    seat: type === 'seat' ? String(scenario.straddleSeat || '') : '',
    first: scenario.straddleFirst === 'utg' && !COUNT[type] ? 'utg' : '',
    amounts: typed.length === count && typed[0] === first ? typed : doubles(first, count),
  };
}

/** The scenario fields for a straddle (every key, so two scenarios compare). */
export function straddleScenario(state) {
  const off = !state || state.type === 'none';
  const amounts = off ? [] : state.amounts;
  const plain = amounts.every((a, i) => a === amounts[0] * 2 ** i);
  return {
    straddle: off ? 0 : amounts[0],
    straddleType: off || state.type === 'utg' ? '' : state.type,
    straddleSeat: !off && state.type === 'seat' ? state.seat : '',
    straddleFirst: off ? '' : state.first,
    straddleAmounts: plain ? '' : amounts.join(','),
  };
}

/**
 * The straddle as this table can have it: the same shape, with what the
 * table has no seat for brought down to what it has (three straddles at
 * five players become two, the button three-handed is the first seat).
 */
export function fitStraddle(positions, state) {
  const seats = straddleSeatsOf(positions);
  if (!state || state.type === 'none' || !seats.length) return { type: 'none', seat: '', first: '', amounts: [] };
  let { type, seat, first } = state;
  const button = seats.length - 1;
  if (COUNT[type]) {
    type = ['utg', 'utg2', 'utg3'][Math.min(COUNT[type], seats.length) - 1];
  } else {
    const at = type === 'btn' ? button : seats.indexOf(seat);
    type = at <= 0 ? 'utg' : at === button ? 'btn' : 'seat';
    seat = type === 'seat' ? seats[at] : '';
  }
  if (COUNT[type]) { seat = ''; first = ''; }
  const count = COUNT[type] || 1;
  const given = (state.amounts || []).slice(0, count);
  const amounts = doubles(given[0] > 0 ? given[0] : 2, count).map((d, i) => given[i] > 0 ? given[i] : d);
  return { type, seat, first, amounts };
}

/** {seats: [index], amounts, utgFirst} for the table, or null without a straddle. */
export function straddleSetup(positions, scenario) {
  const state = fitStraddle(positions, readStraddle(scenario));
  if (state.type === 'none') return null;
  const all = straddleSeatsOf(positions);
  const seats = COUNT[state.type] ? all.slice(0, COUNT[state.type]).map((_, i) => i)
    : [state.type === 'btn' ? all.length - 1 : all.indexOf(state.seat)];
  return { seats, amounts: state.amounts, utgFirst: state.first === 'utg' };
}

/** What a straddle adds to the blinds' posts (checked: at least double each time). */
export function straddlePosts(positions, scenario, posts) {
  const first = Number(scenario?.straddle ?? 0);
  if (first === 0) return posts;
  const setup = Number.isFinite(first) && first > 0 ? straddleSetup(positions, scenario) : null;
  if (!setup) throw new Error('A straddle requires 3+ players and an amount of at least 2 bb.');
  let least = 2;
  setup.seats.forEach((seat, i) => {
    const amount = setup.amounts[i];
    if (!Number.isFinite(amount) || amount < least) {
      throw new Error(`${positions[seat]}'s straddle must be at least ${least} bb, double the post before it.`);
    }
    posts[seat] = amount;
    least = 2 * amount;
  });
  return posts;
}

/** The engine's straddle fields for the table (the amounts go in `posts`). */
export function straddleConfig(positions, scenario) {
  const setup = straddleSetup(positions, scenario);
  if (!setup) return {};
  if (setup.seats.length === 1 && setup.seats[0] === 0) return { utg_straddle: true };
  return { straddle: { seats: setup.seats, ...(setup.utgFirst ? { utg_first: true } : {}) } };
}

/** Seat indices holding a straddle in a game's config, in posting order. */
export function straddleSeats(config) {
  return config?.straddle?.seats || (config?.utg_straddle ? [0] : []);
}

/** A game's seats in the order they act before the flop. */
export function preflopOrder(config) {
  const n = config?.positions?.length || 0;
  const seats = straddleSeats(config);
  const late = config?.straddle?.utg_first ? seats[0] : null;
  if (late != null) return [...Array.from({ length: n }, (_, i) => i).filter(i => i !== late), late];
  const start = seats.length ? (seats[seats.length - 1] + 1) % n : 0;
  return Array.from({ length: n }, (_, i) => (start + i) % n);
}

/** The scenario fields for a game's config (loading a saved game into the form). */
export function straddleFromConfig(config) {
  const seats = straddleSeats(config);
  if (!seats.length) return straddleScenario(null);
  const positions = config.positions;
  const amounts = seats.map(s => config.posts[s]);
  const run = seats.every((s, i) => s === i);
  const type = run && seats.length <= 3 ? ['utg', 'utg2', 'utg3'][seats.length - 1]
    : seats[0] === positions.length - 3 ? 'btn' : 'seat';
  return straddleScenario(fitStraddle(positions, {
    type, seat: positions[seats[0]], first: config.straddle?.utg_first ? 'utg' : '', amounts,
  }));
}

/** The list's entries for a table: [{value, label}]. */
export function straddleChoices(positions) {
  const seats = straddleSeatsOf(positions);
  const out = [{ value: 'none', label: 'none' }];
  if (!seats.length) return out;
  const [a, b, c] = seats;
  out.push({ value: 'utg', label: a });
  if (b) out.push({ value: 'utg2', label: `${a} + ${b} (double)` });
  if (c) out.push({ value: 'utg3', label: `${a} + ${b} + ${c} (triple)` });
  if (b) {
    // (three-handed the button is the first seat: the entry above)
    out.push({ value: 'btn', label: 'Button · SB acts first' });
    out.push({ value: 'btn-utg', label: `Button · ${a} acts first` });
  }
  if (c) out.push({ value: 'seat', label: 'another seat…' });
  return out;
}

/** The list entry a straddle shows as. */
export const choiceOf = state => state.type === 'btn' && state.first === 'utg' ? 'btn-utg' : state.type;

/** "BTN posts 2 bb · SB acts first · BTN acts last · minimum open 4 bb" */
export function straddleSummary(positions, scenario) {
  const setup = straddleSetup(positions, scenario);
  if (!setup) return '';
  const order = preflopOrder({ positions, ...straddleConfig(positions, scenario) });
  const posts = setup.seats.map((s, i) => `${positions[s]} posts ${setup.amounts[i]} bb`).join(', ');
  const last = setup.seats[setup.seats.length - 1];
  // a straddle on the first seat needs no reminder of who acts last
  const lastText = setup.seats[0] === 0 ? '' : ` · ${positions[last]} acts last`;
  return `${posts} · ${positions[order[0]]} acts first${lastText} · minimum open ${2 * setup.amounts[setup.amounts.length - 1]} bb`;
}

/** The straddle controls of the scenario form. */
export function createStraddle(els, positionsFor, changed) {
  let state = { type: 'none', seat: '', first: '', amounts: [] };
  const table = () => positionsFor(+els.players.value);
  const option = (value, label, disabled = false) => {
    const o = new Option(label, value);
    o.disabled = disabled;
    return o;
  };

  function render() {
    const positions = table();
    const seats = straddleSeatsOf(positions);
    state = fitStraddle(positions, state);
    const on = state.type !== 'none';
    els.straddleType.replaceChildren(...straddleChoices(positions).map(c => option(c.value, c.label)));
    els.straddleType.value = choiceOf(state);
    els.straddleType.disabled = !seats.length;
    els.straddle.disabled = !on;
    if (on && document.activeElement !== els.straddle) els.straddle.value = state.amounts[0];
    els.straddleMore.hidden = !on;
    if (!on) return;
    const scenario = straddleScenario(state);
    els.straddleNote.textContent = straddleSummary(positions, scenario);

    const several = COUNT[state.type] > 1;
    const setup = straddleSetup(positions, scenario);
    const posted = setup.seats.map(s => positions[s]);
    els.straddleSeat.replaceChildren(
      ...(several ? [option('', posted.join(' + '))] : []),
      ...seats.map(p => option(p, p)));
    els.straddleSeat.value = several ? '' : posted[0];

    const after = positions[(setup.seats[setup.seats.length - 1] + 1) % positions.length];
    const who = state.type === 'btn' ? 'the button' : posted[0];
    // the first seat can only start the action around one straddle that is not its own
    const fixed = several || setup.seats[0] === 0;
    els.straddleFirst.replaceChildren(
      option('', `${after}, the seat after the straddle`),
      option('utg', `${positions[0]}, ${who} acts after the blinds`, fixed));
    els.straddleFirst.value = state.first;
    els.straddleFirst.disabled = fixed;

    if (document.activeElement !== els.straddleAmounts) els.straddleAmounts.value = state.amounts.join(', ');
  }

  const update = () => { render(); changed(); };

  els.straddleType.addEventListener('change', () => {
    const value = els.straddleType.value;
    const first = state.amounts[0] > 0 ? state.amounts[0] : (+els.straddle.value > 0 ? +els.straddle.value : 2);
    if (value === 'none') state = { type: 'none', seat: '', first: '', amounts: [] };
    else if (value === 'seat') {
      // start on the seat after the first one, and show where to change it
      state = { type: 'seat', seat: table()[1], first: '', amounts: [first] };
      els.straddleMore.open = true;
    } else {
      const type = value === 'btn-utg' ? 'btn' : value;
      state = { type, seat: '', first: value === 'btn-utg' ? 'utg' : '', amounts: doubles(first, COUNT[type] || 1) };
    }
    update();
  });
  els.straddle.addEventListener('input', () => {
    const first = +els.straddle.value;
    if (state.type === 'none' || !(first > 0)) return;
    state.amounts = doubles(first, state.amounts.length);
    update();
  });
  els.straddleSeat.addEventListener('change', () => {
    if (!els.straddleSeat.value) return;
    state = { type: 'seat', seat: els.straddleSeat.value, first: state.first, amounts: [state.amounts[0]] };
    update();
  });
  els.straddleFirst.addEventListener('change', () => {
    state.first = els.straddleFirst.value === 'utg' ? 'utg' : '';
    update();
  });
  els.straddleAmounts.addEventListener('input', () => {
    const typed = parseAmounts(els.straddleAmounts.value);
    if (typed.length !== state.amounts.length) return;
    state.amounts = typed;
    update();
  });
  els.straddleAmounts.addEventListener('change', render);
  els.straddle.addEventListener('change', render);
  els.players.addEventListener('change', render);
  render();

  return {
    /** The scenario fields the form holds now. */
    scenario: () => straddleScenario(state),
    /** Show a scenario's straddle. */
    restore(scenario) { state = fitStraddle(positionsFor(+scenario.players || +els.players.value), readStraddle(scenario)); render(); },
    /** Show a loaded game's straddle. */
    load(config) { state = readStraddle(straddleFromConfig(config)); render(); },
    /** True for the one straddle the pre-solved charts cover: the first seat alone. */
    classic: () => state.type === 'utg',
    render,
  };
}
