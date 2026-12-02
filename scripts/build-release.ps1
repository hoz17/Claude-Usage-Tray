#Requires -Version 5.1
<#
.SYNOPSIS
    Checks, tests, lints and builds Claude Usage Tray, then packs dist\.
.DESCRIPTION
    dist\ClaudeUsageTray.exe            the app; double-click it to install (or run --install)
    dist\ClaudeUsageTray-Uninstall.exe  the uninstaller
    dist\README.md
    dist\LICENSE
.PARAMETER Clean
    Run `cargo clean` first.
.PARAMETER SkipClippy
    Skip `cargo clippy` (e.g. when the clippy component is not installed).
#>
param(
    [switch]$Clean,
    [switch]$SkipClippy
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Invoke-Step([string]$Name, [scriptblock]$Command) {
    Write-Host "==> $Name" -ForegroundColor Cyan
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "$Name failed (exit code $LASTEXITCODE)"
    }
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (Test-Path (Join-Path $cargoBin 'cargo.exe')) {
        $env:PATH = "$cargoBin;$env:PATH"
    } else {
        throw 'cargo not found. Install Rust from https://rustup.rs first.'
    }
}

if ($Clean) { Invoke-Step 'cargo clean' { cargo clean } }
Invoke-Step 'cargo check' { cargo check --all-targets }
Invoke-Step 'cargo test' { cargo test }
if (-not $SkipClippy) {
    Invoke-Step 'cargo clippy' { cargo clippy --all-targets -- -D warnings }
}
Invoke-Step 'cargo build --release' { cargo build --release }

$release = Join-Path $root 'target\release'
$outputs = @('ClaudeUsageTray.exe', 'ClaudeUsageTray-Uninstall.exe')
foreach ($name in $outputs) {
    if (-not (Test-Path (Join-Path $release $name))) { throw "Build output not found: $name" }
}

# A copy running from dist\ locks the file: ask it to exit cleanly first.
$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$distExe = Join-Path $dist 'ClaudeUsageTray.exe'
Get-Process -Name 'ClaudeUsageTray' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ($_.Path -ieq $distExe) } |
    ForEach-Object {
        Write-Host "Stopping the copy running from dist\ (pid $($_.Id))"
        Start-Process -FilePath $_.Path -ArgumentList '--exit' -Wait
        if (-not $_.WaitForExit(5000)) { $_ | Stop-Process -Force }
    }

# Remove files from older layouts (PowerShell installers are no longer used).
foreach ($old in @('install.ps1', 'uninstall.ps1')) {
    Remove-Item (Join-Path $dist $old) -ErrorAction SilentlyContinue
}
foreach ($name in $outputs) {
    Copy-Item (Join-Path $release $name) $dist -Force
}
Copy-Item (Join-Path $root 'README.md') $dist -Force
Copy-Item (Join-Path $root 'LICENSE') $dist -Force

Write-Host ''
foreach ($name in $outputs) {
    $f = Get-Item (Join-Path $dist $name)
    Write-Host ("Built: {0} ({1} KB)" -f $f.FullName, [math]::Round($f.Length / 1KB)) -ForegroundColor Green
}
Write-Host "Distribution folder: $dist" -ForegroundColor Green
