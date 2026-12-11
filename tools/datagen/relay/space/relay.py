"""GTOpen's solve relay: takes files of shared solves from the app and opens
the pull request on the public dataset for them, so that sharing needs no
account of any kind (docs/contribute-compute.md, "Shared solves from the app").

It runs as a small web service on a free host (Render: render.yaml at the
repository root; the app finds it through tools/datagen/relay/address.json).
What it does with an upload:

1. refuses anything but POST /upload of plain text under 4 MB, and more than
   a few files an hour from one sender or one address;
2. checks the file strictly (check.py): exact fields, numbers in range,
   nothing else. The file is data and is never run;
3. opens a pull request on the dataset that adds it as
   user/<sender>/<batch>.jsonl.gz. It cannot merge: the pool's validator
   solves a sample of every file again and merges or closes it.

The only secret is the token in the host's secret setting HF_TOKEN. It should
be a fine-grained token that can open pull requests on that one dataset and
nothing else (deploy.py says how to make it, and checks one). The relay keeps
nothing on disk and prints no addresses; its counters live in memory, so
they start again when a free host puts the relay to sleep and wakes it.

Standard library plus huggingface_hub. Settings by environment: HF_TOKEN,
RELAY_REPO (default: hf_repo of the pool), PORT (7860), RELAY_OUT (write the
files into this folder instead of opening pull requests: for tests).
"""
import gzip
import hashlib
import json
import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check  # noqa: E402

REPO = os.environ.get("RELAY_REPO", "GTOpen/gtopen-leaf-values")
# files an hour: from one sender, from one address, and from everybody
# together (the validator solves a sample of every file again)
PER_SENDER_HOUR = 12
PER_ADDRESS_HOUR = 24
ALL_HOUR = 150
PER_SENDER_DAY = 80
HOUR, DAY = 3600, 86400


class Limits:
    """Counts of the last hour and day, in memory only. An address is kept as
    a salted hash, never as it came."""

    def __init__(self, now=time.time):
        self.now = now
        self.salt = os.urandom(16)
        self.lock = threading.Lock()
        self.times = {}   # who -> [times of files taken]
        self.taken = {}   # (sender, batch) -> the answer given, for a file sent twice

    def _who(self, kind, value):
        return kind + hashlib.sha256(self.salt + value.encode()).hexdigest()[:24]

    def _recent(self, who, span):
        t = self.now()
        kept = [x for x in self.times.get(who, ()) if t - x < DAY]
        if kept:
            self.times[who] = kept
        else:
            self.times.pop(who, None)
        return sum(1 for x in kept if t - x < span)

    def check(self, sender, address):
        """Why this upload must wait (a sentence), or None."""
        with self.lock:
            s, a = self._who("s", sender), self._who("a", address)
            if self._recent(s, HOUR) >= PER_SENDER_HOUR or self._recent(a, HOUR) >= PER_ADDRESS_HOUR:
                return "too many files in the last hour; it is tried again later"
            if self._recent(s, DAY) >= PER_SENDER_DAY:
                return "too many files today; it is tried again tomorrow"
            if self._recent("all", HOUR) >= ALL_HOUR:
                return "the relay is busy; it is tried again later"
            return None

    def count(self, sender, address):
        with self.lock:
            t = self.now()
            for who in (self._who("s", sender), self._who("a", address), "all"):
                self.times.setdefault(who, []).append(t)
            if len(self.times) > 50_000:  # never grows without end
                self.times.clear()

    def answer(self, sender, batch, value=None):
        with self.lock:
            if value is not None:
                if len(self.taken) > 20_000:
                    self.taken.clear()
                self.taken[(sender, batch)] = value
            return self.taken.get((sender, batch))


def pack(data):
    """The file gzipped, the same bytes every time."""
    import io
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0) as f:
        f.write(data)
    return buf.getvalue()


def open_pull_request(sender, batch, examples, gz):
    """Add the file to the dataset as a pull request; returns its address."""
    path = f"user/{sender}/{batch}.jsonl.gz"
    out = os.environ.get("RELAY_OUT")
    if out:
        full = os.path.join(out, *path.split("/"))
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "wb") as f:
            f.write(gz)
        return "file://" + full
    from huggingface_hub import HfApi
    api = HfApi(token=os.environ["HF_TOKEN"])
    info = api.upload_file(path_or_fileobj=gz, path_in_repo=path, repo_id=REPO, repo_type="dataset",
                           create_pr=True,
                           commit_message=f"{sender}: 1 shared file, {examples} examples")
    return getattr(info, "pr_url", None) or ""


def make_handler(limits, publish=open_pull_request):
    class Handler(BaseHTTPRequestHandler):
        server_version = "gtopen-solve-relay"
        sys_version = ""
        protocol_version = "HTTP/1.1"
        timeout = 60  # a sender that stops talking is dropped

        def log_message(self, *args):  # no addresses in the host's log
            pass

        def say(self, status, body):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(data)
            self.close_connection = True

        def do_GET(self):
            if self.path in ("/", "/health"):
                # "formats": the file versions this relay reads. The app asks before it sends a
                # file of a newer version, so a relay that was not deployed again yet makes it wait.
                return self.say(200, {"ok": True, "formats": list(check.FORMAT_VERSIONS),
                                      "what": "GTOpen solve relay: takes shared solves from the "
                                      "GTOpen app and opens pull requests on " + REPO})
            self.say(404, {"error": "nothing here"})

        def do_POST(self):
            if self.path != "/upload":
                return self.say(404, {"error": "nothing here"})
            try:
                size = int(self.headers.get("Content-Length", ""))
            except ValueError:
                return self.say(411, {"error": "the upload must say how long it is"})
            if size > check.MAX_BYTES:
                return self.say(413, {"error": f"the file is larger than {check.MAX_BYTES // (1024 * 1024)} MB"})
            if size <= 0:
                return self.say(400, {"error": "an empty upload"})
            name = self.headers.get("X-GTOpen-Name", "")
            key = self.headers.get("X-GTOpen-Key", "")
            batch = self.headers.get("X-GTOpen-Batch", "")
            # the address as the host's front door reports it (first hop)
            address = (self.headers.get("X-Forwarded-For", "").split(",")[0].strip()
                       or self.client_address[0])
            try:
                sender = check.sender_of(name, key)
                done = limits.answer(sender, batch)
                if done is not None:  # the app sent it again after a lost answer
                    return self.say(200, done)
                wait = limits.check(sender, address)
                if wait:
                    return self.say(429, {"error": wait})
                data = self.rfile.read(size)
                if len(data) != size:
                    return self.say(400, {"error": "the upload was cut short"})
                sender, examples = check.check_file(data, name, key, batch)
            except check.Refused as err:
                return self.say(err.status, {"error": str(err)})
            except OSError:
                return
            limits.count(sender, address)
            try:
                url = publish(sender, batch, examples, pack(data))
            except Exception as err:  # the Hub is down or slow: the app keeps the file and tries again
                print(f"could not open a pull request: {type(err).__name__}", flush=True)
                return self.say(503, {"error": "the dataset could not be reached; it is tried again later"})
            answer = {"ok": True, "examples": examples, "pull_request": url}
            limits.answer(sender, batch, answer)
            print(f"taken: {examples} examples", flush=True)
            self.say(200, answer)

    return Handler


def serve(port, limits=None, publish=open_pull_request, host="0.0.0.0"):
    server = ThreadingHTTPServer((host, port), make_handler(limits or Limits(), publish))
    server.daemon_threads = True
    return server


if __name__ == "__main__":
    if not os.environ.get("HF_TOKEN") and not os.environ.get("RELAY_OUT"):
        sys.exit("HF_TOKEN is not set: add it as a secret setting of the service (see deploy.py)")
    port = int(os.environ.get("PORT", "7860"))
    print(f"GTOpen solve relay on port {port}, for {REPO}", flush=True)
    serve(port).serve_forever()
