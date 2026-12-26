# Updating GTOpen on Windows

The Start menu shortcut should launch `GTOpen.cmd` in the repository root.
It checks the GTOpen API first and reopens a running instance, keeping your
sessions intact. It builds only when no server is running, adds the local CUDA
runtime to PATH, and starts the release server in the background. Concurrent
launches share one build/server; an unrelated service on the port is left alone.
New server logs are under `target/launcher/`. No console needs to stay open.
Older scenario saves hidden in Windows alternate streams are recovered
automatically, without deleting their originals or replacing newer normal saves.

## Applying source updates

1. Stop any solve or report and save the sessions you want to keep. A browser
   refresh preserves a running server session; restarting the server does not.
2. Close the GTOpen server window before rebuilding. Windows locks a running
   executable, and it continues to use the old code until restarted. If the
   server was started in the background, stop `gto-server.exe` in Task Manager
   after saving instead.
3. Update the repository, then launch the existing Start menu shortcut or
   `GTOpen.cmd`. Wait for the build to finish and the browser to open.
   If you pull without restarting, the page is newer than the running server
   and shows a "restart GTOpen" note at the top right until you do steps 2-3.
4. Load your saved sessions. Refresh an already-open browser tab to load any
   updated UI text or JavaScript.

The September 2026 performance changes need a rebuild and restart, but no
new shortcut, graphics assets, CUDA runtime, or save-file conversion.
The recorded validation includes resuming both compressed and f32 saves.

## Filename too long

Until late December 2026 this repository held research records with file names
longer than Git on Windows accepts, so a `git clone` or a `git pull` could stop
with "Filename too long". Those records have left the current version, and a new
copy no longer meets the problem.

A copy that stopped this way does not have to be downloaded again. Open
PowerShell in the `GTOpen` folder and run this one line:

```powershell
git config core.longpaths true; git fetch; git reset --hard origin/master; git clean -fdxq research web/research
```

It puts GTOpen's own files back as they are on GitHub, so any edits you made to
them are lost. It also empties the two research folders of everything that is
not GTOpen's, files of your own included. Your saves are not touched.

An older commit still has the long names. To look at one on Windows, run
`git config core.longpaths true` in the folder first.

## Shortcut settings

For the desktop installation at `T:\Dev\GTOpen`:

- Target: `C:\Windows\System32\cmd.exe`
- Arguments: `/c ""T:\Dev\GTOpen\GTOpen.cmd""`
- Start in: `T:\Dev\GTOpen`

Use your own repository path on another machine. Point at the launcher rather
than directly at `target\release\gto-server.exe`, so source updates are rebuilt
and CUDA runtime discovery runs before the server starts.

## Verify the running engine

The compute indicator identifies GPU or CPU after a solve begins. A built or
loaded session alone does not mean CUDA has run; `gpu: false` before solving
is normal. A fallback reason is displayed if GPU initialization fails.
The speed readout uses live progress timings, not the published benchmark rate.

Memory labels distinguish CPU solver arenas from a conservative GPU estimate.
The GPU budget uses available device memory minus safety headroom unless
`SOLVER_GPU_MEM_MB` is set. Packing and scratch reuse can make the final GPU
plan smaller than the full-tree estimate; actual fit is checked at solve time.

For current measured results and validation, see the
[GPU performance report](../research/autoresearch/gpu-pass.md).
