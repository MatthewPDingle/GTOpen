#!/usr/bin/env python3
"""Maintainer tool for the solve relay: check its token, and say how the
relay goes online.

    python tools/datagen/relay/deploy.py              # check a token (it is asked for, hidden) and print the steps
    python tools/datagen/relay/deploy.py --hf-space   # put the relay on a Hugging Face Space instead (a paid plan)
    python tools/datagen/relay/deploy.py --hf-space --code | --pause | --resume

The relay runs on Render's free plan. `render.yaml` at the repository root
describes it, and one link sets it up in a Render account:

    https://render.com/deploy?repo=https://github.com/MatthewPDingle/GTOpen

Render asks for HF_TOKEN there, once. The service's address then goes into
`tools/datagen/relay/address.json` on master, which every app reads before it
sends, so the relay can move without a new build of the app. A free service
sleeps when nobody uses it and takes about a minute to wake: the app waits,
or keeps its file and tries again. To take the relay offline, suspend the
service in Render's dashboard, or publish `"relay": ""` in address.json:
apps keep their solves and send them when it is back.

(Until July 2026 the relay could be a free Hugging Face Space. Docker Spaces
now need a PRO, Team or Enterprise plan; `--hf-space` is still here for an
account that has one, run where `hf auth login` is signed in with it.)

The relay needs ONE secret: a token it opens pull requests with. Make it at
https://huggingface.co/settings/tokens as a FINE-GRAINED token that can do
one thing only: open pull requests on the dataset. In its form tick nothing
in the upper half; under "Repositories permissions" search for the dataset
(GTOpen/gtopen-leaf-values) and tick "Read contents of selected repos" and
"Interact with discussions / Open PRs on selected repos"; tick nothing else
anywhere. Such a token cannot change the dataset, your account or anything
else: the worst somebody holding it could do is open pull requests, which
the validator closes. This script asks for it without showing it and says
what it is allowed to do. The token is never written to a file or printed;
it is stored only as a secret setting of the host.

The pull requests show the account the token belongs to as their author. To
keep a personal account out of sight, make the token with a separate free
account (say gtopen-relay).
"""
import argparse
import getpass
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(os.path.dirname(HERE), "config.json"), encoding="utf-8") as f:
    DATASET = json.load(f)["hf_repo"]
SPACE = DATASET.split("/")[0] + "/solve-relay"
WANTED = "discussion.write"


def token_report(api_class, token):
    """What a token may do, as (problems, warnings). Reads the answer of whoami;
    a shape it does not know is a warning, never a pass."""
    try:
        me = api_class(token=token).whoami()
    except Exception as err:
        return [f"Hugging Face does not accept this token ({type(err).__name__})"], []
    access = (me.get("auth") or {}).get("accessToken") or {}
    role = access.get("role")
    if role != "fineGrained":
        return [f"this is a {role or 'classic'!s} token, which can do far more than the relay needs. "
                "Make a fine-grained one that can only open pull requests on the dataset."], []
    fine = access.get("fineGrained") or {}
    problems, warnings = [], []
    if fine.get("global"):
        warnings.append("it also has account-wide permissions: " + ", ".join(map(str, fine["global"])))
    mine = None
    for scope in fine.get("scoped") or []:
        entity = scope.get("entity") or {}
        perms = [str(p) for p in scope.get("permissions") or []]
        if entity.get("name") == DATASET and entity.get("type") == "dataset":
            mine = perms
            extra = [p for p in perms if p not in (WANTED, "repo.content.read")]
            if extra:
                warnings.append(f"on the dataset it may also: {', '.join(extra)} (the relay does not need that)")
        elif perms:
            warnings.append(f"it also reaches {entity.get('type')} {entity.get('name')}: {', '.join(perms)}")
    if mine is None:
        warnings.append(f"its permissions for {DATASET} could not be read; the first shared file will show "
                        "whether it can open pull requests")
    elif WANTED not in mine:
        problems.append(f"it cannot open pull requests on {DATASET} (tick \"Interact with discussions / "
                        "Open PRs on selected repos\" for that dataset)")
    return problems, warnings


RENDER = "https://render.com/deploy?repo=https://github.com/MatthewPDingle/GTOpen"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--hf-space", action="store_true",
                    help="put the relay on a Hugging Face Space (needs a paid plan) instead of printing the steps")
    ap.add_argument("--space", default=SPACE, help="with --hf-space: the Space's name")
    ap.add_argument("--code", action="store_true", help="with --hf-space: update the code only")
    ap.add_argument("--pause", action="store_true", help="with --hf-space: take the relay offline")
    ap.add_argument("--resume", action="store_true", help="with --hf-space: bring a paused relay back")
    args = ap.parse_args()
    from huggingface_hub import HfApi
    if (args.code or args.pause or args.resume) and not args.hf_space:
        sys.exit("--code, --pause and --resume are for a relay on a Hugging Face Space (--hf-space). "
                 "On Render, use the service's page: Manual Deploy, Suspend, Resume.")
    if args.pause or args.resume:
        api = HfApi()
        (api.pause_space if args.pause else api.restart_space)(args.space)
        print(f"{args.space}: {'paused. Apps keep their solves and send them when it is back.' if args.pause else 'starting again.'}")
        return
    token = None
    if not args.code:
        token = getpass.getpass("Paste the relay's token (it is not shown) and press Enter: ").strip()
        if not token:
            sys.exit("no token given; nothing was changed")
        problems, warnings = token_report(HfApi, token)
        for w in warnings:
            print(f"note: {w}")
        if problems:
            sys.exit("this token will not do, and nothing was changed:\n  " + "\n  ".join(problems))
    if not args.hf_space:
        print("This token is right for the relay: it can open pull requests on the dataset.\n"
              f"Now open {RENDER}\n"
              "sign in to Render (a free account), paste the same token where it asks for HF_TOKEN, and press Deploy.\n"
              "When the service is live, its address plus /health answers {\"ok\": true ...}. "
              "That address goes into tools/datagen/relay/address.json.")
        return
    api = HfApi()
    api.create_repo(args.space, repo_type="space", space_sdk="docker", exist_ok=True)
    if token:
        api.add_space_secret(args.space, "HF_TOKEN", token)
        api.add_space_variable(args.space, "RELAY_REPO", DATASET)
    api.upload_folder(repo_id=args.space, repo_type="space", folder_path=os.path.join(HERE, "space"),
                      commit_message="Solve relay from tools/datagen/relay", delete_patterns=["*.py"])
    host = args.space.replace("/", "-").replace("_", "-").lower() + ".hf.space"
    print(f"{args.space} is being built (a minute or two). When https://{host}/health answers "
          "{\"ok\": true ...} the relay is on. Put that address into tools/datagen/relay/address.json.")


if __name__ == "__main__":
    main()
