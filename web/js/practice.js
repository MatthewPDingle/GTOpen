// The PRACTICE tab: the table is dealt, the user acts, the solve's answer and
// WHY come after it.
//
// Hands come from three places: the user's own checked hands (MY HANDS), dealt
// again at a decision (nothing is solved, the check kept it all); the postflop
// solve that is open, which plays the other seat, or the two others with three
// players (/api/practice/deal and /act, /api/mw/practice/ for three),
// or a new flop for every hand, which the server solves while the hand before is
// played (/api/practice/flops, practice_flops.js: two players only); the game in
// the Preflop Lab, one decision a hand (/api/practice/preflop).
// What is dealt, how an answer is graded and what a round came to is in
// practice_deck.js; the table is hand_table.js and the answer hand_panel.js, the
// same as an opened hand of My Hands.
//
// READ THE PLAYER asks who somebody is instead of what to do, and needs no
// solve: its page is reads.js, its rules reads_deck.js.

import { api, spotPlayers } from './api.js';
import { rowsOf, readFold, dayText, gameGap, roughTag } from './my_hands.js';
import { spotOf } from './hand_three.js';
import { leaksOf, contexts } from './hand_leaks.js';
import { replayFrames, stepWords, uncalled } from './hand_replay.js';
import { timeline, num } from './hand_words.js';
import { counted, bbText } from './hand_check.js';
import { tableHtml, cardsHtml as cards } from './hand_table.js';
import { initReads } from './reads.js';
import { recordCost } from './reads_deck.js';
import { handPanel, youHtml, barHtml, solveWords, lossClass, THREE_WHY_LEVEL } from './hand_panel.js';
import { sameSpot } from './street_report.js';
import { PHONE } from './live_page.js';
import { pressed } from './line_keys.js';
import { FLOPS_LEVEL, namedLines, lineSpot, atTable, leftWords, sameFlopWords, flopWords } from './practice_flops.js';
import {
  ROUND, leadTo, answered, graded, gradeOf, worstOf, buttonsOf, question, storyOf, plainOdds, streetKey,
  solveNames, solveHand, solveTurn, versus, preflopHand, endingOf, leakRound, mixRound, roundSum, roundRecord, spotWords, didThen, stepOf, roughSolve, drillTitle,
} from './practice_deck.js';

/** The server level that deals hands from the solves and keeps the rounds. */
export const PRACTICE_LEVEL = 33;
/** The server level that deals from a solve with three players. */
export const THREE_LEVEL = 71;
const NEEDS_NEW = 'This needs the newer GTOpen program: close GTOpen, start it again, then refresh this page.';
/** Leaks listed before "show all", and rounds in LATELY. */
const LEAKS_FIRST = 4, LATELY = 10;
/** The open spot in "The line". */
const OPEN = 'open';
/** How often a round asks whether its first flop is solved, ms. */
const ASK_AGAIN = 400;
/** What a round on new flops says under its title. */
const NEW_FLOPS = 'A new flop every hand';
const FORM_KEY = 'gtopen-practice-form', ROUNDS_KEY = 'gtopen-practice-rounds', FOLD_KEY = 'gtopen-hands-fold';
const SPOTS = [['any', 'Any spot'], ['first', 'First in'], ['open', 'Facing an open'], ['threebet', 'Facing a 3-bet']];
const STREET_LABEL = { pre: 'PREFLOP', 0: 'FLOP', 1: 'TURN', 2: 'RIVER' };

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const many = n => n.toLocaleString('en-US');
/** "21 Dec", with the year when it is another one. */
const dayOf = date => dayText(date).replace(` ${new Date().getFullYear()}`, '');
/** Two replies about the game in the Preflop Lab are of the same solve of it. */
const sameGame = (a, b) => ['session_id', 'revision', 'published_iteration'].every(k => a?.[k] === b?.[k]);
const two = text => String(text || '').match(/../g) || [];
const sentence = e => (e?.status === 0 ? 'GTOpen is not answering. Is it still running?'
  : e?.status === 404 || e?.status === 405 ? NEEDS_NEW : String(e?.message || e || 'Something went wrong.').replace(/^\d{3} — /, ''));

/** What the user last picked, with what is missing or odd put right. */
export function readForm(text) {
  let got = {};
  try { got = JSON.parse(text) || {}; } catch { /* the usual picks */ }
  const one = (value, list, usual) => (list.includes(value) ? value : usual);
  return {
    line: typeof got.line === 'string' ? got.line : OPEN, flop: one(got.flop, ['new', 'same'], 'same'),
    seat: one(got.seat, [0, 1, null], 1), seat3: one(got.seat3, [0, 1, 2, null], 2), street: one(got.street, [0, 1, 2], 0), close: got.close === true,
    pseat: typeof got.pseat === 'string' ? got.pseat : '', pspot: one(got.pspot, SPOTS.map(s => s[0]), 'any'), pclose: got.pclose !== false,
  };
}

/**
 * `el`: the tab's panel. `openInMyHands(session, id, k)` opens a played hand
 * at a decision, `openLine(path, player, cards)` shows a line of the open
 * solve in Browse, `openFlop(solve, spot, path, player, cards)` makes a flop of
 * a round the open solve first, `goTab(name)` shows another tab. `sizes()` is
 * Setup's bet sizing.
 */
export function initPractice({ el, toast, openInMyHands, openLine, openFlop, sizes, goTab }) {
  const store = (() => { try { return window.localStorage; } catch { return null; } })();
  const kept = key => { try { return JSON.parse(store?.getItem(key)); } catch { return null; } };
  const put = (key, value) => { try { store?.setItem(key, JSON.stringify(value)); } catch { /* kept for this visit only */ } };
  const phone = window.matchMedia(PHONE);
  const S = {
    view: 'pick', level: 0, fold: readFold(store?.getItem(FOLD_KEY)), form: readForm(store?.getItem(FORM_KEY)),
    // the user's hands: null while they are read, then the rows that were checked
    rows: null, stamp: null, sessions: 0, readNote: '', leaks: [], allLeaks: false,
    solve: { why: 'Looking for an open solve…' }, game: { why: 'Looking for the game…' },
    rounds: [], R: null, review: null, odds: false, dealing: false, err: '', seen: new Set(),
  };
  const panel = handPanel({ level: () => S.level, fold: S.fold });

  // ------------------------------------------------------- what is there --

  async function readLevel() {
    try { S.level = (await api.version()).server_level || 0; } catch { S.level = 0; }
  }

  // Every session's checked hands, read once and again when a session changed.
  let reading = false;
  async function readHands() {
    if (reading) return;
    reading = true;
    try {
      const { sessions = [] } = await api.handsList();
      const stamp = JSON.stringify(sessions);
      if (stamp !== S.stamp) {
        const rows = [];
        S.sessions = sessions.length;
        for (const [n, s] of sessions.entries()) {
          if (S.rows === null) { S.readNote = sessions.length > 1 ? `Reading your hands, session ${n + 1} of ${sessions.length}…` : 'Reading your hands…'; drawPick(); }
          const got = await api.handsGet(s.name).catch(() => null);
          if (!got?.doc) continue;
          for (const row of rowsOf(got.doc, got.results || {})) if (row.any) rows.push(Object.assign(row, { session: s.name }));
        }
        S.rows = rows; S.stamp = stamp;
        S.leaks = leaksOf(rows).leaks.filter(l => l.lost > 0 && leakRound(rows, l, { n: 1 }).length);
      }
    } catch (e) {
      if (S.rows === null) S.readNote = sentence(e);
    }
    reading = false;
    drawPick();
  }

  // The postflop solve that is open: `why` says why it cannot be dealt from.
  async function readSolve() {
    const none = { why: 'No solve is open. Solve a flop first, then practice against it.', tab: 'setup', go: 'GO TO SETUP' };
    if (S.level < PRACTICE_LEVEL) return { why: NEEDS_NEW };
    if (spotPlayers() === 4) return { why: 'The solve that is open has four players. Practice plays solves with two or three players.' };
    const three = spotPlayers() === 3;
    if (three && S.level < THREE_LEVEL) return { why: `The solve that is open has three players. ${NEEDS_NEW}` };
    try {
      const st = await api.status();
      const spot = st.spot_request;
      if (!st.tree || !spot) return none;
      const names = solveNames(three ? spot.seats : spot.positions, three ? 3 : 2);
      const out = { names, board: two(spot.board), stack: spot.effective_stack, spot, off: st.exploit_pct };
      if (st.state === 'running' || st.refining) return { ...out, why: 'This spot is being solved. Practice can deal from it when it has stopped.', wait: true };
      if (!(st.iteration > 0)) return { ...out, why: 'This spot is not solved yet.', tab: 'setup', go: 'GO TO SETUP' };
      return out;
    } catch (e) { return { why: sentence(e) }; }
  }

  // The game in the Preflop Lab.
  async function readGame() {
    if (S.level < PRACTICE_LEVEL) return { why: NEEDS_NEW };
    try {
      const st = await api.pfStatus();
      if (st.state === 'running') return { why: 'The Preflop Lab is solving. Practice can deal from it when it has stopped.', wait: true };
      const game = await api.pfSession(), cfg = game.config || {};
      const names = cfg.positions || [];
      const text = `${names.length} seats, ${num(cfg.stack)} bb`;
      if (!(game.iteration > 0)) return { why: 'The game in the Preflop Lab is not solved yet.', tab: 'preflop', go: 'GO TO THE PREFLOP LAB' };
      // (a line on which two players see a flop can be practiced after it, too)
      const flops = S.level < FLOPS_LEVEL ? {} : await api.practiceLines().catch(() => ({}));
      return { names, text, gap: gameGap(game), lines: namedLines(flops), published: flops.publication };
    } catch (e) {
      return e?.status === 400 ? { why: 'No game is open in the Preflop Lab. Open or solve one there first.', tab: 'preflop', go: 'GO TO THE PREFLOP LAB' } : { why: sentence(e) };
    }
  }

  async function readSolves() {
    [S.solve, S.game] = await Promise.all([readSolve(), readGame()]);
    drawPick();
    askAgain();
  }
  // A solve that runs is asked for again until it has stopped.
  function askAgain() {
    clearTimeout(readSolves.timer);
    if ((S.solve.wait || S.game.wait) && shown() && S.view === 'pick') readSolves.timer = setTimeout(readSolves, 4000);
  }
  /** DEAL cannot deal: the picks as they are now, and why. */
  function cannotDeal(why) { drawPick(); askAgain(); toast(why, true); }

  async function readRounds() {
    const mine = kept(ROUNDS_KEY) || [];
    if (S.level < PRACTICE_LEVEL) { S.rounds = mine; return drawPick(); }
    try {
      S.rounds = (await api.practiceRounds()).rounds || [];
      // rounds played while the program was older
      for (const r of mine) if (!S.rounds.some(x => x.id === r.id)) S.rounds = (await api.practiceKeep(r)).rounds || S.rounds;
      if (mine.length) store?.removeItem(ROUNDS_KEY);
    } catch { if (!S.rounds.length) S.rounds = mine; }
    drawPick();
  }

  // --------------------------------------------------------------- rounds --

  const newId = () => `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;
  function begin(R) {
    letGo(S.R);
    S.R = { id: newId(), at: new Date().toISOString(), items: [], i: 0, ...R };
    S.view = 'play'; S.review = null; S.odds = false; S.err = '';
    S.dealing = false;   // the round before may have ended while a hand of it was dealt
    draw(true);
  }

  // A played hand, up to one of its decisions.
  function mineItem({ id, row, k }) {
    const d = row.entries[k].d;
    return { src: 'mine', id, row, k, was: counted(d), step: stepOf(row.hand, k), turns: [{ lead: leadTo(row.hand, k), d }], grade: '' };
  }
  function startLeak(leak) {
    const picks = leak ? leakRound(S.rows, leak, { seen: S.seen }) : mixRound(S.rows, S.leaks, { seen: S.seen });
    const items = picks.map(mineItem).filter(x => x.turns[0].lead && x.step);
    if (!items.length) return toast('None of these hands can be dealt again.');
    begin({ kind: leak ? 'leak' : 'mix', title: leak ? leak.where : 'All your leaks', sub: leak ? 'One of your leaks' : 'Hands you played', items, again: () => startLeak(leak), more: 'MORE HANDS' });
  }

  // a pick of a seat for each kind of solve: the one for two players stays as it was
  const seatKey = names => (names.length === 3 ? 'seat3' : 'seat');
  const MOVED = 'Another spot was opened since this round began. End it and start a new one.';
  /** What the user is dealt to decide: the hand so far, at the whole table of its line, and the decision. */
  const dealtTurn = (deal, steps, d) => {
    const turn = solveTurn(deal, steps, d);
    return { lead: atTable(turn.lead, deal.line), d: turn.d };
  };
  // `from`: the spot in the round's title, and the solve its first hand came from
  async function dealSolve(form, from) {
    const n = from.names.length;
    // (the page asks the kind of solve the round is of: another kind may be open by now)
    if (spotPlayers() !== n) throw new Error(MOVED);
    const deal = await api.practiceDeal({ seat: form[seatKey(from.names)], street: Math.max(form.street, from.board.length - 3), close: form.close }, n);
    if ((from.solve ??= deal.solve) !== deal.solve) throw new Error(MOVED);
    deal.positions = from.names;
    return { src: 'solve', deal, spot: from.spot, was: null, turns: [dealtTurn(deal, deal.history, deal.decision)], grade: '' };
  }
  function startSolve(from = { ...S.solve }) {
    const form = { ...S.form }, { names, board } = from;
    const at = form[seatKey(names)], seat = at == null ? null : names[at];
    begin({
      kind: 'solve', title: versus(names), board, who: seat || '', sub: seat ? `You play ${seat}` : names.length === 3 ? 'Any seat' : 'Either seat',
      deal: () => dealSolve(form, from), again: () => startSolve(from), more: 'DEAL MORE',
    });
    dealMore();
  }

  // DEAL under "After the flop": what is picked there.
  async function startFlop() {
    let at = afterFlop();
    if (!at.line) {
      // the open spot is the one that is open now: another window or a phone
      // may have opened another one since the picks were drawn
      S.solve = await readSolve();
      at = afterFlop();
      const why = at.line ? S.solve.why : at.why;   // (without an open spot the pick goes to a line of the Lab)
      if (why) return cannotDeal(why);
    }
    if (!at.fresh) return startSolve();
    if (!at.line) return startFlops({ title: `${at.names[1]} vs ${at.names[0]}, new flops`, names: at.names, spot: { ...S.solve.spot, board: '' } });
    try {
      const ex = await api.pfExport(at.line.path);
      // the path means something else in a game that was changed or replaced since
      if (!sameGame(ex.publication, S.game.published)) {
        readSolves();
        return toast('The game in the Preflop Lab has changed. Pick the line again.', true);
      }
      startFlops({ title: at.line.name, names: at.names, line: at.line, spot: lineSpot(at.line, ex, sizes()) });
    } catch (e) { toast(sentence(e), true); }
  }

  // A new flop for every hand. `from`: the round's title, the two names, the
  // spot, and the line of the Preflop Lab it is from.
  function startFlops(from) {
    const form = { ...S.form }, seat = form.seat == null ? null : from.names[form.seat];
    begin({
      kind: 'solve', fresh: true, title: from.title, who: seat || '',
      sub: `${NEW_FLOPS}${seat ? ` · you play ${seat}` : ''}`,
      deal() { return dealFlop(this, form, from); }, again: () => startFlops(from), more: 'DEAL MORE',
    });
    dealMore();
  }
  async function dealFlop(R, form, from) {
    for (let started = 0; !R.over;) {
      try {
        if (!R.round) {
          started++;
          const { round } = await api.practiceFlops(from.spot);
          if (R.over) { drop(round); break; }
          R.round = round;
        }
        const deal = await api.practiceDeal({ round: R.round, seat: form.seat, street: form.street, close: form.close });
        if (R.over) break;
        R.wait = deal.wait || null;
        if (R.wait?.error) throw new Error(R.wait.error);
        if (!R.wait) {
          deal.positions = from.names;
          deal.line = from.line;
          return {
            src: 'solve', fresh: true, deal, at: performance.now(), spot: { ...from.spot, board: deal.decision.board.slice(0, 3).join('') }, was: null,
            turns: [{ lead: atTable(solveHand(deal, deal.history, deal.decision.board), from.line), d: deal.decision }], grade: '',
          };
        }
      } catch (e) {
        // its flops were put away: nobody played for a while, or another spot was opened
        if (e?.status !== 410 || started > 1) throw e;
        R.round = null;
        continue;
      }
      drawWait();
      await new Promise(done => setTimeout(done, ASK_AGAIN));
    }
    return null;
  }
  /** The round is over: the server lets go of its flops. */
  function letGo(R) {
    if (!R || R.over) return;
    R.over = true;
    if (R.round) drop(R.round);
  }
  const drop = round => api.practiceFlopsEnd(round).catch(() => { /* it drops them by itself after a while */ });

  // One decision of the open solve, over and over (Browse's DRILL HERE): the
  // player to act there is the user, and every hand goes on to its end.
  async function drill(path, history, solve) {
    if (!S.level) await readLevel();
    const at = S.solve = await readSolve();
    if (at.why) return toast(at.why, true);
    const { names } = at, close = S.form.close;
    const start = () => {
      const R = {
        kind: 'solve', title: drillTitle(names, history), who: names[history.at(-1).player], more: 'DEAL MORE',
        board: [...at.board, ...path.filter(s => s.type === 'card').map(s => s.card)],
        sub: `One decision from Browse${close ? ', close ones only' : ''}`,
        deal: async () => {
          // the line means something else in another solve
          if (spotPlayers() !== names.length) throw new Error(MOVED);
          const deal = await api.practiceDeal({ path, close, solve }, names.length);
          deal.positions = names;
          return { src: 'solve', deal, spot: at.spot, was: null, turns: [solveTurn(deal, deal.history, deal.decision)], grade: '' };
        },
        again: start,
      };
      begin(R);
      goTab('practice');
      dealMore();
    };
    start();
  }

  // `from`: the game in the round's title, and the rules its first hand came with
  async function dealGame(form, from) {
    const { names } = from;
    const deal = await api.practicePreflop({ seat: form.pseat && names.includes(form.pseat) ? names.indexOf(form.pseat) : null, spot: form.pspot, close: form.pclose });
    const rules = JSON.stringify(deal.config);
    if ((from.rules ??= rules) !== rules) throw new Error('Another game was opened in the Preflop Lab since this round began. End it and start a new one.');
    // (what its chips are worth, for the pot odds)
    const spot = { icm: deal.config?.icm, side_gains: deal.config?.side_game };
    return { src: 'pre', deal, spot, was: null, turns: [{ lead: preflopHand(deal), d: deal.decision }], grade: '' };
  }
  // DEAL under "Before the flop": from the game that is open now, as above.
  async function openGame() {
    S.game = await readGame();
    if (S.game.why) return cannotDeal(S.game.why);
    startGame();
  }
  function startGame(from = { ...S.game }) {
    const form = { ...S.form }, { names, text } = from;
    const spot = SPOTS.find(s => s[0] === form.pspot)[1];
    const who = names.includes(form.pseat) ? form.pseat : '';
    begin({
      kind: 'pre', title: form.pspot === 'any' ? 'Before the flop' : spot, who, sub: `${text}${who ? ` · you play ${who}` : ''}`,
      deal: () => dealGame(form, from), again: () => startGame(from), more: 'DEAL MORE',
    });
    dealMore();
  }

  // The same decisions again: a round of its own.
  function startMisses(misses) {
    const R = S.R, seen = new Set();
    const items = [];
    for (const m of misses) {
      if (seen.has(m.t)) continue;
      seen.add(m.t);
      // (the flop of a round that is over is no longer solved: what is known of the decision stays)
      const gone = !!m.item.fresh;
      items.push({ ...m.item, gone, was: m.item.src === 'mine' ? m.item.was : null, turns: [{ lead: m.t.lead, d: m.t.d, known: gone ? m.t.first : null }], grade: '', end: null });
    }
    begin({ kind: R.kind, title: R.title, board: R.board, who: R.who, sub: 'The ones you missed', items, again: R.again, more: R.more });
  }

  // The next hand of a round dealt by a solve. It is asked for while the last
  // answer is still being read (`ahead`).
  async function dealMore() {
    const R = S.R, ask = R.ahead || R.deal();
    R.ahead = null; S.err = ''; S.dealing = true;
    draw();
    try {
      const item = await ask;
      if (S.R !== R || !item) return;
      R.items.push(item); R.i = R.items.length - 1;
    } catch (e) { if (S.R === R) S.err = sentence(e); }
    if (S.R !== R) return;
    S.dealing = false; S.odds = false;
    draw(true);
  }
  function lookAhead(R) {
    // (the flop of this hand is kept until the next hand is dealt)
    if (R !== S.R || !R.deal || R.fresh || R.ahead || S.dealing || R.i < R.items.length - 1) return;
    R.ahead = R.deal();
    R.ahead.catch(() => { /* said when the hand is asked for */ });
  }

  const cur = () => S.R?.items[S.R.i] || null;
  const turnOf = item => item?.turns.at(-1) || null;

  function answer(i) {
    const R = S.R, item = cur(), t = turnOf(item);
    if (!t || t.g || S.dealing || !t.d.actions[i]) return;
    const g = t.known?.chosen === i ? t.known : graded(t.d, i);
    const table = item.src === 'mine' && i === t.d.chosen ? item.step : null;
    t.g = g; t.hand = answered(t.lead, t.d, i, table);
    t.out = null; t.waiting = false; item.end = null;
    // the first answer counts; TRY IT AGAIN is for looking around
    if (!t.first) { t.first = g; t.firstHand = t.hand; item.grade = worstOf([item.grade, gradeOf(g)].filter(Boolean)); }
    if (item.id) S.seen.add(item.id);
    if (item.src === 'solve' && !item.gone) follow(R, item, t, g, i);
    else lookAhead(R);
    S.odds = false;
    keepRound();
    draw(true);
  }

  // What the open solve says after an answer: how the hand goes on, then WHY.
  async function follow(R, item, t, g, i) {
    const { solve, hero, cards: held } = item.deal, path = t.d.path;
    const mine = () => S.R === R && t.g === g;
    let out;
    try { out = await api.practiceAct({ solve, path, hero, cards: held, chosen: i }); } catch (e) { out = { error: sentence(e) }; }
    if (mine()) {
      t.out = out;
      if (out.end) {
        const whole = solveHand(item.deal, out.history, out.board || t.d.board);
        item.end = endingOf(whole, item.deal, t.hand, out);
        if (item.end.hand) item.end.hand = atTable(item.end.hand, item.deal.line);
        item.endAt = performance.now();
      }
      if (t.waiting && out.decision) { goOn(); } else draw();
    } else if (S.R !== R || t.first !== g) return;   // TRY IT AGAIN: the first answer still gets its WHY, for the list at the end
    // (three players: an older program has none, and a first street too big to price has none either)
    if (t.d.actions.length > 1 && !g.off && !g.unpriced && (held.length === 2 || S.level >= THREE_WHY_LEVEL)) {
      g.whyWait = true; if (mine()) draw();
      try { Object.assign(g, await api.practiceWhy({ solve, path, hero, cards: held, chosen: i })); } catch { /* the answer stands without it */ }
      g.whyWait = false;
      if (S.R === R) draw();
    }
    if (!out.decision) lookAhead(R);
  }

  /** The hand is over with this answer, as far as the page can tell. */
  const isOver = (item, t) => item.src !== 'solve' || item.gone || !!item.end || !!t.out?.error || t.g.off || !!t.d.ends?.[t.g.chosen];

  // The big button: on with the hand, or the next one.
  function goOn() {
    const item = cur(), t = turnOf(item);
    if (S.dealing) return;
    if (S.err) return dealMore();
    if (!t?.g) return;
    // CONTINUE pressed just as the hand turned out to be over: show how it ended first
    if (item.end && performance.now() - item.endAt < 300 && !t.d.ends?.[t.g.chosen]) return;
    if (!isOver(item, t)) {
      if (!t.out) { t.waiting = true; return draw(); }
      if (t.out.decision) {
        item.turns.push(dealtTurn(item.deal, t.out.history, t.out.decision));
        S.odds = false;
        return draw(true);
      }
    }
    next();
  }
  function next() {
    const R = S.R;
    S.odds = false; S.err = '';
    if (R.i < R.items.length - 1) { R.i++; return draw(true); }
    if (R.deal) return dealMore();
    finish();
  }
  function tryAgain() {
    const item = cur(), t = turnOf(item);
    if (!t?.g) return;
    t.g = null; t.hand = null; t.out = null; t.waiting = false; item.end = null;
    draw(true);
  }
  function finish() {
    const done = answersOf(S.R).some(x => x.answers.length);
    letGo(S.R);
    keepRound();
    S.view = done ? 'end' : 'pick'; S.review = null;
    if (!done) S.R = null;
    draw(true);
    if (!done) show();
  }

  const answersOf = R => R.items.map(item => ({
    ...item, item, answers: item.turns.filter(t => t.first).map(t => ({ g: t.first, hand: t.firstHand, k: timeline(t.firstHand).length - 1, t })),
  }));
  const sumOf = R => {
    const sum = roundSum(answersOf(R));
    sum.misses.forEach(m => { m.item = m.item.item; });
    return sum;
  };

  // The round so far, kept after every answer: closing the page loses nothing.
  let saving = Promise.resolve();
  function keepRound() {
    const sum = sumOf(S.R);
    if (sum.done) keepRecord(roundRecord(S.R, sum));
  }
  function keepRecord(rec) {
    S.rounds = [...S.rounds.filter(r => r.id !== rec.id), rec];
    if (S.level < PRACTICE_LEVEL) return put(ROUNDS_KEY, S.rounds.slice(-50));
    saving = saving.then(() => api.practiceKeep(rec)).catch(() => put(ROUNDS_KEY, [...(kept(ROUNDS_KEY) || []).filter(r => r.id !== rec.id), rec].slice(-50)));
  }

  // A round of players to read, not of hands to play.
  const reads = initReads({
    el, list: api.pfArchetypes, sentence, keep: keepRecord, pick: drawPick, draw, active: () => shown() && S.view === 'reads',
    go: on => { S.view = on ? 'reads' : 'pick'; S.R = null; S.review = null; draw(true); if (!on) show(); },
  });

  // ----------------------------------------------------------- the picks --

  const seg = (name, options, on) => `<div class="seg" role="group">${options.map(([value, label]) =>
    `<button type="button" class="${value === on ? 'active' : ''}" data-p="set" data-k="${name}" data-v="${esc(JSON.stringify(value))}">${Array.isArray(label) ? cards(label) : esc(label)}</button>`).join('')}</div>`;
  const row = (label, body) => `<div class="f"><span>${label}</span>${body}</div>`;
  const cannot = x => `<p class="no">${esc(x.why)}</p>${x.go ? `<div class="go"><button type="button" class="btn sm" data-p="tab" data-v="${x.tab}">${x.go}</button></div>` : ''}`;

  function leaksBox() {
    const head = '<h3>Your leaks</h3><p>Hands you played, dealt again at the decision that cost you, mixed with ones you got right.</p>';
    if (S.rows === null) return `${head}<p class="no">${esc(S.readNote || 'Reading your hands…')}</p>`;
    if (!S.rows.length) {
      return head + cannot({ why: S.sessions ? 'None of your hands is checked yet. Check a session in My Hands first.' : 'You have no hands here yet. Add a hand history in My Hands, or type a hand in there, and check it.', tab: 'hands', go: 'GO TO MY HANDS' });
    }
    if (!S.leaks.length) return `${head}<p class="no">Your ${many(S.rows.length)} checked hands have no mistakes to practice.</p>`;
    const total = S.leaks.reduce((a, l) => a + l.lost, 0);
    const list = S.allLeaks ? S.leaks : S.leaks.slice(0, LEAKS_FIRST);
    const rows = list.map((l, i) => {
      const share = total > 0 ? l.lost / total : 0;
      return `<div class="lk"><span>${esc(l.where)}: <b>${esc(l.what)}</b></span><span class="n ${share >= 0.1 ? 'bg' : share >= 0.04 ? 'sm' : ''}">${bbText(l.lost)}</span>` +
        `<button type="button" class="btn sm${i ? '' : ' primary'}" data-p="leak" data-v="${i}">PRACTICE</button></div>`;
    }).join('');
    const rest = S.leaks.length - LEAKS_FIRST;
    return `${head}<div class="lk hd"><span class="k">THE LEAK</span><span class="k n">LOST, BB</span><span></span></div><div class="lks${S.allLeaks ? ' all' : ''}">${rows}</div>` +
      `<div class="go"><button type="button" class="btn sm" data-p="mix">MIX ALL MY LEAKS</button>${rest > 0 ? `<button type="button" class="pr-link" data-p="all">${S.allLeaks ? 'Show fewer' : `Show ${rest} more`}</button>` : ''}</div>`;
  }

  // What "After the flop" deals: `line` (null for the open spot), the two
  // `names` (three for an open spot of three players), `fresh` (a new flop every
  // hand), `both` (the open spot can do both), or `why` nothing can be dealt.
  function afterFlop() {
    const x = S.solve, lines = S.game.lines || [];
    const line = lines.find(l => l.name === S.form.line) || (x.names ? null : lines[0]) || null;
    if (line) return { line, names: line.names, fresh: true, ...(x.wait ? { why: 'A solve is running. New flops can be solved when it has stopped.' } : {}) };
    // a new flop needs no solve of this one, but a spot from the turn or river on has none,
    // and nor has one of three players: only flops of two are solved while a round is played
    const fresh = S.level >= FLOPS_LEVEL && x.names?.length !== 3 && x.board?.length === 3 && !x.wait;
    if (x.why && !fresh) return { ...x, line };
    return { line, names: x.names, both: fresh && !x.why, fresh: fresh && (!!x.why || S.form.flop === 'new') };
  }

  function flopBox() {
    const at = afterFlop(), x = S.solve, f = S.form, lines = S.game.lines || [];
    // the open spot of three players has no new flops, and the box says so
    const three = !at.line && x.names?.length === 3;
    const head = `<h3>After the flop</h3><p>Whole hands from the flop on. You play one seat, the solve plays the other${three ? ` two. With three players every hand is on the ${x.board.length > 3 ? 'board' : 'flop'} of the open solve` : ''}.</p>`;
    if (!x.names && !lines.length) {
      const lab = S.level >= FLOPS_LEVEL && x.go ? ' Or solve a game in the Preflop Lab: then you can practice its lines here.' : '';
      return head + cannot({ ...x, why: x.why + lab });
    }
    const option = (value, label) => `<option value="${esc(value)}"${value === (at.line?.name || OPEN) ? ' selected' : ''}>${esc(label)}</option>`;
    const rough = at.line ? roughTag(S.game.gap, 'So the two ranges on the flop are rough. Press RE-SOLVE in the Preflop Lab and let it run, then practice against it.') : at.fresh || x.why ? '' : roughSolve(x.off);
    const line = `<select data-p="pick" data-k="line" aria-label="The line">${x.names ? option(OPEN, `The open spot, ${versus(x.names)}`) : ''}` +
      `${lines.length ? `<optgroup label="From the Preflop Lab">${lines.map(l => option(l.name, l.name)).join('')}</optgroup>` : ''}</select>`;
    const flop = at.both ? seg('flop', [['new', 'ALWAYS NEW'], ['same', x.board]], f.flop) : at.fresh ? '<span class="sp">a new one every hand</span>' : `<span class="sp">${cards(x.board)}</span>`;
    const first = at.line || at.fresh ? 0 : x.board.length - 3;
    const streets = [[0, 'FLOP'], [1, 'TURN'], [2, 'RIVER']].slice(first);
    const flopTip = three ? tip('Why there is no new flop', ONE_BOARD_TIP) : S.level >= FLOPS_LEVEL ? tip('Where the flops come from', FLOP_TIP) : '';
    const top = head + row('The line', line + tip('What the line is', LINE_TIP) + rough) + row(first ? 'The board' : 'The flop', flop + flopTip);
    if (at.why) return top + cannot(at);
    // (three seats have a pick of their own: the one for two players stays as it was)
    const seats = three ? seg('seat3', [...at.names.map((n, p) => [p, n]), [null, 'ANY']], f.seat3) : seg('seat', [[1, at.names[1]], [0, at.names[0]], [null, 'EITHER']], f.seat);
    return top + row('You play', seats) +
      (streets.length > 1 ? row('Start on the', seg('street', streets, Math.max(f.street, first)) + tip('What the first street is', three ? STREET_TIP.replace('both seats', 'all three seats') : STREET_TIP)) : '') +
      row('Your hands', seg('close', [[false, 'ALL'], [true, 'CLOSE ONES']], f.close) + closeTip) +
      '<div class="go"><button type="button" class="btn primary" data-p="deal">DEAL</button></div>';
  }
  const tip = (label, text) => `<button type="button" class="info-dot" aria-label="${label}" data-tip="${esc(text)}">?</button>`;
  const LINE_TIP = 'How the hand was played before the flop, and so with which ranges the players see it. The open spot is the one in Setup and Browse. The others are the lines of the game in the Preflop Lab that two players take to the flop, the most common first.';
  const FLOP_TIP = 'ALWAYS NEW gives every hand another flop. GTOpen solves the next one while you play, so only the first takes a moment. Without a graphics card a flop can take minutes: you then play more hands on the same flop until the next one is ready. Bet sizes are the ones in Setup, and what you locked in the open spot does not count on another flop.';
  const ONE_BOARD_TIP = 'A new flop for every hand is there for two players: GTOpen solves those flops while you play, and a flop of three players takes too long for that. So every hand of a three-player solve is dealt on its own board, with other cards for all three.';
  const STREET_TIP = 'Where your first decision is. On the turn or river the solve plays both seats up to there.';
  const closeTip = tip('What close ones are', 'Close ones leaves out the easy hands: you get cards whose two best plays are worth nearly the same.');

  function gameBox() {
    const x = S.game, f = S.form;
    const head = '<h3>Before the flop</h3><p>One decision a hand, from the game open in the Preflop Lab.</p>';
    if (x.why) return head + cannot(x);
    const pick = (name, options, on) => `<select data-p="pick" data-k="${name}">${options.map(([v, l]) => `<option value="${esc(v)}"${v === on ? ' selected' : ''}>${esc(l)}</option>`).join('')}</select>`;
    const rough = roughTag(x.gap, 'So its answers are rough. Press RE-SOLVE in the Preflop Lab and let it run, then practice against it.');
    return head + row('Game', `<span class="sp">${esc(x.text)}${rough}</span>`) +
      row('Your seat', pick('pseat', [['', 'Any seat'], ...x.names.map(n => [n, n])], f.pseat)) +
      row('The spot', pick('pspot', SPOTS, f.pspot)) +
      row('Your hands', seg('pclose', [[false, 'ALL'], [true, 'CLOSE ONES']], f.pclose) + closeTip) +
      '<div class="go"><button type="button" class="btn primary" data-p="predeal">DEAL</button></div>';
  }

  const titleOf = r => `${esc(r.title)}${r.board?.length ? ` ${cards(r.board)}` : ''}${r.who ? ` <span class="dim">you as ${esc(r.who)}</span>` : ''}${r.watch ? ` <span class="dim">${esc(r.watch)} hands watched</span>` : ''}`;
  function latelyHtml() {
    const list = [...S.rounds].sort((a, b) => String(b.at).localeCompare(String(a.at))).slice(0, LATELY);
    if (!list.length) return '';
    const each = (x, n) => (Number.isFinite(x) && n ? (x / n).toFixed(2) : '');
    // players that were read cost bb/100, as the round itself says it
    const cost = r => (Number.isFinite(r.lost) && r.hands ? `${esc(recordCost(r))}<em> bb/100</em>` : '');
    return `<h2>Lately</h2><table class="mh-list pr-list"><thead><tr><th>DATE</th><th>WHAT YOU PRACTICED</th><th class="r net">HANDS</th><th class="r net">AS THE SOLVE</th><th class="r net">LOST, BB PER HAND</th><th class="r net">WHEN YOU PLAYED THEM</th></tr></thead><tbody>` +
      list.map(r => `<tr><td class="day">${esc(dayOf(localDay(r.at)))}</td><td class="w">${titleOf(r)}</td><td class="net c-n">${r.hands}${r.kind === 'reads' ? `<em> ${r.hands === 1 ? 'player' : 'players'}</em>` : ''}</td><td class="net c-r">${r.right}${r.kind === 'reads' ? `<em> right${r.fair ? `, ${+r.fair} as good` : ''}</em>` : ''}</td>` +
        `<td class="net c-l${r.kind === 'reads' ? ' a-player' : ''}">${r.kind === 'reads' ? cost(r) : each(r.lost, r.hands)}</td><td class="net c-w dim">${each(r.was, r.hands)}</td></tr>`).join('') + '</tbody></table>';
  }
  // the day on this machine's clock, as the hands' own dates are written
  function localDay(at) {
    const t = new Date(at), p = n => String(n).padStart(2, '0');
    return Number.isNaN(+t) ? '' : `${t.getFullYear()}-${p(t.getMonth() + 1)}-${p(t.getDate())}`;
  }

  function pickHtml() {
    return `<h1>What do you want to practice?</h1><div class="sub">You see the table and act. The solve’s answer comes after you do.</div>` +
      `<div class="pr-cols"><div class="pr-box">${leaksBox()}</div><div class="pr-box">${flopBox()}</div><div class="pr-box">${gameBox()}</div><div class="pr-box">${reads.boxHtml()}</div></div>${latelyHtml()}`;
  }

  // ------------------------------------------------------------ the table --

  function headHtml(sub, right) {
    const R = S.R;
    return `<div class="pr-head"><div class="t"><h1>${titleOf({ title: R.title, board: R.board })}</h1><div class="sub">${esc(sub)}</div></div><div class="r">${right}</div></div>`;
  }
  function dotsHtml() {
    const R = S.R, n = R.deal ? Math.max(R.items.length + (S.dealing ? 1 : 0), 1) : R.items.length;
    const from = Math.max(0, Math.min(n - ROUND, R.i - ROUND + 1 + (S.dealing ? 1 : 0)));
    const at = S.dealing ? n - 1 : R.i;
    return `<div class="pr-dots" aria-hidden="true">${Array.from({ length: Math.min(n, ROUND) }, (_, j) => {
      const i = from + j;
      return `<i class="${R.items[i]?.grade || ''}${i === at ? ' on' : ''}"></i>`;
    }).join('')}</div>`;
  }
  const tableOf = (hand, frames, extra) => tableHtml({
    hand, frame: frames.at(-1), gone: uncalled(frames, frames.length - 1), shape: phone.matches ? 'tall' : 'wide', ...extra,
  });

  const keyOf = b => (b.key ? `<kbd>${b.key}</kbd>` : '');
  const actHtml = (b, small) => `<button type="button" class="lh-act ${b.kind}${small ? ' sm' : ''}" data-p="act" data-v="${b.i}"><span>${b.word}</span>${b.amount ? `<b>${b.amount}</b>` : ''}${b.tag ? `<em>${b.tag}</em>` : ''}${keyOf(b)}</button>`;

  function storyHtml(lead) {
    return `<div class="pr-story">${storyOf(lead).map(x =>
      `<div class="ln${x.now ? ' now' : ''}"><span class="k">${STREET_LABEL[x.street]}</span><span>${x.cards.length ? `${cards(x.cards)} ` : ''}` +
      `${[x.pot != null ? `<span class="dim">pot ${num(x.pot)}</span>` : '', x.words ? esc(x.words) : '', x.now ? '<b class="you">you?</b>' : ''].filter(Boolean).join(' · ')}</span></div>`).join('')}</div>`;
  }

  function askHtml(item, t) {
    const { lead, d } = t, frames = replayFrames(lead), f = frames.at(-1), me = lead.hero;
    const btns = buttonsOf(lead, d);
    const loud = btns.filter(b => b.kind === 'raise' || b.kind === 'jam'), quiet = btns.filter(b => !loud.includes(b));
    const rows = btns.length <= 3 ? `<div class="lh-row main">${btns.map(b => actHtml(b)).join('')}</div>`
      : `<div class="lh-row main">${quiet.map(b => actHtml(b)).join('')}</div><div class="lh-row sizes">${loud.map(b => actHtml(b, true)).join('')}</div>`;
    const top = Math.max(...f.put), cap = f.put[me] + f.stacks[me], call = Math.min(top, cap) - f.put[me];
    const pot = f.pot + f.put.reduce((a, b) => a + Math.min(b, cap), 0);
    const odds = plainOdds(lead, d, spotOf(item.row?.job) ?? item.spot);
    return `<div class="pr-play"><div class="pr-table">${tableOf(lead, frames, { turn: me, turnBadge: 'YOUR MOVE' })}</div>` +
      `<div class="pr-ask"><div class="k">${STREET_LABEL[d.street]}</div><div class="q">${esc(question(lead))}</div>` +
      `<div class="dim n">pot ${num(pot)} bb${call > 0.005 ? ` · ${num(call)} bb to call` : ''}${d.unpriced ? ' · too big to price: judged by how often the solve does it' : ''}</div>${storyHtml(lead)}` +
      `<div class="pr-help">${odds.length ? `<button type="button" class="btn sm" data-p="odds" aria-expanded="${S.odds}"><span>${S.odds ? 'HIDE' : 'SHOW'} THE </span>POT ODDS</button>` : ''}<button type="button" class="btn sm" data-p="skip">SKIP</button></div>` +
      (S.odds ? `<div class="pr-odds">${odds.map(x => `<div>${esc(x)}</div>`).join('')}</div>` : '') + `</div>` +
      `<div class="pr-dock">${rows}</div></div>`;
  }

  // The user's own play of this hand at the table, said after the answer.
  function thenHtml(item, g) {
    if (item.src !== 'mine') return '';
    const day = dayOf(item.row.hand.date), same = g.chosen === item.turns[0].d.chosen;
    return `<div class="pr-then">When you played it${day ? `, on ${esc(day)}` : ''}: <b>you ${esc(didThen(item.step))}${same ? ' too' : ''}</b>.</div>`;
  }

  // One answer, as the opened hand of My Hands shows a decision.
  function answerHtml(item, { g, hand }, { buttons, end = null }) {
    const frames = replayFrames(hand), f = frames.at(-1);
    const e = { ...timeline(hand).at(-1), d: g };
    const p = panel.decision(hand, f, e, { what: esc(stepWords(hand, f)), fix: false, spot: spotOf(item.row?.job) ?? item.spot });
    const over = end?.hand ? replayFrames(end.hand) : null;
    const wait = g.whyWait ? '<div class="dim pr-wait">Working out WHY…</div>' : '';
    const ending = end ? `<div class="pr-then">${esc(end.text)}${end.cards.length ? ` ${cards(end.cards)}${end.rank ? `, ${esc(end.rank)}` : ''}${end.more ? `; ${esc(end.more.who)} had ${cards(end.more.cards)}${end.more.rank ? `, ${esc(end.more.rank)}` : ''}` : ''}.` : ''}</div>` : '';
    return `<div class="mh-replay pr-answer"><div class="top"><div class="mh-left"><div class="pr-table">${over ? tableOf(end.hand, over) : tableOf(hand, frames, { verdict: gradeOf(g) })}</div>` +
      `<div class="pr-go">${buttons}</div>${ending}${thenHtml(item, g)}</div><div class="mh-say">${p.say}</div>${p.under || wait ? `<div class="mh-under">${p.under}${wait}</div>` : ''}</div></div>`;
  }
  const openButton = (item, t) => (item.src === 'mine' ? `<button type="button" class="btn sm" data-p="mine">OPEN IN MY HANDS</button>`
    : item.src === 'solve' ? `<button type="button" class="btn sm" data-p="browse">SHOW IN BROWSE</button>` : '');

  // While a hand is dealt: nothing much, or how far the round's first flop is.
  function waitHtml(R) {
    const w = R.wait;
    if (!w) return '<p class="dim">Dealing…</p>';
    if (w.held) return '<p>Another solve is running.</p><p class="dim">This round’s first flop is solved when that one has stopped.</p>';
    const left = leftWords(w.left), done = left ? w.seconds / (w.seconds + w.left) : 0;
    return `<p>Solving the ${R.items.length ? 'next' : 'first'} flop ${w.board ? cards(two(w.board)) : ''}</p><div class="pr-bar"><i style="width:${(100 * done).toFixed(0)}%"></i></div>` +
      `<p class="dim">${left ? `${left[0].toUpperCase()}${left.slice(1)} left. ` : ''}From here on, the next flop is solved while you play.</p>`;
  }
  // (only that part: END stays where it is under the pointer)
  function drawWait() {
    const at = S.view === 'play' && S.dealing && el.querySelector('.pr-blank');
    if (at) at.innerHTML = waitHtml(S.R);
  }

  function playHtml() {
    const R = S.R, item = cur(), t = turnOf(item);
    const n = (S.dealing ? R.items.length : R.i) + 1;
    // a mix says which spot each hand is
    const where = R.kind === 'mix' && item ? contexts(item.row.hand)[item.k]?.spot : '';
    const count = `hand ${n}${R.deal ? '' : ` of ${R.items.length}`}`;
    // a hand on the flop of the one before says so, and when the next flop is there
    const same = !S.dealing && item?.deal?.next && !item.gone && sameFlopWords(item.deal.next, (performance.now() - item.at) / 1000);
    const sub = same ? R.sub.replace(NEW_FLOPS, same) : R.sub;
    const head = headHtml(where ? `H${count.slice(1)} · ${where}` : `${sub} · ${count}`, `${dotsHtml()}<button type="button" class="btn sm" data-p="end">END</button>`);
    if (S.dealing || S.err || !t) {
      const body = S.err ? `<p>${esc(S.err)}</p><div class="pr-go"><button type="button" class="btn primary" data-p="go">TRY AGAIN</button><button type="button" class="btn" data-p="end">END</button></div>` : waitHtml(R);
      return `${head}<div class="pr-blank">${body}</div>`;
    }
    if (!t.g) return head + askHtml(item, t);
    const over = isOver(item, t), last = !R.deal && R.i === R.items.length - 1;
    const label = !over ? (t.waiting && !t.out ? 'DEALING…' : 'CONTINUE') : last ? 'HOW IT WENT' : 'NEXT HAND';
    const buttons = `<button type="button" class="pr-next" data-p="go"${t.waiting && !t.out && !over ? ' disabled' : ''}>${label}<kbd>space</kbd></button>` +
      `<button type="button" class="btn sm" data-p="again" data-tip="Play this decision once more. Your first answer is the one that counts.">TRY IT AGAIN</button>${openButton(item, t)}`;
    const end = item.end || (t.out?.error ? { text: t.out.error, cards: [] } : null);
    return head + answerHtml(item, t, { buttons, end });
  }

  // ---------------------------------------------------------- how it went --

  function endHtml() {
    const R = S.R, sum = sumOf(R), bb = x => (x < 0.05 ? '0' : bbText(x));
    if (S.review) {
      const m = S.review;
      return headHtml('One you missed', '<button type="button" class="btn sm" data-p="back">BACK</button>') +
        answerHtml(m.item, m, { buttons: `<button type="button" class="pr-next" data-p="back">BACK TO THE LIST</button>${openButton(m.item)}` });
    }
    const flops = R.fresh ? flopWords(answersOf(R)) : '';
    const short = `You played <b>${sum.right} of ${sum.done}</b> as the solve${sum.lost >= 0.05 ? ` and gave up <b>${bb(sum.lost)}&nbsp;bb</b>` : ''}.` +
      (sum.was != null ? ` When you played these hands for real you gave up <b>${bb(sum.was)}&nbsp;bb</b>.` : '') + (sum.off ? ` ${sum.off === 1 ? 'One play has' : `${sum.off} plays have`} no price, because the solve hardly ever makes ${sum.off === 1 ? 'it' : 'them'}.` : '') + (sum.bare ? ` ${sum.bare === 1 ? 'One answer has' : `${sum.bare} answers have`} no price, because the spot is too big to work it out on its first street: ${sum.bare === 1 ? 'it is' : 'they are'} judged by how often the solve makes the play.` : '') + (flops ? ` <span class="bad">${esc(flops)}</span>` : '') + (sum.pattern ? ` <span class="bad">${esc(sum.pattern)}</span>` : '');
    const tile = (label, n, unit) => `<div><small>${label}</small><b>${n}${unit ? `<em>${unit}</em>` : ''}</b></div>`;
    const tiles = tile('As the solve', sum.right, `of ${sum.done}`) + tile('Mistakes', sum.big, sum.small ? `and ${sum.small} small ${sum.small === 1 ? 'one' : 'ones'}` : '') + tile('Lost now', bb(sum.lost), 'bb') +
      (sum.was != null ? tile('Lost when you played them', bb(sum.was), 'bb') : tile('Lost per hand', (sum.lost / sum.done).toFixed(2), 'bb'));
    const again = sum.misses.length;
    const list = !again ? '' : `<table class="mh-list pr-misses"><thead><tr><th>HAND</th><th>SEAT</th><th>THE SPOT</th><th>YOU</th><th>THE SOLVE</th><th class="r">LOST, BB</th><th></th></tr></thead><tbody>` +
      sum.misses.map((m, i) => {
        const e = timeline(m.hand).at(-1);
        return `<tr class="mh-row" data-p="why" data-v="${i}"><td class="c-h">${cards(m.hand.cards)}</td><td class="seat c-s">${esc(m.hand.seats[m.hand.hero].pos)}</td><td class="w c-w">${esc(spotWords(m.hand))}.${m.hand.board.length ? ` <span class="nw">${cards(m.hand.board)}</span>` : ''}</td>` +
          `<td class="c-y">${youHtml(e)}</td><td class="c-v">${barHtml(m.g)}<span class="mh-bar-t">${esc(solveWords(m.g))}</span></td><td class="lost c-l"><span class="${m.g.off || m.g.unpriced ? 'dim' : lossClass(m.loss)}">${m.g.off || m.g.unpriced ? '—' : bbText(m.loss)}</span></td>` +
          `<td class="c-b"><button type="button" class="btn sm" data-p="why" data-v="${i}">${m.item.deal?.cards.length === 3 ? 'ANSWER' : 'WHY'}</button></td></tr>`;
      }).join('') + '</tbody></table>';
    return headHtml(`${R.sub} · ${sum.done} ${sum.done === 1 ? 'hand' : 'hands'} done`, '') +
      `<div class="mh-short"><div class="k">IN SHORT</div><p>${short}</p></div><div class="mh-tiles">${tiles}</div>` +
      `<div class="pr-btns">${again ? `<button type="button" class="btn primary" data-p="misses">PRACTICE ${again === 1 ? 'THIS ONE' : `THESE ${again}`} AGAIN</button>` : ''}` +
      `<button type="button" class="btn${again ? '' : ' primary'}" data-p="more">${R.more}</button><button type="button" class="btn" data-p="pick">PICK ANOTHER</button></div>${list}`;
  }

  // ------------------------------------------------------------- the page --

  const shown = () => el.closest('.view')?.classList.contains('active');
  function draw(top = false) {
    const reading = S.view === 'reads', on = reading ? reads.whole() : S.view === 'play' || S.review;
    el.className = `panel pr${on ? ' pr-on' : ''}${S.view !== 'pick' && !on ? ' pr-ended' : ''}`;
    el.innerHTML = S.view === 'pick' ? pickHtml() : reading ? reads.html() : S.view === 'play' ? playHtml() : endHtml();
    document.body.classList.toggle('lh-open', phone.matches && shown() && el.classList.contains('pr-on'));
    if (!top) return;
    el.scrollTop = 0;
    if (!phone.matches && el.getBoundingClientRect().top < 0) el.scrollIntoView({ block: 'start' });
  }
  function drawPick() { if (S.view === 'pick') draw(); }
  phone.addEventListener?.('change', () => { if (S.view !== 'pick') draw(); });

  async function open(item, t) {
    if (item.fresh) {
      document.body.classList.remove('lh-open');
      return openFlop(item.deal.solve, item.spot, t.d.path, item.deal.hero, two(item.deal.cards[item.deal.hero]));
    }
    // a line means something else in another spot: the hand stays here then
    const st = item.src === 'mine' ? null : await api.status().catch(() => null);
    if (st && !sameSpot(item, st)) return toast('This hand was dealt from another spot than the one that is open now. Open its spot again to see it in Browse.', true);
    document.body.classList.remove('lh-open');
    if (item.src === 'mine') openInMyHands(item.row.session, item.row.hand.id, item.k);
    else openLine(t.d.path, item.deal.hero, two(item.deal.cards[item.deal.hero]));
  }

  const DO = {
    set: (k, v) => { S.form[k] = JSON.parse(v); put(FORM_KEY, S.form); draw(); },
    tab: (_, v) => goTab(v),
    leak: (_, v) => startLeak(S.leaks[+v]),
    mix: () => startLeak(null),
    all: () => { S.allLeaks = !S.allLeaks; draw(); },
    deal: startFlop, predeal: openGame,
    act: (_, v) => answer(+v),
    odds: () => { S.odds = !S.odds; draw(); },
    skip: next, go: goOn, again: tryAgain, end: finish,
    mine: () => open(S.review?.item || cur(), null),
    browse: () => open(S.review?.item || cur(), S.review?.t || turnOf(cur())),
    why: (_, v) => { S.review = sumOf(S.R).misses[+v]; draw(true); },
    back: () => { S.review = null; draw(true); },
    misses: () => startMisses(sumOf(S.R).misses),
    more: () => S.R.again(),
    pick: () => { S.view = 'pick'; S.R = null; draw(true); show(); },
  };
  el.addEventListener('click', e => {
    const fold = e.target.closest('[data-act="fold"]');
    if (fold) {
      const kind = fold.dataset.v;
      if (kind in S.fold) { S.fold[kind] = !S.fold[kind]; put(FOLD_KEY, S.fold); draw(); }
      return;
    }
    const b = e.target.closest('[data-p]');
    if (b && !b.disabled && b.tagName !== 'SELECT') DO[b.dataset.p]?.(b.dataset.k, b.dataset.v);
  });
  el.addEventListener('change', e => {
    if (e.target.dataset?.p === 'pick') { S.form[e.target.dataset.k] = e.target.value; put(FORM_KEY, S.form); if (e.target.dataset.k === 'line') draw(); }
  });
  document.addEventListener('keydown', e => {
    if (!shown() || S.view !== 'play' || e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
    if (e.target.closest?.('input, select, textarea')) return;
    const t = turnOf(cur()), key = pressed(e);
    if (key === ' ' || key === 'Enter') {
      if (e.target.closest?.('button, a')) return;   // the button itself takes it
      e.preventDefault();
      goOn();
    } else if (t && !t.g && !S.dealing && !S.err) {
      const b = buttonsOf(t.lead, t.d).find(x => x.key === key);
      if (b) { e.preventDefault(); answer(b.i); }
    }
  });

  /** The tab was opened. */
  async function show() {
    draw();
    if (S.view !== 'pick') return;
    await readLevel();
    readSolves(); readRounds(); readHands(); reads.load();
  }
  /** Another tab was opened. */
  function hide() {
    clearTimeout(readSolves.timer);
    document.body.classList.remove('lh-open');
  }
  return { show, hide, drill };
}
