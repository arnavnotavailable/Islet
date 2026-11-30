<#
.SYNOPSIS
  Measures Islet's memory and CPU use.

.DESCRIPTION
  Launches islet.exe (closing any running copy first), optionally puts it in a
  given state, waits, then reports:
    - private working set (what Task Manager shows as "Memory")
    - private bytes (commit)
    - CPU % of one core over a quiet sampling window after the wait
    - total CPU time since launch
  Also measures CPU while the notch morphs open/closed repeatedly.

.EXAMPLE
  ./perf/measure.ps1                     # idle, 30 s
  ./perf/measure.ps1 -State expanded
  ./perf/measure.ps1 -State animate -Seconds 10
#>
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\islet.exe"),
    [ValidateSet("idle", "expanded", "animate")]
    [string]$State = "idle",
    [int]$Seconds = 30,
    [int]$SampleSeconds = 10
)

$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path

# Stop any running copy so we measure a fresh process.
Get-Process islet -ErrorAction SilentlyContinue | ForEach-Object { & $Exe --quit; Start-Sleep -Milliseconds 500 }
Get-Process islet -ErrorAction SilentlyContinue | Stop-Process -Force

$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Exe -PassThru
# Startup to visible window.
while (-not (Get-Process -Id $p.Id).MainWindowHandle -and $sw.ElapsedMilliseconds -lt 5000) {
    Start-Sleep -Milliseconds 5
}
$startupMs = $sw.ElapsedMilliseconds

function PrivateWS([int]$id) {
    # Match the counter instance by PID ("islet", "islet#1", ...).
    $inst = (Get-Counter "\Process(islet*)\ID Process" -ErrorAction SilentlyContinue).CounterSamples |
        Where-Object { $_.CookedValue -eq $id } | Select-Object -First 1
    if (-not $inst) { return $null }
    $name = $inst.InstanceName
    (Get-Counter "\Process($name)\Working Set - Private").CounterSamples[0].CookedValue
}

Start-Sleep -Milliseconds 500
switch ($State) {
    "expanded" { & $Exe --expand }
    "animate" { }
}

if ($State -eq "animate") {
    $p.Refresh(); $cpu0 = $p.TotalProcessorTime.TotalMilliseconds
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    while ($t0.Elapsed.TotalSeconds -lt $Seconds) {
        & $Exe --toggle
        Start-Sleep -Milliseconds 450
    }
    $p.Refresh(); $cpu1 = $p.TotalProcessorTime.TotalMilliseconds
    $pct = ($cpu1 - $cpu0) / $t0.Elapsed.TotalMilliseconds * 100
} else {
    Start-Sleep -Seconds $Seconds
    $p.Refresh(); $cpu0 = $p.TotalProcessorTime.TotalMilliseconds
    Start-Sleep -Seconds $SampleSeconds
    $p.Refresh(); $cpu1 = $p.TotalProcessorTime.TotalMilliseconds
    $pct = ($cpu1 - $cpu0) / ($SampleSeconds * 1000) * 100
}

$p.Refresh()
$ws = PrivateWS $p.Id
$size = (Get-Item $Exe).Length

[pscustomobject]@{
    State                 = $State
    "Startup (ms)"        = $startupMs
    "Private WS (MB)"     = if ($ws) { [math]::Round($ws / 1MB, 2) } else { "n/a" }
    "Private bytes (MB)"  = [math]::Round($p.PrivateMemorySize64 / 1MB, 2)
    "CPU % (one core)"    = [math]::Round($pct, 3)
    "CPU time total (ms)" = [math]::Round($p.TotalProcessorTime.TotalMilliseconds, 0)
    "Threads"             = $p.Threads.Count
    "Handles"             = $p.HandleCount
    "Exe size (KB)"       = [math]::Round($size / 1KB, 0)
} | Format-List

& $Exe --quit
