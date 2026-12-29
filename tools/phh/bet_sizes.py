#!/usr/bin/env python3
"""How often players fold to a bet, by its size, in the PHH dataset (see
analyze_phh.py for the source and its license).

For every decision after the flop that faces a bet or a raise, this counts
fold / call / raise by street, by how many players are left, by what is faced
(a bet, a raise of the player's own bet, or a raise they had not bet into) and
by the size, measured as the chips the bettor risks against the pot they win
(`x`: 0.5 is a half-pot bet; a raise counts what the raiser adds against the
pot before it). A bet bigger than the caller's stack counts as their stack.

In those terms the size at which a bluff breaks even is fold = x / (1 + x), so
log-odds(fold) = ln(x). The fit is log-odds(fold) = a + k * ln(x): k = 1 is a
player whose folds follow the size like that, k = 0 one who does not look at
the size at all.

Usage: python bet_sizes.py <zip-or-dir> [--filter 25NLH,50NLH] [--procs N]
           [--limit N] [--max-files N] [--out bet_sizes.json]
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

# upper ends of the size bins, as x
BINS = [0.15, 0.28, 0.38, 0.45, 0.55, 0.62, 0.70, 0.80, 0.92, 1.08, 1.35, 1.75, 2.5, 4.0, 1e9]
STREETS = ('flop', 'turn', 'river')


def bin_of(x):
    for i, top in enumerate(BINS):
        if x <= top:
            return i
    return len(BINS) - 1


def replay(h, pool, players):
    """Count one hand into `pool` and, per player, into `players`."""
    if h.get('variant') != 'NT':
        return False
    stacks = h.get('starting_stacks') or []
    blinds = h.get('blinds_or_straddles') or []
    actions = h.get('actions') or []
    n = len(stacks)
    if n < 2 or len(blinds) != n or not actions:
        return False
    bb = float(h.get('min_bet') or 0)
    posted = [b for b in blinds if b > 0]
    if bb <= 0 or len(posted) != 2 or abs(max(posted) - bb) > 1e-9:
        return False
    antes = h.get('antes') or [0] * n
    if len(antes) != n:
        antes = [0] * n
    names = h.get('players') or [None] * n
    if len(names) != n:
        names = [None] * n
    # With two players the format lists blinds and antes the other way round:
    # player i posts entry "not i" (pokerkit, get_effective_blind_or_straddle).
    if n == 2:
        blinds, antes = blinds[::-1], antes[::-1]
    left = [float(s) - float(a) - float(b) for s, a, b in zip(stacks, antes, blinds)]
    put = [float(b) for b in blinds]
    pot = sum(put) + sum(float(a) for a in antes)
    folded = [False] * n
    vol = [False] * n
    raised = [False] * n
    street = 0                      # 0 before the flop, then 1 to 3
    high = bb
    x = 0.0                         # size of the last bet or raise
    risk = reward = 0.0
    base = 0.0                      # what its maker had in on the street before it
    maker = -1
    bets = 0                        # bets and raises on this street
    own = [False] * n               # has bet or raised on this street
    for a in actions:
        parts = a.split()
        if parts[0] == 'd':
            if parts[1] == 'db':
                street += 1
                put = [0.0] * n
                own = [False] * n
                high = 0.0
                bets = 0
                maker = -1
            continue
        m = re.match(r'p(\d+)', parts[0])
        if not m:
            continue
        p = int(m.group(1)) - 1
        if p < 0 or p >= n or folded[p]:
            continue
        act = parts[1]
        if act not in ('f', 'cc', 'cbr'):
            continue
        facing = high - put[p]
        if street > 0 and facing > 1e-9 and maker >= 0 and left[p] > 1e-9:
            # the part of the bet this player can call
            can = min(high, put[p] + left[p])
            eff = can - base
            if eff > 0 and reward > 0:
                x = eff / reward
                shove = facing >= left[p] - 1e-9
                live = sum(1 for q in range(n) if not folded[q])
                kind = 'bet' if bets == 1 else ('raised' if own[p] else 'cold')
                out = 'f' if act == 'f' else ('c' if act == 'cc' else 'r')
                b = bin_of(x)
                key = (STREETS[min(street, 3) - 1], kind, 2 if live == 2 else 3, 'allin' if shove else 'part', b)
                cell = pool[key]
                cell[out] += 1
                cell['x'] += math.log(x)
                if names[p] and live == 2 and kind != 'cold':
                    players[names[p]][(STREETS[min(street, 3) - 1], kind, b, out)] += 1
        if act == 'f':
            folded[p] = True
            continue
        if act == 'cc':
            add = min(max(facing, 0.0), left[p])
            if street == 0 and add > 1e-9:
                vol[p] = True
        else:
            to = float(parts[2])
            add = min(max(to - put[p], 0.0), left[p])
            base, reward = put[p], pot
            if put[p] + add > high + 1e-9:
                high = put[p] + add
                maker = p
                bets += 1
                own[p] = True
            if street == 0:
                vol[p] = True
                raised[p] = True
        put[p] += add
        left[p] -= add
        pot += add
    for i in range(n):
        if names[i]:
            c = players[names[i]]
            c['hands'] += 1
            c['vpip'] += vol[i]
            c['pfr'] += raised[i]
    return True


def work(job):
    src, member, limit = job
    pool = collections.defaultdict(collections.Counter)
    players = collections.defaultdict(collections.Counter)
    done = 0
    try:
        if member is None:
            with open(src, encoding='utf-8', errors='replace') as f:
                text = f.read()
        else:
            with zipfile.ZipFile(src) as z:
                text = z.read(member).decode('utf-8', errors='replace')
        for h in iter_hands_from_text(text):
            if replay(h, pool, players):
                done += 1
                if limit and done >= limit:
                    break
    except Exception as e:  # a bad file is left out
        print(f'{member or src}: {e}', file=sys.stderr)
    return dict(pool), {k: dict(v) for k, v in players.items()}, done


def kind_of(c):
    """The seven types of docs/player_types.md."""
    hands = c.get('hands', 0)
    if hands < 100:
        return None
    vpip, pfr = c.get('vpip', 0) / hands * 100, c.get('pfr', 0) / hands * 100
    hot = pfr / vpip if vpip else 0
    if vpip >= 48:
        return 'Maniac' if hot >= 0.5 else 'Whale'
    if vpip < 14:
        return 'Nit'
    if hot >= 0.6:
        return 'TAG' if vpip < 24 else 'LAG'
    return 'Tight-passive' if vpip < 24 else 'Loose-passive'


def fit(cells):
    """Weighted logistic fit of fold on ln(x): cells are (street, ln x, folds, n).
    One intercept per street, one slope. Returns ({street: a}, k, standard error of k)."""
    streets = sorted({c[0] for c in cells})
    dim = len(streets) + 1
    beta = [0.0] * dim
    for _ in range(60):
        g = [0.0] * dim
        hess = [[0.0] * dim for _ in range(dim)]
        for s, lx, folds, n in cells:
            v = [1.0 if s == t else 0.0 for t in streets] + [lx]
            z = sum(b * w for b, w in zip(beta, v))
            p = 1 / (1 + math.exp(-z))
            for i in range(dim):
                g[i] += (folds - n * p) * v[i]
                for j in range(dim):
                    hess[i][j] += n * p * (1 - p) * v[i] * v[j]
        step = solve(hess, g)
        beta = [b + d for b, d in zip(beta, step)]
        if max(abs(d) for d in step) < 1e-9:
            break
    unit = [0.0] * dim
    unit[-1] = 1.0
    se = math.sqrt(max(0.0, solve(hess, unit)[-1]))
    return dict(zip(streets, beta)), beta[-1], se


def solve(m, v):
    n = len(v)
    a = [row[:] + [v[i]] for i, row in enumerate(m)]
    for i in range(n):
        p = max(range(i, n), key=lambda r: abs(a[r][i]))
        a[i], a[p] = a[p], a[i]
        for r in range(n):
            if r != i:
                f = a[r][i] / a[i][i]
                for c in range(i, n + 1):
                    a[r][c] -= f * a[i][c]
    return [a[i][n] / a[i][i] for i in range(n)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('src')
    ap.add_argument('--filter', default='handhq')
    ap.add_argument('--procs', type=int, default=max(1, mp.cpu_count() - 2))
    ap.add_argument('--limit', type=int, default=0)
    ap.add_argument('--max-files', type=int, default=0)
    ap.add_argument('--out', default='bet_sizes.json')
    args = ap.parse_args()
    want = [w for w in args.filter.split(',') if w]
    if os.path.isdir(args.src):
        jobs = [(os.path.join(r, f), None, args.limit) for r, _, fs in os.walk(args.src) for f in fs
                if f.endswith(('.phh', '.phhs')) and any(w in os.path.join(r, f) for w in want)]
    else:
        with zipfile.ZipFile(args.src) as z:
            jobs = [(args.src, m, args.limit) for m in z.namelist()
                    if m.endswith(('.phh', '.phhs')) and any(w in m for w in want)]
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
        json.dump({
            'hands': hands, 'files': len(jobs), 'filter': args.filter, 'bins': BINS,
            'pool': [[*k, dict(v)] for k, v in pool.items()],
            'types': {t: [[k if isinstance(k, str) else list(k), v] for k, v in c.items()] for t, c in types.items()},
        }, f)
    report(args.out)


def report(path):
    with open(path) as f:
        d = json.load(f)
    print(f"{d['hands']:,} hands, {d['filter']}")
    pool = {tuple(k[:5]): k[5] for k in d['pool']}
    for kind in ('bet', 'raised', 'cold'):
        for live in (2, 3):
            for allin in ('part', 'allin'):
                rows = []
                for s in STREETS:
                    for b in range(len(BINS)):
                        c = pool.get((s, kind, live, allin, b))
                        if not c:
                            continue
                        n = c.get('f', 0) + c.get('c', 0) + c.get('r', 0)
                        if n >= 200:
                            rows.append((s, b, n, c.get('f', 0), c.get('c', 0), c.get('r', 0), c['x'] / n))
                if not rows:
                    continue
                print(f"\n== facing {'a bet' if kind == 'bet' else 'a raise of their own bet' if kind == 'raised' else 'a bet and a raise'}, "
                      f"{'two players' if live == 2 else 'three or more'}{', for all their chips' if allin == 'allin' else ''}")
                for s in STREETS:
                    line = [f'{math.exp(lx) * 100:.0f}%: {f / n * 100:.1f}/{c / n * 100:.1f}/{r / n * 100:.1f} ({n:,})'
                            for t, b, n, f, c, r, lx in rows if t == s]
                    if line:
                        print(f'{s:6}', ' | '.join(line))
                    cells = [(s, lx, f, n) for t, b, n, f, c, r, lx in rows if t == s and 0.15 < math.exp(lx) < 3]
                    if len(cells) > 2:
                        a, k, se = fit(cells)
                        tot = sum(c[3] for c in cells)
                        mean = sum(c[2] for c in cells) / tot
                        ref = math.exp((math.log(mean / (1 - mean)) - a[s]) / k) if abs(k) > 1e-6 else float('nan')
                        print(f'       k {k:.3f} +- {se:.3f}, average fold {mean * 100:.1f}% at {ref * 100:.0f}% of the pot')
                cells = [(t, lx, f, n) for t, b, n, f, c, r, lx in rows if 0.15 < math.exp(lx) < 3]
                if len(cells) > 4:
                    print(f'all    k {fit(cells)[1]:.3f}')
    for kind, title in (('bet', 'facing a bet'), ('raised', 'facing a raise of their own bet')):
        print(f'\n== by type, {title}, two players')
        for t, raw in sorted(d['types'].items()):
            c = {k if isinstance(k, str) else tuple(k): v for k, v in raw}
            cells, words = [], []
            for s in STREETS:
                tot = fold = up = 0
                for b in range(1, len(BINS) - 1):
                    f, call, r = (c.get((s, kind, b, o), 0) for o in 'fcr')
                    n = f + call + r
                    if n < 50:
                        continue
                    cells.append((s, math.log(math.sqrt(BINS[b - 1] * BINS[b])), f, n))
                    tot += n
                    fold += f
                    up += r
                if tot:
                    words.append(f'{s} {fold / tot * 100:.0f}, raise {up / tot * 100:.0f} ({tot:,})')
            if len(cells) < 6:
                continue
            a, k, se = fit(cells)
            at = '/'.join(f'{100 / (1 + math.exp(-(a[s] + k * math.log(0.6)))):.0f}' for s in STREETS if s in a)
            print(f"{t:14} {c['players']:6,} players, VPIP {c['vpip'] / c['hands'] * 100:.0f}: k {k:.2f} +- {se:.2f}, fold at 60% of the pot {at} | {' | '.join(words)}")


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--report':
        report(sys.argv[2])
    else:
        main()
