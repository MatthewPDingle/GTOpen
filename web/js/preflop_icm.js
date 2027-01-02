// Tournament (ICM) payouts for the Preflop Lab. With ICM on, every terminal
// pays the change in Malmuth–Harville prize equity, in bb equivalents.

import { holdRakeBoxes, releaseRakeBoxes } from './icm_rake.js';
import { SHORT_STACK } from './preflop_ahead.js';
import { NET_3P_PRIZES_LEVEL } from './preflop_leafnet.js';
import { formatStacks, isStackList, parseStacks, playersElsewhere } from './postflop_icm.js';
import {
  BOUNTY_KINDS, PRESET_START_BOUNTY, bountiesConfig, bountiesFromConfig, knockoutText, paidPlaces, showBountyRate, usualBounty,
} from './preflop_bounties.js';

/**
 * An approximate standard payout structure: prizes for places 1..paid of an
 * MTT with `entrants` players, in % of the prize pool. Prizes fall as 1/place
 * with a min cash of 1.5 buy-ins. Real structures pay in bands; ICM only
 * needs the rough shape.
 */
export function standardPayouts(entrants = 1000, paidFrac = 0.15) {
  const paid = Math.max(1, Math.round(entrants * paidFrac));
  const minCash = 1.5 / entrants; // fraction of the pool
  let raw = Array.from({ length: paid }, (_, k) => 1 / (k + 1));
  const s = raw.reduce((a, b) => a + b, 0);
  raw = raw.map(x => Math.max(x / s, minCash));
  const t = raw.reduce((a, b) => a + b, 0);
  return raw.map(x => +(100 * x / t).toFixed(4));
}

/** Stage presets of a 1,000-player MTT, matching the Range Lab ICM stages. */
export const ICM_STAGES = [
  { id: 'ft', label: 'Final table (8 left)', left: 8 },
  { id: 't2', label: 'Two tables left (16 left)', left: 16 },
  { id: 'pct10', label: 'In the money, 10% left (100 left)', left: 100 },
  { id: 'bubble', label: 'Bubble (152 left, 150 paid)', left: 152 },
  { id: 'pct50', label: 'Half the field left (500 left)', left: 500 },
  { id: 'start', label: 'Start of the tournament (1,000 left)', left: 1000 },
];

const parseList = text => String(text || '').split(/[\s,]+/).filter(Boolean).map(Number);

/** How often a flop is played for the stacks (`stack_off`, the engine's own
 *  default), and the rate for a flop three or more players see
 *  (`stack_off_3p`), who all go all-in less often. Both were measured on
 *  flops solved with payouts (docs/technical_reference.md, ICM payoffs). A new
 *  game has the second one together with the three-player net or not at all:
 *  alone it values the players who act first about 3% of the pot too high. */
export const STACK_OFF = 0.4;
export const STACK_OFF_3P = 0.2;

/** The box for the stacks at other tables with a point for each decimal comma,
 *  which is the only comma of its word and has one digit behind it: "12,5" is
 *  twelve and a half, "12, 5" are two players and "9,8,7" three. */
const withPoints = text => String(text || '').split(/\s+/)
  .map(word => word.replace(/^([^,.]*\d),(\d),?$/, '$1.$2')).join(' ');

/** Every stack typed for the players at other tables ("35, 22, 3x18"), or null
 *  when the box holds one number or nothing. */
export function typedStacks(text) {
  const box = withPoints(text);
  return isStackList(box) ? parseStacks(box) : null;
}

/** The players at other tables in the engine's words: so many at one stack (none
 *  typed: this table's), or each with the stack typed for them. */
function otherTables(state, tableStack) {
  const count = Math.round(Number(state.fieldCount) || 0);
  if (count < 0) throw new Error('Players at other tables must be 0 or more.');
  const typed = typedStacks(state.fieldStack);
  if (typed) {
    const players = playersElsewhere(typed);
    if (players !== count) throw new Error(`Players at other tables says ${count}, but there are ${players} stacks for them.`);
    return {
      ...(typed.others.length ? { field: typed.others } : {}),
      ...(typed.field_groups.length ? { field_groups: typed.field_groups } : {}),
    };
  }
  const [stack = tableStack] = parseList(withPoints(state.fieldStack));
  if (count > 0 && !(stack > 0)) throw new Error('Other tables need a positive average stack.');
  return count > 0 ? { field_groups: [{ stack, count }] } : {};
}

/** The engine's `icm` object from the panel's fields, or null when off. With
 *  bounties it needs the table's `positions`, and `seatBounties` for the ones
 *  typed by hand. `three`: a new game gets a rate for three-player flops,
 *  which moves with one typed for two. `state.stackOff3` is a loaded game's
 *  own (null: it has none and keeps none). */
export function icmConfig(state, tableStack, positions = [], seatBounties = {}, three = false) {
  if (!state.on) return null;
  const payouts = parseList(state.payouts);
  if (!payouts.length || payouts.some(p => !Number.isFinite(p) || p < 0)) {
    throw new Error('ICM payouts must be a list of non-negative prizes, first place first.');
  }
  const elsewhere = otherTables(state, tableStack);
  const stackOff = String(state.stackOff ?? '').trim() ? Number(state.stackOff) : null;
  if (stackOff !== null && !(stackOff >= 0)) throw new Error('Stack-off rate must be 0 or more.');
  const rate3 = state.stackOff3 !== undefined ? state.stackOff3
    : three ? +((stackOff ?? STACK_OFF) * STACK_OFF_3P / STACK_OFF).toFixed(4) : null;
  const players = Math.round(Number(state.fieldCount) || 0);
  const bounties = bountiesConfig(state, positions, seatBounties, players, paidPlaces(payouts));
  return {
    payouts, ...elsewhere,
    ...(stackOff !== null ? { stack_off: stackOff } : {}),
    ...(rate3 !== null ? { stack_off_3p: rate3 } : {}),
    ...(bounties ? { bounties } : {}),
  };
}

/** The scenario block ICM contributes. `edited` must round-trip: a preset
 *  whose payouts were customized must not be refreshed by the preset when the
 *  table player count changes after a save/reload. The rake fields show ICM's
 *  0, so the entered values ride along separately to be restored on turn-off. */
export function icmScenario(state, rakePct, rakeCap) {
  return {
    icm: {
      on: state.on, payouts: state.payouts, fieldCount: state.fieldCount,
      fieldStack: state.fieldStack, stage: state.stage, stackOff: state.stackOff,
      edited: !!state.edited,
      ...(state.bounty ? { bounty: state.bounty, startBounty: state.startBounty, avgBounty: state.avgBounty } : {}),
      ...(state.bounty === 'pko' && state.bountyPaid != null ? { bountyPaid: state.bountyPaid } : {}),
    },
    rakePct: +(rakePct || 0), rakeCap: +(rakeCap || 0),
  };
}

/** Panel fields from a saved config's `icm`. */
export function icmFromConfig(cfg) {
  const icm = cfg.icm;
  const { rows, ...bounties } = bountiesFromConfig(cfg); // the seat table loads the rows separately
  if (!icm) return { on: false, payouts: '', fieldCount: '', fieldStack: '', stage: '', stackOff: '', edited: false, ...bounties };
  const elsewhere = { others: icm.field, field_groups: icm.field_groups };
  const count = playersElsewhere(elsewhere);
  const stacks = new Set([...(icm.field || []), ...(icm.field_groups || []).map(g => g.stack)]);
  return {
    on: true, payouts: icm.payouts.join(', '), stage: '', edited: false,
    fieldCount: count ? String(count) : '',
    fieldStack: stacks.size === 1 ? String([...stacks][0]) : formatStacks(elsewhere),
    stackOff: icm.stack_off === undefined ? '' : String(icm.stack_off),
    // a game from before the learned flop values is built again as a new one, with the net and its rate
    stackOff3: icm.stack_off_3p ?? (cfg.realization === 'leafnet' ? null : undefined),
    ...bounties,
  };
}

const NO_BOUNTIES = { bounty: '', startBounty: '', avgBounty: '' };

/** `seatStacks` (preflop_stacks.js) is the by-seat table, which holds the
 *  bounties typed for single players. `withNet3` says whether the game on the
 *  form has the three-player net. */
export function createIcmControls(els, positionsFor, changed, seatStacks = null, withNet3 = () => true) {
  let state = { on: false, payouts: '', fieldCount: '', fieldStack: '', stage: '', stackOff: '', edited: false,
    ...NO_BOUNTIES, rakePct: '', rakeCap: '' };
  // Simple by default. The on/off box is part of the scenario form itself,
  // right under the rake boxes it switches off, so whether a game uses
  // tournament payouts shows without opening anything. Turning it on adds the
  // stage and the kind of bounties. Everything a stage fills in (other tables, stack-off rate, the
  // payout list) and the read-out of a built game sit under an "Advanced"
  // opener, closed until the user opens it or picks the Custom stage, which
  // needs them.
  const details = document.createElement('div');
  details.className = 'pfl-icm';
  const onRow = document.createElement('div');
  onRow.className = 'pfl-icm-on';
  const on = document.createElement('label');
  on.className = 'chk';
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
    + 'doubling up wins. Results still read in big blinds, and there is no rake. Pick how far along the '
    + `tournament is under Stage. When somebody has ${SHORT_STACK} bb or less, the next three hands count too: `
    + 'the closer your big blind, the more hands you should shove now. (Not with bounties or straddles.)';
  onRow.append(on, about);
  details.append(onRow);
  const stage = document.createElement('select');
  stage.innerHTML = '<option value="">Custom</option>'
    + ICM_STAGES.map(s => `<option value="${s.id}">${s.label}</option>`).join('');
  const stageLabel = document.createElement('label');
  stageLabel.className = 'pfl-icm-stage';
  stageLabel.dataset.tip = 'How far along the tournament is. Each stage uses the payouts of a typical '
    + '1,000-player tournament. Custom lets you type your own under Advanced tournament settings.';
  stageLabel.append('Stage ', stage);
  details.append(stageLabel);
  const bounty = document.createElement('select');
  bounty.innerHTML = BOUNTY_KINDS.map(k => `<option value="${k.id}">${k.label}</option>`).join('');
  const bountyLabel = document.createElement('label');
  bountyLabel.className = 'pfl-icm-stage';
  bountyLabel.dataset.tip = 'For tournaments that pay for knocking players out, which makes calling an all-in worth more. '
    + 'Each kind fills in the usual bounties for the stage. Type a player’s own bounty under Stacks and bounties by seat.';
  bountyLabel.append('Bounties ', bounty);
  details.append(bountyLabel);
  const advanced = document.createElement('details');
  advanced.className = 'pfl-position-sizes pfl-icm-adv';
  const advSummary = document.createElement('summary');
  advSummary.dataset.tip = 'The numbers behind the stage: players at other tables, how often flops end all-in, '
    + 'and the payout list. Change them here if your tournament differs.';
  advanced.append(advSummary);
  const payouts = document.createElement('textarea');
  payouts.rows = 3;
  payouts.placeholder = 'e.g. 50, 30, 20';
  payouts.setAttribute('aria-label', 'Prize for each place, first place first');
  const payLabel = document.createElement('label');
  payLabel.className = 'pfl-icm-pay';
  payLabel.dataset.tip = 'The prize for each place still to be paid, first place first. Any unit works: '
    + 'only the proportions matter.';
  payLabel.append('Payouts, first place first ', payouts);
  const fieldCount = document.createElement('input');
  fieldCount.type = 'number'; fieldCount.min = '0'; fieldCount.step = '1';
  const countLabel = document.createElement('label');
  countLabel.dataset.tip = 'How many players are still in at the other tables.';
  countLabel.append('Players at other tables ', fieldCount);
  const fieldStack = document.createElement('input');
  fieldStack.type = 'text';
  const stackLabel = document.createElement('label');
  stackLabel.className = 'pfl-icm-pay';
  stackLabel.dataset.tip = 'The average stack at the other tables, or every stack there: 35, 22, 3x18 is five players, '
    + 'three of them with 18 bb. Put a space between two stacks: 12,5 is twelve and a half. '
    + 'Leave empty to use this table’s stack.';
  stackLabel.append('Their stacks (bb): the average, or each one ', fieldStack);
  const stackOff = document.createElement('input');
  stackOff.type = 'number'; stackOff.min = '0'; stackOff.step = '0.25'; stackOff.placeholder = '0.4';
  const offLabel = document.createElement('label');
  offLabel.dataset.tip = 'How often a pot that sees the flop ends up all-in, which happens more when stacks are short '
    + 'next to the pot. Leave empty for the usual 0.4. At 0 only the pot is at risk. '
    + 'A new game counts flops where three or more players have chips left at half of it: all of them going all-in is rarer.';
  offLabel.append('Stack-off rate ', stackOff);
  const startBounty = document.createElement('input');
  startBounty.type = 'number'; startBounty.min = '0'; startBounty.step = 'any';
  const startLabel = document.createElement('label');
  startLabel.dataset.tip = 'What each player’s bounty was at the start, in the same unit as the payouts. '
    + 'The stages use 0.1, half of the buy-in.';
  startLabel.append('Starting bounty ', startBounty);
  const avgBounty = document.createElement('input');
  avgBounty.type = 'number'; avgBounty.min = '0'; avgBounty.step = 'any';
  const avgLabel = document.createElement('label');
  avgLabel.dataset.tip = 'The average bounty still in play, counted in starting bounties. Used for the players at other '
    + 'tables and for every seat without its own bounty.';
  avgLabel.append('Average bounty (x start) ', avgBounty);
  const status = document.createElement('p');
  status.className = 'mono';
  status.hidden = true;
  advanced.append(countLabel, stackLabel, offLabel, startLabel, avgLabel, payLabel, status);
  details.append(advanced);
  els.stack.closest('.pfl-grid2')?.after(details);

  // a stage whose numbers were changed says so, even with the opener closed
  function renderEdited() {
    advSummary.textContent = state.stage && state.edited
      ? 'Advanced tournament settings · edited' : 'Advanced tournament settings';
  }
  function render() {
    onBox.checked = state.on;
    stage.value = state.stage || '';
    showBountyRate(bounty, state.bountyPaid);
    bounty.value = state.bounty || '';
    startBounty.value = state.startBounty ?? '';
    avgBounty.value = state.avgBounty ?? '';
    renderEdited();
    payouts.value = state.payouts;
    fieldCount.value = state.fieldCount;
    fieldStack.value = state.fieldStack;
    stackOff.value = state.stackOff ?? '';
    fieldStack.placeholder = els.stack.value || 'Stack';
    zeroRake(state.on);
    stageLabel.hidden = !state.on;
    bountyLabel.hidden = !state.on;
    startLabel.hidden = avgLabel.hidden = !state.bounty;
    advanced.hidden = !state.on;
    showSeatBounties();
  }
  // The by-seat table asks for bounties only where players can have different
  // ones: a mystery bounty is the average prize for everyone.
  function showSeatBounties() {
    const own = state.on && (state.bounty === 'ko' || state.bounty === 'pko');
    seatStacks?.showBounties(own ? state.avgBounty || 'average' : null);
  }
  /** The usual average bounty with the players the form has left. */
  function fillBounties() {
    if (!state.bounty) return;
    const left = positionsFor(+els.players.value).length + (Math.round(Number(state.fieldCount)) || 0);
    state.avgBounty = String(+usualBounty(state.bounty, left).toFixed(2));
    if (!String(state.startBounty ?? '').trim()) state.startBounty = String(PRESET_START_BOUNTY);
  }
  // ICM solves need rake 0, so the fields are driven to 0 and greyed out
  // (icm_rake.js says why in a tooltip). The numbers the user entered are kept
  // in `state`, so turning ICM off (now, or after loading another scenario)
  // gives them back.
  let holdingRake = false;
  const rakeFields = () => [els.rakePct, els.rakeCap].filter(Boolean);
  // The rake type has no number to zero, so it is held and released with the
  // amounts but never overwritten.
  const heldRakeFields = () => [...rakeFields(), els.rakeType].filter(Boolean);
  function releaseRake() {
    holdingRake = false;
    releaseRakeBoxes(heldRakeFields());
  }
  function zeroRake(on) {
    if (on) {
      if (!holdingRake) {
        // whatever the fields hold now is the user's own rake
        state.rakePct = els.rakePct?.value ?? '';
        state.rakeCap = els.rakeCap?.value ?? '';
        holdingRake = true;
      }
      for (const el of rakeFields()) el.value = '0';
      holdRakeBoxes(heldRakeFields());
    } else if (holdingRake) {
      holdingRake = false;
      for (const [el, saved] of [[els.rakePct, state.rakePct], [els.rakeCap, state.rakeCap]]) {
        if (el) el.value = saved ?? '';
      }
      releaseRakeBoxes(heldRakeFields());
    }
  }
  // Custom has no preset behind it, so its numbers must be in view.
  const showCustom = () => { if (state.on && !state.stage) advanced.open = true; };
  function applyStage(id) {
    const s = ICM_STAGES.find(x => x.id === id);
    if (!s) return;
    const table = positionsFor(+els.players.value).length;
    const all = standardPayouts(1000, 0.15);
    state.payouts = all.slice(0, Math.min(s.left, all.length)).join(', ');
    state.fieldCount = String(Math.max(0, s.left - table));
    state.fieldStack = '';
    state.startBounty = state.bounty ? String(PRESET_START_BOUNTY) : '';
    fillBounties();
  }
  const edit = fn => () => { fn(); render(); changed(); };
  const presetEdited = () => { state.edited = true; renderEdited(); };
  onBox.addEventListener('change', edit(() => {
    state.on = onBox.checked;
    if (state.on && !state.payouts) { state.stage = 'ft'; applyStage('ft'); }
    showCustom();
  }));
  stage.addEventListener('change', edit(() => {
    state.stage = stage.value;
    state.edited = false;
    delete state.stackOff3; // another tournament, no longer the loaded game
    applyStage(stage.value);
    showCustom();
  }));
  bounty.addEventListener('change', edit(() => {
    state.bounty = bounty.value; delete state.bountyPaid; fillBounties();
  }));
  startBounty.addEventListener('input', () => { state.startBounty = startBounty.value; presetEdited(); changed(); });
  avgBounty.addEventListener('input', () => {
    state.avgBounty = avgBounty.value; presetEdited(); showSeatBounties(); changed();
  });
  payouts.addEventListener('input', () => { state.payouts = payouts.value; presetEdited(); changed(); });
  fieldCount.addEventListener('input', () => { state.fieldCount = fieldCount.value; presetEdited(); changed(); });
  fieldStack.addEventListener('input', () => {
    state.fieldStack = fieldStack.value;
    // a list of stacks says how many players there are
    try {
      const typed = typedStacks(state.fieldStack);
      if (typed) {
        state.fieldCount = fieldCount.value = String(playersElsewhere(typed));
        presetEdited();
      }
    } catch { /* not all of it is typed yet */ }
    changed();
  });
  stackOff.addEventListener('input', () => {
    state.stackOff = stackOff.value; delete state.stackOff3; presetEdited(); changed();
  });
  els.players.addEventListener('change', () => {
    if (state.stage && !state.edited) { applyStage(state.stage); render(); }
  });
  els.stack.addEventListener('input', () => { fieldStack.placeholder = els.stack.value || 'Stack'; });
  render();
  let three = false; // whether the running server knows `stack_off_3p`
  return {
    // what the running server can do (GET /api/version; null: no reply)
    server: info => { three = (info?.server_level ?? 0) >= NET_3P_PRIZES_LEVEL; },
    config: () => {
      const icm = icmConfig(state, +els.stack.value || 100, positionsFor(+els.players.value), seatStacks?.bounties(),
        three && withNet3());
      return icm ? { icm } : {};
    },
    scenario: () => (state.on ? icmScenario(state, state.rakePct, state.rakeCap) : {}),
    restore: value => {
      state = value?.icm ? { ...NO_BOUNTIES, ...value.icm, edited: !!value.icm.edited, rakePct: '', rakeCap: '' }
        : { ...state, on: false, stackOff3: undefined }; // (a loaded game's rate goes with that game)
      // a scenario stores the rake the user entered, never ICM's displayed 0
      if (value?.icm) {
        if (els.rakePct) els.rakePct.value = String(value.rakePct ?? els.rakePct.value ?? '');
        if (els.rakeCap) els.rakeCap.value = String(value.rakeCap ?? els.rakeCap.value ?? '');
      }
      releaseRake(); // the fields now hold this scenario's own numbers
      showCustom();
      render();
    },
    load: cfg => {
      state = icmFromConfig(cfg);
      // a saved game keeps the rake it was solved with (0 under ICM)
      if (els.rakePct) els.rakePct.value = String(cfg.rake_pct ?? 0);
      if (els.rakeCap) els.rakeCap.value = String(cfg.rake_cap ?? 0);
      releaseRake();
      showCustom();
      render();
    },
    /** Show what the built game's values mean (the build response's `icm`). */
    showSummary: (info, positions) => {
      status.hidden = !info;
      if (!info) return;
      const pool = info.seat_equity.reduce((a, b) => a + b, 0)
        + (info.field || []).reduce((a, [, count, eq]) => a + count * eq, 0);
      const pct = pool > 0 ? 100 / (info.bb_per_prize * pool) : 0;
      const eqs = info.seat_equity.map(e => (100 * e / pool).toFixed(2) + '%').join(' · ');
      const knockouts = knockoutText(info, positions);
      const all = knockouts ? 'prizes and bounties left' : 'prize pool';
      status.textContent = `In the built game 1 bb is worth about ${pct.toPrecision(3)}% of the ${all}. `
        + `${knockouts ? `${knockouts} ` : ''}Each seat’s share of the ${all}: ${eqs}`;
    },
  };
}
