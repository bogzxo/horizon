<#
.SYNOPSIS
  Runs the Rust bridge client against the real C# Horizon protocol.

.DESCRIPTION
  Builds the disposable .NET reference peer (scripts/verify-bridge/BridgePeer, which plays the editor
  side of the pipe and links the engine's own HorizonBridgeProtocol, PreviewFrameRing,
  GameAgentProtocol and input sources, unchanged), then runs the ignored tests of
  crates/horizon-bridge/tests/csharp_interop.rs one at a time. Each test starts one peer process on a
  pipe name of its own, with bounded waits, and kills the peer if it is still alive at the end.

  Nothing leaves this computer: the pipes are local, no endpoint is contacted, nothing is installed
  or published. The peer and its build output go to $OutDir (on C:, not in the repository). The
  engine, Hex and Cargo.lock are not touched.

.PARAMETER OutDir
  Where the peer is built. Default: %LOCALAPPDATA%\HorizonBridgeVerify

.PARAMETER TargetDir
  Cargo target directory. Default: the CARGO_TARGET_DIR already set, else
  %LOCALAPPDATA%\HorizonNativePhase1

.PARAMETER Filter
  Optional test name filter (session, reconnect, bounds, stalled_editor).

.PARAMETER SkipBuild
  Use the peer built by an earlier run.
#>
[CmdletBinding()]
param(
    [string]$OutDir = (Join-Path $env:LOCALAPPDATA 'HorizonBridgeVerify'),
    [string]$TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $env:LOCALAPPDATA 'HorizonNativePhase1' }),
    [string]$Filter = '',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot   # the rust folder
$peerProject = Join-Path $PSScriptRoot 'verify-bridge\BridgePeer\BridgePeer.csproj'

$env:HORIZON_BRIDGE_VERIFY_OUT = $OutDir
$env:CARGO_TARGET_DIR = $TargetDir
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '3' }
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

if (-not $SkipBuild) {
    Write-Host "Building the C# reference peer into $OutDir"
    & dotnet build $peerProject -c Release --nologo -v q
    if ($LASTEXITCODE -ne 0) { throw "the peer did not build (exit $LASTEXITCODE)" }
}

$peer = Join-Path $OutDir 'bin\BridgePeer\Release\net11.0\BridgePeer.exe'
if (-not (Test-Path $peer)) { throw "the peer is not at $peer" }
$env:HORIZON_BRIDGE_PEER = $peer

Push-Location $root
try {
    $testArgs = @('test', '-p', 'horizon-bridge', '--test', 'csharp_interop')
    if ($Filter) { $testArgs += $Filter }
    $testArgs += @('--', '--ignored', '--test-threads=1')
    Write-Host "cargo $($testArgs -join ' ')"
    # cargo writes its progress to stderr, which is not an error here
    $ErrorActionPreference = 'Continue'
    $output = & cmd /c "cargo $($testArgs -join ' ') 2>&1"
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    $output | ForEach-Object { Write-Host $_ }
    if ($code -ne 0) { throw "the interop tests failed (exit $code)" }

    # A filter that matched nothing passes with 0 tests, which proves nothing
    $summary = $output | Where-Object { $_ -match '^test result: ok\. (\d+) passed' } | Select-Object -Last 1
    if (-not $summary -or [int]$Matches[1] -lt 1) { throw 'no interop test ran' }
    Write-Host "Interop checks passed: $($Matches[1]) tests against the C# peer."
}
finally {
    Pop-Location
}
