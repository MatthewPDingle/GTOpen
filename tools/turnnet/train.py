#!/usr/bin/env python3
"""Train and score the turn net.

    python tools/turnnet/train.py fetch   --out FOLDER [--jobs N]
    python tools/turnnet/train.py prepare --jobs FOLDER --out DATA [--spots N]
    python tools/turnnet/train.py fit     --data DATA --out RUN [--spots N] [--steps S] [--minutes M]
    python tools/turnnet/train.py score   --data DATA [--final] RUN/net.pt ...

fetch    The dataset's turn jobs from Hugging Face, oldest first.
prepare  Job files into arrays (spots.py). Needs `cargo build --release -p solver --bin solve-cli`.
fit      One net on the first N training spots. A tenth of the jobs (by number) is held out and never
         trained on; half of those score the net on the way. Ends after S steps; when M minutes are up before
         that, it stops and the same command carries on from RUN/last.pt.
score    Nets against the held-out spots: those for choosing between nets, or with --final the other half.
         Choosing makes a net look better than it is, so look at --final once, for the net that was chosen.

Scores are in percent of the pot at the start of the turn:
  hand    how far a hand's value is off, a range's hands by weight (root of the mean square)
  mean    the same as a plain average of the distances
  range   how far the average value of a whole range is off (root of the mean square)
  any     as `hand`, every hand the board allows counting the same, in the range or not
"""

import argparse
import json
import math
import os
import sys
import time
import urllib.request

import numpy as np
import torch

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import net as net_mod  # noqa: E402
import spots as spots_mod  # noqa: E402

HF = "https://huggingface.co"
DATASET = "GTOpen/gtopen-leaf-values"
SOLVER = os.path.join(spots_mod.REPO, "target", "release", "solve-cli" + (".exe" if os.name == "nt" else ""))


def fetch(out, jobs=None):
    from concurrent.futures import ThreadPoolExecutor
    os.makedirs(out, exist_ok=True)
    url = f"{HF}/api/datasets/{DATASET}/tree/main/turn?recursive=true&limit=1000"
    files = []
    while url:
        with urllib.request.urlopen(url) as r:
            files += [f["path"] for f in json.load(r) if f["type"] == "file"]
            link = r.headers.get("Link", "")
        url = link[link.index("<") + 1:link.index(">")] if 'rel="next"' in link else None
    number = lambda p: int(os.path.basename(p).split("-")[1].split(".")[0])
    files = sorted((p for p in files if p.endswith(".jsonl.gz")), key=number)[:jobs]

    def get(path):
        to = os.path.join(out, path.replace("/", "_").replace("_job-", "/job-"))
        if not os.path.exists(to):
            os.makedirs(os.path.dirname(to), exist_ok=True)
            for wait in (2, 5, 15, None):
                try:
                    urllib.request.urlretrieve(f"{HF}/datasets/{DATASET}/resolve/main/{path}", to + ".part")
                    break
                except OSError:
                    if wait is None:
                        raise
                    time.sleep(wait)
            os.replace(to + ".part", to)
    with ThreadPoolExecutor(8) as pool:
        list(pool.map(get, files))
    return len(files)


def split(info):
    """(training spots, held-out spots to choose by, held-out spots for the final score). By job, because a
    job's spots come ten to a flop, and by the job's own number, so a growing dataset keeps its split."""
    last = info["job"] % 20
    return np.flatnonzero(last % 10 != 9), np.flatnonzero(last == 9), np.flatnonzero(last == 19)


def loss_of(guess, x, any_share, range_share=0.0):
    """Mean over ranges of a distance that is square near 0 and straight far out; `range_share` adds the same
    for the average of a whole range, which small misses that all lean one way move most."""
    miss = torch.nn.functional.smooth_l1_loss(guess, x.value, beta=0.25, reduction="none") * x.fits
    share = x.weight / x.weight.sum(2, keepdim=True).clamp_min(1e-9)
    even = x.fits / x.fits.sum(2, keepdim=True)
    loss = ((share * (1 - any_share) + even * any_share) * miss).sum(2).mean()
    if range_share:
        lean = (share * (guess - x.value)).sum(2)
        loss = loss + range_share * torch.nn.functional.smooth_l1_loss(lean, torch.zeros_like(lean), beta=0.25)
    return loss


@torch.no_grad()
def measure(model, spots, device, batch=32, half=False):
    """Per spot and player: squared and plain miss by weight, the range's miss, squared miss of any hand."""
    model.eval()
    out = []
    for i in range(0, len(spots), batch):
        x = spots.batch(slice(i, i + batch))
        if model is CHECK_DOWN:
            guess = net_mod.check_down(x)
        else:
            with torch.autocast(device.type, torch.float16, enabled=half):
                guess = model(x)
        miss = (guess - x.value) * x.fits
        share = x.weight / x.weight.sum(2, keepdim=True)
        out.append(torch.stack([(share * miss ** 2).sum(2), (share * miss.abs()).sum(2), (share * miss).sum(2),
                                (miss ** 2).sum(2) / x.fits.sum(2)], -1).cpu())
    return torch.cat(out).numpy()


class CheckDown:
    def eval(self):
        pass


CHECK_DOWN = CheckDown()


def summary(m, info):
    spr = info["stack"] / info["pot"]
    groups = {"all": np.ones(len(info), bool), "random": ~info["reached"], "reached": info["reached"]}
    for i, name in enumerate(spots_mod.POT_TYPES):
        groups[name] = info["pot_type"] == i
    for lo, hi in ((0, 1), (1, 3), (3, 8), (8, 999)):
        groups[f"stack {lo} to {hi} pots" if hi < 999 else f"stack over {lo} pots"] = (spr >= lo) & (spr < hi)
    rows = {}
    for name, at in groups.items():
        if at.any():
            a = m[at].reshape(-1, 4)
            rows[name] = {"spots": int(at.sum()), "hand": 100 * float(np.sqrt(a[:, 0].mean())),
                          "mean": 100 * float(a[:, 1].mean()), "range": 100 * float(np.sqrt((a[:, 2] ** 2).mean())),
                          "any": 100 * float(np.sqrt(a[:, 3].mean()))}
    return rows


def show(title, rows, groups=None):
    print(title)
    for name, r in rows.items():
        if groups is None or name in groups:
            print(f"   {name:22s} {r['spots']:6d} spots: hand {r['hand']:6.2f}  mean {r['mean']:6.2f}  "
                  f"range {r['range']:5.2f}  any {r['any']:6.2f}")
    sys.stdout.flush()


def fit(data, train, test, o, device):
    """Train one net; returns (summary of the held-out spots, finished)."""
    torch.manual_seed(o.seed)
    os.makedirs(o.out, exist_ok=True)
    model = net_mod.TurnNet(o.width, o.blocks, o.looks, bool(o.adds_up)).to(device)
    params = sum(p.numel() for p in model.parameters())
    mean = {k: v.detach().clone() for k, v in model.state_dict().items()}
    opt = torch.optim.AdamW(model.parameters(), lr=o.rate, weight_decay=o.decay, betas=(0.9, 0.98))
    half = device.type == "cuda"
    scaler = torch.amp.GradScaler(device.type, enabled=half)
    first, best = 0, None
    last = os.path.join(o.out, "last.pt")
    if os.path.exists(last):
        saved = torch.load(last, map_location=device, weights_only=False)
        model.load_state_dict(saved["model"])
        opt.load_state_dict(saved["opt"])
        scaler.load_state_dict(saved["scaler"])
        mean, first = saved["mean"], saved["step"]
        print(f"carrying on at step {first}")
    n = len(train)
    print(f"{n} training spots, {len(test)} held out, {params:,} numbers in the net, "
          f"{o.steps} steps of {o.batch} spots = {o.steps * o.batch / n:.1f} passes")
    t0 = time.time()
    total, seen = 0.0, 0
    step = first
    while step < o.steps:
        # each pass in an order of its own that a carried-on run repeats
        epoch, at = divmod(step * o.batch, max(n - n % o.batch, o.batch))
        if at == 0 or step == first:
            order = torch.from_numpy(np.random.default_rng([o.seed, epoch]).permutation(n)).to(device)
        x = train.batch(order[at:at + o.batch])
        warm = min(1.0, (step + 1) / 300)
        for g in opt.param_groups:
            g["lr"] = o.rate * warm * (0.02 + 0.98 * 0.5 * (1 + math.cos(math.pi * step / o.steps)))
        model.train()
        with torch.autocast(device.type, torch.float16, enabled=half):
            guess = model(x)
        loss = loss_of(guess, x, o.any, o.range)
        opt.zero_grad(set_to_none=True)
        scaler.scale(loss).backward()
        scaler.unscale_(opt)
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        scaler.step(opt)
        scaler.update()
        step += 1
        keep = min(0.999, (1 + step) / (10 + step))
        with torch.no_grad():
            for k, v in model.state_dict().items():
                mean[k].lerp_(v, 1 - keep) if v.is_floating_point() else mean[k].copy_(v)
        total, seen = total + loss.detach(), seen + 1
        out_of_time = o.minutes and time.time() - t0 > o.minutes * 60
        if step % o.every == 0 or step == o.steps or out_of_time:
            now = net_mod.TurnNet(**model.size).to(device)
            now.load_state_dict(mean)
            rows = summary(measure(now, test, device, half=half), test.info)
            r = rows["all"]
            print(f"  step {step:6d}  loss {float(total) / seen:.5f}  held out: hand {r['hand']:.2f}  mean {r['mean']:.2f}  "
                  f"range {r['range']:.2f}  any {r['any']:.2f}  [{time.time() - t0:.0f} s]", flush=True)
            total, seen = 0.0, 0
            best = rows
            torch.save({"model": model.state_dict(), "opt": opt.state_dict(), "scaler": scaler.state_dict(),
                        "mean": mean, "step": step}, last)
        if out_of_time and step < o.steps:
            print(f"time is up at step {step} of {o.steps}: the same command carries on")
            return best, False
    torch.save({"size": model.size, "model": {k: v.cpu() for k, v in mean.items()}, "spots": n, "steps": o.steps,
                "scores": best}, os.path.join(o.out, "net.pt"))
    if os.path.exists(last):
        os.remove(last)
    return best, True


def open_net(path, device):
    saved = torch.load(path, map_location=device, weights_only=False)
    model = net_mod.TurnNet(**saved["size"]).to(device)
    model.load_state_dict(saved["model"])
    return model, saved


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=["fetch", "prepare", "fit", "score"])
    ap.add_argument("nets", nargs="*")
    ap.add_argument("--out")
    ap.add_argument("--data")
    ap.add_argument("--jobs", help="fetch: how many; prepare: their folder")
    ap.add_argument("--spots", type=int, help="use only the first so many (fit: training) spots")
    ap.add_argument("--solver", default=SOLVER)
    ap.add_argument("--steps", type=int, default=8000)
    ap.add_argument("--minutes", type=float)
    ap.add_argument("--batch", type=int, default=32)
    ap.add_argument("--rate", type=float, default=2e-3)
    ap.add_argument("--decay", type=float, default=0.02)
    ap.add_argument("--any", type=float, default=0.25, help="how much of the loss looks at every hand alike")
    ap.add_argument("--range", type=float, default=0.0, help="how much a whole range's average counts on top")
    ap.add_argument("--adds-up", type=int, default=1, help="0: do not make both players' values add up to the pot")
    ap.add_argument("--width", type=int, default=96)
    ap.add_argument("--blocks", type=int, default=3)
    ap.add_argument("--looks", type=int, default=8)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--every", type=int, default=1000)
    ap.add_argument("--final", action="store_true", help="score: the held-out spots no choice was made by")
    o = ap.parse_args()
    if o.what == "fetch":
        print(fetch(o.out, int(o.jobs) if o.jobs else None), "job files")
        return
    if o.what == "prepare":
        t0 = time.time()
        n = spots_mod.prepare(spots_mod.job_files(o.jobs), o.out, o.solver, o.spots)
        print(f"{n} spots [{time.time() - t0:.0f} s]")
        return
    device = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    data = spots_mod.load(o.data)
    train_at, choose_at, final_at = split(data["info"])
    test_at = final_at if o.final else choose_at
    test = net_mod.Spots(data, device, test_at)
    show("check-down", summary(measure(CHECK_DOWN, test, device), test.info), ("all", "random", "reached"))
    if o.what == "score":
        for path in o.nets:
            model, saved = open_net(path, device)
            show(f"{path}: {saved['spots']} spots, {saved['steps']} steps", summary(measure(model, test, device), test.info))
        return
    train = net_mod.Spots(data, device, train_at[:o.spots])
    rows, done = fit(data, train, test, o, device)
    show("held out" if done else "held out, so far", rows)
    sys.exit(0)


if __name__ == "__main__":
    main()
