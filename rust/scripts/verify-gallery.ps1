# For the runtime verification phase. Launch each check in a fresh gallery process.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Executable,
    [Parameter(Mandatory)][switch] $Execute,
    [string[]] $Cases = @('check-ui','check-ui-layout','check-surface','check-render-scale',
                          'check-render-scale-quality','check-crt-resolution','check-ui-parts','check-ui-skins','check-ui-navigation','check-ui-text',
                          'check-ui-controls','check-ui-apple','check-tilemap','check-physics',
                          'check-particles','check-render-pipeline-2d'),
    [uint64] $Seed = 1592601857,
    [ValidatePattern('^[1-9][0-9]*x[1-9][0-9]*$')][string] $Resolution = '1600x900',
    [ValidateRange(1,3600)][int] $Seconds = 240,
    [string] $OutputRoot = (Join-Path $PSScriptRoot '../target/gallery-runs')
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function Wait-GalleryProcess {
    param([System.Diagnostics.Process] $Process, [int] $DeadlineMs)
    # Windows PowerShell 5 can lose the exit status of a redirected process
    # unless its handle stays open while WaitForExit completes.
    $handle = $Process.Handle
    if (-not $Process.WaitForExit($DeadlineMs)) {
        $Process.Kill()
        throw 'Host deadline expired'
    }
    $Process.WaitForExit()
    $exitCode = $Process.ExitCode
    [GC]::KeepAlive($handle)
    if ($null -eq $exitCode) { throw 'Gallery exit status unavailable' }
    return $exitCode
}
if (-not $Execute) { throw 'Specify -Execute to run the gallery.' }
$exe = (Resolve-Path -LiteralPath $Executable).Path
if (-not $Cases.Count -or ($Cases | Group-Object | Where-Object Count -gt 1)) { throw 'Supply distinct check ids.' }
foreach ($id in $Cases) {
    if ($id -cnotmatch '^check-[a-z0-9-]+$') { throw "Invalid check id $id" }
}
$run = New-Item -ItemType Directory -Path (Join-Path $OutputRoot ([guid]::NewGuid().ToString('N')))
Write-Output "Gallery reports in $($run.FullName)"
$failed = @()
foreach ($id in $Cases) {
    $dir = New-Item -ItemType Directory -Path (Join-Path $run.FullName $id)
    $options = @('--check',$id,'--seed',"$Seed",'--resolution',$Resolution,'--check-timeout',"$Seconds",
                 '--report','report.txt','--report-json','report.json')
    $process = $null
    try {
        $process = Start-Process -FilePath $exe -WorkingDirectory $dir.FullName -ArgumentList $options -PassThru `
            -RedirectStandardOutput (Join-Path $dir.FullName 'stdout.log') `
            -RedirectStandardError (Join-Path $dir.FullName 'stderr.log')
        $exitCode = Wait-GalleryProcess -Process $process -DeadlineMs (($Seconds + 30) * 1000)
        if ($exitCode -ne 0) { throw "Gallery process exit $exitCode" }
        $report = Get-Content -LiteralPath (Join-Path $dir.FullName 'report.json') -Raw | ConvertFrom-Json
        if ($report.seed -cne "$Seed" -or $report.checks.Count -ne 1 -or
            $report.checks[0].id -cne $id -or $report.count -le 0 -or $report.passed -ne $report.count -or
            $report.failed -ne 0 -or $report.skipped -ne 0 -or $report.checks[0].count -ne $report.count -or
            $report.checks[0].passed -ne $report.count -or $report.checks[0].failed -ne 0 -or $report.checks[0].skipped -ne 0) {
            throw "Incomplete or failed report, process exit $exitCode"
        }
        Write-Output "$id passed $($report.passed) assertions"
    } catch {
        $failed += $id
        Write-Warning "$id $($_.Exception.Message)"
    } finally {
        if ($null -ne $process) { $process.Dispose() }
    }
}
if ($failed.Count) { throw "Failed or incomplete gallery cases $($failed -join ', ')" }
