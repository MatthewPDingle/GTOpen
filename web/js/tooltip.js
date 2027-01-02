// Lightweight styled tooltips. Add data-tip="..." to any element (works for
// dynamically rendered content via event delegation). Tips show on mouse
// hover AND on keyboard focus, and their text is live: if the element's
// data-tip attribute changes while its tip is up (e.g. an updating readout),
// the tip re-reads and repositions.
//
// Contract: while a tip is up the tip element is role="tooltip" and the
// target carries aria-describedby="tip", so assistive tech reads the same
// text the pointer shows; the link is removed on hide. Keyboard focus shows
// at once (no hover delay). Escape hides. An info dot opens on a click or tap
// too, and so does a control with data-tip-click: its only job is its tip. A
// finger has no hover: a tap opens the tip of anything that is not a control
// itself (a number, a word, a column's heading), and the next touch closes it.
//
// An explanatory dot is a real button (a focusable span announces no button
// role):
//   <button type="button" class="info-dot" aria-label="WHAT THIS EXPLAINS"
//     data-tip="THE EXPLANATION">?</button>
// (aria-label names the subject; the tip stays the explanation.)

import { placeGridTip } from './tip_place.js';

let tipEl = null;
let showTimer = null;
let currentTarget = null;
let tipObserver = null; // watches the current target's data-tip for live edits
let pointer = null;
let finger = false;    // the last press or hover was a finger's

// A control whose only job is its tip.
const TIP_ONLY = '.info-dot, [data-tip-click]';
// What a tap is for already, so it opens no tip there. A hand that a tap picks
// for a lock has the role of a button; the range editors are painted on; a row
// of the filters sets its filter (the tab's own tip says what it does). What
// the keyboard reaches (`tabindex="0"`) is a row that opens or the chart of a
// report, unless it has a tip: then it is a number or a word that the keyboard
// stops at for that tip alone. (The boxes of the line over a grid go to their
// decision, and stand in a bar with such a tip. The Preflop Lab's status line
// takes the keyboard for the tips of the numbers in it, and does nothing.)
const TAP_DOES = 'a[href], button, input, select, textarea, label, summary, [role="button"], [tabindex="0"]:not([data-tip]):not(#pfl-status), ' +
  '#rep-canvas, .filter-row, .hist-seg:not(.hist-preflop):not(.pfl-straddle-post), [data-act], .matrix.editor, #pfl-paint';
/** Does a tap on `n` open the tip of `t`, the element around it that has one? */
export const tapOpens = (n, t) => {
  if (!t) return false;
  const does = n.closest(TAP_DOES);
  // (a label without a field is only the word over a number)
  return t.matches(TIP_ONLY) || !does || (does.localName === 'label' && !does.control);
};

export function initTooltips() {
  tipEl = document.createElement('div');
  tipEl.id = 'tip';
  tipEl.setAttribute('role', 'tooltip');
  document.body.appendChild(tipEl);
  tipObserver = new MutationObserver(() => {
    if (currentTarget && tipEl.classList.contains('show')) show(currentTarget);
  });

  const tipTarget = n => n instanceof Element ? n.closest('[data-tip]') : null;
  const enter = (t, immediate = false) => {
    if (t === currentTarget) return;
    hide();
    if (!t) return;
    currentTarget = t;
    if (immediate) show(t);
    else showTimer = setTimeout(() => show(t), 400);
  };
  const leave = (t, next) => {
    if (t && t === currentTarget && !(next instanceof Element && t.contains(next))) hide();
  };

  // A tap sends the mouse's events too, once the finger is up: they are not
  // a hover, and the mousedown among them must not close the tip it opened.
  for (const type of ['pointerover', 'pointerdown']) {
    document.addEventListener(type, e => { finger = e.pointerType === 'touch'; }, true);
  }
  document.addEventListener('mouseover', e => {
    if (finger) return;
    pointer = { x: e.clientX, y: e.clientY };
    enter(tipTarget(e.target));
  });
  // Large surfaces (report charts) opt into a cursor anchor. Re-enter after
  // crossing an empty part of the canvas without requiring a mouseout first.
  document.addEventListener('mousemove', e => {
    const t = finger ? null : tipTarget(e.target);
    if (!t?.hasAttribute('data-tip-follow-pointer')) return;
    pointer = { x: e.clientX, y: e.clientY };
    enter(t);
    if (tipEl.classList.contains('show')) position(t);
  });
  // (after a tap a browser may put the mouse back where it was: no hover ends)
  document.addEventListener('mouseout', e => { if (!finger) leave(tipTarget(e.target), e.relatedTarget); });
  // keyboard: focused elements (buttons, tabindexed surfaces) get the same
  // tips at once — but only when the focus is keyboard-driven (:focus-visible
  // semantics). Clicks also move focus (buttons, and the tabindexed
  // containers via any non-focusable child), and without this gate the
  // focusin that follows every mousedown would resurrect the very tip the
  // mousedown just hid, parking it over whatever the user clicked.
  let keyboardFocus = false;
  document.addEventListener('keydown', e => {
    keyboardFocus = true;
    if (e.key === 'Escape') hide();
  }, true);
  document.addEventListener('pointerdown', () => { keyboardFocus = false; }, true);
  document.addEventListener('focusin', e => {
    if (keyboardFocus) { pointer = null; enter(tipTarget(e.target), true); }
  });
  document.addEventListener('focusout', e => leave(tipTarget(e.target), e.relatedTarget));
  document.addEventListener('mousedown', () => { if (!finger) hide(); }, true);
  document.addEventListener('pointerdown', () => { if (finger) hide(); }, true);
  // a finger that scrolls ends in pointercancel, so this is a tap
  document.addEventListener('pointerup', e => {
    const t = finger && e.target instanceof Element ? tipTarget(e.target) : null;
    if (tapOpens(e.target, t)) { pointer = { x: e.clientX, y: e.clientY }; enter(t, true); }
  }, true);
  // a tap on the tip itself closes it, and does not go through to what is below
  tipEl.addEventListener('touchend', e => { if (e.cancelable) e.preventDefault(); });
  // A control that exists only for its tip also opens it on a click: the
  // mousedown above just hid it.
  document.addEventListener('click', e => {
    const t = tipTarget(e.target);
    if (t?.matches(TIP_ONLY)) { pointer = null; enter(t, true); }
  });
  window.addEventListener('scroll', hide, true);
  window.addEventListener('resize', hide);
  document.addEventListener('close', hide, true);
}

function describe(t) {
  const prior = t.getAttribute('aria-describedby');
  const ids = (prior || '').split(/\s+/).filter(Boolean);
  if (ids.includes(tipEl.id)) return;
  t.dataset.tipDescribed = prior || '';
  t.setAttribute('aria-describedby', [...ids, tipEl.id].join(' '));
}

function undescribe() {
  if (!currentTarget) return;
  const prior = currentTarget.dataset.tipDescribed;
  delete currentTarget.dataset.tipDescribed;
  if (prior) currentTarget.setAttribute('aria-describedby', prior);
  else currentTarget.removeAttribute('aria-describedby');
}

function show(t) {
  if (!document.body.contains(t)) return hide();
  const text = t.dataset.tip;
  if (!text) return hide();
  // A modal dialog is in the browser's top layer; its field help must live
  // inside that dialog to remain visible above the backdrop.
  const host = t.closest('dialog[open]') || document.body;
  if (tipEl.parentElement !== host) host.appendChild(tipEl);
  // data-tip-html: an optional richer rendering of the same tip as trusted
  // markup built by the app (the hand grids' aligned action tables) — never
  // user or server text unescaped. data-tip stays the plain-text version, so
  // a client running an older tooltip.js still gets a readable tip.
  const html = t.dataset.tipHtml;
  if (html) tipEl.innerHTML = html;
  else tipEl.textContent = text;
  if (currentTarget !== t) { undescribe(); currentTarget = t; }
  describe(t);
  tipEl.classList.add('show');
  tipEl.classList.toggle('tapped', finger);
  // live content: re-invoke show() when this element's data-tip changes
  // (re-observing the same node just replaces the options — no duplicates)
  tipObserver.observe(t, { attributes: true, attributeFilter: ['data-tip', 'data-tip-html'] });
  position(t);
}

/** Where a tip's target is on screen. A target that has no box of its own
 *  (display: contents, a row whose cells sit in someone else's grid) is
 *  where its children are. */
function targetRect(t) {
  const r = t.getBoundingClientRect();
  if (r.width || r.height || !t.children.length) return r;
  const rs = [...t.children].map(c => c.getBoundingClientRect()).filter(c => c.width || c.height);
  if (!rs.length) return r;
  const left = Math.min(...rs.map(c => c.left)), top = Math.min(...rs.map(c => c.top));
  const right = Math.max(...rs.map(c => c.right)), bottom = Math.max(...rs.map(c => c.bottom));
  return { left, top, right, bottom, width: right - left, height: bottom - top };
}

function position(t) {
  const r = targetRect(t);
  const tw = tipEl.offsetWidth;
  const th = tipEl.offsetHeight;
  const follow = pointer && t.hasAttribute('data-tip-follow-pointer');
  // a hand in a grid: the tip keeps to the grid's panel and to the side that
  // covers the fewest hands of the range (below the hand when all are equal)
  if (!follow && t.classList.contains('cell') &&
    placeGridTip(t, tipEl, { sides: ['below', 'above', 'right', 'left'], first: 'center', gap: 9, inset: 0 })) return;
  const proposedX = follow ? pointer.x + 14 : r.left + r.width / 2 - tw / 2;
  // the room is the window less its scroll bars: `innerWidth` counts a bar
  // that takes 15 px on Windows, and a tip put against it stood under the bar
  const room = { w: document.documentElement.clientWidth || window.innerWidth, h: document.documentElement.clientHeight || window.innerHeight };
  const x = Math.max(8, Math.min(proposedX, room.w - tw - 8));
  let y = follow ? pointer.y + 16 : r.bottom + 9;
  if (y + th > room.h - 8) y = (follow ? pointer.y : r.top) - th - 12;
  y = Math.max(8, Math.min(y, room.h - th - 8));
  tipEl.style.left = `${x}px`;
  tipEl.style.top = `${y}px`;
}

function hide() {
  clearTimeout(showTimer);
  undescribe();
  currentTarget = null;
  if (tipObserver) tipObserver.disconnect();
  if (tipEl) tipEl.classList.remove('show');
}
