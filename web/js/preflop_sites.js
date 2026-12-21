// The no-limit hold'em cash tables of the biggest online poker sites, as
// built-in Preflop Lab scenarios: one per stake, with the site's own rake.
//
// Which sites: the five with the most cash players besides CoinPoker in
// November 2026 (SharkScope's seven-day and thirty-day averages agree on the
// first three and swap iPoker and Winamax). The rake of each is copied from
// the site's own rake page as it read in December 2026, in the site's money;
// the scenario's cap is that amount in big blinds. A row is
//   [stake, small blind, big blind, rake %, cap with five or more players dealt in]
// and a table of the site may add a straddle and an ante (in bb).
//
// The raise sizes, the 33% jam rule and the limps are one set for every site:
// the ones chosen for the CoinPoker scenarios. They are a study set-up, not a
// rule of any site. A site's table may change one of them (WPT Global).

const SIZES = {
  mult: '3', maxRaises: 4, jamPct: 33,
  callerMoney: true, multOop: '3.5', laterMult: '3', laterOop: '3.5',
  limp: true, allin: true,
};
// Six seats, 100 bb, opens of 2 bb: the usual online table.
const SIX_MAX = { players: 6, stack: 100, opens: '2' };

// CoinPoker charges an ante from NL25 up: every seat pays 0.24 bb ($0.06 at
// $0.10/$0.25, seen at the table in December 2026; it was $0.04 in the
// spring. NL50 and up are taken to follow the same share and are not
// confirmed).
const COINPOKER_ANTE = 0.24;

export const SITES = [
  {
    // 5% at every stake; caps as listed after the October 2026 increase. A
    // pot that ends before the flop is raked only after a 3-bet, which is the
    // rule the form calls GG Network.
    site: 'CoinPoker', table: SIX_MAX, rakeType: 'gg',
    rows: [
      ['NL2', 0.01, 0.02, 5, 0.2], ['NL5', 0.02, 0.05, 5, 0.5], ['NL10', 0.05, 0.1, 5, 1],
      ['NL25', 0.1, 0.25, 5, 2, COINPOKER_ANTE], ['NL50', 0.25, 0.5, 5, 4, COINPOKER_ANTE],
      ['NL100', 0.5, 1, 5, 5, COINPOKER_ANTE], ['NL200', 1, 2, 5, 6, COINPOKER_ANTE],
      ['NL500', 2, 5, 5, 8, COINPOKER_ANTE],
    ],
  },
  {
    // ggpoker.com, "6-Max No Limit Hold'em". The six-seat tables have no
    // ante (the nine-seat ones do, about 0.2 bb). From $2/$5 the site gives
    // the cap in big blinds (1.6 and 1).
    site: 'GGPoker', table: SIX_MAX, rakeType: 'gg',
    rows: [
      ['NL2', 0.01, 0.02, 5, 0.2], ['NL5', 0.02, 0.05, 5, 0.5], ['NL10', 0.05, 0.1, 5, 1],
      ['NL25', 0.1, 0.25, 5, 2], ['NL50', 0.25, 0.5, 5, 4], ['NL100', 0.5, 1, 5, 5],
      ['NL200', 1, 2, 5, 6], ['NL500', 2, 5, 5, 8], ['NL1000', 5, 10, 5, 10],
    ],
  },
  {
    // pokerstars.com, "US Dollar Ring Games, No Limit and Pot Limit". These
    // are the ordinary tables; Zoom charges less at the three lowest stakes
    // (3.5% / 4.15% / 4.5%, caps $0.30 / $1 / $1.50).
    site: 'PokerStars', table: SIX_MAX,
    rows: [
      ['NL2', 0.01, 0.02, 5, 1], ['NL5', 0.02, 0.05, 5, 1], ['NL10', 0.05, 0.1, 5, 1],
      ['NL25', 0.1, 0.25, 4.5, 2], ['NL50', 0.25, 0.5, 5, 2], ['NL100', 0.5, 1, 5, 2.5],
      ['NL200', 1, 2, 5, 2.75], ['NL500', 2.5, 5, 5, 3], ['NL1000', 5, 10, 4.5, 3],
    ],
  },
  {
    // wptglobal.com, "USD Hold'em Cash Games". Its usual table has eight
    // seats, a straddle of 2 bb that the first seat must post, and an ante of
    // one small blind from every seat. Buy-ins run from 100 to 1,000 bb; 100
    // bb is this file's choice, like the other sites. The open is twice the
    // straddle, as the other sites' is twice the big blind. Limps are off
    // only to keep the game a size any computer solves: eight seats with
    // limps and these raises are 2.8 million nodes (about 5 GB), without
    // them 180,000.
    site: 'WPT Global', table: { players: 8, stack: 100, opens: '4', straddle: 2, limp: false },
    rows: [
      ['NL5', 0.02, 0.05, 4, 0.3, 0.4], ['NL10', 0.05, 0.1, 4, 0.6, 0.5], ['NL20', 0.1, 0.2, 4, 1.2, 0.5],
      ['NL50', 0.2, 0.5, 4, 2, 0.4], ['NL100', 0.5, 1, 4, 4, 0.5], ['NL200', 1, 2, 4, 8, 0.5],
      ['NL400', 2, 4, 4, 8, 0.5], ['NL600', 3, 6, 4, 12, 0.5], ['NL1000', 5, 10, 4, 20, 0.5],
    ],
  },
  {
    // The iPoker network's rake as RedStar, one of its rooms, lists it, in
    // euros: 1 cent for each 15 cents in the pot at the lowest stakes (6.67%),
    // 1 for each 20 above.
    site: 'iPoker', table: SIX_MAX,
    rows: [
      ['NL2', 0.01, 0.02, 6.67, 0.5], ['NL5', 0.02, 0.05, 6.67, 0.5], ['NL10', 0.05, 0.1, 6.67, 2],
      ['NL20', 0.1, 0.2, 5, 2], ['NL50', 0.25, 0.5, 5, 3], ['NL100', 0.5, 1, 5, 4],
      ['NL200', 1, 2, 5, 4], ['NL400', 2, 4, 5, 4], ['NL1000', 5, 10, 5, 4],
    ],
  },
  {
    // winamax.fr, "Le rake", in euros: 5.75% after the flop at every stake.
    // Every table has six seats.
    site: 'Winamax', table: SIX_MAX,
    rows: [
      ['NL2', 0.01, 0.02, 5.75, 0.4], ['NL5', 0.02, 0.05, 5.75, 1], ['NL10', 0.05, 0.1, 5.75, 1.5],
      ['NL25', 0.1, 0.25, 5.75, 2.5], ['NL50', 0.25, 0.5, 5.75, 3], ['NL100', 0.5, 1, 5.75, 3],
      ['NL200', 1, 2, 5.75, 3], ['NL500', 2.5, 5, 5.75, 3], ['NL1000', 5, 10, 5.75, 3],
    ],
  },
];

/** A cap in big blinds, free of the dust of dividing cents (0.2 / 0.02). */
export const capInBb = (cap, bigBlind) => Math.round(cap / bigBlind * 1e4) / 1e4;

/** A number as a name shows it: two decimals at most, no trailing zeros. */
const short = x => String(Math.round(x * 100) / 100);

/** One site's scenarios, in the shape the Preflop Lab's built-ins have. */
export function siteScenarios({ site, table, rakeType, rows }) {
  return rows.map(([stake, smallBlind, bigBlind, rakePct, cap, ante = 0]) => {
    const rakeCap = capInBb(cap, bigBlind);
    return {
      name: `${site} ${stake} ${table.players}-max ${table.stack}bb: ${short(rakePct)}%, ${short(rakeCap)} cap rake`,
      site, smallBlind, bigBlind,
      ...SIZES, ...table,
      ante, rakePct, rakeCap,
      ...(rakeType ? { rakeType } : {}),
    };
  });
}

/** Every site's scenarios, site by site in the order of `SITES`. */
export const SITE_SCENARIOS = SITES.flatMap(siteScenarios);
