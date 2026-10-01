<#
.SYNOPSIS
    PWNGHOST-RS build-verification harness (Windows entrypoint).

.DESCRIPTION
    Runs EVERY shipping build leg for the Raspberry Pi images inside the
    pwnghost-rs-builder:latest container and prints a pass/fail/skip table.

    The leg definitions live in tools/verify/verify-builds.sh (single source
    of truth). This script drives Docker on Windows and hands off to that
    script's --in-container mode, which runs:
      * armv6  (arm-unknown-linux-gnueabihf)  with --features pwnghost-rs/hardware
        --features pwnghost-rs/linux-gpio, exactly as Dockerfile.builder:126-130
      * armv7  (armv7-unknown-linux-gnueabihf) with the same features
      * aarch64 (aarch64-unknown-linux-gnu)    with the same features, but ONLY
        if the image has the target AND aarch64-linux-gnu-gcc (a parallel agent
        is adding this right now) - otherwise reported SKIPPED
      * host-check  (cargo check --workspace, default features)
      * cargo-test  (cargo test --workspace)

    The checkout is mounted READ-ONLY at /workspace; cargo artifacts go to the
    named volume 'pwnghost-verify-target' so nothing is written into your tree
    and rebuilds are incremental.

    Exit code 0 = all legs passed (skips are not failures), 1 = a leg failed,
    2 = harness/usage error. Safe to use as a pre-flash gate and in CI.

.PARAMETER Image
    Builder image to run inside (default pwnghost-rs-builder:latest).

.PARAMETER TargetVolume
    Docker named volume used for CARGO_TARGET_DIR (default pwnghost-verify-target).

.PARAMETER Only
    Comma-separated subset of legs to run:
    host-check,cargo-test,armv6,armv7,aarch64.

.PARAMETER SkipCross
    Skip the armv6 / armv7 / aarch64 cross builds (fast host-only smoke).

.PARAMETER SkipTest
    Skip the `cargo test --workspace` leg.

.EXAMPLE
    .\tools\verify\verify-builds.ps1

.EXAMPLE
    .\tools\verify\verify-builds.ps1 -SkipCross -SkipTest
#>
[CmdletBinding()]
param(
    [string]$Image       = "pwnghost-rs-builder:latest",
    [string]$TargetVolume = "pwnghost-verify-target",
    [string]$Only        = "",
    [switch]$SkipCross,
    [switch]$SkipTest
)

$ErrorActionPreference = "Stop"

# Repo root = two levels up from tools\verify.
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
# Docker on Windows needs forward slashes:  I:\PWNGHOST-RS -> I:/PWNGHOST-RS
$mount = $repoRoot -replace '\\', '/'

function Fail-Harness {
    param([string]$Message, [int]$Code = 2)
    Write-Output "verify-builds.ps1: ERROR: $Message"
    exit $Code
}

# --- sanity checks ---------------------------------------------------------
$dockerExe = Get-Command docker -ErrorAction SilentlyContinue
if (-not $dockerExe) {
    Fail-Harness "'docker' not found on PATH. Docker Desktop must be installed and running."
}

& docker version --format '{{.Server.Version}}' *> $null
if ($LASTEXITCODE -ne 0) {
    Fail-Harness "cannot talk to the Docker daemon. Is Docker Desktop running?"
}

& docker image inspect $Image *> $null
if ($LASTEXITCODE -ne 0) {
    Fail-Harness "builder image '$Image' not found. Build it with:
    docker build -t $Image -f Dockerfile.builder ."
}

# --- forward options to the in-container runner ----------------------------
$innerArgs = @('/bin/bash', '/workspace/tools/verify/verify-builds.sh', '--in-container')
if ($SkipCross) { $innerArgs += '--skip-cross' }
if ($SkipTest)  { $innerArgs += '--skip-test'  }
if ($Only)      { $innerArgs += @('--only', $Only) }

Write-Output "[verify] host:  $repoRoot"
Write-Output "[verify] image: $Image"
Write-Output "[verify] mount: $mount -> /workspace (READ-ONLY)"
Write-Output "[verify] cargo target dir: /target (named volume '$TargetVolume')"
Write-Output "[verify] launching container..."

$workspaceMount = "${mount}:/workspace:ro"
$targetMount    = "${TargetVolume}:/target"

& docker run --rm `
    -v $workspaceMount `
    -v $targetMount `
    -e "CARGO_TARGET_DIR=/target" `
    $Image `
    @innerArgs

$exitCode = $LASTEXITCODE
Write-Output "[verify] container exit code: $exitCode"
exit $exitCode
