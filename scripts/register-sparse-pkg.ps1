# Optional: registers a local sparse MSIX package identity for Islet so Windows
# grants access to `UserNotificationListener` (live OS toast mirroring).
# Requires Windows Developer Mode enabled.

param(
    [string]$ExeDir = (Resolve-Path "$PSScriptRoot\..\target\release").Path
)

$ErrorActionPreference = "Stop"
$manifest = Join-Path $PSScriptRoot "AppxManifest.xml"
$outPkg = Join-Path $env:TEMP "islet-sparse.msix"

if (-not (Test-Path (Join-Path $ExeDir "islet.exe"))) {
    throw "islet.exe not found in $ExeDir. Run cargo build --release first."
}

$makeappx = Get-Command makeappx.exe -ErrorAction SilentlyContinue
if (-not $makeappx) {
    throw "makeappx.exe not found (install Windows SDK). You can still use Islet unpackaged with Connectors v2 notifications."
}

& $makeappx pack /d $PSScriptRoot /p $outPkg /nv /o | Out-Null
Add-AppxPackage -Path $outPkg -ExternalLocation $ExeDir
Write-Host "Registered sparse package identity for $ExeDir\islet.exe"
Write-Host "Restart Islet to enable UserNotificationListener."
