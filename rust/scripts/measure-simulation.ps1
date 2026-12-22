<#
.SYNOPSIS
  Release paired CPU workloads of horizon-physics2d and horizon-tilemap: build them once, then run
  the built executables without Cargo (Windows PowerShell 5.1 and 7+).

.DESCRIPTION
  Three modes. Only -Mode Run measures anything, and it refuses to start without -Window.

    -Mode Plan     prints the commands and the paths. Builds nothing, runs nothing.
    -Mode Build    cargo test --release --no-run for the two targets, one at a time, on the shared C
                   cache. Nothing is run. The test executables are taken from Cargo's JSON messages
                   and written to the manifest with their SHA-256, size and build time. A target whose
                   executable is in the manifest, still has its hash and is newer than every source file of
                   its crate (and Cargo.lock) is not built again, so a warm target costs no cargo call.
                   -Force builds anyway.
    -Mode Run      runs the executables of the manifest directly, never Cargo, one after the other:
                   first the physics2d workloads, then the tilemap one. It checks the hash of each
                   executable against the manifest, checks that nothing that builds is running, and
                   bounds each process by -TimeoutSec (an owned process, killed at the limit).

  The workloads and what they compare are in docs/coverage/simulation-workloads.md. The protocol
  (warmups, rounds, order, statistics) is declared there and in the parameters below, not chosen at
  run time by the tests: this script sets HORIZON_WORKLOAD_WARMUPS, HORIZON_WORKLOAD_ROUNDS and
  HORIZON_WORKLOAD_PASSES for the child and prints them.

  Nothing is written to D:. Logs, the manifest and the summary go to -OutDir (on C:).
  The script sends no keys, moves no mouse, starts no window and kills only the process it started.

.PARAMETER Mode
  Plan (default), Build or Run.

.PARAMETER Window
  Required by -Mode Run. Free text naming the performance window that was reserved for this run,
  for example "14:36-14:39 SAST 2026-12-20". It is written to the summary, it is not parsed.

.PARAMETER Warmups
  Untimed runs of each side before the first timed round. Default 2, at most 10.

.PARAMETER Rounds
  Timed rounds of each pair. Default 9, 1 to 99. The two sides swap who goes first every round.

.PARAMETER Passes
  Passes of the tilemap workload per round. Default 2000.

.PARAMETER TimeoutSec
  Bound for each executable. Default 600.

.PARAMETER IgnoreLoad
  Run even when cargo, rustc, a linker or the game is running. A run with this switch is not a
  measurement and the summary says so.
#>
[CmdletBinding()]
param(
    [ValidateSet('Plan', 'Build', 'Run')]
    [string]$Mode = 'Plan',
    [string]$Window = '',
    [ValidateRange(0, 10)][int]$Warmups = 2,
    [ValidateRange(1, 99)][int]$Rounds = 9,
    [ValidateRange(1, 100000)][int]$Passes = 2000,
    [ValidateRange(10, 7200)][int]$TimeoutSec = 600,
    [string]$TargetDir = 'C:\Users\bogdan\AppData\Local\HorizonNativePhase1',
    [string]$OutDir = '',
    [ValidateSet('physics2d', 'tilemap')]
    [string[]]$Only = @('physics2d', 'tilemap'),
    [switch]$Force,
    [switch]$IgnoreLoad
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $TargetDir 'measure-simulation' }
if ($OutDir -notmatch '^[Cc]:\\') { throw "OutDir must be on C: (got $OutDir)." }
if ($TargetDir -notmatch '^[Cc]:\\') { throw "TargetDir must be on C: (got $TargetDir)." }
$manifestPath = Join-Path $OutDir 'manifest.json'

# What is built and run. `Args` are what the executable is given, `Filter` picks the tests in it.
$targets = [ordered]@{
    physics2d = [pscustomobject]@{
        Name = 'physics2d'
        Crate = 'crates\horizon-physics2d'
        CargoArgs = @('test', '-p', 'horizon-physics2d', '--lib', '--release', '--no-default-features', '--no-run')
        # The lib test executable has the file name "horizon_physics2d-<hash>.exe".
        ExePattern = '^horizon_physics2d-[0-9a-f]+\.exe$'
        Kind = 'lib'
        RunArgs = @('workloads::', '--ignored', '--nocapture', '--test-threads=1')
    }
    tilemap = [pscustomobject]@{
        Name = 'tilemap'
        Crate = 'crates\horizon-tilemap'
        CargoArgs = @('test', '-p', 'horizon-tilemap', '--test', 'resolve_paths_workload', '--release', '--no-default-features', '--no-run')
        ExePattern = '^resolve_paths_workload-[0-9a-f]+\.exe$'
        Kind = 'test'
        RunArgs = @('--ignored', '--nocapture', '--test-threads=1')
    }
}

function Write-Plan {
    Write-Host "Shared target : $TargetDir"
    Write-Host "Output        : $OutDir"
    Write-Host "Protocol      : $Warmups warmups, $Rounds rounds, tilemap $Passes passes a round, first side alternates per round"
    foreach ($name in $Only) {
        $t = $targets[$name]
        Write-Host ""
        Write-Host "[$name] build : cargo $($t.CargoArgs -join ' ')   (cwd $root)"
        Write-Host "[$name] run   : <exe from manifest> $($t.RunArgs -join ' ')   (no Cargo)"
    }
}

function Test-CargoEnvironment {
    $env:CARGO_TARGET_DIR = $TargetDir
    $env:CARGO_BUILD_JOBS = '3'
    $env:CARGO_INCREMENTAL = '0'
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (($env:Path -split ';') -notcontains $cargoBin) { $env:Path = "$cargoBin;$env:Path" }
}

function Get-Sha256([string]$path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant()
}

function Read-Manifest {
    if (Test-Path -LiteralPath $manifestPath) {
        return Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    }
    return $null
}

function Get-NewestSource([string]$crate) {
    $paths = @((Join-Path $root $crate), (Join-Path $root 'Cargo.lock'), (Join-Path $root 'Cargo.toml'))
    $newest = [datetime]::MinValue
    foreach ($p in $paths) {
        if (-not (Test-Path -LiteralPath $p)) { continue }
        $items = if ((Get-Item -LiteralPath $p).PSIsContainer) {
            Get-ChildItem -LiteralPath $p -Recurse -File -Include *.rs, Cargo.toml, *.wgsl
        } else { Get-Item -LiteralPath $p }
        foreach ($i in $items) { if ($i.LastWriteTimeUtc -gt $newest) { $newest = $i.LastWriteTimeUtc } }
    }
    return $newest
}

function Invoke-Build {
    Test-CargoEnvironment
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $manifest = Read-Manifest
    $entries = [ordered]@{}
    if ($manifest) { foreach ($p in $manifest.executables.PSObject.Properties) { $entries[$p.Name] = $p.Value } }
    foreach ($name in $Only) {
        $t = $targets[$name]
        $known = $entries[$name]
        if (-not $Force -and $known -and (Test-Path -LiteralPath $known.path)) {
            $exe = Get-Item -LiteralPath $known.path
            $fresh = $exe.LastWriteTimeUtc -ge (Get-NewestSource $t.Crate)
            if ($fresh -and (Get-Sha256 $known.path) -eq $known.sha256) {
                Write-Host "[$name] warm: $($known.path) ($($known.sha256.Substring(0, 12))...), not built again"
                continue
            }
        }
        Write-Host "[$name] cargo $($t.CargoArgs -join ' ')"
        $log = Join-Path $OutDir "build-$name.json"
        Push-Location $root
        # Windows PowerShell 5.1 turns a native command's stderr into an error under 'Stop'.
        $ErrorActionPreference = 'Continue'
        try {
            & cargo @($t.CargoArgs) --message-format=json 2> (Join-Path $OutDir "build-$name.stderr.txt") | Set-Content -LiteralPath $log -Encoding utf8
            $code = $LASTEXITCODE
        } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
        if ($code -ne 0) { throw "[$name] cargo exited $code, see $OutDir\build-$name.stderr.txt" }
        $found = @()
        foreach ($line in Get-Content -LiteralPath $log) {
            if (-not $line.StartsWith('{')) { continue }
            $m = $line | ConvertFrom-Json
            if ($m.reason -eq 'compiler-artifact' -and $m.executable) {
                $leaf = Split-Path -Leaf $m.executable
                if ($leaf -match $t.ExePattern) { $found += $m.executable }
            }
        }
        $found = @($found | Select-Object -Unique)
        if ($found.Count -ne 1) { throw "[$name] expected one test executable in the cargo messages, found $($found.Count): $($found -join ', ')" }
        $file = Get-Item -LiteralPath $found[0]
        $entries[$name] = [pscustomobject]@{
            path = $file.FullName
            sha256 = Get-Sha256 $file.FullName
            bytes = $file.Length
            builtUtc = $file.LastWriteTimeUtc.ToString('o')
            cargo = ($t.CargoArgs -join ' ')
        }
        Write-Host "[$name] $($file.FullName)  sha256 $($entries[$name].sha256)  $($file.Length) bytes"
    }
    $out = [pscustomobject]@{
        targetDir = $TargetDir
        written = (Get-Date).ToUniversalTime().ToString('o')
        executables = $entries
    }
    $out | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    Write-Host "Manifest: $manifestPath"
}

function Invoke-Run {
    if (-not $Window) { throw '-Mode Run needs -Window "<the reserved performance window>". Nothing was run.' }
    $manifest = Read-Manifest
    if (-not $manifest) { throw "No manifest at $manifestPath. Run -Mode Build first." }

    $busy = @(Get-Process -Name cargo, rustc, rustfmt, link, lld-link, cl, 'gallery2d*', 'gameplay2d*' -ErrorAction SilentlyContinue)
    if ($busy.Count -gt 0 -and -not $IgnoreLoad) {
        $list = ($busy | ForEach-Object { "$($_.ProcessName)#$($_.Id)" }) -join ', '
        throw "Not a quiet machine: $list is running. Nothing was run. -IgnoreLoad runs anyway and marks the run as not a measurement."
    }

    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
    $summary = Join-Path $OutDir "summary-$stamp.txt"
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add("window        : $Window")
    $lines.Add("started UTC   : $((Get-Date).ToUniversalTime().ToString('o'))")
    $lines.Add("protocol      : $Warmups warmups, $Rounds rounds, tilemap $Passes passes a round, first side alternates per round")
    $lines.Add("quiet machine : $(if ($busy.Count -gt 0) { 'NO, run with -IgnoreLoad: not a measurement' } else { 'yes, no cargo/rustc/linker/game process at start' })")
    $lines.Add("cpu           : $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name)")

    $env:HORIZON_WORKLOAD_WARMUPS = "$Warmups"
    $env:HORIZON_WORKLOAD_ROUNDS = "$Rounds"
    $env:HORIZON_WORKLOAD_PASSES = "$Passes"
    $failed = $false
    foreach ($name in $Only) {
        $t = $targets[$name]
        $entry = $manifest.executables.$name
        if (-not $entry) { throw "[$name] is not in the manifest. Run -Mode Build first." }
        if (-not (Test-Path -LiteralPath $entry.path)) { throw "[$name] $($entry.path) is gone. Run -Mode Build." }
        $hash = Get-Sha256 $entry.path
        if ($hash -ne $entry.sha256) { throw "[$name] the executable changed since the build (sha256 $hash, manifest $($entry.sha256)). Nothing was run." }
        $stdout = Join-Path $OutDir "run-$name-$stamp.txt"
        $stderr = Join-Path $OutDir "run-$name-$stamp.err.txt"
        Write-Host "[$name] $($entry.path) $($t.RunArgs -join ' ')"
        $began = Get-Date
        $p = Start-Process -FilePath $entry.path -ArgumentList $t.RunArgs -WorkingDirectory (Join-Path $root $t.Crate) `
            -RedirectStandardOutput $stdout -RedirectStandardError $stderr -NoNewWindow -PassThru
        $exited = $p.WaitForExit($TimeoutSec * 1000)
        if (-not $exited) {
            try { $p.Kill() } catch { }
            $lines.Add("[$name] TIMEOUT after $TimeoutSec s, the process was killed")
            $failed = $true
        } else {
            $p.WaitForExit()
            if ($p.ExitCode -ne 0) { $failed = $true }
            $lines.Add("[$name] exit $($p.ExitCode) in $([math]::Round(((Get-Date) - $began).TotalSeconds, 1)) s, sha256 $hash")
        }
        $text = if (Test-Path -LiteralPath $stdout) { Get-Content -LiteralPath $stdout } else { @() }
        foreach ($l in $text) { if ($l -match '^(stat |workload|test result|test .* (ok|FAILED|ignored))') { $lines.Add("  $l") } }
    }
    $lines.Add("finished UTC  : $((Get-Date).ToUniversalTime().ToString('o'))")
    $lines | Set-Content -LiteralPath $summary -Encoding utf8
    $lines | ForEach-Object { Write-Host $_ }
    Write-Host "Summary: $summary"
    if ($failed) { exit 1 }
}

switch ($Mode) {
    'Plan' { Write-Plan }
    'Build' { Invoke-Build }
    'Run' { Invoke-Run }
}
