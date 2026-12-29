// The bet and raise sizes of a spot for three or four players. They share one
// menu, or each seat has its own. A spot request carries the first as `sizes`
// (a row {bet, raise} per street). The second is a list of those rows for each
// seat, in the order they act: three players send it as `seat_sizes`, four as
// `sizes` too.

/** The server level that knows `seat_sizes`; an older one refuses the spot. */
export const SEAT_SIZES_LEVEL = 73;

const row = r => ({ bet: (r?.bet || '').trim(), raise: (r?.raise || '').trim() });

/** The menu of each seat, whichever form the request has. A street that is
 *  left out has no sizes, as the server takes it. */
export function seatMenus(spot) {
  const own = spot?.seat_sizes || (Array.isArray(spot?.sizes?.[0]) ? spot.sizes : null);
  return Array.from({ length: spot?.ranges?.length === 4 ? 4 : 3 }, (_, p) =>
    [0, 1, 2].map(st => row((own ? own[p] : spot?.sizes)?.[st])));
}

/** True when the seats do not all have the same sizes. */
export function menusDiffer(spot) {
  const [first, ...rest] = seatMenus(spot).map(m => JSON.stringify(m));
  return rest.some(m => m !== first);
}

/** The size fields of a request for three players: `sizes` is a menu for all,
 *  or one for each seat. Equal ones are the shared menu. It is the same game,
 *  and every server knows that form. */
export function sizeFields(sizes) {
  const menus = seatMenus({ sizes });
  return menusDiffer({ sizes }) ? { seat_sizes: menus } : { sizes: menus[0] };
}
