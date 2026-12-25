#!/usr/bin/env python3
"""How often a player folds to a raise before the flop, by the raise's size.

Every decision that faces a raise before the flop is counted by
  - how the player came in: `cold` (nothing put in by choice), `limp`, `call`
    (called a raise before) or `raise` (made a raise before),
  - the level: how many raises there are so far (1 = facing an open, 2 = a 3-bet),
  - the seats: who faces it and who made it,
  - `q`, the price of a call: what it costs against the pot with the call in it,
    as if the raiser, the player and the blinds were alone. Players look at the
    size of the raise, not at the chips others left there: only this way pots
    with and without callers, and with one limper or three, fall on one line,
  - how much of the player's stack it asks for, and how many players called in between.
Usage: python raise_sizes.py <zip> [--filter _25NLH,_50NLH] [--procs N] [--out FILE]
       python raise_sizes.py --report FILE
"""
import argparse
import collections
import json
import math
import multiprocessing as mp
import os
import re
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyze_phh import iter_hands_from_text  # noqa: E402
from bet_sizes import fit, kind_of  # noqa: E402

BINS = [0.08, 0.11, 0.14, 0.17, 0.19, 0.21, 0.23, 0.25, 0.27, 0.29, 0.31, 0.33, 0.35, 0.37, 0.39, 0.41, 0.43, 0.45, 0.47, 1.0]
ACT = re.compile(r'p(\d+)')


def bin_of(x):
    for i, top in enumerate(BINS):
        if x <= top:
            return i
    return len(BINS) - 1


def seat_of(i, sb, bb, n):
    """BB, SB, else how many seats before the button: 0, 1, 2, 3+."""
    if i == bb:
        return 'BB'
    if i == sb:
        return 'SB'
    order = [(bb + k) % n for k in range(1, n)]
    order = [q for q in order if q != sb]
    back = len(order) - 1 - order.index(i)
    return str(min(back, 3))


def replay(h, pool, players):
    if h.get('variant') != 'NT':
        return False
    stacks = h.get('starting_stacks') or []
    blinds = h.get('blinds_or_straddles') or []
    actions = h.get('actions') or []
    n = len(stacks)
    if n < 2 or len(blinds) != n or not actions:
        return False
    bb = float(h.get('min_bet') or 0)
    posted = [(b, i) for i, b in enumerate(blinds) if b > 0]
    if bb <= 0 or len(posted) != 2 or abs(max(posted)[0] - bb) > 1e-9:
        return False
    antes = h.get('antes') or [0] * n
    if len(antes) != n:
        antes = [0] * n
    names = h.get('players') or [None] * n
    if len(names) != n:
        names = [None] * n
    if n == 2 and len(set(blinds)) == 2:
        # heads-up the button posts the small blind and p2 is the button, but
        # the files list the blinds small one first all the same
        blinds = sorted(blinds, reverse=True)
        posted = [(b, i) for i, b in enumerate(blinds)]
    bb_i, sb_i = max(posted)[1], min(posted)[1]
    if bb_i == sb_i:
        return False
    left = [float(s) - float(a) - float(b) for s, a, b in zip(stacks, antes, blinds)]
    start = [float(s) - float(a) for s, a in zip(stacks, antes)]
    put = [float(b) for b in blinds]
    # what is in the pot whoever plays
    dead = sum(put) + sum(float(a) for a in antes)
    folded = [False] * n
    came = ['cold'] * n
    vol = [False] * n
    raised = [False] * n
    high = bb
    level = 0
    maker = -1
    callers = 0
    limpers = 0
    for a in actions:
        parts = a.split()
        if parts[0] == 'd':
            if parts[1] == 'db':
                break
            continue
        m = ACT.match(parts[0])
        if not m or parts[1] not in ('f', 'cc', 'cbr'):
            continue
        p = int(m.group(1)) - 1
        if p < 0 or p >= n or folded[p]:
            continue
        act = parts[1]
        facing = high - put[p]
        if level >= 1 and p != maker and facing > 1e-9 and left[p] > 1e-9:
            can = min(high, start[p])
            call = can - put[p]
            # nobody plays for more than the player can lose
            there = put[p] + min(put[maker], can) + dead - sum(blinds[i] for i in (p, maker))
            if call > 0 and there > 0:
                x = call / (there + call)
                asks = 'all' if facing >= left[p] - 1e-9 else 'big' if high >= start[p] * 0.25 else 'small'
                out = 'f' if act == 'f' else 'c' if act == 'cc' else 'r'
                lv = min(level, 4)
                b = bin_of(x)
                key = (came[p], lv, seat_of(p, sb_i, bb_i, n), seat_of(maker, sb_i, bb_i, n), min(callers, 2), min(limpers, 3), asks, b)
                cell = pool[key]
                cell[out] += 1
                cell['lx'] += x
                cell['to'] += math.log(high / bb)
                if names[p] and asks == 'small':
                    players[names[p]][(came[p], lv, b, out)] += 1
        if act == 'f':
            folded[p] = True
            continue
        if act == 'cc':
            add = min(max(facing, 0.0), left[p])
            if add > 1e-9:
                vol[p] = True
                if level == 0:
                    limpers += 1
                    came[p] = 'limp'
                else:
                    callers += 1
                    came[p] = 'call'
        else:
            to = float(parts[2])
            add = min(max(to - put[p], 0.0), left[p])
            if put[p] + add > high + 1e-9:
                high = put[p] + add
                maker = p
                level += 1
                callers = 0
            vol[p] = raised[p] = True
            came[p] = 'raise'
        put[p] += add
        left[p] -= add
    for i in range(n):
        if names[i]:
            c = players[names[i]]
            c['hands'] += 1
            c['vpip'] += vol[i]
            c['pfr'] += raised[i]
    return True


def work(job):
    src, member = job
    pool = collections.defaultdict(collections.Counter)
    players = collections.defaultdict(collections.Counter)
    done = 0
    try:
        with zipfile.ZipFile(src) as z:
            text = z.read(member).decode('utf-8', errors='replace')
        for h in iter_hands_from_text(text):
            done += bool(replay(h, pool, players))
    except Exception as e:
        print(f'{member}: {e}', file=sys.stderr)
    return dict(pool), {k: dict(v) for k, v in players.items()}, done


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('src')
    ap.add_argument('--filter', default='_25NLH,_50NLH')
    ap.add_argument('--procs', type=int, default=2)
    ap.add_argument('--max-files', type=int, default=0)
    ap.add_argument('--out', default='raise_sizes.json')
    args = ap.parse_args()
    want = [w for w in args.filter.split(',') if w]
    with zipfile.ZipFile(args.src) as z:
        jobs = [(args.src, m) for m in z.namelist() if m.endswith(('.phh', '.phhs')) and any(w in m for w in want)]
    if args.max_files:
        jobs = jobs[::max(1, len(jobs) // args.max_files)][:args.max_files]
    pool = collections.defaultdict(collections.Counter)
    players = collections.defaultdict(collections.Counter)
    hands = 0
    with mp.Pool(args.procs) as p:
        for i, (pc, ppl, done) in enumerate(p.imap_unordered(work, jobs, chunksize=4)):
            hands += done
            for k, c in pc.items():
                pool[k].update(c)
            for k, c in ppl.items():
                players[k].update(c)
            if i % 200 == 0:
                print(f'{i + 1} of {len(jobs)} files, {hands:,} hands', file=sys.stderr, flush=True)
    types = collections.defaultdict(collections.Counter)
    for c in players.values():
        t = kind_of(c)
        if t:
            types[t]['players'] += 1
            types[t].update(c)
    with open(args.out, 'w') as f:
        json.dump({'hands': hands, 'filter': args.filter, 'pool': [[*k, dict(v)] for k, v in pool.items()],
                   'types': {t: [[k if isinstance(k, str) else list(k), v] for k, v in c.items()] for t, c in types.items()}}, f)
    report(args.out)


def table(title, cells):
    """cells: {bin: Counter}. One line of `x: fold/call/raise (n)`."""
    rows = []
    for b in sorted(cells):
        c = cells[b]
        n = c['f'] + c['c'] + c['r']
        if n >= 200:
            rows.append((c['lx'] / n, math.exp(c['to'] / n), c['f'] / n, c['c'] / n, c['r'] / n, n))
    if not rows:
        return
    tot = sum(r[5] for r in rows)
    print(f"\n{title}: fold {100 * sum(r[2] * r[5] for r in rows) / tot:.1f}, raise {100 * sum(r[4] * r[5] for r in rows) / tot:.1f} of {tot:,}")
    print('  ' + ' | '.join(f'{100 * x:.0f}% (to {to:.1f}): {100 * f:.0f}/{100 * c:.0f}/{100 * r:.0f} ({n:,})' for x, to, f, c, r, n in rows))


def report(path):
    with open(path) as f:
        d = json.load(f)
    print(f"{d['hands']:,} hands")
    pool = {tuple(k[:8]): collections.Counter(k[8]) for k in d['pool']}

    def gather(want):
        out = collections.defaultdict(collections.Counter)
        groups = collections.defaultdict(lambda: collections.defaultdict(collections.Counter))
        for (came, lv, own, by, callers, limpers, asks, b), c in pool.items():
            g = want(came, lv, own, by, callers, limpers, asks)
            if g is None:
                continue
            out[b].update(c)
            groups[g][b].update(c)
        return out, groups

    def say(title, want):
        cells, groups = gather(want)
        table(title, cells)
        fits = []
        for g, by_bin in groups.items():
            for b, c in by_bin.items():
                n = c['f'] + c['c'] + c['r']
                if n >= 30:
                    fits.append((str(g), c['lx'] / n, c['f'], n))
        if len({round(f[1], 3) for f in fits}) > 2:
            try:
                a, k, se = fit(fits)
            except ZeroDivisionError:
                return
            tot = sum(f[3] for f in fits)
            mean = sum(f[2] for f in fits) / tot
            # the price at which the fitted groups together fold their average
            lo, hi = 0.0, 1.0
            for _ in range(50):
                mid = (lo + hi) / 2
                got = sum(f[3] / (1 + math.exp(-(a[f[0]] + k * mid))) for f in fits) / tot
                lo, hi = (mid, hi) if got < mean else (lo, mid)
            print(f"  pace {k:.2f} +- {se:.2f} over {len(groups)} groups; the average fold, {100 * mean:.1f}%, is at {100 * lo:.1f}%")

    def seats(title, want, usual, pace, seat, level_of=None):
        """What each seat adds to the log odds of a fold, once the price is in:
        `usual` and `pace` as in price.rs, the level the average of these spots
        or of `level_of`."""
        def rows_of(want):
            cells = collections.defaultdict(collections.Counter)
            for k, c in pool.items():
                if want(*k[:7]):
                    cells[seat(k[2], k[3], k[5]), k[7]].update(c)
            return [(s, c['lx'] / n, c['f'], n) for (s, _), c in cells.items() if (n := c['f'] + c['c'] + c['r'])]
        rows, all_ = rows_of(want), rows_of(level_of or want)
        level = sum(r[2] for r in all_) / sum(r[3] for r in all_)
        out = []
        for s in sorted({r[0] for r in rows}):
            mine = [r for r in rows if r[0] == s]
            lo, hi = -4.0, 4.0
            for _ in range(50):
                mid = (lo + hi) / 2
                got = sum(n / (1 + (1 / level - 1) * math.exp(-pace * (x - usual) - mid)) for _, x, _, n in mine)
                lo, hi = (mid, hi) if got < sum(r[2] for r in mine) else (lo, mid)
            if sum(r[3] for r in mine) >= 1000:
                out.append(f"{s} {lo:+.2f} ({sum(r[3] for r in mine):,})")
        print(f"\n{title}: " + ' | '.join(out))

    rest = lambda own, by: (own, by)
    first = lambda came, lv, own, by, cal, lim, asks: came == 'cold' and lv == 1 and cal == 0 and lim == 0 and asks == 'small'
    seats('one raise, no money in, by who raised', first, 0.38, 7.5, lambda own, by, lim: by)
    seats('the same over limpers, by how many', lambda came, lv, own, by, cal, lim, asks: came == 'cold' and lv == 1 and cal == 0 and lim > 0 and asks == 'small', 0.38, 7.5, lambda own, by, lim: lim, first)
    seats('raised, facing a 3-bet, by the own seat', lambda came, lv, own, by, cal, lim, asks: came == 'raise' and lv == 2 and asks == 'small', 0.32, 15.0, lambda own, by, lim: own)
    say('facing an open, cold, no callers', lambda came, lv, own, by, cal, lim, asks: rest(own, by) if came == 'cold' and lv == 1 and cal == 0 and lim == 0 and asks == 'small' else None)
    for who in ('BB', 'SB', 'other'):
        say(f'  the same, {who}', lambda came, lv, own, by, cal, lim, asks: rest(own, by) if came == 'cold' and lv == 1 and cal == 0 and lim == 0 and asks == 'small' and (own == who or (who == 'other' and own not in ('BB', 'SB'))) else None)
    say('facing a raise over limpers, cold, no callers', lambda came, lv, own, by, cal, lim, asks: (own, by, lim) if came == 'cold' and lv == 1 and cal == 0 and lim > 0 and asks == 'small' else None)
    say('facing a raise with callers, cold', lambda came, lv, own, by, cal, lim, asks: (own, by, cal, lim) if came == 'cold' and lv == 1 and cal > 0 and asks == 'small' else None)
    say('limped, facing a raise, no callers', lambda came, lv, own, by, cal, lim, asks: (own, by, lim) if came == 'limp' and lv == 1 and cal == 0 and asks == 'small' else None)
    say('limped, facing a raise, with callers', lambda came, lv, own, by, cal, lim, asks: (own, by, cal, lim) if came == 'limp' and lv == 1 and cal > 0 and asks == 'small' else None)
    say('limped, facing a raise, callers or not', lambda came, lv, own, by, cal, lim, asks: (own, by, lim, cal) if came == 'limp' and lv == 1 and asks == 'small' else None)
    say('limped, facing a big raise', lambda came, lv, own, by, cal, lim, asks: (own, by, min(cal, 1), lim) if came == 'limp' and lv == 1 and asks == 'big' else None)
    for lv in (2, 3, 4):
        for asks in ('small', 'big', 'all'):
            say(f'raised, facing a {lv + 1}-bet, no callers, {asks}', lambda came, l, own, by, cal, lim, a: rest(own, by) if came == 'raise' and l == lv and cal == 0 and a == asks else None)
        say(f'raised, facing a {lv + 1}-bet, callers or not, small', lambda came, l, own, by, cal, lim, a: (own, by, cal) if came == 'raise' and l == lv and a == 'small' else None)
        say(f'raised, facing a {lv + 1}-bet, with callers, small', lambda came, l, own, by, cal, lim, a: rest(own, by) if came == 'raise' and l == lv and cal > 0 and a == 'small' else None)
        say(f'limped, facing a {lv + 1}-bet, small', lambda came, l, own, by, cal, lim, a: (own, by, min(cal, 1)) if came == 'limp' and l == lv and a == 'small' else None)
        say(f'called, facing a {lv + 1}-bet, small', lambda came, l, own, by, cal, lim, a: (own, by, min(cal, 1)) if came == 'call' and l == lv and a == 'small' else None)
        say(f'called, facing a {lv + 1}-bet, big', lambda came, l, own, by, cal, lim, a: (own, by, min(cal, 1)) if came == 'call' and l == lv and a == 'big' else None)
        say(f'cold, facing a {lv + 1}-bet, small', lambda came, l, own, by, cal, lim, a: (own, by, min(cal, 1)) if came == 'cold' and l == lv and a == 'small' else None)
    print('\nby type (under a quarter of the stack)')
    for t, raw in sorted(d['types'].items()):
        c = {k if isinstance(k, str) else tuple(k): v for k, v in raw}
        for came, lv, name in (('cold', 1, 'open, cold'), ('limp', 1, 'raise after limping'), ('raise', 2, '3-bet, raised'), ('raise', 3, '4-bet, raised'), ('call', 2, '3-bet, called')):
            cells, tot, fold, up = [], 0, 0, 0
            for b in range(len(BINS)):
                f, call, r = (c.get((came, lv, b, o), 0) for o in 'fcr')
                n = f + call + r
                if n < 40:
                    continue
                lo = BINS[b - 1] if b else 0.05
                hi = BINS[b] if b < len(BINS) - 1 else 0.49
                cells.append((0, (lo + hi) / 2, f, n))
                tot += n
                fold += f
                up += r
            if len(cells) > 2:
                a, k, se = fit(cells)
                print(f"{t:14} {name:20}: fold {100 * fold / tot:.0f}, raise {100 * up / tot:.0f} of {tot:,}, pace {k:.2f} +- {se:.2f}")


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--report':
        report(sys.argv[2])
    else:
        main()
