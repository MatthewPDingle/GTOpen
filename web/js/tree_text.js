// Another solver's tree, as text, as a spot for SETUP.
//
// The settings of a tree come as lines of "#Key#Value": on the
// clipboard, in .txt files and at the head of its scripts, there also as
// `add_info_line "#Key#Value"`. The spot that comes out has the shape SETUP's
// own spots have (applySpotToSetup), and `notes` says in plain words what of
// the tree GTOpen does otherwise or leaves out. `missing` is what the user has
// to fill in, or '': where a tree's sizes are all ones GTOpen does not have. What is known about the two
// building a tree from the same numbers is in docs/agents/postflop.md.
// No DOM here; tools/test_tree_text.mjs.

const STREETS = ['Flop', 'Turn', 'River'];
// for a trimmed line: a pattern that looks for the blanks at its end itself takes seconds over a long gap in it
const LINE = /^(?:add_info_line\s+)?"?#([a-z][\w.]*)#(.*)$/i;
const lines = text => String(text || '').split(/\r\n|\r|\n/).map(line => line.trim());

/** True for text with a line of such a tree. A range as text never has
 *  one: nothing in a range is written with a "#". */
export const isTreeText = text => String(text || '').includes('#') && lines(text).some(line => LINE.test(line));

// Every setting seen in a tree so far. Another one is named in the notes.
const KNOWN = new RegExp('^(treebuilding|type|range[01]|board|pot|effectivestacks|allinthreshold|addallinonlyiflessthanthistimesthepot|minimumbetsize' +
  '|mergesimilarbets|(use)?unified(bet|raise)afterraise|force(oopbet|oopdonkbet|ipbet|oopcheckipbet)|cap(enabled|mode)?|(removed|extra)lines(_2)?' +
  '|rake\\.(cap|fraction|enabled)|icm\\..*|(flop|turn|river)config(ip)?\\.(betsize|raisesize|donkbetsize|addallin|dont3bet))$');

/** The "#Key#Value" lines as key -> { name, value }; the last of a repeated key counts. */
function treeFields(text) {
  const out = new Map();
  for (const line of lines(text)) {
    const m = LINE.exec(line);
    if (m) out.set(m[1].toLowerCase(), { name: m[1], value: m[2].replace(/"$/, '').trim() });
  }
  return out;
}

const yes = v => /^(true|1|yes)$/i.test(v || '');
const plain = x => String(+(+x).toFixed(4));
const short = (text, most = 40) => (text.length > most ? `${text.slice(0, most)}\u2026` : text);

/** The cards of a flop, turn or river, or null when the text is anything else. */
function cards(text) {
  const card = /[2-9TJQKA][cdhs]/gi;
  const board = (text.match(card) || []).map(c => c[0].toUpperCase() + c[1].toLowerCase());
  const rest = text.replace(card, '').replace(/[\s,]/g, '');
  return !rest && board.length >= 3 && board.length <= 5 && new Set(board).size === board.length ? board : null;
}

/**
 * Read a tree. Returns {spot, notes, missing}; throws an Error with a sentence for the
 * user when the text is not a tree, or not one a two-player flop, turn or
 * river solve can use.
 */
export function readTreeText(text) {
  if (!isTreeText(text)) throw new Error('This is not a tree GTOpen can read: it has no line like #Range0#AA,KK or #Pot#40.');
  const f = treeFields(text);
  const get = key => f.get(key.toLowerCase())?.value || '';
  const notes = [];
  if (/preflop/i.test(get('Type'))) throw new Error('This is a preflop tree. Setup takes trees that start on the flop, turn or river.');

  const chips = (key, what) => {
    const raw = get(key);
    if (!raw) throw new Error(`The tree has no ${what} (#${key}#).`);
    if (!(+raw > 0 && Number.isFinite(+raw))) throw new Error(`The tree’s ${what} could not be read: #${key}#${short(raw)}`);
    return +raw;
  };
  const pot = chips('Pot', 'pot'), stack = chips('EffectiveStacks', 'stacks');
  const oop = get('Range0'), ip = get('Range1');
  if (!oop || !ip) throw new Error(`The tree has no range for ${oop ? 'the player in position (#Range1#)' : 'the player out of position (#Range0#)'}.`);
  // any other number: 0 when there is none, and `without` is said of one that cannot be read
  const number = (key, what, without) => {
    const raw = get(key);
    if (!raw || Number.isFinite(+raw)) return +raw;
    notes.push(`The ${what} there, “${short(raw)}”, could not be read. ${without}`);
    return 0;
  };

  const spot = {
    range_oop: oop, range_ip: ip, starting_pot: pot, effective_stack: stack,
    rake_pct: 0, rake_cap: 0, allin_threshold: 100, add_allin: false, positions: null, icm: null,
  };
  const board = cards(get('Board'));
  if (board) spot.board = board.join('');
  else notes.push(get('Board') ? `The board “${short(get('Board'))}” could not be read, so the one in Setup stays.` : 'The tree has no board, so the one in Setup stays.');
  const first = board ? board.length - 3 : 0; // streets before the board's are never played

  // The all-in it adds to a street's sizes: only up to a share of the pot,
  // unless the stacks never get past that share.
  const limit = number('AddAllinOnlyIfLessThanThisTimesThePot', 'limit for an all-in', 'The all-ins have none here.');
  const allin = limit > 0 && 100 * stack / pot > limit ? `a${plain(limit)}` : 'a';
  const unknown = new Map(); // a size GTOpen does not have: where it was left out
  const bare = [];           // where that leaves no size at all
  // A multiple is the same for the first raise of a street only. A re-raise
  // the other solver counts from what is left to call: its manual has 50, 100, 200,
  // 300, 500 for raises of 2x and 3x in turn, here they are 50, 100, 300,
  // 600, 1800.
  let times = '';
  const menu = (raw, where, raise) => {
    const out = new Set();
    for (const token of raw.split(/[\s,;]+/).filter(Boolean)) {
      const t = token.toLowerCase();
      const pct = /^(\d+(?:\.\d+)?)%?$/.exec(t), mult = /^(\d+(?:\.\d+)?)x$/.exec(t);
      const geometric = /^[1-3]?e(\d+(?:\.\d+)?)?$/.exec(t); // the same letter in both, with the most it may be behind it
      if (/^(a|all-?in)$/.test(t)) out.add('a');
      else if (pct && +pct[1] > 0) out.add(plain(pct[1]));
      else if (mult && raise && +mult[1] > 1) out.add(times = `${plain(mult[1])}x`);
      else if (geometric && +(geometric[1] ?? 1) > 0) out.add(t);
      else unknown.set(token, (unknown.get(token) || new Set()).add(where));
    }
    return out;
  };
  const noRaise = []; // where the tree says not to 3-bet
  const side = (who, suffix, donks) => STREETS.map((street, k) => {
    if (k < first) return { bet: '', raise: '', donk: '' };
    const of = name => get(`${street}Config${suffix}.${name}`);
    const row = (name, kind) => {
      // "Add all-in" adds one to the sizes there are: where none is set, its
      // manual says, there is no all-in either
      if (!of(name)) return '';
      const where = `${street.toLowerCase()} ${who} ${kind}`;
      const out = menu(of(name), where, kind === 'raise');
      if (yes(of('AddAllin'))) out.add(allin);
      if (!out.size) bare.push(where);
      return [...out].join(' ');
    };
    if (yes(of('Dont3bet'))) noRaise.push(`${street.toLowerCase()} (${who})`);
    // the first street has nobody to bet into
    return { bet: row('BetSize', 'bet'), raise: row('RaiseSize', 'raise'), donk: donks && k > first ? row('DonkBetSize', 'donk') : '' };
  });
  spot.oop = side('OOP', '', true);
  spot.ip = side('IP', 'IP', false);
  if (unknown.size) {
    notes.push(`Sizes GTOpen does not have were left out: ${[...unknown].map(([size, at]) => `“${short(size)}” (${[...at].join(', ')})`).join(', ')}.`);
  }
  const missing = bare.length ? `No size is left for: ${bare.join(', ')}. Type one under Bet sizing, or that play is not in the tree.` : '';
  if (times) {
    notes.push(`Raises like ${times}: the other solver counts a re-raise from what is left to call, GTOpen from the whole bet. ` +
      'The first raise of a street is the same, the re-raises after it are larger here.');
  }
  if (noRaise.length) notes.push(`The tree says not to 3-bet on the ${noRaise.join(', ')}. GTOpen has no such rule, so the re-raise is in the tree.`);

  const threshold = number('AllinThreshold', 'all-in threshold', 'It is 100% here.');
  if (threshold > 0 && threshold < 100) spot.allin_threshold = threshold;
  if (spot.allin_threshold < 100 && first < 2) {
    notes.push(`All-in threshold ${plain(threshold)}%: the other solver counts it from the whole stack, GTOpen from the stack a street starts with. ` +
      'A few big bets on later streets stay bets here that are all-in there. At 100% in both there is no difference.');
  }

  if (!get('Rake.Enabled') || yes(get('Rake.Enabled'))) {
    const cut = number('Rake.Fraction', 'rake', 'There is none here.'); // a share, 0.05 for 5%
    if (cut > 0) {
      spot.rake_pct = +plain(cut < 1 ? 100 * cut : cut);
      spot.rake_cap = Math.max(0, number('Rake.Cap', 'rake cap', 'The rake has none here.'));
    }
  }

  // what a two-player spot of GTOpen has no place for
  const told = (key, words) => { if (yes(get(key))) notes.push(words); };
  told('ForceOOPBet', 'The first player is made to bet there. GTOpen lets every player check.');
  told('ForceOOPDonkBet', 'The first player is made to donk bet there. GTOpen lets every player check.');
  told('ForceIPBet', 'The player in position is made to bet there. GTOpen lets every player check.');
  told('ForceOOPCheckIPBet', 'The start of the hand is fixed there (check, then a bet). GTOpen lets both players choose.');
  told('UseUnifiedBetAfterRaise', 'One bet size after a raise is not carried over: the sizes of the street count.');
  told('UseUnifiedRaiseAfterRaise', 'One raise size after a raise is not carried over: the sizes of the street count.');
  told('MergeSimilarBets', 'Sizes close to each other are merged there. Here each of them is in the tree.');
  told('CapEnabled', 'The cap on raises is not carried over.');
  told('ICM.Enabled', 'The tournament payouts are not carried over. Set them under Pot & stack.');
  // version 3 writes both with a 2 behind
  if (get('RemovedLines') || get('RemovedLines_2')) notes.push('Lines taken out of the tree by hand are in it here.');
  if (get('ExtraLines') || get('ExtraLines_2')) notes.push('Lines added to the tree by hand are not carried over.');
  // in two of its trees that came to 1 chip by the river with 40 in the pot, and to 5 with 12
  if (pot < 25) notes.push('The other solver rounds every bet to whole chips, which changes the sizes a little in a pot this small. GTOpen keeps them exact.');
  if (get('MinimumBetsize') && +get('MinimumBetsize') !== 0) notes.push(`The smallest bet there (${short(get('MinimumBetsize'))} chips) is not carried over.`);
  if (get('Type') && !/^no-?limit$/i.test(get('Type'))) notes.push(`The game there is “${short(get('Type'))}”. Here it is no limit.`);
  const unknownSettings = [...f].filter(([key, { value }]) => !KNOWN.test(key) && !/^(false|0|)$/i.test(value)).map(([, { name }]) => name);
  if (unknownSettings.length) notes.push(`Settings GTOpen does not know were passed over: ${short(unknownSettings.join(', '), 200)}.`);
  return { spot, notes, missing };
}

/** What was opened, in one line: "Qh Qc 2c · pot 40 · stack 230". */
export function treeLine(spot) {
  const board = spot.board ? `${spot.board.match(/.{2}/g).join(' ')} · ` : '';
  return `${board}pot ${plain(spot.starting_pot)} · stack ${plain(spot.effective_stack)}${spot.rake_pct > 0 ? ` · ${plain(spot.rake_pct)}% rake` : ''}`;
}
