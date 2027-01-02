// The words the Browse tab's list of locks is built from (web/js/browse.js).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { shortAction, lockWhere, lockMix, handList, plainLockError, freezeableAncestors, solvesEnded, guessNote } from '../web/js/browse.js';

assert.equal(shortAction('Bet 4.25 (50%)'), 'Bet 4.25');
assert.equal(shortAction('All-in 26'), 'All-in 26');
assert.equal(shortAction('Raise 12 (62.5%)'), 'Raise 12');

// where a lock sits
assert.equal(lockWhere([]), 'first decision');
assert.equal(lockWhere(['Check']), 'after Check');
assert.equal(lockWhere(['Check', 'Bet 4.25 (50%)']), 'after Check › Bet 4.25');
assert.equal(lockWhere(['Check', 'Bet 4.25 (50%)', 'Call', '7h', 'Check']), 'after … › Call › 7h › Check',
  'a long line keeps its last three steps');

// has a solve run since a lock was set? The iteration count does not say: it starts again
// with the solve, so the solves are counted, less the one still running (it takes the lock in)
const locked = solvesEnded({ state: 'done', iteration: 150, solves: 1 });
assert.ok(solvesEnded({ state: 'running', iteration: 40, solves: 2 }) <= locked);
assert.ok(solvesEnded({ state: 'done', iteration: 90, solves: 2 }) > locked);
const midway = solvesEnded({ state: 'running', iteration: 90, solves: 1 });
assert.ok(solvesEnded({ state: 'done', iteration: 60, solves: 1 }) > midway);
assert.ok(solvesEnded({ state: 'done', iteration: 170 }) > solvesEnded({ state: 'done', iteration: 150 }), 'an older server');

// what a lock makes the range do: actions under 1% are left out
assert.equal(lockMix(['Check', 'Bet 4.25 (50%)', 'All-in 26'], [1, 0, 0]), '100% Check');
assert.equal(lockMix(['Check', 'All-in 26'], [0.594, 0.406]), '59% Check, 41% All-in 26');
assert.equal(lockMix(['Fold', 'Call'], [0.004, 0.996]), '100% Call');

// least EV loss onto an action the solve never takes: whose hands do it is a guess
const sizes = ['Check', 'Bet 4.25 (50%)', 'All-in 26'];
assert.equal(guessNote(sizes, [0.6, 0.4, 0], [50, 50, 0]), '');
assert.match(guessNote(sizes, [0.6, 0.4, 0], [40, 50, 10]), /hardly ever takes All-in 26 here/);
assert.match(guessNote(sizes, [1, 0, 0], [0.4, 0.5, 0.1]), /takes Bet 4.25 or All-in 26 here/);

assert.equal(handList(['AA', 'AKs', 'AKo']), 'AA, AKs, AKo');
assert.equal(handList(['AA', 'KK', 'QQ', 'JJ', 'TT', '99', '88', '77']), 'AA, KK, QQ, JJ, TT + 3 more');

// the solver's refusal of a one-suit lock on a board with twin suits, in plain words
// (the message is the one lock_node in crates/solver/src/query.rs sends)
const plain = plainLockError(new Error('per-hand lock breaks the suit symmetry the solver uses on this board: ' +
  'Ac7c is mirrored by Ad7d — lock the mirror to the same frequencies too (or solve with isomorphism off, SOLVER_ISO=0)'));
assert.match(plain.message, /Ac7c and Ad7d are the same hand apart from the suits/);
assert.match(plain.message, /locked alike/);
assert.doesNotMatch(plain.message, /SOLVER_ISO|isomorphism|symmetry/, 'no solver words reach the page');
const other = new Error('frequencies must sum to 1');
assert.equal(plainLockError(other), other, 'any other error passes through untouched');

// "keep earlier play" counts only the locked player's own earlier decisions
// when the server keeps just those: root (OOP), Check (IP), All-in (OOP to act).
const path = [{ type: 'action', index: 0 }, { type: 'action', index: 1 }];
const labels = ['Check', 'All-in 26'];
const ownOop = i => i % 2 === 0; // OOP acts at the root, IP after the check
assert.equal(freezeableAncestors(path, labels, 'As8h9d', () => false), 2, 'an older server keeps both players');
assert.equal(freezeableAncestors(path, labels, 'As8h9d', () => false, ownOop), 1, "only OOP's own decision");
assert.equal(freezeableAncestors(path, labels, 'As8h9d', d => d.endsWith('root'), ownOop), 0,
  'nothing to keep when that decision is already locked');

// the head of the lock box is in capitals; a hand picked for it is not: K7s, not K7S
assert.match(readFileSync(new URL('../web/css/app.css', import.meta.url), 'utf8'), /^\.lock-picked \{ text-transform: none; \}/m);

console.log('test_browse_locks: ok');
