"""Turn spots as arrays: what the turn net trains on.

A folder of turn job files (the dataset's `turn/<login>/job-<n>.jsonl.gz`, or `jobt-<n>.jsonl` from a
generator's own output folder) becomes one folder of plain arrays that every training run opens at once:

    range.npy     [n, 2, 1326]     u2   each hand's weight, 10,000 = its range's most played hand
    value.npy     [n, 2, 1326]     f2   each hand's value, a share of the pot at the start of the turn
                                        (nan: the hand holds a board card)
    strength.npy  [n, 2, 1326, 8]  u2   how the hand stands against the other range, 65,535 = 1
                                        (`solve-cli datagen turn-strength`: equity, ahead now, five points of
                                        its rivers from worst to best, its place in its own range)
    board.npy     [n, 4]           u1   flop and turn, cards 0 (2c) to 51 (As)
    info.npy      [n]                   the rest, one record a spot (INFO)

Hands are in the solver's order: cards a > b are hand a * (a - 1) / 2 + b. Player 0 acts first.
"""

import base64
import glob
import gzip
import json
import os
import re
import subprocess
from concurrent.futures import ThreadPoolExecutor

import numpy as np

HANDS = 1326
STRENGTHS = 8
FULL = 10_000
NO_VALUE = -32768
POT_TYPES = ("limped", "srp", "3bet", "4bet")
INFO = np.dtype([("job", "<i8"), ("index", "<i4"), ("pot", "<f4"), ("stack", "<f4"), ("rake", "<f4"),
                 ("cap", "<f4"), ("lead", "?"), ("reached", "?"), ("pot_type", "u1")])
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HIGH = np.array([a for a in range(52) for _ in range(a)], np.int64)  # each hand's higher card
LOW = np.array([b for a in range(52) for b in range(a)], np.int64)   # and its lower one


def card(text):
    return "23456789TJQKA".index(text[0]) * 4 + "cdhs".index(text[1])


def job_files(folder):
    """The turn job files under a folder, by job number."""
    found = {}
    for path in glob.glob(os.path.join(folder, "**", "*.jsonl*"), recursive=True):
        m = re.fullmatch(r"jobt?-(\d+)\.jsonl(\.gz)?", os.path.basename(path))
        if m:
            found.setdefault(int(m[1]), path)
    return [found[k] for k in sorted(found)]


def read_job(path, solver):
    """The arrays of one job file, or None if it is no turn job."""
    with (gzip.open if path.endswith(".gz") else open)(path, "rb") as f:
        text = f.read()
    lines = [json.loads(line) for line in text.splitlines() if line.strip()]
    if not lines or lines[0].get("format") != "gtopen-turn-values":
        return None
    spots = [r for r in lines if r["type"] == "example"]
    n = len(spots)
    words = lambda r, key, kind: np.frombuffer(b"".join(base64.b64decode(t) for t in r[key]), kind)
    weight = np.stack([words(r, "range", "<u2") for r in spots]).reshape(n, 2, HANDS)
    value = np.stack([words(r, "value", "<i2") for r in spots]).reshape(n, 2, HANDS)
    scale = np.array([r["scale"] for r in spots])[:, :, None]
    value = np.where(value == NO_VALUE, np.nan, value / 32767.0 * scale).astype(np.float16)
    info = np.array([(r["job"], r["index"], r["pot_bb"], r["stack_bb"], r["rake_pct"], r["rake_cap_bb"], r["lead"],
                      r["source"] == "reached", POT_TYPES.index(r["pot_type"])) for r in spots], INFO)
    board = np.array([[card(r["board"][i:i + 2]) for i in range(0, 8, 2)] for r in spots], np.uint8)
    out = subprocess.run([solver, "datagen", "turn-strength"], input=text, stdout=subprocess.PIPE, check=True).stdout
    strength = np.frombuffer(out, "<u2").reshape(n, 2, HANDS, STRENGTHS)
    return {"range": weight, "value": value, "strength": strength, "board": board, "info": info}


def prepare(files, out, solver, limit=None):
    """Write the arrays of these job files to a folder; returns how many spots."""
    os.makedirs(out, exist_ok=True)
    with ThreadPoolExecutor(4) as pool:
        jobs = [j for j in pool.map(lambda p: read_job(p, solver), files) if j]
    for key in ("range", "value", "strength", "board", "info"):
        np.save(os.path.join(out, key + ".npy"), np.concatenate([j.pop(key) for j in jobs])[:limit])
    return len(np.load(os.path.join(out, "info.npy"), mmap_mode="r"))


def load(folder):
    return {key: np.load(os.path.join(folder, key + ".npy"), mmap_mode="r")
            for key in ("range", "value", "strength", "board", "info")}
