# Give the graphics card to the GTOpen app while it is in use (Windows).
#   powershell -File tools\datagen\yield-to-app.ps1                 run it (one copy per machine)
#   powershell -File tools\datagen\yield-to-app.ps1 -Install        start it at every sign-in
#   powershell -File tools\datagen\yield-to-app.ps1 -Remove         take that away again
# For a machine that runs the pool generator unattended (keep-running.cmd)
# AND serves the GTOpen app, for example through a tunnel while you travel.
# While the app solves anything (a postflop or Preflop Lab solve, a report, a
# My Hands check, a three-player solve, WHY), or someone has it open through
# the tunnel, this pauses the generator: it writes datagen_out\STOP and ends
# the generator's solve, so the card is free within seconds. When the app has
# been quiet for -QuietMinutes it deletes the stop file and starts the
# generator's task again. The solve that was cut short is solved again and is
# not counted as a failed try.
# It only ever removes a stop file it wrote itself (first word "yield"): a
# pause made by hand stays a pause.
# To switch it off: create the file OFF beside its log (the generator then
# runs without pausing), or run it with -Remove.
# What it did is in yield-to-app.log; yield-to-app.json holds the present state.
# See docs/contribute-compute.md, "Running unattended".
param(
    # the app's port on this machine
    [int]$Port = 3737,
    # the checkout whose generator is paused (default: the one this file is in)
    [string]$Datagen = '',
    # the app must be quiet this long before the generator comes back
    [double]$QuietMinutes = 10,
    # an open page with no solve running holds the pause no longer than this
    [double]$PresenceMinutes = 30,
    # the scheduled task that starts the generator (autostart.cmd makes it)
    [string]$Task = 'GTOpen generator',
    # process names of the tunnel that serves the app to the outside
    [string[]]$Tunnel = @('devtunnel'),
    # where the log, the state file and the OFF switch live (default: this folder)
    [string]$Dir = '',
    [double]$PollSeconds = 2,
    [switch]$Install,
    [switch]$Remove
)
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
if (-not $Datagen) { $Datagen = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent }
if (-not $Dir) { $Dir = $PSScriptRoot }
$taskName = 'GTOpen yield'

if ($Remove) {
    if (Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue) {
        Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
        Write-Host "Removed the task `"$taskName`". A copy that is running goes on until sign-out: create the file OFF in $Dir to switch it off now."
    } else {
        Write-Host "There is no task `"$taskName`"."
    }
    exit 0
}
if ($Install) {
    $user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
    $arg = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`" -Port $Port -Datagen `"$Datagen`" -QuietMinutes $QuietMinutes -PresenceMinutes $PresenceMinutes -Task `"$Task`" -Dir `"$Dir`""
    $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $arg -WorkingDirectory $Dir
    $atLogon = New-ScheduledTaskTrigger -AtLogOn -User $user
    $every = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(15) -RepetitionInterval (New-TimeSpan -Minutes 15)
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
        -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger @($atLogon, $every) -Settings $settings `
        -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName $taskName
    Write-Host "Done. The task `"$taskName`" pauses the generator while GTOpen on port $Port is in use. Its log: $(Join-Path $Dir 'yield-to-app.log')"
    exit 0
}

$out = Join-Path $Datagen 'datagen_out'
$stopFile = Join-Path $out 'STOP'
$offFile = Join-Path $Dir 'OFF'
$log = Join-Path $Dir 'yield-to-app.log'
$stateFile = Join-Path $Dir 'yield-to-app.json'
New-Item -ItemType Directory -Force -Path $Dir | Out-Null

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
# The same list as the app's own "the user wants the solver" (share.rs, busy).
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
# open from outside. A page open on this machine itself does not count.
function Tunnel-Active {
    $ids = @(Get-Process -Name $Tunnel -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    if (-not $ids.Count) { return $false }
    $c = @(Get-NetTCPConnection -RemotePort $Port -State Established -ErrorAction SilentlyContinue |
        Where-Object { $ids -contains $_.OwningProcess })
    $c.Count -gt 0
}

# This checkout's generator processes (never a validator's "datagen verify",
# never a generator of another checkout): the rule of keep-running.ps1.
function Find-Generators {
    $mine = Join-Path $Datagen 'target\release\solve-cli.exe'
    @(Get-CimInstance Win32_Process -Filter "Name='solve-cli.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'datagen\s+run' -and $_.ExecutablePath -eq $mine } |
        ForEach-Object { $_.ProcessId })
}

function End-Process([int]$id) {
    Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
}

function Start-GeneratorTask {
    & schtasks.exe /run /tn $Task | Out-Null
}

# for tests: replace the four functions above
if ($env:GTOPEN_YIELD_STUBS) { . $env:GTOPEN_YIELD_STUBS }

function Own-Stop {
    if (-not (Test-Path -LiteralPath $stopFile)) { return $false }
    $first = Get-Content -LiteralPath $stopFile -TotalCount 1 -ErrorAction SilentlyContinue
    "$first" -like 'yield*'
}

# The generator counts how often an example was started and leaves it out the
# third time. A solve this script cut short did nothing wrong: take that try back.
function Forgive-Try {
    Get-ChildItem -Path (Join-Path $out '*') -Directory -ErrorAction SilentlyContinue | ForEach-Object {
        Get-ChildItem -LiteralPath $_.FullName -Filter '*.part.tries' -File -ErrorAction SilentlyContinue | ForEach-Object {
            $t = "$(Get-Content -LiteralPath $_.FullName -TotalCount 1 -ErrorAction SilentlyContinue)"
            if ($t -match '^\s*(\d+) (\d+)\s*$' -and [int]$Matches[2] -ge 1) {
                Set-Content -LiteralPath $_.FullName -Value "$($Matches[1]) $([int]$Matches[2] - 1)" -Encoding Ascii
            }
        }
    }
}

# End a generator that is on the card. Returns how many were ended.
function Sweep {
    $ended = 0
    foreach ($id in (Find-Generators)) { End-Process $id; $ended++ }
    if ($ended) { Forgive-Try }
    $ended
}

$script:pauses = 0
function Write-State([string]$state, [string]$why) {
    $o = [ordered]@{
        state = $state; why = $why; since = (Get-Date -Format 's'); pauses = $script:pauses
        port = $Port; quiet_minutes = $QuietMinutes
    }
    ($o | ConvertTo-Json -Compress) | Set-Content -LiteralPath $stateFile -Encoding Ascii -ErrorAction SilentlyContinue
}

# one copy per machine
$mutex = New-Object System.Threading.Mutex($false, 'GTOpenYieldToApp')
$mine = $false
try { $mine = $mutex.WaitOne(0) } catch [System.Threading.AbandonedMutexException] { $mine = $true }
if (-not $mine) {
    Write-Host 'yield-to-app is already running on this machine: nothing to do.'
    exit 0
}

try {
    # keep the log short
    if ((Test-Path -LiteralPath $log) -and (Get-Item -LiteralPath $log).Length -gt 1MB) {
        $tail = Get-Content -LiteralPath $log -Tail 2000
        Set-Content -LiteralPath $log -Value $tail
    }
    Note "yield-to-app started: GTOpen on port $Port, generator in $Datagen, back after $QuietMinutes quiet minutes"
    $never = [datetime]::MinValue
    $lastUse = $never        # the last moment the app was in use
    $lastJob = $never        # the last moment the app was solving
    $lastTunnel = $never
    $presenceFrom = $null    # since when the tunnel has held the page open
    $lastSweep = $never
    $lastLook = $never
    $open = $false
    $paused = Own-Stop       # a pause of ours left by an earlier run
    if ($paused) {
        $lastUse = Get-Date
        Note 'found my own pause from an earlier run: the generator comes back after the quiet time'
    }
    $off = $false
    Write-State $(if ($paused) { 'paused' } else { 'watching' }) ''

    while ($true) {
        $now = Get-Date
        if (Test-Path -LiteralPath $offFile) {
            if (-not $off) {
                $off = $true
                Note 'the file OFF is there: not pausing anything until it is deleted'
                if (Own-Stop) {
                    Remove-Item -LiteralPath $stopFile -Force -ErrorAction SilentlyContinue
                    Start-GeneratorTask
                    Note 'took my pause away and started the generator'
                }
                $paused = $false
                Write-State 'off' ''
            }
            Start-Sleep -Seconds 15
            continue
        }
        if ($off) {
            $off = $false
            Note 'the file OFF is gone: watching again'
            Write-State 'watching' ''
        }

        $job = App-Job
        if ($job) { $lastJob = $now }
        # the connection list is the costly look: every third round is enough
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
        # last solve, whichever is later: a page left open cannot hold the card for days
        $present = $false
        if ($open -and $presenceFrom) {
            $from = $presenceFrom
            if ($lastJob -gt $from) { $from = $lastJob }
            $present = ($now - $from).TotalMinutes -lt $PresenceMinutes
        }
        $why = if ($job) { $job } elseif ($present) { 'the page is open through the tunnel' } else { '' }

        if ($why) {
            $lastUse = $now
            if (-not (Test-Path -LiteralPath $stopFile)) {
                Set-Content -LiteralPath $stopFile -Value "yield $(Get-Date -Format 's') $why" -Encoding Ascii
                $ended = Sweep
                $lastSweep = $now
                $paused = $true
                $script:pauses++
                Note "GTOpen is in use ($why): paused the generator$(if ($ended) { ' and ended its solve' } else { ' (it was not solving)' })"
                Write-State 'paused' $why
            } elseif ($paused -and (Own-Stop) -and ($now - $lastSweep).TotalSeconds -ge 10) {
                # a generator that was only just starting when the pause came
                $lastSweep = $now
                if ((Sweep) -gt 0) { Note 'ended a generator that started during the pause' }
            }
        } elseif ($paused) {
            if (-not (Own-Stop)) {
                # someone deleted the stop file or made the pause their own
                $paused = $false
                Note 'my pause is gone or was replaced by hand: leaving the generator as it is'
                Write-State 'watching' ''
            } elseif (($now - $lastUse).TotalMinutes -ge $QuietMinutes) {
                Remove-Item -LiteralPath $stopFile -Force -ErrorAction SilentlyContinue
                Start-GeneratorTask
                $paused = $false
                Note "GTOpen has been quiet for $QuietMinutes minutes: started the generator again"
                Write-State 'watching' ''
            }
        }
        Start-Sleep -Milliseconds ([int]($PollSeconds * 1000))
    }
} finally {
    Note 'yield-to-app ended'
    $mutex.ReleaseMutex()
}
