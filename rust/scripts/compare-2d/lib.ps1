# Helpers for scripts/compare-2d.ps1, dot-sourced by it. Nothing runs at load: functions and two constants only.
# ASCII only (Windows PowerShell 5.1 reads a BOM-less file in the ANSI code page).

$script:Inv = [System.Globalization.CultureInfo]::InvariantCulture
$script:Utf8 = New-Object System.Text.UTF8Encoding($false)

function Num([double]$Value) { return $Value.ToString('0.###', $script:Inv) }

function Quote-Arg([string]$Value) {
    if ($Value -match '[\s"]') { return '"' + ($Value -replace '"', '\"') + '"' }
    return $Value
}

function ConvertTo-Double([string]$Text) {
    $t = $Text.Trim().Replace(',', '.')
    $d = 0.0
    if ([double]::TryParse($t, [System.Globalization.NumberStyles]::Float, $script:Inv, [ref]$d)) { return $d }
    return $null
}

function Get-Median([double[]]$Values) {
    $v = @($Values | Sort-Object)
    if ($v.Count -eq 0) { return $null }
    $mid = [int][math]::Floor($v.Count / 2)
    if ($v.Count % 2 -eq 1) { return [math]::Round($v[$mid], 3) }
    return [math]::Round(($v[$mid - 1] + $v[$mid]) / 2.0, 3)
}

function Get-Peak($Values) {
    $v = @($Values | Where-Object { $null -ne $_ })
    if ($v.Count -eq 0) { return $null }
    return [math]::Round((($v | Measure-Object -Maximum).Maximum), 1)
}

# N, Min, Median, Max of the numbers that exist. N is 0 when none do.
function Get-Spread($Values) {
    $v = @($Values | Where-Object { $null -ne $_ } | ForEach-Object { [double]$_ })
    if ($v.Count -eq 0) { return [pscustomobject]@{ N = 0; Min = $null; Median = $null; Max = $null } }
    $m = $v | Measure-Object -Minimum -Maximum
    return [pscustomobject]@{ N = $v.Count; Min = [math]::Round($m.Minimum, 3); Median = (Get-Median $v); Max = [math]::Round($m.Maximum, 3) }
}

function Read-LogText([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return '' }
    $t = [System.IO.File]::ReadAllText($Path, $script:Utf8)
    return ($t -replace "\x1b\[[0-9;]*[A-Za-z]", '')
}

function Read-PngInfo([string]$Path) {
    $info = [ordered]@{ Path = $Path; Exists = $false; Bytes = $null; Width = $null; Height = $null; Sha256 = $null }
    if (-not (Test-Path -LiteralPath $Path)) { return [pscustomobject]$info }
    $info.Exists = $true
    $info.Bytes = (Get-Item -LiteralPath $Path).Length
    $info.Sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    $fs = [System.IO.File]::OpenRead($Path)
    try {
        $b = New-Object byte[] 24
        $n = $fs.Read($b, 0, 24)
        if ($n -eq 24 -and $b[1] -eq 0x50 -and $b[2] -eq 0x4E -and $b[3] -eq 0x47) {
            $info.Width = ([int]$b[16] -shl 24) -bor ([int]$b[17] -shl 16) -bor ([int]$b[18] -shl 8) -bor [int]$b[19]
            $info.Height = ([int]$b[20] -shl 24) -bor ([int]$b[21] -shl 16) -bor ([int]$b[22] -shl 8) -bor [int]$b[23]
        }
    } finally { $fs.Dispose() }
    return [pscustomobject]$info
}

# ---- catalogs, read from source so the shared id list cannot go stale --------------------------------------------
# C#:   new("sprites", TestLevel.FirstSteps, ...      Rust: entry("sprites", Level::FirstSteps, ...
function Get-CatalogIds([string]$Path, [string]$Kind) {
    if (-not (Test-Path -LiteralPath $Path)) { return @() }
    $text = [System.IO.File]::ReadAllText($Path, $script:Utf8)
    if ($Kind -eq 'csharp') { $rx = [regex]'new\(\s*"(?<id>[a-z0-9-]+)"\s*,\s*TestLevel\.(?<level>\w+)' }
    else { $rx = [regex]'entry\(\s*"(?<id>[a-z0-9-]+)"\s*,\s*Level::(?<level>\w+)' }
    $out = @()
    foreach ($m in $rx.Matches($text)) { $out += [pscustomobject]@{ Id = $m.Groups['id'].Value; Level = $m.Groups['level'].Value } }
    return $out
}

# ---- engine log lines ----------------------------------------------------------------------------------------------
# C#   "[Window Manager] Render at 61 a second, 1.20 ms a turn (3.10 at worst), 0 bytes a turn which is ..."
# Rust "[Engine] Render at 60 a second, 0.80 ms a turn (2.00 at worst)"
$script:LoopRx = [regex]'\[(?<src>[^\]]+)\]\s+(?<loop>[A-Za-z][A-Za-z ]*?) at (?<rate>[\d.,]+) a second, (?<ms>[\d.,]+) ms a turn \((?<worst>[\d.,]+) at worst\)(?:, (?<bytes>[\d.,]+) bytes a turn)?'
$script:GpuRx = [regex]'GPU (?<ms>[\d.,]+) ms a frame'
$script:DevRx = [regex]'device (?<used>[\d.,]+) MB in use of (?<block>[\d.,]+) in (?<n>\d+) blocks'
$script:WsRx = [regex]'working set (?<ws>[\d.,]+) MB, private (?<priv>[\d.,]+) MB'
# Rust, only with HORIZON_GPU_DIAGNOSTICS=1, stderr, about once a second while rendering:
#   "[Gpu] queue_ms=<decimal|unavailable> allocator_bytes=<integer|unavailable>"
# queue_ms is the latest completed GPU queue interval around the 2D pipeline (no capture, no present).
# allocator_bytes is wgpu's total_allocated_bytes: allocator state, not VRAM capacity, not a per-frame allocation.
$script:GpuDiagRx = [regex]'\[Gpu\]\s+queue_ms=(?<q>[\d.,]+|unavailable)\s+allocator_bytes=(?<b>\d+|unavailable)'

function Read-LoopLog([string]$Text, [int]$Warmup) {
    $byLoop = [ordered]@{}
    foreach ($m in $script:LoopRx.Matches($Text)) {
        $name = $m.Groups['loop'].Value.Trim()
        if (-not $byLoop.Contains($name)) { $byLoop[$name] = New-Object System.Collections.Generic.List[object] }
        $bytes = $null
        if ($m.Groups['bytes'].Success) { $bytes = ConvertTo-Double $m.Groups['bytes'].Value }
        $byLoop[$name].Add([pscustomobject]@{
            Rate = ConvertTo-Double $m.Groups['rate'].Value; Ms = ConvertTo-Double $m.Groups['ms'].Value
            Worst = ConvertTo-Double $m.Groups['worst'].Value; Bytes = $bytes })
    }
    $out = @()
    foreach ($name in $byLoop.Keys) {
        $all = @($byLoop[$name])
        $kept = @($all | Select-Object -Skip $Warmup)
        $worst = $null
        if ($kept.Count -gt 0) { $worst = [math]::Round((($kept | ForEach-Object { $_.Worst } | Measure-Object -Maximum).Maximum), 3) }
        $bytesVals = @($kept | Where-Object { $null -ne $_.Bytes } | ForEach-Object { $_.Bytes })
        $bytesMed = $null
        if ($bytesVals.Count -gt 0) { $bytesMed = Get-Median $bytesVals }
        $out += [pscustomobject]@{
            Loop = $name; IntervalsLogged = $all.Count; IntervalsUsed = $kept.Count
            MedianRatePerSec = (Get-Median @($kept | ForEach-Object { $_.Rate }))
            MedianMsPerTurn = (Get-Median @($kept | ForEach-Object { $_.Ms }))
            WorstTurnMs = $worst; MedianBytesPerTurn = $bytesMed
        }
    }
    return $out
}

# Samples of the [Gpu] line, after dropping the first SkipSamples (start-up). Units are kept apart on purpose:
# queue_ms is milliseconds of one completed queue interval; allocator_bytes is a byte count of allocator state.
function Read-GpuDiagnostics([string]$Text, [int]$SkipSamples) {
    $q = @(); $b = @(); $qNa = 0; $bNa = 0; $total = 0
    foreach ($m in $script:GpuDiagRx.Matches($Text)) {
        $total++
        if ($total -le $SkipSamples) { continue }
        if ($m.Groups['q'].Value -eq 'unavailable') { $qNa++ } else { $q += (ConvertTo-Double $m.Groups['q'].Value) }
        if ($m.Groups['b'].Value -eq 'unavailable') { $bNa++ } else { $b += [double]$m.Groups['b'].Value }
    }
    return [pscustomobject]@{
        LinesSeen = $total; SamplesKept = [math]::Max(0, $total - $SkipSamples)
        QueueMsSamples = $q.Count; QueueMsUnavailable = $qNa
        QueueMsMedian = $(if ($q.Count) { Get-Median $q } else { $null }); QueueMsMax = $(if ($q.Count) { [math]::Round((($q | Measure-Object -Maximum).Maximum), 3) } else { $null })
        AllocatorSamples = $b.Count; AllocatorUnavailable = $bNa
        AllocatorBytesMax = $(if ($b.Count) { [long](($b | Measure-Object -Maximum).Maximum) } else { $null })
        AllocatorBytesLast = $(if ($b.Count) { [long]$b[$b.Count - 1] } else { $null })
    }
}

# ---- check reports ---------------------------------------------------------------------------------------------------
# C# desktop writes no report file. It prints "[Checks] <id>, 7 of 8 held, 1 skipped, <note>." per scene and
# "[Checks] 40 of 41 checks passed." last (TestHost.JudgeCheck). Failure and skip names are not printed there.
function Read-CSharpCheckLog([string]$Text) {
    $rx = [regex]'\[Checks\] (?<id>[a-z0-9-]+), (?<held>\d+) of (?<count>\d+) held(?:, (?<skip>\d+) skipped)?(?:, (?<note>[^\r\n]*?))?\.\s*$'
    $rows = @()
    foreach ($line in ($Text -split "`r?`n")) {
        $m = $rx.Match($line.TrimEnd())
        if (-not $m.Success) { continue }
        $count = [int]$m.Groups['count'].Value
        $held = [int]$m.Groups['held'].Value
        $skipped = 0
        if ($m.Groups['skip'].Success) { $skipped = [int]$m.Groups['skip'].Value }
        $rows += [pscustomobject]@{ Id = $m.Groups['id'].Value; Count = $count; Failed = ($count - $held); Skipped = $skipped
            Note = $(if ($m.Groups['note'].Success) { $m.Groups['note'].Value } else { $null }); Failures = @(); Skips = @(); Seconds = $null }
    }
    $total = [regex]::Match($Text, '\[Checks\] (?<p>\d+) of (?<c>\d+) checks passed')
    $summary = $null
    if ($total.Success) { $summary = [pscustomobject]@{ Passed = [int]$total.Groups['p'].Value; Count = [int]$total.Groups['c'].Value; Line = $total.Value } }
    return [pscustomobject]@{ Rows = $rows; Complete = $total.Success; Summary = $summary }
}

# Rust writes JSON with the C# keys (examples/gallery2d/report.rs to_json): platform, seed, count, passed, failed,
# skipped, checks[{id, count, passed, failed, skipped, seconds, note, failures[], skips[]}].
function Read-CheckJson([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    try { $doc = [System.IO.File]::ReadAllText($Path, $script:Utf8) | ConvertFrom-Json } catch { return $null }
    $rows = @()
    foreach ($c in @($doc.checks)) {
        $rows += [pscustomobject]@{ Id = [string]$c.id; Count = [int]$c.count; Failed = [int]$c.failed; Skipped = [int]$c.skipped
            Note = $(if ($c.PSObject.Properties['note']) { [string]$c.note } else { $null })
            Failures = @($c.failures); Skips = @($c.skips); Seconds = $c.seconds }
    }
    return [pscustomobject]@{ Platform = [string]$doc.platform; Seed = [string]$doc.seed; Rows = $rows
        Count = [int]$doc.count; Failed = [int]$doc.failed; Skipped = [int]$doc.skipped }
}

# ---- test results ------------------------------------------------------------------------------------------------------
function Read-Trx([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    try { [xml]$x = [System.IO.File]::ReadAllText($Path, $script:Utf8) } catch { return $null }
    $ns = New-Object System.Xml.XmlNamespaceManager($x.NameTable)
    $ns.AddNamespace('t', 'http://microsoft.com/schemas/VisualStudio/TeamTest/2010')
    $counters = $x.SelectSingleNode('//t:ResultSummary/t:Counters', $ns)
    $failed = @()
    $skipped = @()
    foreach ($r in $x.SelectNodes('//t:UnitTestResult', $ns)) {
        $outcome = [string]$r.outcome
        if ($outcome -eq 'Failed') {
            $msg = $r.SelectSingleNode('t:Output/t:ErrorInfo/t:Message', $ns)
            $failed += [pscustomobject]@{ Test = [string]$r.testName; Message = $(if ($msg) { ([string]$msg.InnerText -split "`r?`n")[0] } else { '' }) }
        } elseif ($outcome -ne 'Passed') {
            $skipped += [pscustomobject]@{ Test = [string]$r.testName; Outcome = $outcome }
        }
    }
    if (-not $counters) { return $null }
    return [pscustomobject]@{ Total = [int]$counters.total; Executed = [int]$counters.executed; Passed = [int]$counters.passed
        Failed = [int]$counters.failed; NotExecuted = [int]$counters.notExecuted; FailedTests = $failed; NotRun = $skipped }
}

# ---- comparison rule ---------------------------------------------------------------------------------------------------
# Compares the median of one spread to another. Says what the numbers show and nothing more: no "faster", no
# "passes". overlap=true when the min..max ranges of the two sets of runs intersect, which is the only noise guard.
function Compare-Spreads($A, $B, [double]$Pct, [int]$MinRuns) {
    if ($A.N -lt $MinRuns -or $B.N -lt $MinRuns) { return [pscustomobject]@{ Verdict = "n/a (needs $MinRuns valid runs each, have $($A.N) and $($B.N))"; Ratio = $null } }
    if (-not $B.Median -or $B.Median -le 0) { return [pscustomobject]@{ Verdict = 'n/a (reference median is zero)'; Ratio = $null } }
    $ratio = [math]::Round($A.Median / $B.Median, 3)
    $change = [math]::Abs($ratio - 1.0) * 100.0
    $overlap = -not ($A.Min -gt $B.Max -or $B.Min -gt $A.Max)
    if ($change -lt $Pct) { $v = "within $(Num $Pct)% of the reference" }
    elseif ($overlap) { $v = 'differs by more than the threshold but the run ranges overlap: not distinguishable from noise' }
    elseif ($ratio -gt 1.0) { $v = 'higher than the reference, run ranges do not overlap' }
    else { $v = 'lower than the reference, run ranges do not overlap' }
    return [pscustomobject]@{ Verdict = $v; Ratio = $ratio }
}

# ---- check report validation ---------------------------------------------------------------------------------------------
# A report that is missing, empty, short of a scene the catalog lists, or that does not add up is a failure of the run,
# never a quiet pass. Returns problem objects {Kind, Detail}; empty when the report is sound.
#   Rows       scene rows (Id, Count, Failed, Skipped)
#   Summary    C# only: the "[Checks] P of C checks passed." numbers from stdout, or $null when the line never came
#   Doc        the parsed report.json (both sides write one), or $null
#   Expected   scene ids the run was asked for
function Test-CheckReport([string]$Side, $Rows, $Summary, $ExitCode, [string[]]$Expected, $Doc) {
    $problems = New-Object System.Collections.Generic.List[object]
    $rows = @($Rows)
    $ids = @($rows | ForEach-Object { $_.Id })
    $count = [int](($rows | Measure-Object Count -Sum).Sum)
    $failed = [int](($rows | Measure-Object Failed -Sum).Sum)
    $skipped = [int](($rows | Measure-Object Skipped -Sum).Sum)
    if ($rows.Count -eq 0) { $problems.Add([pscustomobject]@{ Kind = 'report-empty'; Detail = 'no check scene was reported' }) }
    $dups = @($rows | Group-Object Id | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
    if ($dups.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'report-duplicate'; Detail = "scene reported more than once: $($dups -join ', ')" }) }
    foreach ($id in @($Expected | Where-Object { $_ -and ($ids -notcontains $_) })) {
        $problems.Add([pscustomobject]@{ Kind = 'check-missing'; Detail = "no result for $id, which was asked for" })
    }
    foreach ($id in @($ids | Where-Object { $Expected.Count -gt 0 -and $Expected -notcontains $_ })) {
        $problems.Add([pscustomobject]@{ Kind = 'check-unexpected'; Detail = "a result for $id, which was not asked for" })
    }
    if ($Side -eq 'CSharp') {
        # The summary line of Horizon.Testing, "[Checks] P of C checks passed.", read from stdout.
        if ($null -eq $Summary) { $problems.Add([pscustomobject]@{ Kind = 'report-incomplete'; Detail = 'the final "[Checks] P of C checks passed." line never came' }) }
        else {
            if ($Summary.Count -ne $count) { $problems.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "summary line counts $($Summary.Count) checks, the scenes add up to $count" }) }
            if ($Summary.Passed -ne ($count - $failed)) { $problems.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "summary line says $($Summary.Passed) passed, the scenes give $($count - $failed)" }) }
        }
        # Horizon.Testing leaves with Environment.ExitCode = report.Failed, the sum over scenes.
        if ($null -ne $ExitCode -and $null -ne $Summary -and $ExitCode -ne $failed) { $problems.Add([pscustomobject]@{ Kind = 'exit-mismatch'; Detail = "exit code $ExitCode, the scenes report $failed failed" }) }
    }
    if ($null -ne $Doc) {
        if ($Doc.Count -ne $count) { $problems.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "report.json count $($Doc.Count), scenes add up to $count" }) }
        if ($Doc.Failed -ne $failed) { $problems.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "report.json failed $($Doc.Failed), scenes add up to $failed" }) }
        if ($Doc.Skipped -ne $skipped) { $problems.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "report.json skipped $($Doc.Skipped), scenes add up to $skipped" }) }
    }
    return $problems.ToArray()
}

# Compares the scene lines a program printed with the report file it wrote, scene by scene.
function Compare-CheckRows($A, $B, [string]$NameA, [string]$NameB) {
    $out = New-Object System.Collections.Generic.List[object]
    foreach ($x in @($A)) {
        $y = @($B | Where-Object { $_.Id -eq $x.Id } | Select-Object -First 1)
        if ($y.Count -eq 0) { $out.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "$($x.Id) is in $NameA but not in $NameB" }); continue }
        if ($y[0].Count -ne $x.Count -or $y[0].Failed -ne $x.Failed -or $y[0].Skipped -ne $x.Skipped) {
            $out.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "$($x.Id): $NameA $($x.Count)/$($x.Failed)/$($x.Skipped) and $NameB $($y[0].Count)/$($y[0].Failed)/$($y[0].Skipped) (count/failed/skipped)" })
        }
    }
    foreach ($y in @($B)) { if (-not (@($A) | Where-Object { $_.Id -eq $y.Id })) { $out.Add([pscustomobject]@{ Kind = 'report-mismatch'; Detail = "$($y.Id) is in $NameB but not in $NameA" }) } }
    return $out.ToArray()
}

# ---- C# test discovery ---------------------------------------------------------------------------------------------------
# "dotnet test --list-tests" prints "The following Tests are available:" and then one indented name per test.
function Read-TestList([string]$Text) {
    $names = New-Object System.Collections.Generic.List[string]
    $on = $false
    foreach ($line in ($Text -split "`r?`n")) {
        if (-not $on) { if ($line -match 'The following Tests are available') { $on = $true }; continue }
        if ($line -match '^\s{2,}\S') { $names.Add($line.Trim()); continue }
        if ($line.Trim() -eq '') { continue }
        if ($names.Count -gt 0) { break }
    }
    return $names.ToArray()
}

# An entry is a namespace, a class or a method (Class.Method). A discovered name belongs to it when it is the name, a member
# of it, or the name followed by the arguments of a theory row, e.g. Class.Method(a: 1).
function Test-TestEntryMatch([string]$Name, [string]$Entry) {
    return ($Name -eq $Entry -or $Name.StartsWith($Entry + '.') -or $Name.StartsWith($Entry + '('))
}

function Get-TestClassName([string]$Name) {
    $base = ($Name -replace '\(.*$', '')
    $i = $base.LastIndexOf('.')
    if ($i -le 0) { return '' }
    return $base.Substring(0, $i)
}

# What the filter really selects, against what it is meant to select. No test is run to find out.
#   Names       what the filter selected, one discovered name per test
#   Included    the class names, and the Class.Method names, the selection is meant to cover (ignored for a custom -TestFilter)
#   Pattern3D   regex of words that mark a test as 3D, ray tracing or 3D physics
#   AllNames    optional: every test of the project, from an unfiltered listing. With it the gate also checks the review file
#   Reviewed    optional: rows of tests-reviewed.csv (class, tests, decision include|exclude|methods)
function Test-TestDiscovery([string[]]$Names, [string[]]$Included, [string]$Pattern3D, [bool]$CustomFilter, [string[]]$AllNames = @(), $Reviewed = @()) {
    $problems = New-Object System.Collections.Generic.List[object]
    $names = @($Names)
    $byClass = @($names | Group-Object { Get-TestClassName $_ } | Sort-Object Name | ForEach-Object { [pscustomobject]@{ Class = $_.Name; Tests = $_.Count } })
    if ($names.Count -eq 0) { $problems.Add([pscustomobject]@{ Kind = 'discovery-empty'; Detail = 'the filter selects no test (or the list could not be read)' }) }
    $hits3d = @($names | Where-Object { $_ -match $Pattern3D })
    if ($hits3d.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'test-3d'; Detail = "$($hits3d.Count) selected test name(s) look 3D, first: $((@($hits3d) | Select-Object -First 5) -join ' | ')" }) }
    $reviewCheck = $null
    if (-not $CustomFilter) {
        # Class entries are looked up in a table; only the few method entries are matched name by name.
        $includedClassSet = @{}
        $methodEntries0 = New-Object System.Collections.Generic.List[string]
        $reviewedInclude = @{}
        foreach ($r in @($Reviewed)) { if ([string]$r.decision -eq 'include') { $reviewedInclude[[string]$r.class] = 1 } }
        foreach ($entry in @($Included)) { if (@($Reviewed).Count -gt 0 -and $reviewedInclude.ContainsKey($entry)) { $includedClassSet[$entry] = 1 } else { $methodEntries0.Add($entry) } }
        $selByClass = @{}
        foreach ($n in $names) { $c = Get-TestClassName $n; if (-not $selByClass.ContainsKey($c)) { $selByClass[$c] = New-Object System.Collections.Generic.List[string] }; $selByClass[$c].Add($n) }
        foreach ($entry in @($Included)) {
            if ($includedClassSet.ContainsKey($entry)) { $any = $(if ($selByClass.ContainsKey($entry)) { 1 } else { 0 }) }
            else { $any = @($names | Where-Object { Test-TestEntryMatch $_ $entry }).Count }
            if ($any -eq 0) { $problems.Add([pscustomobject]@{ Kind = 'class-no-tests'; Detail = "$entry selected no test; the name may be wrong" }) }
        }
        $stray = @($names | Where-Object { $n = $_; -not $includedClassSet.ContainsKey((Get-TestClassName $n)) -and -not (@($methodEntries0) | Where-Object { Test-TestEntryMatch $n $_ }) } | ForEach-Object { Get-TestClassName $_ } | Select-Object -Unique)
        if ($stray.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'class-unexpected'; Detail = "the substring filter also selects: $($stray -join ', ')" }) }
        if (@($AllNames).Count -gt 0 -and @($Reviewed).Count -gt 0) {
            $all = @($AllNames)
            $rev = @{}; foreach ($r in @($Reviewed)) { $rev[[string]$r.class] = $r }
            $allClasses = @{}; foreach ($n in $all) { $c = Get-TestClassName $n; if (-not $allClasses.ContainsKey($c)) { $allClasses[$c] = 0 }; $allClasses[$c]++ }
            $undecided = @($allClasses.Keys | Where-Object { -not $rev.ContainsKey($_) } | Sort-Object)
            if ($undecided.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'class-undecided'; Detail = "$($undecided.Count) class(es) of the test project are not in the review file, first: $((@($undecided) | Select-Object -First 8) -join ', ')" }) }
            $gone = @($rev.Keys | Where-Object { -not $allClasses.ContainsKey($_) } | Sort-Object)
            if ($gone.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'class-gone'; Detail = "$($gone.Count) reviewed class(es) are no longer in the test project, first: $((@($gone) | Select-Object -First 8) -join ', ')" }) }
            $changed = @($allClasses.Keys | Where-Object { $rev.ContainsKey($_) -and [int]$rev[$_].tests -ne $allClasses[$_] } | Sort-Object)
            if ($changed.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'class-count-changed'; Detail = "$($changed.Count) reviewed class(es) have a different number of tests than when they were reviewed, first: $((@($changed) | Select-Object -First 8) -join ', ')" }) }
            $methodEntries = @($methodEntries0)
            $expected = New-Object System.Collections.Generic.List[string]
            foreach ($n in $all) {
                $c = Get-TestClassName $n
                if (-not $rev.ContainsKey($c)) { continue }
                $dec = [string]$rev[$c].decision
                if ($dec -eq 'include') { $expected.Add($n) }
                elseif ($dec -eq 'methods') { foreach ($me in $methodEntries) { if (Test-TestEntryMatch $n $me) { $expected.Add($n); break } } }
            }
            $selSet = @{}; foreach ($n in $names) { $selSet[$n] = 1 }
            $expSet = @{}; foreach ($n in $expected) { $expSet[$n] = 1 }
            $extra = @($names | Where-Object { -not $expSet.ContainsKey($_) })
            $missing = @($expected | Where-Object { -not $selSet.ContainsKey($_) })
            if ($extra.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'selected-not-reviewed'; Detail = "$($extra.Count) selected test(s) are not an include of the review file, first: $((@($extra) | Select-Object -First 3) -join ' | ')" }) }
            if ($missing.Count -gt 0) { $problems.Add([pscustomobject]@{ Kind = 'reviewed-not-selected'; Detail = "$($missing.Count) test(s) the review file includes were not selected, first: $((@($missing) | Select-Object -First 3) -join ' | ')" }) }
            $reviewCheck = [pscustomobject]@{ AllTests = $all.Count; AllClasses = $allClasses.Count; ReviewedClasses = $rev.Count; Expected = $expected.Count
                IncludedClasses = @($Reviewed | Where-Object { $_.decision -eq 'include' }).Count; MethodClasses = @($Reviewed | Where-Object { $_.decision -eq 'methods' }).Count
                ExcludedClasses = @($Reviewed | Where-Object { $_.decision -eq 'exclude' }).Count }
        }
    }
    return [pscustomobject]@{ Ok = ($problems.Count -eq 0); Problems = $problems.ToArray(); Total = $names.Count; ByClass = $byClass; Review = $reviewCheck }
}

# ---- child processes of a run ------------------------------------------------------------------------------------------
# A hook for Invoke-Owned (-OnPoll): once a poll, notes the names of every process below the run's own and when each was
# first seen. Children that start and end between two polls are not seen, so this is evidence of what lived for a while.
function New-ChildWatch() { return @{ Seen = @{}; Pids = @{}; Cmd = @{}; Polls = 0; Failed = 0 } }
function Step-ChildWatch($State, $Process, [double]$Sec) {
    $State.Polls++
    try { $all = @(Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId, Name, CommandLine -ErrorAction Stop) }
    catch { $State.Failed++; return }
    $byParent = @{}
    foreach ($r in $all) { $k = [int]$r.ParentProcessId; if (-not $byParent.ContainsKey($k)) { $byParent[$k] = New-Object System.Collections.Generic.List[object] }; $byParent[$k].Add($r) }
    $queue = New-Object System.Collections.Generic.Queue[int]
    $queue.Enqueue([int]$Process.Id)
    $guard = 0
    while ($queue.Count -gt 0 -and $guard -lt 500) {
        $guard++
        $parent = $queue.Dequeue()
        if (-not $byParent.ContainsKey($parent)) { continue }
        foreach ($r in $byParent[$parent]) {
            $name = ([string]$r.Name) -replace '\.exe$', ''
            if (-not $State.Seen.ContainsKey($name)) { $State.Seen[$name] = [math]::Round($Sec, 1); $State.Pids[$name] = New-Object 'System.Collections.Generic.HashSet[int]'; $State.Cmd[$name] = New-Object System.Collections.Generic.List[string] }
            [void]$State.Pids[$name].Add([int]$r.ProcessId)
            if ($r.CommandLine -and $State.Cmd[$name].Count -lt 40) {
                # The script file is a fresh random name per test; keep one line per distinct script name so the list says what ran.
                $line = ([string]$r.CommandLine) -replace '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}', '<guid>' -replace 'horizon-edit-rpc-[a-z0-9.]+', 'horizon-edit-rpc-<id>'
                if (-not $State.Cmd[$name].Contains($line)) { $State.Cmd[$name].Add($line) }
            }
            $queue.Enqueue([int]$r.ProcessId)
        }
    }
}
