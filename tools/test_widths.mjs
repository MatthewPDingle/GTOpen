// What app.css says at a width: the parts of the page that would stand outside
// a narrow window, or be cut off in it, wrap or get smaller instead. It reads
// the rules only. How the page looks needs a browser: see "Phones and small
// windows" in docs/agents/browse-and-page.md.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const css = readFileSync(new URL('../web/css/app.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const rules = []; // [the media query they stand in, the selectors, the declarations]
for (const [, kind, query, body, head, own] of css.matchAll(/@(media|container)([^{]*)\{((?:[^{}]*\{[^{}]*\})*)\s*\}|([^{}]+)\{([^{}]*)\}/g)) {
  if (kind === 'media') for (const [, inner, text] of body.matchAll(/([^{}]+)\{([^{}]*)\}/g)) rules.push([query, inner, text]);
  else if (!kind) rules.push(['', head, own]);
}
/** The selectors of a rule, apart at the commas that are not in brackets. */
const selectors = head => {
  const out = [''];
  let deep = 0;
  for (const c of head) {
    if (c === ',' && !deep) { out.push(''); continue; }
    deep += c === '(' ? 1 : c === ')' ? -1 : 0;
    out[out.length - 1] += c;
  }
  return out.map(s => s.trim());
};
/** What a selector, written as it is in app.css, has for a property in a window this wide. */
function says(width, selector, property) {
  let value;
  for (const [media, head, text] of rules) {
    const fits = [...media.matchAll(/\((min|max)-width:\s*(\d+)px\)/g)].every(([, end, px]) => (end === 'min' ? width >= +px : width <= +px));
    if (!fits || (media && !/width/.test(media)) || !selectors(head).includes(selector)) continue;
    for (const line of text.split(';')) if (line.slice(0, line.indexOf(':')).trim() === property) value = line.slice(line.indexOf(':') + 1).trim();
  }
  return value;
}
/** The property has this value at the first widths and not at the others. */
function only(selector, property, value, at, notAt = []) {
  for (const w of at) assert.equal(says(w, selector, property), value, `${selector} at ${w} px`);
  for (const w of notAt) assert.notEqual(says(w, selector, property), value, `${selector} at ${w} px`);
}
const PHONES = [320, 360, 390, 480], WIDE = [1501, 1600, 1920];
assert.equal(says(761, '#topbar', 'flex-wrap'), 'wrap', 'the rules are read');
assert.equal(says(1280, '#topbar', 'flex-wrap'), undefined, 'and their widths');

// ---- the top bar: its right end takes two short lines where one does not fit ----
only('#hdr-right', 'flex-wrap', 'wrap', [320, 980, 981, 1100, 1270], [1271, ...WIDE]);
only('.wordmark em', 'display', 'none', [981, 1270], [1271, ...WIDE]);
// the note to restart needs them up to 1,410 px, a check beside a solve button up to 1,500 px
only('#hdr-right:has(.app-restart:not(.hidden))', 'flex-wrap', 'wrap', [1271, 1410], [1411, ...WIDE]);
only('#hdr-right:has(#solve-controls:not(.hidden)):has(#status-pill.hands)', 'flex-wrap', 'wrap', [1271, 1500], WIDE);
// two lines fit the bar's 46 px, three cut STOP off: what was shared goes first
only('#hdr-right:has(.app-restart:not(.hidden)) #share-note', 'display', 'none', [981, 1500], WIDE);

// ---- Browse ----
// the row over the grid, HANDS OF to copy range, needs about 1,000 px in one line
only('.browse-modes', 'flex-wrap', 'wrap', [320, 760, 761, 844, 960, 1440]);
// a hand grid that was fitted to a wide window may get narrower again
only('#view-browse .browse-grid', 'grid-template-columns', 'minmax(0, 1fr)', [320, 768, 1100], [1101, ...WIDE]);
only('#view-browse .matrix', 'grid-template-columns', 'repeat(13, minmax(0, 1fr))', [320, 1100], [1101, ...WIDE]);
// the name of a hand and its number each have a line in a cell of 27 px, in Setup's range too
for (const part of ['.tag', '.sub']) {
  assert.match(says(390, `:is(#view-browse, #range-matrix) .cell ${part}`, 'font-size'), /^clamp\(\dpx, 2\.\dvw/);
  assert.equal(says(768, `:is(#view-browse, #range-matrix) .cell ${part}`, 'font-size'), undefined);
}
// a finger on a hand: the bars are drawn anew under it, and must not end the tap
only('.cell .bars', 'pointer-events', 'none', [320, 1920]);
// the display menu opens to the side that has room, as "copy range" does
only('.view-menu.flip', 'left', '0', [320, 1920]);
assert.match(readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8'), /toRoom\(viewMenu\)/);
// under the grid: the words of WHY below the bar, FILTERS in one column and its suits in two lines
only('.why-row .t', 'grid-column', '1 / -1', PHONES, [481, ...WIDE]);
only('.why-pop .pc', 'gap', '5px', [320, 374], [390, ...WIDE]);
only('.filter-suits', 'flex-wrap', 'wrap', PHONES);
only('#view-browse .filter-cols', 'grid-template-columns', 'minmax(0, 1fr)', PHONES, [768, ...WIDE]);
// three players in COMPARE (four have rules of their own)
only('.cmp.multi:not(.four) .cmp-row', 'gap', '0 6px', PHONES, [481, ...WIDE]);
// BLOCKERS: "Bet 7.92 (33%)" takes two lines, and the arrow of the sorted column is still there
only('.bk-head', 'white-space', 'normal', [390, 1180, 1500], WIDE);
// the tiles of a hand's combos, two in a row with the compact names
only('.hand-tiles.cols3', 'grid-template-columns', '1fr 1fr', PHONES, [481, ...WIDE]);
only('.lab-full', 'display', 'none', PHONES, [481, ...WIDE]);
only('.lab-short', 'display', 'none', [481, ...WIDE], PHONES);
// the number on an action's tile leaves room for the combos
only('.at-foot', 'gap', '2px', [390, 1366, 1500], WIDE);

// ---- Setup ----
only('.deck-picker', 'grid-template-columns', 'repeat(13, minmax(0, 1fr))', [320, 1920]);
only('#view-setup #preset-select', 'flex', '1 1 150px', PHONES, [481, ...WIDE]);

// ---- Reports ----
// the views, Chart to Compare: a phone has room for half of them in one line
only('.rep-display', 'flex-wrap', 'wrap', [390]);
only('.rep-order-controls', 'flex-wrap', 'wrap', PHONES, [481, ...WIDE]);
// the button that hides the library is placed in its panel, and New report has its whole height there
only('.rep-sidebar', 'position', 'relative', [320, 1100], [1101, ...WIDE]);
only('.rep-sidebar', 'max-height', 'none', [320, 1100], [1101, ...WIDE]);
only('#rep-features .rep-feat-grid', 'grid-template-columns', 'minmax(0, 1fr)', PHONES, [768, ...WIDE]);
// the grids of a turn report are at least 330 px wide, but never wider than the page
assert.match(says(320, '.sr-grids', 'grid-template-columns'), /minmax\(min\(100%, max\(330px,/);

// ---- the Preflop Lab ----
// the row over the chart: its buttons take a line of their own where they do not fit beside the rest, and
// one below the other on the narrowest phones
only('.pfl-nodetools', 'flex-wrap', 'wrap', [320, 390, 1280, 1920]);
only('.pfl-main > .pfl-nodehead', 'flex-wrap', 'wrap', [320, 390, 1280, 1920]);
// "Sizes by seat": the boxes of that side are up to 90 px wide, where a phone has less
only('.pfl-position-sizes input', 'max-width', '100%', [360]);

// ---- My Hands and Practice ----
// the sessions stand in a row above the list, which needs up to 960 px
only('#mh-sessions', 'display', 'flex', [390, 761, 1260], [1261, ...WIDE]);
only('.mh-list:not(.mh-leaks) th', 'white-space', 'normal', [981, 1360], [1361, ...WIDE]);
only('.mh-opts', 'flex-wrap', 'wrap', [320, 390]);
only('.mh-prog.on', 'flex-wrap', 'wrap', PHONES, [768, ...WIDE]);
only('.pr-list th', 'white-space', 'normal', [761, 900], [901, ...WIDE]);
// "CLOSE ONES" has 122 px beside its label on the narrowest phones, and no word there breaks
only('.pr-box .f .seg button', 'letter-spacing', '0', [320, 374]);
only('.pr-box .f .seg button', 'letter-spacing', '.05em', [375, 390, 760]);
// a decision's tip is as wide as its table ("All-in 100 (1397%)" is a long name), never wider than
// the window: its sentences wrap to the table, and where the table has no room the name wraps
only('#tip:has(.mh-tip:not(.c3))', 'max-width', 'min(520px, calc(100% - 16px))', [320, 390, 1280, 1920]);
only('#tip:has(.mh-tip:not(.c3)) :is(.rep-tip-heading > .dim, .sr-tipnote)', 'min-width', '100%', [320, 1920]);
assert.match(says(320, '#tip .mh-tip', 'grid-template-columns'), /^minmax\(0, auto\)/);
only('#tip .mh-tip:not(.c3) > span:nth-child(4n + 1)', 'white-space', 'normal', [320, 1920]);

console.log('widths: ok');
