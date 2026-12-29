#!/usr/bin/env python3
"""The text of a release: the downloads, then the change log since the last one.

    python installer/notes.py 1.103.0
"""

import re
import sys
from pathlib import Path

REPO = "https://github.com/MatthewPDingle/GTOpen"
LOG = Path(__file__).resolve().parent.parent / "CHANGELOG.md"

DOWNLOADS = f"""\
**[Download for Windows]({REPO}/releases/latest/download/GTOpen-Setup.exe)** \
or **[download for Mac]({REPO}/releases/latest/download/GTOpen.dmg)**, then open the file. \
[What you see the first time]({REPO}#get-started).

To update, do the same again. Your saves stay as they are.
"""


def since(last, log):
    """The entries above `last`. How a copy built from the source gets them is left out."""
    entries = re.split(r"^(?=## \d)", log, flags=re.M)[1:]
    new = []
    for entry in entries:
        if entry.startswith(f"## {last} "):
            return new
        entry = re.sub(r"This arrives the next time GTOpen is restarted \(it rebuilds itself\)\. ?", "", entry)
        new.append(re.sub(r"^- *\n", "", entry, flags=re.M).strip())
    raise SystemExit(f"the change log has no version {last}")


if __name__ == "__main__":
    last = sys.argv[1] if len(sys.argv) > 1 else ""
    print(DOWNLOADS)
    if last:
        print("\n\n".join(since(last, LOG.read_text(encoding="utf-8"))))
    else:
        print(f"The first release with installers. What changed so far is in the [change log]({REPO}/blob/master/CHANGELOG.md).")
