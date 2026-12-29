// Tests for the Setup/Solve convergence chart layout, dot hit-testing and readout.
import assert from 'node:assert/strict';
import {
  layoutConvergence,
  nearestCheckPoint,
  formatCheckExploit,
  placeCallout,
} from '../web/js/convergence_chart.js';

// Empty history produces no layout.
assert.equal(layoutConvergence([], { width: 600, height: 290, target: 0.3 }), null);

// Single accuracy check (e.g. first check after a warm start) still plots a dot.
const one = layoutConvergence([{ iteration: 30, exploit_pct: 1.25, elapsed_secs: 4.2 }], {
  width: 600,
  height: 290,
  target: 0.3,
});
assert.equal(one.points.length, 1);
assert.equal(one.points[0].iteration, 30);
assert.equal(one.points[0].exploit_pct, 1.25);
assert.ok(Number.isFinite(one.points[0].x) && Number.isFinite(one.points[0].y));

// Multiple checks: x increases with iteration, y decreases as exploitability falls.
const multi = layoutConvergence(
  [
    { iteration: 30, exploit_pct: 2.41234, elapsed_secs: 3 },
    { iteration: 40, exploit_pct: 1.105, elapsed_secs: 5 },
    { iteration: 60, exploit_pct: 0.41289, elapsed_secs: 8 },
    { iteration: 90, exploit_pct: 0.245, elapsed_secs: 12 },
  ],
  { width: 600, height: 290, target: 0.3 },
);
assert.equal(multi.points.length, 4);
assert.equal(multi.xMax, 90);
for (let i = 1; i < multi.points.length; i++) {
  assert.ok(multi.points[i].x > multi.points[i - 1].x);
  assert.ok(multi.points[i].y > multi.points[i - 1].y); // lower exploit_pct sits lower on screen
}

// Log-scale ticks include both decades (1×) and visual halfway markers (3×) with clean labels.
const labels = multi.ticks.map(t => t.label);
assert.deepEqual(labels, ['0.3%', '1%']);
const wide = layoutConvergence(
  [
    { iteration: 10, exploit_pct: 12, elapsed_secs: 1 },
    { iteration: 100, exploit_pct: 0.08, elapsed_secs: 10 },
  ],
  { width: 600, height: 290, target: 0.3 },
);
assert.deepEqual(
  wide.ticks.map(t => [t.label, t.major]),
  [
    ['0.1%', true],
    ['0.3%', false],
    ['1%', true],
    ['3%', false],
    ['10%', true],
  ],
);

// Hit-testing picks the nearest dot within radius and ignores distant pointer positions.
const p2 = multi.points[2];
assert.equal(nearestCheckPoint(multi.points, p2.x + 3, p2.y - 4)?.index, 2);
assert.equal(nearestCheckPoint(multi.points, 5, 5), null);

// Exploitability formatting keeps 4 decimals and handles very small values cleanly.
assert.equal(formatCheckExploit(0.41289), '0.4129%');
assert.equal(formatCheckExploit(2.5), '2.5000%');
assert.equal(formatCheckExploit(0.0004123), '0.000412%');
assert.equal(formatCheckExploit(0), '0.0000%');

// Callout flips inside the canvas near top-right edges.
const nearEdge = placeCallout({ x: 580, y: 12 }, 110, 38, 600, 290);
assert.ok(nearEdge.x >= 6 && nearEdge.x + 110 <= 594);
assert.ok(nearEdge.y >= 6 && nearEdge.y + 38 <= 284);

console.log('test_convergence_chart.mjs: ok');
