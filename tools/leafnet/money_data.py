#!/usr/bin/env python3
"""Solve the games of money_games.mjs (or tools/stack_off/games.mjs) and their flops, for money.py.

    python tools/leafnet/money_data.py GAMES OUT --bench large_game_bench --solve-cli solve-cli

Every game is solved before the flop, its pots are written out with `datagen
leaves`, and the flops are solved for chips and for the money. While one game's
flops are on the card the next game is made ready, and both programs take turns
on it with everything else that uses it (gpu_turn.rs). Games are done in the
order of their names, a game that fails is named and skipped, and the same
command goes on where it stopped. A file named STOP in OUT ends it after the
game at hand.
"""

import argparse
import glob
import os
import queue
import subprocess
import sys
import threading
import time
import zlib


def make_ready(game, folder, args):
    """The game before the flop, then its pots' flops in folder/inputs.jsonl."""
    if os.path.exists(os.path.join(folder, "inputs.jsonl")):
        return
    os.makedirs(folder, exist_ok=True)
    save = os.path.abspath(os.path.join(folder, "game.gtop"))
    with open(os.path.join(folder, "log.txt"), "a", encoding="utf-8") as log:
        if not os.path.exists(save):
            # saved under another name first, so that a stopped solve is not taken for a finished one
            env = dict(os.environ, BENCH_SAVE=save + ".part", BENCH_LEAF_GPU="1")
            subprocess.run([args.bench, os.path.abspath(game), args.mode, str(args.rounds)], env=env, stdout=log, stderr=log, check=True)
            os.replace(save + ".part", save)
        seed = zlib.crc32(os.path.basename(folder).encode()) % 1_000_000
        subprocess.run([args.solve_cli, "datagen", "leaves", save, "--leaves", str(args.leaves), "--boards", str(args.boards), "--seed", str(seed), "--out", folder],
                       stdout=log, stderr=log, check=True)
    os.remove(save)


def solve(folder, args):
    with open(os.path.join(folder, "log.txt"), "a", encoding="utf-8") as log:
        subprocess.run([args.solve_cli, "datagen", "solve", folder, "--target", str(args.target)], stdout=log, stderr=log, check=True)
    with open(os.path.join(folder, "solved.jsonl"), encoding="utf-8") as f:
        return sum(1 for _ in f)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("games", help="folder with one .json per game")
    ap.add_argument("out")
    ap.add_argument("--bench", required=True, help="the example program large_game_bench, built with --features gpu")
    ap.add_argument("--solve-cli", required=True)
    ap.add_argument("--mode", default="auto", help="large_game_bench's MODE")
    ap.add_argument("--rounds", type=int, default=150)
    ap.add_argument("--leaves", type=int, default=20)
    ap.add_argument("--boards", type=int, default=3)
    ap.add_argument("--target", type=float, default=0.3)
    args = ap.parse_args()
    games = sorted(glob.glob(os.path.join(args.games, "*.json")))
    if not games:
        sys.exit(f"no games in {args.games}")
    ready, stop = queue.Queue(maxsize=1), os.path.join(args.out, "STOP")

    def lane():
        for game in games:
            if os.path.exists(stop):
                break
            folder = os.path.join(args.out, os.path.splitext(os.path.basename(game))[0])
            try:
                make_ready(game, folder, args)
            except (OSError, subprocess.CalledProcessError) as e:
                print(f"FAILED before the flop: {folder}: {e}", flush=True)
                continue
            ready.put(folder)
        ready.put(None)

    threading.Thread(target=lane, daemon=True).start()
    t0, flops, done, failed = time.time(), 0, 0, 0
    while (folder := ready.get()) is not None:
        if os.path.exists(stop):
            break
        try:
            flops += solve(folder, args)
            done += 1
            print(f"{done}/{len(games)} {os.path.basename(folder)}: {flops} flops, {(time.time() - t0) / 60:.0f} min", flush=True)
        except (OSError, subprocess.CalledProcessError) as e:
            failed += 1
            print(f"FAILED on the flop: {folder}: {e}", flush=True)
    print(f"end: {done} games, {flops} flops, {failed} failed on the flop", flush=True)


if __name__ == "__main__":
    main()
