// Read the player: how the strangers are dealt, what is said about them and how
// a guess is judged (web/js/reads_deck.js), a round on the page (reads.js), and
// the start page of PRACTICE with it (practice.js): node tools/test_reads.mjs
//
// Every random number here comes from a fixed start, so a run says the same as
// the last one.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  TYPES, SAY, COST, COSTLY, costOf, typesOf, tableFor, mix, seeded, dealPlayer, evidence, judge, verdict, costWords, cuesFor, against,
  handWords, madeWords, foldedWords, classOf, readsSum, readsRecord, mixedWords, wholeCost, recordCost, WATCH, WATCH_USUAL, PLAYERS_A_ROUND,
} from '../web/js/reads_deck.js';
import { El, reply, until, words } from './mini_dom.mjs';
import { roundRecord } from '../web/js/practice_deck.js';
import { cardFromString } from '../web/js/cards.js';
import { classify } from '../web/js/classify.js';
import { initReads } from '../web/js/reads.js';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const LIST = JSON.parse(read('../cache/archetypes.json'));
const near = (a, b, eps, what) => assert.ok(Math.abs(a - b) <= eps, `${what || ''}: ${a} is not ${b}`);
const sum = list => list.reduce((a, b) => a + b, 0);
const pc = x => `${(100 * x).toFixed(0)}%`;
const entry = name => LIST.find(a => a.name === `Data · ${name}`);
const { types, why } = typesOf(LIST);
assert.equal(why, '');
assert.deepEqual(types.map(t => t.name), TYPES);
const table = tableFor(types);

// Nobody has a gender in this app; "they" has its own verb form, and one is one.
const GENDER = /\b(he|his|him|himself|she|her|hers|herself)\b/i;
const BAD = [GENDER, /\bthey (is|\w+s)\b/i, /\b(1|one) (times|chances|hands|bets|raises|limpers|players)\b/i];
const wellSaid = text => {
  for (const bad of BAD) { const m = bad.exec(text); assert.ok(!m, m && `"${m[0]}" in: ${text.slice(Math.max(0, m.index - 80), m.index + 80)}`); }
};

// ---------------------------------------------- a file that is not as it was --
{
  const without = (name, change) => LIST.map(a => (a.name === `Data · ${name}` ? change(structuredClone(a)) : a)).filter(Boolean);
  for (const none of [[], null, undefined, {}, LIST.filter(a => !a.name.startsWith('Data'))]) {
    const got = typesOf(none);
    assert.equal(got.types, null);
    assert.match(got.why, /not there.*cache\/archetypes\.json/, 'the page says which file is missing');
  }
  assert.match(typesOf(without('Whale', () => null)).why, /no Whale in cache\/archetypes\.json/);
  let got = typesOf(without('Nit', a => { delete a.stats.open_limp; a.postflop.cbet = [70, null, 40]; return a; }));
  assert.equal(got.types, null);
  assert.match(got.why, /a nit .*how often they limp first in, how often they c-bet/);
  got = typesOf(without('TAG', a => { delete a.stats; delete a.postflop; return a; }));
  assert.match(got.why, /a TAG/);
  assert.equal(got.why.match(/how often they /g).length, 12, 'every number it needs is named');
  wellSaid(got.why);
  // what is not measured for everybody has a stand-in
  got = typesOf(LIST.map(a => { const b = structuredClone(a); for (const k of ['cont_vs_raise_bands', 'cont_squeeze', 'squeeze', 'fourbet', 'flatten']) delete b.stats?.[k]; return b; }));
  assert.equal(got.why, '');
  assert.ok(got.types.every(t => t.called === t.cont[1] && t.squeeze === t.three), 'a called raise like the raise alone');
  const sheet = dealPlayer(tableFor(got.types), { hands: 200, rnd: seeded(1) });
  near(sum(evidence(tableFor(got.types), sheet).chance), 1, 1e-9, 'without the extras');
}

// ----------------------------------------------- the numbers at a decision --
/** Folds of `pct` percent to the usual bet, against one that counts as `size` pots: with the server's own usual bet. */
const USUAL = JSON.parse(/const USUAL_BET: \[f64; 3\] = (\[[^\]]+\])/.exec(read('../crates/solver/src/query.rs'))[1]);
const foldsTo = (pct, st, size) => { const odds = pct / (100 - pct) * size / USUAL[st]; return 100 * odds / (1 + odds); };
/** What a player can face after the flop, and what it counts as: a bet more when it is bigger, a raise of their own much less. */
const FACED = [[{ f: 0 }, 1 / 3], [{ f: 1 }, 1 / 2], [{ f: 2 }, 2 / 3], [{ f: 3 }, 1], [{ f: -1 }, 1], [{ again: true }, 0.27], [{ f: 1, all: true }, 0.5], [{ again: true, all: true }, 0.135]];
for (const [i, t] of types.entries()) {
  const { stats: s, postflop: f } = entry(t.name), what = t.name, eps = 1e-6;
  const is = (spot, a, want) => near(mix(table.types[i], spot)[a], want / 100, eps, `${what} ${JSON.stringify(spot)} ${a}`);
  const bands = s.cont_vs_raise_bands || [[3.5, s.cont_vs_raise], [999, s.cont_vs_raise]];
  for (const [to, cont] of [[3, bands[0][1]], [4, s.cont_vs_raise], [6, bands.at(-1)[1]]]) {
    is({ k: 'cold', to, c: 0 }, 'raise', s.threebet);
    is({ k: 'cold', to, c: 0 }, 'fold', 100 - Math.max(cont, s.threebet));
    // once it was called: the number for that, whatever the size
    is({ k: 'cold', to, c: 2 }, 'raise', s.squeeze);
    is({ k: 'cold', to, c: 2 }, 'fold', 100 - s.cont_squeeze);
    assert.notEqual(s.cont_squeeze, s.cont_vs_raise, 'the two are not the same number');
  }
  // what the file says nothing about is the same for every type, and no evidence
  is({ k: 'squeezed' }, 'call', 50);
  is({ k: 'squeezed', limp: true }, 'call', 17);
  is({ k: 'option' }, 'raise', s.iso_raise);
  is({ k: 'limped' }, 'fold', 100 - s.cont_vs_raise_limped);
  is({ k: 'faced3' }, 'fold', s.fold_to_3bet);
  is({ k: 'faced3' }, 'raise', s.fourbet);
  for (const st of [0, 1, 2]) {
    is({ k: 'cbet', st }, 'bet', f.cbet[st]);
    for (const [met, size] of FACED) {
      const fold = foldsTo(f.fold_to_bet[st], st, size);
      is({ k: 'facing', st, ...met }, 'fold', fold);
      if (met.all) assert.equal(mix(t, { k: 'facing', st, ...met }).raise, undefined, 'nobody raises an all-in');
      else is({ k: 'facing', st, ...met }, 'raise', f.raise_bet / (100 - f.fold_to_bet[st]) * (100 - fold));
    }
    is({ k: 'lead', st }, 'bet', f.donk);
  }
}
// First in: the file's own numbers, except for a maniac who limps more than raises
// there (its heads-up hands were read with the blinds the wrong way round).
{
  const firstIn = list => Object.fromEntries(typesOf(list).types.map(t => [t.name, [t.open.raise, t.open.limp]]));
  const file = name => [entry(name).stats.open_raise / 100, entry(name).stats.open_limp / 100], got = firstIn(LIST);
  for (const name of TYPES) if (name !== 'Maniac') assert.deepEqual(got[name], file(name), name);
  assert.ok(got.Whale[1] > got.Whale[0], 'a whale does limp more than raise');
  const [raise, limp] = file('Maniac');
  assert.deepEqual(got.Maniac, limp > raise ? [0.596, 0.134] : [raise, limp]);
  // a file that is right again is taken as it is
  const right = LIST.map(a => (a.name === 'Data · Maniac' ? { ...a, stats: { ...a.stats, open_raise: 58, open_limp: 15 } } : a));
  assert.deepEqual(firstIn(right).Maniac, [0.58, 0.15]);
  // by the types' own rule (report_phh.py) a maniac raises half of the hands they play
  const m = TYPES.indexOf('Maniac');
  assert.ok(table.raised[m] / table.plays[m] > 0.5, `raises ${pc(table.raised[m] / table.plays[m])}`);
}
/** A type's row in the table of player_types.md, section 1, the last column first: players met, folds to a flop bet, ... */
const studied = name => read('../docs/player_types.md').split('## 1.')[1].split('\n').find(l => l.startsWith(`| ${name} |`)).split('|').slice(1, -1).reverse().map(x => x.trim());
// the others at the table are the pool, each type as often as it was met
{
  const met = TYPES.map(name => +studied(name)[0].replace(/,/g, ''));
  assert.ok(met.every(n => n > 0));
  for (const key of ['three', 'called', 'limped', 'raises']) near(table.pool[key], sum(types.map((t, i) => met[i] * t[key])) / sum(met), 1e-9, `the pool, ${key}`);
}
// the actions of a decision add up to one, for every seat and every table
const SPOTS = [{ k: 'option' }, { k: 'cold', to: 3, c: 0 }, { k: 'cold', to: 7, c: 3 }, { k: 'two' }, { k: 'limped' }, { k: 'faced3' }, { k: 'squeezed' }, { k: 'squeezed', limp: true },
  ...[0, 1, 2].flatMap(st => [{ k: 'cbet', st }, { k: 'lead', st }, ...FACED.map(([met]) => ({ k: 'facing', st, ...met }))])];
for (const n of [6, 7, 8, 9]) {
  const at = tableFor(types, n);
  assert.equal(at.names.length, n);
  for (const [i, t] of at.types.entries()) {
    const seats = Array.from({ length: n - 1 }, (_, j) => j);
    for (const s of [...SPOTS, ...seats.flatMap(j => [{ k: 'first', i: j }, { k: 'over', i: j, l: 1 }])]) {
      const m = Object.values(mix(t, s));
      near(sum(m), 1, 1e-9, `${t.name} ${JSON.stringify(s)}`);
      assert.ok(m.every(x => x >= 0 && x <= 1));
    }
    // wider late than early, and the type's own numbers over all the seats
    assert.ok(t.first[n - 3].raise > t.first[0].raise, `${t.name} raises more on the button`);
    for (const [k, raise, limp] of [['first', t.open.raise, t.open.limp], ['over', t.iso, t.behind]]) {
      near(at.rates[i][k].raise, raise, 1e-4, `${n} seats, ${t.name}, ${k}: raises`);
      near(at.rates[i][k].limp, limp, 1e-4, `${n} seats, ${t.name}, ${k}: limps`);
    }
  }
}
// at the drill's table each type plays and raises about as many hands as it was measured to
for (const [i, t] of types.entries()) {
  const { stats } = entry(t.name);
  near(100 * table.plays[i], stats.vpip, 4, `${t.name}: VPIP`);
  near(100 * table.raised[i], stats.pfr, 4, `${t.name}: PFR`);
}

// --------------------------------------------- what comes out of the dealing --
// Each kind of decision counted over many hands is what it was dealt with.
{
  let checked = 0, worst = 0;
  const count = (at, name, hands, seed) => {
    const i = TYPES.indexOf(name), t = at.types[i], sheet = dealPlayer(at, { type: name, hands, rnd: seeded(seed), cards: false }), by = {};
    const add = (k, a, n = 1) => { const x = by[k] ||= { n: 0 }; x.n += n; x[a] = (x[a] || 0) + n; };
    for (const k in sheet.folded) add(k, 'fold', sheet.folded[k]);
    for (const h of sheet.hands) {
      // first decisions by their kind, the others by everything that counts there
      for (const { k, a, limp } of h.pre) add(k === 'first' || k === 'over' || k === 'cold' ? k : JSON.stringify({ k, limp }), a);
      for (const [j, s] of h.pre.entries()) if (s.k === 'squeezed') assert.equal(!!s.limp, h.pre[j - 1].a === 'limp', 'a limper who called the first raise is a caller');
      for (const { k, st, a, f, again, all } of h.post) add(JSON.stringify(k === 'facing' ? { k, st, f: all ? undefined : f, again, all: all || undefined } : { k, st }), a);
    }
    const free = by['{"k":"option"}']?.check || 0, played = sheet.hands.length - free;
    const see = (k, n, p, what) => {
      const off = Math.abs(k - n * p) / Math.sqrt(Math.max(n * p * (1 - p), 1));
      checked++; worst = Math.max(worst, off);
      assert.ok(off < 4.2, `${name}, ${what}: ${k} of ${n} is not ${pc(p)}`);
    };
    see(played, hands, at.plays[i], 'plays');
    for (const k of ['first', 'over', 'cold']) for (const a in at.rates[i][k]) see(by[k][a] || 0, by[k].n, at.rates[i][k][a], `${k} ${a}`);
    for (const k in by) {
      if (k === 'first' || k === 'over' || k === 'cold') continue;
      const m = mix(t, JSON.parse(k));
      for (const a in m) if (by[k].n * m[a] * (1 - m[a]) > 10) see(by[k][a] || 0, by[k].n, m[a], `${k} ${a}`);   // enough of them to tell
    }
    return Object.keys(by);
  };
  const kinds = new Set();
  for (const [i, name] of TYPES.entries()) count(table, name, 40000, 100 + i).forEach(k => kinds.add(k));
  for (const n of [6, 9]) for (const name of ['TAG', 'Loose-passive fish']) count(tableFor(types, n), name, 15000, n);
  for (const s of ['first', 'over', 'cold', { k: 'option' }, { k: 'limped' }, { k: 'faced3' }, { k: 'squeezed' }, { k: 'squeezed', limp: true }, ...[0, 1, 2].flatMap(st =>
    [{ k: 'cbet', st }, { k: 'lead', st }, { k: 'facing', st, again: true }, { k: 'facing', st, all: true }, ...[-1, 0, 1, 2, 3].map(f => ({ k: 'facing', st, f }))])]) {
    const k = typeof s === 'string' ? s : JSON.stringify(s);
    assert.ok(kinds.has(k), `${k} was dealt`);
  }
  console.log(`dealt as measured: ${checked} frequencies checked, the furthest ${worst.toFixed(1)} standard errors off`);
}

// ------------------------------------------------------------- the evidence --
{
  // by hand: five hands folded at once and one limp in the third seat
  const limp = { seat: 2, pre: [{ k: 'first', i: 2, to: 1, by: -1, a: 'limp' }], post: [{ k: 'lead', st: 0, a: 'check' }, { k: 'facing', st: 0, f: 1, a: 'fold' }], won: false, board: null, cards: null };
  const sheet = { is: 'Nit', watched: 6, folded: { first: 3, over: 0, cold: 2 }, hands: [limp] };
  const p = table.types.map((t, i) => table.rates[i].first.fold ** 3 * table.rates[i].cold.fold ** 2 * t.first[2].limp * (1 - t.leads) * foldsTo(100 * t.folds[0], 0, 0.5) / 100);
  const got = evidence(table, sheet).chance;
  got.forEach((x, i) => near(x, p[i] / sum(p), 1e-9, `${TYPES[i]} by hand`));
  // only what is on the page counts
  assert.deepEqual(evidence(table, { ...sheet, is: 'Whale' }).chance, got);
  // nothing seen: every type as likely as the next
  evidence(table, { watched: 0, folded: { first: 0, over: 0, cold: 0 }, hands: [] }).chance.forEach(x => near(x, 1 / 7, 1e-12, 'nothing seen'));
}

// Many players: how often the best guess is the right one, whether "70%" comes
// true 7 times in 10, and what they showed.
const dealt = {}, bins = Array.from({ length: 10 }, () => [0, 0, 0]), share = {};
for (const [hands, players] of [[12, 700], [25, 700], [60, 280], [150, 105]]) {
  const rnd = seeded(hands), by = TYPES.map(() => 0);
  dealt[hands] = Array.from({ length: players }, (_, k) => {
    const sheet = dealPlayer(table, { type: TYPES[k % 7], hands, rnd }), ev = evidence(table, sheet), is = k % 7;
    near(sum(ev.chance), 1, 1e-9, 'the types add up to one');
    assert.ok(ev.chance.every(x => x >= 0 && x <= 1));
    assert.equal(sheet.folded.first + sheet.folded.over + sheet.folded.cold + sheet.hands.length, hands);
    if (ev.chance.indexOf(Math.max(...ev.chance)) === is) by[is]++;
    if (hands === 12 || hands === 25) ev.chance.forEach((x, i) => { const b = bins[Math.min(9, Math.floor(10 * x))]; b[0]++; b[1] += x; b[2] += i === is; });
    return { sheet, ev };
  });
  share[hands] = sum(by) / players;
  console.log(`${String(hands).padStart(4)} hands watched: the best guess is right ${pc(share[hands])} of the time (${TYPES.map((t, i) => `${SAY[t].button.toLowerCase()} ${pc(by[i] * 7 / players)}`).join(', ')})`);
}
assert.ok(share[12] < share[25] - 0.08 && share[25] < share[60] - 0.08, 'few hands say clearly less');
assert.ok(share[150] > 0.93, 'after many hands it is nearly always the right one');
for (const [n, said, came] of bins) if (n > 100) near(said / n, came / n, 4.2 * Math.sqrt(0.25 / n), 'as likely as it says');

// -------------------------------------------------------- the cards they show --
{
  const shown = Object.values(dealt).flat().flatMap(x => x.sheet.hands).filter(h => h.cards);
  assert.ok(shown.length > 500);
  for (const h of shown) {
    assert.equal(h.board.length, 5);
    assert.equal(new Set([...h.board, ...h.cards]).size, 7, 'no card twice');
    assert.ok([...h.board, ...h.cards].every(c => Number.isInteger(c) && c >= 0 && c < 52));
    assert.ok(madeWords(h));
  }
  assert.ok(Object.values(dealt).flat().flatMap(x => x.sheet.hands).every(h => !!h.cards === !!h.board && !(h.cards && h.won)), 'cards only where a hand was shown down');
  // whoever puts money in to the end mostly has something; without a bet it can be anything
  const good = ['no_made', 'king_high', 'ace_high'], strong = list => list.filter(h => !good.includes(classify(h.board, ...h.cards).made)).length / list.length;
  const last = h => h.post.at(-1)?.a, called = shown.filter(h => last(h) === 'call' && h.post.at(-1).st === 2), checked = shown.filter(h => h.post.length && h.post.every(s => s.a === 'check'));
  const pushed = shown.filter(h => [0, 1, 2].every(st => h.post.some(s => s.st === st && (s.a === 'bet' || s.a === 'raise'))));
  assert.ok(called.length > 40 && checked.length > 40 && pushed.length > 40, `${called.length} ${checked.length} ${pushed.length}`);
  console.log(`cards shown: ${shown.length}; at least a pair after calling the river ${pc(strong(called))}, after betting all three streets ${pc(strong(pushed))}, after checking down ${pc(strong(checked))}`);
  assert.ok(strong(called) > 0.85 && strong(pushed) > 0.85 && strong(checked) < 0.75);
  // a nit's raises are better hands than a maniac's
  const order = 'AA KK QQ JJ TT AKs AQs AKo 99 KQs AJs KJs 88 ATs 66 77 AQo QJs KTs A5s AJo'.split(' ');
  const premium = name => { const l = Object.values(dealt).flat().filter(x => x.sheet.is === name).flatMap(x => x.sheet.hands).filter(h => h.cards && h.pre[0].a === 'raise'); return l.filter(h => order.includes(classOf(...h.cards))).length / l.length; };
  assert.ok(premium('Nit') > premium('Maniac') + 0.25, `${premium('Nit')} ${premium('Maniac')}`);
  assert.equal(classOf(cardFromString('5h'), cardFromString('Ah')), 'A5s');
  assert.equal(classOf(cardFromString('Kd'), cardFromString('Kh')), 'KK');
}

// ------------------------------------------------------------------ the cues --
{
  const plain = x => x.steps.map(s => s.before + s.does + s.after).join(', ');
  // cues whose two shares hang on the street and the size of the bet
  const AFTER = { folds: ['facing', 'fold'], cbet: ['cbet', 'bet'] }, met = { folds: 0, cbet: 0 };
  let named = 0, wrong = 0, holds = 0;
  for (const { sheet, ev } of [...dealt[12].slice(0, 210), ...dealt[25].slice(0, 210), ...dealt[60].slice(0, 70)]) {
    const is = TYPES.indexOf(sheet.is), pre = sheet.hands.map(h => plain(handWords(h, table.names)[0])), counted = re => pre.filter(x => re.test(x)).length;
    for (const said of [sheet.is, TYPES[(is + 1 + sheet.hands.length % 6) % 7]]) {
      const j = judge(ev.chance, said, sheet.is), cues = cuesFor(table, sheet, ev, j);
      assert.ok(cues.length <= 3);
      assert.equal(new Set(cues.map(c => `${c.key} ${c.forIs}`)).size, cues.length, 'no two that say the same');
      for (const c of cues) {
        named++;
        const [a, b] = c.rates;
        assert.ok(c.k >= 0 && c.k <= c.n && a >= 0 && a <= 1 && b >= 0 && b <= 1 && c.is !== c.than);
        assert.ok(c.words.includes(SAY[c.is].a.slice(2)) && c.words.includes(SAY[c.than].a.slice(2)), c.words);
        const shares = c.words.match(/(under )?\d+%/g) || [];
        assert.ok(shares.length === 2 && shares[0] !== shares[1], c.words);
        wellSaid(c.words);
        assert.ok(!/NaN|undefined|null/.test(c.words), c.words);
        assert.equal(c.words.includes('{cards}'), !!c.cards);
        if (!j.fair && !j.lucky) assert.ok(c.forIs, 'after a clear case only what speaks for the true type');
        // it does make the one type more likely than the other
        if (c.key !== 'cards') {
          const clip = x => Math.min(1 - 1e-9, Math.max(1e-9, x)), tells = c.k * Math.log(clip(a) / clip(b)) + (c.n - c.k) * Math.log((1 - clip(a)) / (1 - clip(b)));
          assert.ok((c.forIs ? tells >= 0.299 : tells <= -0.299) && Math.abs(a - b) >= 0.03, `${c.words} ${tells}`);
        } else assert.ok((c.forIs ? a >= 1.499 * b : b >= 1.499 * a) && Math.max(a, b) >= 0.05, c.words);
        // the shares are what the two types do in the very spots this player was in
        if (AFTER[c.key]) {
          const [k, does] = AFTER[c.key], there = sheet.hands.flatMap(h => h.post).filter(s => s.k === k);
          assert.deepEqual([c.k, c.n], [there.filter(s => s.a === does).length, there.length]);
          for (const [i, name] of [c.is, c.than].entries()) near(c.rates[i], sum(there.map(s => mix(table.types[TYPES.indexOf(name)], s)[does])) / there.length, 1e-9, c.words);
          met[c.key]++;
        }
        // what it counts can be counted on the page
        if (c.key === 'plays') assert.deepEqual([c.k, c.n], [pre.length - counted(/^checks/), sheet.watched]);
        if (/^They limped first in (\d|the one)/.test(c.words)) assert.deepEqual([c.k, c.n], [counted(/^limps first in/), sheet.folded.first + counted(/ first in/)]);
        if (/^They re-raised/.test(c.words)) assert.deepEqual([c.k, c.n], [counted(/^3-bets/), sheet.folded.cold + counted(/^(3-bets|calls)/)]);
      }
      // and together they are most of what tells the two types apart
      if (said !== sheet.is && !j.fair) { wrong++; holds += Math.min(1.5, sum(cues.map(c => c.tells)) / (ev.ll[is] - ev.ll[TYPES.indexOf(said)])); }
    }
  }
  console.log(`cues: ${named} named; after a wrong guess they hold ${pc(holds / wrong)} of what tells the two types apart`);
  assert.ok(named > 800 && holds / wrong > 0.7 && holds / wrong < 1.25);
  assert.ok(Object.values(met).every(n => n > 20), JSON.stringify(met));
}
{
  // the words of one clear case
  const hand = (k, a, extra = {}) => ({ seat: 3, pre: [{ k, i: 3, l: 1, to: 3, by: 1, c: 0, a, mine: 4, ...extra }], post: [], won: true, board: null, cards: null });
  const sheet = { is: 'Loose-passive fish', watched: 25, folded: { first: 8, over: 3, cold: 7 }, hands: [...Array(6).fill(hand('first', 'limp')), hand('option', 'check')] };
  const ev = evidence(table, sheet), cues = cuesFor(table, sheet, ev, judge(ev.chance, 'Nit', sheet.is));
  assert.match(cues[0].words, /^They limped first in 6 of 14 times\. A fish limps there 2[45]% of the time, a nit 2%\.$/);
  const right = cuesFor(table, sheet, ev, judge(ev.chance, sheet.is, sheet.is));
  assert.match(right.map(c => c.words).join(' '), /They played 6 of 25 hands, not counting one free look from the big blind\. A fish plays 3[34]%, a whale 5[78]%\./);
}
{
  // a maniac nobody could take for another type: what the hands say is no less than in a closer case
  const hand = (k, a, more = {}) => ({ seat: 3, pre: [{ k, i: 3, l: 0, to: 3, by: 1, c: 0, a, mine: 4 }], post: [], won: true, board: null, cards: null, ...more });
  const shown = hand('first', 'raise', { won: false, board: ['As', 'Kd', '8s', '7h', '2d'].map(cardFromString), cards: ['Qh', '2c'].map(cardFromString) });
  const sheet = { is: 'Maniac', watched: 60, folded: { first: 6, over: 2, cold: 7 },
    hands: [shown, ...Array(19).fill(hand('first', 'raise')), ...Array(8).fill(hand('first', 'limp')), ...Array(7).fill(hand('cold', 'raise')), ...Array(10).fill(hand('cold', 'call'))] };
  const ev = evidence(table, sheet), cues = cuesFor(table, sheet, ev, judge(ev.chance, 'Maniac', 'Maniac'));
  assert.ok(ev.chance[TYPES.indexOf('Maniac')] > 1 - 1e-9);
  assert.deepEqual(cues.map(c => c.key), ['plays', 'style', 'cards']);
  assert.match(cues[2].words, /^They raised first in with \{cards\}\. Of the hands a maniac raises first in with, \d+% are that weak; of a (LAG|whale)’s, (under )?\d+%\.$/);
}

// ------------------------------------------------------- the guess is judged --
{
  // the costs are the study's, the right way round: rows the plan, columns who they are
  const doc = read('../docs/player_types.md').split('**8-max 200bb $2/5')[1].split('\n').filter(l => l.startsWith('|'));
  for (const name of TYPES) assert.deepEqual(doc.find(l => l.startsWith(`| ${name} |`)).split('|').slice(2, -1).map(Number), COST[name], `the costs of ${name}`);
  const { ev_bb_per_hand: ev } = JSON.parse(read('../docs/phh_reports/xev_results.json'))['2-5'];
  for (const said of TYPES) for (const is of TYPES) near(costOf(said, is), 100 * (ev[is][is] - ev[said][is]), 0.6, `the plan for ${said} against ${is}`);   // two of the table's are rounded up
  assert.equal(costOf('TAG', 'Nit'), 82);
  assert.equal(costOf('Nit', 'TAG'), 87);
  const five = TYPES.slice(1, 6);
  for (const a of TYPES) for (const b of TYPES) {
    if (a === b) assert.equal(costOf(a, b), 0);
    else if (!five.includes(a) || !five.includes(b)) assert.ok(costOf(a, b) >= COSTLY, `${a} for ${b} is a costly one`);
  }
  const chance = (list) => TYPES.map(t => list[t] || 0);
  let j = judge(chance({ Nit: 0.1, TAG: 0.7, LAG: 0.2 }), 'TAG', 'TAG');
  assert.deepEqual([j.right, j.fair, j.cost, j.counted, j.grade, verdict(j).label, verdict(j).text, costWords(j)], [true, false, 0, 0, 'ok', 'RIGHT', 'This player is a TAG.', '']);
  j = judge(chance({ Nit: 0.02, TAG: 0.7, LAG: 0.28 }), 'Nit', 'TAG');
  assert.deepEqual([j.fair, j.counted, j.grade, verdict(j).label, verdict(j).text], [false, 87, 'bg', 'A COSTLY MISTAKE', 'This player is a TAG, you said a nit.']);
  assert.equal(costWords(j), 'The best plan against a nit gives up 87 bb/100 against this player.');
  j = judge(chance({ Nit: 0.02, TAG: 0.7, LAG: 0.28 }), 'LAG', 'TAG');
  assert.deepEqual([j.fair, j.counted, j.grade, verdict(j).label], [false, 5, 'sm', 'A SMALL MISTAKE']);
  // a type the hands fit as well as the true one is no mistake, whoever they turn out to be
  j = judge(chance({ Nit: 0.45, TAG: 0.5, LAG: 0.05 }), 'Nit', 'TAG');
  assert.deepEqual([j.right, j.fair, j.cost, j.counted, j.grade, verdict(j).label], [false, true, 87, 0, 'ok', 'AS GOOD AS RIGHT']);
  assert.match(verdict(j).text, /These hands fit a nit about as well, so it is no mistake/);
  assert.match(verdict(judge(chance({ Nit: 0.8, TAG: 0.2 }), 'Nit', 'TAG')).text, /fit a nit better/);
  assert.match(verdict(judge(chance({ Nit: 0.8, TAG: 0.2 }), 'TAG', 'TAG')).text, /This player is a TAG\. These hands fit a nit better, so there was luck in it/);
  assert.equal(verdict(judge(chance({ 'Tight-passive': 0.95, Nit: 0.05 }), 'Nit', 'Tight-passive')).text, 'This player is tight-passive, you said a nit.');
  assert.equal(verdict(judge(chance({ 'Tight-passive': 0.05, Nit: 0.95 }), 'Tight-passive', 'Nit')).text, 'This player is a nit, you said a tight-passive player.');
  assert.equal(judge(chance({ Nit: 0.04, TAG: 0.03, LAG: 0.93 }), 'Nit', 'TAG').fair, false, 'as unlikely as the true one is not good enough');
  // no mistake, but the best guess was a third type: that is said
  assert.equal(verdict(judge(chance({ Nit: 0.2, TAG: 0.2, 'Tight-passive': 0.6 }), 'Nit', 'TAG')).text,
    'This player is a TAG, you said a nit. These hands fit a nit about as well, so it is no mistake. They fit a tight-passive player best.');
  assert.doesNotMatch(verdict(judge(chance({ Nit: 0.4, TAG: 0.2, 'Tight-passive': 0.4 }), 'Nit', 'TAG')).text, /best/);
  // the best guess is never a mistake
  for (const { sheet, ev } of dealt[12]) assert.equal(judge(ev.chance, TYPES[ev.chance.indexOf(Math.max(...ev.chance))], sheet.is).counted, 0);
}
for (const name of TYPES) {
  const lines = against(types, name);
  assert.ok(lines.length === 2 || lines.length === 3, name);
  assert.ok(lines.every(x => x.length < 175 && !/NaN|undefined|Infinity/.test(x)), lines.join('\n'));
  lines.forEach(wellSaid);
  // section 3, point 5, by the folds to a flop bet of the study: a station, a folder or neither, with the file's own number
  const text = lines.join(' '), flop = +studied(name)[1], says = `${Math.round(entry(name).postflop.fold_to_bet[0])}% of flop bets`;
  assert.deepEqual([text.includes(`They fold to only ${says}: bet thinner`), text.includes(`They fold to ${says}: c-bet everything`)], [flop < 50, flop > 200 / 3], `${name}: ${text}`);
  assert.equal(/flop bets/.test(text), flop < 50 || flop > 200 / 3, name);
}
assert.match(against(types, 'Nit').join(' '), /Do not pay off their raises.*c-bet everything.*80 to 134 bb\/100/);
assert.match(against(types, 'Tight-passive').join(' '), /Raise their limps\. They limp about as often as they raise, and fold to a raise 5\d%.*gives up only 2 bb\/100 against a tight-passive player/);
assert.match(against(types, 'Maniac').join(' '), /bet thinner for value.*the other types give up 29 to 65 bb\/100 against one, and the plan for a nit 184\..*28 to 64 bb\/100, and 134 against a nit/);
assert.match(against(types, 'Loose-passive fish').join(' '), /gives up 5 bb\/100 at most/);
// and what the advice says beside its numbers is so in the file
{
  const s = name => entry(name).stats, limps = name => s(name).open_limp / s(name).open_raise;
  assert.ok(TYPES.every(t => t === 'TAG' || s(t).fold_to_3bet < s('TAG').fold_to_3bet), 'a TAG folds to a 3-bet more than any other type');
  assert.ok(limps('Tight-passive') > 0.75 && limps('Tight-passive') < 1.33, 'limps about as often as they raise');
  assert.ok(limps('Loose-passive fish') > 1.5 && limps('Loose-passive fish') < 2.5, 'limps about twice as often as they raise');
}

// ---------------------------------------------------------------- the words --
{
  const names = table.names, CO = 4, BTN = 5, say = (pre, post = [], won = false) => handWords({ seat: CO, pre, post, won, board: null, cards: null }, names)
    .map(x => [x.street, x.steps.map(s => s.before + s.does + s.after).join(', ')].filter(Boolean).join(' '));
  assert.deepEqual(say([{ k: 'first', a: 'raise', mine: 3 }], [], true), ['raises first in to 3, everybody folds']);
  assert.deepEqual(say([{ k: 'first', a: 'limp' }, { k: 'limped', to: 5, by: BTN, a: 'fold' }]), ['limps first in, then folds to BTN’s raise to 5']);
  assert.deepEqual(say([{ k: 'over', l: 2, a: 'limp' }, { k: 'limped', to: 7, by: BTN, a: 'raise', mine: 21 }]), ['limps behind 2 limpers, then re-raises to 21 over BTN’s raise to 7']);
  assert.deepEqual(say([{ k: 'over', l: 1, a: 'raise', mine: 5 }, { k: 'faced3', to: 15, by: BTN, a: 'raise', mine: 34 }]), ['raises to 5 over a limper, then 4-bets to 34 over BTN’s re-raise to 15']);
  assert.deepEqual(say([{ k: 'cold', to: 4, by: CO, c: 0, a: 'call' }, { k: 'squeezed', to: 20, by: BTN, a: 'call' }]), ['calls CO’s raise to 4, then calls BTN’s re-raise to 20']);
  assert.deepEqual(say([{ k: 'cold', to: 4, by: CO, c: 1, a: 'raise', mine: 16 }]), ['3-bets to 16 over CO’s raise to 4 and a caller']);
  assert.deepEqual(say([{ k: 'option', l: 1, a: 'check' }], [
    { k: 'lead', st: 0, a: 'check' }, { k: 'facing', st: 0, f: 1, a: 'raise' }, { k: 'cbet', st: 1, a: 'bet', f: 0 }, { k: 'facing', st: 1, again: true, a: 'call' }, { k: 'facing', st: 2, f: 3, a: 'fold' },
  ]), ['checks the big blind after a limper', 'FLOP checks, raises a bet of half the pot', 'TURN bets a third of the pot, is raised and calls', 'RIVER folds to a pot-size bet']);
  assert.deepEqual(say([{ k: 'first', a: 'raise', mine: 4 }], [{ k: 'cbet', st: 0, a: 'bet', f: 1 }, { k: 'facing', st: 0, again: true, a: 'raise' }, { k: 'facing', st: 1, all: true, f: 2, a: 'call' }]).slice(1),
    ['FLOP bets half the pot, is raised and re-raises', 'TURN calls an all-in']);
  assert.deepEqual(say([{ k: 'first', a: 'limp' }], [{ k: 'facing', st: 0, f: 1, a: 'call' }, { k: 'facing', st: 0, again: true, a: 'raise' }, { k: 'facing', st: 1, f: -1, a: 'raise' }, { k: 'facing', st: 2, f: 0, a: 'raise', jam: true }]).slice(1),
    ['FLOP calls half the pot, faces a raise and re-raises', 'TURN raises over a raise', 'RIVER goes all-in over a bet of a third of the pot']);
  assert.deepEqual(say([{ k: 'first', a: 'limp' }], [{ k: 'last', st: 0, f: 3, a: 'bet' }, { k: 'facing', st: 1, f: 3, a: 'raise' }, { k: 'facing', st: 2, f: 3, a: 'call' }]).slice(1),
    ['FLOP bets the pot', 'TURN raises a pot-size bet', 'RIVER calls a pot-size bet']);
  assert.deepEqual(say([{ k: 'first', a: 'limp' }], [{ k: 'facing', st: 0, f: -1, a: 'fold' }, { k: 'lead', st: 1, a: 'bet', f: 3, jam: true }]).slice(1), ['FLOP folds to a raise', 'TURN bets all-in']);
  assert.equal(foldedWords({ first: 9, over: 3, cold: 5 }), '9 first in, 3 behind a limper, 5 to a raise');
  assert.equal(foldedWords({ first: 0, over: 0, cold: 5 }), '5 to a raise');
  for (const { sheet } of dealt[25]) for (const h of sheet.hands) for (const x of handWords(h, names)) {
    const t = x.steps.map(s => s.before + s.does + s.after).join(', ');
    assert.ok(x.steps.length && !/undefined|NaN|null|  /.test(t), t);
    wellSaid(t);
  }
}

// ---------------------------------------------------------------- the round --
{
  const chance = TYPES.map(() => 0.01), at = (list) => { const c = [...chance]; for (const k in list) c[TYPES.indexOf(k)] = list[k]; return c; };
  const round = [judge(at({ TAG: 0.9 }), 'TAG', 'TAG'), judge(at({ TAG: 0.9 }), 'Nit', 'TAG'), judge(at({ Nit: 0.9 }), 'TAG', 'Nit'), judge(at({ LAG: 0.9 }), 'Whale', 'LAG'), judge(at({ LAG: 0.5, Maniac: 0.45 }), 'Maniac', 'LAG')];
  const s = readsSum(round);
  assert.deepEqual([s.done, s.right, s.fair, s.small, s.big], [5, 1, 1, 1, 2]);
  near(s.lost, (87 + 82 + 14) / 5, 1e-9, 'bb/100 on average');
  assert.equal(mixedWords(s), 'You mixed up a nit with a TAG twice and a LAG with a whale.');
  assert.equal(mixedWords(readsSum([])), '');
  assert.equal(readsSum([]).lost, 0);
  // the line it leaves reads right on a page that does not know this kind
  const rec = readsRecord({ id: 'a', at: 'x', watch: 25 }, s), other = roundRecord({ id: 'a', at: 'x', kind: 'mix', title: 'T' }, { done: 1, right: 1, small: 0, big: 0, lost: 0, was: null });
  for (const k in other) assert.ok(k in rec, `the rounds have ${k}`);
  assert.deepEqual([rec.kind, rec.title, rec.hands, rec.right, rec.fair, rec.small, rec.big, rec.was, rec.watch], ['reads', 'Read the player', 5, 1, 1, 1, 2, null, 25]);
  near(rec.lost / rec.hands, s.lost / 100, 1e-3, 'bb a hand');
  // LATELY says the same whole number as the round did, whatever it came to
  for (let done = 1; done <= PLAYERS_A_ROUND; done++) for (let lost = 0; lost <= 184 * done; lost++) {
    const said = wholeCost(lost / done);
    assert.equal(said, !lost ? 0 : lost / done < 0.5 ? '<1' : Math.round(lost / done), `${lost} in ${done} players`);
    assert.equal(recordCost(readsRecord({}, { done, lost: lost / done })), said, `${lost} in ${done} players`);
  }
  assert.ok(WATCH.some(w => w[0] === WATCH_USUAL));
}

// ------------------------------------------------- a round on the page itself --
{
  let click = null, key = null, view = 'pick', html = '', rounds = [];
  const whole = globalThis.document;
  globalThis.document = { addEventListener: (_, f) => { key = f; } };
  const el = { addEventListener: (_, f) => { click = f; } };
  const page = (list) => {
    const reads = initReads({
      el, list, sentence: e => `Went wrong: ${e.message}`, pick: () => { html = reads.boxHtml(); }, draw: () => { html = reads.html(); },
      go: on => { view = on ? 'reads' : 'pick'; html = on ? reads.html() : reads.boxHtml(); }, active: () => view === 'reads', keep: rec => { rounds = [...rounds.filter(r => r.id !== rec.id), rec]; },
    });
    return reads;
  };
  const press = (rd, v) => click({ target: { closest: () => ({ dataset: { rd, v } }) } });
  const type = k => { let took = false; key({ key: k, target: {}, preventDefault: () => { took = true; } }); return took; };

  // no file, a file without the types, a server that does not answer: said in the box, and nothing to press
  for (const [list, says] of [[async () => [], /not there/], [async () => LIST.filter(a => a.name !== 'Data · TAG'), /no TAG/], [async () => { throw new Error('no answer'); }, /Went wrong: no answer/]]) {
    const reads = page(list);
    assert.match(reads.boxHtml(), /Reading the player types/);
    await reads.load();
    assert.match(html, says);
    assert.ok(!html.includes('data-rd="start"'));
    press('start');
    assert.equal(view, 'pick', 'nothing is dealt without the types');
  }
  const reads = page(async () => LIST);
  await reads.load();
  assert.match(html, /25 hands, about an hour/);
  // the tip says how often the best guess is right: as it was above
  const told = /right (\d+)% of the time after 12 hands, (\d+)% after 25 and (\d+)% after 60\./.exec(html);
  [12, 25, 60].forEach((n, i) => near(share[n], told[i + 1] / 100, 0.05, `the tip, after ${n} hands`));
  press('watch', '12');
  assert.match(html, /12 hands, about half an hour/);
  press('start');
  assert.equal(view, 'reads');
  assert.match(html, /Player 1 of 10 · 12 hands watched/);
  assert.match(html, /Who is this\?/);
  assert.ok(!html.includes('the answer<'), 'who it is comes after the guess');
  for (const t of TYPES) assert.ok(html.includes(SAY[t].is), 'each button says what the type is');
  assert.equal(type(' '), false, 'space does nothing before an answer');
  for (let i = 1; i <= PLAYERS_A_ROUND; i++) {
    assert.ok(reads.whole());
    if (i % 2) type(String(1 + (i % 7))); else press('guess', String(i % 7));
    assert.match(html, /RIGHT|MISTAKE/);
    assert.match(html, /HOW LIKELY EACH TYPE IS[\s\S]*AGAINST/);
    assert.ok(!/undefined|NaN|\{cards\}/.test(html), html);
    assert.equal(rounds.length, 1, 'one round, kept after every answer');
    assert.equal(rounds[0].hands, i);
    assert.match(html, i < PLAYERS_A_ROUND ? /NEXT PLAYER/ : /HOW IT WENT/);
    assert.equal(type(' '), true);
  }
  assert.ok(!reads.whole());
  assert.match(html, /You read <b>\d+ of 10<\/b> players right|all 10/);
  assert.match(html, /MORE PLAYERS/);
  press('look', '3');
  assert.match(html, /Player 4 of 10[\s\S]*BACK TO THE LIST/);
  press('on');
  assert.match(html, /MORE PLAYERS/);
  press('start');
  press('guess', '0'); press('stop');
  assert.match(html, /1 player · 12 hands watched/);
  assert.equal(rounds.length, 2);
  press('leave');
  assert.equal(view, 'pick');
  press('start'); press('stop');
  assert.equal(view, 'pick', 'a round without an answer leaves nothing');
  assert.equal(rounds.length, 2);

  // Every text the page can show, with its tips and labels, for a few hundred players
  // of all types, guessed right and wrong; the full stop stays with the shown cards.
  const words = () => [html.replace(/<[^>]*>/g, ' '), ...[...html.matchAll(/ (?:data-tip|aria-label)="([^"]*)"/g)].map(m => m[1])].join(' | ');
  const random = Math.random, seen = new Set(), said = new Set();
  let players = 0, stops = 0;
  const next = (...to) => { press(...to); wellSaid(words()); };
  Math.random = seeded(72);
  try {
    for (const [watch, times] of [['12', 14], ['25', 12], ['60', 4]]) {
      next('watch', watch);
      for (let r = 0; r < times; r++) {
        next('start');
        for (let i = 0; i < PLAYERS_A_ROUND; i++) {
          next('guess', String((i + r) % 7));
          const [, is, wrong] = /<p class="w">This player is ([^.,]+)(, you said)?/.exec(html);
          seen.add(is + (wrong ? ', guessed wrong' : ', guessed right')); players++;
          assert.equal((html.match(/>the answer</g) || []).length, 1);
          for (const [, x] of html.matchAll(/<span class="n">([^<]+)<\/span><span class="m">/g)) said.add(x);
          assert.match(words().replace(/\s+/g, ' '), /MISTAKE<\/span>/.test(html) ? /WHAT DOES NOT FIT A [A-Z]/ : /WHAT GAVE IT AWAY|WHAT THE HANDS SAY/);
          stops += (html.match(/<\/span>\.<\/span> Of the hands/g) || []).length;
          assert.ok(!/<\/span><\/span>\s*\./.test(html), 'no full stop on its own');
          next('on');
        }
        assert.doesNotMatch(html, /\b(0|100)% likely|guess 0%/);
        next('look', '2'); next('on'); next('leave');
      }
    }
  } finally { Math.random = random; }
  assert.equal(seen.size, 14, [...seen].join('; '));
  assert.ok(stops > 50, `${stops}`);
  // a type at 0% could not be the answer, and now and then it is
  assert.ok(said.has('&lt;1%') && said.has('&gt;99%') && said.size > 20 && !said.has('0%') && !said.has('100%'), [...said].join(' '));
  // and the words that hardly ever come up: the source without its comments
  for (const file of ['reads_deck.js', 'reads.js']) {
    const source = read(`../web/js/${file}`);
    wellSaid(source.replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, ''));
    assert.doesNotMatch(source, GENDER, 'nor in the comments');
  }
  console.log(`words: every text of ${players} players read, nobody has a gender`);
  globalThis.document = whole;
}

// ---------------------------- the start page of PRACTICE, with nothing solved --
{
  const played = { id: 'h', at: '2026-12-20T12:00:00Z', kind: 'solve', title: 'BTN vs BB', board: [], who: '', hands: 4, right: 3, small: 1, big: 0, lost: 2, was: null };
  let list = null, asked = 0, rounds = [played];
  const routes = {
    '/api/version': () => ({ version: '1', server_level: 52 }), '/api/status': () => ({ state: 'idle' }), '/api/hands': () => ({ sessions: [] }),
    '/api/practice': b => { if (b) rounds = [...rounds.filter(r => r.id !== b.round.id), b.round]; return { rounds }; },
    '/api/preflop/archetypes': () => { asked++; return list; },
  };
  globalThis.fetch = async (url, { body } = {}) => { const got = routes[url]?.(body && JSON.parse(body)); return got ? reply(200, got) : reply(500, { error: 'the list cannot be read' }); };
  const { initPractice } = await import('../web/js/practice.js'), { api } = await import('../web/js/api.js');
  const view = new El('div'), el = new El('div');
  view.className = 'view active';
  view.append(el); document.body.append(view);
  const app = initPractice({ el, toast() {}, openInMyHands() {}, openLine() {}, goTab() {} });
  const button = rd => el.querySelector(`[data-rd="${rd}"]`), key = k => document.fire('keydown', { key: k });
  const box = () => words(el.querySelectorAll('.pr-box').at(-1)), sheet = () => words(el.querySelector('.rd-sheet'));

  // the list cannot be read: the box says so, and the tab asks again when it is opened again
  await app.show();
  await until('the box says what went wrong', () => box().includes('the list cannot be read'));
  assert.match(box(), /^Read the player /);
  assert.ok(!button('start'));
  list = LIST;
  app.hide();
  await app.show();
  await until('the types are there', () => button('start'));
  assert.equal(asked, 2);
  assert.equal((await api.pfArchetypes()).length, LIST.length);
  assert.equal(asked, 2, 'the Preflop Lab and Practice load the list once');

  // a look at another tab: the same stranger is still there, and a key pressed meanwhile was no answer
  await button('start').click();
  const stranger = sheet();
  assert.match(words(el), /Player 1 of 10/);
  app.hide(); view.className = 'view';
  await key('3');
  view.className = 'view active'; await app.show();
  assert.equal(sheet(), stranger);
  assert.ok(el.querySelector('.rd-ask') && !el.querySelector('.rd-say'), 'not answered yet');

  // three players with the keys, and what the round leaves in LATELY
  for (const k of ['1', '7', '4']) { await key(k); assert.ok(el.querySelector('.rd-say')); await key(' '); }
  await button('stop').click();
  const cost = /Cost per player (\S+) bb\/100/.exec(words(el))[1];
  assert.notEqual(cost, '0', 'a nit, a maniac and a fish cannot all be right here');
  await button('leave').click();
  await until('the round is in the list', () => el.querySelectorAll('.pr-list tbody tr').length === 2);
  const [mine, hands] = el.querySelectorAll('.pr-list tbody tr').map(tr => tr.querySelectorAll('td').map(words)), kept = rounds.at(-1);
  assert.deepEqual([kept.kind, kept.hands], ['reads', 3]);
  assert.deepEqual(mine.slice(1), ['Read the player 60 hands watched', '3 players', `${kept.right} right${kept.fair ? `, ${kept.fair} as good` : ''}`, `${cost} bb/100`, '']);
  assert.deepEqual(hands.slice(1), ['BTN vs BB', '4', '3', '0.50', ''], 'a round of hands reads as before');
}

console.log('reads: ok');
