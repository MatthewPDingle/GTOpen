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
                stats = defaultdict(analyze_phh.Acc)
                self.assertTrue(analyze_phh.replay(hand, stats, analyze_phh.Acc(), Counter()))
                self.assertEqual(stats[f'p{sb}'].c['hand',]['limp'], 1)
                self.assertEqual(stats[f'p{bb}'].c['pre', 'bb_free', 'cold']['check'], 1)
                players = defaultdict(Counter)
                self.assertTrue(bet_sizes.replay(hand, defaultdict(Counter), players))
                for name in names:
                    expected = int(name == f'p{sb}')
                    self.assertEqual(stats[name].c['hand',]['vpip'], expected)
                    self.assertEqual(players[name]['vpip'], expected)


if __name__ == '__main__':
    unittest.main()
