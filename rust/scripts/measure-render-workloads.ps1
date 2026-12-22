<#
.SYNOPSIS
  Runs the opt-in render workloads of tests/render_workloads.rs in release and keeps the raw samples.

.DESCRIPTION
  Not part of verify.ps1 and never run by it. A run builds the root crate in release (long, it
  compiles wgpu and the engine) and then times each workload: every candidate after warmups, in a
  balanced order, one sample per round, nanoseconds per frame. Nothing asserts a speed.

  Only run it on a quiet machine, with the reserved time of the people sharing it agreed: the
  numbers are wall-clock and any other load is in them. The script lists the cargo and rustc
  processes it finds before it starts so the log says how quiet it was.

  Output goes under -OutDir, which must not be on D: (it holds the console text, one JSON file
  per workload with every raw sample, and run.txt with the environment). Build output goes to
  CARGO_TARGET_DIR, by default the shared C: target.

.PARAMETER Filter
  A test name or part of one, e.g. time_compositor. Empty runs all eight.
.PARAMETER Rounds
  Rounds per workload, rounded up by the harness to a multiple of twice the number of candidates.
.PARAMETER Warmups
  Warmup samples per candidate.
.PARAMETER Inner
  Frames per sample. Empty keeps each workload's own default. An edit workload needs an even number.
.PARAMETER Build
  Only build (cargo test --no-run), do not time anything.
#>
[CmdletBinding()]
param(
  [string]$Filter = "",
  [int]$Rounds = 16,
  [int]$Warmups = 3,
  [int]$Inner = 0,
  [string]$OutDir = "",
  [switch]$Build
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "C:\Users\bogdan\AppData\Local\HorizonNativePhase1" }
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "3" }
$env:CARGO_INCREMENTAL = "0"

if (-not $OutDir) {
  $OutDir = Join-Path "C:\Users\bogdan\AppData\Local\HorizonWorkloads" (Get-Date -Format "yyyyMMdd-HHmmss")
}
if ($OutDir.StartsWith("D:", [StringComparison]::OrdinalIgnoreCase) -or $env:CARGO_TARGET_DIR.StartsWith("D:", [StringComparison]::OrdinalIgnoreCase)) {
  throw "Keep the output and the target directory off D: (OutDir=$OutDir, CARGO_TARGET_DIR=$env:CARGO_TARGET_DIR)."
}

Push-Location $root
try {
  if ($Build) {
    cargo test -p horizon --release --test render_workloads --no-run
    exit $LASTEXITCODE
  }

  New-Item -ItemType Directory -Force $OutDir | Out-Null
  $busy = @(Get-Process cargo, rustc, rust-analyzer -ErrorAction SilentlyContinue)
  $cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
  $power = (powercfg /getactivescheme) -join " "
  @(
    "started      $(Get-Date -Format o)"
    "cpu          $cpu"
    "power plan   $power"
    "other cargo/rustc/rust-analyzer processes at start: $($busy.Count)"
    "target dir   $env:CARGO_TARGET_DIR"
    "plan         warmups=$Warmups rounds=$Rounds inner=$(if ($Inner -gt 0) { $Inner } else { 'workload default' })"
    "filter       '$Filter'"
    "git head     $(git rev-parse --short HEAD 2>$null)  (dirty files: $((git status --porcelain 2>$null | Measure-Object).Count))"
  ) | Tee-Object -FilePath (Join-Path $OutDir "run.txt")

  $env:HORIZON_WORKLOAD_OUT = $OutDir
  $env:HORIZON_WORKLOAD_ROUNDS = "$Rounds"
  $env:HORIZON_WORKLOAD_WARMUPS = "$Warmups"
  if ($Inner -gt 0) { $env:HORIZON_WORKLOAD_INNER = "$Inner" }

  $cargoArgs = @("test", "-p", "horizon", "--release", "--test", "render_workloads", "--", "--ignored", "--nocapture", "--test-threads=1")
  if ($Filter) { $cargoArgs += $Filter }
  & cargo @cargoArgs 2>&1 | Tee-Object -FilePath (Join-Path $OutDir "console.txt")
  $code = $LASTEXITCODE
  "finished     $(Get-Date -Format o)  exit $code" | Tee-Object -FilePath (Join-Path $OutDir "run.txt") -Append
  exit $code
}
finally {
  Pop-Location
}
