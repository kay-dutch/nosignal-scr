# Build NoSignal.scr, the Windows screensaver.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows-scr.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows-scr.ps1 -Install
#
# The result is dist\NoSignal.scr.  -Install copies it to %SystemRoot%\System32
# (needs an elevated prompt) or, without elevation, to %LOCALAPPDATA%\NoSignal
# and tells you how to pick it.  A .scr is just an .exe with another name.
param([switch]$Install)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

cargo build --profile dist -p nosignal
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path dist | Out-Null
Copy-Item target\dist\nosignal.exe dist\NoSignal.scr -Force
Write-Host "built dist\NoSignal.scr"

if ($Install) {
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($isAdmin) {
        Copy-Item dist\NoSignal.scr (Join-Path $env:SystemRoot "System32\NoSignal.scr") -Force
        Write-Host "installed to System32; choose NoSignal in Settings > Personalization > Lock screen > Screen saver settings"
    } else {
        $dest = Join-Path $env:LOCALAPPDATA "NoSignal"
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        Copy-Item dist\NoSignal.scr $dest -Force
        Write-Host "installed to $dest\NoSignal.scr"
        Write-Host "Right-click it and choose Install, or run it with /s to try it."
    }
}
