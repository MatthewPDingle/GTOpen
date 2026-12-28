"""The turn net: both ranges, the board and the pot in, a value for every hand of both players out.

Every hand is one row, so what the net learns about one hand it knows for all. A row starts with what the
hand is on this board and how it stands against the other range (`inputs`). In each block it then hears

- what its own range and the other range look like as a whole: the average of all rows, by weight, in
  several mixes the net picks itself (a learned histogram of each range);
- what the other range holds with each of its two cards, and its own range too: the hands that hold a card
  are averaged card by card. This is how a blocker counts.

Out comes the hand's value less its showdown equity (less rake), as a share of the pot. What both players win
together is the pot less the rake, so the net says only how much rake is still to come (nothing in a game
without rake) and both players' values are moved by the same amount until they add up (`adds_up`).

Suits have no names in the inputs, only how many cards of a suit the board and the hand have, so swapping
suits changes nothing.
"""

import numpy as np
import torch
from torch import nn

from spots import FULL, HANDS, HIGH, LOW, STRENGTHS

N_HAND = 33   # hand_table
N_SPOT = 18   # spot_table


def hand_table(board):
    """[n, 1326, N_HAND] (u1 / 12 where it counts ranks): what each hand is on this board, no ranges."""
    board = board.long()
    n, dev = len(board), board.device
    hi, lo = torch.as_tensor(HIGH, device=dev), torch.as_tensor(LOW, device=dev)
    rank, suit = board // 4, board % 4
    hr, lr, hs, ls = hi // 4, lo // 4, hi % 4, lo % 4
    count = torch.zeros(n, 13, device=dev).scatter_add_(1, rank, torch.ones(n, 4, device=dev))
    suits = torch.zeros(n, 4, device=dev).scatter_add_(1, suit, torch.ones(n, 4, device=dev))
    flop_suits = torch.zeros(n, 4, device=dev).scatter_add_(1, suit[:, :3], torch.ones(n, 3, device=dev))
    out = torch.zeros(n, HANDS, N_HAND, device=dev)
    out[..., 0], out[..., 1] = hr / 12, lr / 12
    out[..., 2], out[..., 3] = (hr == lr).float(), (hs == ls).float()
    out[..., 4], out[..., 5] = count[:, hr] / 3, count[:, lr] / 3          # board cards of its ranks
    out[..., 6], out[..., 7] = suits[:, hs] / 4, suits[:, ls] / 4          # board cards of its suits
    out[..., 8], out[..., 9] = flop_suits[:, hs] / 3, flop_suits[:, ls] / 3
    above = torch.flip(torch.cumsum(torch.flip(count, [1]), 1), [1]) - count
    out[..., 10], out[..., 11] = above[:, hr] / 4, above[:, lr] / 4        # board cards above each card
    # straights: the most ranks of hand and board inside one run of five that uses the hand; the board's own
    low_ace = lambda c: torch.cat([c[..., 12:], c], -1)                    # the ace also below the deuce
    has = low_ace((count > 0).float())
    mine = low_ace(torch.zeros(HANDS, 13, device=dev).scatter_(1, hr[:, None], 1.0).scatter_(1, lr[:, None], 1.0))
    runs = lambda c: c.unfold(-1, 5, 1).sum(-1)
    both = runs(torch.maximum(has[:, None], mine[None]))
    new = both - runs(has)[:, None]
    out[..., 12] = (both * (new > 0)).amax(-1) / 5
    out[..., 13] = ((both >= 4) & (new > 0)).sum(-1) / 4                   # how many such runs
    out[..., 14] = ((both >= 5) & (new > 0)).any(-1).float()
    # the hand's best suit: cards of it on hand and board
    out[..., 15] = torch.maximum(suits[:, hs] + 1 + (hs == ls), suits[:, ls] + 1 + (hs == ls)) / 6
    # the board alone
    top = torch.sort(rank, 1, descending=True).values
    out[..., 16:20] = (top / 12)[:, None]
    out[..., 20] = (suits.amax(1) / 4)[:, None]
    out[..., 21] = (flop_suits.amax(1) / 3)[:, None]
    out[..., 22] = (count.amax(1) / 4)[:, None]
    out[..., 23] = ((count >= 2).sum(1) / 2)[:, None]
    out[..., 24] = (runs(has).amax(-1) / 5)[:, None]
    out[..., 25] = (rank[:, 3] / 12)[:, None]                              # the turn card, as the newest one
    out[..., 26], out[..., 27] = (hr == rank[:, 3:]).float(), (lr == rank[:, 3:]).float()
    out[..., 28] = ((rank[:, 3:] >= rank[:, :3]).sum(1) / 3)[:, None]
    # how high its cards are among those of their suit still to come: the nut flush draw and its blockers
    held = torch.zeros(n, 52, device=dev).scatter_(1, board, 1.0)
    grid = held.view(n, 13, 4)
    over = (12 - torch.arange(13, device=dev))[None, :, None] - (grid.flip(1).cumsum(1).flip(1) - grid)
    over = over.reshape(n, 52)
    out[..., 29], out[..., 30] = over[:, hi] / 12, over[:, lo] / 12
    out[..., 31] = (suits[:, hs] >= 2).float() * (over[:, hi] == 0)
    out[..., 32] = (suits[:, ls] >= 2).float() * (over[:, lo] == 0)
    # a pair's two cards come in no order: the larger number first
    pair = hr == lr
    for a, b in ((6, 7), (8, 9), (29, 30), (31, 32)):
        x, y = out[:, pair, a], out[:, pair, b]
        out[:, pair, a], out[:, pair, b] = torch.maximum(x, y), torch.minimum(x, y)
    return out


def spot_table(pot, stack, rake, cap, lead):
    """[n, 2, N_SPOT]: the pot's numbers, for each player."""
    n, dev = len(pot), pot.device
    out = torch.zeros(n, 2, N_SPOT, device=dev)
    spr = stack / pot
    most = torch.minimum(rake * (pot + 2 * stack), cap) / pot              # the rake if all the money goes in
    now = torch.minimum(rake * pot, cap) / pot
    out[..., 0], out[..., 1] = torch.log1p(spr)[:, None], (spr / (1 + spr))[:, None]
    for i, at in enumerate((0.25, 0.75, 1.5, 3, 6, 12)):
        out[..., 2 + i] = torch.clamp(spr / at, max=1.0)[:, None]
    out[..., 8], out[..., 9], out[..., 10] = (10 * now)[:, None], (10 * most)[:, None], (10 * rake)[:, None]
    out[..., 11] = torch.clamp(cap / pot, max=1.0)[:, None]
    out[:, 1, 12] = 1.0                                                    # last to act
    out[..., 13] = lead.float()[:, None]
    out[:, 1, 14] = lead.float()
    out[:, 0, 15] = 1.0
    out[..., 16] = (spr < 0.5).float()[:, None]
    out[..., 17] = 1.0
    return out


class Spots:
    """The arrays of spots.py on the card (or in memory), whole; `batch` picks spots out of them."""

    def __init__(self, data, device, at=slice(None)):
        def put(array, kind):
            return torch.from_numpy(np.ascontiguousarray(array[at]).astype(kind)).to(device)
        self.board = put(data["board"], np.uint8)
        self.range = put(data["range"], np.int16)
        self.value = put(data["value"], np.float16)
        self.strength = torch.from_numpy((np.ascontiguousarray(data["strength"][at]) >> 1).astype(np.int16)).to(device)
        info = data["info"][at]
        self.info = np.array(info)
        self.spot = [torch.from_numpy(np.array(info[k])).to(device) for k in ("pot", "stack", "rake", "cap", "lead")]

    def __len__(self):
        return len(self.board)

    def batch(self, at):
        return Inputs(self, at)


class Inputs:
    """Some spots as the net reads them."""

    def __init__(self, spots, at):
        self.board = spots.board[at]
        weight = spots.range[at].float()
        self.fits = weight > 0                                             # the hand holds no board card
        self.weight = weight / FULL
        self.strength = spots.strength[at].float() / 32767
        self.value = torch.nan_to_num(spots.value[at].float())
        self.spot = [x[at] for x in spots.spot]


class Block(nn.Module):
    def __init__(self, d, looks):
        super().__init__()
        self.looks = looks
        self.norm = nn.LayerNorm(d)
        self.pick = nn.Linear(d, looks)
        self.tell = nn.Linear(d, d // 4)
        self.whole = nn.Linear(2 * looks * (d // 4), d)
        self.cards = nn.Linear(2 * (d // 4 + 1), d)
        self.mlp = nn.Sequential(nn.Linear(3 * d, 2 * d), nn.GELU(), nn.Linear(2 * d, d))

    def forward(self, h, share, by_card):
        x = self.norm(h)
        said = self.tell(x)                                                # [n, 2, 1326, d/4]
        # the whole of each range, in `looks` mixes; softplus keeps a mix an average
        mix = torch.nn.functional.softplus(self.pick(x)) * share[..., None]
        mix = mix / mix.sum(2, keepdim=True).clamp_min(1e-6)
        whole = torch.einsum("npkl,npkd->npld", mix, said).flatten(2)      # [n, 2, looks * d/4]
        whole = self.whole(torch.cat([whole, whole.flip(1)], -1))[:, :, None].expand_as(x)
        # card by card
        told = torch.cat([said * share[..., None], share[..., None]], -1)
        cards = torch.einsum("ck,npkd->npcd", by_card, told)               # [n, 2, 52, d/4 + 1]
        cards = 10 * torch.cat([cards, cards.flip(1)], -1)
        cards = self.cards(cards)
        blocks = cards[:, :, HIGH_T.to(h.device)] + cards[:, :, LOW_T.to(h.device)]
        return h + self.mlp(torch.cat([x, whole, blocks], -1))


HIGH_T, LOW_T = torch.as_tensor(HIGH), torch.as_tensor(LOW)


class TurnNet(nn.Module):
    def __init__(self, d=96, blocks=3, looks=8, adds_up=False):
        super().__init__()
        self.size = {"d": d, "blocks": blocks, "looks": looks, "adds_up": adds_up}
        self.enter = nn.Sequential(nn.Linear(N_HAND + N_SPOT + STRENGTHS + 3, d), nn.GELU(), nn.Linear(d, d))
        self.blocks = nn.ModuleList(Block(d, looks) for _ in range(blocks))
        self.leave = nn.Sequential(nn.LayerNorm(d), nn.Linear(d, d), nn.GELU(), nn.Linear(d, 1))
        self.more_rake = nn.Sequential(nn.LayerNorm(2 * d), nn.Linear(2 * d, 1)) if adds_up else None
        if adds_up:
            nn.init.zeros_(self.more_rake[1].weight)
            nn.init.constant_(self.more_rake[1].bias, 0.35)                # about the average
        by_card = torch.zeros(52, HANDS)
        by_card[HIGH_T, torch.arange(HANDS)] = 1.0
        by_card[LOW_T, torch.arange(HANDS)] = 1.0
        self.register_buffer("by_card", by_card, persistent=False)

    def forward(self, x):
        n = len(x.board)
        share = x.weight / x.weight.sum(2, keepdim=True).clamp_min(1e-9)
        rows = torch.cat([
            hand_table(x.board)[:, None].expand(n, 2, HANDS, N_HAND),
            spot_table(*x.spot)[:, :, None].expand(n, 2, HANDS, N_SPOT),
            x.strength,
            x.weight[..., None], torch.log10(x.weight.clamp_min(1e-4))[..., None] / 4,
            (x.weight.sum(2, keepdim=True) / 300).expand_as(x.weight)[..., None],
        ], -1)
        h = self.enter(rows)
        for block in self.blocks:
            h = block(h, share, self.by_card)
        value = self.leave(h)[..., 0].float() + check_down(x)
        if self.more_rake is None:
            return value
        kept, least = left_of_pot(x)
        range_ = (h * share[..., None]).sum(2).flatten(1)
        part = self.more_rake(range_)[:, 0].float()
        if not self.training:                                              # free while it trains: one held to 0 to 1
            part = part.clamp(0, 1)                                        # can get stuck at an end for good
        both = kept - (kept - least) * part
        with torch.autocast(value.device.type, enabled=False):
            met = x.weight * meets(x.weight, self.by_card)
            met = met / met.sum(2, keepdim=True).clamp_min(1e-9)
            return value + ((both - (met * value).sum((1, 2))) / 2)[:, None, None]


def meets(weight, by_card):
    """[n, 2, 1326]: how much of the other range each hand can meet, the hands that share a card left out."""
    other = weight.flip(1)
    held = torch.einsum("ck,npk->npc", by_card, other)                     # the other range's weight on each card
    high, low = HIGH_T.to(weight.device), LOW_T.to(weight.device)
    return (other.sum(2, keepdim=True) - held[:, :, high] - held[:, :, low] + other).clamp_min(0)


def left_of_pot(x):
    """What the pot leaves the players after rake: if no more money goes in, and if all of it does."""
    pot, stack, rake, cap, _ = x.spot
    return 1 - torch.minimum(rake * pot, cap) / pot, 1 - torch.minimum(rake * (pot + 2 * stack), cap) / pot


def check_down(x):
    """Each hand's value if nobody bets again: its equity of the pot less the rake."""
    return x.strength[..., 0] * left_of_pot(x)[0][:, None, None]
