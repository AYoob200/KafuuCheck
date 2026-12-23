<#
.SYNOPSIS
    Builds KafuuCheck CLI (`kafuu.exe`) and packages it into a standalone
    Windows GUI Setup installer (`dist/kafuucheck-setup-windows-x86_64.exe`).
#>
[CmdletBinding()]
param(
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $RepoRoot

Write-Host "[1/3] Building kafuu-cli (release)..." -ForegroundColor Cyan
cargo build --release --package kafuu-cli
if ($LASTEXITCODE -ne 0) {
    throw "Failed to build kafuu-cli (exit code $LASTEXITCODE)"
}

$PayloadExe = Join-Path $RepoRoot "target\release\kafuu.exe"
if (-not (Test-Path $PayloadExe)) {
    throw "Expected payload binary not found at: $PayloadExe"
}

Write-Host "[2/3] Building kafuu-installer GUI Setup (release)..." -ForegroundColor Cyan
$env:KAFUU_PAYLOAD_EXE = $PayloadExe
cargo build --release --package kafuu-installer
if ($LASTEXITCODE -ne 0) {
    throw "Failed to build kafuu-installer (exit code $LASTEXITCODE)"
}

Write-Host "[3/3] Copying release artifacts to '$OutDir'..." -ForegroundColor Cyan
$FullOutDir = Join-Path $RepoRoot $OutDir
New-Item -ItemType Directory -Force -Path $FullOutDir | Out-Null

$SetupSrc = Join-Path $RepoRoot "target\release\kafuucheck-setup.exe"
$SetupDst = Join-Path $FullOutDir "kafuucheck-setup-windows-x86_64.exe"
$PortableDst = Join-Path $FullOutDir "kafuucheck-windows-x86_64.exe"

Copy-Item -Force $SetupSrc $SetupDst
Copy-Item -Force $PayloadExe $PortableDst

$SetupSizeMB = [Math]::Round((Get-Item $SetupDst).Length / 1MB, 2)
Write-Host ""
Write-Host "Build succeeded!" -ForegroundColor Green
Write-Host "  GUI Setup Installer : $SetupDst ($SetupSizeMB MB)"
Write-Host "  Portable CLI Binary : $PortableDst"
