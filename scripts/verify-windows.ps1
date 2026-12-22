#Requires -Version 7.0
<#
.SYNOPSIS
  MuseCanvas Windows release & platform verification checklist (rerunnable, offline-safe).
.DESCRIPTION
  Runs automated checks and prints manual verification gates for installation, legacy DB
  upgrade, restart persistence, Windows Credential Manager, DPI/960x600 scaling, HTML/SVG
  sandbox isolation, Chinese/space paths, backup/restore, and uninstall data retention.
  Never touches the real user DB, real OS Credential Manager entries, or external APIs.
#>
[CmdletBinding()]
param(
  [switch]$IncludeAppBuild,
  [switch]$SkipRustTests,
  [switch]$SkipFrontendChecks
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$TempDir = Join-Path $RepoRoot 'src-tauri\target\tmp'
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
$env:TEMP = $TempDir
$env:TMP = $TempDir

Write-Host "=== MuseCanvas Windows Verification ===" -ForegroundColor Cyan
Write-Host "Repo: $RepoRoot"
Write-Host "OS: $([System.Runtime.InteropServices.RuntimeInformation]::OSDescription)"
Write-Host "PS: $($PSVersionTable.PSVersion)"
Write-Host "Temp: $TempDir"
Write-Host ""

$Results = [System.Collections.Generic.List[PSCustomObject]]::new()

function Add-Check {
  param([string]$Name, [string]$Status, [string]$Detail)
  $Results.Add([PSCustomObject]@{ Check = $Name; Status = $Status; Detail = $Detail })
  $color = switch ($Status) {
    'PASS' { 'Green' }
    'FAIL' { 'Red' }
    'BLOCKED' { 'Yellow' }
    default { 'Gray' }
  }
  Write-Host ("[{0}] {1} - {2}" -f $Status, $Name, $Detail) -ForegroundColor $color
}

# 1. Host & toolchain checks
foreach ($tool in @('bun', 'cargo', 'rustc')) {
  $cmd = Get-Command $tool -ErrorAction SilentlyContinue
  if ($null -eq $cmd) {
    Add-Check "Toolchain:$tool" 'FAIL' "$tool not found on PATH"
  } else {
    $ver = (& $tool --version 2>&1 | Select-Object -First 1)
    Add-Check "Toolchain:$tool" 'PASS' "$ver"
  }
}

# 2. Chinese + space path smoke test using isolated temp directory
$ChineseDir = Join-Path $TempDir '中文路径 测试\MuseCanvas Backup'
try {
  New-Item -ItemType Directory -Force -Path $ChineseDir | Out-Null
  $ProbeFile = Join-Path $ChineseDir '测试文件.txt'
  Set-Content -Path $ProbeFile -Value 'MuseCanvas-中文路径验证' -Encoding UTF8
  $ReadBack = (Get-Content -Path $ProbeFile -Raw -Encoding UTF8).Trim()
  if ($ReadBack -eq 'MuseCanvas-中文路径验证') {
    Add-Check 'ChinesePathIO' 'PASS' $ChineseDir
  } else {
    Add-Check 'ChinesePathIO' 'FAIL' 'UTF-8 roundtrip mismatch'
  }
} catch {
  Add-Check 'ChinesePathIO' 'FAIL' $_.Exception.Message
} finally {
  Remove-Item -Recurse -Force (Join-Path $TempDir '中文路径 测试') -ErrorAction SilentlyContinue
}

# 3. Frontend checks
if (-not $SkipFrontendChecks) {
  Push-Location $RepoRoot
  try {
    & bun run check:tokens
    if ($LASTEXITCODE -eq 0) { Add-Check 'Frontend:check:tokens' 'PASS' 'design tokens clean' }
    else { Add-Check 'Frontend:check:tokens' 'FAIL' "exit $LASTEXITCODE" }

    & bun run typecheck
    if ($LASTEXITCODE -eq 0) { Add-Check 'Frontend:typecheck' 'PASS' 'strict tsc clean' }
    else { Add-Check 'Frontend:typecheck' 'FAIL' "exit $LASTEXITCODE" }

    & bun test --isolate
    if ($LASTEXITCODE -eq 0) { Add-Check 'Frontend:test' 'PASS' 'bun test passed' }
    else { Add-Check 'Frontend:test' 'FAIL' "exit $LASTEXITCODE" }

    & bun run build
    if ($LASTEXITCODE -eq 0) { Add-Check 'Frontend:build' 'PASS' 'vite build succeeded' }
    else { Add-Check 'Frontend:build' 'FAIL' "exit $LASTEXITCODE" }
  } finally {
    Pop-Location
  }
} else {
  Add-Check 'FrontendChecks' 'SKIP' 'skipped via -SkipFrontendChecks'
}

# 4. Rust offline checks (isolated temp DBs only)
if (-not $SkipRustTests) {
  Push-Location (Join-Path $RepoRoot 'src-tauri')
  try {
    & cargo check --offline
    if ($LASTEXITCODE -eq 0) { Add-Check 'Rust:check' 'PASS' 'cargo check --offline' }
    else { Add-Check 'Rust:check' 'FAIL' "exit $LASTEXITCODE" }

    & cargo test --offline --test upgrade_backup_rollback
    if ($LASTEXITCODE -eq 0) { Add-Check 'Rust:upgrade_backup_rollback' 'PASS' 'isolated DB upgrade/backup/rollback tests' }
    else { Add-Check 'Rust:upgrade_backup_rollback' 'FAIL' "exit $LASTEXITCODE" }

    & cargo test --offline --test updater_signature
    if ($LASTEXITCODE -eq 0) { Add-Check 'Rust:updater_signature' 'PASS' 'Ed25519 signature positive/negative tests (local test key only)' }
    else { Add-Check 'Rust:updater_signature' 'FAIL' "exit $LASTEXITCODE" }

    & cargo test --offline --lib backup
    if ($LASTEXITCODE -eq 0) { Add-Check 'Rust:backup_unit' 'PASS' 'backup unit tests' }
    else { Add-Check 'Rust:backup_unit' 'FAIL' "exit $LASTEXITCODE" }

    & cargo test --offline --lib capabilities
    if ($LASTEXITCODE -eq 0) { Add-Check 'Rust:capabilities' 'PASS' 'capability resolver & evidence tests' }
    else { Add-Check 'Rust:capabilities' 'FAIL' "exit $LASTEXITCODE" }
  } finally {
    Pop-Location
  }
} else {
  Add-Check 'RustTests' 'SKIP' 'skipped via -SkipRustTests'
}

# 5. Optional NSIS installer build (never uploads or signs with fake cert)
if ($IncludeAppBuild) {
  Push-Location $RepoRoot
  try {
    & bun run app:build
    if ($LASTEXITCODE -eq 0) { Add-Check 'Installer:NSIS' 'PASS' 'local NSIS build completed (unsigned / local only)' }
    else { Add-Check 'Installer:NSIS' 'FAIL' "exit $LASTEXITCODE" }
  } finally {
    Pop-Location
  }
} else {
  Add-Check 'Installer:NSIS' 'MANUAL' 'Pass -IncludeAppBuild to build local unsigned NSIS installer'
}

# 6. Manual / Native WebView2 release readiness gates (never auto-faked)
$ManualGates = @(
  @('Install:Clean', 'Install NSIS package on clean Windows user profile; confirm WebView2 launches'),
  @('Upgrade:LegacyDB', 'Back up real DB first, upgrade copy from v4/v6/v7/v8, verify conversations/artifacts/search providers'),
  @('Restart:Persistence', 'Quit & relaunch; confirm split ratio, projects, artifacts, and 7d capability evidence persist without re-probe'),
  @('Keyring:CredentialManager', 'Verify keys live in Windows Credential Manager (service=MuseCanvas, chunking >2048B) and NOT in SQLite'),
  @('Scaling:DPI_960x600', 'Check 100%/125%/150% DPI scaling, 960x600 min window, light/dark, reduced motion'),
  @('Sandbox:HTML_SVG', 'Confirm SVG iframe stays sandbox="" + sanitized; HTML preview loads from the app custom-protocol origin with sandbox="allow-scripts" (no allow-same-origin) and its own CSP; parent DOM / storage / IPC access blocked'),
  @('BackupRestore:LiveApp', 'Export backup to Chinese path, restore into clean test profile, confirm missing-key prompt & zero auto-connect'),
  @('Uninstall:DataRetention', 'Uninstall app via Windows Settings; verify %APPDATA%\net.nextroad.musecanvas user data retention policy'),
  @('Updater:ProductionSigning', 'BLOCKED: tauri-plugin-updater not in offline cache & production signing key not supplied; local Ed25519 tests only')
)
foreach ($gate in $ManualGates) {
  $status = if ($gate[1].StartsWith('BLOCKED:')) { 'BLOCKED' } else { 'MANUAL' }
  Add-Check $gate[0] $status $gate[1]
}

Write-Host ""
Write-Host "=== Summary ===" -ForegroundColor Cyan
$Results | Format-Table -AutoSize
$Failed = @($Results | Where-Object { $_.Status -eq 'FAIL' }).Count
if ($Failed -gt 0) {
  Write-Error "$Failed automated verification check(s) failed."
  exit 1
}
Write-Host "Automated checks completed with 0 failures (manual/blocked items remain explicitly flagged)." -ForegroundColor Green
