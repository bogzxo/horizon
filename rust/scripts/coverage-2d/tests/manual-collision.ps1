# Run independently of real judgments. The controlled weak pair is deliberately unrelated.
[CmdletBinding()]
param([string]$OutputRoot = [IO.Path]::GetTempPath())
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
$outDir = Join-Path $OutputRoot ('crosswalk-fixture-' + [guid]::NewGuid().ToString('N'))
$generator = Join-Path $PSScriptRoot '..\..\coverage-2d.ps1'
& $generator -Stage tests -JudgmentsDir $PSScriptRoot -OutDir $outDir | Out-Null
$fixture = @(Import-Csv (Join-Path $PSScriptRoot 'manual-mappings.csv') -Encoding UTF8)
$audit = @(Import-Csv (Join-Path $outDir 'manual-mappings-audit.csv') -Encoding UTF8)
$cases = @(Import-Csv (Join-Path $outDir 'csharp-tests.csv') -Encoding UTF8 | Where-Object {
    $_.Class -eq $fixture[0].cs_class -and $_.Method -eq $fixture[0].cs_method
})
if ($cases.Count -ne 1 -or $audit.Count -ne 4) { throw 'Lost or duplicated a review or method' }
$c = $cases[0]
if ($c.AutoTier -ne 'values' -or $c.AutoRustKey -cne $fixture[0].rust_key -or
    $c.Tier -ne 'manual' -or $c.ManualStrength -ne 'weak' -or $c.Confirmed -ne 'False' -or
    $c.ManualCandidates -ne '2' -or $c.RustKey -cne $fixture[1].rust_key -or
    $c.RustFile -cne $fixture[1].rust_file -or $c.ManualRustKey -cne $c.RustKey) { throw 'Wrong winner or auto fields' }
if ($audit[1].Selected -ne 'True' -or @($audit | Where-Object Selected -eq True).Count -ne 1 -or
    $audit[2].Reason -ne 'inactive' -or $audit[3].Reason -ne 'missing-rust-key') { throw 'Audit mismatch' }
$tests = @(Import-Csv (Join-Path $outDir 'rust-tests.csv') -Encoding UTF8)
foreach ($prefix in 'Auto','') {
    $key = $c."$($prefix)RustKey"
    $rs = @($tests | Where-Object { "$($_.Package)|$($_.Target)|$($_.Test)" -ceq $key })
    if ($rs.Count -ne 1) { throw "Ambiguous target $key" }
    foreach ($field in 'Run','RunLog','RunStale') {
        if ($c."$prefix$field" -cne $rs[0].$field) { throw "Wrong proof for $key ($field)" }
    }
}
Write-Output "Collision verified, auto $($c.AutoRun), selected $($c.Run), confirmed $($c.Confirmed). $outDir"
