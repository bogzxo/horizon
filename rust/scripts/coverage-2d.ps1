<#
.SYNOPSIS
    Independent crosswalk of the 2D C# engine (Horizon, Horizon.UI, Horizon.Tests) to the Rust port, from source text and run logs.

.DESCRIPTION
    Static reading only. It never starts cargo, a test, an app, the GPU or a browser, and it writes nothing outside -OutDir
    (default docs/coverage/crosswalk) including its report.md and summary.json.

    What it reads
      * every test method of Horizon.Tests (xUnit [Fact] and [Theory]) and every Rust #[test]
      * the Rust sources and coverage notes, for the C# classes and files they name (citations)
      * run logs: `cargo test` output, scripts/verify.ps1 summaries, gallery check reports (json) and compiler warnings
      * the public types of the C# production projects and the declarations of the Rust crates

    What it decides, and what it does not
      * A C# test is MAPPED to a Rust test by name, or by a citation of its class in the Rust file, and then only COUNTED when
        the literal numbers and strings the two tests use agree (tier "values"). Names alone give tier "named". Same name with
        different values is tier "diverges": a candidate for a test that checks something else.
      * "Mapped" never means "run". A Rust test counts as RUN only if a log has its line; the log's age is compared with the
        source file's age and a log older than the source is marked stale.
      * Scope: 3D, upscaler vendors, operating system specific and Hex files are listed with their reason (scope.psd1) and
        never counted as a gap.
      * File names and counts alone are never taken as parity. The numbers here are a worklist for a person who reads the code.

    Rerun against new logs: add or replace logs under target/ (see EvidenceRoots in coverage-2d/scope.psd1, or -EvidenceRoot),
    then run this script again. Nothing is cached between runs.

.PARAMETER SourceRoot
    Optional rust folder for an external generator copy. Requires an explicit -OutDir.
.PARAMETER OutDir
    Where the data files go. Default: docs/coverage/crosswalk.
.PARAMETER EvidenceRoot
    Extra folders (absolute, or relative to the rust folder) to read logs from, in addition to scope.psd1 EvidenceRoots.
.PARAMETER Stage
    Stages to run: tests, evidence, product, callers, catalog. Default: all. The tests stage is needed by evidence.
.PARAMETER JudgmentsDir
    Where judgments.csv is read from (people write it; the script never does). Default: docs/coverage/crosswalk.
.PARAMETER NoWrite
    Compute and print the summary only; write no file.
.EXAMPLE
    .\scripts\coverage-2d.ps1
    .\scripts\coverage-2d.ps1 -EvidenceRoot C:\logs\phase1 -Stage tests,evidence
#>
[CmdletBinding()]
param(
    [string]$SourceRoot,
    [string]$OutDir,
    [string]$JudgmentsDir,
    [string[]]$EvidenceRoot = @(),
    # Omit workstation defaults for a reproducible, explicitly supplied corpus.
    [switch]$OnlyEvidenceRoot,
    [string[]]$Stage = @('tests', 'evidence', 'product', 'callers', 'catalog'),
    [switch]$NoWrite
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
# powershell.exe -File passes a comma list as one string
$Stage = @($Stage | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
# run results are part of the tests stage: a mapped test is only "run" if a log says so
if ($Stage -contains 'tests' -and $Stage -notcontains 'evidence') { $Stage += 'evidence' }
foreach ($s in $Stage) { if ($s -notin 'tests', 'evidence', 'product', 'callers', 'catalog') { throw "unknown stage '$s' (tests, evidence, product, callers, catalog)" } }
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here 'coverage-2d\lib.ps1')


if ($SourceRoot -and !$OutDir) { throw 'Supply -OutDir when using -SourceRoot' }
$rustRoot = if ($SourceRoot) { (Resolve-Path -LiteralPath $SourceRoot).Path } else { [IO.Path]::GetFullPath((Join-Path $here '..')) }
$scannerDir = Join-Path $rustRoot 'scripts\coverage-2d'
Import-CoverageScanner -Dir $scannerDir
$horizonRoot = [IO.Path]::GetFullPath((Join-Path $rustRoot '..'))
if (-not $OutDir) { $OutDir = Join-Path $rustRoot 'docs\coverage\crosswalk' }
if (-not $JudgmentsDir) { $JudgmentsDir = Join-Path $rustRoot 'docs\coverage\crosswalk' }
$scope = Import-PowerShellDataFile (Join-Path $scannerDir 'scope.psd1')
$ctx = @{ RustRoot = $rustRoot; HorizonRoot = $horizonRoot; Scope = $scope; PackageCache = @{} }
$started = Get-Date
$s3 = New-Scope3DRegex -Ctx $ctx
$ctx.Tok3D = $s3.Regex
$out = @{}                       # file name -> rows, written at the end
$summary = [ordered]@{ generated = $started.ToString('s'); rust_root = $rustRoot }

function Say([string]$m) { Write-Host ("[{0:mm\:ss}] {1}" -f ((Get-Date) - $started), $m) }

function Write-Rows([string]$Name, $Rows) {
    # a generic List must be copied with ToArray(): Windows PowerShell 5.1 throws on @() over it
    if ($Rows -is [System.Collections.Generic.List[object]]) { $script:out[$Name] = $Rows.ToArray() } else { $script:out[$Name] = @($Rows) }
}

# Sum of a property over rows, 0 for none (Measure-Object has no Sum for an empty input in Windows PowerShell)
function SumOf($Rows, [string]$Prop) { $t = 0; foreach ($r in @($Rows)) { $t += [int]$r.$Prop }; return $t }

function Join-List($v) { if ($null -eq $v) { return '' } return ((@($v) | ForEach-Object { "$_" }) -join ';') }

# ---- 1. tests ------------------------------------------------------------------------------------------------------

$cs = @(); $rsInv = $null; $rs = @(); $rsFiles = @(); $cites = $null
if ($Stage -contains 'tests' -or $Stage -contains 'evidence') {
    Say 'reading C# tests'
    $cs = @(Get-CsTestInventory -Ctx $ctx)
    $methodScopes = @{}
    $scopeFile = Join-Path $JudgmentsDir 'method-scope.csv'
    if (Test-Path -LiteralPath $scopeFile) {
        $byId = @{}
        foreach ($case in $cs) {
            $key = Get-ManualMappingKey $case.File $case.Class $case.Method
            if ($byId.ContainsKey($key)) { $byId[$key] = $null } else { $byId[$key] = $case }
        }
        foreach ($review in Import-Csv -LiteralPath $scopeFile -Encoding UTF8) {
            $key = Get-ManualMappingKey $review.cs_file $review.cs_class $review.cs_method
            if (!$byId[$key] -or $methodScopes.ContainsKey($key) -or !$review.reason -or
                $review.scope -notin '2d','3d','upscaler','external') { throw "Invalid or ambiguous scope decision: $key" }
            $methodScopes[$key] = $review
            $byId[$key].Scope = $review.scope
            $byId[$key].ScopeReason = $review.reason
        }
    }
    Say "  $($cs.Count) C# test methods in $((@($cs | Group-Object File)).Count) files"
    Say 'reading Rust tests'
    $rsInv = Get-RsTestInventory -Ctx $ctx
    $rs = $rsInv.Tests.ToArray(); $rsFiles = $rsInv.Files.ToArray()   # not @(): Windows PowerShell 5.1 throws on @() over this list
    Say "  $($rs.Count) Rust tests in $((@($rs | Group-Object File)).Count) files"
    Say 'reading citations'
    $cites = Get-Citations -Ctx $ctx -CsTests $cs -RustFiles $rsFiles
}

# ---- 2. evidence ---------------------------------------------------------------------------------------------------

$runByKey = New-Object 'System.Collections.Generic.Dictionary[string,object]'                  # Rust test key -> latest log entry
$runHistory = @{}                # key -> statuses seen
$evRows = New-Object System.Collections.Generic.List[object]
$verifyRows = New-Object System.Collections.Generic.List[object]
$reportRows = New-Object System.Collections.Generic.List[object]
$deadRows = @{}
if ($Stage -contains 'evidence' -or $Stage -contains 'callers' -or $Stage -contains 'catalog') {
    if ($OnlyEvidenceRoot -and !$EvidenceRoot.Count) { throw 'Supply -EvidenceRoot with -OnlyEvidenceRoot' }
    $defaults = @($scope.EvidenceRoots)
    if ($OnlyEvidenceRoot) { $defaults = @() }
    $roots = $defaults + @($EvidenceRoot) | ForEach-Object { if ([IO.Path]::IsPathRooted($_)) { $_ } else { Join-Path $rustRoot $_ } }
    Say "reading evidence under $($roots.Count) roots"
    $evFiles = @(Get-EvidenceFiles -Ctx $ctx -Roots $roots | Sort-Object LastWriteTime)
    $stashed = New-Object System.Collections.Generic.List[object]
    foreach ($f in $evFiles) {
        $rel = Get-RelativeSlash $rustRoot $f.FullName
        $kind = 'other'; $n = 0
        $manifest = $null
        if ($f.Name -match '^(all|default|examples)\.stdout\.log$') {
            $candidate = Join-Path $f.Directory.Parent.FullName ($Matches[1] + '-harnesses.tsv')
            if (Test-Path -LiteralPath $candidate) { $manifest = $candidate }
        }
        try {
            if ($f.Extension -eq '.json') {
                $r = @(Read-CheckReport -Path $f.FullName -When $f.LastWriteTime)
                if ($r.Count -gt 0) { $kind = 'check-report'; $n = $r.Count; foreach ($x in $r) { $reportRows.Add($x) } }
            }
            else {
                if ($f.Name -eq 'summary.txt') {
                    $v = @(Read-VerifySummary -Path $f.FullName -When $f.LastWriteTime)
                    if ($v.Count -gt 0) { $kind = 'verify-summary'; $n = $v.Count; foreach ($x in $v) { $verifyRows.Add($x) } }
                }
                if ($kind -eq 'other') {
                    $t = @(if ($manifest) {
                        Read-FrozenTestLog $f.FullName $f.LastWriteTime $manifest
                    } else { Read-CargoTestLog -Path $f.FullName -When $f.LastWriteTime })
                    if ($t.Count -gt 0) {
                        $kind = 'cargo-test'; $n = $t.Count
                        foreach ($x in $t) {
                            $key = "$($x.Package)|$($x.Target)|$($x.Path)"
                            $runByKey[$key] = $x       # files are read oldest first, so the newest log wins
                            if (-not $runHistory.ContainsKey($key)) { $runHistory[$key] = New-Object System.Collections.Generic.List[string] }
                            $runHistory[$key].Add($x.Status)
                        }
                    }
                }
                if ($f.Length -lt 20MB) {
                    $d = @(Read-DeadCodeWarnings -Path $f.FullName -When $f.LastWriteTime)
                    if ($d.Count -gt 0) {
                        if ($kind -eq 'other') { $kind = 'compiler-warnings' } else { $kind += '+warnings' }
                        foreach ($x in $d) { $deadRows["$($x.File):$($x.Line):$($x.What)"] = $x }
                    }
                }
            }
        }
        catch { if ($manifest) { throw }; $kind = "unreadable: $($_.Exception.Message)" }
        if ($kind -ne 'other') {
            $evRows.Add([pscustomobject]@{ File = $rel; Kind = $kind; Rows = $n; Modified = $f.LastWriteTime.ToString('s'); Bytes = $f.Length
                Sha256 = $(if ($manifest -or $OnlyEvidenceRoot) { (Get-FileHash -LiteralPath $f.FullName).Hash } else { '' })
                ManifestSha256 = $(if ($manifest) { (Get-FileHash -LiteralPath $manifest).Hash } else { '' })
            })
        }
    }
    Say "  $($evRows.Count) evidence files used, $($runByKey.Count) distinct Rust test results, $($verifyRows.Count) verify steps, $($reportRows.Count) check report rows, $($deadRows.Count) dead-code warnings"
    Write-Rows 'evidence-files.csv' $evRows
}

# ---- 3. C# production types vs Rust declarations --------------------------------------------------------------------

if ($Stage -contains 'product' -or $Stage -contains 'tests') {
    Say 'reading production types'
    $rustRootsAll = @('crates', 'src', 'examples', 'tools', 'mobile', 'web') | ForEach-Object { Join-Path $rustRoot $_ }
    $rsAllFiles = @(Get-SourceFiles -Roots $rustRootsAll -Filter '*.rs' -ExcludePattern '\\target\\')
    # a Dictionary, not a hashtable: Rust names such as `keys` and `count` would shadow the .Keys and .Count of a hashtable
    $declIndex = New-Object 'System.Collections.Generic.Dictionary[string,string]'   # normalised name -> first Rust file
    $wordSet = New-Object 'System.Collections.Generic.HashSet[string]'
    foreach ($f in $rsAllFiles) {
        $text = [IO.File]::ReadAllText($f.FullName)
        [Coverage2D.Scan]::AllWords($text, $wordSet)
        $rel = Get-RelativeSlash $rustRoot $f.FullName
        if ($rel -match '/tests/|^tests/') { continue }
        foreach ($d in [Coverage2D.Scan]::RustDecls($text)) {
            if ($d.InTest -or $d.Kind -eq 'mod') { continue }
            $k = [Coverage2D.Scan]::Norm($d.Name)
            if (-not $declIndex.ContainsKey($k)) { $declIndex[$k] = $rel }
        }
    }
    Say "  $($declIndex.Keys.Count) distinct Rust names, $($wordSet.Count) words"
    $tok3d = $ctx.Tok3D
    $generic = @{}; foreach ($g in $scope.GenericNames) { $generic[$g] = 1 }
    $typeRows = New-Object System.Collections.Generic.List[object]
    $fileSummary = @{}
    foreach ($root in $scope.ProductRoots) {
        $dir = Join-Path $horizonRoot $root
        foreach ($f in (Get-SourceFiles -Roots @($dir) -Filter '*.cs' -ExcludePattern '\\(obj|bin)\\')) {
            $rel = Get-RelativeSlash $horizonRoot $f.FullName
            $text = [IO.File]::ReadAllText($f.FullName)
            $types = @([Coverage2D.Scan]::CSharpTypes($text) | Where-Object { $_.Visibility -ne 'private' })
            if ($types.Count -eq 0) { continue }
            $sc = '2d'; $reason = ''
            $rule = Test-RuleMatch $scope.ProductRules $rel
            if ($rule) { $sc = $rule.Scope; $reason = $rule.Reason }
            else { $m = $tok3d.Matches($text); if ($m.Count -ge $scope.Tokens3DMin) { $sc = '3d'; $reason = "uses $($m[0].Value) and $($m.Count - 1) more 3D words" } }
            $parts = $rel -split '/'
            $area = if ($parts.Count -ge 3) { "$($parts[0])/$($parts[1])" } else { $parts[0] }
            $summ = ''
            $sm = [regex]::Match($text, '///\s*<summary>\s*(?:///\s*)?([^<]{5,260})')
            if ($sm.Success) { $summ = (($sm.Groups[1].Value -replace '///', ' ') -replace '\s+', ' ').Trim() }
            $fileSummary[$rel] = $summ
            foreach ($t in $types) {
                $cands = @([Coverage2D.Scan]::Norm($t.Name))
                if ($t.Name -cmatch '^UI[A-Z]') { $cands += [Coverage2D.Scan]::Norm($t.Name.Substring(2)) }
                if ($t.Kind -eq 'interface' -and $t.Name -cmatch '^I[A-Z]') { $cands += [Coverage2D.Scan]::Norm($t.Name.Substring(1)) }
                $hit = ''
                foreach ($c in $cands) { if ($declIndex.ContainsKey($c)) { $hit = $declIndex[$c]; break } }
                $typeRows.Add([pscustomobject]@{
                    CsFile = $rel; Area = $area; Type = $t.Name; Kind = $t.Kind; Visibility = $t.Visibility; Scope = $sc; ScopeReason = $reason
                    Declared = [bool]$hit; DeclaredIn = $hit; NamedInRust = $wordSet.Contains($t.Name); Generic = $generic.ContainsKey($t.Name)
                })
            }
        }
    }
    Write-Rows 'csharp-types.csv' $typeRows
    # one row per production file: what it is for (its own summary comment) and how much of it has a Rust name
    $fileRows = New-Object System.Collections.Generic.List[object]
    foreach ($g in ($typeRows | Group-Object CsFile)) {
        $pub = @($g.Group | Where-Object { $_.Visibility -eq 'public' })
        $all = @(if ($pub.Count -gt 0) { $pub } else { $g.Group })
        $first = $g.Group[0]
        $dec = @($all | Where-Object Declared).Count
        $named = @($all | Where-Object { -not $_.Declared -and $_.NamedInRust }).Count
        $nf = @($all | Where-Object { -not $_.Declared -and -not $_.NamedInRust })
        $fileRows.Add([pscustomobject]@{
            CsFile = $g.Name; Area = $first.Area; Scope = $first.Scope; ScopeReason = $first.ScopeReason; Types = $all.Count; DeclaredInRust = $dec
            NamedOnly = $named; NotFound = $nf.Count; NotFoundNames = (($nf | Select-Object -First 8 | ForEach-Object { $_.Type }) -join ';')
            RustFiles = (($all | Where-Object DeclaredIn | ForEach-Object { $_.DeclaredIn } | Select-Object -Unique | Select-Object -First 3) -join ';')
            Summary = $fileSummary[$g.Name]
        })
    }
    Write-Rows 'csharp-production-files.csv' $fileRows
    # first row per type name, in scope and public ones first: the subject of a test class is looked up here
    $typeByName = @{}
    foreach ($tr in ($typeRows | Sort-Object @{ e = { $_.Scope -ne '2d' } }, @{ e = { $_.Visibility -ne 'public' } })) { if (-not $typeByName.ContainsKey($tr.Type)) { $typeByName[$tr.Type] = $tr } }
    $areaRows = New-Object System.Collections.Generic.List[object]
    foreach ($g in ($typeRows | Where-Object { $_.Scope -eq '2d' -and $_.Visibility -eq 'public' } | Group-Object Area)) {
        $absent = @($g.Group | Where-Object { -not $_.Declared -and -not $_.NamedInRust })
        $areaRows.Add([pscustomobject]@{
            Area = $g.Name; PublicTypes = $g.Count; DeclaredInRust = @($g.Group | Where-Object Declared).Count
            NamedOnlyInRust = @($g.Group | Where-Object { -not $_.Declared -and $_.NamedInRust }).Count; NotFoundInRust = $absent.Count
            NotFound = (($absent | Select-Object -First 25 | ForEach-Object { $_.Type }) -join ';')
        })
    }
    Write-Rows 'csharp-areas.csv' ($areaRows | Sort-Object NotFoundInRust -Descending)
    $summary['csharp_public_types_2d'] = @($typeRows | Where-Object { $_.Scope -eq '2d' -and $_.Visibility -eq 'public' }).Count
    $summary['csharp_public_types_2d_not_found_in_rust'] = @($typeRows | Where-Object { $_.Scope -eq '2d' -and $_.Visibility -eq 'public' -and -not $_.Declared -and -not $_.NamedInRust }).Count
}

# ---- 4. match C# tests to Rust tests --------------------------------------------------------------------------------

$matchRows = New-Object System.Collections.Generic.List[object]
$classRows = New-Object System.Collections.Generic.List[object]
$rustRunRows = New-Object System.Collections.Generic.List[object]
if ($Stage -contains 'tests') {
    Say 'matching tests'
    $rsByNorm = @{}; $rsByFile = @{}
    foreach ($r in $rs) {
        if (-not $rsByNorm.ContainsKey($r.Norm)) { $rsByNorm[$r.Norm] = New-Object System.Collections.Generic.List[object] }
        $rsByNorm[$r.Norm].Add($r)
        if (-not $rsByFile.ContainsKey($r.File)) { $rsByFile[$r.File] = New-Object System.Collections.Generic.List[object] }
        $rsByFile[$r.File].Add($r)
    }
    $fileModified = @{}; foreach ($f in $rsFiles) { $fileModified[$f.Rel] = $f.Modified }
    $rsByKey = @{}; $litIndex = @{}; $wordIdx = @{}
    $stop = @{}; foreach ($w in 'the', 'a', 'an', 'is', 'are', 'of', 'to', 'and', 'in', 'on', 'with', 'for', 'it', 'its', 'by', 'at', 'as', 'from', 'when', 'that', 'be', 'not', 'no', 'does', 'do') { $stop[$w] = 1 }
    function Split-NameWords([string]$n) {
        $spaced = [regex]::Replace($n, '([a-z0-9])([A-Z])', '$1_$2')
        foreach ($w in ($spaced.ToLowerInvariant() -split '[^a-z0-9]+')) { if ($w.Length -ge 2 -and -not $stop.ContainsKey($w)) { $w } }
    }
    foreach ($r in $rs) {
        $rsByKey[$r.Key] = $r
        foreach ($w in (@(Split-NameWords $r.Name) | Select-Object -Unique)) {
            if (-not $wordIdx.ContainsKey($w)) { $wordIdx[$w] = New-Object System.Collections.Generic.List[object] }
            $wordIdx[$w].Add($r)
        }
        foreach ($lit in $r.Lits) {
            if (-not $litIndex.ContainsKey($lit)) { $litIndex[$lit] = New-Object System.Collections.Generic.List[object] }
            $litIndex[$lit].Add($r)
        }
    }

    function Get-Run($r) {
        if ($r.Kind -eq 'wasm_bindgen_test') { return [pscustomobject]@{ Status = 'wasm-only'; Log = ''; When = ''; Stale = '' } }
        if ($r.Ignored) {
            $e = $runByKey[$r.Key]
            if ($e -and $e.Status -ne 'ignored') { return [pscustomobject]@{ Status = "opt-in-$($e.Status)"; Log = (Get-RelativeSlash $rustRoot $e.Log); When = $e.When.ToString('s'); Stale = ($fileModified[$r.File] -gt $e.When) } }
            return [pscustomobject]@{ Status = 'opt-in-not-run'; Log = $(if ($e) { Get-RelativeSlash $rustRoot $e.Log } else { '' }); When = $(if ($e) { $e.When.ToString('s') } else { '' }); Stale = '' }
        }
        $e = $runByKey[$r.Key]
        if ($e) { return [pscustomobject]@{ Status = $e.Status; Log = (Get-RelativeSlash $rustRoot $e.Log); When = $e.When.ToString('s'); Stale = ($fileModified[$r.File] -gt $e.When) } }
        $why = 'not-in-logs'
        if ($r.RequiredFeatures) { $why = "not-in-logs(needs:$($r.RequiredFeatures))" }
        elseif ($r.Cfg) { $why = 'not-in-logs(cfg)' }
        return [pscustomobject]@{ Status = $why; Log = ''; When = ''; Stale = '' }
    }

    foreach ($r in $rs) {
        $run = Get-Run $r
        $r | Add-Member -NotePropertyName Run -NotePropertyValue $run -Force
    }

    $manualMappings = @(Read-ManualMappings -Dir $JudgmentsDir)
    $reviews = Resolve-MethodReviews $manualMappings $cs $rs $rsByKey $rsByFile
    $manualUnresolved = @($reviews.Audit | Where-Object { $_.Reason -and $_.Reason -ne 'inactive' })
    $summary['manual_inactive_rows'] = @($reviews.Audit | Where-Object Reason -eq 'inactive').Count
    Write-Rows 'manual-mappings-audit.csv' $reviews.Audit

    foreach ($t in $cs) {
        $cand = @{}
        $isIn = $t.Scope -eq '2d'
        $citeFiles = @()
        if ($isIn) {
            if ($t.Class -and $cites.Rust.ContainsKey($t.Class)) { $citeFiles += $cites.Rust[$t.Class] }
            if ($cites.Rust.ContainsKey($t.Stem)) { $citeFiles += $cites.Rust[$t.Stem] }
            $citeFiles = @($citeFiles | Select-Object -Unique)
            if ($rsByNorm.ContainsKey($t.Norm)) { foreach ($r in $rsByNorm[$t.Norm]) { $cand[$r.Key] = @{ R = $r; Via = 'name' } } }
            foreach ($cf in $citeFiles) { if ($rsByFile.ContainsKey($cf)) { foreach ($r in $rsByFile[$cf]) { if (-not $cand.ContainsKey($r.Key)) { $cand[$r.Key] = @{ R = $r; Via = 'cited-file' } } } } }
        }
        $best = $null; $bestScore = -1.0; $bShare = 0.0; $bShared = 0
        foreach ($c in $cand.Values) {
            $sh = [Coverage2D.Scan]::Share($t.Lits, $c.R.Lits)
            $cnt = [Coverage2D.Scan]::SharedCount($t.Lits, $c.R.Lits)
            $score = $(if ($c.Via -eq 'name') { 1.0 } else { 0.0 }) + [Math]::Max($sh, 0) * 2 + $cnt * 0.01
            if ($score -gt $bestScore) { $bestScore = $score; $best = $c; $bShare = $sh; $bShared = $cnt }
        }
        $tier = 'none'; $note = ''
        if (-not $isIn) { $tier = 'out-of-scope' }
        elseif ($best) {
            $nL = $t.Lits.Count
            if ($bShared -ge 3 -and $bShare -ge 0.6) { $tier = 'values' }
            elseif ($best.Via -in 'name', 'words' -and $nL -ge 4 -and $bShare -lt 0.34) { $tier = 'diverges'; $note = "same name, $bShared of $nL literals shared" }
            elseif ($best.Via -eq 'name') { $tier = 'named' }
            elseif ($citeFiles.Count -gt 0) { $tier = 'cited' }
        }
        elseif ($citeFiles.Count -gt 0) { $tier = 'cited' }
        # No name and no citation led to a Rust test: look for one that feeds and expects the same numbers and strings.
        if ($isIn -and $tier -in 'none', 'cited' -and $t.Lits.Count -ge 4) {
            $score = @{}
            foreach ($lit in $t.Lits) {
                if ($litIndex.ContainsKey($lit) -and $litIndex[$lit].Count -le 40) { foreach ($r0 in $litIndex[$lit]) { $score[$r0.Key] = 1 + $(if ($score.ContainsKey($r0.Key)) { $score[$r0.Key] } else { 0 }) } }
            }
            $topKey = $null; $topN = 0
            foreach ($k in $score.Keys) { if ($score[$k] -gt $topN) { $topN = $score[$k]; $topKey = $k } }
            if ($topKey -and $topN -ge 4 -and ($topN / $t.Lits.Count) -ge 0.7) {
                $best = @{ R = $rsByKey[$topKey]; Via = 'literals' }; $bShared = $topN; $bShare = $topN / $t.Lits.Count; $tier = 'values'
            }
        }
        # Still nothing: a Rust test whose name says the same in other words (four or more words, four fifths of the C# name).
        if ($isIn -and $tier -in 'none', 'cited') {
            $cw = @(Split-NameWords $t.Method)
            if ($cw.Count -ge 4) {
                $wscore = @{}
                foreach ($w in ($cw | Select-Object -Unique)) {
                    if ($wordIdx.ContainsKey($w) -and $wordIdx[$w].Count -le 250) { foreach ($r0 in $wordIdx[$w]) { $wscore[$r0.Key] = 1 + $(if ($wscore.ContainsKey($r0.Key)) { $wscore[$r0.Key] } else { 0 }) } }
                }
                $topKey = $null; $topN = 0
                foreach ($k in $wscore.Keys) { if ($wscore[$k] -gt $topN) { $topN = $wscore[$k]; $topKey = $k } }
                $uw = @($cw | Select-Object -Unique).Count
                if ($topKey -and $topN -ge 4 -and ($topN / $uw) -ge 0.8) {
                    $r1 = $rsByKey[$topKey]
                    $sh = [Coverage2D.Scan]::Share($t.Lits, $r1.Lits); $cnt = [Coverage2D.Scan]::SharedCount($t.Lits, $r1.Lits)
                    $best = @{ R = $r1; Via = 'words' }; $bShare = $sh; $bShared = $cnt
                    if ($cnt -ge 3 -and $sh -ge 0.6) { $tier = 'values' }
                    elseif ($t.Lits.Count -ge 4 -and $sh -lt 0.34) { $tier = 'diverges'; $note = "similar name, $cnt of $($t.Lits.Count) literals shared" }
                    else { $tier = 'named' }
                }
            }
        }
        $thin = $false
        $autoR = if ($best -and $tier -in 'values', 'named', 'diverges') { $best.R } else { $null }
        $autoTier = $tier; $autoVia = $(if ($autoR) { $best.Via } else { '' }); $autoNote = $note
        $autoShared = $(if ($autoR) { $bShared } else { '' }); $autoShare = $(if ($autoR -and $bShare -ge 0) { [Math]::Round($bShare, 2) } else { '' })
        $autoRustKey = $(if ($autoR) { $autoR.Key } else { '' }); $autoRustFile = $(if ($autoR) { $autoR.File } else { '' }); $autoRustTest = $(if ($autoR) { $autoR.Path } else { '' })
        $autoRun = $(if ($autoR) { $autoR.Run.Status } else { '' }); $autoRunStale = $(if ($autoR) { $autoR.Run.Stale } else { '' }); $autoRunLog = $(if ($autoR) { $autoR.Run.Log } else { '' })
        $r = $autoR
        $manualMapped = $false; $manual = $null; $manualReason = ''; $manualCandidates = 0
        $tierOut = $tier
        $csMapKey = Get-ManualMappingKey $t.File $t.Class $t.Method
        if ($reviews.Groups.ContainsKey($csMapKey)) {
            $group = $reviews.Groups[$csMapKey]
            $manualCandidates = $group.Count
            $selected = $group | Where-Object { $_.Audit.Selected }
            $manual = $selected.Review; $r = $selected.Rust
            $manualReason = $selected.Audit.Resolution; $note = ''
            if ($r) {
                $manualMapped = $true; $tierOut = 'manual'; $best = @{ Via = 'manual' }
                $bShared = [Coverage2D.Scan]::SharedCount($t.Lits, $r.Lits)
                $bShare = [Coverage2D.Scan]::Share($t.Lits, $r.Lits)
            } else { $tierOut = 'none'; $note = 'reviewed-gap' }
        }
        if ($r -and $t.Asserts -ge 4 -and ($r.Asserts * 2) -lt $t.Asserts) { $thin = $true }
        if ($manualCandidates -gt 1) { $note = ((@($note, "manual-candidates:$manualCandidates") | Where-Object { $_ }) -join '; ') }
        # Execution of the chosen Rust test is independent of assertion equivalence.
        $confirmed = $manualMapped -and $manual.strength -eq 'exact' -and
            $r.Run.Status -in 'pass','opt-in-pass' -and $r.Run.Log -and $r.Run.Stale -eq $false
        $matchRows.Add([pscustomobject]@{
            Confirmed = $confirmed
            CsFile = $t.File; Area = $t.Area; Class = $t.Class; Method = $t.Method; Kind = $t.Kind; Rows = $t.Rows; Scope = $t.Scope; ScopeReason = $t.ScopeReason
            Tier = $tierOut; AutoTier = $autoTier; Via = $(if ($r) { $best.Via } else { '' }); AutoVia = $autoVia; CsLiterals = $t.Lits.Count; Shared = $(if ($r) { $bShared } else { '' }); AutoShared = $autoShared
            Share = $(if ($r -and $bShare -ge 0) { [Math]::Round($bShare, 2) } else { '' }); AutoShare = $autoShare; CsAsserts = $t.Asserts; RsAsserts = $(if ($r) { $r.Asserts } else { '' })
            Thin = $thin; Note = $note; AutoNote = $autoNote
            RustFile = $(if ($r) { $r.File } else { '' }); RustTest = $(if ($r) { $r.Path } else { '' }); RustKey = $(if ($r) { $r.Key } else { '' })
            AutoRustFile = $autoRustFile; AutoRustTest = $autoRustTest; AutoRustKey = $autoRustKey; AutoRun = $autoRun; AutoRunStale = $autoRunStale; AutoRunLog = $autoRunLog
            Run = $(if ($r) { $r.Run.Status } else { '' }); RunStale = $(if ($r) { $r.Run.Stale } else { '' }); RunLog = $(if ($r) { $r.Run.Log } else { '' })
            ManualMapped = $manualMapped; ManualCandidates = $manualCandidates; ManualBasis = $(if ($manual) { [string]$manual.basis } else { '' }); ManualStrength = $(if ($manual) { [string]$manual.strength } else { '' })
            ManualConfidence = $(if ($manual) { [string]$manual.confidence } else { '' }); ManualRustKey = $(if ($manual) { [string]$manual.rust_key } else { '' }); ManualOwner = $(if ($manual) { [string]$manual.owner } else { '' }); ManualEvidence = $(if ($manual) { [string]$manual.evidence } else { '' }); ManualReason = $manualReason
            CsLine = $t.Line; CitedBy = $(if ($isIn) { ($citeFiles | Select-Object -First 3) -join ';' } else { '' })
        })
    }

    # roll up per class
    # The production type a test class is about, taken from its name: StripTests, then the longest start of what is left that is a C# type.
    function Resolve-Subject([string]$Class) {
        if (-not $Class) { return $null }
        $n = $Class -replace '^Pass\d+', '' -replace '(Tests?|Collection)$', ''
        while ($n.Length -ge 5) {
            foreach ($c in @($n, "UI$n", "Horizon$n")) { if ($typeByName.ContainsKey($c)) { return $typeByName[$c] } }
            $cut = [regex]::Match($n, '^(.*[a-z0-9])[A-Z][a-z0-9]*$')
            if (-not $cut.Success) { break }
            $n = $cut.Groups[1].Value
        }
        return $null
    }
    $judgments = Read-Judgments -Dir $JudgmentsDir
    $scopeOverride = @{}
    foreach ($j in $judgments) { if ($j.Kind -eq 'scope') { $scopeOverride[$j.Key] = $j } }
    foreach ($g in ($matchRows | Group-Object CsFile, Class, Scope)) {
        $first = $g.Group[0]
        $m = @($g.Group)
        $n = $m.Count
        $rows = ($m | Measure-Object Rows -Sum).Sum
        $c = @{ values = 0; named = 0; diverges = 0; cited = 0; none = 0; 'out-of-scope' = 0; manual = 0 }
        foreach ($x in $m) { $c[$x.Tier]++ }
        $mapped = $c.values + $c.named + $c.diverges + $c.manual
        $mappedRows = @($m | Where-Object { $_.Tier -in 'values', 'named', 'diverges', 'manual' })
        $rp = @($mappedRows | Where-Object Confirmed).Count
        $rf = @($mappedRows | Where-Object { $_.Run -in 'fail', 'opt-in-fail' }).Count
        $ro = @($mappedRows | Where-Object { $_.Run -like 'opt-in*' }).Count
        $rw = @($mappedRows | Where-Object { $_.Run -eq 'wasm-only' }).Count
        $thin = @($m | Where-Object { $_.Thin }).Count
        $subj = Resolve-Subject $first.Class
        $clsScope = $first.Scope; $clsReason = $first.ScopeReason; $scopeBy = 'rule'
        if ($subj -and $clsScope -eq '2d' -and $subj.Scope -ne '2d') { $clsScope = $subj.Scope; $clsReason = "its subject $($subj.Type) is in $($subj.CsFile)"; $scopeBy = 'subject' }
        $ov = $null
        if ($scopeOverride.ContainsKey($first.Class)) { $ov = $scopeOverride[$first.Class] } elseif ($scopeOverride.ContainsKey("$((($first.CsFile -split '/')[1]))/$($first.Class)")) { $ov = $scopeOverride["$((($first.CsFile -split '/')[1]))/$($first.Class)"] }
        if ($ov) { $clsScope = $ov.Verdict; $clsReason = $ov.Evidence; $scopeBy = 'judgment' }
        $scopeKey = Get-ManualMappingKey $first.CsFile $first.Class $first.Method
        if ($methodScopes.ContainsKey($scopeKey)) {
            $clsScope = $first.Scope; $clsReason = 'See per-method decisions in method-scope.csv'; $scopeBy = 'method'
        }
        $first = $first.PSObject.Copy(); $first.Scope = $clsScope; $first.ScopeReason = $clsReason
        $status = if ($first.Scope -ne '2d') { "out-of-scope:$($first.Scope)" }
                  elseif ($mapped -eq 0 -and $c.cited -eq 0) { 'unmapped' }
                  elseif ($mapped -eq 0) { 'cited-only' }
                  elseif ($mapped -ge 0.8 * $n) { 'mapped' } else { 'partial' }
        $evid = if ($first.Scope -ne '2d') { '' }
                elseif ($mapped -eq 0) { 'none' }
                elseif ($rf -gt 0) { 'run-failed' }
                elseif ($rp -eq $mapped) { 'run-passed' }
                elseif ($rp -gt 0) { 'run-partial' }
                elseif (@($mappedRows | Where-Object RunLog).Count) { 'unconfirmed' }
                else { 'not-run' }
        $docs = ''
        if ($first.Class -and $cites.Docs.ContainsKey($first.Class)) { $docs = ($cites.Docs[$first.Class] | Select-Object -Unique) -join ';' }
        $rustFiles = ''
        $rf2 = @($m | ForEach-Object { $_.RustFile } | Where-Object { $_ } | Group-Object | Sort-Object Count -Descending | Select-Object -First 3 | ForEach-Object { $_.Name })
        if ($rf2.Count) { $rustFiles = $rf2 -join ';' }
        elseif ($first.CitedBy) { $rustFiles = $first.CitedBy }
        $manualMappedCount = @($m | Where-Object { $_.ManualMapped }).Count
        $classRows.Add([pscustomobject]@{
            CsFile = $first.CsFile; Class = $first.Class; Area = $first.Area; Scope = $first.Scope; ScopeReason = $first.ScopeReason
            Methods = $n; Rows = $rows; Mapped = $mapped; ManualMapped = $manualMappedCount; AutoMapped = ($mapped - $manualMappedCount); Values = $c.values; Named = $c.named; Diverges = $c.diverges; Manual = $c.manual; Cited = $c.cited; None = $c.none
            Thin = $thin; Status = $status; Evidence = $evid; RunPass = $rp; RunFail = $rf; OptIn = $ro; WasmOnly = $rw
            Gap = $(if ($first.Scope -eq '2d') { $n - $mapped } else { 0 }); RustFiles = $rustFiles; DocsMention = $docs
            NamedInRustSource = ($cites.Rust.ContainsKey([string]$first.Class) -or $cites.Rust.ContainsKey([string]$g.Group[0].CsFile.Split('/')[-1].Replace('.cs', '')))
            ScopeBy = $scopeBy; Subject = $(if ($subj) { $subj.Type } else { '' }); SubjectFile = $(if ($subj) { $subj.CsFile } else { '' })
            SubjectInRust = $(if (-not $subj) { '' } elseif ($subj.Declared) { 'declared' } elseif ($subj.NamedInRust) { 'named' } else { 'absent' })
            SubjectRustFile = $(if ($subj) { $subj.DeclaredIn } else { '' })
        })
    }

    # Rust side: every test with its run state (used for the "run" column and for orphans)
    $mappedKeys = @{}; foreach ($x in $matchRows) { if ($x.RustKey -and $x.Tier -in 'values', 'named', 'diverges', 'manual') { $mappedKeys[$x.RustKey] = $x.Class } }
    foreach ($r in $rs) {
        $rustRunRows.Add([pscustomobject]@{
            Package = $r.Package; Target = $r.Target; File = $r.File; Test = $r.Path; Kind = $r.Kind; Ignored = $r.Ignored; IgnoreReason = $r.IgnoreReason
            RequiredFeatures = $r.RequiredFeatures; Cfg = $r.Cfg; Asserts = $r.Asserts; Run = $r.Run.Status; RunStale = $r.Run.Stale; RunLog = $r.Run.Log
            MappedToCsClass = $(if ($mappedKeys.ContainsKey($r.Key)) { $mappedKeys[$r.Key] } else { '' })
        })
    }
    # families: the C# test folders against the Rust crates, the table phase1.md section 5 had by hand
    $famRows = New-Object System.Collections.Generic.List[object]
    foreach ($g in ($cs | Group-Object Area | Sort-Object Name)) {
        $classes = @($g.Group | Group-Object File, Class).Count
        $c2 = @($classRows | Where-Object { $_.Area -eq $g.Name })
        $famRows.Add([pscustomobject]@{
            CsFolder = "Horizon.Tests/$($g.Name)"; Classes = $classes; Methods = $g.Count; Rows = ($g.Group | Measure-Object Rows -Sum).Sum
            InScopeClasses = @($c2 | Where-Object Scope -eq '2d').Count; InScopeMethods = (SumOf (@($c2 | Where-Object Scope -eq '2d')) 'Methods')
            OutOfScopeMethods = (SumOf (@($c2 | Where-Object Scope -ne '2d')) 'Methods')
            InScopeClassesNamedInRust = @($c2 | Where-Object { $_.Scope -eq '2d' -and $_.NamedInRustSource }).Count
            InScopeMethodsMapped = (SumOf (@($c2 | Where-Object Scope -eq '2d')) 'Mapped')
        })
    }
    Write-Rows 'csharp-families.csv' $famRows
    $crateRows = New-Object System.Collections.Generic.List[object]
    foreach ($g in ($rs | Group-Object Package | Sort-Object Name)) {
        $unit = @($g.Group | Where-Object { $_.Target -eq 'lib' -or $_.Target -like 'bin:*' }).Count
        $integ = @($g.Group | Where-Object { $_.Target -like 'it:*' }).Count
        $ex = @($g.Group | Where-Object { $_.Target -like 'ex:*' }).Count
        $crateRows.Add([pscustomobject]@{
            Package = $g.Name; Tests = $g.Count; UnitInSrc = $unit; IntegrationTestsDir = $integ; InExamples = $ex
            Ignored = @($g.Group | Where-Object Ignored).Count; WasmOnly = @($g.Group | Where-Object { $_.Kind -eq 'wasm_bindgen_test' }).Count
            Run = @($g.Group | Where-Object { $_.Run.Status -eq 'pass' }).Count; Failed = @($g.Group | Where-Object { $_.Run.Status -eq 'fail' }).Count
            NotInLogs = @($g.Group | Where-Object { $_.Run.Status -like 'not-in-logs*' }).Count
            MappedToCsharp = @($g.Group | Where-Object { $mappedKeys.ContainsKey($_.Key) }).Count
        })
    }
    Write-Rows 'rust-crates.csv' $crateRows
    Write-Rows 'csharp-tests.csv' $matchRows
    Write-Rows 'csharp-classes.csv' ($classRows | Sort-Object Scope, @{ e = 'Gap'; Descending = $true }, Class)
    Write-Rows 'rust-tests.csv' $rustRunRows
    Write-Rows 'manual-mappings-unresolved.csv' $manualUnresolved

    $in2d = @($classRows | Where-Object Scope -eq '2d')
    $summary['csharp_test_methods'] = $cs.Count
    $summary['csharp_test_classes'] = @($matchRows | Group-Object CsFile, Class).Count
    $summary['csharp_by_scope'] = [ordered]@{}
    foreach ($g in ($classRows | Group-Object Scope | Sort-Object Name)) { $summary['csharp_by_scope'][$g.Name] = [ordered]@{ classes = $g.Count; methods = ($g.Group | Measure-Object Methods -Sum).Sum } }
    $summary['classes_2d_by_status'] = [ordered]@{}
    foreach ($g in ($in2d | Group-Object Status | Sort-Object Name)) { $summary['classes_2d_by_status'][$g.Name] = [ordered]@{ classes = $g.Count; methods = ($g.Group | Measure-Object Methods -Sum).Sum } }
    $summary['methods_2d_by_tier'] = [ordered]@{}
    foreach ($g in ($matchRows | Where-Object Scope -eq '2d' | Group-Object Tier | Sort-Object Name)) { $summary['methods_2d_by_tier'][$g.Name] = $g.Count }
    $summary['mapped_2d_methods_by_run'] = [ordered]@{}
    foreach ($g in ($matchRows | Where-Object { $_.Scope -eq '2d' -and $_.Tier -in 'values', 'named', 'diverges', 'manual' } | Group-Object Run | Sort-Object Name)) { $summary['mapped_2d_methods_by_run'][$g.Name] = $g.Count }
    $summary['confirmed_exact_2d_methods'] = @($matchRows | Where-Object Confirmed).Count
    $summary['reviewed_gaps'] = @($matchRows | Where-Object ManualReason -eq 'reviewed-gap').Count
    $summary['manual_mappings_rows'] = $manualMappings.Count
    $summary['manual_mappings_unresolved'] = $manualUnresolved.Count
    $summary['manual_mapped_2d_methods'] = @($matchRows | Where-Object { $_.Scope -eq '2d' -and $_.ManualMapped }).Count
    $summary['rust_tests'] = $rs.Count
    $summary['rust_tests_by_run'] = [ordered]@{}
    foreach ($g in ($rustRunRows | Group-Object Run | Sort-Object Name)) { $summary['rust_tests_by_run'][$g.Name] = $g.Count }
    $summary['rust_tests_unmapped_to_any_csharp'] = @($rustRunRows | Where-Object { -not $_.MappedToCsClass }).Count
}

# ---- 4b. feature judgments, with a probe that is re-run every time ---------------------------------------------------------

if ($Stage -contains 'tests') {
    $judg = @(Read-Judgments -Dir $JudgmentsDir | Where-Object { $_.Kind -eq 'feature' })
    if ($judg.Count -gt 0) {
        Say "probing $($judg.Count) judged features"
        $prodTexts = New-Object System.Collections.Generic.List[object]
        foreach ($rf in $rsFiles) {
            if ($rf.Rel -match '(^|/)tests/' -or $rf.Rel -match '_tests?\.rs$') { continue }
            $prodTexts.Add([pscustomobject]@{ Rel = $rf.Rel; Text = [IO.File]::ReadAllText($rf.Full) })
        }
        $classByName = @{}; foreach ($c in $classRows) { if ($c.Class) { $classByName[$c.Class] = $c } }
        $featRows = New-Object System.Collections.Generic.List[object]
        foreach ($j in $judg) {
            $hits = 0; $top = @()
            if ($j.RustProbe) {
                $rx = [regex]::new($j.RustProbe, 'IgnoreCase')
                $per = @{}
                foreach ($pt in $prodTexts) { $n = $rx.Matches($pt.Text).Count; if ($n -gt 0) { $per[$pt.Rel] = $n; $hits += $n } }
                $top = @($per.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 3 | ForEach-Object { "$($_.Key)($($_.Value))" })
            }
            $gone = @()
            foreach ($cp in ($j.CsPaths -split ';' | Where-Object { $_ })) { if (-not (Test-Path -LiteralPath (Join-Path $horizonRoot $cp.Trim()))) { $gone += $cp.Trim() } }
            $tm = 0; $tmapped = 0; $trun = 0; $classesFound = 0
            foreach ($cn in ($j.CsTests -split ';' | Where-Object { $_ })) {
                if ($classByName.ContainsKey($cn.Trim())) {
                    $c = $classByName[$cn.Trim()]; $classesFound++
                    $tm += [int]$c.Methods; $tmapped += ([int]$c.Values + [int]$c.Named + [int]$c.Diverges + [int]$c.Manual); $trun += [int]$c.RunPass
                }
            }
            $flag = ''
            if ($gone.Count) { $flag = "STALE: C# path gone ($($gone -join ', '))" }
            elseif ($j.Verdict -like 'missing*' -and $hits -gt 0) { $flag = 'REJUDGE: probe now hits Rust code' }
            elseif ($j.Verdict -in 'present', 'renamed' -and $hits -eq 0 -and $j.RustProbe) { $flag = 'REJUDGE: probe no longer hits' }
            $featRows.Add([pscustomobject]@{
                Id = $j.Id; Area = $j.Area; Feature = $j.Feature; Verdict = $j.Verdict; Priority = $j.Priority; CsPaths = $j.CsPaths; CsTests = $j.CsTests
                CsTestMethods = $tm; MappedByTests = $tmapped; MappedAndPassed = $trun; ProbeHits = $hits; ProbeTop = ($top -join ';'); Flag = $flag; Evidence = $j.Evidence
            })
        }
        Write-Rows 'features.csv' $featRows
        $summary['features_judged'] = $featRows.Count
        $summary['features_by_verdict'] = [ordered]@{}
        foreach ($g in ($featRows | Group-Object Verdict | Sort-Object Name)) { $summary['features_by_verdict'][$g.Name] = $g.Count }
        $summary['features_flagged'] = @($featRows | Where-Object Flag).Count
    }
}

# ---- 5. missing callers ----------------------------------------------------------------------------------------------

if ($Stage -contains 'callers') {
    Say 'counting references of public Rust items'
    $rustRootsProd = @('crates', 'src') | ForEach-Object { Join-Path $rustRoot $_ }
    $allFiles = @(Get-SourceFiles -Roots (@('crates', 'src', 'examples', 'tests', 'tools', 'mobile', 'web') | ForEach-Object { Join-Path $rustRoot $_ }) -Filter '*.rs' -ExcludePattern '\\target\\' |
            ForEach-Object { [pscustomobject]@{ Rel = (Get-RelativeSlash $rustRoot $_.FullName); Full = $_.FullName } })
    $wc = Get-RustWordCounts -RustFiles $allFiles
    $unref = New-Object System.Collections.Generic.List[object]
    foreach ($f in (Get-SourceFiles -Roots $rustRootsProd -Filter '*.rs' -ExcludePattern '\\(target|tests)\\')) {
        $rel = Get-RelativeSlash $rustRoot $f.FullName
        if ($rel -match '_tests?\.rs$') { continue }
        $text = [IO.File]::ReadAllText($f.FullName)
        foreach ($d in [Coverage2D.Scan]::RustDecls($text)) {
            if (-not $d.Pub -or $d.InTest -or $d.Kind -eq 'mod' -or $d.Name.Length -lt 5) { continue }
            $p = 0; $t = 0
            [void]$wc.Prod.TryGetValue($d.Name, [ref]$p); [void]$wc.Test.TryGetValue($d.Name, [ref]$t)
            if ($p -le 1) {
                $unref.Add([pscustomobject]@{ File = $rel; Line = $d.Line; Kind = $d.Kind; Name = $d.Name; ProdWords = $p; TestWords = $t; Reading = $(if ($t -gt 0) { 'only tests reach it' } else { 'no use anywhere in this tree' }) })
            }
        }
    }
    Write-Rows 'rust-unreferenced.csv' ($unref | Sort-Object File, Line)
    $dead = @($deadRows.Values | Where-Object { $_.File -notmatch '(^|/)(tests|examples)/' } | ForEach-Object {
            [pscustomobject]@{ File = $_.File; Line = $_.Line; What = $_.What; How = $_.How; Log = (Get-RelativeSlash $rustRoot $_.Log); LogTime = $_.When.ToString('s') } })
    Write-Rows 'compiler-never-used.csv' ($dead | Sort-Object File, Line)
    $summary['rust_pub_items_without_prod_reference'] = $unref.Count
    $summary['rust_pub_items_reached_only_by_tests'] = @($unref | Where-Object { $_.TestWords -gt 0 }).Count
    $summary['compiler_never_used_warnings'] = $dead.Count
}

# ---- 6. gallery catalogue and check reports -------------------------------------------------------------------------

if ($Stage -contains 'catalog') {
    Say 'reading the gallery catalogues'
    $cat = New-Object System.Collections.Generic.List[object]
    $csCat = Join-Path $horizonRoot 'Horizon.Testing\Host\TestCatalog.cs'
    $rsCat = Join-Path $rustRoot 'examples\gallery2d\catalog.rs'
    $csIds = @{}; $rsIds = @{}
    if (Test-Path $csCat) {
        $t = [IO.File]::ReadAllText($csCat)
        foreach ($m in [regex]::Matches($t, 'new\(\s*"([a-z0-9\-]+)",\s*TestLevel\.(\w+)')) { $csIds[$m.Groups[1].Value] = $m.Groups[2].Value }
        $srcOf = @{}
        foreach ($m in [regex]::Matches($t, 'new\(\s*"([a-z0-9\-]+)",.*?"((?:Examples|Checks)/[^"]+\.cs)"', 'Singleline')) { $srcOf[$m.Groups[1].Value] = $m.Groups[2].Value }
    }
    if (Test-Path $rsCat) {
        $t = [IO.File]::ReadAllText($rsCat)
        foreach ($m in [regex]::Matches($t, 'entry\(\s*"([a-z0-9\-]+)",\s*Level::(\w+)')) { $rsIds[$m.Groups[1].Value] = $m.Groups[2].Value }
    }
    foreach ($id in (@($csIds.Keys) + @($rsIds.Keys) | Select-Object -Unique | Sort-Object)) {
        $inC = $csIds.ContainsKey($id); $inR = $rsIds.ContainsKey($id)
        $status = if ($inC -and $inR) { 'both' } elseif ($inC) { 'csharp-only' } else { 'rust-only' }
        $br = @($reportRows | Where-Object { $_.Id -eq $id })
        $latest = @{}
        foreach ($b in $br) { $k = $b.Platform; if (-not $latest.ContainsKey($k) -or $b.When -gt $latest[$k].When) { $latest[$k] = $b } }
        $ev = @($latest.Values | ForEach-Object { "$($_.Platform): $($_.Passed)/$($_.Count) passed, $($_.Failed) failed, $($_.Skipped) skipped ($($_.When.ToString('MM-dd HH:mm')))" }) -join ' | '
        $cat.Add([pscustomobject]@{
            Id = $id; CsLevel = $(if ($inC) { $csIds[$id] } else { '' }); RustLevel = $(if ($inR) { $rsIds[$id] } else { '' }); Status = $status
            LevelsAgree = $(if ($inC -and $inR) { $csIds[$id] -eq $rsIds[$id] } else { '' }); Reports = $ev
        })
    }
    Write-Rows 'gallery-catalog.csv' $cat
    # every check report row, newest per (platform, id)
    $latestAll = @{}
    foreach ($b in $reportRows) { $k = "$($b.Platform)|$($b.Id)"; if (-not $latestAll.ContainsKey($k) -or $b.When -gt $latestAll[$k].When) { $latestAll[$k] = $b } }
    Write-Rows 'check-reports.csv' (@($latestAll.Values) | Sort-Object Platform, Id | ForEach-Object {
            [pscustomobject]@{ Platform = $_.Platform; Id = $_.Id; Count = $_.Count; Passed = $_.Passed; Failed = $_.Failed; Skipped = $_.Skipped; Seconds = $_.Seconds; Seed = $_.Seed
                FirstFailure = $_.FirstFailure; Report = (Get-RelativeSlash $rustRoot $_.Log); ReportTime = $_.When.ToString('s') } })
    Write-Rows 'verify-steps.csv' (@($verifyRows | Sort-Object When, Step) | ForEach-Object {
            [pscustomobject]@{ Step = $_.Step; Status = $_.Status; Seconds = $_.Seconds; Detail = $_.Detail; Summary = (Get-RelativeSlash $rustRoot $_.Log); SummaryTime = $_.When.ToString('s') } })
    $summary['gallery_ids'] = [ordered]@{ csharp = $csIds.Count; rust = $rsIds.Count; both = @($cat | Where-Object Status -eq 'both').Count; csharp_only = (@($cat | Where-Object Status -eq 'csharp-only') | ForEach-Object Id); rust_only = (@($cat | Where-Object Status -eq 'rust-only') | ForEach-Object Id) }
}

# ---- write ---------------------------------------------------------------------------------------------------------

$summary['newest_rust_source'] = if ($rsFiles.Count) { ($rsFiles | Sort-Object Modified | Select-Object -Last 1).Modified.ToString('s') } else { '' }

# ---- report.md (generated, always overwritten) --------------------------------------------------------------------------

function Format-Table-Md($Rows, [string[]]$Columns) {
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.AppendLine('| ' + ($Columns -join ' | ') + ' |')
    [void]$sb.AppendLine('| ' + (($Columns | ForEach-Object { '---' }) -join ' | ') + ' |')
    foreach ($r in $Rows) {
        $cells = foreach ($c in $Columns) { ([string]$r.$c) -replace '\|', '/' -replace '\r?\n', ' ' }
        [void]$sb.AppendLine('| ' + ($cells -join ' | ') + ' |')
    }
    return $sb.ToString()
}

$report = New-Object System.Text.StringBuilder
if ($Stage -contains 'tests') {
    $in2dC = @($classRows | Where-Object Scope -eq '2d')
    [void]$report.AppendLine('# Crosswalk report (generated)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine("Generated by ``scripts/coverage-2d.ps1`` at $($started.ToString('s')). Do not edit; rerun the script. The reading of these numbers is in [crosswalk.md](../crosswalk.md).")
    [void]$report.AppendLine('')
    $evTimes = @($evRows | Where-Object { $_.Kind -like 'cargo-test*' } | ForEach-Object { [datetime]$_.Modified } | Sort-Object)
    if ($evTimes.Count) { [void]$report.AppendLine("Newest Rust source: $($summary['newest_rust_source']). Cargo test logs read: $($evTimes.Count), from $($evTimes[0].ToString('s')) to $($evTimes[-1].ToString('s')).") ; [void]$report.AppendLine('') }
    [void]$report.AppendLine('## C# test classes by scope')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($classRows | Group-Object Scope | Sort-Object Name | ForEach-Object { [pscustomobject]@{ Scope = $_.Name; Classes = $_.Count; Methods = ($_.Group | Measure-Object Methods -Sum).Sum } }) @('Scope', 'Classes', 'Methods')))
    [void]$report.AppendLine('## In-scope (2d) classes by mapping status')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($in2dC | Group-Object Status | Sort-Object Name | ForEach-Object { [pscustomobject]@{ Status = $_.Name; Classes = $_.Count; Methods = ($_.Group | Measure-Object Methods -Sum).Sum } }) @('Status', 'Classes', 'Methods')))
    [void]$report.AppendLine('## In-scope methods by evidence tier and run state')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($matchRows | Where-Object Scope -eq '2d' | Group-Object Tier | Sort-Object Name | ForEach-Object { [pscustomobject]@{ Tier = $_.Name; Methods = $_.Count } }) @('Tier', 'Methods')))
    [void]$report.AppendLine((Format-Table-Md ($matchRows | Where-Object { $_.Scope -eq '2d' -and $_.Tier -in 'values', 'named', 'diverges', 'manual' } | Group-Object Run | Sort-Object Name | ForEach-Object { [pscustomobject]@{ 'Run state of the matched Rust test' = $_.Name; Methods = $_.Count } }) @('Run state of the matched Rust test', 'Methods')))
    $mp = @($matchRows | Where-Object { $_.Scope -eq '2d' -and $_.Tier -in 'values', 'named', 'diverges', 'manual' -and $_.Run -eq 'pass' })
    [void]$report.AppendLine("Of the $($mp.Count) mapped methods whose Rust test passed in a log, $(@($mp | Where-Object { $_.RunStale -eq $true }).Count) have a Rust source file modified after that log was written (the pass is older than the code).")
    [void]$report.AppendLine('')
    [void]$report.AppendLine("Confirmed exact methods with a current passing test log: $($summary['confirmed_exact_2d_methods']). RunPass counts only those methods. Raw run states describe the selected Rust test, including partial and weak matches.")
    [void]$report.AppendLine('## In-scope areas')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($in2dC | Group-Object Area | Sort-Object { - ($_.Group | Measure-Object Methods -Sum).Sum } | ForEach-Object { $g = $_.Group; [pscustomobject]@{
                    Area = $_.Name; Classes = $g.Count; Methods = ($g | Measure-Object Methods -Sum).Sum; Values = ($g | Measure-Object Values -Sum).Sum; Named = ($g | Measure-Object Named -Sum).Sum
                    Manual = ($g | Measure-Object Manual -Sum).Sum; Diverges = ($g | Measure-Object Diverges -Sum).Sum; Cited = ($g | Measure-Object Cited -Sum).Sum; Unmapped = ($g | Measure-Object None -Sum).Sum; RunPass = ($g | Measure-Object RunPass -Sum).Sum; RunFail = ($g | Measure-Object RunFail -Sum).Sum } }) @('Area', 'Classes', 'Methods', 'Values', 'Named', 'Manual', 'Diverges', 'Cited', 'Unmapped', 'RunPass', 'RunFail')))
    [void]$report.AppendLine('## Largest unmapped in-scope classes (methods with no Rust counterpart found)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($in2dC | Sort-Object { - [int]$_.Gap }, Class | Select-Object -First 50) @('Class', 'Area', 'Methods', 'Gap', 'Status', 'Subject', 'SubjectInRust', 'RustFiles')))
    $div = @($matchRows | Where-Object Tier -eq 'diverges')
    if ($div.Count) {
        [void]$report.AppendLine('## Same name, different values (candidates for a test that checks something else)')
        [void]$report.AppendLine('')
        [void]$report.AppendLine((Format-Table-Md $div @('Class', 'Method', 'Via', 'Shared', 'CsLiterals', 'CsAsserts', 'RsAsserts', 'RustFile', 'RustTest')))
    }
    $fail = @($matchRows | Where-Object { $_.Scope -eq '2d' -and $_.Run -eq 'fail' })
    if ($fail.Count) {
        [void]$report.AppendLine('## Mapped Rust tests that FAILED in the newest log that has them')
        [void]$report.AppendLine('')
        [void]$report.AppendLine((Format-Table-Md $fail @('Class', 'Method', 'RustFile', 'RustTest', 'RunLog')))
    }
}
if ($out.ContainsKey('features.csv')) {
    [void]$report.AppendLine('## Judged features (docs/coverage/crosswalk/judgments.csv, probes re-run)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md $out['features.csv'] @('Id', 'Feature', 'Verdict', 'Priority', 'ProbeHits', 'MappedByTests', 'CsTestMethods', 'Flag')))
}
if ($out.ContainsKey('gallery-catalog.csv')) {
    $cc = @($out['gallery-catalog.csv'])
    [void]$report.AppendLine('## Gallery ids (Horizon.Testing TestCatalog.cs against examples/gallery2d/catalog.rs)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine("Both: $(@($cc | Where-Object Status -eq 'both').Count). C# only: $((@($cc | Where-Object Status -eq 'csharp-only') | ForEach-Object Id) -join ', '). Rust only: $((@($cc | Where-Object Status -eq 'rust-only') | ForEach-Object Id) -join ', '). Level disagreements: $((@($cc | Where-Object { $_.LevelsAgree -eq $false }) | ForEach-Object Id) -join ', ').")
    [void]$report.AppendLine('')
}
if ($out.ContainsKey('check-reports.csv')) {
    [void]$report.AppendLine('## Gallery check reports (newest per platform and check)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md $out['check-reports.csv'] @('Platform', 'Id', 'Passed', 'Failed', 'Skipped', 'ReportTime', 'Report')))
}
if ($out.ContainsKey('verify-steps.csv')) {
    $vs = @($out['verify-steps.csv']) ; $newest = @{}
    foreach ($v in $vs) { $k = $v.Step; if (-not $newest.ContainsKey($k) -or $v.SummaryTime -gt $newest[$k].SummaryTime) { $newest[$k] = $v } }
    [void]$report.AppendLine('## verify.ps1 steps (newest summary per step)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($newest.Values | Sort-Object Step) @('Step', 'Status', 'SummaryTime', 'Detail')))
}
if ($out.ContainsKey('rust-unreferenced.csv')) {
    $u = @($out['rust-unreferenced.csv'])
    [void]$report.AppendLine('## Public Rust items nothing else in the tree uses (name based, comments and strings not counted)')
    [void]$report.AppendLine('')
    [void]$report.AppendLine((Format-Table-Md ($u | Group-Object { ($_.File -split '/')[0..1] -join '/' } | Sort-Object Count -Descending | Select-Object -First 25 | ForEach-Object { [pscustomobject]@{ Where = $_.Name; Items = $_.Count; 'Only tests reach them' = @($_.Group | Where-Object { $_.TestWords -gt 0 }).Count } }) @('Where', 'Items', 'Only tests reach them')))
}
$summary['seconds'] = [int]((Get-Date) - $started).TotalSeconds
$summary['newest_rust_source'] = if ($rsFiles.Count) { ($rsFiles | Sort-Object Modified | Select-Object -Last 1).Modified.ToString('s') } else { '' }
if (-not $NoWrite) {
    if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Path $OutDir | Out-Null }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    foreach ($name in $out.Keys) {
        $rows = @($out[$name])
        $text = if ($rows.Count -gt 0) { (($rows | ConvertTo-Csv -NoTypeInformation) -join "`n") + "`n" } else { '' }
        [IO.File]::WriteAllText((Join-Path $OutDir $name), $text, $utf8)
    }
    if ($report.Length -gt 0) { [IO.File]::WriteAllText((Join-Path $OutDir 'report.md'), $report.ToString(), $utf8) }
    [IO.File]::WriteAllText((Join-Path $OutDir 'summary.json'), (($summary | ConvertTo-Json -Depth 6) + "`n"), $utf8)
    Say "wrote $($out.Count + 1) files to $OutDir"
}
$summary | ConvertTo-Json -Depth 6
