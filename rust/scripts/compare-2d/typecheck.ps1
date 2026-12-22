<#
.SYNOPSIS
  Compile-only type check of the C# that scripts/compare-2d.ps1 carries or builds. Nothing is run, nothing is built.

.DESCRIPTION
  Three things are compiled, each to a throw-away assembly under rust\target\compare-2d\typecheck (never anywhere else):

    Windows   the C# 5 class of windows.ps1 that Add-Type compiles on Windows PowerShell 5.1. Compiled with the .NET
              Framework csc.exe, which is the compiler Add-Type uses there.
    Images    the C# 5 classes of images.ps1, same compiler, with System.Drawing.
    Overlay   checks2d\Program.cs together with the ORIGINAL Horizon.Testing sources (linked in place, never copied, never
              edited), with the .NET SDK's own Roslyn csc.dll against the net11.0 reference pack and the assemblies
              the engine projects were last built to. The compiler runs, the program never does.

  The overlay step needs the engine assemblies to exist already (Horizon, Horizon.Platform.Desktop, Horizon.UI,
  Horizon.Terminal, Horizon.HIDL, found in each project's bin\<Config>\net11.0, and the third-party assemblies beside the
  last Horizon.Testing build). This script never builds them. When they are missing the overlay step is reported as
  "deferred" and nothing is claimed. When they are older than the sources, errors that name a missing member may only mean
  the assemblies are stale, and the report says so: a clean pass against stale assemblies is not proof either way.

  Not run: the compare-2d runner, any test, any sample or app, GPU work, benchmarks, dotnet build, dotnet restore.
  Only reads sources, writes under rust\target\compare-2d\typecheck.

.PARAMETER Only
  Windows, Images, Overlay or All (default).
.PARAMETER Config
  Which bin\<Config> of the engine projects to reference. Default Release.
.PARAMETER OverlayAssemblyName
  The assembly name the overlay is compiled as. Default Horizon.Testing, the name Horizon, Horizon.UI and Horizon.Terminal
  grant InternalsVisibleTo to. Pass Horizon.Testing.Checks2D to see what the overlay would do under another name.
#>
[CmdletBinding()]
param(
    [ValidateSet('All', 'Windows', 'Images', 'Overlay')][string]$Only = 'All',
    [string]$Config = 'Release',
    [string]$OverlayAssemblyName = 'Horizon.Testing'
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path          # ...\rust\scripts\compare-2d
$rustRoot = [System.IO.Path]::GetFullPath((Join-Path $scriptDir '..\..'))
$csharpRoot = [System.IO.Path]::GetFullPath((Join-Path $rustRoot '..'))
$outRoot = Join-Path $rustRoot 'target\compare-2d\typecheck'
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null

# Dot-sourcing only defines functions and the two source strings; no function of them is called.
. (Join-Path $scriptDir 'windows.ps1')
. (Join-Path $scriptDir 'images.ps1')

$results = New-Object System.Collections.Generic.List[object]
function Add-Result([string]$Name, [string]$State, [string]$Detail) {
    $results.Add([pscustomobject]@{ Step = $Name; State = $State; Detail = $Detail })
    Write-Host ("[{0,-8}] {1}: {2}" -f $State, $Name, $Detail)
}

function Invoke-Compiler([string]$Exe, [string[]]$CompilerArgs, [string]$LogFile) {
    $outFile = $LogFile + '.out'
    $errFile = $LogFile + '.err'
    $p = Start-Process -FilePath $Exe -ArgumentList $CompilerArgs -NoNewWindow -PassThru -Wait -RedirectStandardOutput $outFile -RedirectStandardError $errFile
    $text = ''
    if (Test-Path -LiteralPath $outFile) { $text += [System.IO.File]::ReadAllText($outFile) }
    if (Test-Path -LiteralPath $errFile) { $text += [System.IO.File]::ReadAllText($errFile) }
    [System.IO.File]::WriteAllText($LogFile, $text)
    return [pscustomobject]@{ Code = $p.ExitCode; Text = $text }
}

function Get-CompilerErrors([string]$Text) {
    return @(($Text -split "`r?`n") | Where-Object { $_ -match ': error CS\d+' })
}

# ---- embedded C# 5 sources ----------------------------------------------------------------------------------------------
function Test-Embedded([string]$Name, [string]$VarName, [string[]]$Refs) {
    $csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    if (-not (Test-Path -LiteralPath $csc)) { Add-Result $Name 'deferred' "the .NET Framework csc.exe is not at $csc"; return }
    $dir = Join-Path $outRoot $Name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $source = (Get-Variable -Scope Script -Name $VarName -ValueOnly)
    $src = Join-Path $dir "$Name.cs"
    [System.IO.File]::WriteAllText($src, $source, (New-Object System.Text.UTF8Encoding($false)))
    $cscArgs = @('/nologo', '/target:library', '/langversion:5', '/warn:4', "/out:$(Join-Path $dir "$Name.dll")")
    foreach ($r in $Refs) { $cscArgs += "/r:$r" }
    $cscArgs += ('"' + $src + '"')
    $r = Invoke-Compiler $csc $cscArgs (Join-Path $dir 'compile.log')
    $errs = Get-CompilerErrors $r.Text
    if ($r.Code -eq 0 -and $errs.Count -eq 0) { Add-Result $Name 'pass' "compiled with the .NET Framework C# compiler (C# 5), log $(Join-Path $dir 'compile.log')" }
    else { Add-Result $Name 'FAIL' ("exit {0}, {1} error(s), first: {2}" -f $r.Code, $errs.Count, ($errs | Select-Object -First 3) -join ' | ') }
}

if ($Only -eq 'All' -or $Only -eq 'Windows') { Test-Embedded 'Windows' 'WinDriverSource' @('System.dll') }
if ($Only -eq 'All' -or $Only -eq 'Images') { Test-Embedded 'Images' 'ImageDiffSource' @('System.dll', 'System.Drawing.dll') }

# ---- overlay ------------------------------------------------------------------------------------------------------------
function Test-Overlay {
    $name = 'Overlay'
    $dir = Join-Path $outRoot 'overlay'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null

    $dotnetRoot = Join-Path $env:ProgramFiles 'dotnet'
    # Some SDK folders (a pinned prerelease named by global.json) can be empty shells, so take the newest 11.x one that has Roslyn.
    $sdkDir = @(Get-ChildItem -LiteralPath (Join-Path $dotnetRoot 'sdk') -Directory | Where-Object { $_.Name -match '^11\.' -and (Test-Path -LiteralPath (Join-Path $_.FullName 'Roslyn\bincore\csc.dll')) } | Sort-Object Name | Select-Object -Last 1)
    if ($sdkDir.Count -eq 0) { Add-Result $name 'deferred' 'no .NET 11 SDK with Roslyn found'; return }
    $csc = Join-Path $sdkDir[0].FullName 'Roslyn\bincore\csc.dll'
    $packRoot = Join-Path $dotnetRoot 'packs\Microsoft.NETCore.App.Ref'
    $pack = @(Get-ChildItem -LiteralPath $packRoot -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^11\.' } | Sort-Object Name | Select-Object -Last 1)
    if (-not (Test-Path -LiteralPath $csc) -or $pack.Count -eq 0) { Add-Result $name 'deferred' "Roslyn csc.dll or the net11.0 reference pack is missing ($csc)"; return }
    $refDir = Join-Path $pack[0].FullName 'ref\net11.0'

    $engine = @('Horizon', 'Horizon.Platform.Desktop', 'Horizon.UI', 'Horizon.Terminal', 'Horizon.HIDL')
    $engineDlls = @()
    $missing = @()
    foreach ($e in $engine) {
        $f = Join-Path $csharpRoot "$e\bin\$Config\net11.0\$e.dll"
        if (Test-Path -LiteralPath $f) { $engineDlls += $f } else { $missing += $f }
    }
    if ($missing.Count -gt 0) {
        Add-Result $name 'deferred' ("the engine assemblies are not built for $Config; a full build is needed first, and none is allowed here. Missing: " + ($missing -join ', '))
        return
    }
    # Third-party assemblies: whatever the last Horizon.Testing build copied beside itself, minus the Horizon ones.
    $third = @()
    foreach ($cfg in @($Config, 'Release', 'Debug')) {
        $d = Join-Path $csharpRoot "Horizon.Testing\bin\$cfg\net11.0"
        if (Test-Path -LiteralPath $d) { $third = @(Get-ChildItem -LiteralPath $d -Filter *.dll -File | Where-Object { $_.Name -notmatch '^Horizon' -and $_.Name -ne 'Onigwrap.dll' } | ForEach-Object { $_.FullName }); break }
    }

    $oldest = ($engineDlls | ForEach-Object { (Get-Item -LiteralPath $_).LastWriteTime } | Sort-Object | Select-Object -First 1)
    $newestSrc = (Get-ChildItem -LiteralPath (Join-Path $csharpRoot 'Horizon') -Recurse -Filter *.cs -File |
        Where-Object { $_.FullName -notmatch '\\(obj|bin)\\' } | Sort-Object LastWriteTime -Descending | Select-Object -First 1)
    $stale = ($newestSrc -and $newestSrc.LastWriteTime -gt $oldest)
    $staleNote = ''
    if ($stale) { $staleNote = "STALE: the oldest engine assembly is from $oldest, the newest engine source ($($newestSrc.Name)) from $($newestSrc.LastWriteTime). A missing-member error may only mean that." }

    $usings = Join-Path $dir 'GlobalUsings.g.cs'
    $lines = @('System', 'System.Collections.Generic', 'System.IO', 'System.Linq', 'System.Net.Http', 'System.Threading', 'System.Threading.Tasks') | ForEach-Object { "global using global::$_;" }
    [System.IO.File]::WriteAllText($usings, ($lines -join "`r`n") + "`r`n")

    $testing = Join-Path $csharpRoot 'Horizon.Testing'
    $original = @(Get-ChildItem -LiteralPath $testing -Recurse -Filter *.cs -File |
        Where-Object { $_.FullName -notmatch '\\(obj|bin)\\' -and $_.FullName -ne (Join-Path $testing 'Program.cs') } | ForEach-Object { $_.FullName })
    $harness = Join-Path $scriptDir 'checks2d\Program.cs'
    $rsp = Join-Path $dir 'overlay.rsp'
    $rspLines = @('-nologo', '-target:exe', '-nullable:enable', '-langversion:latest', '-noconfig', '-nostdlib+', "-out:$(Join-Path $dir "$OverlayAssemblyName.exe")")
    foreach ($r in (Get-ChildItem -LiteralPath $refDir -Filter *.dll -File)) { $rspLines += ('-r:"' + $r.FullName + '"') }
    foreach ($r in $engineDlls) { $rspLines += ('-r:"' + $r + '"') }
    foreach ($r in $third) { $rspLines += ('-r:"' + $r + '"') }
    $rspLines += ('"' + $usings + '"')
    $rspLines += ('"' + $harness + '"')
    foreach ($f in $original) { $rspLines += ('"' + $f + '"') }
    [System.IO.File]::WriteAllText($rsp, ($rspLines -join "`r`n") + "`r`n")

    $dotnet = Join-Path $dotnetRoot 'dotnet.exe'
    $r = Invoke-Compiler $dotnet @(('"' + $csc + '"'), ('@"' + $rsp + '"')) (Join-Path $dir 'compile.log')
    $errs = @(Get-CompilerErrors $r.Text | Select-Object -Unique)
    $summary = "assembly name $OverlayAssemblyName, $($original.Count) original source file(s) + Program.cs, $($engineDlls.Count) engine and $($third.Count) other assemblies, log $(Join-Path $dir 'compile.log')"
    if ($r.Code -eq 0 -and $errs.Count -eq 0) { Add-Result $name 'pass' ($summary + $(if ($stale) { ' (' + $staleNote + ' A pass against stale assemblies does not prove the current sources compile.)' } else { '' })) }
    else {
        $ivt = @($errs | Where-Object { $_ -match 'CS0122' }).Count
        $detail = "exit $($r.Code), $($errs.Count) distinct error(s) ($ivt of them CS0122, an internal member of an assembly that does not grant access), first: " + (($errs | Select-Object -First 3) -join ' | ') + ". $summary $staleNote"
        Add-Result $name 'FAIL' $detail
    }
}

if ($Only -eq 'All' -or $Only -eq 'Overlay') { Test-Overlay }

$failed = @($results | Where-Object { $_.State -eq 'FAIL' }).Count
$deferred = @($results | Where-Object { $_.State -eq 'deferred' }).Count
Write-Host ("[typecheck] {0} step(s), {1} failed, {2} deferred. Nothing was run or built; output is under {3}" -f $results.Count, $failed, $deferred, $outRoot)
if ($failed -gt 0) { exit 1 }
if ($deferred -gt 0) { exit 3 }
exit 0
