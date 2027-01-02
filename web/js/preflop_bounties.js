// Bounties of a knockout tournament, for the Preflop Lab's tournament form.
// The engine takes each seat's bounty, the total on everyone else and the
// share paid in cash, all in the payouts' unit (icm/bounty.rs). The form
// counts bounties in starting bounties, because that is what players know.

/** The kinds of bounty tournament, as the form names them. */
export const BOUNTY_KINDS = [
  { id: '', label: 'None' },
  { id: 'ko', label: 'Knockout (paid in full)', paid: 1 },
  { id: 'pko', label: 'Progressive (half paid, half on your head)', paid: 0.5 },
  { id: 'mystery', label: 'Mystery (average prize, once in the money)', paid: 1 },
];

/** The stage presets are a 1,000-player tournament that pays 150, with
 *  payouts in % of the prize pool: 0.1 is half of every buy-in. */
export const PRESET_ENTRANTS = 1000;
export const PRESET_PAID = 150;
export const PRESET_START_BOUNTY = 0.1;

/** The usual average bounty with `left` players left, in starting bounties.
 *  Knockout: it never changes. Progressive: half of every bounty won stays in
 *  play, so the average grows with the square root of the players gone.
 *  Mystery: nothing is paid before the money, and from there on every player
 *  left holds one of as many prizes as players made the money. */
export function usualBounty(kind, left, entrants = PRESET_ENTRANTS, paidPlaces = PRESET_PAID) {
  if (!(left > 0)) return 1;
  if (kind === 'pko') return Math.sqrt(entrants / Math.min(left, entrants));
  if (kind === 'mystery') return entrants / Math.max(Math.min(left, entrants), Math.min(paidPlaces, entrants));
  return 1;
}

const amount = (text, what) => {
  const v = Number(String(text ?? '').trim() || NaN);
  if (!Number.isFinite(v) || v < 0) throw new Error(`${what} must be 0 or more.`);
  return v;
};
// Drop arithmetic noise (0.1 * 3) without rounding a saved multiplier to
// thousandths or treating two different seats as the same bounty.
const tidy = x => +x.toPrecision(15);

/** Unpaid places are sometimes written out as zeros in a prize list. */
export const paidPlaces = (payouts = []) => payouts.filter(p => p > 0).length;

/** An imported progressive game can pay a share other than half. */
export function showBountyRate(select, paid) {
  const option = select.querySelector('option[value="pko"]');
  option.textContent = paid == null ? BOUNTY_KINDS.find(k => k.id === 'pko').label
    : `Progressive (${tidy(100 * paid)}% paid)`;
}

/**
 * The engine's `bounties` from the form, or null without them. `rows` holds
 * the seats typed by hand (`{BTN: '7.5'}`, in starting bounties); the others,
 * and the `field` players at other tables, have the average. `places` is how
 * many prizes are left: a mystery bounty tournament pays its bounties once
 * everyone still in is in the money.
 */
export function bountiesConfig(state, positions, rows, field, places) {
  const kind = BOUNTY_KINDS.find(k => k.id && k.id === state.bounty);
  if (!kind) return null;
  const start = amount(state.startBounty, 'The starting bounty');
  const avg = amount(state.avgBounty, 'The average bounty');
  if (!(start > 0)) throw new Error('The starting bounty must be more than 0.');
  const mystery = kind.id === 'mystery';
  const seats = positions.map(p => {
    const typed = mystery ? '' : String(rows?.[p] ?? '').trim();
    return tidy(start * (typed ? amount(typed, `${p}’s bounty`) : avg));
  });
  const waiting = mystery && positions.length + field > places;
  const paid = kind.id === 'pko' ? state.bountyPaid ?? kind.paid : kind.paid;
  return {
    start: tidy(start), seats,
    ...(field > 0 ? { elsewhere: tidy(start * avg * field) } : {}),
    paid: waiting ? 0 : paid,
  };
}

/** The form's fields from a saved game's config: the kind, the starting and
 *  average bounty, and the seats that differ from the average. */
export function bountiesFromConfig(cfg) {
  const b = cfg.icm?.bounties;
  if (!b) return { bounty: '', startBounty: '', avgBounty: '', rows: {} };
  const field = (cfg.icm.field || []).length + (cfg.icm.field_groups || []).reduce((n, g) => n + g.count, 0);
  const seen = new Map();
  for (const x of b.seats) seen.set(x, (seen.get(x) || 0) + 1);
  const common = [...seen].sort((x, y) => y[1] - x[1])[0]?.[0] ?? 0;
  // With no field, a KO with different heads uses the starting bounty
  // for blank rows so a manually entered first seat stays an override.
  const defaultHead = b.paid === 1 && seen.size > 1 && b.start ? b.start : common;
  const fieldAvg = field > 0 ? (b.elsewhere || 0) / field : defaultHead;
  // The field's total and a seat's amount have been rounded independently.
  const avg = Math.abs(fieldAvg - common) <= 1e-14 * common ? common : fieldAvg;
  const start = b.start || avg || 1;
  const times = x => String(tidy(x / start));
  const rows = {};
  cfg.positions.forEach((p, i) => { if (b.seats[i] !== avg) rows[p] = times(b.seats[i]); });
  // Saves have no kind. Mystery can represent only one uniform bounty,
  // with the cash share dictated by the number of places that pay.
  const inMoney = cfg.positions.length + field <= paidPlaces(cfg.icm.payouts);
  const mystery = !Object.keys(rows).length && (inMoney ? b.paid === 1 && tidy(avg) !== tidy(start) : b.paid === 0);
  const bounty = mystery ? 'mystery' : b.paid === 1 ? 'ko' : 'pko';
  return {
    bounty, startBounty: String(start), avgBounty: times(avg), rows,
    ...(bounty === 'pko' && b.paid !== 0.5 ? { bountyPaid: b.paid } : {}),
  };
}

const bb = x => `${+x.toFixed(x < 10 ? 1 : 0)} bb`;

/** What a knockout pays in the built game, as a sentence; '' without bounties. */
export function knockoutText(info, positions) {
  const pays = info?.knockout_bb;
  if (!pays?.length) return '';
  if (pays.every(x => x === 0)) return 'Bounties are not paid before the money, so a knockout pays nothing yet.';
  if (pays.every(x => Math.abs(x - pays[0]) < 0.005)) return `Knocking a player out pays ${bb(pays[0])}.`;
  return `Knocking a player out pays: ${pays.map((x, i) => `${positions?.[i] ?? `seat ${i + 1}`} ${bb(x)}`).join(' · ')}.`;
}
