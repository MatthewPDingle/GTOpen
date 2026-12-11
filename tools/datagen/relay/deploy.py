#!/usr/bin/env python3
"""Maintainer tool: put the solve relay online as a Hugging Face Space.

    python tools/datagen/relay/deploy.py            # create or update the Space, and set its token
    python tools/datagen/relay/deploy.py --code     # update the code only (the token stays as it is)
    python tools/datagen/relay/deploy.py --pause    # take the relay offline (sharing waits; nothing is lost)
    python tools/datagen/relay/deploy.py --resume

Run it where `hf auth login` is signed in with an account that may create
Spaces in the organisation (the same login the validator uses).

The relay needs ONE secret: a token it opens pull requests with. Make it at
https://huggingface.co/settings/tokens as a FINE-GRAINED token that can do
one thing only: open pull requests on the dataset. In its form, under the
permissions for single repositories, pick the dataset
(GTOpen/gtopen-leaf-values) and tick "Interact with discussions / Open pull
requests" (and read access to its contents); tick nothing else anywhere.
Such a token cannot change the dataset, your account or anything else: the
worst somebody holding it could do is open pull requests, which the
validator closes. This script asks for it without showing it, checks what it
is allowed to do, and stores it only as a secret of the Space. It is never
written to a file or printed.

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
                        "Open pull requests\" for that dataset)")
    return problems, warnings


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--space", default=SPACE)
    ap.add_argument("--code", action="store_true", help="update the code only")
    ap.add_argument("--pause", action="store_true", help="take the relay offline")
    ap.add_argument("--resume", action="store_true", help="bring a paused relay back")
    args = ap.parse_args()
    from huggingface_hub import HfApi
    api = HfApi()
    if args.pause or args.resume:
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
            sys.exit("this token was not used, and nothing was changed:\n  " + "\n  ".join(problems))
    api.create_repo(args.space, repo_type="space", space_sdk="docker", exist_ok=True)
    if token:
        api.add_space_secret(args.space, "HF_TOKEN", token)
        api.add_space_variable(args.space, "RELAY_REPO", DATASET)
    api.upload_folder(repo_id=args.space, repo_type="space", folder_path=os.path.join(HERE, "space"),
                      commit_message="Solve relay from tools/datagen/relay", delete_patterns=["*.py"])
    host = args.space.replace("/", "-").replace("_", "-").lower() + ".hf.space"
    print(f"{args.space} is being built (a minute or two). When https://{host}/health answers "
          "{\"ok\": true ...} the relay is on.")


if __name__ == "__main__":
    main()
