# Run from a Windows desktop session. The only window interaction is by the test scenes.
[CmdletBinding()]
param(
    [ValidateSet('vulkan','dx12','gl')][string[]]$Backend = @('vulkan','dx12','gl'),
    [ValidateSet('surface','lifecycle','recovery')][string[]]$Case = @('surface','lifecycle','recovery'),
    [string]$Adapter = 'NVIDIA GeForce RTX 3060',
    [switch]$CheckWasm
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$target = (Resolve-Path $env:CARGO_TARGET_DIR).Path
if ($target -notlike 'C:\*' -or (Get-PSDrive C).Free -lt 12GB) { throw 'Expected the warm C target and at least 12 GiB free' }
$cargo = (Get-Command cargo.exe).Source
$homeCargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$homeRust = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$run = Join-Path $target ("host-lifecycle\matrix-" + (Get-Date -Format yyyyMMdd-HHmmss-fff))
New-Item -ItemType Directory -Path $run | Out-Null
Write-Output $run
$summary = Join-Path $run 'results.txt'
function Write-HostResult([string]$Line) {
    Add-Content -LiteralPath $summary -Value $Line -Encoding UTF8
    Write-Output $Line
}
function Invoke-HostChild([string]$Name,[string]$Exe,[string[]]$Arguments,[string]$Driver,[string]$Scenario) {
    $dir = Join-Path $run $Name
    $work = Join-Path $dir 'work'
    $build = !$Driver
    $vars = @{
        CARGO_HOME=$homeCargo; RUSTUP_HOME=$homeRust; CARGO_TARGET_DIR=$target
        CARGO_BUILD_JOBS='3'; CARGO_INCREMENTAL='0'; WGPU_BACKEND=$Driver
        HORIZON_HOST_LIFECYCLE_DIR=$null; HORIZON_HOST_RECOVERY=$null; HORIZON_GPU_TEST=$null
    }
    foreach ($item in Get-ChildItem Env:HORIZON_*) { $vars[$item.Name]=$null }
    foreach ($key in 'USERPROFILE','HOME','APPDATA','LOCALAPPDATA','XDG_DATA_HOME','XDG_CONFIG_HOME','XDG_CACHE_HOME','TEMP','TMP','TMPDIR') {
        $vars[$key] = Join-Path $dir $key
        New-Item -ItemType Directory -Path $vars[$key] | Out-Null
    }
    New-Item -ItemType Directory -Path $work | Out-Null
    $vars['HOMEDRIVE']='C:'
    $vars['HOMEPATH']=$vars['USERPROFILE'].Substring(2)
    if (!$build) {
        $vars['HORIZON_GPU_TEST']='1'
        if ($Scenario -ne 'surface') { $vars['HORIZON_HOST_LIFECYCLE_DIR']=$dir }
        if ($Scenario -eq 'recovery') { $vars['HORIZON_HOST_RECOVERY']='1' }
    }
    $opts = @{
        RedirectStandardOutput=(Join-Path $dir 'out.log'); RedirectStandardError=(Join-Path $dir 'err.log')
    }
    $start = [Diagnostics.ProcessStartInfo]::new($Exe)
    $start.WorkingDirectory = if ($build) { $root } else { $work }
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    # Arguments are fixed Cargo flags and target names, with no paths.
    $start.Arguments = $Arguments -join ' '
    foreach ($key in $vars.Keys) {
        if ($vars[$key]) { $start.EnvironmentVariables[$key]=$vars[$key] }
        else { $start.EnvironmentVariables.Remove($key) }
    }
    $outFile=[IO.File]::Create($opts.RedirectStandardOutput)
    $errFile=[IO.File]::Create($opts.RedirectStandardError)
    try {
        $child=[Diagnostics.Process]::Start($start)
        $stdout=$child.StandardOutput.BaseStream.CopyToAsync($outFile)
        $stderr=$child.StandardError.BaseStream.CopyToAsync($errFile)
        $limit = if ($build) { 600000 } else { 50000 }
        $timeout = !$child.WaitForExit($limit)
        if ($timeout) { $child.Kill(); $child.WaitForExit() }
        if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($stdout,$stderr),10000)) { throw 'Log capture did not finish' }
        if ($timeout) { throw "$Name timed out" }
    } finally {
        $outFile.Dispose()
        $errFile.Dispose()
    }
    $exitCode = $child.ExitCode
    Write-HostResult "$Name pid=$($child.Id) exit=$exitCode"
    if ($exitCode -ne 0) { throw "$Name failed, see $dir\err.log" }
    if ($build) { return }
    $errText = [IO.File]::ReadAllText($opts.RedirectStandardError)
    $outText = [IO.File]::ReadAllText($opts.RedirectStandardOutput)
    if ($outText -match 'SKIPPED' -or $errText -match 'FAILED|panicked at') { throw 'Harness did not complete' }
    $devices = [regex]::Matches($errText,'(?m)^HORIZON_GPU_DEVICE name="([^"]+)" backend=(\w+) type=(\w+)')
    $want = if ($Scenario -eq 'recovery') { 2 } else { 1 }
    if ($devices.Count -ne $want) { throw "Expected $want adapter diagnostics, got $($devices.Count)" }
    foreach ($device in $devices) {
        Write-HostResult "$Name $($device.Value)"
        if (!$device.Groups[1].Value.StartsWith($Adapter,[StringComparison]::OrdinalIgnoreCase) -or
            $device.Groups[2].Value -ne $Driver -or $device.Groups[3].Value -notin 'DiscreteGpu','IntegratedGpu') {
            throw "Unexpected adapter on $Name"
        }
    }
    if ($Scenario -eq 'surface') {
        if ($outText -notmatch 'Four frames recorded' -or $outText -notmatch 'Presenter started on') { throw 'Missing surface evidence' }
    } else {
        $report = [IO.File]::ReadAllText((Join-Path $dir 'report.txt'))
        if ($Scenario -eq 'recovery') {
            if ($report -notmatch 'both windows recovered and closed' -or
                ([regex]::Matches($report,'capture queued before failed presentation')).Count -ne 2 -or
                ([regex]::Matches($report,'first \[255, 255, 255\]')).Count -ne 4 -or
                @(Get-ChildItem $dir -Filter 'window-*.png').Count -ne 4) { throw 'Recovery evidence incomplete' }
        } elseif ($report -notmatch 'primary close accepted and host returned' -or
            $report -notmatch 'outside drop popped=true' -or $report -notmatch '640x420 nonuniform capture decoded' -or
            ([regex]::Matches($report,'live switch ')).Count -ne 2 -or
            ([regex]::Matches($report,'restored editor state')).Count -ne 2) { throw 'Lifecycle evidence incomplete' }
    }
    Write-HostResult "$Name PASS"
}

$targets = @('--locked','-p','horizon','--test','host_lifecycle','--example','surface_probe')
Invoke-HostChild 'build' $cargo (@('build','--message-format=json-render-diagnostics') + $targets) '' ''
$bins = @{}
foreach ($line in [IO.File]::ReadLines((Join-Path $run 'build\out.log'))) {
    if ($line -match '"executable":"') {
        $artifact = ConvertFrom-Json -InputObject $line
        if ($artifact.reason -eq 'compiler-artifact') { $bins[$artifact.target.name]=$artifact.executable }
    }
}
foreach ($bin in 'host_lifecycle','surface_probe') {
    if (!$bins[$bin] -or !$bins[$bin].StartsWith($target+'\') -or !(Test-Path -LiteralPath $bins[$bin])) { throw "No verified executable for $bin" }
}
if ($CheckWasm) {
    Invoke-HostChild 'wasm' $cargo (@('check','--target','wasm32-unknown-unknown','--message-format','short') + $targets) '' ''
}
$failed = 0
$mutex = [Threading.Mutex]::new($false,'Local\HorizonPhase1LiveDesktop')
try {
    foreach ($driver in $Backend) {
        foreach ($scenario in $Case) {
            $acquired = $false
            try {
                try { $acquired = $mutex.WaitOne(90000) }
                catch [Threading.AbandonedMutexException] { $acquired = $true }
                if (!$acquired) { throw 'Desktop mutex busy' }
                $exe = if ($scenario -eq 'surface') { $bins.surface_probe } else { $bins.host_lifecycle }
                Invoke-HostChild "$driver-$scenario" $exe @() $driver $scenario
            } catch {
                Write-HostResult "$driver-$scenario FAIL $($_.Exception.Message)"
                $failed++
                if (!$acquired) { throw }
            } finally {
                if ($acquired) { $mutex.ReleaseMutex() }
            }
        }
    }
} finally { $mutex.Dispose() }
if ($failed) { throw "$failed host case(s) failed. See $summary" }
