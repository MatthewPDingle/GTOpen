// Side games in the Preflop Lab's scenario form: the stand-up game, squid,
// a prize that only one seat can win, and seven-deuce. For the first three
// the form says how the round stands before the hand; the server works out
// what winning the pot changes for every seat
// (crates/solver/src/side_game.rs) and the solve counts it in every pot.
// Seven-deuce pays by the winner's cards, so it has no such number.
//
// A scenario keeps the game under `sideGame`, by seat NAME, so it survives a
// change of the number of players; the engine's `side_game` has one entry
// per seat. A game without one builds the config it always did (no key), and
// a scenario saved before the list existed has no `sideGame` and reads as
// none.
//
// Tournament payouts (ICM) cannot be combined with it, and the server
// refuses. While they are on the list shows none, greyed, with the reason as
// its tooltip; what the user set is kept and comes back when they go off.

export const SIDE_GAME_ICM_TIP = 'No side game while tournament payouts are on. Turn them off to pick one again.';

const KINDS = ['stand_up', 'squid', 'seat_prize', 'seven_deuce'];
const USUAL_AMOUNT = { stand_up: 1, squid: 1, seat_prize: 10, seven_deuce: 5 };

const num = value => {
  const v = Number(value);
  return Number.isFinite(v) && v > 0 ? v : 0;
};
const whole = value => Math.floor(num(value));

/**
 * A scenario's side game in one fixed shape for the seats at the table, or
 * null when there is none:
 *   { kind: 'stand_up', amount, seated: ['HJ'] }
 *   { kind: 'squid', amount, held: { SB: 2 }, raisedFrom, raisedAmount, potsLeft }
 *   { kind: 'seat_prize', amount, seat: 'SB' }
 *   { kind: 'seven_deuce', amount, suited: true, everyone: true }
 */
export function sideGameOf(saved, positions) {
  if (!saved || !KINDS.includes(saved.kind)) return null;
  const amount = num(saved.amount);
  if (saved.kind === 'stand_up') {
    return { kind: 'stand_up', amount, seated: positions.filter(p => (saved.seated || []).includes(p)) };
  }
  if (saved.kind === 'seat_prize') {
    return { kind: 'seat_prize', amount, seat: positions.includes(saved.seat) ? saved.seat : positions.at(-2) };
  }
  if (saved.kind === 'seven_deuce') {
    return { kind: 'seven_deuce', amount, suited: saved.suited !== false, everyone: saved.everyone !== false };
  }
  const held = {};
  for (const p of positions) if (whole(saved.held?.[p]) > 0) held[p] = whole(saved.held[p]);
  const raisedFrom = whole(saved.raisedFrom);
  return {
    kind: 'squid', amount, held,
    raisedFrom, raisedAmount: raisedFrom ? num(saved.raisedAmount) : 0,
    potsLeft: whole(saved.potsLeft),
  };
}

/** Engine fields: nothing at all without a side game. */
export function sideGameConfig(saved, positions) {
  const g = sideGameOf(saved, positions);
  if (!g) return {};
  if (g.kind === 'stand_up') {
    return { side_game: { kind: 'stand_up', amount: g.amount, standing: positions.map(p => !g.seated.includes(p)) } };
  }
  if (g.kind === 'seat_prize') {
    return { side_game: { kind: 'seat_prize', amount: g.amount, seat: positions.indexOf(g.seat) } };
  }
  // the rules are left out when they are the usual ones, as the engine does
  if (g.kind === 'seven_deuce') {
    return {
      side_game: {
        kind: 'seven_deuce', amount: g.amount,
        ...(g.suited ? {} : { suited: false }),
        ...(g.everyone ? {} : { everyone: false }),
      },
    };
  }
  return {
    side_game: {
      kind: 'squid', amount: g.amount, held: positions.map(p => g.held[p] || 0),
      ...(g.raisedFrom ? { raised_from: g.raisedFrom, raised_amount: g.raisedAmount } : {}),
      ...(g.potsLeft ? { pots_left: g.potsLeft } : {}),
    },
  };
}

/** The scenario field for a built game's config. */
export function sideGameFromConfig(cfg) {
  const g = cfg?.side_game;
  if (!g) return null;
  const at = i => cfg.positions[i];
  if (g.kind === 'stand_up') {
    return { kind: g.kind, amount: g.amount, seated: cfg.positions.filter((_, i) => !g.standing[i]) };
  }
  if (g.kind === 'seat_prize') return { kind: g.kind, amount: g.amount, seat: at(g.seat) };
  if (g.kind === 'seven_deuce') return sideGameOf(g, cfg.positions);
  return sideGameOf({
    kind: g.kind, amount: g.amount, held: Object.fromEntries(g.held.map((n, i) => [at(i), n])),
    raisedFrom: g.raised_from, raisedAmount: g.raised_amount, potsLeft: g.pots_left,
  }, cfg.positions);
}

/** Whether a game needs a GTOpen program that knows side games. */
export const usesSideGame = cfg => !!cfg?.side_game;
/** Whether it needs one that knows seven-deuce, which came later. */
export const usesSevenDeuce = cfg => cfg?.side_game?.kind === 'seven_deuce';

/** Whether a saved scenario's side game is the form's (`cur` is the form). */
export const sameSideGame = (scenario, cur, positions) =>
  JSON.stringify(sideGameOf(scenario?.sideGame, positions)) === JSON.stringify(sideGameOf(cur?.sideGame, positions));

/** The game's name for a line of text, or '' without one. */
export const sideGameName = cfg => ({
  stand_up: 'stand-up game', squid: 'squid game', seat_prize: 'a prize for one seat', seven_deuce: 'seven-deuce game',
}[cfg?.side_game?.kind] || '');

/** What winning the pot is worth to each player over not winning it, from
 *  `gains[winner][player]`: not winning is the average of the others' wins. */
export const sideWorth = gains => gains.map((row, p) => {
  const others = gains.filter((_, w) => w !== p);
  return row[p] - others.reduce((a, r) => a + r[p], 0) / Math.max(1, others.length);
});

const list = names => (names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`);
const bb = x => String(+x.toFixed(2));

/** `sideWorth` as one sentence, players with the same number together. */
export function sideWorthText(gains, names) {
  if (!Array.isArray(gains) || gains.length !== names.length) return '';
  const groups = new Map();
  sideWorth(gains).forEach((x, i) => {
    const key = bb(Math.max(0, x));
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(names[i]);
  });
  if (groups.size === 1) return `Winning the pot is worth ${[...groups.keys()][0]} bb extra to ${names.length === 2 ? 'both players' : 'everyone'}.`;
  const parts = [...groups].sort((a, b) => b[0] - a[0]);
  // most of the table is "everyone else", said last
  const most = parts.reduce((a, b) => (b[1].length > a[1].length ? b : a));
  const rest = most[1].length > 2 ? [...parts.filter(g => g !== most), [most[0], ['everyone else']]] : parts;
  return `Winning the pot is worth ${list(rest.map(([x, who]) => `${+x ? `${x} bb` : 'nothing'} extra to ${list(who)}`))}.`;
}

const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const tipped = (node, tip) => { node.dataset.tip = tip; return node; };
/** The small "?" whose tip also opens on a click. */
function aboutDot(name) {
  const dot = el('button', { type: 'button', className: 'info-dot', textContent: '?' });
  dot.setAttribute('aria-label', name);
  dot.setAttribute('data-tip-click', '');
  return dot;
}

/**
 * The form's list and the fields of the game picked. `select` is the list
 * inside its label, `box` the empty element under it, `players` the
 * number-of-players control.
 */
export function createSideGame({ select, box, players }, positionsFor, changed) {
  let state = { kind: '', seated: [], held: {}, seat: 'SB', raisedFrom: '', raisedAmount: '', potsLeft: '', suited: true, everyone: true, amounts: {} };
  let on = true; // false while tournament payouts hold the list at none
  const seats = () => positionsFor(+players.value);
  const scenario = () => (state.kind ? sideGameOf({ ...state, amount: amountOf(state.kind) }, seats()) : null);
  const amountOf = kind => state.amounts[kind] ?? USUAL_AMOUNT[kind];

  const worth = el('p', { className: 'pfl-side-worth', hidden: true });
  const worthText = el('span');
  worth.append(worthText, ' ', tipped(aboutDot('About the value of winning the pot'),
    'The solve adds this to every pot, on top of the money in it. It is what the rest of the round changes by '
    + 'when this pot is won, if everyone wins the later pots equally often. A split pot changes nothing, and '
    + 'nothing of it is raked. The bb values the solve shows include it.'));

  function numberField(text, tip, value, set, { min = '0', step = 'any', placeholder = '' } = {}) {
    const input = el('input', { type: 'number', min, step, value: value || '', placeholder });
    input.addEventListener('input', () => { set(input.value); changed(); });
    return tipped(el('label', {}, `${text} `, input), tip);
  }
  const amountField = (text, tip) => numberField(text, tip, amountOf(state.kind), v => { state.amounts[state.kind] = v; });

  /** One button a seat; lit while the player stands. */
  function standingPicker() {
    const row = el('div', { className: 'pfl-side-seats' });
    row.setAttribute('role', 'group');
    row.setAttribute('aria-label', 'Players still standing');
    for (const p of seats()) {
      const b = el('button', { type: 'button', textContent: p });
      const paint = () => {
        const stands = !state.seated.includes(p);
        b.classList.toggle('active', stands);
        b.setAttribute('aria-pressed', String(stands));
        b.dataset.tip = stands ? `${p} is still standing. Click once ${p} has won a pot.` : `${p} has won a pot and sits. Click to stand ${p} up.`;
      };
      b.addEventListener('click', () => {
        state.seated = state.seated.includes(p) ? state.seated.filter(x => x !== p) : [...state.seated, p];
        paint();
        changed();
      });
      paint();
      row.append(b);
    }
    return el('div', { className: 'pfl-side-field' },
      tipped(el('span', { textContent: 'Still standing' }), 'Everyone who has not won a pot yet this round. Click a seat to change it.'), row);
  }

  function heldTable() {
    const row = el('div', { className: 'pfl-side-seats held' });
    for (const p of seats()) {
      const input = el('input', { type: 'number', min: '0', step: '1', value: state.held[p] || '', placeholder: '0' });
      input.setAttribute('aria-label', `Squids ${p} holds`);
      input.addEventListener('input', () => { state.held[p] = input.value; changed(); });
      row.append(el('label', {}, el('span', { textContent: p }), input));
    }
    return el('div', { className: 'pfl-side-field' },
      tipped(el('span', { textContent: 'Squids held' }), 'How many squids each player has won so far this round.'), row);
  }

  function squidRules() {
    const more = el('details', { className: 'pfl-position-sizes pfl-side-more', open: !!(whole(state.potsLeft) || whole(state.raisedFrom)) },
      tipped(el('summary', { textContent: 'More squid rules' }), 'For rounds of a fixed length, and for squids that are worth more once a player has several.'));
    more.append(
      numberField('Pots left in the round',
        'For a round with a fixed number of pots: how many are left, this one included. Leave empty when the round ends as soon as only one player has no squid.',
        state.potsLeft, v => { state.potsLeft = v; }, { step: '1', placeholder: 'any' }),
      numberField('Squids for the higher price',
        'Some tables pay more for each squid once a player holds this many. Leave empty when the price never changes.',
        state.raisedFrom, v => { state.raisedFrom = v; }, { step: '1', placeholder: 'none' }),
      numberField('Higher price (bb)', 'What each squid of that player is then worth, all of them included.',
        state.raisedAmount, v => { state.raisedAmount = v; }),
    );
    return more;
  }

  function seatPicker() {
    const pick = el('select', {}, ...seats().map(p => new Option(p, p)));
    pick.value = scenario().seat;
    pick.addEventListener('change', () => { state.seat = pick.value; changed(); });
    return tipped(el('label', {}, 'Only for ', pick), 'The one seat that can win the prize, by winning the pot.');
  }

  function sevenDeuceRules() {
    const suited = el('input', { type: 'checkbox', checked: state.suited });
    suited.addEventListener('change', () => { state.suited = suited.checked; changed(); });
    const who = el('select', {}, new Option('everyone dealt in', 'all'), new Option('only players who stay in', 'in'));
    who.value = state.everyone ? 'all' : 'in';
    who.addEventListener('change', () => { state.everyone = who.value === 'all'; changed(); });
    return [
      tipped(el('label', { className: 'chk' }, suited, ' suited 7-2 counts too'), 'Clear it when only offsuit 7-2 wins the prize at your table.'),
      tipped(el('label', { className: 'pfl-wide' }, 'Who pays ', who),
        'Who pays when somebody wins with 7-2. "Only players who stay in" leaves out everyone who folded before the flop, so a hand that ends there pays nothing.'),
      el('p', { className: 'pfl-side-worth' }, 'A flop you send on counts it with two players, not with three. ', tipped(aboutDot('About the seven-deuce prize'),
        'The ranges before the flop count how often 7-2 wins the prize later in the hand, bluffs included. '
        + 'Setup/Solve Postflop pays the prize too when two players see the flop. With three it does not. A split pot pays nobody, and the prize is not raked. The bb values the solve shows include it.')),
    ];
  }

  function render() {
    select.value = on ? state.kind : '';
    worth.hidden = true;
    box.hidden = !on || !state.kind;
    if (box.hidden) { box.replaceChildren(); return; }
    const fields = {
      stand_up: () => [
        amountField('Loser pays each player (bb)', 'What the last player standing pays to every other player at the table when the round ends.'),
        standingPicker(),
      ],
      squid: () => [
        amountField('Each squid pays (bb)', 'When the round ends, a player without a squid pays this to every other player for each squid that player holds.'),
        heldTable(),
        squidRules(),
      ],
      seat_prize: () => [
        amountField('Prize (bb)', 'What the seat gets on top of the pot when it wins. If it does not, the prize stays up for later hands.'),
        seatPicker(),
      ],
      seven_deuce: () => [
        amountField('Each player pays (bb)', 'What each player pays to whoever wins the pot with 7-2, on top of the pot. Winning without showing counts too.'),
        ...sevenDeuceRules(),
      ],
    }[state.kind]();
    box.replaceChildren(...fields, worth);
  }

  select.addEventListener('change', () => { state.kind = select.value; render(); changed(); });
  players.addEventListener('change', render);
  render();

  return {
    /** Engine fields for the game on the form. */
    config: () => (on ? sideGameConfig(scenario(), seats()) : {}),
    /** What the user set, also while the list is held. */
    scenario: () => ({ sideGame: scenario() }),
    /** Fill the form from a scenario. */
    restore(value) {
      const g = sideGameOf(value?.sideGame, seats());
      state = {
        kind: g?.kind || '', seated: g?.seated || [], held: { ...g?.held }, seat: g?.seat || 'SB',
        raisedFrom: g?.raisedFrom || '', raisedAmount: g?.raisedAmount || '', potsLeft: g?.potsLeft || '',
        suited: g?.suited !== false, everyone: g?.everyone !== false,
        amounts: g ? { [g.kind]: g.amount } : {},
      };
      render();
    },
    /** Fill the form from a built or loaded game. */
    load(cfg) { this.restore({ sideGame: sideGameFromConfig(cfg) }); },
    /** Say what winning the pot is worth, from the estimate's `side_gains`. */
    showWorth(gains) {
      const text = sideWorthText(gains, seats());
      worthText.textContent = text;
      worth.hidden = !text;
    },
    /** Show none, greyed, while tournament payouts are on. */
    hold(held) {
      if (held !== on) return;
      on = !held;
      select.disabled = held;
      const label = select.closest('label');
      label?.classList.toggle('pfl-off', held);
      if (label && held) { label.dataset.sideTip = label.dataset.tip; label.dataset.tip = SIDE_GAME_ICM_TIP; }
      else if (label) { label.dataset.tip = label.dataset.sideTip; delete label.dataset.sideTip; }
      render();
    },
  };
}
