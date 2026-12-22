<#
.SYNOPSIS
  Repeatable static + runtime verification for the Horizon Rust workspace (Windows PowerShell 5.1 and 7+).

.DESCRIPTION
  Runs scoped steps against horizon/rust. With no step switch the default is -Static, which
  only compiles: no tests, no GPU work, no samples, no benches, no browser, no server.

  Static mode (-Static, the default) steps, every one runs even if an earlier one failed:
    static-native-default cargo check --workspace --lib --tests --examples --keep-going (with -Check use --all-targets)
    static-native         cargo check --workspace --lib --tests --examples --all-features --keep-going
    gpu-inventory         audit all GPU names and write opt-in-inventory.csv (no test execution)
    static-root-minimal   cargo check -p horizon --no-default-features --lib --example web_canvas --keep-going
    static-wasm-libs      cargo check --workspace --lib --tests --all-features --keep-going --target wasm32-unknown-unknown
    static-wasm-example-* cargo check -p horizon --no-default-features --features <matrix row> --example <ex>
                          --target wasm32-unknown-unknown, for the browser examples
                          (web_canvas, hello_desktop_app, hello_game, plus the other web/examples.csv entries).
                          Other examples are listed as N/A (outside the default browser set); -WasmExamples all adds them.
    static-wgsl-build     builds tools/wgsl-check (Naga front end + validator, never wgpu or a GPU)
    static-wgsl-check     runs it over every WGSL source in the workspace

  Optional separate checks, kept for later phases (opt-in, or -All for everything):
    -Check    cargo check --workspace --all-targets (native, includes test targets, compile only)
    -Test     cargo test  --workspace (RUNS tests)
    -Gpu      Named native GPU tests only, using one adapter backend per run. Zero tests or skips fail.
    -Format   cargo fmt --all -- --check
    -Wasm     cargo check --target wasm32: workspace libs, then every examples/*.rs
    -Probe    build + RUN examples/surface_probe under -ProbeTimeoutSec (needs a window)

  Other options
    -KeepGoing         non-static steps: continue past a failed step (static always continues)
    -Package           restrict the cargo -p scope of the native steps (Format and wgsl ignore it)
    -Jobs              cargo -j (default 4)
    -Backends          GPU backends for -Gpu (default vulkan,dx12). A comma list is split, so it also works through
                       `powershell -File` (which passes 'vulkan,dx12' as one string)
    -GpuSuite          -Gpu: only these named suites (canvas, effects, device-readback, cells, material, adapter-paths, scale-reference, pipeline, particles, physics)
    -AllowUnverifiedBackend  -Gpu: do not fail a case that made no device line (default: it fails, because WGPU_BACKEND alone
                       does not prove which backend ran). Wrong backend, a CPU adapter, a crash or a timeout always fail.
                       Each device prints `HORIZON_GPU_DEVICE name=".." backend=B type=T` (horizon-graphics device.rs) while
                       HORIZON_GPU_TEST=1; the runner matches those lines to the case libtest started last
    -WasmExamples      example names for -Wasm and static wasm ('all' = every examples/*.rs)
    -StaticTimeoutSec  bound per static step (default 1800)
    -WgslStrict        wgsl-check --strict (dynamic/unreferenced warnings fail)
    -MaxDiag           unique errors listed per step in static-diagnostics.txt (default 200)
    -ProbeTimeoutSec   bound for the surface_probe run (default 60)
    -LogDir            where logs go (default <CARGO_TARGET_DIR>\verify when that is set, else target/verify)
    -Tail              error lines printed per failed step (default 12)

  Outcome: a step is PASS only if it ran and exited 0. A failed step is FAIL, a step that
  could not run (missing target, failed prerequisite) is SKIP with the reason. SKIP is never
  PASS. N/A (listed with the reason) is only for examples outside the browser set.
  Exit codes: 0 every step passed, 1 at least one FAIL, 3 no FAIL but at least one SKIP,
  2 setup/usage error.

  Environment is preserved: %CARGO_HOME%\bin and %USERPROFILE%\.cargo\bin are prepended to PATH
  only when missing. -Gpu scopes WGPU_BACKEND and HORIZON_GPU_TEST to adapter tests.
  Cargo checks, tests and builds use --locked. Changes to either lockfile during static checks are reported.

  Logs (UTF-8, no BOM) in <LogDir>: <step>.log (cargo --message-format short),
  static-diagnostics.txt (unique errors per owner and location), summary.txt.
#>
[CmdletBinding()]
param(
    [switch]$Static,
    [switch]$Check,
    [switch]$Test,
    [switch]$Gpu,
    [switch]$Format,
    [switch]$Wasm,
    [switch]$Probe,
    [switch]$All,
    [switch]$KeepGoing,
    [switch]$AllowUnverifiedBackend,
    [string[]]$GpuSuite = @(),
    [switch]$WgslStrict,
    [string[]]$Package = @(),
    [int]$Jobs = 4,
    [string[]]$Backends = @("vulkan", "dx12"),
    [string[]]$WasmExamples = @(),
    [int]$StaticTimeoutSec = 1800,
    [int]$MaxDiag = 200,
    [int]$ProbeTimeoutSec = 60,
    [string]$LogDir = "",
    [int]$Tail = 12,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Rest = @()
)

$ErrorActionPreference = "Stop"

# GNU-style aliases (--keep-going, --static, ...)
foreach ($r in $Rest) {
    switch -Regex ($r) {
        '^--?keep-?going$' { $KeepGoing = $true }
        '^--?all$' { $All = $true }
        '^--?static$' { $Static = $true }
        '^--?check$' { $Check = $true }
        '^--?test$' { $Test = $true }
        '^--?gpu$' { $Gpu = $true }
        '^--?(format|fmt)$' { $Format = $true }
        '^--?wasm$' { $Wasm = $true }
        '^--?probe$' { $Probe = $true }
        '^--?wgsl-?strict$' { $WgslStrict = $true }
        default { Write-Host "verify: unknown argument '$r'"; exit 2 }
    }
}

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    Write-Host "verify: this runner drives cargo through cmd.exe and is Windows only"
    exit 2
}

# `powershell -File ... -Backends vulkan,dx12` delivers one string 'vulkan,dx12'; split every list parameter the same way.
function Split-List { param([string[]]$Values) @($Values | ForEach-Object { "$_" -split '[,;\s]+' } | Where-Object { $_ }) }
$Backends = @(Split-List $Backends | ForEach-Object { $_.ToLowerInvariant() } | Select-Object -Unique)
$Package = @(Split-List $Package | Select-Object -Unique)
$WasmExamples = @(Split-List $WasmExamples | Select-Object -Unique)
$GpuSuite = @(Split-List $GpuSuite | Select-Object -Unique)

$rustRoot = (Resolve-Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) "..")).Path
if (-not $LogDir) {
    # Evidence follows the build output: a CARGO_TARGET_DIR on another drive keeps the logs there too.
    $LogDir = if ($env:CARGO_TARGET_DIR) { Join-Path $env:CARGO_TARGET_DIR "verify" } else { Join-Path $rustRoot "target\verify" }
}
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$LogDir = (Resolve-Path $LogDir).Path
$utf8 = New-Object System.Text.UTF8Encoding($false)

if ($All) { $Static = $Check = $Test = $Gpu = $Format = $Wasm = $Probe = $true }
if (-not ($Static -or $Check -or $Test -or $Gpu -or $Format -or $Wasm -or $Probe)) { $Static = $true }
if ($Jobs -lt 1) { Write-Host "verify: -Jobs must be >= 1"; exit 2 }
foreach ($b in $Backends) {
    if ($Gpu -and $b -notin @("vulkan", "dx12")) { Write-Host "verify: bad backend '$b'"; exit 2 }
}
foreach ($ex in $WasmExamples) {
    if ($ex -ne 'all' -and $ex -notmatch '^[A-Za-z0-9_-]+$') { Write-Host "verify: bad example name '$ex'"; exit 2 }
}

$savedPath = $env:PATH
$savedBackend = $env:WGPU_BACKEND
$savedGpuTest = $env:HORIZON_GPU_TEST
$homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { [Environment]::GetFolderPath('UserProfile') }
$cargoBins = @()
if ($env:CARGO_HOME) { $cargoBins += (Join-Path $env:CARGO_HOME "bin") }
if ($homeDir) { $cargoBins += (Join-Path $homeDir ".cargo\bin") }
$cargoBin = $cargoBins | Select-Object -Last 1
$pathEntries = @($env:PATH -split ';' | Where-Object { $_ } | ForEach-Object { $_.TrimEnd('\') })
foreach ($bin in ($cargoBins | Select-Object -Unique)) {
    if ((Test-Path -LiteralPath $bin) -and ($pathEntries -notcontains $bin.TrimEnd('\'))) {
        $env:PATH = "$bin;$env:PATH"
    }
}

$results = New-Object System.Collections.Generic.List[object]
$script:diags = New-Object System.Collections.Generic.List[object]
$script:stop = $false

function Get-Cargo {
    $c = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $c) { return $null }
    return $c.Source
}

# Runs `<exe> <args>` through cmd so stdout+stderr land in one log with no
# PowerShell NativeCommandError wrapping. Kills the process tree on timeout.
function Invoke-Logged {
    param([string]$Exe, [string[]]$ArgList, [string]$Log, [int]$TimeoutSec = 0, [string]$WorkDir = $rustRoot)
    $quoted = ($ArgList | ForEach-Object { if ($_ -match '[\s"&|<>^]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $cmdline = "/d /s /c `"`"$Exe`" $quoted > `"$Log`" 2>&1`""
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $env:ComSpec -ArgumentList $cmdline -WorkingDirectory $WorkDir -NoNewWindow -PassThru
    $null = $p.Handle   # keeps the handle so ExitCode is readable on Windows PowerShell 5.1
    $timedOut = $false
    if ($TimeoutSec -gt 0) {
        if (-not $p.WaitForExit($TimeoutSec * 1000)) {
            $timedOut = $true
            & taskkill.exe /PID $p.Id /T /F *> $null
            $p.WaitForExit(5000) | Out-Null
        }
    } else {
        $p.WaitForExit()
    }
    $sw.Stop()
    $code = if ($timedOut) { 124 } elseif ($null -eq $p.ExitCode) { -1 } else { $p.ExitCode }
    return [pscustomobject]@{ Code = $code; TimedOut = $timedOut; Seconds = [math]::Round($sw.Elapsed.TotalSeconds, 1) }
}

function Read-LogLines {
    param([string]$Log)
    if (-not (Test-Path -LiteralPath $Log)) { return @() }
    return [System.IO.File]::ReadAllLines($Log, $utf8)
}

# Distils a log to concise evidence: compiler errors with paths, failed tests,
# panics, fmt diffs, wasm/backend and wgsl-check errors. Falls back to the last lines.
function Get-Evidence {
    param([string]$Log, [int]$Max)
    $lines = Read-LogLines $Log
    $out = New-Object System.Collections.Generic.List[string]
    $seen = @{}
    foreach ($l in $lines) {
        $t = $l.Trim()
        $keep = $false
        if ($t -match '^[A-Za-z]:?[^:]*\.(rs|toml|wgsl):\d+:\d+: error') { $keep = $true }        # --message-format short
        elseif ($t -match '^error(\[E\d+\])?: ') { $keep = $true }
        elseif ($t -match '^--> ') { $keep = $true }
        elseif ($t -match '^test .+ FAILED$') { $keep = $true }
        elseif ($t -match 'panicked at') { $keep = $true }
        elseif ($t -match '^Diff in ') { $keep = $true }
        elseif ($t -match '^FAIL\s') { $keep = $true }                                            # wgsl-check
        elseif ($t -match 'Adapter|adapter|No suitable|NotFound|RequestAdapter') { $keep = $true }
        if ($keep -and -not $seen.ContainsKey($t)) {
            $seen[$t] = $true
            $out.Add($t)
        }
    }
    if ($out.Count -eq 0) { $lines | Select-Object -Last $Max | ForEach-Object { $out.Add($_.Trim()) } }
    if ($out.Count -gt $Max) {
        $extra = $out.Count - $Max
        $out = New-Object System.Collections.Generic.List[string] (, @($out | Select-Object -First $Max) + @("... +$extra more in log"))
    }
    return $out
}

function Get-Counts {
    param([string]$Log)
    $text = (Read-LogLines $Log) -join "`n"
    if (-not $text) { return "" }
    $parts = @()
    $errs = [regex]::Matches($text, '(?m)^(?:.*?:\d+:\d+: )?error(?:\[E\d+\])?: (?!could not compile|aborting|build failed|test failed)').Count
    if ($errs) { $parts += "$errs error(s)" }
    $warn = [regex]::Matches($text, '(?m)^(?:.*?:\d+:\d+: )?warning(?:\[\w+\])?: (?!`)').Count
    if ($warn) { $parts += "$warn warning(s)" }
    $crates = [regex]::Matches($text, 'could not compile `([^`]+)`') | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
    if ($crates) { $parts += "failed crates: " + ($crates -join ', ') }
    $shaderFails = [regex]::Matches($text, '(?m)^FAIL\s').Count
    if ($shaderFails) { $parts += "$shaderFails shader failure(s)" }
    $passed = 0; $failed = 0; $ignored = 0
    foreach ($m in [regex]::Matches($text, 'test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored')) {
        $passed += [int]$m.Groups[1].Value; $failed += [int]$m.Groups[2].Value; $ignored += [int]$m.Groups[3].Value
    }
    if ($passed -or $failed -or $ignored) { $parts += "tests: $passed passed, $failed failed, $ignored ignored" }
    return ($parts -join '; ')
}

# Maps a diagnostic path to an owner: crates/<name>, crates/<name> [examples], examples/<name>,
# horizon [src], horizon [tests], tools/<name>, or external (outside the workspace).
function Get-Owner {
    param([string]$Path)
    $n = $Path -replace '\\', '/'
    $root = ($rustRoot -replace '\\', '/').TrimEnd('/') + '/'
    if ($n.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { $n = $n.Substring($root.Length) }
    elseif ($n -match '^([A-Za-z]:)?/') { return [pscustomobject]@{ Owner = "external"; Rel = $n } }
    $s = $n.Split('/')
    $owner = $s[0]
    if ($s[0] -eq 'crates' -and $s.Count -ge 2) {
        $owner = "crates/$($s[1])"
        if ($s.Count -gt 3 -and @('examples', 'tests', 'benches') -contains $s[2]) { $owner += " [$($s[2])]" }
    } elseif ($s[0] -eq 'examples' -and $s.Count -ge 2) {
        $owner = "examples/" + ($s[1] -replace '\.rs$', '')
    } elseif ($s[0] -eq 'src') { $owner = "horizon [src]" }
    elseif ($s[0] -eq 'tests') { $owner = "horizon [tests]" }
    elseif ($s[0] -eq 'tools' -and $s.Count -ge 2) { $owner = "tools/$($s[1])" }
    return [pscustomobject]@{ Owner = $owner; Rel = $n }
}

# Parses a `--message-format short` log into unique diagnostics for one step.
function Add-Diagnostics {
    param([string]$Step, [string]$Log)
    $rx = '^(?<path>.+?):(?<line>\d+):(?<col>\d+): (?<sev>error|warning)(?:\[(?<code>[A-Za-z0-9_]+)\])?: (?<msg>.*)$'
    $seen = @{}
    foreach ($l in (Read-LogLines $Log)) {
        $t = $l.Trim()
        $m = [regex]::Match($t, $rx)
        if ($m.Success) {
            $o = Get-Owner $m.Groups['path'].Value
            $key = "$($m.Groups['sev'].Value)|$($o.Rel)|$($m.Groups['line'].Value)|$($m.Groups['col'].Value)|$($m.Groups['msg'].Value)"
            if ($seen.ContainsKey($key)) { continue }
            $seen[$key] = $true
            $script:diags.Add([pscustomobject]@{ Step = $Step; Sev = $m.Groups['sev'].Value; Code = $m.Groups['code'].Value
                Owner = $o.Owner; Rel = $o.Rel; Line = [int]$m.Groups['line'].Value; Col = [int]$m.Groups['col'].Value; Msg = $m.Groups['msg'].Value })
            continue
        }
        $u = [regex]::Match($t, '^error(?:\[(?<code>[A-Za-z0-9_]+)\])?: (?<msg>.*)$')
        if ($u.Success -and $u.Groups['msg'].Value -notmatch '^(could not compile|aborting due|build failed|test failed)') {
            $key = "error|unlocated|$($u.Groups['msg'].Value)"
            if ($seen.ContainsKey($key)) { continue }
            $seen[$key] = $true
            $script:diags.Add([pscustomobject]@{ Step = $Step; Sev = 'error'; Code = $u.Groups['code'].Value
                Owner = '(unlocated)'; Rel = ''; Line = 0; Col = 0; Msg = $u.Groups['msg'].Value })
        }
    }
}

function Add-Result {
    param([string]$Name, [string]$Status, [double]$Seconds, [string]$Info, [string]$Log = "")
    $results.Add([pscustomobject]@{ Name = $Name; Status = $Status; Seconds = $Seconds; Info = $Info; Log = $Log })
    if ($Status -ne "PASS") { Write-Host ("[{0}] {1} - {2}" -f $Status, $Name, $Info) }
}

# -Continue: a failure does not stop later steps (static mode). -Diag: parse compiler diagnostics.
function Invoke-Step {
    param([string]$Name, [string]$Exe, [string[]]$ArgList, [int]$TimeoutSec = 0, [scriptblock]$Judge = $null,
          [string]$WorkDir = $rustRoot, [switch]$Continue, [switch]$Diag)
    if ($script:stop -and -not $Continue) {
        $results.Add([pscustomobject]@{ Name = $Name; Status = "SKIP"; Seconds = 0; Info = "earlier failure"; Log = "" })
        return
    }
    $log = Join-Path $LogDir (($Name -replace '[^A-Za-z0-9._-]', '_') + ".log")
    Write-Host ("[ .. ] {0}" -f $Name)
    $r = Invoke-Logged -Exe $Exe -ArgList $ArgList -Log $log -TimeoutSec $TimeoutSec -WorkDir $WorkDir
    $ok = ($r.Code -eq 0)
    $script:judgeNote = $null
    if ($Judge) { $ok = [bool](& $Judge $r $log) }
    $note = $script:judgeNote
    if ($Diag) { Add-Diagnostics -Step $Name -Log $log }
    $info = Get-Counts $log
    if ($r.TimedOut) { $info = "timed out after ${TimeoutSec}s" + $(if ($info) { "; $info" } else { "" }) }
    elseif (-not $ok) {
        $hex = [BitConverter]::ToUInt32([BitConverter]::GetBytes([int]$r.Code), 0)
        $info = ("exit {0} (0x{1:x8})" -f $r.Code, $hex) + $(if ($info) { "; $info" } else { "" })
    }
    if ($note) { $info = $(if ($info) { "$info; " } else { "" }) + $note }
    $status = if ($ok) { "PASS" } else { "FAIL" }
    $results.Add([pscustomobject]@{ Name = $Name; Status = $status; Seconds = $r.Seconds; Info = $info; Log = $log })
    Write-Host ("[{0}] {1} ({2}s){3}" -f $status, $Name, $r.Seconds, $(if ($info) { " - $info" } else { "" }))
    if (-not $ok) {
        foreach ($e in (Get-Evidence -Log $log -Max $Tail)) { Write-Host "       $e" }
        Write-Host "       log: $log"
        if (-not $KeepGoing -and -not $Continue) { $script:stop = $true }
    }
}

# The GPU opt-ins the sources declare against the allowlist, both ways and workspace wide, whatever -Package or
# -GpuSuite select to run. A declaration is an `#[ignore = "<reason>"]` whose reason says GPU or WebGPU (or names
# HORIZON_GPU_TEST; a debug adapter is not one) in front of a fn, in src, tests, examples or benches of the root package and of every crate.
# Never passes discovered names to cargo: a new opt-in must be reviewed before it becomes part of -Gpu.
# Problems: declared but not listed (a new test), listed but not declared (removed or renamed), the same leaf name declared
# twice in one package (the allowlist could not tell them apart), listed twice.
function Test-GpuInventory {
    param([object[]]$Suites)
    $listed = @{}
    $rows = New-Object System.Collections.Generic.List[object]
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($suite in $Suites) {
        foreach ($case in $suite.Cases) {
            $key = "$($suite.Package)/$($case.Split(':')[-1])"
            if ($listed.ContainsKey($key)) { $problems.Add("listed twice: $key") }
            $listed[$key] = [pscustomobject]@{ Suite = $suite.Name; Case = $case; Target = ($suite.Target -join " ") }
        }
    }
    $declaration = '(?ms)^[ \t]*#\[ignore\s*=\s*"(?<why>[^"\r\n]*)"\]\s*(?:#\[[^\r\n]+\]\s*)*(?:pub(?:\([^)]*\))?\s+)?fn\s+(?<leaf>\w+)\s*\('
    $roots = @([pscustomobject]@{ Pkg = 'horizon'; Dir = $rustRoot })
    $cratesDir = Join-Path $rustRoot "crates"
    if (Test-Path -LiteralPath $cratesDir) {
        foreach ($d in (Get-ChildItem -LiteralPath $cratesDir -Directory)) { $roots += [pscustomobject]@{ Pkg = $d.Name; Dir = $d.FullName } }
    }
    $declared = @{}
    foreach ($r in $roots) {
        foreach ($sub in @('src', 'tests', 'examples', 'benches')) {
            $folder = Join-Path $r.Dir $sub
            if (-not (Test-Path -LiteralPath $folder -PathType Container)) { continue }
            foreach ($file in (Get-ChildItem -LiteralPath $folder -File -Recurse -Filter '*.rs')) {
                $source = [IO.File]::ReadAllText($file.FullName)
                $hits = [regex]::Matches($source, $declaration)
                if ($hits.Count -ne [regex]::Matches($source, '(?m)^[ \t]*#\[ignore\b').Count) {
                    $problems.Add("unparsed ignored declaration in $($file.FullName)")
                }
                foreach ($hit in $hits) {
                    $reason = $hit.Groups['why'].Value
                    $leaf = $hit.Groups['leaf'].Value
                    $key = "$($r.Pkg)/$leaf"
                    $isGpu = $reason -match '(?i)\b(web)?gpu\b|HORIZON_GPU_TEST'
                    $entry = if ($isGpu) { $listed[$key] } else { $null }
                    $rows.Add([pscustomobject]@{
                        Package = $r.Pkg; File = $file.FullName.Substring($rustRoot.Length + 1)
                        Leaf = $leaf; Reason = $reason; Gpu = $isGpu
                        Suite = $(if ($entry) { $entry.Suite })
                        Target = $(if ($entry) { $entry.Target })
                        Case = $(if ($entry) { $entry.Case })
                    })
                    if (-not $isGpu) { continue }
                    if (-not $declared.ContainsKey($key)) { $declared[$key] = New-Object System.Collections.Generic.List[string] }
                    $declared[$key].Add($file.FullName.Substring($rustRoot.Length + 1))
                }
            }
        }
    }
    foreach ($key in ($declared.Keys | Sort-Object)) {
        if ($declared[$key].Count -gt 1) { $problems.Add("declared more than once, the allowlist cannot tell them apart: $key in " + ($declared[$key] -join ", ")) }
        if (-not $listed.ContainsKey($key)) { $problems.Add("not in the allowlist: $key in $($declared[$key][0])") }
    }
    foreach ($key in ($listed.Keys | Sort-Object)) {
        if (-not $declared.ContainsKey($key)) { $problems.Add("listed but no longer declared: $key") }
    }
    $rows | Sort-Object Package, File, Leaf | Export-Csv -LiteralPath (Join-Path $LogDir "opt-in-inventory.csv") -NoTypeInformation -Encoding UTF8
    return [pscustomobject]@{ Ignored = $rows.Count; Declared = $declared.Count; Listed = $listed.Count; Problems = @($problems) }
}

# Judges one -Gpu step. Fail closed: a nonzero exit (a crash such as 0xc0000005 included), a timeout, a skip text, a
# case of the allowlist that never started, a count that is not exactly the allowlist, or an adapter line that names
# another backend or a software adapter all fail. Nothing is retried here.
function Test-GpuLog {
    param($Result, [string]$Log, $Ctx)
    $why = New-Object System.Collections.Generic.List[string]
    if ($Result.TimedOut) { $why.Add("timed out") }
    elseif ($Result.Code -ne 0) { $why.Add("process exit $($Result.Code)") }
    $text = if (Test-Path -LiteralPath $Log) { [IO.File]::ReadAllText($Log) } else { "" }
    # --nocapture exposes early returns even when libtest reports ok.
    if ($text -match '(?i)\b(skip|skipping|skipped|no adapter|adapter unavailable)\b') { $why.Add("skip or missing adapter text in the log") }
    $n = $Ctx.Cases.Count
    $missing = @($Ctx.Cases | Where-Object { $text -notmatch ("(?m)^test " + [regex]::Escape($_) + " \.\.\. ") })
    if ($missing.Count) { $why.Add("never started: " + (($missing | ForEach-Object { $_.Split(':')[-1] }) -join ", ")) }
    if ($text -notmatch "(?m)^test result: ok\. $n passed; 0 failed; 0 ignored;") { $why.Add("no 'test result: ok. $n passed; 0 failed; 0 ignored'") }
    # Adapter identity, per case. GraphicsDevice prints `HORIZON_GPU_DEVICE name="..." backend=B type=T` for every device
    # it makes while HORIZON_GPU_TEST=1 (crates/horizon-graphics/src/device.rs, the only place an adapter is requested).
    # Only that tag counts: helper messages such as `adapter: ...` are not read. With --test-threads=1 and --nocapture libtest
    # starts a case with `test <name> ... ` before its output, so every tag line belongs to the case started last.
    $devices = @{}
    $orphans = 0
    $current = $null
    foreach ($line in ($text -split "`r?`n")) {
        $start = [regex]::Match($line, '^test (?<n>\S+) \.\.\. ')
        if ($start.Success) {
            $current = $start.Groups['n'].Value
            if (-not $devices.ContainsKey($current)) { $devices[$current] = New-Object System.Collections.Generic.List[object] }
        }
        foreach ($m in [regex]::Matches($line, 'HORIZON_GPU_DEVICE name="(?<n>.*?)" backend=(?<b>\w+) type=(?<t>\w+)')) {
            $rec = [pscustomobject]@{ Name = $m.Groups['n'].Value; Backend = $m.Groups['b'].Value; Type = $m.Groups['t'].Value }
            if ($null -eq $current) { $orphans++ } else { $devices[$current].Add($rec) }
        }
    }
    if ($orphans) { $why.Add("$orphans device line(s) before any test started") }
    $noDevice = @($Ctx.Cases | Where-Object { -not $devices.ContainsKey($_) -or $devices[$_].Count -eq 0 })
    if ($noDevice.Count -and -not $script:AllowUnverified) {
        $why.Add("no device line for " + (($noDevice | ForEach-Object { $_.Split(':')[-1] }) -join ", ") + " (-AllowUnverifiedBackend accepts this)")
    }
    $seen = New-Object System.Collections.Generic.List[string]
    foreach ($case in $Ctx.Cases) {
        if (-not $devices.ContainsKey($case)) { continue }
        foreach ($d in $devices[$case]) {
            $short = $case.Split(':')[-1]
            if ($d.Backend -ne $Ctx.Backend) { $why.Add("$short ran on $($d.Backend), not $($Ctx.Backend) ($($d.Name))") }
            if ($d.Type -notin @("DiscreteGpu", "IntegratedGpu")) { $why.Add("$short ran on a $($d.Type) adapter ($($d.Name)), not hardware") }
            $label = "$($d.Name) on $($d.Backend)"
            if (-not $seen.Contains($label)) { $seen.Add($label) }
        }
    }
    $total = 0; foreach ($k in $devices.Keys) { $total += $devices[$k].Count }
    $script:judgeNote = if ($why.Count) { ($why -join "; ") } elseif ($seen.Count) { "$total device(s) over $($Ctx.Cases.Count) cases: " + ($seen -join ", ") } else { "no device line (accepted)" }
    return ($why.Count -eq 0)
}

function Get-FileHashOrEmpty {
    param([string]$Path)
    if (Test-Path -LiteralPath $Path) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash }
    return ""
}

function Test-WasmTarget {
    $rustc = Get-Command rustc -ErrorAction SilentlyContinue
    if (-not $rustc) { return $null }
    $sysroot = (& $rustc.Source --print sysroot 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $sysroot) { return $null }
    return (Test-Path -LiteralPath (Join-Path ($sysroot | Select-Object -First 1).Trim() "lib\rustlib\wasm32-unknown-unknown"))
}

function Get-BrowserExamples {
    $all = @(Get-ChildItem -LiteralPath (Join-Path $rustRoot "examples") -Filter *.rs -File | ForEach-Object { $_.BaseName } | Sort-Object)
    if ($WasmExamples -contains 'all') { return [pscustomobject]@{ Run = $all; NotApplicable = @() } }
    $wanted = if ($WasmExamples.Count) { @($WasmExamples) } else { @((Import-Csv (Join-Path $rustRoot "web/examples.csv")).example) }
    return [pscustomobject]@{ Run = $wanted; NotApplicable = @($all | Where-Object { $wanted -notcontains $_ }) }
}

function Write-StaticDiagnostics {
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.AppendLine("Horizon static verification diagnostics, $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))")
    [void]$sb.AppendLine("root: $rustRoot")
    $steps = @($results | Where-Object { $_.Name -like 'static-*' })
    foreach ($s in $steps) {
        $d = @($script:diags | Where-Object { $_.Step -eq $s.Name })
        $errs = @($d | Where-Object { $_.Sev -eq 'error' })
        $warns = @($d | Where-Object { $_.Sev -eq 'warning' })
        [void]$sb.AppendLine("")
        [void]$sb.AppendLine("== $($s.Name): $($s.Status), $($errs.Count) unique error(s), $($warns.Count) unique warning(s)  $($s.Info)")
        if ($d.Count -eq 0) { continue }
        [void]$sb.AppendLine(("   {0,-44} {1,6} {2,8}" -f "owner", "errors", "warnings"))
        foreach ($g in ($d | Group-Object Owner | Sort-Object { -@($_.Group | Where-Object { $_.Sev -eq 'error' }).Count }, Name)) {
            $ge = @($g.Group | Where-Object { $_.Sev -eq 'error' }).Count
            $gw = @($g.Group | Where-Object { $_.Sev -eq 'warning' }).Count
            [void]$sb.AppendLine(("   {0,-44} {1,6} {2,8}" -f $g.Name, $ge, $gw))
        }
        if ($errs.Count) {
            [void]$sb.AppendLine("   errors:")
            foreach ($e in ($errs | Sort-Object Owner, Rel, Line, Col | Select-Object -First $MaxDiag)) {
                $loc = if ($e.Rel) { "$($e.Rel):$($e.Line):$($e.Col)" } else { "(no location)" }
                $code = if ($e.Code) { "[$($e.Code)] " } else { "" }
                [void]$sb.AppendLine("   $loc $code$($e.Msg)")
            }
            if ($errs.Count -gt $MaxDiag) { [void]$sb.AppendLine("   ... +$($errs.Count - $MaxDiag) more in $($s.Log)") }
        }
    }
    $path = Join-Path $LogDir "static-diagnostics.txt"
    [System.IO.File]::WriteAllText($path, $sb.ToString(), $utf8)
    return $path
}

$lockBefore = ""
$wgslLockBefore = ""
try {
    $cargo = Get-Cargo
    if (-not $cargo) { Write-Host "verify: cargo not found on PATH or in $cargoBin"; exit 2 }
    Set-Location $rustRoot

    $pkgArgs = @()
    foreach ($p in $Package) { $pkgArgs += @("-p", $p) }
    $scope = if ($pkgArgs.Count) { $pkgArgs } else { @("--workspace") }
    $common = @("--locked", "--color", "never", "-j", "$Jobs")
    $kg = if ($KeepGoing) { @("--keep-going") } else { @() }
    $nff = if ($KeepGoing) { @("--no-fail-fast") } else { @() }
    $short = @("--message-format", "short")

    Write-Host "verify: $rustRoot (jobs=$Jobs, static=$Static, keep-going=$KeepGoing)"
    Write-Host ("verify: logs {0}; cargo target {1}" -f $LogDir, $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "(default, under $rustRoot\target)" }))
    Write-Host "verify: $(& $cargo --version)"

    if ($Format) {
        Invoke-Step "format" $cargo (@("fmt", "--all", "--", "--check"))
    }

    if ($Static) {
        $lockBefore = Get-FileHashOrEmpty (Join-Path $rustRoot "Cargo.lock")
        $wgslLockBefore = Get-FileHashOrEmpty (Join-Path $rustRoot "tools\wgsl-check\Cargo.lock")
        $st = @{ Continue = $true; Diag = $true; TimeoutSec = $StaticTimeoutSec }

        $nativeTargets = @("--lib", "--tests", "--examples")
        $defaultTargets = if ($Check) { @("--all-targets") } else { $nativeTargets }
        Invoke-Step "static-native-default" $cargo (@("check") + $scope + $defaultTargets + @("--keep-going") + $short + $common) @st
        Invoke-Step "static-native" $cargo (@("check") + $scope + $nativeTargets + @("--all-features", "--keep-going") + $short + $common) @st
        Invoke-Step "static-root-minimal" $cargo (@("check", "-p", "horizon", "--no-default-features", "--lib", "--example", "web_canvas", "--keep-going") + $short + $common) @st

        $wasmOk = Test-WasmTarget
        $browser = Get-BrowserExamples
        if ($wasmOk -ne $true) {
            $why = if ($null -eq $wasmOk) { "could not locate the rust sysroot (rustc missing)" } else { "target wasm32-unknown-unknown not installed (rustup target add wasm32-unknown-unknown)" }
            Add-Result "static-wasm-libs" "SKIP" 0 $why
            foreach ($ex in $browser.Run) { Add-Result "static-wasm-example-$ex" "SKIP" 0 $why }
        } else {
            Invoke-Step "static-wasm-libs" $cargo (@("check") + $scope + @("--lib", "--tests", "--all-features", "--target", "wasm32-unknown-unknown", "--keep-going") + $short + $common) @st
            foreach ($ex in $browser.Run) {
                $src = Join-Path $rustRoot "examples\$ex.rs"
                if (-not (Test-Path -LiteralPath $src)) { Add-Result "static-wasm-example-$ex" "FAIL" 0 "examples\$ex.rs not found"; continue }
                $feat = @()
                $entry = Import-Csv (Join-Path $rustRoot "web/examples.csv") | Where-Object { $_.example -eq $ex }
                if ($entry) { $feat = @("--features", $entry.features.Replace('+', ',')) }
                else { $feat = @("--features", "gameplay,assets,tools,audio,editor,effects") }
                Invoke-Step "static-wasm-example-$ex" $cargo (@("check", "-p", "horizon", "--no-default-features") + $feat + @("--example", $ex, "--target", "wasm32-unknown-unknown") + $short + $common) @st
            }
        }
        foreach ($ex in $browser.NotApplicable) {
            $results.Add([pscustomobject]@{ Name = "static-wasm-example-$ex"; Status = "N/A"; Seconds = 0; Info = "outside the default browser set (-WasmExamples all)"; Log = "" })
        }

        # Shader syntax/types: tools/wgsl-check is its own workspace with its own target dir (.cargo/config.toml).
        $wgslDir = Join-Path $rustRoot "tools\wgsl-check"
        Invoke-Step "static-wgsl-build" $cargo (@("build", "--release", "--locked") + $short + @("--color", "never", "-j", "$Jobs")) @st -WorkDir $wgslDir
        $built = $results | Where-Object { $_.Name -eq "static-wgsl-build" } | Select-Object -Last 1
        if ($built -and $built.Status -eq "PASS") {
            $tdir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $rustRoot "target\wgsl-check" }
            $exe = Join-Path $tdir "release\wgsl-check.exe"
            if (-not (Test-Path -LiteralPath $exe)) {
                Add-Result "static-wgsl-check" "FAIL" 0 "built tool not found at $exe"
            } else {
                $wargs = @($rustRoot) + $(if ($WgslStrict) { @("--strict") } else { @() })
                Invoke-Step "static-wgsl-check" $exe $wargs -Continue -TimeoutSec $StaticTimeoutSec
            }
        } else {
            Add-Result "static-wgsl-check" "SKIP" 0 "static-wgsl-build did not pass"
        }

        $lockAfter = Get-FileHashOrEmpty (Join-Path $rustRoot "Cargo.lock")
        $wgslLockAfter = Get-FileHashOrEmpty (Join-Path $rustRoot "tools\wgsl-check\Cargo.lock")
        if ($lockBefore -ne $lockAfter) { Write-Host "verify: NOTE Cargo.lock changed during the run (cargo resolved new dependencies)" }
        if ($wgslLockBefore -ne $wgslLockAfter) { Write-Host "verify: NOTE tools/wgsl-check/Cargo.lock changed during the run" }
    }

    if ($Check -and -not $Static) {
        Invoke-Step "check-native" $cargo (@("check") + $scope + @("--all-targets") + $short + $common + $kg)
    }
    if ($Test) {
        Invoke-Step "test-native" $cargo (@("test") + $scope + $short + $common + $nff)
    }
    if ($Static -or $Gpu) {
        # Name each case, even inside dedicated adapter targets. Another ignored
        # test added alongside one of these must never opt itself into this run.
        $suites = @(
            @{ Name = "canvas"; Package = "horizon-graphics"; Target = @("--test", "gpu"); Cases = @(
                    "canvas_pixels_and_resource_lifetime"
                    "vertical_fade_pixels_cover_retained_quads_and_meshes"
                    "deferred_receiver_and_specular_follow_visible_coverage"
            ) }
            @{ Name = "effects"; Package = "horizon-graphics"; Target = @("--test", "effects_reference"); Cases = @(
                    "blur_matches_gaussian_blur_semantics"
                    "bloom_glows_round_bright_pixels_only"
                    "crt_keeps_a_flat_picture_as_bright_as_it_was"
                    "scaler_modes_scale_as_the_c_sharp_upscalers_do"
                    "chain_skips_inactive_effects_and_frees_stale_targets"
                    "a_pane_over_a_pane_sees_the_pane_behind_it"
                    "region_blur_matches_the_full_blur_inside_the_region_and_leaves_the_rest_sharp"
                    "minimum_rounds_keep_the_reach_and_the_light"
                    "bloom_levels_follow_the_mapping_end_to_end"
                    "glass_blur_reuse_follows_the_callers_version_and_never_a_stale_picture"
                    "one_submission_effects_keep_distinct_uniforms_per_pass"
            ) }
            @{ Name = "device-readback"; Package = "horizon-graphics"; Target = @("--lib"); Cases = @(
                    "device::tests::gpu::gpu_device_formats_and_readback"
            ) }
            @{ Name = "cells"; Package = "horizon-lighting"; Target = @("--test", "light_cells_reference"); Cases = @(
                    "pixel_size_zero_is_the_per_fragment_path_the_cpu_reference_describes"
                    "light_cells_light_the_same_as_the_per_fragment_quantised_path"
                    "every_pixel_of_a_cell_is_lit_alike_and_the_grid_stays_on_the_world"
                    "cells_survive_resizing_and_are_rebuilt_to_the_same_picture"
                    "ao_is_what_the_c_sharp_pair_says_for_walls_sprites_and_their_receivers"
                    "cells_fall_back_to_the_same_look_when_the_grid_is_too_big_and_say_so"
                    "normals_of_the_surface_are_read_at_the_cell"
            ) }
            @{ Name = "material"; Package = "horizon-lighting"; Target = @("--test", "material_reference"); Cases = @(
                    "no_material_renders_as_render_with_surface_did"
                    "a_material_that_is_not_shiny_changes_nothing"
                    "shiny_pixels_get_the_highlights_the_cpu_reference_says"
                    "light_cells_and_per_fragment_agree_on_highlights"
                    "shininess_option_tightens_the_highlight_on_screen"
                    "the_receiver_comes_from_the_material_green"
                    "dark_colours_are_not_compressed_and_bright_ones_keep_their_hue"
            ) }
            @{ Name = "adapter-paths"; Package = "horizon"; Target = @("--test", "adapter_paths", "--all-features"); Cases = @(
                    "canvas::fs_premult_quads_blend_premultiplied_and_fade_their_edges_as_a_whole"
                    "canvas::mesh_fs_draws_vertex_colours_texels_and_tints_with_straight_alpha"
                    "canvas::mesh_fs_premult_multiplies_texels_by_tints_without_a_second_alpha"
                    "canvas::mesh_fs_multiply_matches_the_quad_multiply_pipeline"
                    "canvas::mesh_fs_mask_discards_transparent_texels_from_the_stencil"
                    "canvas::fs_fade_premult_scales_the_whole_premultiplied_colour_by_the_ramp"
                    "canvas::fs_fade_multiply_darkens_the_destination_by_the_ramp"
                    "canvas::mesh_fs_fade_scales_straight_alpha_meshes_by_the_ramp"
                    "canvas::mesh_fs_fade_multiply_darkens_the_destination_by_the_ramp"
                    "effects::fxaa_leaves_flat_pictures_alone_and_softens_a_hard_edge_symmetrically"
                    "effects::tint_saturation_brightness_and_overlay_work_in_linear_light"
                    "effects::vignette_darkens_from_the_radius_out_and_follows_roundness_and_centre"
                    "particles::particles_draw_circles_at_their_instances_with_life_blended_colour"
                    "particles::particle_blend_modes_follow_their_blend_equations"
                    "particles::particle_transform_scales_and_moves_the_instances"
                    "particles::pipeline_draws_registered_gpu_particle_sources_over_the_world"
                    "pipeline::fade_pass_mixes_the_picture_toward_its_colour_by_opacity"
                    "pipeline::grade_pass_applies_exposure_contrast_saturation_and_vignette"
                    "pipeline::exposure_draw_pass_applies_exposure_knee_and_gamma"
                    "pipeline::exposure_measure_pass_adapts_flat_pictures_toward_the_key"
                    "pipeline::fade_transition_mixes_toward_its_colour_by_the_cover"
                    "pipeline::crossfade_transition_mixes_the_outgoing_picture_in_by_the_cover"
                    "pipeline::blur_transition_smears_light_without_losing_it"
                    "pipeline::rot_transition_eats_the_picture_in_a_front_that_only_grows"
                    "pipeline::pipeline_fxaa_softens_a_hard_edge_the_way_the_scaler_does"
                    "srgb::canvas_straight_colours_are_linearised_for_an_srgb_target"
                    "srgb::canvas_premultiplied_colours_are_unpremultiplied_before_linearising"
                    "srgb::particles_linearise_their_colours_for_an_srgb_target"
            ) }
            @{ Name = "scale-reference"; Package = "horizon"; Target = @("--test", "scale_reference"); Cases = @(
                    "spatial_offscreen_readback"
            ) }
            @{ Name = "pipeline"; Package = "horizon"; Target = @("--lib", "--features", "effects"); Cases = @(
                    "pipeline2d::material_pixels::nested_mask_restore_multiply_and_composite_pixels"
                    "pipeline2d::material_pixels::scene_light_cells_rebuild_after_minimize"
                    "pipeline2d::material_pixels::deferred_material_replay_only_runs_for_active_consumers"
                    "pipeline2d::material_pixels::deferred_material_and_ao_debug_pixels"
            ) }
            @{ Name = "particles"; Package = "horizon-particles"; Target = @("--lib", "--features", "graphics"); Cases = @(
                    "gpu::tests::gpu_simulation_produces_expected_instances"
            ) }
            @{ Name = "physics"; Package = "horizon-physics2d"; Target = @("--test", "gpu_shared_simulator", "--features", "gpu-particles"); Cases = @(
                    "with_a_device::the_shared_simulator_is_the_one_the_bridge_runs"
                    "with_a_device::uploads_and_collision_steps_are_seen_through_the_shared_handle"
                    "with_a_device::replacing_the_device_gives_a_new_simulator_and_leaves_old_handles_alone"
            ) }
        )
        $inventory = Test-GpuInventory -Suites $suites
        if ($inventory.Problems.Count) {
            Add-Result "gpu-inventory" "FAIL" 0 ("$($inventory.Ignored) ignored, $($inventory.Declared) declared, $($inventory.Listed) listed: " + ($inventory.Problems -join "; "))
            if (-not $KeepGoing) { $script:stop = $true }
        } else {
            Add-Result "gpu-inventory" "PASS" 0 "$($inventory.Ignored) ignored, $($inventory.Declared) declared GPU opt-ins = $($inventory.Listed) listed"
            Write-Host ("[PASS] gpu-inventory - {0} declared GPU opt-ins = {1} listed" -f $inventory.Declared, $inventory.Listed)
        }
    }
    if ($Gpu) {
        $suites = @($suites | Where-Object { -not $Package.Count -or $_.Package -in $Package })
        $unknownSuites = @($GpuSuite | Where-Object { $_ -notin @($suites | ForEach-Object { $_.Name }) })
        if ($unknownSuites.Count) { Write-Host ("verify: unknown -GpuSuite " + ($unknownSuites -join ", ")); exit 2 }
        if ($GpuSuite.Count) { $suites = @($suites | Where-Object { $_.Name -in $GpuSuite }) }
        if (-not $suites.Count -or -not $Backends.Count) {
            Write-Host "verify: -Gpu requires a backend and a package with named adapter tests"
            exit 2
        }
        try {
            $env:HORIZON_GPU_TEST = "1"
            # A software rasteriser must never stand in for the RTX under this runner
            Remove-Item Env:HORIZON_GPU_ALLOW_SOFTWARE -ErrorAction SilentlyContinue
            foreach ($b in $Backends) {
                $env:WGPU_BACKEND = $b.ToLowerInvariant()
                foreach ($suite in $suites) {
                    $expected = $suite.Cases.Count
                    if ($expected -lt 1) {
                        Add-Result "gpu-$b-$($suite.Name)" "FAIL" 0 "Empty GPU case allowlist"
                        if (-not $KeepGoing) { $script:stop = $true }
                        continue
                    }
                    $script:gpuCtx = @{ Backend = $b; Cases = $suite.Cases }
                    $judgeGpu = { param($result, $logPath) Test-GpuLog -Result $result -Log $logPath -Ctx $script:gpuCtx }
                    $gpuArgs = @("test", "-p", $suite.Package) + $suite.Target + $short + $common +
                        @("--", "--ignored", "--exact", "--nocapture", "--test-threads=1") + $suite.Cases
                    Invoke-Step "gpu-$b-$($suite.Name)" $cargo $gpuArgs -Judge $judgeGpu
                }
            }
        } finally {
            if ($null -eq $savedBackend) { Remove-Item Env:WGPU_BACKEND -ErrorAction SilentlyContinue } else { $env:WGPU_BACKEND = $savedBackend }
            if ($null -eq $savedGpuTest) { Remove-Item Env:HORIZON_GPU_TEST -ErrorAction SilentlyContinue } else { $env:HORIZON_GPU_TEST = $savedGpuTest }
            if ($null -eq $savedSoftware) { Remove-Item Env:HORIZON_GPU_ALLOW_SOFTWARE -ErrorAction SilentlyContinue } else { $env:HORIZON_GPU_ALLOW_SOFTWARE = $savedSoftware }
        }
    }
    if ($Wasm) {
        Invoke-Step "wasm-libs" $cargo (@("check") + $scope + @("--lib", "--target", "wasm32-unknown-unknown") + $short + $common + $kg)
        $examples = @($WasmExamples | Where-Object { $_ -ne 'all' })
        if ($examples.Count -eq 0) {
            $examples = @(Get-ChildItem -LiteralPath (Join-Path $rustRoot "examples") -Filter *.rs -File | ForEach-Object { $_.BaseName })
        }
        foreach ($ex in $examples) {
            Invoke-Step "wasm-example-$ex" $cargo (@("check", "-p", "horizon", "--target", "wasm32-unknown-unknown", "--example", $ex) + $short + $common)
        }
    }
    if ($Probe) {
        $build = "probe-build"
        Invoke-Step $build $cargo (@("build", "-p", "horizon", "--example", "surface_probe") + $short + $common)
        $built = $results | Where-Object { $_.Name -eq $build } | Select-Object -Last 1
        if ($built -and $built.Status -eq "PASS") {
            $meta = & $cargo metadata --format-version 1 --no-deps 2>$null | ConvertFrom-Json
            $exe = Join-Path $meta.target_directory "debug\examples\surface_probe.exe"
            $judge = {
                param($r, $log)
                if ($r.TimedOut -or $r.Code -ne 0) { return $false }
                return [bool](Select-String -LiteralPath $log -Pattern "Four frames recorded" -Quiet)
            }
            Invoke-Step "probe-run" $exe @() -TimeoutSec $ProbeTimeoutSec -Judge $judge
        } else {
            $why = if ($built) { "probe-build $($built.Status)" } else { "probe-build did not run" }
            $results.Add([pscustomobject]@{ Name = "probe-run"; Status = "SKIP"; Seconds = 0; Info = $why; Log = "" })
        }
    }
}
finally {
    $env:PATH = $savedPath
    if ($null -eq $savedBackend) { Remove-Item Env:WGPU_BACKEND -ErrorAction SilentlyContinue } else { $env:WGPU_BACKEND = $savedBackend }
}

$lines = @("", "== verify summary ==")
foreach ($r in $results) {
    $lines += ("{0,-5} {1,-34} {2,7}s  {3}" -f $r.Status, $r.Name, $r.Seconds, $r.Info)
}
if ($Static) {
    $diagPath = Write-StaticDiagnostics
    $lines += ""
    $lines += "Static errors by owner (unique, per step):"
    $any = $false
    foreach ($g in ($script:diags | Where-Object { $_.Sev -eq 'error' } | Group-Object Step, Owner | Sort-Object Name)) {
        $any = $true
        $lines += ("  {0,-34} {1,5}  {2}" -f $g.Group[0].Step, $g.Count, $g.Group[0].Owner)
    }
    if (-not $any) { $lines += "  none parsed (a failed step with no parsed errors is still FAIL, see its log)" }
    $lines += "diagnostics: $diagPath"
}
$failed = @($results | Where-Object { $_.Status -eq "FAIL" })
$skipped = @($results | Where-Object { $_.Status -eq "SKIP" })
$na = @($results | Where-Object { $_.Status -eq "N/A" })
$naText = if ($na.Count) { "; $($na.Count) N/A" } else { "" }
if ($failed.Count) {
    $lines += "RESULT: FAIL ($($failed.Count) step(s): $(($failed | ForEach-Object Name) -join ', '))" + $(if ($skipped.Count) { "; $($skipped.Count) skipped" } else { "" }) + $naText
} elseif ($skipped.Count) {
    $lines += "RESULT: INCOMPLETE ($($skipped.Count) skipped: $(($skipped | ForEach-Object Name) -join ', '))$naText"
} else {
    $lines += "RESULT: PASS$naText"
}
$lines | ForEach-Object { Write-Host $_ }
[System.IO.File]::WriteAllLines((Join-Path $LogDir "summary.txt"), [string[]]$lines, $utf8)
if ($failed.Count) { exit 1 }
if ($skipped.Count) { exit 3 }
exit 0
