// The Preflop Lab's splash pot: money the card room adds to the pot before
// the cards are dealt, in bb. Nobody pays it, the winner of the hand takes
// it. A game without one builds the config it always did (no `splash` key),
// and a scenario saved before the box existed has no `splash` and reads as 0.
//
// Tournament payouts (ICM) cannot be combined with it: chips from outside the
// table would change every prize share, and the server refuses. While they
// are on the box shows 0, greyed, with the reason as its tooltip; the amount
// the user typed is kept and comes back when they are turned off.

export const SPLASH_ICM_TIP = 'No splash pot while tournament payouts are on. Turn them off to set one again.';

/** A splash in bb from a form value, a scenario or a game: 0 when there is none. */
export const splashAmount = value => {
  const v = Number(value);
  return Number.isFinite(v) && v > 0 ? v : 0;
};

/** Engine fields: nothing at all without a splash. */
export const splashConfig = value => {
  const a = splashAmount(value);
  return a > 0 ? { splash: a } : {};
};

/** Whether a game needs a GTOpen program that knows splash pots. */
export const usesSplash = cfg => splashAmount(cfg?.splash) > 0;

/** Whether a saved scenario's splash is the form's (`cur` is the form). */
export const sameSplash = (scenario, cur) => splashAmount(scenario?.splash) === splashAmount(cur?.splash);

/** The form's box. `input` is the number input inside its label. */
export function createSplashBox(input) {
  // the user's amount while tournament payouts hold the box at 0
  let kept = null;
  const label = () => input.closest?.('label') ?? null;
  return {
    /** The amount the user set, also while the box is held. */
    amount: () => splashAmount(kept ?? input.value),
    /** Fill the box from a scenario or a loaded game. */
    set(value) {
      const text = String(splashAmount(value));
      if (kept !== null) kept = text; else input.value = text;
    },
    /** Engine fields for the game on the form. */
    config: () => (kept !== null ? {} : splashConfig(input.value)),
    /** Grey the box at 0 while tournament payouts are on; give it back after. */
    hold(on) {
      const l = label();
      if (on && kept === null) {
        kept = input.value;
        input.value = '0';
        input.disabled = true;
        if (l) {
          l.classList.add('pfl-off');
          l.dataset.splashTip = l.dataset.tip ?? '';
          l.dataset.tip = SPLASH_ICM_TIP;
        }
      } else if (!on && kept !== null) {
        input.value = kept;
        kept = null;
        input.disabled = false;
        if (l) {
          l.classList.remove('pfl-off');
          if (l.dataset.splashTip) l.dataset.tip = l.dataset.splashTip;
          else delete l.dataset.tip;
          delete l.dataset.splashTip;
        }
      }
    },
  };
}
