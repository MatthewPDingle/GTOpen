import unittest
from collections import Counter, defaultdict

import analyze_phh
import bet_sizes


class BlindTests(unittest.TestCase):
    def test_limp_and_free_check(self):
        # PHH reverses the posts when two players are dealt in, even at
        # a larger table. With three players the entries are in seat order.
        for posts, sb, bb in [([1, 2], 2, 1), ([2, 1], 1, 2), ([1, 2, 0], 1, 2)]:
            with self.subTest(posts=posts):
                names = [f'p{i + 1}' for i in range(len(posts))]
                hand = dict(variant='NT', players=names, seat_count=6, min_bet=2,
                            starting_stacks=[100] * len(posts), blinds_or_straddles=posts,
                            actions=(['p3 f'] if len(posts) == 3 else [])
                            + [f'p{sb} cc', f'p{bb} cc'])
                stats, pool = defaultdict(analyze_phh.Acc), analyze_phh.Acc()
                self.assertTrue(analyze_phh.replay(hand, stats, pool, Counter()))
                self.assertEqual(pool.c['pre_pos', 'unopened', 'SB', '6m'], Counter(call=1))
                self.assertEqual(pool.c['pre_pos', 'bb_free', 'BB', '6m'], Counter(check=1))
                players = defaultdict(Counter)
                self.assertTrue(bet_sizes.replay(hand, defaultdict(Counter), players))
                for name in names:
                    self.assertEqual(players[name]['vpip'], int(name == f'p{sb}'))
                # the player types are measured at tables of three or more only
                if len(posts) == 2:
                    self.assertFalse(stats)
                    continue
                self.assertEqual(stats[f'p{sb}'].c['hand',]['limp'], 1)
                self.assertEqual(stats[f'p{bb}'].c['pre', 'bb_free', 'cold']['check'], 1)
                for name in names:
                    self.assertEqual(stats[name].c['hand',]['vpip'], int(name == f'p{sb}'))


if __name__ == '__main__':
    unittest.main()
