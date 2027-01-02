// My Hands, the checker (web/js/hand_check.js): a hand walked down a game,
// its flop turned into a job, and what the mistakes add up to.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { readHistory } from '../web/js/hand_history.js';
import {
  classIndex, className, gameFit, gameNotes, walkPreflop, atTheFlop, flopJob, lossOf,
  handScore, sessionSummary, mistakeKind, bestAction, bbText, counted, inTheMix, mixOf, ADDED_WEIGHT, NOISE_BB,
  browseMenus, browsePath, roomFor, BROWSE_MENUS, CPU_ROOM,
} from '../web/js/hand_check.js';

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);

// ----- hand classes, in the solver's order (crates/solver/src/preflop/equity.rs) -----
assert.equal(classIndex(['2c', '2d']), 0);
assert.equal(classIndex(['Ah', 'As']), 12 * 14);
assert.equal(classIndex(['As', 'Ks']), 12 * 13 + 11);
assert.equal(classIndex(['Kd', 'As']), 11 * 13 + 12);
assert.equal(className(['Qd', 'As']), 'AQo');
assert.equal(className(['9s', 'Ts']), 'T9s');
assert.equal(className(['7h', '7c']), '77');

assert.equal(lossOf([1, 3, 9], [0.5, 0.48, 0.02], 0, 0.05), 2);
assert.equal(lossOf([1, 3, 9], [0.5, 0.48, 0.02], 2, 0.05), 0);
assert.equal(lossOf([null, 3], [0.5, 0.5], 0, 0.05), null);
// fold is always solved even when freqs[fold] < played
{
  const facing = [{ kind: 'fold' }, { kind: 'call' }, { kind: 'raise' }];
  assert.equal(lossOf([0, -2.5, -3], [0.02, 0.8, 0.18], 1, 0.05, facing), 2.5);
  assert.equal(lossOf([0, -2.5, -3], [0.02, 0.8, 0.18], 0, 0.05, facing), 0);
  assert.equal(bestAction({ chosen: 1, evs: [0, -2.5, -3], freqs: [0.02, 0.8, 0.18], actions: facing }, 0.05), 0);
  assert.equal(bestAction({ chosen: 0, evs: [1, 3, 9], freqs: [0.5, 0.48, 0.02], actions: [{ kind: 'check' }, { kind: 'bet' }, { kind: 'bet' }] }, 0.05), 1);
}

// ----- a tiny game tree to walk: a six-seat game where a seat folds, calls or raises -----
// A node is found by its path; every seat has fold / call / raise to 2.5 first in,
// and fold / call / 3-bet to 8 against a raise. Frequencies are set per test.
const POS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
function fakeGame({ rare = {}, noLimp = false } = {}) {
  const calls = [];
  const state = path => {
    // replay: who has folded, the bet to match, who acts next
    const live = POS.map(() => true), put = [0, 0, 0, 0, 0.5, 1];
    let high = 1, raises = 0, actor = 0, last = 5, acted = 0, closed = false;
    const menu = () => {
      const facing = high > put[actor];
      const m = [];
      if (facing) m.push({ kind: 'fold', to: 0, label: 'Fold' });
      if (!facing) m.push({ kind: 'check', to: 0, label: 'Check' });
      else if (!(noLimp && raises === 0)) m.push({ kind: 'call', to: high, label: 'Call' });
      if (raises === 0) m.push({ kind: 'raise', to: 2.5, label: 'Raise 2.5' });
      else if (raises === 1) m.push({ kind: 'raise', to: 8, label: '3-bet 8' });
      else if (raises === 2) m.push({ kind: 'jam', to: 100, label: 'All-in' });
      return m;
    };
    for (const a of path) {
      const act = menu()[a];
      if (act.kind === 'fold') live[actor] = false;
      else if (act.kind === 'call') put[actor] = high;
      else if (act.kind === 'raise' || act.kind === 'jam') { put[actor] = act.to; high = act.to; raises++; last = actor; acted = 0; }
      acted++;
      const alive = live.filter(Boolean).length;
      if (alive === 1) { closed = 'fold_win'; break; }
      // next live seat; the round ends when it comes back to the last raiser (or past the big blind)
      let next = actor;
      do { next = (next + 1) % 6; } while (!live[next]);
      const roundOver = raises === 0 ? actor === 5 : next === last;
      if (roundOver) { closed = 'pot_share'; break; }
      actor = next;
    }
    return { live, put, actor, closed, menu };
  };
  return {
    calls,
    config: { positions: POS, stack: 100, ante: 0 },
    io: {
      node: async path => {
        calls.push(['node', path.join(',')]);
        const s = state(path);
        if (s.closed) {
          const n = s.live.filter(Boolean).length;
          return {
            kind: s.closed, live: s.live, exportable: s.closed === 'pot_share' && n === 2, exportable3: s.closed === 'pot_share' && n === 3,
            reaches_all: s.live.map(l => (l ? Array(169).fill(0.4) : [])), actions: [],
          };
        }
        const actions = s.menu().map(a => ({ ...a, freq: rare[`${path.join(',')}:${a.kind}`] ?? 1 / s.menu().length }));
        const na = actions.length;
        return {
          kind: 'action', actor: s.actor, actor_pos: POS[s.actor], pot: s.put.reduce((a, b) => a + b, 0), branch_probability: 0.01,
          actions, strategy: Array.from({ length: na * 169 }, (_, i) => actions[Math.floor(i / 169)].freq),
        };
      },
      // every action is worth its index in bb more than the one before
      evs: async path => {
        calls.push(['evs', path.join(',')]);
        const na = state(path).menu().length;
        return { evs: Array.from({ length: na * 169 }, (_, i) => Math.floor(i / 169)) };
      },
    },
  };
}

const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
const [river, turn, fold, limped, tourney] = hands;

// ----- hand 1: the big blind calls the button's raise -----
{
  const game = fakeGame();
  assert.deepEqual(gameFit(river, game.config), { ok: true, offset: 0 });
  const pre = await walkPreflop(river, game.config, game.io);
  assert.equal(pre.cut, null);
  // folds are action 0, the raise is action 2 first in; the caller's call is action 1
  assert.deepEqual(pre.path, [0, 0, 0, 2, 0, 1]);
  assert.equal(pre.decisions.length, 1);
  const d = pre.decisions[0];
  assert.equal(d.street, 'pre');
  assert.equal(d.pos, 'BB');
  assert.deepEqual(d.actions.map(a => a.kind), ['fold', 'call', 'raise']);
  assert.equal(d.chosen, 1);
  assert.deepEqual(d.evs, [0, 1, 2]);
  assert.equal(d.loss, 1);            // the 3-bet is worth 1 bb more than the call here
  assert.deepEqual(d.path, [0, 0, 0, 2, 0]);
  assert.deepEqual(pre.end, { kind: 'pot_share', live: [false, false, false, true, false, true], two: true, three: false, held: [0, 0, 0, 0.4, 0, 0.4] });
  // only the user's own decision is priced
  assert.equal(game.calls.filter(c => c[0] === 'evs').length, 1);

  // the flop: pot and stacks as they really were
  const flop = atTheFlop(river);
  near(flop.pot, 5.5);
  assert.deepEqual(flop.players, [3, 5]);
  near(flop.behind[5], 101.5);
  near(flop.behind[3], 247.5);
  const exp = { range_oop: 'AA,AQo', range_ip: 'KK', rake_pct: 5, rake_cap: 3, oop_pos: 'BB', ip_pos: 'BTN' };
  const job = flopJob(river, exp, { held: pre.end.held, offset: 0 });
  assert.equal(job.id, '9001');
  assert.equal(job.hero, 0);                       // the big blind acts first after the flop
  assert.equal(job.combo, 'AsQd');
  assert.equal(job.added, false);
  assert.equal(job.spot.board, 'Qh8s4d');
  assert.equal(job.spot.starting_pot, 5.5);
  assert.equal(job.spot.effective_stack, 101.5);
  assert.deepEqual(job.spot.positions, ['BB', 'BTN']);
  assert.equal(job.spot.range_oop, 'AA,AQo');
  assert.equal(job.spot.rake_pct, 5);
  // the button's real bets are on its menu: 1.8 into 5.5 (33%), 6.8 into 9.1 (75%), 17 into 22.7 (75%)
  assert.equal(job.spot.ip[0].bet, '33 75');
  assert.equal(job.spot.ip[1].bet, '75');
  assert.equal(job.spot.ip[2].bet, '75');
  assert.equal(job.spot.allin_threshold, 67);
  assert.deepEqual(job.steps.slice(0, 4), [
    { kind: 'action', who: 0, action: 'check' }, { kind: 'action', who: 1, action: 'bet', to: 1.8 },
    { kind: 'action', who: 0, action: 'call' }, { kind: 'card', card: '2c' },
  ]);
  // the steps end with the user's last decision
  assert.deepEqual(job.steps.at(-1), { kind: 'action', who: 0, action: 'fold' });
  assert.equal(job.steps.filter(s => s.kind === 'card').length, 2);

  // the money of a side game goes along, and so does the prize for 7-2
  for (const extra of [{ side_gains: [[2.5, -0.5], [-0.25, 1.5]] }, { seven_deuce: { gain: 25, pay: 5, suited: false } }]) {
    const more = flopJob(river, { ...exp, ...extra }, { held: pre.end.held });
    assert.deepEqual(more, { ...job, spot: { ...job.spot, ...extra } });
  }

  // cards the range does not hold are added at a small weight
  const out = flopJob(river, exp, { held: [0, 0, 0, 0.4, 0, 0.001], offset: 0 });
  assert.equal(out.added, true);
  assert.equal(out.spot.range_oop, `AA,AQo,AsQd:${ADDED_WEIGHT}`);
  assert.equal(out.spot.range_ip, 'KK');
}

// ----- hand 2: odd sizes go on the menus -----
{
  const game = fakeGame();
  const pre = await walkPreflop(turn, game.config, game.io);
  assert.equal(pre.cut, null);
  assert.equal(pre.decisions[0].pos, 'SB');
  const exp = { range_oop: 'KJo', range_ip: 'QQ', rake_pct: 0, rake_cap: 0 };
  const job = flopJob(turn, exp, { held: pre.end.held });
  assert.equal(job.hero, 0);
  // pot 6 (2.5 + 2.5 + the big blind's 1): the user leads the turn for 4, two thirds
  near(atTheFlop(turn).pot, 6);
  assert.equal(job.spot.oop[1].bet, '67');
  // raised to 13 over 4: 3.25 times
  assert.equal(job.spot.ip[1].raise, '3.25x');
  assert.equal(job.spot.ip[0].raise, '60');
  // the all-in on the river: 60 into 32 goes on the menu as its share of the pot
  assert.equal(job.spot.ip[2].bet, '188');
  assert.deepEqual(job.steps.at(-1), { kind: 'action', who: 0, action: 'fold' });

  // OPEN IN BROWSE: the same real sizes, with the common ones kept beside them
  const menus = browseMenus(turn);
  assert.equal(menus.length, BROWSE_MENUS.length);
  const wide = menus[0];
  assert.equal(wide.allin_threshold, job.spot.allin_threshold);
  // 67 is the same bet as 75 (it takes its place); 188 is no menu size (it is added)
  assert.equal(wide.oop[1].bet, '33 67 125');
  assert.equal(wide.ip[2].bet, '33 75 125 188');
  // the real raise beside the menu's own, and leads into the player who bet last
  assert.equal(wide.ip[1].raise, '60 3.25x');
  assert.equal(wide.ip[0].raise, '60');
  assert.deepEqual(wide.oop.map(s => s.donk), ['', '33', '33']);
  assert.deepEqual(wide.ip.map(s => s.donk), ['', '', '']);
  // each menu down the ladder is smaller and still holds the real sizes
  const narrow = menus.at(-1);
  assert.equal(narrow.oop[0].bet, '33 75');
  assert.equal(narrow.oop[1].bet, '67');
  assert.equal(narrow.ip[2].bet, '75 188');
  assert.equal(narrow.ip[1].raise, '60 3.25x');
  assert.deepEqual(narrow.oop.map(s => s.donk), ['', '', '']);
  for (const m of menus) {
    assert.ok(m.oop[1].bet.split(' ').includes('67'));
    assert.ok(m.ip[2].bet.split(' ').includes('188'));
  }
  // a hand without a two-player flop has none
  assert.deepEqual(browseMenus(fold), []);
}

// ----- OPEN IN BROWSE: is there room, and where the hand is in the new tree -----
{
  assert.equal(roomFor(null), false);
  assert.equal(roomFor({ gpu_available: true, vram_mb: 23000, gpu_cap_mb: 30000, action_nodes: 5e6 }), true);
  assert.equal(roomFor({ gpu_available: true, vram_mb: 41000, gpu_cap_mb: 30000, action_nodes: 10 }), false);
  // no card in use: by the number of decision points
  assert.equal(roomFor({ gpu_available: false, vram_mb: 41000, gpu_cap_mb: 20000, action_nodes: CPU_ROOM }), true);
  assert.equal(roomFor({ gpu_available: false, vram_mb: 100, gpu_cap_mb: 20000, action_nodes: CPU_ROOM + 1 }), false);
  assert.equal(roomFor({ action_nodes: 1000 }), true); // an older server says nothing of a card

  // a tiny tree: check or bet 2 / 5 / 8, a bet can be folded, called or raised to 15
  const key = p => p.map(s => (s.type === 'card' ? s.card : s.index)).join('.');
  const bets = [{ kind: 'check', amount: 0 }, { kind: 'bet', amount: 2 }, { kind: 'bet', amount: 5 }, { kind: 'bet', amount: 8 }];
  const facing = [{ kind: 'fold', amount: 0 }, { kind: 'call', amount: 5 }, { kind: 'raise', amount: 15 }];
  const tree = {
    '': { player: 0, actions: bets },
    0: { player: 1, actions: bets },
    '0.2': { player: 0, actions: facing },
    '0.2.1': { player: null, available_cards: ['2c', '3d'] },
    '0.2.1.2c': { player: 0, actions: bets },
  };
  const asked = [];
  const node = async p => { asked.push(key(p)); const v = tree[key(p)]; if (!v) throw new Error('no node'); return v; };
  const steps = [
    { kind: 'action', who: 0, action: 'check' }, { kind: 'action', who: 1, action: 'bet', to: 4.6 },
    { kind: 'action', who: 0, action: 'call' }, { kind: 'card', card: '2c' },
  ];
  // a bet takes the nearest size of the tree that is built now
  assert.deepEqual(await browsePath(steps, node), [
    { type: 'action', index: 0 }, { type: 'action', index: 2 }, { type: 'action', index: 1 }, { type: 'card', card: '2c' },
  ]);
  // the walk stops where the tree does not go on: a card it cannot deal, a seat out of turn, a missing node
  assert.equal((await browsePath([...steps.slice(0, 3), { kind: 'card', card: '9h' }], node)).length, 3);
  assert.equal((await browsePath([{ kind: 'action', who: 1, action: 'check' }], node)).length, 0);
  assert.equal((await browsePath([{ kind: 'action', who: 0, action: 'call' }], node)).length, 0);
  assert.equal((await browsePath([...steps, { kind: 'action', who: 0, action: 'bet', to: 9 }, { kind: 'action', who: 1, action: 'fold' }], node)).length, 5);
  assert.deepEqual(await browsePath([], node), []);
}

// ----- hand 3: five players in a six-seat game, the first seat is folded for them -----
{
  const game = fakeGame();
  assert.deepEqual(gameFit(fold, game.config), { ok: true, offset: 1 });
  const pre = await walkPreflop(fold, game.config, game.io);
  assert.equal(pre.cut, null);
  assert.deepEqual(pre.path.slice(0, 4), [0, 0, 0, 0]);
  assert.equal(pre.decisions.length, 1);
  assert.equal(pre.decisions[0].pos, 'BTN');
  assert.equal(pre.decisions[0].loss, 2);        // folded where the raise is worth 2 more
  // the check ends at the user's fold: what the others did after it is not walked
  assert.equal(pre.end.kind, 'folded');
  assert.deepEqual(pre.path, [0, 0, 0, 0]);
  assert.deepEqual(flopJob(fold, {}, {}), { skip: 'no flop' });
  // a game with too few seats cannot hold the hand
  assert.equal(gameFit(river, { positions: ['BTN', 'SB', 'BB'] }).ok, false);
  assert.equal(gameFit(river, null).why, 'no game is open in the Preflop Lab');
  // an ante or a small blind far from the game's is another game; a small gap is only a note
  const six = { positions: ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], posts: [0, 0, 0, 0, 0.5, 1], ante: 0 };
  assert.equal(gameFit(river, six).ok, true);
  assert.equal(gameFit({ ...river, ante: 0.16 }, six).ok, true);
  assert.equal(gameFit({ ...river, ante: 1 }, six).why, 'played with an ante of 1 bb, the game has none');
  assert.equal(gameFit(river, { ...six, ante: 1 }).why, 'played with no ante, the game has 1 bb');
  assert.equal(gameFit({ ...river, posts: [0, 0, 0, 0, 0.4, 1] }, six).ok, true);
  assert.equal(gameFit({ ...river, posts: [0, 0, 0, 0, 1, 1] }, six).why, 'the small blind was 1 bb, the game’s is 0.5 bb');
  // a big blind ante is everybody's money in the pot: each player's share of it
  // is what the hand's ante is held against, however many sat at the table
  const bba = { ...six, bb_ante: 1 };
  assert.equal(gameFit({ ...river, ante: 0.1667 }, bba).ok, true);
  assert.deepEqual(gameNotes({ ...river, ante: 0.1667 }, { ...bba, stack: 100 }), []);
  assert.equal(gameFit({ ...river, n: 2, posts: [0.5, 1], ante: 0.5 }, bba).ok, true);
  assert.equal(gameFit({ ...river, n: 2, posts: [0.5, 1] }, bba).why, 'played with no ante, the game has a big blind ante of 1 bb');
  assert.equal(gameFit({ ...river, ante: 1 }, bba).why, 'played with an ante of 1 bb from each player, the game has a big blind ante of 1 bb');
  assert.deepEqual(gameNotes(river, { ...bba, stack: 100 }), ['played without an ante, the game has a big blind ante of 1 bb']);
  // heads-up, the small blind is the first seat
  assert.equal(gameFit({ ...river, n: 2, posts: [0.5, 1] }, six).ok, true);
}

// ----- hand 4: a limped pot -----
{
  // in a game solved without limps the first limp is where the check stops
  const none = fakeGame({ noLimp: true });
  const cut = (await walkPreflop(limped, none.config, none.io)).cut;
  assert.equal(cut.who, 'other');
  assert.match(cut.why, /limp/);
  // with limps, five players see the flop: checked before the flop only
  const game = fakeGame();
  const pre = await walkPreflop(limped, game.config, game.io);
  assert.equal(pre.cut, null);
  assert.equal(pre.end.two, false);
  assert.deepEqual(flopJob(limped, {}, {}), { skip: '5 players saw the flop' });
  // a limp the solve all but never makes: nothing behind it is solved
  const rare = fakeGame({ rare: { '0:call': 0.0001 } });
  const off = await walkPreflop(limped, rare.config, rare.io);
  assert.equal(off.cut.who, 'other');
  assert.equal(off.cut.pos, 'HJ');
  assert.equal(off.decisions.length, 0);
}

// ----- the user's own play the solve never makes: priced roughly, then the check stops -----
{
  const game = fakeGame({ rare: { '0,0,0,2,0:call': 0 } });
  const pre = await walkPreflop(river, game.config, game.io);
  assert.equal(pre.decisions.length, 1);
  assert.equal(pre.decisions[0].rough, true);
  assert.equal(pre.cut.who, 'you');
  assert.equal(pre.end, null);
  const row = handScore(river, pre, null, null);
  assert.equal(row.tag, 'off the solve');
  assert.equal(row.lost, 1);
}

// ----- folding in a <RARE_STEP range-fold spot is exact, not rough, and still eligible as best -----
{
  // Hero folds on BTN (path 0,0,0) when the range folds 0% of the time: not rough
  const rareFold = fakeGame({ rare: { '0,0,0:fold': 0 } });
  const preFold = await walkPreflop(fold, rareFold.config, rareFold.io);
  assert.equal(preFold.cut, null);
  assert.equal(preFold.end.kind, 'folded');
  assert.equal(preFold.decisions.length, 1);
  assert.equal(preFold.decisions[0].rough, false);
  // Hero calls in BB (path 0,0,0,2,0) where range folds 0%, and fold is best (0 vs -2 vs -3)
  const rareBbFold = fakeGame({ rare: { '0,0,0,2,0:fold': 0 } });
  const io = {
    node: rareBbFold.io.node,
    evs: async () => ({ evs: [...Array(169).fill(0), ...Array(169).fill(-2), ...Array(169).fill(-3)] }),
  };
  const preCall = await walkPreflop(river, rareBbFold.config, io);
  assert.equal(preCall.cut, null);
  assert.equal(preCall.decisions[0].loss, 2);
}

// ----- a tournament hand is checked when its stacks are near the game's -----
{
  const game = fakeGame();
  // 30 bb in a 100 bb game: listed, with the reason
  const pre = await walkPreflop(tourney, game.config, game.io);
  assert.deepEqual(pre.cut, { street: 'pre', who: 'game', why: 'you had 30 bb, the game has 100 bb' });
  const row = handScore(tourney, pre, null, null);
  assert.equal(row.tag, 'not checked');
  assert.equal(row.lost, 0);
  // the same hand at a cash table is checked with a note, as ever
  const { tour, ...cash } = tourney;
  assert.equal(gameFit(cash, game.config).ok, true);

  const file = readFileSync(new URL('./fixtures/hands_tournament.txt', import.meta.url), 'utf8');
  const [full, gg, ko] = readHistory(file).hands;
  const six = { positions: ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], posts: [0, 0, 0, 0, 0.5, 1], ante: 0.12, stack: 20, rake_pct: 0 };
  assert.deepEqual(gameFit(full, six), { ok: true, offset: 0 });
  // a quarter off is the limit, either way (21 bb after the ante)
  assert.equal(gameFit(full, { ...six, stack: 17 }).ok, true);
  assert.equal(gameFit(full, { ...six, stack: 28 }).ok, true);
  assert.equal(gameFit(full, { ...six, stack: 16 }).why, 'you had 21 bb, the game has 16 bb');
  assert.equal(gameFit(full, { ...six, stack: 40 }).why, 'you had 21 bb, the game has 40 bb');
  // the small blind's 8 bb do not count: they folded. In the pot they do
  const jam = { ...full, pre: full.pre.map(s => (s.p === 4 ? { p: 4, a: 'raise', to: 8, allin: true } : s)) };
  assert.equal(gameFit(jam, six).why, 'SB had 8 bb, the game has 20 bb');
  assert.equal(gameFit(jam, { ...six, stacks: [20, 20, 20, 20, 8, 20] }).ok, true);
  // a big stack plays for no more than the biggest other one has
  const big = { ...full, seats: full.seats.map((s, i) => (i === full.hero ? { ...s, stack: 90 } : s)) };
  assert.equal(gameFit(big, six).ok, true);
  assert.equal(gameFit(big, { ...six, stack: 60 }).why, 'the others had at most 25 bb, the game has 60 bb');
  // four players in the six-seat game; a cash game with rake
  assert.deepEqual(gameFit(gg, { ...six, stack: 12 }), { ok: true, offset: 2 });
  assert.equal(gameFit(full, { ...six, rake_pct: 0.05 }).why, 'a tournament hand, the game takes rake');
  assert.equal(gameFit(full, { ...six, side_game: { kind: 'seven_deuce', amount: 1 } }).why, 'a tournament hand, the game has a side game');
  // the note on another depth is a cash hand's: here every seat was compared
  assert.deepEqual(gameNotes(full, { stack: 60, ante: 0.12, payouts: true }), []);
  // checked for chips when the game has no payouts
  assert.deepEqual(gameNotes(full, { stack: 20, ante: 0.12, payouts: true }), []);
  assert.match(gameNotes(full, { stack: 20, ante: 0.12, payouts: false })[0], /checked for chips/);
  assert.deepEqual(gameNotes(full, { stack: 20, ante: 0.12 }), []);   // checked before the page kept it

  // with payouts every stack at the table counts: 10 / 100 / 12 bb hold the
  // same chips as 10 / 56 / 56 and play for the same 10 bb, but for other prizes
  const three = { positions: ['BTN', 'SB', 'BB'], posts: [0, 0.5, 1], ante: 0, stack: 56, stacks: [10, 56, 56], rake_pct: 0 };
  const top2 = { ...three, icm: { payouts: [100, 60, 0] } };
  const short = (stacks, pre = []) => ({
    tour: '1', n: 3, hero: 0, ante: 0, posts: [0, 0.5, 1], seats: stacks.map((stack, i) => ({ pos: three.positions[i], stack })),
    pre: [{ p: 0, a: 'raise', to: 10, allin: true }, ...pre],
  });
  const why = 'with these stacks an all-in against SB has to win 69% of the time, in the game 54%';
  assert.deepEqual(gameFit(short([10, 100, 12]), top2), { ok: false, why });
  assert.equal(gameFit(short([10, 100, 12], [{ p: 1, a: 'call', to: 10 }]), top2).why, why);
  assert.equal(gameFit(short([10, 100, 12]), three).ok, true);            // for chips it is the same hand
  assert.equal(gameFit(short([10, 56, 56]), top2).ok, true);
  assert.equal(gameFit(short([11, 60, 51]), top2).ok, true);
  // far from the money the same stacks ask for the same
  const early = { ...three, icm: { payouts: [...Array(60).keys()].map(k => 100 / (k + 1)), field_groups: [{ stack: 40, count: 400 }] } };
  assert.equal(gameFit(short([10, 100, 12]), early).ok, true);
  // one odd stack behind among five does not decide; in the pot it does
  const seats5 = { ...six, ante: 0, icm: { payouts: [20, 20, 20, 20, 20] } };   // six left, five seats to win
  const table = (stacks, pre) => ({ tour: '1', n: 6, hero: 0, ante: 0, posts: six.posts, seats: stacks.map((stack, i) => ({ pos: six.positions[i], stack })), pre });
  const open = { p: 0, a: 'raise', to: 2.2 };
  assert.equal(gameFit(table([20, 20, 20, 16, 20, 20], [open]), seats5).ok, true);
  assert.equal(gameFit(table([20, 20, 20, 16, 20, 20], [open, { p: 3, a: 'raise', to: 16, allin: true }]), seats5).why,
    'with these stacks an all-in against BTN has to win 77% of the time, in the game 83%');
  // seats the hand did not have keep the game's stack
  assert.equal(gameFit({ ...short([20, 20, 20]), pre: [open] }, seats5).ok, true);

  // the flop's prizes are worked out from the hand's own stacks
  const icm = { payouts: [50, 30, 20], behind: [17.8, 17.8], others: [20, 20, 20, 19.5, 33], field_groups: [{ stack: 25, count: 40 }] };
  const exp = { range_oop: 'AA', range_ip: 'KK', rake_pct: 0, rake_cap: 0, icm };
  const config = { ...six, icm: { payouts: icm.payouts, field: [33], field_groups: icm.field_groups } };
  const spot = flopJob(full, exp, { game: config }).spot;
  assert.equal(spot.effective_stack, 18.8);
  assert.deepEqual(spot.icm.behind, [20.3, 18.8]);
  assert.deepEqual(spot.icm.others, [20, 25, 19, 7.5, 33]);
  assert.deepEqual(spot.icm.payouts, icm.payouts);
  assert.deepEqual(spot.icm.field_groups, icm.field_groups);
  assert.deepEqual(icm.behind, [17.8, 17.8]);                         // the export is left as it was
  // neither stack may be under the one the flop is played with
  assert.ok(Math.min(...spot.icm.behind) >= spot.effective_stack);
  // also when they do not come out even: the shorter one has exactly that
  const odd = flopJob({ ...full, seats: full.seats.map(s => ({ ...s, stack: s.stack + 0.0123 })) }, exp, { game: config }).spot;
  assert.equal(odd.effective_stack, 18.8123);
  assert.deepEqual(odd.icm.behind, [20.3123, 18.8123]);
  assert.deepEqual(odd.icm.others, [20.012, 25.012, 19.012, 7.512, 33]);
  assert.equal(Math.min(...odd.icm.behind), odd.effective_stack);
  // seats the hand did not have keep the game's stack
  const five = { ...full, n: 5, hero: full.hero - 1, seats: full.seats.slice(1), posts: full.posts.slice(1) };
  for (const st of ['pre', 'flop', 'turn', 'river']) five[st] = full[st].filter(s => s.p > 0).map(s => ({ ...s, p: s.p - 1 }));
  assert.deepEqual(flopJob(five, exp, { offset: 1, game: config }).spot.icm.others, [20, 25, 19, 7.5, 33]);

  // ----- a knockout hand is checked in a game that counts bounties -----
  assert.deepEqual(ko.heads, [1, 1, 1.5]);
  const deep = { ...three, stack: 75, stacks: undefined };
  const kos = (paid, seats = [0.2, 0.2, 0.2]) => ({ ...deep, icm: { payouts: [...Array(60).keys()].map(k => 100 / (k + 1)), field_groups: [{ stack: 75, count: 97 }], bounties: { start: 0.1, seats, elsewhere: 19.4, paid } } });
  assert.equal(gameFit(ko, deep).why, 'a knockout tournament, the game has no bounties');
  assert.equal(gameFit(ko, { ...deep, icm: kos(0.5).icm }).ok, true);
  // no bounties in the hand: refused however it came in, from a tournament's
  // file, a cash table's or typed in (ENTER A LIVE HAND marks no tournament)
  const bare = 'the game has bounties, the hand has none', { tour: _, ...plain } = short([75, 75, 75]);
  for (const h of [short([75, 75, 75]), plain, { ...plain, typed: true }]) {
    for (const paid of [0, 0.5, 1]) assert.deepEqual(gameFit(h, kos(paid)), { ok: false, why: bare });
    // payouts alone, or chips, check it as before
    const { bounties, ...payouts } = kos(0.5).icm;
    assert.equal(gameFit(h, { ...deep, icm: payouts }).ok, true);
    assert.equal(gameFit(h, deep).ok, true);
  }
  // typed hands of other depths keep their note in a payouts game
  assert.equal(gameFit({ ...plain, typed: true, seats: plain.seats.map(s => ({ ...s, stack: 10 })) }, top2).ok, true);
  // bounties that differ grew, so half of each stays in play; the first hands
  // of any knockout look the same
  assert.equal(gameFit(ko, kos(1)).why, 'a progressive knockout, the game’s bounties are not');
  assert.equal(gameFit({ ...ko, heads: [1, 1, 1] }, kos(1)).ok, true);
  assert.equal(gameFit({ ...ko, heads: undefined, ko: 'mystery' }, kos(0.5)).why, 'a mystery bounty tournament, the game’s bounties are progressive');
  assert.equal(gameFit({ ...ko, heads: undefined, ko: 'mystery' }, kos(1)).ok, true);
  // the hand's own bounties count: a big one behind the all-in is another game
  const jammed = heads => ({ ...short([75, 75, 75], [{ p: 2, a: 'call', to: 75 }]), ko: 'ko', heads });
  assert.equal(gameFit(jammed([2, 2, 2]), kos(0.5)).ok, true);
  assert.equal(gameFit(jammed([4, 2, 2]), kos(0.5)).ok, true);
  // a big one on the user's own head costs them nothing, but gets them called
  assert.match(gameFit(jammed([40, 2, 2]), kos(0.5)).why, /^with these stacks and bounties BB’s all-in against you has to win \d+% of the time, in the game \d+%$/);
  assert.match(gameFit(jammed([2, 2, 40]), kos(0.5)).why, /^with these stacks and bounties an all-in against BB has to win \d+% of the time, in the game \d+%$/);
  // a file without them is checked with the game's, and says so
  assert.equal(gameFit(jammed(undefined), kos(0.5, [0.2, 0.2, 4])).ok, true);
  assert.match(gameNotes(jammed(undefined), { stack: 75, ante: 0, payouts: true })[0], /^the file does not say what each player’s bounty was/);
  assert.deepEqual(gameNotes(jammed([2, 2, 2]), { stack: 75, ante: 0, payouts: true }), []);
  // the flop is priced with them too, everyone else's in one sum
  {
    const b = { start: 0.1, seats: [0.3, 0.3, 0.3, 0.3, 0.3, 0.3], elsewhere: 12, paid: 0.5 };
    const game = { ...config, icm: { ...config.icm, bounties: b } };
    const sent = { ...exp, icm: { ...icm, bounties: { ...b, seats: [0.3, 0.3], elsewhere: 13.2 } } };
    const heads = [1, 2, 3, 4, 5, 6];                                    // BTN (3) and BB (5) see the flop
    const own = flopJob({ ...full, ko: 'ko', heads }, sent, { game }).spot.icm.bounties;
    own.seats.forEach((x, i) => near(x, [0.6, 0.4][i]));
    near(own.elsewhere, 12 + 0.1 * (1 + 2 + 3 + 5));
    assert.equal(own.paid, 0.5);
    // not in the file: the game's
    const theirs = flopJob({ ...full, ko: 'ko' }, sent, { game }).spot.icm.bounties;
    assert.deepEqual(theirs.seats, [0.3, 0.3]);
    near(theirs.elsewhere, 13.2);
    // a seat the hand did not have keeps the game's
    const four = flopJob({ ...five, ko: 'ko', heads: heads.slice(1) }, sent, { offset: 1, game }).spot.icm.bounties;
    near(four.elsewhere, 12 + 0.3 + 0.1 * (2 + 3 + 5));
    assert.equal(b.elsewhere, 12);
  }
  // a game without payouts sends none
  const { icm: none, ...chips } = exp;
  assert.equal('icm' in flopJob(full, chips, { game: six }).spot, false);
}

// ----- an older server prices nothing: the frequencies still show -----
{
  const game = fakeGame();
  const pre = await walkPreflop(river, game.config, { node: game.io.node, evs: async () => null });
  assert.equal(pre.decisions[0].evs, null);
  assert.equal(pre.decisions[0].loss, null);
  assert.equal(handScore(river, pre, null, null).lost, 0);
}

// ----- notes on a table that is not the game's -----
assert.deepEqual(gameNotes(river, { stack: 100, ante: 0 }), []);
// the solver for three players has no seven-deuce prize: said of a flop that was solved for three
assert.deepEqual(gameNotes(river, { stack: 100, ante: 0, sevenDeuce: true }), []);
assert.match(gameNotes(river, { stack: 100, ante: 0, sevenDeuce: true }, true)[0], /leaves out the seven-deuce prize/);
assert.deepEqual(gameNotes(river, { stack: 100, ante: 0 }, true), []);
assert.deepEqual(gameNotes(river, { stack: 100, ante: 0.1 }), ['played without an ante, the game has 0.1 bb']);
assert.deepEqual(gameNotes({ ...river, seats: river.seats.map(s => ({ ...s, stack: 40 })) }, { stack: 100, ante: 0 }), ['you had 40 bb, the game is solved at 100 bb']);

// ----- rows and the session in short -----
const dec = (street, kinds, chosen, evs, freqs) => ({
  street, actions: kinds.map(kind => ({ kind, label: kind })), chosen, evs, freqs: freqs || kinds.map(() => 1 / kinds.length), loss: lossOf(evs, freqs || kinds.map(() => 0.5), chosen, 0.05),
});
{
  const foldRiver = dec(2, ['fold', 'call'], 0, [0, 6.4]);
  const fine = dec(0, ['fold', 'call', 'raise'], 1, [0, 2, 2.01]);
  assert.equal(counted(fine), 0, `a gap under ${NOISE_BB} bb is noise`);
  assert.equal(bestAction(foldRiver), 1);
  assert.deepEqual(mistakeKind(foldRiver), { key: '2:fold:call', text: 'folding on the river where the solve calls' });
  assert.equal(mistakeKind(fine), null);
  assert.equal(mistakeKind(dec(1, ['check', 'bet', 'bet'], 1, [0, 1, 2])).text, 'betting the wrong size on the turn');
  assert.equal(mistakeKind(dec('pre', ['fold', 'call', 'raise'], 1, [0, 1, 2])).text, 'calling before the flop where the solve raises');

  const row = handScore(river, { decisions: [fine], cut: null }, { ok: true, decisions: [fine, foldRiver], cut: null }, null);
  near(row.lost, 6.4);
  assert.equal(row.worst, foldRiver);
  assert.equal(row.tag, null);
  assert.equal(row.decisions.length, 3);
  // the other player left the solve on the turn: checked as far as it went
  const cutRow = handScore(river, { decisions: [fine], cut: null }, { ok: true, decisions: [fine], cut: { street: 1, who: 'other', action: 'Bet 6.8 (75%)', freq: 0.02 } }, null);
  assert.equal(cutRow.tag, 'checked to the turn');
  assert.match(cutRow.why, /hardly makes here \(2% of the time\)/);
  assert.equal(handScore(limped, { decisions: [fine], cut: null }, null, '5 players saw the flop').tag, 'preflop only');
  assert.equal(handScore(river, { decisions: [], cut: null }, { ok: false, error: 'too large' }, null).tag, 'flop not solved');

  const rows = [
    row,
    handScore(turn, { decisions: [fine], cut: null }, { ok: true, decisions: [dec(2, ['fold', 'call'], 0, [0, 3.4])], cut: null }, null),
    handScore(fold, { decisions: [dec('pre', ['fold', 'raise'], 0, [0, 0.3])], cut: null }, null, null),
    handScore(limped, { decisions: [fine], cut: null }, null, '5 players saw the flop'),
    handScore(tourney, { decisions: [], cut: { street: 'pre', who: 'game', why: 'you had 30 bb, the game has 100 bb' } }, null, null),
  ];
  const sum = sessionSummary(rows);
  assert.equal(sum.hands, 5);
  assert.equal(sum.checked, 3);
  assert.equal(sum.partly, 1);
  assert.equal(sum.unchecked, 1);
  near(sum.lost, 10.1);
  near(sum.per100, 10.1 / 4 * 100);
  near(sum.streets[2], 9.8);
  near(sum.streets.pre, 0.3);
  assert.equal(sum.leak.text, 'folding on the river where the solve calls');
  assert.equal(sum.leak.hands, 2);
  // one hand is not a habit
  assert.equal(sessionSummary([row]).leak, null);
}
// an action the solve itself takes with these cards is no mistake, whatever
// a solve of finite accuracy says it is worth; one it never takes is
{
  const d = { street: 2, chosen: 0, loss: 2.7, mine: [0.27, 0.73], held: 0.6, freqs: [0.7, 0.3], evs: [0, 2.7], actions: [{ kind: 'fold' }, { kind: 'call' }] };
  assert.ok(inTheMix(d));
  assert.equal(counted(d), 0);
  assert.equal(counted({ ...d, mine: [0.01, 0.99] }), 2.7);
  // the solve does not bring these cards here: its "mix" for them says nothing
  assert.equal(mixOf({ ...d, held: 0.0002 }), null);
  assert.equal(counted({ ...d, held: 0.0002 }), 2.7);
  assert.equal(counted({ ...d, mine: null }), 2.7);
}
assert.equal(bbText(6.44), '6.4');
assert.equal(bbText(0.02), '0.0');
assert.equal(bbText(null), '');
console.log('hand check: ok');
