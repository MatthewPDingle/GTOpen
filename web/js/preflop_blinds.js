// A scenario's blinds. Older saved scenarios hold the stakes (2 and 5 for
// $2/$5); the form shows and saves every amount in bb (small blind 0.4, big
// blind 1). The engine always uses bb.
import { preflopOrder, straddlePosts } from './preflop_straddle.js';

export function blindSizes(scenario = {}) {
  return { smallBlind: Number(scenario.smallBlind ?? 1), bigBlind: Number(scenario.bigBlind ?? 2) };
}

/** The small blind in bb, as the form shows it. */
export function smallBlindBb(scenario = {}) {
  const { smallBlind, bigBlind } = blindSizes(scenario);
  return Math.round(smallBlind / bigBlind * 1e6) / 1e6;
}

export function blindPosts(positions, scenario) {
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
