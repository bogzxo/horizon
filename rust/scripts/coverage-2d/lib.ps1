# Library for scripts/coverage-2d.ps1. Dot-sourced. Static reading only: nothing here runs cargo, a test, an app or the GPU.
# Works in Windows PowerShell 5.1 and PowerShell 7+.

Set-StrictMode -Version 2

function Import-CoverageScanner {
    param([string]$Dir)
    if ('Coverage2D.Scan' -as [type]) { return }
    $src = [IO.File]::ReadAllText((Join-Path $Dir 'Scan.cs'))
    Add-Type -TypeDefinition $src -Language CSharp -ReferencedAssemblies 'System.dll', 'System.Core.dll'
}

function ConvertTo-Slash([string]$p) { return $p.Replace('\', '/') }

function Get-RelativeSlash([string]$Root, [string]$Path) {
    $r = [IO.Path]::GetFullPath($Root).TrimEnd('\', '/')
    $f = [IO.Path]::GetFullPath($Path)
    if ($f.StartsWith($r, [StringComparison]::OrdinalIgnoreCase)) { $f = $f.Substring($r.Length).TrimStart('\', '/') }
    return (ConvertTo-Slash $f)
}

# Reads a text file, honouring a BOM: PowerShell 5.1 redirection writes UTF-16 and several logs were made that way.
function Read-AnyText([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    if ($b.Length -ge 2 -and $b[0] -eq 0xFF -and $b[1] -eq 0xFE) { return [Text.Encoding]::Unicode.GetString($b, 2, $b.Length - 2) }
    if ($b.Length -ge 2 -and $b[0] -eq 0xFE -and $b[1] -eq 0xFF) { return [Text.Encoding]::BigEndianUnicode.GetString($b, 2, $b.Length - 2) }
    if ($b.Length -ge 3 -and $b[0] -eq 0xEF -and $b[1] -eq 0xBB -and $b[2] -eq 0xBF) { return [Text.Encoding]::UTF8.GetString($b, 3, $b.Length - 3) }
    return [Text.Encoding]::UTF8.GetString($b)
}

function Get-SourceFiles {
    param([string[]]$Roots, [string]$Filter, [string]$ExcludePattern)
    foreach ($r in $Roots) {
        if (-not (Test-Path -LiteralPath $r)) { continue }
        Get-ChildItem -LiteralPath $r -Recurse -File -Filter $Filter -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -notmatch $ExcludePattern }
    }
}

function Test-RuleMatch($Rules, [string]$Rel) {
    foreach ($rule in $Rules) { if ($Rel -match $rule.Path) { return $rule } }
    return $null
}

# ---- C# tests -----------------------------------------------------------------------------------------------------

function Get-CsTestInventory {
    param($Ctx)
    $root = Join-Path $Ctx.HorizonRoot 'Horizon.Tests'
    $files = Get-SourceFiles -Roots @($root) -Filter '*.cs' -ExcludePattern '\\(obj|bin)\\'
    $tok3d = $Ctx.Tok3D
    $out = New-Object System.Collections.Generic.List[object]
    foreach ($f in $files) {
        $text = [IO.File]::ReadAllText($f.FullName)
        $tests = [Coverage2D.Scan]::CSharpTests($text)
        if ($tests.Count -eq 0) { continue }
        $rel = Get-RelativeSlash $Ctx.HorizonRoot $f.FullName
        $scope = '2d'; $reason = ''
        $rule = Test-RuleMatch $Ctx.Scope.TestPathRules $rel
        if ($rule) { $scope = $rule.Scope; $reason = $rule.Reason }
        else {
            $m = $tok3d.Matches($text)
            if ($m.Count -ge $Ctx.Scope.Tokens3DMin) { $scope = '3d'; $reason = "uses $($m[0].Value) and $($m.Count - 1) more 3D words" }
        }
        foreach ($t in $tests) {
            $out.Add([pscustomobject]@{
                File = $rel; Stem = [IO.Path]::GetFileNameWithoutExtension($f.Name); Class = $t.Class; Method = $t.Method
                Kind = $t.Kind; Rows = $t.Rows; Dynamic = $t.Dynamic; Skipped = $t.Skipped; Line = $t.Line
                Asserts = $t.Asserts; Lits = $t.Literals; Norm = [Coverage2D.Scan]::Norm($t.Method)
                Area = $(if (($rel -split '/').Count -gt 2) { ($rel -split '/')[1] } else { '(root)' }); Scope = $scope; ScopeReason = $reason
            })
        }
    }
    return $out
}

# ---- Rust tests ---------------------------------------------------------------------------------------------------

function Get-CargoPackage {
    param($Ctx, [string]$Dir)
    $d = $Dir
    while ($d -and $d.Length -ge $Ctx.RustRoot.Length) {
        if ($Ctx.PackageCache.ContainsKey($d)) { return $Ctx.PackageCache[$d] }
        $c = Join-Path $d 'Cargo.toml'
        if (Test-Path -LiteralPath $c) {
            $name = $null; $targets = @{}
            $section = ''
            $cur = $null
            foreach ($line in [IO.File]::ReadAllLines($c)) {
                if ($line -match '^\s*\[\[(\w+)\]\]') { $section = $Matches[1]; $cur = @{ Kind = $section; Name = ''; Path = ''; Req = '' }; $targets[[guid]::NewGuid().ToString()] = $cur; continue }
                if ($line -match '^\s*\[([^\]]+)\]') { $section = $Matches[1]; $cur = $null; continue }
                if ($section -eq 'package' -and $null -eq $name -and $line -match '^\s*name\s*=\s*"([^"]+)"') { $name = $Matches[1] }
                if ($cur) {
                    if ($line -match '^\s*name\s*=\s*"([^"]+)"') { $cur.Name = $Matches[1] }
                    elseif ($line -match '^\s*path\s*=\s*"([^"]+)"') { $cur.Path = $Matches[1] }
                    elseif ($line -match '^\s*required-features\s*=\s*\[([^\]]*)\]') { $cur.Req = ($Matches[1] -replace '[\s"]', '') }
                }
            }
            if ($name) {
                $pkg = [pscustomobject]@{ Name = $name; Dir = $d; Targets = @($targets.Values) }
                $Ctx.PackageCache[$d] = $pkg
                return $pkg
            }
        }
        $parent = Split-Path -Parent $d
        if ($parent -eq $d) { break }
        $d = $parent
    }
    return $null
}

# Names the cargo target a Rust source file belongs to and the module path of the file inside it, the way a test name is printed.
function Resolve-RustTarget {
    param($Ctx, [string]$FullPath)
    $pkg = Get-CargoPackage -Ctx $Ctx -Dir (Split-Path -Parent $FullPath)
    if (-not $pkg) { return $null }
    $rel = (Get-RelativeSlash $pkg.Dir $FullPath)
    $parts = $rel -split '/'
    $target = 'lib'; $mods = @(); $req = ''
    $first = $parts[0]
    $stem = [IO.Path]::GetFileNameWithoutExtension($parts[$parts.Count - 1])
    $tail = if ($parts.Count -gt 2) { $parts[2..($parts.Count - 1)] } else { @() }
    switch ($first) {
        'src' {
            if ($parts.Count -ge 3 -and $parts[1] -eq 'bin') {
                $n = [IO.Path]::GetFileNameWithoutExtension($parts[2]); $target = "bin:$n"
                $mods = @($parts[3..($parts.Count - 1)] | Where-Object { $_ }) | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) } | Where-Object { $_ -ne 'main' -and $_ -ne 'mod' }
            }
            elseif ($rel -eq 'src/main.rs') { $target = "bin:$($pkg.Name)" }
            else {
                $segs = @($parts[1..($parts.Count - 1)])
                $segs[$segs.Count - 1] = [IO.Path]::GetFileNameWithoutExtension($segs[$segs.Count - 1])
                $mods = @($segs | Where-Object { $_ -ne 'mod' -and $_ -ne 'lib' })
            }
        }
        'tests' {
            if ($parts.Count -eq 2) { $target = "it:$stem" }
            else {
                $target = "it:$($parts[1])"
                $segs = @($parts[2..($parts.Count - 1)]); $segs[$segs.Count - 1] = [IO.Path]::GetFileNameWithoutExtension($segs[$segs.Count - 1])
                $mods = @($segs | Where-Object { $_ -ne 'mod' -and $_ -ne 'main' })
            }
        }
        'examples' {
            if ($parts.Count -eq 2) { $target = "ex:$stem" }
            else {
                $target = "ex:$($parts[1])"
                $segs = @($parts[2..($parts.Count - 1)]); $segs[$segs.Count - 1] = [IO.Path]::GetFileNameWithoutExtension($segs[$segs.Count - 1])
                $mods = @($segs | Where-Object { $_ -ne 'mod' -and $_ -ne 'main' })
            }
        }
        default { $target = "other:$first" }
    }
    $tn = ($target -split ':', 2)[-1]
    foreach ($t in $pkg.Targets) { if ($t.Name -eq $tn -and $t.Req) { $req = $t.Req } }
    return [pscustomobject]@{ Package = $pkg.Name; PackageDir = $pkg.Dir; Target = $target; Modules = ($mods -join '::'); RequiredFeatures = $req; Rel = $rel }
}

function Get-RsTestInventory {
    param($Ctx)
    $roots = @('crates', 'src', 'examples', 'tests', 'tools', 'mobile', 'web') | ForEach-Object { Join-Path $Ctx.RustRoot $_ }
    $files = Get-SourceFiles -Roots $roots -Filter '*.rs' -ExcludePattern '\\target\\'
    $out = New-Object System.Collections.Generic.List[object]
    $fileTable = New-Object System.Collections.Generic.List[object]
    foreach ($f in $files) {
        $text = [IO.File]::ReadAllText($f.FullName)
        $rt = Resolve-RustTarget -Ctx $Ctx -FullPath $f.FullName
        $rel = Get-RelativeSlash $Ctx.RustRoot $f.FullName
        $tests = [Coverage2D.Scan]::RustTests($text)
        $fileTable.Add([pscustomobject]@{ Rel = $rel; Full = $f.FullName; Package = $(if ($rt) { $rt.Package } else { '' }); Target = $(if ($rt) { $rt.Target } else { '' }); Modified = $f.LastWriteTime; Bytes = $f.Length; Tests = $tests.Count })
        if ($tests.Count -eq 0) { continue }
        foreach ($t in $tests) {
            $mods = @(); if ($rt -and $rt.Modules) { $mods += $rt.Modules }; if ($t.Modules) { $mods += $t.Modules }
            $path = (($mods + $t.Name) -join '::')
            $pkgName = if ($rt) { $rt.Package } else { '' }
            $tgt = if ($rt) { $rt.Target } else { '' }
            $out.Add([pscustomobject]@{
                Package = $pkgName; Target = $tgt; File = $rel; Path = $path; Name = $t.Name; Kind = $t.Kind
                Ignored = $t.Ignored; IgnoreReason = $t.IgnoreReason; ShouldPanic = $t.ShouldPanic; Cfg = $t.Cfg
                RequiredFeatures = $(if ($rt) { $rt.RequiredFeatures } else { '' }); Line = $t.Line; Asserts = $t.Asserts
                Lits = $t.Literals; Norm = [Coverage2D.Scan]::Norm($t.Name); Key = "$pkgName|$tgt|$path"
                Modified = $f.LastWriteTime
            })
        }
    }
    return [pscustomobject]@{ Tests = $out; Files = $fileTable }
}

# ---- citations ----------------------------------------------------------------------------------------------------

# Finds, in Rust sources and in the coverage notes, the C# test classes and files they name. A citation says where a
# port was meant to be, not that it is equal; the matching below checks values before it calls anything mapped.
function Get-Citations {
    param($Ctx, $CsTests, $RustFiles)
    $names = @{}
    foreach ($t in $CsTests) {
        if ($t.Class) { $names[$t.Class] = $t.File }
        $names[$t.Stem] = $t.File
    }
    $alt = ($names.Keys | Sort-Object { -$_.Length } | ForEach-Object { [regex]::Escape($_) }) -join '|'
    $rx = [regex]::new("(?<![A-Za-z0-9_])($alt)(?![A-Za-z0-9_])", 'Compiled')
    $byName = @{}   # name -> list of 'file' (rust) strings
    $docByName = @{}
    foreach ($rf in $RustFiles) {
        $text = [IO.File]::ReadAllText($rf.Full)
        $seen = @{}
        foreach ($m in $rx.Matches($text)) {
            $n = $m.Groups[1].Value
            if ($seen.ContainsKey($n)) { continue }
            $seen[$n] = 1
            if (-not $byName.ContainsKey($n)) { $byName[$n] = New-Object System.Collections.Generic.List[string] }
            $byName[$n].Add($rf.Rel)
        }
    }
    $docRoots = @((Join-Path $Ctx.RustRoot 'docs'))
    foreach ($d in (Get-SourceFiles -Roots $docRoots -Filter '*.md' -ExcludePattern '\\crosswalk')) {
        $text = [IO.File]::ReadAllText($d.FullName)
        $seen = @{}
        foreach ($m in $rx.Matches($text)) {
            $n = $m.Groups[1].Value
            if ($seen.ContainsKey($n)) { continue }
            $seen[$n] = 1
            if (-not $docByName.ContainsKey($n)) { $docByName[$n] = New-Object System.Collections.Generic.List[string] }
            $docByName[$n].Add($d.Name)
        }
    }
    return [pscustomobject]@{ Rust = $byName; Docs = $docByName }
}

# ---- logs ---------------------------------------------------------------------------------------------------------

function ConvertTo-PackageName([string]$s) { return ($s -replace '_', '-') }

# Reads `cargo test` output: "Running ..." headers say which binary the following "test x ... ok" lines belong to.
function Read-CargoTestLog {
    param([string]$Path, [datetime]$When)
    $text = Read-AnyText $Path
    if ($text.IndexOf(' ... ', [StringComparison]::Ordinal) -lt 0) { return @() }
    # Windows PowerShell's file redirection can wrap a long executable path.
    # Join only the header and a path continuation ending in the executable.
    $text = $text -creplace '(?m)^([ \t]*Running [^\r\n]+\([^\r\n)]+)\r?\n([^\s()]+\.exe\))\r?$', '$1$2'
    $res = New-Object System.Collections.Generic.List[object]
    $pkg = ''; $target = ''; $doc = $false
    $lineRx = [regex]::new('^test (\S.*?) \.\.\. (ok|FAILED|ignored(?:, .*)?|bench.*)\s*$')
    $runRx = [regex]::new('^\s*Running\s+(unittests\s+)?(\S+)\s+\((.+)\)\s*$')
    foreach ($line in ($text -split "`r?`n")) {
        if ($line.Length -lt 6) { continue }
        if ($line[0] -eq 't' -and $line.StartsWith('test ')) {
            $m = $lineRx.Match($line)
            if ($m.Success -and $target) {
                $st = $m.Groups[2].Value
                $status = if ($st -eq 'ok') { 'pass' } elseif ($st -eq 'FAILED') { 'fail' } elseif ($st.StartsWith('ignored')) { 'ignored' } else { 'other' }
                $res.Add([pscustomobject]@{ Package = $pkg; Target = $target; Path = $m.Groups[1].Value; Status = $status; Log = $Path; When = $When })
            }
            continue
        }
        if ($line.Contains('Running ')) {
            # A wrapped or unsupported harness header cannot inherit the prior target.
            $target = ''
            $m = $runRx.Match($line)
            if ($m.Success) {
                $unit = $m.Groups[1].Success -and $m.Groups[1].Value.Length -gt 0
                $src = ($m.Groups[2].Value -replace '\\', '/')
                $exe = $m.Groups[3].Value
                $pkg = ''
                if ($exe -match '[\\/]build[\\/]([^\\/]+)[\\/]') { $pkg = ConvertTo-PackageName $Matches[1] }
                elseif ($exe -match 'deps[\\/]([A-Za-z0-9_]+)-[0-9a-f]{8,}') { $pkg = ConvertTo-PackageName $Matches[1] }
                if ($unit) {
                    if ($src -match '^src/lib\.rs$') { $target = 'lib' }
                    elseif ($src -match '^src/bin/([^/]+?)(?:\.rs|/main\.rs)$') { $target = "bin:$($Matches[1])" }
                    elseif ($src -match '^src/main\.rs$') { $target = "bin:$pkg" }
                    elseif ($src -match '^examples/([^/]+?)(?:\.rs|/main\.rs)$') { $target = "ex:$($Matches[1])" }
                    else { $target = "unit:$src" }
                }
                else {
                    if ($src -match '^tests/([^/]+?)(?:\.rs|/main\.rs)$') { $target = "it:$($Matches[1])" } else { $target = "it:$src" }
                }
                continue
            }
        }
        if ($line.Contains('Doc-tests')) { $target = ''; continue }
    }
    return $res
}

function Read-VerifySummary {
    param([string]$Path, [datetime]$When)
    $res = New-Object System.Collections.Generic.List[object]
    foreach ($line in [IO.File]::ReadAllLines($Path)) {
        if ($line -match '^(PASS|FAIL|SKIP|N/A)\s+(\S+)\s+([\d,\.]+m?s)\s*(.*)$') {
            $res.Add([pscustomobject]@{ Status = $Matches[1]; Step = $Matches[2]; Seconds = $Matches[3]; Detail = $Matches[4].Trim(); Log = $Path; When = $When })
        }
    }
    return $res
}

function Read-CheckReport {
    param([string]$Path, [datetime]$When)
    $res = New-Object System.Collections.Generic.List[object]
    try { $j = [IO.File]::ReadAllText($Path) | ConvertFrom-Json } catch { return $res }
    if (-not $j.PSObject.Properties['checks']) { return $res }
    foreach ($c in @($j.checks)) {
        $res.Add([pscustomobject]@{
            Platform = [string]$j.platform; Seed = [string]$j.seed; Id = [string]$c.id; Count = [int]$c.count; Passed = [int]$c.passed
            Failed = [int]$c.failed; Skipped = [int]$c.skipped; Seconds = [double]$c.seconds
            FirstFailure = $(if ($c.PSObject.Properties['failures'] -and @($c.failures).Count -gt 0) { [string]@($c.failures)[0] } else { '' })
            Log = $Path; When = $When
        })
    }
    return $res
}

# Compiler "never used" warnings: functions, methods, variants and fields that nothing reaches.
function Read-DeadCodeWarnings {
    param([string]$Path, [datetime]$When)
    $text = Read-AnyText $Path
    if ($text.IndexOf('never ', [StringComparison]::Ordinal) -lt 0) { return @() }
    $res = New-Object System.Collections.Generic.List[object]
    $lines = $text -split "`r?`n"
    for ($i = 0; $i -lt $lines.Count - 1; $i++) {
        $l = $lines[$i]
        if ($l -match '^\s*warning: (.+?) (?:is|are) never (used|constructed|read|called)\b') {
            $what = $Matches[1]; $how = $Matches[2]
            for ($k = $i + 1; $k -le [Math]::Min($i + 3, $lines.Count - 1); $k++) {
                if ($lines[$k] -match '^\s*-->\s+(.+?):(\d+):(\d+)') {
                    $res.Add([pscustomobject]@{ File = (ConvertTo-Slash $Matches[1]); Line = [int]$Matches[2]; What = $what; How = $how; Log = $Path; When = $When })
                    break
                }
            }
        }
        elseif ($l -match '^(\S+?):(\d+):(\d+): warning: (.+?) (?:is|are) never (used|constructed|read|called)\b') {
            $res.Add([pscustomobject]@{ File = (ConvertTo-Slash $Matches[1]); Line = [int]$Matches[2]; What = $Matches[4]; How = $Matches[5]; Log = $Path; When = $When })
        }
    }
    return $res
}

function Get-EvidenceFiles {
    param($Ctx, [string[]]$Roots)
    foreach ($r in $Roots) {
        if (-not (Test-Path -LiteralPath $r)) { continue }
        Get-ChildItem -LiteralPath $r -Recurse -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Extension -in '.log', '.txt', '.json', '.out' -and $_.Length -lt 96MB -and $_.FullName -notmatch '\\(debug|release|build|deps|incremental|fingerprint|\.fingerprint)\\' }
    }
}

# ---- words --------------------------------------------------------------------------------------------------------

function Get-RustWordCounts {
    param($RustFiles)
    $prod = New-Object 'System.Collections.Generic.Dictionary[string,int]'
    $test = New-Object 'System.Collections.Generic.Dictionary[string,int]'
    foreach ($rf in $RustFiles) {
        $isTestFile = ($rf.Rel -match '^(crates/[^/]+/)?tests/') -or ($rf.Rel -match '_tests?\.rs$')
        [Coverage2D.Scan]::Words([IO.File]::ReadAllText($rf.Full), $isTestFile, $prod, $test)
    }
    return [pscustomobject]@{ Prod = $prod; Test = $test }
}

# ---- 3D vocabulary ------------------------------------------------------------------------------------------------

# The words that make a file 3D: the fixed list of scope.psd1 plus the names of the types declared in the production
# folders that are 3D by path (Rendering/3D, Physics/3D, Foliage, Weather, ray queries, vendors, exploration gameplay),
# minus any name also declared in a folder that is in scope. A test file that names these types a few times is a 3D test
# whatever its folder.
function New-Scope3DRegex {
    param($Ctx)
    $dirs3d = @('Horizon/Rendering/3D', 'Horizon/Physics/3D', 'Horizon/Foliage', 'Horizon/Weather', 'Horizon/Graphics/RayQuery', 'Horizon/Graphics/Vendors', 'Horizon/Graphics/Temporal', 'Horizon/Engine/Gameplay', 'Horizon/Engine/Navigation', 'AutoVoxel', 'Horizon.Physics.Bepu')
    $in3d = @{}; $in2d = @{}
    foreach ($root in $Ctx.Scope.ProductRoots + @('AutoVoxel', 'Horizon.Physics.Bepu')) {
        $dir = Join-Path $Ctx.HorizonRoot $root
        foreach ($f in (Get-SourceFiles -Roots @($dir) -Filter '*.cs' -ExcludePattern '\\(obj|bin)\\')) {
            $rel = Get-RelativeSlash $Ctx.HorizonRoot $f.FullName
            $is3d = $false
            foreach ($d in $dirs3d) { if ($rel.StartsWith($d + '/')) { $is3d = $true; break } }
            $text = [IO.File]::ReadAllText($f.FullName)
            foreach ($t in [Coverage2D.Scan]::CSharpTypes($text)) {
                if ($is3d) { $in3d[$t.Name] = 1 } else { $in2d[$t.Name] = 1 }
            }
        }
    }
    # only names that say 3D by themselves: a common word (Program, Column, Instance) that one 3D file happens to declare says nothing
    $marker = [regex]::new($Ctx.Scope.Names3D)
    $names = @($in3d.Keys | Where-Object { $_.Length -ge 6 -and -not $in2d.ContainsKey($_) -and $marker.IsMatch($_) } | Sort-Object { - $_.Length })
    $alt = ($names | ForEach-Object { [regex]::Escape($_) }) -join '|'
    $rx = "(?:$($Ctx.Scope.Tokens3D))|\b(?:$alt)\b"
    return [pscustomobject]@{ Regex = [regex]::new($rx, 'Compiled'); TypeCount = $names.Count }
}

# ---- judgments ----------------------------------------------------------------------------------------------------

# docs/coverage/crosswalk/judgments.csv is written by people, never by the script. Columns:
#   Kind      scope (Key = class name or Area/Class, Verdict = 2d|3d|upscaler|platform-os|hex, Evidence = why)
#             feature (a production feature: Verdict, Priority, CsPaths, CsTests, RustProbe, Evidence)
function Read-Judgments {
    param([string]$Dir)
    $p = Join-Path $Dir 'judgments.csv'
    if (-not (Test-Path -LiteralPath $p)) { return @() }
    return @(Import-Csv -LiteralPath $p -Encoding UTF8)
}

# ---- manual mappings ----------------------------------------------------------------------------------------------

# docs/coverage/crosswalk/manual-mappings.csv is written by people, never by the script.
# It links a C# test method to an exact Rust test when names differ. No row creates confidence by itself unless
# it resolves to an existing Rust test and is marked active + confidence=explicit.
# Columns: kind,cs_file,cs_class,cs_method,rust_key,rust_file,rust_test,basis,strength,confidence,status,owner,evidence
function Read-ManualMappings {
    param([string]$Dir)
    $p = Join-Path $Dir 'manual-mappings.csv'
    if (-not (Test-Path -LiteralPath $p)) { return @() }
    $rows = @(Import-Csv -LiteralPath $p -Encoding UTF8)
    if ($rows.Count) {
        $columns = 'kind,cs_file,cs_class,cs_method,rust_key,rust_file,rust_test,basis,strength,confidence,status,owner,evidence'
        foreach ($name in $columns.Split(',')) {
            if ($rows[0].PSObject.Properties.Name -notcontains $name) { throw "Missing $name in $p" }
        }
    }
    return $rows
}

function Get-ManualMappingKey([string]$CsFile, [string]$Class, [string]$Method) {
    return ((ConvertTo-Slash $CsFile).ToLowerInvariant() + '|' + $Class + '|' + $Method)
}

function Resolve-MethodReviews($Rows, $Cs, $Rust, $ByKey, $ByFile) {
    $methods = @{}; $duplicates = @{}; $keys = @{}
    foreach ($t in $Cs) {
        $id = Get-ManualMappingKey $t.File $t.Class $t.Method
        if ($methods.ContainsKey($id)) { $duplicates[$id] = $true }
        $methods[$id] = $t
    }
    foreach ($r in $Rust) {
        if ($keys.ContainsKey($r.Key)) { $duplicates[$r.Key] = $true }
        $keys[$r.Key] = $true
    }
    $rank = @{ missing = 0; weak = 1; partial = 2; exact = 3 }
    $groups = @{}; $audit = New-Object System.Collections.Generic.List[object]
    $index = 0
    foreach ($m in $Rows) {
        $index++
        $id = Get-ManualMappingKey $m.cs_file $m.cs_class $m.cs_method
        $key = $m.rust_key.Trim(); $path = ConvertTo-Slash $m.rust_file
        $r = $null; $reason = ''; $resolution = ''
        if ($m.kind -ne 'method-map') { $reason = 'unknown-kind' }
        elseif ($m.status -ne 'active') { $reason = 'inactive' }
        elseif ($m.confidence -ne 'explicit') { $reason = 'not-explicit' }
        elseif ($m.basis -notin 'read','executed','read+executed' -or !$rank.ContainsKey($m.strength) -or !$m.owner.Trim() -or !$m.evidence.Trim()) { $reason = 'invalid-review' }
        elseif (!$methods.ContainsKey($id)) { $reason = 'missing-csharp-method' }
        elseif ($duplicates[$id]) { $reason = 'ambiguous-csharp-method' }
        elseif ($methods[$id].Scope -ne '2d') { $reason = 'out-of-scope' }
        elseif ($m.strength -eq 'missing') { $resolution = 'reviewed-gap' }
        elseif ($key -and $ByKey.ContainsKey($key)) {
            $r = $ByKey[$key]; $resolution = 'key'
            if ($r.Key -cne $key -or ($path -and $path -cne $r.File) -or ($m.rust_test -and $m.rust_test -cne $r.Path)) {
                $reason = 'conflicting-rust-identity'
            }
        } else {
            $parts = $key.Split('|')
            if ($parts.Count -eq 4 -and $parts[2] -ceq $path -and $parts[3] -ceq $m.rust_test) {
                $parts = @($parts[0], $parts[1], $parts[3])
            }
            $found = @()
            if ($path -and $m.rust_test -and $ByFile.ContainsKey($path)) {
                $found = @($ByFile[$path] | Where-Object { $_.File -ceq $path -and $_.Path -ceq $m.rust_test })
            }
            if ($found.Count -ne 1) { $reason = if ($found.Count) { 'ambiguous-rust-path' } else { 'missing-rust-key' } }
            else {
                $r = $found[0]; $resolution = 'file-and-path'
                if ($key -and ($parts.Count -ne 3 -or $parts[0] -cne $r.Package -or ($parts[1] -replace '^test:', 'it:') -cne $r.Target -or
                    $parts[2] -cnotin $path, "$($path)::$($r.Path)", $r.Path)) { $reason = 'conflicting-rust-key' }
            }
        }
        if ($r -and $duplicates[$r.Key]) { $reason = 'ambiguous-rust-key' }
        if ($reason) { $r = $null }
        $entry = [pscustomobject]@{
            Record = $index; CsFile = $m.cs_file; Class = $m.cs_class; Method = $m.cs_method
            RustKey = $key; RustFile = $path; RustTest = $m.rust_test; Resolution = $resolution
            ResolvedKey = $(if ($r) { $r.Key } else { '' }); Selected = $false; Reason = $reason
            Status = $m.status; Confidence = $m.confidence; Strength = $m.strength; Basis = $m.basis
            Owner = $m.owner; Evidence = $m.evidence
            Run = $(if ($r) { $r.Run.Status } else { '' }); RunLog = $(if ($r) { $r.Run.Log } else { '' })
            RunStale = $(if ($r) { $r.Run.Stale } else { '' })
        }
        $audit.Add($entry)
        if (!$reason) {
            if (!$groups.ContainsKey($id)) { $groups[$id] = New-Object System.Collections.Generic.List[object] }
            $groups[$id].Add([pscustomobject]@{ Review=$m; Rust=$r; Audit=$entry; Rank=$rank[$m.strength] })
        }
    }
    foreach ($group in $groups.Values) {
        # Conservative on conflict. Do not select by execution outcome.
        $winner = $group | Sort-Object Rank, @{Expression={$_.Audit.ResolvedKey}}, @{Expression={$_.Audit.Record}} | Select-Object -First 1
        $winner.Audit.Selected = $true
    }
    return @{ Groups=$groups; Audit=$audit }
}

# Frozen runs capture stdout separately. Join complete harnesses by the manifest's
# run order, and reject the entire input on any count, identity or result mismatch.
function Read-FrozenTestLog([string]$Path, [datetime]$When, [string]$Manifest) {
    $harnesses = @(Import-Csv -LiteralPath $Manifest -Encoding UTF8 -Delimiter ([char]9))
    $results = New-Object System.Collections.Generic.List[object]
    $i = 0; $active = $false
    foreach ($line in [IO.File]::ReadLines($Path)) {
        if ($line -match '^running (\d+) tests?$') {
            if ($active -or $i -ge $harnesses.Count) { throw "Unexpected harness $i in $Path" }
            $active = $true; $expected = [int]$Matches[1]; $h = $harnesses[$i]
            $seen = @{ pass=0; fail=0; ignored=0 }
            $src = ConvertTo-Slash $h.Target
            $target = switch -Regex ($src) {
                '^src/lib\.rs$' { 'lib'; break }
                '^tests/([^/]+?)(?:\.rs|/main\.rs)$' { "it:$($Matches[1])"; break }
                '^examples/([^/]+?)(?:\.rs|/main\.rs)$' { "ex:$($Matches[1])"; break }
                '^doctest$' { ''; break }
                default { throw "Unsupported frozen harness $src" }
            }
        } elseif ($active -and $line -match '^test (.+?) \.\.\. (ok|FAILED|ignored(?:, .*)?)$') {
            $name = $Matches[1]; $state = $Matches[2]
            $status = if ($state -eq 'ok') { 'pass' } elseif ($state -eq 'FAILED') { 'fail' } else { 'ignored' }
            $seen[$status]++
            if ($target) {
                $results.Add([pscustomobject]@{Package=$h.Package; Target=$target; Path=$name; Status=$status; Log=$Path; When=$When})
            }
        } elseif ($line -match '^test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;') {
            if (!$active -or $Matches[1] -ne $h.Status -or $Matches[2] -ne $h.Passed -or
                $Matches[3] -ne $h.Failed -or $Matches[4] -ne $h.Ignored -or $Matches[5] -ne $h.Measured -or
                $Matches[6] -ne $h.Filtered -or $seen.pass -ne [int]$h.Passed -or $seen.fail -ne [int]$h.Failed -or
                $seen.ignored -ne [int]$h.Ignored -or ($seen.pass+$seen.fail+$seen.ignored) -ne $expected) {
                throw "Inconsistent frozen harness $i in $Path"
            }
            $active = $false; $i++
        }
    }
    if ($active -or $i -ne $harnesses.Count) { throw "Incomplete frozen log $Path" }
    return $results.ToArray()
}
