// Which scenario of the Preflop Lab's list a game comes from. A game does not
// keep the name of its scenario, and its settings come back written out: a
// stack for every seat, the 4-bet sizes where an empty box left them to the
// 3-bet's, 2.5 for "2.50". So the games are compared that two scenarios
// build, not what is in their boxes.
import { positionsFor } from './seat_names.js';
import { blindPosts, noBlinds } from './preflop_blinds.js';
import { straddleConfig } from './preflop_straddle.js';
import { coldCallConfig } from './preflop_cold_calls.js';
import { limpConfig } from './preflop_limps.js';
import { stacksConfig } from './preflop_stacks.js';
import { sizingConfig } from './preflop_sizing.js';
import { STACK_OFF, icmConfig } from './preflop_icm.js';
import { anteConfig } from './preflop_ante.js';
import { splashConfig } from './preflop_splash.js';
import { sideGameConfig } from './preflop_side_game.js';
import { jamConfig, scenarioJamPct } from './preflop_jam.js';
import { effectiveRakeType, rakeTypeConfig } from './preflop_rake.js';

const sizes = text => String(text ?? '').split(',').map(x => parseFloat(x)).filter(x => x > 0);

/** The engine's settings for a scenario, all but how hands are valued, which
 *  no scenario says. The same as the form builds (`config` in preflop_lab.js). */
export function scenarioConfig(s) {
  const positions = positionsFor(+s.players, !noBlinds(s));
  const stack = +s.stack || 100;
  const limps = limpConfig(positions, s);
  const icm = icmConfig(s.icm || {}, stack, positions, s.seatBounties);
  // a tournament has no rake, no splash pot and no side game
  const rakePct = icm ? 0 : +s.rakePct || 0;
  return {
    positions,
    posts: blindPosts(positions, s),
    ...straddleConfig(positions, s),
    ...stacksConfig(positions, s.seatStacks || {}, stack),
    ...anteConfig(s.ante, s.anteBy),
    ...(icm ? { icm } : { ...splashConfig(s.splash), ...sideGameConfig(s.sideGame, positions) }),
    ...limps,
    ...coldCallConfig(positions, s),
    open_raises: sizes(s.opens),
    raise_mults: sizes(s.mult),
    ...sizingConfig(positions, s.positionSizes || {}, String(s.laterMult ?? ''), String(s.mult ?? ''), { ...s, limps: limps.limp }),
    max_raises: +s.maxRaises || 1,
    add_allin: !!s.allin,
    ...jamConfig(scenarioJamPct(s)),
    rake_pct: rakePct,
    rake_cap: rakePct > 0 ? +s.rakeCap || 0 : 0,
    ...rakeTypeConfig(effectiveRakeType(s.rakeType, rakePct, !!icm)),
  };
}

/** A text that is the same for two scenarios that build the same game, or null
 *  when a box of this one cannot be read. */
export function scenarioGame(s) {
  try {
    const { icm, ...game } = scenarioConfig(s);
    // a third of a big blind is 0.333333 on the form
    return JSON.stringify({ ...game, icm: icm && { stack_off: STACK_OFF, ...icm } },
      (_, v) => (typeof v === 'number' ? +v.toPrecision(5) : v));
  } catch { return null; }
}
