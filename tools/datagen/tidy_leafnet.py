"""Remove unused hidden units from a GTOLEAF1 net.

    python tools/datagen/tidy_leafnet.py trained.bin compact.bin

Keep the training file. Only the layer sizes, weights and biases change.
"""
import argparse
from pathlib import Path

import numpy as np

import leafnet_io


def tidy_member(weights, biases, mu, sd, *, clean_mu=False):
    """Member::tidy in crates/solver/src/preflop/leafnet.rs, in input-major order."""
    def clean(a):
        return np.where(np.abs(a) < np.finfo(np.float32).tiny, np.float32(0), a)

    w, b = list(map(clean, weights)), list(map(clean, biases))
    if clean_mu and mu.size:
        mu = clean(mu)
    while True:
        removed = False
        for k in reversed(range(len(w) - 1)):
            # A positive bias can feed the next layer even without any inputs.
            read = np.any(w[k + 1], axis=1)
            fed = np.any(w[k], axis=0) | (b[k] > 0)
            keep = read & fed
            # Keep one disconnected unit for the CUDA grid, without keeping
            # any of its neighbours alive.
            if keep.size and not keep.any():
                keep[0] = True
                removed |= bool(w[k].any() or w[k + 1].any())
                w[k].fill(0)
                w[k + 1].fill(0)
            if keep.all():
                continue
            w[k] = w[k][:, keep]
            b[k] = b[k][keep]
            w[k + 1] = w[k + 1][keep, :]
            removed = True
        if not removed:
            return w, b, mu, sd


def tidy(source, dest):
    header, members = leafnet_io.read_members(source, payout_parts=True)
    clean_mu = header.get("players") == 3
    members = [tidy_member(*m, clean_mu=clean_mu) for m in members]
    sizes = [leafnet_io.layer_sizes(m[0]) for m in members]
    if "payout_nets" in header:
        # The payout kernel uses one width for every hidden layer of every member.
        if len({n for shape in sizes for n in shape[1:-1]}) != 1:
            raise ValueError("the tidied payout net would have unequal hidden widths on the GPU")
        for shape, hand, head in zip(header["payout_nets"], sizes[::2], sizes[1::2]):
            shape.update(hand=hand, head=head)
    else:
        header["sizes"] = sizes[0]
        if "ensemble" in header:
            header["ensemble"] = sizes
    leafnet_io._write(dest, header, members)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    if args.source.resolve() == args.dest.resolve():
        parser.error("choose a separate file for the compact net")
    tidy(args.source, args.dest)
