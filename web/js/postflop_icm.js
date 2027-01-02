// Tournament (ICM) payoffs for postflop spots: a collapsible panel that turns
// the spot request's `icm` on and off, on the Setup/Solve Postflop page for
// two, three or four players; the Preflop Lab's flop exports fill it in. Bounties
// are counted in starting bounties here too (preflop_bounties.js).

import { holdRakeBoxes, releaseRakeBoxes } from './icm_rake.js';
import { BOUNTY_KINDS, bountiesConfig, bountiesFromConfig, paidPlaces, showBountyRate } from './preflop_bounties.js';

const parseNums = text => String(text || '').split(/[\s,]+/).filter(Boolean);

/** What a spot with tournament payouts is called where its pot and stacks are
 *  named ('' for a cash game). */
export const payoutsText = icm =>
  (!icm ? '' : icm.bounties ? 'tournament payouts and bounties' : 'tournament payouts');

/** The tournament payouts of a spot request as one canonical string, or null
 *  when it has none. The page sends empty lists and its own field order; the
 *  server's echo drops empty lists and orders fields its own way. Comparing
 *  the raw JSON made every tournament spot look as if SETUP had changed, so
 *  the solve button rebuilt the tree and threw the node locks away. */
export function icmFingerprint(icm) {
  if (!icm) return null;
  const num = x => Math.round(+x * 1e6) / 1e6; // as for the pot and stacks in spotFingerprint
  const b = icm.bounties;
  return JSON.stringify([
    (icm.payouts || []).map(num),
    icm.behind ? icm.behind.map(num) : null,
    (icm.others || []).map(num),
    (icm.field_groups || []).map(g => [+g.count, num(g.stack)]),
    // Even a small difference can reverse the order of two eliminations.
    ...(icm.before_hand ? [icm.before_hand] : []),
    ...(b ? [[b.seats.map(num), num(b.elsewhere || 0), num(b.paid)]] : []),
  ]);
}

/** How many players a request's `icm` has outside the hand. */
export const playersElsewhere = icm =>
  (icm.others || []).length + (icm.field_groups || []).reduce((n, g) => n + g.count, 0);

/** The request's `bounties` from the form's fields: `names` are the players
 *  in the hand in the order they act, `icm` the rest of the request. */
export const spotBounties = (state, names, icm) =>
  bountiesConfig(state, names, state.rows, playersElsewhere(icm), paidPlaces(icm.payouts));

/** The form's fields for a request's or export's `icm`. */
export const spotBountyFields = (icm, names) =>
  bountiesFromConfig({ positions: names, icm: { ...icm, field: icm?.others || [] } });

const STACK_GROUP = /^(\d+)[x×]([\d.]+(?:e[+-]?\d+)?)$/i;

/** Whether a text is a list of stacks, not one number. */
export function isStackList(text) {
  const parts = parseNums(text);
  return parts.length > 1 || STACK_GROUP.test(parts[0] || '');
}

/** "35, 22, 144x25" -> { others: [35, 22], field_groups: [{count: 144, stack: 25}] } */
export function parseStacks(text) {
  const others = [];
  const field_groups = [];
  for (const tok of parseNums(text)) {
    const m = tok.match(STACK_GROUP);
    if (m) {
      const count = Number(m[1]), stack = Number(m[2]);
      if (!(count >= 1) || !(stack > 0) || !Number.isFinite(stack)) throw new Error(`ICM: bad stack group "${tok}"`);
      field_groups.push({ count, stack });
    } else {
      const x = Number(tok);
      if (!(x > 0) || !Number.isFinite(x)) throw new Error(`ICM: other players' stacks must be positive numbers ("${tok}")`);
      others.push(x);
    }
  }
  return { others, field_groups };
}

export function formatStacks(icm) {
  const parts = (icm.others || []).map(String);
  for (const g of icm.field_groups || []) parts.push(`${g.count}x${g.stack}`);
  return parts.join(', ');
}

/**
 * Builds the panel after `anchor`. `seats` = 2 shows the chips-behind fields
 * (heads-up spots have one effective stack). Multiway spots take each stack
 * from the player rows. `setSeats` changes the seat count. `seatNames`
 * gives the players' names in acting order. `onChange` runs after every edit.
 */
export function createPostflopIcm(anchor, {
  seats = 2, seatNames = () => ['1st', '2nd', '3rd'], onChange = () => {}, stackKey = () => '',
} = {}) {
  // Starting stacks belong to one pot and set of stacks behind. A board,
  // range or payout edit keeps the hand, a new chip setup does not.
  let beforeHand = null;
  // The on/off box always shows, so whether a spot uses tournament payouts
  // reads without opening anything; its fields appear when it is on.
  const details = document.createElement('div');
  details.className = 'postflop-icm';
  const onRow = document.createElement('div');
  onRow.className = 'postflop-icm-on';
  const on = document.createElement('label');
  on.className = 'check';
  const onBox = document.createElement('input');
  onBox.type = 'checkbox';
  on.append(onBox, ' tournament payouts (ICM)');
  const about = document.createElement('button');
  about.type = 'button';
  about.className = 'info-dot';
  about.textContent = '?';
  about.setAttribute('aria-label', 'About tournament payouts');
  about.setAttribute('data-tip-click', '');
  about.dataset.tip = 'Hands are valued in prize money instead of chips (ICM), so busting costs more than '
    + 'doubling up wins. Results still read in big blinds, stacks use the pot’s units, and there is no rake. '
    + 'A flop sent from a Preflop Lab tournament game fills this in.';
  onRow.append(on, about);
  details.append(onRow);
  const grid = document.createElement('div');
  grid.className = 'pfl-grid2';
  const payouts = document.createElement('textarea');
  payouts.rows = 2;
  payouts.placeholder = 'e.g. 50, 30, 20';
  payouts.setAttribute('aria-label', 'Prize for each place, first place first');
  const payLabel = document.createElement('label');
  payLabel.style.gridColumn = '1 / -1';
  payLabel.append('Payouts, first place first ', payouts);
  const others = document.createElement('textarea');
  others.rows = 2;
  others.placeholder = 'e.g. 35, 22, 144x25';
  others.setAttribute('aria-label', 'Stacks of every other player still in');
  const othersLabel = document.createElement('label');
  othersLabel.style.gridColumn = '1 / -1';
  othersLabel.dataset.tip = 'Everyone still in the tournament but not in this hand: players who folded at '
    + 'this table, and players at other tables. "144x25": 144 players with 25 each.';
  othersLabel.append('Other players’ stacks ', others);
  const behind = [];
  const behindLabels = [];
  {
    for (const who of ['OOP', 'IP']) {
      const input = document.createElement('input');
      input.type = 'number'; input.min = '0'; input.step = 'any';
      input.placeholder = 'effective stack';
      const label = document.createElement('label');
      label.dataset.tip = `${who} chips behind at the start of the solve. Chips past the effective stack `
        + 'are never at risk but count for ICM.';
      label.append(`${who} chips behind `, input);
      behind.push(input);
      behindLabels.push(label);
      label.hidden = seats !== 2;
      grid.append(label);
    }
  }
  // Bounties: the kind, and with one each player's bounty, the average of
  // everyone else and what a bounty was at the start. `held` keeps the exact
  // bounties of a spot that filled the form until one of these is edited.
  let held = null;
  let bountyPaid;
  const kind = document.createElement('select');
  kind.innerHTML = BOUNTY_KINDS.map(k => `<option value="${k.id}">${k.label}</option>`).join('');
  const kindLabel = document.createElement('label');
  kindLabel.style.gridColumn = '1 / -1';
  kindLabel.dataset.tip = 'For tournaments that pay for knocking players out. A flop sent from a Preflop Lab game '
    + 'with bounties fills this in.';
  kindLabel.append('Bounties ', kind);
  const bountyBox = (text, tip) => {
    const input = document.createElement('input');
    input.type = 'number'; input.min = '0'; input.step = 'any';
    const label = document.createElement('label');
    label.dataset.tip = tip;
    const name = document.createElement('span');
    name.textContent = text;
    label.append(name, input);
    return { input, label, name };
  };
  const own = [0, 1, 2, 3].map(() => bountyBox('',
    'This player’s bounty, counted in starting bounties: 3 is three times what everyone started with. '
    + 'Leave empty for the average.'));
  const average = bountyBox('Average bounty (x start)',
    'The average bounty of the other players still in, counted in starting bounties.');
  const start = bountyBox('Starting bounty', 'What each player’s bounty was at the start, in the same unit as the payouts.');
  const bountyBoxes = [...own, average, start];
  grid.append(payLabel, othersLabel, kindLabel, ...bountyBoxes.map(b => b.label));
  details.append(grid);
  anchor.after(details);
  // ICM solves need rake 0 (the server refuses otherwise), so the panel's
  // rake fields are driven to 0 and greyed out while ICM is on (icm_rake.js
  // says why in a tooltip). What they held is kept here and given back when
  // ICM goes off.
  const rakes = [...anchor.querySelectorAll('input[id*="rake"]')];
  let rakeStash = null;

  function holdRake() {
    if (rakeStash) return;
    rakeStash = rakes.map(el => ({ el, value: el.value }));
    for (const el of rakes) el.value = '0';
    holdRakeBoxes(rakes);
  }
  /** Give the fields back; `restore` puts the remembered numbers in, which is
   *  what turning ICM off means. A newly loaded spot (set) must keep the
   *  numbers it just wrote instead. */
  function releaseRake(restore) {
    if (!rakeStash) return;
    for (const { el, value } of rakeStash) {
      if (restore) el.value = value;
    }
    releaseRakeBoxes(rakes);
    rakeStash = null;
  }

  function render() {
    if (onBox.checked) holdRake();
    else releaseRake(false);
    grid.hidden = !onBox.checked;
    // a mystery bounty is the average prize for everyone
    const names = players();
    own.forEach((b, i) => {
      b.label.hidden = !['ko', 'pko'].includes(kind.value) || i >= names.length;
      b.name.textContent = `${names[i] ?? ''} bounty (x start)`;
      b.input.placeholder = average.input.value || 'average';
    });
    average.label.hidden = start.label.hidden = !kind.value;
  }
  const players = () => (seats > 2 ? seatNames() : ['OOP', 'IP']);
  const changed = () => { render(); onChange(); };
  onBox.addEventListener('change', () => {
    if (!onBox.checked) releaseRake(true); // the user turned ICM off
    changed();
  });
  for (const el of [payouts, others, ...behind]) el.addEventListener('input', changed);
  kind.addEventListener('change', () => {
    bountyPaid = undefined;
    showBountyRate(kind, bountyPaid);
    if (kind.value && !average.input.value.trim()) average.input.value = '1';
  });
  // the payouts and the other players decide too: they say how many bounties
  // there are and whether a mystery tournament has started paying them
  for (const el of [payouts, others, ...bountyBoxes.map(b => b.input)]) el.addEventListener('input', () => { held = null; });
  for (const el of bountyBoxes.map(b => b.input)) el.addEventListener('input', changed);
  kind.addEventListener('change', () => { held = null; changed(); });
  render();

  return {
    /** The request's `icm`, or undefined when off. Throws on bad input. */
    request() {
      if (!onBox.checked) return undefined;
      const pay = parseNums(payouts.value).map(Number);
      if (!pay.length || pay.some(p => !Number.isFinite(p) || p < 0)) {
        throw new Error('ICM payouts must be a list of non-negative prizes, first place first.');
      }
      const icm = { payouts: pay, ...parseStacks(others.value) };
      if (beforeHand?.stacks.length === seats && beforeHand.key === stackKey()) {
        icm.before_hand = beforeHand.stacks.slice();
      }
      if (seats === 2 && behind.some(b => b.value.trim() !== '')) {
        if (behind.some(b => b.value.trim() === '')) throw new Error('ICM: give both players’ chips behind, or neither.');
        icm.behind = behind.map(b => Number(b.value));
      }
      // A label can be edited or shared by two seats. Key bounties by seat.
      const names = players().map((_, i) => String(i));
      const bounties = held?.seats.length === names.length ? held : spotBounties({
        bounty: kind.value, bountyPaid, startBounty: start.input.value, avgBounty: average.input.value,
        rows: Object.fromEntries(names.map((n, i) => [n, own[i].input.value])),
      }, names, icm);
      if (bounties) icm.bounties = bounties;
      return icm;
    },
    /** Fill from a request's or export's `icm` (falsy turns ICM off). */
    set(icm) {
      // The spot's rake (if the caller just wrote one) is the new baseline:
      // drop the previous spot's held numbers without putting them back.
      releaseRake(false);
      onBox.checked = !!icm;
      beforeHand = icm?.before_hand ? { stacks: icm.before_hand.slice(), key: stackKey() } : null;
      if (icm) {
        payouts.value = (icm.payouts || []).join(', ');
        others.value = formatStacks(icm);
        // as exact as the effective stack: a player who loses all of it must
        // have nothing left, or their bounty would not be paid
        behind.forEach((b, i) => { b.value = icm.behind ? String(icm.behind[i]) : ''; });
      }
      held = icm?.bounties || null;
      const names = held ? own.slice(0, held.seats.length).map((_, i) => String(i)) : [];
      const fields = spotBountyFields(icm, names);
      bountyPaid = fields.bountyPaid;
      showBountyRate(kind, bountyPaid);
      kind.value = fields.bounty;
      start.input.value = fields.startBounty;
      average.input.value = fields.avgBounty;
      own.forEach((b, i) => { b.input.value = fields.rows[String(i)] ?? ''; });
      render();
    },
    get on() { return onBox.checked; },
    /** Only heads-up needs separate chips-behind boxes. */
    setSeats(n) {
      seats = n === 3 || n === 4 ? n : 2;
      for (const l of behindLabels) l.hidden = seats !== 2;
      render();
    },
    /** Show the players' names after they changed. */
    showNames: render,
  };
}
