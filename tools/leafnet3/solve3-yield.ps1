# Solve a folder of exported three-player flops on the graphics card and step
# aside while the GTOpen app is in use (Windows).
#   powershell -File tools\leafnet3\solve3-yield.ps1 -Dir LEAVES -Cli path\to\solve-cli.exe
# LEAVES is a folder made by `solve-cli datagen leaves3` (it holds inputs3.jsonl);
# the solves go to LEAVES\job3-leaves.jsonl. `solve-cli datagen solve3` does the
# solving and carries on where it stopped, so this script only decides when it
# may run: while the app solves anything (a postflop or Preflop Lab solve, a
# report, a My Hands check, a three-player solve, WHY), or someone has it open
# through the tunnel, it ends its own solve, so the card is free within
# seconds, and starts it again when the app has been quiet for -QuietMinutes.
# The solve that was cut short is solved again.
# It only ever ends the solve it started itself. To stop it for good: create
# the file STOP in LEAVES. What it did is in LEAVES\solve3-yield.log.
# The rules for "the app is in use" are those of tools\datagen\yield-to-app.ps1.
param(
    [Parameter(Mandatory = $true)][string]$Dir,
    [Parameter(Mandatory = $true)][string]$Cli,
    # the checkout to run in (solve-cli reads its cache and nets relative to it)
    [string]$Repo = '',
    # the app's port on this machine
    [int]$Port = 3737,
    [double]$QuietMinutes = 10,
    [double]$PresenceMinutes = 30,
    [string[]]$Tunnel = @('devtunnel'),
    # passed on to solve3
    [double]$MaxVram = 27,
    [double]$ReserveGb = 6,
    [double]$MaxMinutes = 60,
    [double]$PollSeconds = 2,
    # for a dry run: start this program (with these arguments) instead of solve-cli
    [string]$Stand = '',
    [string[]]$StandArgs = @()
)
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
if (-not $Repo) { $Repo = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent }
$Dir = (Resolve-Path -LiteralPath $Dir).Path
$log = Join-Path $Dir 'solve3-yield.log'
$stopFile = Join-Path $Dir 'STOP'

function Note([string]$text) {
    $line = "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')  $text"
    Write-Host $line
    Add-Content -LiteralPath $log -Value $line -ErrorAction SilentlyContinue
}

function Get-Json([string]$path) {
    try { Invoke-RestMethod -Uri "http://127.0.0.1:$Port$path" -TimeoutSec 3 } catch { $null }
}

# What the app is solving right now: a word for the log, '' when it is idle,
# $null when it does not answer (closed or restarting: nothing wants the card).
function App-Job {
    $s = Get-Json '/api/status'
    if ($null -eq $s) { return $null }
    if ($s.state -eq 'running') { return 'a postflop solve' }
    $s = Get-Json '/api/preflop/status'
    if ($s -and $s.state -eq 'running') { return 'a Preflop Lab solve' }
    $s = Get-Json '/api/reports/status'
    if ($s -and $s.running) { return 'a report' }
    $s = Get-Json '/api/hands/status'
    if ($s -and $s.running) { return 'a My Hands check' }
    $s = Get-Json '/api/mw/status'
    if ($s -and ($s.state -eq 'running' -or $s.state -eq 'building')) { return 'a three-player solve' }
    $s = Get-Json '/api/why/progress'
    if ($s -and $s.running) { return 'WHY' }
    ''
}

# True while the tunnel holds a connection to the app: someone has the page
# open from outside.
function Tunnel-Active {
    $ids = @(Get-Process -Name $Tunnel -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    if (-not $ids.Count) { return $false }
    $c = @(Get-NetTCPConnection -RemotePort $Port -State Established -ErrorAction SilentlyContinue |
        Where-Object { $ids -contains $_.OwningProcess })
    $c.Count -gt 0
}

# for tests: replace the two functions above
if ($env:GTOPEN_YIELD_STUBS) { . $env:GTOPEN_YIELD_STUBS }

$script:starts = 0
function Start-Solve {
    $script:starts++
    $n = $script:starts
    $out = Join-Path $Dir ("solve3-run{0:d3}.out.log" -f $n)
    $err = Join-Path $Dir ("solve3-run{0:d3}.err.log" -f $n)
    $file = $Cli
    $a = @('datagen', 'solve3', "`"$Dir`"", '--max-vram', "$MaxVram", '--reserve-gb', "$ReserveGb",
        '--max-minutes', "$MaxMinutes")
    if ($Stand) {
        $file = $Stand
        $a = $StandArgs
    }
    $p = if ($a.Count) {
        Start-Process -FilePath $file -ArgumentList $a -WorkingDirectory $Repo -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput $out -RedirectStandardError $err
    } else {
        Start-Process -FilePath $file -WorkingDirectory $Repo -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput $out -RedirectStandardError $err
    }
    $null = $p.Handle   # so that the exit code can be read once it has ended
    $p
}

# How many examples the folder asks for, and how many have a line in the result.
function Progress {
    $want = 0
    foreach ($l in [System.IO.File]::ReadLines((Join-Path $Dir 'inputs3.jsonl'))) { if ($l.Trim()) { $want++ } }
    $have = 0
    $result = Join-Path $Dir 'job3-leaves.jsonl'
    if (Test-Path -LiteralPath $result) {
        $fs = [System.IO.File]::Open($result, 'Open', 'Read', 'ReadWrite')
        try {
            $r = New-Object System.IO.StreamReader($fs)
            while ($null -ne ($l = $r.ReadLine())) {
                if ($l -match '"type"\s*:\s*"(example|skipped)"') { $have++ }
            }
        } finally { $fs.Dispose() }
    }
    @($have, $want)
}

if (-not (Test-Path -LiteralPath (Join-Path $Dir 'inputs3.jsonl'))) {
    Write-Host "$Dir holds no inputs3.jsonl (make it with: solve-cli datagen leaves3 GAME --out $Dir)"
    exit 1
}
Note "solve3-yield started: $Dir, GTOpen on port $Port, back after $QuietMinutes quiet minutes"
$never = [datetime]::MinValue
$lastUse = $never
$lastJob = $never
$lastTunnel = $never
$presenceFrom = $null
$lastLook = $never
$open = $false
$proc = $null
$ended = $false       # we ended the running solve ourselves
$failures = 0
$waitUntil = $never   # after a failure: not before this
$doneAtStart = 0
try {
    while ($true) {
        $now = Get-Date
        if (Test-Path -LiteralPath $stopFile) {
            Note 'the file STOP is there: stopping'
            break
        }
        $job = App-Job
        if ($job) { $lastJob = $now }
        if (($now - $lastLook).TotalSeconds -ge 3 * $PollSeconds) {
            $open = Tunnel-Active
            $lastLook = $now
        }
        if ($open) {
            if (-not $presenceFrom) { $presenceFrom = $now }
            $lastTunnel = $now
        } elseif ($presenceFrom -and ($now - $lastTunnel).TotalMinutes -gt 2) {
            $presenceFrom = $null
        }
        # an open page counts for $PresenceMinutes from when it opened or from the
        # last solve, whichever is later
        $present = $false
        if ($open -and $presenceFrom) {
            $from = $presenceFrom
            if ($lastJob -gt $from) { $from = $lastJob }
            $present = ($now - $from).TotalMinutes -lt $PresenceMinutes
        }
        $why = if ($job) { $job } elseif ($present) { 'the page is open through the tunnel' } else { '' }

        $running = $proc -and -not $proc.HasExited
        if ($why) {
            $lastUse = $now
            if ($running) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                $ended = $true
                $p = Progress
                Note "GTOpen is in use ($why): ended my solve ($($p[0]) of $($p[1]) done)"
            }
        } elseif ($proc -and -not $running) {
            # the solve ended by itself, or we ended it earlier
            $code = $proc.ExitCode
            $proc = $null
            $p = Progress
            if ($ended) {
                $ended = $false
            } elseif ($p[0] -ge $p[1]) {
                Note "all $($p[1]) examples have a result: done"
                break
            } else {
                if ($p[0] -gt $doneAtStart) { $failures = 0 }   # it got somewhere: not the same fault again
                $failures++
                if ($failures -ge 5) {
                    Note "solve3 ended five times in a row without a new result (last exit code $code, $($p[0]) of $($p[1]) done): giving up"
                    break
                }
                $waitUntil = $now.AddMinutes(2)
                Note "solve3 ended early (exit code $code, $($p[0]) of $($p[1]) done): trying again in two minutes"
            }
        } elseif (-not $proc -and ($now - $lastUse).TotalMinutes -ge $QuietMinutes -and $now -ge $waitUntil) {
            $p = Progress
            if ($p[0] -ge $p[1]) {
                Note "all $($p[1]) examples have a result: done"
                break
            }
            $doneAtStart = $p[0]
            $proc = Start-Solve
            Note "started solve3 (run $($script:starts), $($p[0]) of $($p[1]) done)"
        }
        Start-Sleep -Milliseconds ([int]($PollSeconds * 1000))
    }
} finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        Note 'ended my solve'
    }
    Note 'solve3-yield ended'
}
