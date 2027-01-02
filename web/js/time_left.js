// About how long something still takes, in words.

/** About how long is left, in words. */
export function timeLeft(seconds) {
  if (!(seconds > 0)) return '';
  if (seconds < 50) return 'under a minute left';
  if (seconds < 90) return 'about a minute left';
  if (seconds < 3600 * 1.5) return `about ${Math.round(seconds / 60)} min left`;
  return `about ${(seconds / 3600).toFixed(1)} hours left`;
}

/** The tip where a running solve says it. */
export const LEFT_TIP = 'About how long until the solve ends by itself: a guess from how it has gone so far. ' +
  'It can be wrong by a third or more, and changes when the computer gets busier.';

/** The same for a running solve, from its status; '' while nobody can say
 *  (the first accuracy checks, a solve that is being stopped, an older
 *  server). The server guesses it from how the solve went so far
 *  (crates/server/src/time_left.rs), so from ten minutes on it is given in
 *  steps of five minutes, and from an hour on in half hours. */
export function solveLeft(st, stopping = false) {
  if (st?.state !== 'running' || stopping || !Number.isFinite(st.left_secs)) return '';
  if (st.left_secs < 50) return timeLeft(1);
  const min = st.left_secs / 60;
  const step = min < 10 ? 1 : min < 57.5 ? 5 : 30;
  return timeLeft(60 * Math.max(step * Math.round(min / step), 1));
}
