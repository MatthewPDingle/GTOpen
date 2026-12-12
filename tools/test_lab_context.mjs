// node tools/test_lab_context.mjs
import assert from 'node:assert/strict';
import { labCandidates, findLabExport, labBrowseContext } from '../web/js/lab_context.js';

// SETUP rewrites a range's text; here: upper case, no spaces
const setupText = async t => { if (t === 'bad') throw new Error('parse'); return t.replace(/\s+/g, '').toUpperCase(); };

const older = { name: 'BB vs CO · old', oop_pos: 'BB', ip_pos: 'CO', pot_bb: 5.5, eff_stack_bb: 97.5,
  range_oop: 'aa, kk', range_ip: 'qq', segments: [{ pos: 'CO', label: 'raise 2.5' }],
  villains: { oop: null, ip: { name: 'Maniac Alt', stats: {} } }, aggressor: 1, pot_type: 'srp' };
const newer = { ...older, name: 'BB vs CO · new', villains: { oop: null, ip: { name: 'Nit', stats: {} } } };
const other = { ...older, name: 'other', range_ip: 'jj' };
const three = { name: '3 players', positions: ['SB', 'BB', 'CO'], pot_bb: 5.5, eff_stack_bb: 97.5 };
const bad = { ...older, name: 'bad', range_oop: 'bad' };
const req = { range_oop: 'AA,KK', range_ip: 'QQ', starting_pot: 5.5000000001, effective_stack: 97.5 };

// pot and stack narrow the list; three-player exports never match
assert.deepEqual(labCandidates([three, older, other], req).map(s => s.name), ['BB vs CO · old', 'other']);
assert.deepEqual(labCandidates([older], { ...req, starting_pot: 6 }), []);
assert.deepEqual(labCandidates([older], { ...req, effective_stack: 100 }), []);
assert.deepEqual(labCandidates([older], { ranges: ['AA', 'KK', 'QQ'], starting_pot: 5.5 }), []);
assert.deepEqual(labCandidates(null, req), []);
assert.deepEqual(labCandidates([older], null), []);

// ranges are compared as SETUP writes them; the first (newest) match wins
assert.equal((await findLabExport([bad, other, newer, older], req, setupText)).name, 'BB vs CO · new');
assert.equal(await findLabExport([other, three], req, setupText), null);
assert.equal(await findLabExport([older], { ...req, range_ip: 'QQ,JJ' }, setupText), null);
assert.equal(await findLabExport([], req, setupText), null);

// Browse gets the line and the models, not the ranges
assert.deepEqual(labBrowseContext(older), { potBb: 5.5, effStackBb: 97.5,
  segments: older.segments, villains: older.villains, aggressor: 1, pot_type: 'srp' });
assert.deepEqual(labBrowseContext({ pot_bb: 3, eff_stack_bb: 50 }),
  { potBb: 3, effStackBb: 50, segments: [], villains: null, aggressor: null, pot_type: null });

console.log('lab context: ok');
