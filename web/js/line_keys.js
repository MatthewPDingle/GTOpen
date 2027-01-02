// The keys that walk a line of play, the same ones wherever there is a line:
// Browse, the Preflop Lab and Practice. node tools/test_line_keys.mjs

/** The key somebody pressed, whatever the keyboard writes at the moment: with
 *  Korean, Russian or Greek letters on, the key marked F does not give an "f",
 *  and a French keyboard has its numbers with Shift. Letters are capitals. A
 *  sign counts as itself: the $ on the 4 is no 4. With Num Lock off the number
 *  pad has arrows, Home and End where its digits are, and those are what was
 *  pressed. */
export function pressed(e) {
  if (/^[a-z0-9]$/i.test(e.key)) return e.key.toUpperCase();
  if (e.key === '=') return '+'; // the same key without Shift
  if (e.key === '_') return '-';
  const [, letter, digit] = /^(?:Key([A-Z])|(?:Digit|Numpad)(\d))$/.exec(e.code || '') || [];
  if (letter && !/^[!-~]$/.test(e.key)) return letter;
  if (digit && !e.shiftKey && !/^([+-]|Arrow.+|Page.+|Home|End|Insert|Clear)$/.test(e.key)) return digit;
  return e.key;
}

/** The key of each action of a decision: F folds, C checks or calls, A goes all
 *  in, R makes the one bet or raise there is, 1 2 3 the first, second, third of
 *  several. (`buttonsOf` in practice_deck.js gives Practice the same.) */
export function actionKeys(actions) {
  const keys = actions.map(({ kind, label }) => ({ fold: 'F', check: 'C', call: 'C', jam: 'A' })[kind] ?? (/^all-in/i.test(label) ? 'A' : ''));
  const several = keys.filter(k => !k).length > 1;
  let n = 0;
  return keys.map(k => k || (several ? String(++n) : 'R'));
}

const DECK = [...'shdc'].flatMap(suit => [...'23456789TJQKA'].map(rank => rank + suit));

/** The next higher card (`by` 1) or the next lower one (-1) that is not in
 *  `out`. After the ace comes the two of the next suit. Without a `card` it
 *  starts at the end it comes from. */
export function nextCard(card, by, out) {
  let i = card ? DECK.indexOf(card) : by > 0 ? -1 : DECK.length;
  do i = (i + by + DECK.length) % DECK.length; while (out.includes(DECK[i]));
  return DECK[i];
}

/** A line with another card dealt at step `at`. What was played after it stays,
 *  because every card has the same actions behind it, up to a river that would
 *  be the same card again. `history` has a box for each step and one for what
 *  is next. */
export function otherCard(line, history, at, card) {
  const twice = line.findIndex((step, i) => i > at && step.card === card), end = twice < 0 ? line.length : twice;
  return {
    line: line.slice(0, end).map((step, i) => (i === at ? { type: 'card', card } : step)),
    history: history && history.slice(0, end + 1).map((box, i) => (i === at ? { ...box, card } : i === twice ? { ...box, card: null } : box)),
  };
}

const WALKS = /^([A-Z0-9+-]|Backspace|Arrow(Left|Right))$/;
const ALONG = /^(Backspace|Arrow(Left|Right))$/;
/** What lies over the page and has the keys while it is open. */
const BOXES = 'dialog[open], [role="dialog"]:not(.hidden)', MENUS = '.view-menu:not(.hidden)';
const isOpen = what => [...document.querySelectorAll(what)].some(el => el.getClientRects().length > 0);

/** Gives `press` each key that may walk a line while `shown()`: not one that is
 *  typed into a box, that a menu or window over the page has, or that something
 *  on the page took already. `press` says whether it did anything with it.
 *
 *  A key pressed while a decision is still being read (`busy()`) means the one
 *  after it, so it waits for `ready()`. A step along the line needs no answer
 *  and goes at once. A key that is held down steps on only where that is a way
 *  to look through (cards, the line), and no faster than the answers come.
 *
 *  `hold(key, down)` is asked first, for a key that does something only while it
 *  is down: whether this is one. It hears of its end too, also when the page
 *  loses the keyboard meanwhile. */
export function walkByKeys({ shown, busy, press, hold }) {
  const waiting = [];
  let held = null;
  const letGo = () => { if (held) hold(held, false); held = null; };
  const waits = key => busy() && !ALONG.test(key);
  /** Presses what waits as far as it can be, and says whether the last one did anything. */
  const go = () => {
    let did = false;
    while (waiting.length && !waits(waiting[0])) did = press(waiting.shift());
    return did;
  };
  document.addEventListener('keydown', e => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || !shown()) return;
    if (e.target.isContentEditable || e.target.closest?.('input, select, textarea') || isOpen(BOXES)) return;
    const key = pressed(e);
    if (!WALKS.test(key)) return;
    // (an open menu follows the line: a step back with Backspace is not one of its keys)
    if (key !== 'Backspace' && isOpen(MENUS)) return;
    if (held === key) return;
    if (!held && !e.repeat && hold?.(key, true)) { held = key; return; }
    if (e.repeat && (busy() || /^[A-Z0-9]$/.test(key))) { e.preventDefault(); return; }
    if (waiting.length < 8) waiting.push(key);
    if (go() || waiting.length) e.preventDefault();
  });
  document.addEventListener('keyup', e => { if (held === pressed(e)) letGo(); });
  window.addEventListener('blur', letGo);
  return {
    /** The decision that was asked for is on screen. */
    ready() { if (shown()) go(); else waiting.length = 0; },
    /** What waits means nothing any more: another spot, or the read failed. */
    forget() { waiting.length = 0; },
  };
}
