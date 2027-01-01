// A folder of ranges holds one range per file. Players give the
// files their names. Read the line from the name, the hands with Setup's
// parser, and give the Lab its usual action-major chart. No game is built.
// node tools/test_range_folder.mjs
import { cellCombos, cellInfo, comboIndex, comboName } from './cards.js';
import { positionsFor } from './seat_names.js';
import { isTreeText } from './tree_text.js';

const SEATS = positionsFor(9); // relative order only, no assumption about table size
const COMBOS = 1326;
const hands = Array.from({ length: 169 }, (_, h) =>
  cellCombos(cellInfo(12 - Math.floor(h / 13), 12 - h % 13)).map(([a, b]) => comboIndex(a, b)));

const seat = name => ({
  B: 'BTN', BU: 'BTN', BUTTON: 'BTN', 'UTG+1': 'UTG1', 'UTG+2': 'MP', UTG2: 'MP', EP: 'UTG',
})[name] || name;
const isSeat = word => SEATS.includes(seat(word));
const ACTION_WORDS = new Set([
  'FOLD', 'CHECK', 'CALL', 'FLAT', 'LIMP', 'COMPLETE',
  'JAM', 'ALLIN', 'SHOVE', 'OPEN', 'RFI', 'ISO', 'ISOLATE', 'RAISE', 'RANGE',
]);
// "2.5bb", "3x", "60%": a raise that says its size.
const SIZE_WORD = /^(\d+(?:\.\d+)?)(BB|X|%)$/;
const sizeOf = ([, amount, unit]) => `${+amount}${unit === 'BB' ? ' bb' : unit.toLowerCase()}`;
const isActionWord = word => ACTION_WORDS.has(word) || /^[2-9]BET$/.test(word) || SIZE_WORD.test(word);
const STACK = /^\d+BB$/; // "100bb". A bet has its decimals: "11.0bb".
const isVersus = word => word === 'VS' || word === 'VS.';
const isPlayWord = word => isVersus(word) || isSeat(word) || isActionWord(word);
const isLineSegment = tokens =>
  tokens.length === 1 ? isSeat(tokens[0])
    : tokens.length >= 2 && isSeat(tokens[0])
      && (isVersus(tokens[1]) || isActionWord(tokens[1]));
// "LJ2bets", "Bcalls": a seat and its action without a space between them.
const GLUED = /^(UTG\+?[12]?|EP|MP|LJ|HJ|CO|BTN|BU|B|SB|BB)([2-9]BETS?|FOLDS?|CHECKS?|CALLS?|LIMPS?|RAISES?|JAMS?|SHOVES?|ALLINS?)$/;
const PLURAL = /^([2-9]BET|FOLD|CHECK|CALL|LIMP|RAISE|JAM|SHOVE|ALLIN)S$/;
const NAMES_SEAT = /^(?:UTG|EP|MP|LJ|HJ|CO|BTN|BU|SB|BB)(?![A-Z])/;

function words(part) {
  const raw = part.trim();
  // Keep stack/size folders ("100 bb", "50_bb", "3 bb", "10 BB", "2.5 BB") as
  // big-blind tokens instead of stripping the leading number into seat "BB".
  if (/^(?:\d+(?:\.\d+)?[ ._-]+[Bb]b|\d{2,}[ ._-]+BB|\d+\.\d+[ ._-]+BB|\d+ +BB)$/.test(raw)) {
    return [raw.toUpperCase().replace(/[ ._-]+/g, '')];
  }
  return raw.toUpperCase()
    .replace(/\s*\(\d+\)$/, '') // "call(1)", a file saved twice
    .replace(/(^|[\s_-])([2-9])[ _-]+BET\b/g, '$1$2BET')
    .replace(/^\d+(?:[ _-]|\.(?!\d))[ ._-]*/, '')
    .replace(/ALL[ _-]+IN/g, 'ALLIN')
    .replace(/([A-Z1])VS\.?([A-Z])/g, '$1 VS $2')
    .split(/[\s_-]+/).filter(Boolean)
    .flatMap(w => w.match(GLUED)?.slice(1) || [w])
    .map(w => w.replace(/^([2-9])B$/, '$1BET').replace(PLURAL, '$1'));
}

// "BB vs BTN / Call" and "BTN_open / BB_call" describe the same line.
// Keep all earlier actions where they are given, including the opener's
// first turn when the action comes back around after a 3-bet, 4-bet, or iso.
function pairs(tokens) {
  if (isVersus(tokens[1])) {
    const [who, , other, facing, action] = tokens;
    // "BB vs BTN 2.5bb" can be the open it faces or the raise it makes
    if (tokens.length === 4) return SIZE_WORD.test(facing) ? [] : [[other, 'OPEN'], [who, facing]];
    if (tokens.length !== 5) return [];
    if (facing === '3BET') return [[who, 'OPEN'], [other, facing], [who, action]];
    if (facing === '4BET') return [[other, 'OPEN'], [who, '3BET'], [other, facing], [who, action]];
    if (facing === 'ISO' || facing === 'ISOLATE') return [[who, 'LIMP'], [other, facing], [who, action]];
    return [[other, facing], [who, action]];
  }
  const out = [];
  for (let i = 0; i < tokens.length; i += 2) out.push([tokens[i], tokens[i + 1]]);
  return out;
}

function play(word, raises, limps, free) {
  if (word === 'FOLD' && !free) return 'fold';
  if (word === 'CHECK' && free) return 'check';
  if (['CALL', 'FLAT'].includes(word) && !free) return 'call';
  if (['LIMP', 'COMPLETE'].includes(word) && !raises && !free) return 'call';
  if (['JAM', 'ALLIN', 'SHOVE'].includes(word)) return 'jam';
  if (['OPEN', 'RFI'].includes(word) && !raises && !limps) return 'raise';
  if (['ISO', 'ISOLATE'].includes(word) && !raises && limps) return 'raise';
  if (word === 'RAISE' || word === `${raises + 2}BET` || SIZE_WORD.test(word)) return 'raise';
  return null;
}

function actionLabel(kind, raises, limps, size) {
  if (kind === 'raise') return (raises ? `${raises + 2}-bet` : limps ? 'Raise over limpers' : 'Open') + (size && ` ${size}`);
  if (kind === 'call') return raises ? 'Call' : 'Limp';
  return { fold: 'Fold', check: 'Check', jam: 'All-in' }[kind];
}

/** The line may start at any folder that names a seat: libraries also sort
 *  their files by seat ("BTN/vs_3bet/BTN_2.5bb_BB_11bb_BTN_Call.txt").
 *  `picked`: the path starts with the name of the folder the user picked. */
export function folderLine(path, picked = false) {
  const parts = path.replaceAll('\\', '/').replace(/\.txt$/i, '').split('/');
  const tokens = parts.map(words);
  for (let start = 0; start < parts.length; start++) {
    const line = isLineSegment(tokens[start]) && walkLine(tokens.slice(start).flat());
    const group = line && gameOf(parts.slice(0, start), tokens, line, picked);
    if (typeof group !== 'string') continue;
    for (const s of line) s.key = JSON.stringify(group) + s.key;
    const last = line.pop();
    const before = line.filter(s => s.kind !== 'fold').map(s => `${s.pos} ${s.label.toLowerCase()}`);
    const label = [group, ...before, last.pos].filter(Boolean).join(' · ');
    return { ...last, action: last.label, label, line };
  }
  return null;
}

/** Did the line come to this action? */
function happened(word, line) {
  const size = word.match(SIZE_WORD);
  if (size) return line.some(s => s.move === 'raise' || s.move === `raise${sizeOf(size)}`);
  const raises = line.filter(s => s.kind === 'raise' || s.kind === 'jam').length;
  const bets = word.match(/^(\d)BET$/);
  if (bets) return raises >= bets[1] - 1;
  if (['OPEN', 'RFI', 'RAISE', 'ISO', 'ISOLATE'].includes(word)) return raises > 0;
  if (['LIMP', 'COMPLETE'].includes(word)) return line.some(s => s.label === 'Limp');
  const kind = { FLAT: 'call', ALLIN: 'jam', SHOVE: 'jam' }[word] || word.toLowerCase();
  return word === 'RANGE' || line.some(s => s.kind === kind);
}

/** The folders before the line name the game (50bb and 100bb must never supply
 *  each other's ranges). Folders that only sort the files ("BTN", "vs_3bet")
 *  are left out. One that names an action or a seat the line has not is a part
 *  of the play we could not read. Without it a 3-bet would pass for an open,
 *  so then there is no answer. The folder that was picked never names the
 *  game: all ranges on screen come from it. But one called "vs_3bet" or
 *  "11.0bb" was taken from the middle of a line, and must agree with it too. */
function gameOf(folders, tokens, line, picked) {
  const actor = line.at(-1).pos, game = [];
  for (const [i, folder] of folders.entries()) {
    const top = picked && i === 0;
    if (top && !tokens[i].every(isPlayWord)) continue;
    let sorts = tokens[i].length > 0;
    if (NAMES_SEAT.test(folder) && !isSeat(tokens[i][0])) return null; // "UTGmin"
    for (const [k, word] of tokens[i].entries()) {
      const next = tokens[i][k + 1] ?? '';
      if (isVersus(word)) continue;
      const facing = isVersus(tokens[i][k - 1]), before = facing ? line.slice(0, -1) : line;
      if (word === 'RFI' && !facing) continue; // the spot, with its folds and limps
      if (isActionWord(word) && (facing || !SIZE_WORD.test(word) || (top && !STACK.test(word)))) {
        if (!happened(word, before)) return null;
      } else if (isSeat(word) && (word !== 'B' || isActionWord(next))) {
        if (next.match(SIZE_WORD)?.[1] >= 20) sorts = false; // a stack: "CO_100bb"
        else if (isActionWord(next)) return null;
        else if (facing ? !before.some(s => s.pos === seat(word) && s.kind !== 'fold') : seat(word) !== actor) return null;
      } else sorts = false;
    }
    if (!sorts && !top) game.push(folder);
  }
  return game.join('/');
}

/** Does the picked folder's name tell of play that may go on from folders
 *  above it? The browser does not say what those are. "BTN_open" starts a
 *  hand by itself, but "Open" alone can be the one in "UTG/Open/BTN". */
function midHand(folder) {
  const tokens = words(folder);
  if (tokens.length === 1 && SIZE_WORD.test(tokens[0])) return !(STACK.test(tokens[0]) && parseInt(tokens[0]) >= 20);
  if (tokens.length > 1 && !tokens.some(isVersus) && tokens.some(w => w === 'OPEN' || w === 'RFI')) return false;
  return tokens.some(w => w !== 'RANGE' && !SIZE_WORD.test(w) && isPlayWord(w));
}

/** Every turn from the first seat to the one that acts, or null for a line
 *  that cannot happen. Insert intervening folds in the key, so we can follow
 *  a line past any seats with no chart. */
function walkLine(tokens) {
  // "UTG/2.5bb/BTN/Call/UTG_range": the hands UTG has once the betting is
  // over, which are those of UTG's own last action.
  const whose = tokens.at(-1) === 'RANGE' ? seat(tokens.at(-2)) : null;
  if (whose) tokens = tokens.slice(0, -2);
  const queue = [...SEATS], live = new Set(SEATS), line = [];
  let raises = 0, limps = 0, allIn = false, prefix = '';
  function step(pos, kind, size = '') {
    queue.shift();
    const key = `${prefix}/${pos}`, move = kind + size;
    line.push({ pos, kind, move, key, label: actionLabel(kind, raises, limps, size), rest: pos === 'BB' && !raises ? 'check' : 'fold' });
    prefix = `${key}.${move}`;
    if (kind === 'fold') live.delete(pos);
    if (kind === 'call' && !raises) limps++;
    if (kind === 'raise' || kind === 'jam') {
      raises++;
      allIn = kind === 'jam';
      const i = SEATS.indexOf(pos);
      queue.length = 0;
      queue.push(...SEATS.slice(i + 1).concat(SEATS.slice(0, i)).filter(p => live.has(p)));
    }
  }
  for (const [name, word] of pairs(tokens)) {
    const pos = seat(name);
    if (!queue.includes(pos)) return null;
    while (queue[0] !== pos) step(queue[0], 'fold');
    const kind = play(word, raises, limps, pos === 'BB' && !raises);
    if (!kind || live.size < 2 || (allIn && (kind === 'raise' || (kind === 'jam' && live.size <= 2)))) return null;
    const size = kind === 'raise' && word.match(SIZE_WORD);
    step(pos, kind, size ? sizeOf(size) : '');
  }
  while (whose && line.length && line.at(-1).pos !== whose) line.pop();
  return line.length ? line : null;
}

const full = new Float32Array(COMBOS).fill(1);
const sum = values => values.reduce((s, x) => s + x, 0);
const total = (weights, indices) => indices.reduce((s, i) => s + weights[i], 0);
const ORDER = ['fold', 'check', 'call', 'raise', 'jam'];
const same = (a, b) => a.every((w, i) => w === b[i]);
const combo = i => {
  const hi = Math.floor((1 + Math.sqrt(1 + 8 * i)) / 2);
  return comboName(hi, i - hi * (hi - 1) / 2);
};

/** Each file says how much of each combo takes the action, including how
 *  often it got here. Check that before grouping suits. A single AhKh in
 *  both files is a conflict even though two quarters of AKs would fit.
 *  As in the model editor, the rest folds (checks when checking is free). */
function chartOf(files, arriving) {
  const { pos, label, rest } = files[0];
  const rows = new Map();
  for (const file of files) {
    const other = rows.get(file.move);
    if (!other) rows.set(file.move, file);
    else if (same(file.weights, other.weights)) {
      file.repeat = true;
      file.reason = `Same range as ${other.path}.`;
    } else throw new Error(`Two different ranges for ${pos}’s ${file.action.toLowerCase()}.`);
  }
  const listed = new Float64Array(COMBOS);
  for (const { weights } of rows.values()) {
    for (let i = 0; i < COMBOS; i++) listed[i] += weights[i];
  }
  // Range exports round each action (and parent range) to 2-6 decimals (up to
  // 0.005 per file). Allow that rounding on hands that reached this spot, but
  // never allow a hand that the seat folded earlier (arriving[i] === 0).
  const slack = 0.005 * (rows.size + (arriving && arriving !== full ? 1 : 0)) + 1e-5;
  const excess = listed.findIndex((w, i) => {
    const avail = arriving?.[i] ?? 1;
    return w > (avail === 0 ? 0 : avail + slack);
  });
  if (excess >= 0) throw new Error(`The actions use more of ${combo(excess)} than ${pos} has here.`);

  // Don't invent a starting range for a seat that has already acted when
  // its earlier file is missing. An explicit, partial fold file is similar.
  const partial = !arriving || (rows.has(rest) && arriving.some((w, i) => w > 0 && listed[i] < w - slack));
  const scaled = new Map();
  for (const [move, row] of rows) scaled.set(move, { kind: row.kind, move, action: row.action, weights: Float32Array.from(row.weights) });
  // Renormalize combos whose rounded action weights slightly exceed the
  // arriving reach so per-hand action shares never sum past 100%.
  for (let i = 0; i < COMBOS; i++) {
    const avail = arriving?.[i] ?? 1;
    if (listed[i] > avail && listed[i] > 0) {
      const k = avail / listed[i];
      for (const row of scaled.values()) row.weights[i] *= k;
      listed[i] = avail;
    }
  }
  if (arriving && !rows.has(rest)) {
    scaled.set(rest, { kind: rest, move: rest, action: rest === 'fold' ? 'Fold' : 'Check',
      weights: arriving.map((w, i) => Math.max(0, w - listed[i])) });
  } else if (arriving && !partial) {
    const restRow = scaled.get(rest);
    for (let i = 0; i < COMBOS; i++) {
      if (listed[i] < arriving[i]) restRow.weights[i] += arriving[i] - listed[i];
    }
  }
  const weights = partial ? listed : arriving;
  const count = sum(weights);
  const reach = hands.map(indices => total(weights, indices) / indices.length);
  const actions = [], strategy = [];
  const sized = row => parseFloat(row.move.replace(row.kind, '')) || 0;
  for (const row of [...scaled.values()].sort((a, b) => ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind) || sized(a) - sized(b))) {
    const { kind, move } = row;
    actions.push({ kind, move, label: row.action, freq: sum(row.weights) / count, weights: row.weights });
    hands.forEach((indices, h) => strategy.push(reach[h] ? total(row.weights, indices) / (reach[h] * indices.length) : 0));
  }
  return { kind: 'action', actor_pos: pos, label, actions, reach, strategy, weights, partial };
}

/** A decision can be opened by name even if no opener's chart was supplied.
 *  Link charts only through actions we have, passing over omitted folds.
 *  A chart's path uses the same action indices as the Lab ribbon. */
function chartsOf(files) {
  const groups = new Map();
  for (const file of files) {
    if (file.reason) continue;
    if (!groups.has(file.key)) groups.set(file.key, []);
    groups.get(file.key).push(file);
  }
  const charts = [], byKey = new Map();
  const sorted = [...groups.values()].sort(([a], [b]) => a.line.length - b.line.length);
  for (const group of sorted) {
    const { key, pos, line } = group[0];
    let arriving = full, parent, action;
    for (const s of line) {
      const earlier = byKey.get(s.key);
      if (!earlier && s.kind === 'fold') continue;
      parent = earlier;
      action = earlier?.actions.find(a => a.move === s.move);
      if (s.pos === pos) arriving = action?.weights;
    }
    try {
      const chart = chartOf(group, arriving);
      for (const file of group) file.partial = chart.partial;
      chart.id = charts.length;
      chart.root = action ? parent.root : chart.id;
      chart.path = action ? [...parent.path, parent.actions.indexOf(action)] : [];
      if (action) action.next = chart.id;
      charts.push(chart);
      byKey.set(key, chart);
    } catch (e) {
      for (const file of group) file.reason = e.message;
    }
  }
  return charts;
}

/** The strip can end on a range, even when there is no next chart. Unlike
 *  a solved game these files say nothing about the pot or the stacks. */
export function folderView(charts, root, path) {
  let chart = charts[root];
  const history = [];
  for (const k of path) {
    const action = chart.actions[k];
    history.push({ ...chart, chosen: k });
    if (action.next == null) {
      const label = `${chart.label} ${action.label.toLowerCase()}`;
      const range = { kind: 'range', actor_pos: chart.actor_pos, actions: [], label,
        weights: action.weights, reach: hands.map(indices => total(action.weights, indices) / indices.length) };
      return { ...range, history: [...history, range] };
    }
    chart = charts[action.next];
  }
  return { ...chart, history: [...history, chart] };
}

// Bound the whole selection before reading a file or asking the server.
// Even a range listing every combo separately fits easily in 128 KB.
const FILES = 5000, SIZE = 128 * 1024, TOTAL = 8 * 1024 * 1024;
const tooMany = 'More than 5,000 files. Pick a smaller folder of ranges.';

/** A dropped directory may come in batches of 100. Read until the empty
 *  batch, limiting the walk itself, not just the files we end up using. */
export async function droppedRanges(transfer, signal) {
  if (transfer.items?.length > FILES) throw new Error(tooMany);
  const fileItems = Array.from(transfer.items || []).filter(item => !item.kind || item.kind === 'file');
  const entries = fileItems.map(item => item.webkitGetAsEntry?.()).filter(Boolean);
  if (!entries.some(e => e.isDirectory)) return transfer.files;
  if (entries.length !== 1) throw new Error('Drop one folder at a time.');
  const files = [];
  let visited = 0;
  async function visit(entry) {
    signal?.throwIfAborted();
    if (++visited > 15000 || entry.fullPath.length > 1024) throw new Error('Pick a smaller folder with fewer subfolders.');
    if (entry.isFile) {
      if (files.length >= FILES) throw new Error(tooMany);
      const file = await new Promise((ok, fail) => entry.file(ok, fail)).catch(() => null);
      files.push({ file, path: entry.fullPath.slice(1) });
      return;
    }
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise((ok, fail) => reader.readEntries(ok, fail))
        .catch(() => { throw new Error('Could not read a folder. Try Choose folder instead.'); });
      if (!batch.length) break;
      for (const child of batch) await visit(child);
    }
  }
  await visit(entries[0]);
  return files;
}

/** A picked folder (FileList), or a drop with a relative path beside each
 *  file. Only recognized range text goes to the local range parser. */
export async function readRangeFolder(picked, parseRange, { signal, progress } = {}) {
  if (picked.length > FILES) throw new Error(tooMany);
  const files = Array.from(picked, item => {
    const file = 'file' in item ? item.file : item;
    const path = (item.path || file.webkitRelativePath || file.name).replaceAll('\\', '/');
    return { path, file };
  }).sort((a, b) => a.path.localeCompare(b.path));
  const first = files[0]?.path.split('/')[0];
  const folder = first && files.every(f => f.path.startsWith(`${first}/`)) ? first : '';
  let bytes = 0;
  for (const row of files) {
    const { path, file } = row;
    if (/\.rng$/i.test(path)) row.reason = 'A MonkerSolver file. GTOpen reads .txt ranges.';
    else if (!/\.txt$/i.test(path) || /(^|\/)\./.test(path)) row.reason = 'Not a range file.';
    else if (!file) row.reason = 'Could not read this file.';
    else if (!file.size) row.reason = 'Empty file.';
    else if (file.size > SIZE) row.reason = 'Larger than 128 KB.';
    else {
      const line = path.length <= 1024 && folderLine(path, !!folder);
      if (!line) row.reason = 'Could not tell the seat and action from the name.';
      else {
        Object.assign(row, line);
        bytes += file.size;
      }
    }
  }
  if (bytes > TOTAL) throw new Error('More than 8 MB of ranges. Pick a smaller folder.');
  const candidates = files.filter(f => !f.reason);
  for (const [i, row] of candidates.entries()) {
    signal?.throwIfAborted();
    progress?.(i + 1, candidates.length);
    const text = await row.file.text().catch(() => null);
    signal?.throwIfAborted();
    if (text == null) row.reason = 'Could not read this file.';
    else if (!text.trim()) row.reason = 'Empty file.';
    else if (isTreeText(text)) row.reason = 'Open this tree in Setup.';
    else {
      try {
        const { weights } = await parseRange(text.trim());
        if (weights?.length !== COMBOS || !weights.every(w => Number.isFinite(w) && w >= 0 && w <= 1)) {
          throw new Error('GTOpen did not return a full range. Try again.');
        }
        row.weights = Float32Array.from(weights);
        if (!row.weights.some(w => w > 0)) row.reason = 'No hands in this range.';
      } catch (e) {
        if (e.status !== 400) throw e; // a lost server does not mean a bad file
        row.reason = e.detail || 'Could not read the range.';
      }
    }
  }
  const charts = chartsOf(files);
  const accepted = [], repeats = [], skipped = [];
  for (const { path, reason, repeat, label, action, weights, partial } of files) {
    if (reason) (repeat ? repeats : skipped).push({ path, reason });
    else accepted.push({ path, label: `${label} ${action.toLowerCase()}`, combos: sum(weights), partial });
  }
  return { name: folder || 'PioSOLVER ranges', midHand: !!folder && midHand(folder), charts, accepted, repeats, skipped };
}
