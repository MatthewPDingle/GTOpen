// A scenario's blinds. Older saved scenarios hold the stakes (2 and 5 for
// $2/$5); the form shows and saves every amount in bb (small blind 0.4, big
// blind 1). The engine always uses bb.
//
// A table where nobody posts a blind and everyone antes has `blinds: 'none'`
// in its scenario; a scenario without the field has both blinds. Its game is
// the ordinary one with every post 0, so the engine needs nothing new.
import { preflopOrder, straddlePosts } from './preflop_straddle.js';

/** True for a scenario without blinds. */
export const noBlinds = scenario => scenario?.blinds === 'none';

/** True for a built or loaded game without blinds. Two players always have
 *  them here: without posts the engine seats the first to act before the flop
 *  last after it, which is right for a small blind on the button only. */
export const gameWithoutBlinds = cfg => cfg?.posts?.length > 2 && cfg.posts.every(p => p === 0);

export function blindSizes(scenario = {}) {
  return { smallBlind: Number(scenario.smallBlind ?? 1), bigBlind: Number(scenario.bigBlind ?? 2) };
}

/** The small blind in bb, as the form shows it. */
export function smallBlindBb(scenario = {}) {
  const { smallBlind, bigBlind } = blindSizes(scenario);
  return Math.round(smallBlind / bigBlind * 1e6) / 1e6;
}

export function blindPosts(positions, scenario) {
  if (noBlinds(scenario)) {
    if (positions.length < 3) throw new Error('A game without blinds needs 3 or more players.');
    return positions.map(() => 0);
  }
  const { smallBlind, bigBlind } = blindSizes(scenario);
  if (!Number.isFinite(smallBlind) || !Number.isFinite(bigBlind) ||
      smallBlind <= 0 || bigBlind <= 0 || smallBlind > bigBlind) {
    throw new Error('Blinds must be positive, with the small blind no larger than the big blind.');
  }
  const posts = positions.map(p => p === 'SB' ? smallBlind / bigBlind : p === 'BB' ? 1 : 0);
  return straddlePosts(positions, scenario, posts);
}

/** The seat that wins the blinds when nobody enters: the last to act. */
export function unraisedWinner(config, positions) {
  if (config?.straddle) return preflopOrder({ positions, ...config }).at(-1);
  return config?.utg_straddle ? 0 : positions.indexOf('BB');
}
