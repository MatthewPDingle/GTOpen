# The installed app and the weekly release

GTOpen comes in two ways (user, 2026-12-29): an installer for Windows and for
Mac with a new version every week, and this repository for people who want
each feature as it is built. Both run the same server and page.

## What the installer brings

- `GTOpen` (`crates/desktop`): starts the server without a window, shows the
  page in the browser, is an icon beside the clock (Windows) or in the Dock
  (Mac), and ends the server when it quits. A copy built from the source does
  not use it (`GTOpen.cmd`, `start.sh`).
- `gto-server`, on Windows twice: for processors with AVX2 (about 2015 and
  later) and for every 64-bit one. The app picks. The first solves as fast as a
  build for the machine's own processor (measured 2026-12-29: a flop on the
  processor, ten rounds, 11.4 to 12.3 s against 11.9 to 12.8 s; the second 15.3 to
  16.2 s). The Mac app holds the program for Apple silicon, which solves on the
  Mac's GPU too ([metal.md](../metal.md)), and the one for Intel. GitHub's Macs have
  a GPU that it does not use, so the check there solves on the processor.
- `web/`, the files at the top of `cache/`, `CHANGELOG.md` and the license: what
  Git tracks, never what else lies in a working copy.
- On Windows, `cache/card-programs`: the programs the NVIDIA card runs, compiled
  (PTX). `installer/build.py` makes them with NVIDIA's compiler (NVRTC) 12.4 for
  the families 50 (GTX 750 and 900), 61 (GTX 10) and 75 (GTX 16, RTX 20 to 40)
  and 12.8 for 120 (RTX 50); a card uses the newest that is not newer than
  itself. PTX from 12.4 is read by drivers from early 2024. The compiler itself
  does not ship. A new `.cu` file goes into the list in `gpu/programs.rs` (a test
  that GitHub runs on every pull request asks for it), and it is compiled with no
  option but the family: one with options of its own is not taken from the files.
  To try an installed copy's way in a checkout: `GTOPEN_FILES` on a package's
  folder and `SOLVER_NVRTC=0`, which leaves NVRTC out.
- Nothing for AMD cards yet: the Windows servers are built with `gpu` alone. Built
  with `gpu,rocm` they would use whichever card is there, and AMD's driver brings
  all that is needed ([solving.md](solving.md#amd-cards)). Then every NVIDIA
  card is spoken to through `device_either.rs`: a Tesla T4 solved as fast and to
  the same accuracy that way (2026-12-29). Not tried with an AMD card or on Windows.

## Folders

The app tells the server where the installed files are (`GTOPEN_FILES`) and
starts it in the user's own folder, `%LOCALAPPDATA%\GTOpen` or `~/Library/Application
Support/GTOpen`. So:

- A file that ships is opened through `solver::files::shipped("cache/...")`,
  never by a path relative to the working folder. Forget it and the feature
  works in a checkout and fails in the installed app.
- A file of the user's goes to `saves/...`, as everywhere. An update and removing
  the app never touch it.
- A new folder in `cache/` or a new kind of shipped file has to be added to
  `copy_shipped_files` in `installer/build.py`.
- `/api/version` says `installed: "windows" | "macos"`. The page then links the
  version to its release, asks GitHub for a newer one and shows it in the top
  bar (`web/js/version.js`).
- `GTOPEN_DATA` moves the user's folder, for tests. Logs are in `logs/` there.

## Building one

`python installer/build.py` on the system it is for, then
`python installer/check.py`: it installs the app, opens it, solves after and
before the flop, saves, quits and removes it. **That is for GitHub's machines:**
it replaces an installed GTOpen. `check.py --app FOLDER` checks an unpacked app
and installs nothing.

A pull request that touches `installer/`, `crates/desktop/` or the workflow
builds and checks both installers, and an Intel Mac runs the Mac one.

## Every week

1. `.github/workflows/release.yml` runs on Monday morning in Adelaide (or by hand,
   Actions, Release, Run workflow). It stops when the change log has nothing
   new. Otherwise it runs the solver and server tests, builds and checks the
   installers, and leaves a **draft** release `vX.Y.Z` with the two files and
   the change log since the last release. Nobody sees a draft. Once it is up, the
   draft of an earlier run goes; one that a person made stays. Run by hand on a
   branch it builds and checks only. When GitHub has no Mac free for 15 minutes it
   cancels that job: run the failed jobs again.
2. GitHub has no graphics card. Run the GPU suites at the draft's commit (its
   `target_commitish`) on a rented one (`tools/cloud-gpu/README.md`).
3. Shorten the draft's text to what a player wants to know.
4. The owner publishes it, or says so. Publishing makes the tag, and the
   download links in the README, on gtopen.org and in the app lead to the new
   files at once: they always name `releases/latest`, so the two file names stay
   as they are.

A release that turns out bad: publish a fixed one, or delete it on GitHub, and the
links lead to the one before.
