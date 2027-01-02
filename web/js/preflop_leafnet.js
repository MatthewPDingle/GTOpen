// How a Preflop Lab game values flops, and which leaf nets it uses. There is
// no switch and no picker: a new game uses learned flop values with the
// shipped default net, with or without tournament payouts, and prices flops
// three players see with the three-player net (`leaf_net_3p`). With payouts,
// the payout net (`leaf_net_icm`) also corrects the flops two players see for
// prizes and bounties. A loaded game keeps what it was solved with, so a
// re-solve of an old save prices it as before. (Through the API a game can
// still ask for the simple estimate alone, `realization: "balanced"`, or
// name another net in `leaf_net`, e.g. one from the leaf-net harness.)

/** The first shipped net: what a game that names no net was solved with. */
export const FIRST_NET = 'v1';
/** The net a new game uses. */
export const DEFAULT_NET = 'v4';

/** The three-player net a new game uses (cache/leaf_net_3p_v1.bin). */
export const DEFAULT_NET_3P = 'v1';
/** The first server level that knows `leaf_net_3p`: an older program would
 *  ignore it and build the game with three-player flops checked down. */
export const NET_3P_LEVEL = 29;
/** The first one that takes it in a tournament game, and the stack-off rate
 *  that goes with it (preflop_icm.js): older ones refuse such a game. */
export const NET_3P_PRIZES_LEVEL = 55;

/** The payout net a new tournament game uses (cache/leaf_net_icm_v1.bin). */
export const DEFAULT_NET_ICM = 'v1';
/** The first server level that knows `leaf_net_icm`: an older program would
 *  ignore it and build the game without the correction. */
export const NET_ICM_LEVEL = 38;

/** The value model of a game built from the form: learned flop values. */
export const NEW_GAME_MODEL = 'leafnet';
/** The tooltip of the tag that says how a built or loaded game values flops:
 *  `model` is its value model, `icm` whether it has tournament payouts,
 *  `three` whether the three-player net prices its three-player flops,
 *  `prizes` whether the payout net corrects its flops. */
export function valueTip(model, icm, three = false, prizes = false) {
  if (model === 'leafnet') {
    return 'Each hand is valued by how it plays after the flop, using the leaf net: a neural net trained on many thousands of real flop solves. ' +
      (three
        ? 'It covers flops with two players, and a second net trained on solved three-player flops covers flops with three. Flops with four or more players are valued as if everyone checked to showdown. '
        : 'It covers flops with two players. Flops with more players are valued as if everyone checked to showdown. ') +
      'Close decisions are the least reliable.' +
      (!icm ? ''
        : prizes
          ? ` GTOpen turns ${three ? 'their answers' : 'its answer'} into prize money. A ${three ? 'third' : 'second'} net, trained on two-player flops solved for prizes and bounties, corrects that step for them.`
          : ` The ${three ? 'nets' : 'net'} learned from flops played for chips. GTOpen turns ${three ? 'their answers' : 'its answer'} into prize money, counting the risk to the stacks still behind.`);
  }
  return 'This game was solved with a simpler estimate, not the leaf net. RE-SOLVE continues it as it is. BUILD GAME starts a game with learned flop values.';
}
/** Engine fields for a net: none when learned values are off. v1 stays
 *  unnamed, as in every game saved before a second net shipped. */
export const netConfig = (on, id) => (on && id && id !== FIRST_NET ? { leaf_net: id } : {});
/** The net for a game: its own when it uses learned values (no name means
 *  v1), else the default. */
export const netOf = cfg =>
  (cfg?.realization === 'leafnet' ? (cfg.leaf_net || FIRST_NET) : DEFAULT_NET);

/** Engine field for the three-player net: none without learned values. */
export const net3Config = (on, id) => (on && id ? { leaf_net_3p: id } : {});
/** The three-player net for a game: a game with learned values keeps its own
 *  (none for every game from before it shipped), anything else gets the
 *  default, as a new game would. */
export const net3Of = cfg =>
  (cfg?.realization === 'leafnet' ? (cfg.leaf_net_3p || null) : DEFAULT_NET_3P);

/** Engine field for the payout net: only with learned values and tournament
 *  payouts (`icm`, the engine's settings), at the stack-off rate it was
 *  trained with. The solver leaves it out at any other rate. */
export const netIcmConfig = (on, id, icm) =>
  (on && id && icm && (icm.stack_off ?? 0.4) === 0.4 ? { leaf_net_icm: id } : {});
/** The payout net for a game: a tournament game with learned values keeps
 *  its own (none for every game from before it shipped), anything else gets
 *  the default. */
export const netIcmOf = cfg =>
  (cfg?.realization === 'leafnet' && cfg.icm ? (cfg.leaf_net_icm || null) : DEFAULT_NET_ICM);

/** Tracks the nets of the game on the form. */
export function createLeafNet() {
  let net = DEFAULT_NET;
  let net3 = DEFAULT_NET_3P;
  let netIcm = DEFAULT_NET_ICM;
  let known3 = false; // whether the running server knows `leaf_net_3p`
  let known3Icm = false; // and takes it with tournament payouts
  let knownIcm = false; // and `leaf_net_icm`
  return {
    // fields for the engine config; `on` is whether this game uses learned
    // values, `icm` its tournament payouts, if it has any
    config: (on, icm = null) => ({
      ...netConfig(on, net),
      ...((icm ? known3Icm : known3) ? net3Config(on, net3) : {}),
      ...(knownIcm ? netIcmConfig(on, netIcm, icm) : {}),
    }),
    // whether the game on the form has the three-player net, where the server takes it
    three: () => !!net3,
    // whether a new game of this kind would be valued by the same nets
    // (heads-up there is no flop with three players)
    today: (players, icm = null) => net === DEFAULT_NET
      && (players < 3 || !(icm ? known3Icm : known3) || net3 === DEFAULT_NET_3P)
      && (!icm || !knownIcm || netIcm === DEFAULT_NET_ICM),
    // a loaded game keeps its nets; no game (a fresh scenario) goes back to the defaults
    load(cfg) {
      net = netOf(cfg);
      net3 = net3Of(cfg);
      netIcm = netIcmOf(cfg);
      if (cfg?.leaf_net_3p) known3 = true; // its server built it
      if (cfg?.leaf_net_3p && cfg.icm) known3Icm = true;
      if (cfg?.leaf_net_icm) knownIcm = true;
    },
    // what the running server can do (GET /api/version; null: no reply)
    server(info) {
      known3 = (info?.server_level ?? 0) >= NET_3P_LEVEL;
      known3Icm = (info?.server_level ?? 0) >= NET_3P_PRIZES_LEVEL;
      knownIcm = (info?.server_level ?? 0) >= NET_ICM_LEVEL;
    },
  };
}
