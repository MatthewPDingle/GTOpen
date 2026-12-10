"""The relay's check of a file of shared solves (format gtopen-user-solves v1).

Standard library only. The file is text a stranger sent: it is read as plain
JSON (numbers, short words and lists), held to the exact fields the app
writes, and never run, imported or unpickled. What passes here is still only
a candidate: the pool's validator solves a sample again before it is merged
(`solve-cli datagen verify`, the same rules as `crates/solver/src/share.rs`).
"""
import hashlib
import json
import math
import re

FORMAT = "gtopen-user-solves"
FORMAT_VERSION = 1
MENU = "lean-v2"
MAX_BYTES = 4 * 1024 * 1024   # a full file of 200 examples is about 1.5 MB
MAX_EXAMPLES = 200
CLASSES = 169
TARGET_PCT = 0.5
MAX_ITERATIONS = 1000
TOKEN = 0.0001
JOB_BASE = 700_000_000_000
JOB_SPAN = 100_000_000_000
POT_TYPES = ("limped", "srp", "3bet", "4bet")
SOURCES = ("postflop", "report", "my-hands")

NAME_RE = re.compile(r"^[A-Za-z0-9_-]{1,32}$")
KEY_RE = re.compile(r"^[0-9a-f]{32}$")
BATCH_RE = re.compile(r"^b[0-9]{9,11}-[0-9a-f]{4}$")
VERSION_RE = re.compile(r"^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}$")
SEAT_RE = re.compile(r"^[A-Za-z0-9+ ()]{1,12}$")
BOARD_RE = re.compile(r"^(?:[2-9TJQKA][cdhs]){3}$")

HEADER_KEYS = {"type", "format", "format_version", "menu", "contributor", "batch", "examples",
               "target_pct", "max_iterations", "engine", "gtopen_version", "tokens"}
EXAMPLE_KEYS = {"type", "job", "index", "board", "pot_type", "pot_bb", "stack_bb", "rake_pct", "rake_cap_bb",
                "range", "attempt", "reach", "eq", "value", "iterations", "exploit_pct_pot", "seconds",
                "tree_bytes", "source", "seats", "table"}
EXAMPLE_OPTIONAL = {"tree_bytes", "attempt"}
TABLE_KEYS = {"players", "stack_bb", "ante_bb", "straddle"}


class Refused(Exception):
    """The file is not a file of shared solves. `status` is the HTTP answer."""

    def __init__(self, why, status=422):
        super().__init__(why)
        self.status = status


def sender_of(name, key):
    """The sender's folder in the dataset: the name and a short id of the key
    (`Settings::sender` in crates/server/src/share.rs works out the same)."""
    if not isinstance(name, str) or not NAME_RE.match(name):
        raise Refused("the name is letters, digits, - and _ only, 32 at most", 400)
    if not isinstance(key, str) or not KEY_RE.match(key):
        raise Refused("the key is not a key", 400)
    return f"{name}-{hashlib.sha256(key.encode()).hexdigest()[:16]}"


def _num(x, lo, hi, what):
    if isinstance(x, bool) or not isinstance(x, (int, float)) or not math.isfinite(x) or not lo <= x <= hi:
        raise Refused(f"{what} is not a number from {lo} to {hi}")
    return x


def _int(x, lo, hi, what):
    if isinstance(x, bool) or not isinstance(x, int) or not lo <= x <= hi:
        raise Refused(f"{what} is not a whole number from {lo} to {hi}")
    return x


def _pair(x, what, lo, hi, nulls=False):
    """Two lists of 169 numbers (or nulls where `nulls`)."""
    if not isinstance(x, list) or len(x) != 2:
        raise Refused(f"{what} is not two lists")
    for side in x:
        if not isinstance(side, list) or len(side) != CLASSES:
            raise Refused(f"{what} does not hold {CLASSES} hands a player")
        for v in side:
            if v is None and nulls:
                continue
            _num(v, lo, hi, f"a number in {what}")


def _no_constants(name):
    raise Refused(f"{name} is not a number")


def _unique(pairs):
    out = {}
    for k, v in pairs:
        if k in out:
            raise Refused(f"the field {k!r} is given twice")
        out[k] = v
    return out


def _line(text, n):
    try:
        obj = json.loads(text, parse_constant=_no_constants, object_pairs_hook=_unique)
    except Refused:
        raise
    except (ValueError, RecursionError):
        raise Refused(f"line {n}: not JSON")
    if not isinstance(obj, dict):
        raise Refused(f"line {n}: not a record")
    return obj


def check_header(h, sender, batch, examples):
    if set(h) != HEADER_KEYS:
        raise Refused("line 1: not the header of a file of shared solves")
    if h["type"] != "header" or h["format"] != FORMAT or h["format_version"] != FORMAT_VERSION:
        raise Refused(f"line 1: not {FORMAT} v{FORMAT_VERSION} (update GTOpen)")
    if h["menu"] != MENU:
        raise Refused(f"line 1: the pool's bet sizes are {MENU} now (update GTOpen)")
    if h["contributor"] != sender:
        raise Refused("line 1: the file names another sender than the one who sent it")
    if h["batch"] != batch:
        raise Refused("line 1: the file's name is not the one it was sent under")
    if h["examples"] != examples or isinstance(h["examples"], bool):
        raise Refused(f"line 1: the header says {h['examples']!r} examples, the file holds {examples}")
    if h["target_pct"] != TARGET_PCT or h["max_iterations"] != MAX_ITERATIONS or h["tokens"] != TOKEN:
        raise Refused("line 1: not solved the way the pool solves (update GTOpen)")
    if h["engine"] not in ("gpu", "cpu"):
        raise Refused("line 1: unknown engine")
    if not isinstance(h["gtopen_version"], str) or not VERSION_RE.match(h["gtopen_version"]):
        raise Refused("line 1: not a GTOpen version")


def check_example(e, n):
    try:
        keys = set(e)
        if not (keys <= EXAMPLE_KEYS and EXAMPLE_KEYS - EXAMPLE_OPTIONAL <= keys) or e["type"] != "example":
            raise Refused("not an example of a shared solve")
        _int(e["job"], JOB_BASE, JOB_BASE + JOB_SPAN - 1, "the number of the situation")
        _int(e["index"], 0, 52 ** 3, "the number of the flop")
        if e.get("attempt", 0) != 0 or isinstance(e.get("attempt", 0), bool):
            raise Refused("a field of pooled jobs")
        if not isinstance(e["board"], str) or not BOARD_RE.match(e["board"]):
            raise Refused("the board is not a flop")
        cards = {e["board"][i:i + 2] for i in (0, 2, 4)}
        if len(cards) != 3:
            raise Refused("the board holds a card twice")
        if e["pot_type"] not in POT_TYPES:
            raise Refused("unknown kind of pot")
        if _num(e["pot_bb"], 0, 10_000, "the pot") <= 0 or _num(e["stack_bb"], 0, 10_000, "the stack") <= 0:
            raise Refused("an empty pot or stack")
        _num(e["rake_pct"], 0, 0.25, "the rake")
        _num(e["rake_cap_bb"], 0, 1e6, "the rake cap")
        _pair(e["range"], "the ranges", 0, 1)
        _pair(e["reach"], "the reach", 0, 16)
        _pair(e["eq"], "the equities", -0.001, 1.001, nulls=True)
        spr = e["stack_bb"] / e["pot_bb"]
        _pair(e["value"], "the values", -spr - 0.001, 1 + spr + 0.001, nulls=True)
        _int(e["iterations"], 1, MAX_ITERATIONS, "the rounds")
        _num(e["exploit_pct_pot"], 0, 100, "the accuracy")
        _num(e["seconds"], 0, 1e6, "the seconds")
        if "tree_bytes" in e:
            _int(e["tree_bytes"], 0, 1 << 50, "the size of the tree")
        if e["source"] not in SOURCES:
            raise Refused("unknown source")
        seats = e["seats"]
        if not isinstance(seats, list) or len(seats) != 2 or \
                not all(isinstance(s, str) and SEAT_RE.match(s) for s in seats):
            raise Refused("the seats are not two seat names")
        t = e["table"]
        if not isinstance(t, dict) or set(t) != TABLE_KEYS or not isinstance(t["straddle"], bool):
            raise Refused("the table is not a table")
        _int(t["players"], 2, 10, "the players")
        if _num(t["stack_bb"], 0, 10_000, "the table's stack") <= 0:
            raise Refused("an empty stack at the table")
        _num(t["ante_bb"], 0, 1_000, "the ante")
    except Refused as err:
        raise Refused(f"line {n}: {err}", err.status)
    return e["job"], e["index"]


def check_file(data, name, key, batch):
    """Check the bytes of an upload. Returns (sender, examples); raises Refused."""
    sender = sender_of(name, key)
    if not isinstance(batch, str) or not BATCH_RE.match(batch):
        raise Refused("the file's name is not a file name", 400)
    if len(data) > MAX_BYTES:
        raise Refused(f"the file is larger than {MAX_BYTES // (1024 * 1024)} MB", 413)
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        raise Refused("the file is not text")
    lines = [l for l in text.split("\n") if l.strip()]
    if not 3 <= len(lines) <= MAX_EXAMPLES + 2:
        raise Refused(f"a file holds a header, 1 to {MAX_EXAMPLES} examples and an end line")
    examples = len(lines) - 2
    check_header(_line(lines[0], 1), sender, batch, examples)
    seen = set()
    for n, raw in enumerate(lines[1:-1], start=2):
        number = check_example(_line(raw, n), n)
        if number in seen:
            raise Refused(f"line {n}: the same flop of the same situation twice")
        seen.add(number)
    if _line(lines[-1], len(lines)) != {"type": "done", "examples": examples}:
        raise Refused("the file has no end line (it was cut short)")
    return sender, examples
