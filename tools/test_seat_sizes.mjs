// Three and four players: one menu of bet sizes for all, or one for each seat.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { menusDiffer, seatMenus, sizeFields, SEAT_SIZES_LEVEL } from '../web/js/seat_sizes.js';
import { createSeatSizing } from '../web/js/four_players.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const menu = (bet, raise) => [0, 1, 2].map(() => ({ bet, raise }));
const none = { bet: '', raise: '' };
const A = menu('33', 'a'), B = menu('50 100', '2.5x');

// both forms read as a menu per seat
assert.deepEqual(seatMenus({ sizes: A }), [A, A, A]);
assert.deepEqual(seatMenus({ seat_sizes: [A, B, A] }), [A, B, A]);
// a request over the API may leave streets out, or go on after the river
assert.deepEqual(seatMenus(null), [0, 1, 2].map(() => [none, none, none]));
assert.deepEqual(seatMenus({ sizes: [{ bet: ' 33 ' }] })[2], [{ bet: '33', raise: '' }, none, none]);
assert.deepEqual(seatMenus({ seat_sizes: [A, [...B, none], []] }), [A, B, [none, none, none]]);
assert.equal(menusDiffer({ sizes: A }), false);
assert.equal(menusDiffer({ seat_sizes: [A, A, A] }), false);
assert.equal(menusDiffer({ seat_sizes: [A, A, B] }), true);
// four players send both forms as `sizes`
const ranges = ['AA', 'KK', 'QQ', 'JJ'];
assert.deepEqual(seatMenus({ ranges, sizes: A }), [A, A, A, A]);
assert.deepEqual(seatMenus({ ranges, sizes: [A, B, A, B] }), [A, B, A, B]);
assert.equal(menusDiffer({ ranges, sizes: [A, A, A, A] }), false);
assert.equal(menusDiffer({ ranges, sizes: [A, A, A, B] }), true, 'the fourth counts');

// equal menus go out as the shared one, which older servers take too
assert.deepEqual(sizeFields(A), { sizes: A });
assert.deepEqual(sizeFields([A, A, A]), { sizes: A });
assert.deepEqual(sizeFields([A, B, A]), { seat_sizes: [A, B, A] });
const river = A.map((r, st) => (st === 2 ? { ...r, raise: '' } : r));
assert.deepEqual(Object.keys(sizeFields([A, A, river])), ['seat_sizes'], 'one box is enough');

// Setup's rows: those of three players leave those of four alone
{
  const rows = [];
  const row = (kind, cls) => {
    const fields = [0, 1, 2].map(street => ({
      value: A[street][kind], dataset: { kind, street }, setAttribute() {},
    }));
    const classes = new Set([cls]);
    const tip = `Sizes any player may ${kind}.`;
    return {
      cls, classes, fields, firstElementChild: { dataset: { tip } }, querySelectorAll: () => fields, cloneNode: () => row(kind, cls),
      classList: { add: c => classes.add(c), toggle: (c, on) => { classes[on ? 'add' : 'delete'](c); } },
    };
  };
  for (const cls of ['only-3', 'only-4']) for (const kind of ['bet', 'raise']) rows.push(row(kind, cls));
  const body = { querySelectorAll: q => rows.filter(r => `tr.${r.cls}` === q), appendChild: r => rows.push(r) };
  const box = () => ({ checked: false, addEventListener(event, fn) { this[event] = fn; } });
  const [three, four] = [box(), box()];
  const seats = ['SB', 'BB', 'BTN'];
  const sizing = createSeatSizing(body, three, () => seats, 3);
  assert.deepEqual(sizeFields(sizing.read()), { sizes: A });
  three.checked = true;
  three.change();
  assert.deepEqual(sizing.read(), [A, A, A], 'every seat starts with the shared sizes');
  const own = rows.filter(r => r.classes.has('own-size-row'));
  assert.deepEqual(own.map(r => r.firstElementChild.textContent),
    ['SB bet', 'SB raise', 'BB bet', 'BB raise', 'BTN bet', 'BTN raise']);
  // a row of one player does not say "any player" when the mouse is on it
  assert.equal(own[3].firstElementChild.dataset.tip, 'Sizes BB may raise.');
  assert.equal(rows[1].firstElementChild.dataset.tip, 'Sizes any player may raise.', 'the shared row keeps its own');
  seats[1] = 'HJ';
  sizing.showNames();
  assert.equal(own[2].firstElementChild.dataset.tip, 'Sizes HJ may bet.', 'a new name, in the tip too');
  seats[1] = 'BB';
  sizing.showNames();
  sizing.set([A, B, A]);
  assert.deepEqual(sizeFields(sizing.read()), { seat_sizes: [A, B, A] });
  assert.ok(rows.slice(0, 2).every(r => r.classes.has('hidden')));
  assert.ok(!rows[2].classes.has('hidden'));
  assert.deepEqual(four.checked, false);
}

// the page asks for the server that knows the new form
assert.ok(NEEDS_SERVER_LEVEL >= SEAT_SIZES_LEVEL);
const rust = readFileSync(new URL('../crates/server/src/version.rs', import.meta.url), 'utf8');
assert.ok(+/SERVER_LEVEL: u32 = (\d+)/.exec(rust)[1] >= SEAT_SIZES_LEVEL);
const page = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
assert.match(page, /<input type="checkbox" id="three-seat-sizes">/, 'one shared menu is the default');

console.log('sizes per seat: ok');
