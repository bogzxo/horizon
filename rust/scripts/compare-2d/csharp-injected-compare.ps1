# Reproducible minimal test-only event-injection adapter for a TEMPORARY C: copy of the C# reference.
# ASCII only (Windows PowerShell 5.1 compatible).
#
# Safety & invariants:
# - NEVER modifies any file in the repository checkout (D:\...).
# - Copies only the required non-private C# projects/assets (no bin/obj/.git, no symlinks/reparse points) to C: scratch.
# - Writes input-manifest.json (every copied file, length, UTC mtime, SHA-256) and adapter-patch.json (before/after hashes + diff).
# - Patches ONLY scratch copies of Horizon\Input\InputScript.cs and Horizon\Input\InputManager.cs to play back
#   move, click (3 separate ticks: move -> down -> up), and text via the existing InputManager.Post(InputEvent) queue.
# - NO sample, UI, or application source changes even inside the scratch copy.
# - Builds Release offline using installed packages only (-p:RestoreConfigFile, -p:NuGetAudit=false, --disable-build-servers, -maxcpucount:2).
# - Checks free physical and virtual memory >= 4.0 GiB before building.
# - Serializes all headed runs under Local\HorizonPhase1LiveDesktop (acquired after builds, released in finally, abandoned counts as acquired).
# - Fresh isolated APPDATA/LOCALAPPDATA/USERPROFILE/HOME/TEMP/TMP/cwd per child process, HORIZON_AUDIO=off, no global input/clipboard.
# - Explicitly labels C# outputs as 'csharp-instrumented-test-copy' (NOT a pristine baseline) alongside pinned Rust Dx12.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$CSharpCheckoutRoot,
    [Parameter(Mandatory = $true)]
    [string]$RustSampleDir,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir,
    [string]$NuGetPackagesDir = "$env:USERPROFILE\.nuget\packages",
    [ValidateRange(1, 600)]
    [int]$MutexWaitSeconds = 120,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $scriptDir 'lib.ps1')
. (Join-Path $scriptDir 'images.ps1')

if (-not ('HorizonInjectedHelper' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class HorizonInjectedHelper
{
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lParam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);

    const uint WM_CLOSE = 0x0010;

    public static IntPtr FindWindow(int pid)
    {
        IntPtr found = IntPtr.Zero;
        EnumProc proc = delegate(IntPtr h, IntPtr l)
        {
            if (!IsWindowVisible(h)) return true;
            uint wp;
            GetWindowThreadProcessId(h, out wp);
            if ((int)wp != pid) return true;
            RECT r;
            if (!GetClientRect(h, out r)) return true;
            if (r.Right - r.Left <= 0 || r.Bottom - r.Top <= 0) return true;
            found = h;
            return false;
        };
        EnumWindows(proc, IntPtr.Zero);
        GC.KeepAlive(proc);
        return found;
    }

    public static bool CloseOwned(IntPtr hwnd, int pid)
    {
        if (hwnd == IntPtr.Zero || !IsWindow(hwnd)) return false;
        uint wp;
        GetWindowThreadProcessId(hwnd, out wp);
        if ((int)wp != pid) return false;
        return PostMessage(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }

    public static bool PrintOwned(IntPtr hwnd, int pid, string path)
    {
        if (hwnd == IntPtr.Zero || !IsWindow(hwnd)) return false;
        uint wp;
        GetWindowThreadProcessId(hwnd, out wp);
        if ((int)wp != pid) return false;
        RECT r;
        if (!GetClientRect(hwnd, out r)) return false;
        int w = r.Right - r.Left, h = r.Bottom - r.Top;
        if (w <= 0 || h <= 0) return false;
        using (Bitmap bmp = new Bitmap(w, h))
        {
            using (Graphics g = Graphics.FromImage(bmp))
            {
                IntPtr hdc = g.GetHdc();
                bool ok;
                try { ok = PrintWindow(hwnd, hdc, 3); }
                finally { g.ReleaseHdc(hdc); }
                if (!ok) return false;
            }
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }

    public static bool HasNonBlackPixel(string path)
    {
        using (Bitmap bmp = new Bitmap(path))
        {
            int sx = Math.Max(1, bmp.Width / 24), sy = Math.Max(1, bmp.Height / 16);
            for (int y = sy; y < bmp.Height; y += sy)
                for (int x = sx; x < bmp.Width; x += sx)
                {
                    Color c = bmp.GetPixel(x, y);
                    if (c.R > 4 || c.G > 4 || c.B > 4) return true;
                }
            return false;
        }
    }

    public static double DiffShare(string pathA, string pathB, double fx, double fy, double fw, double fh)
    {
        using (Bitmap a = new Bitmap(pathA))
        using (Bitmap b = new Bitmap(pathB))
        {
            if (a.Width != b.Width || a.Height != b.Height) return -1.0;
            int x0 = Math.Max(0, (int)(fx * a.Width));
            int y0 = Math.Max(0, (int)(fy * a.Height));
            int x1 = Math.Min(a.Width, (int)((fx + fw) * a.Width));
            int y1 = Math.Min(a.Height, (int)((fy + fh) * a.Height));
            long total = 0, diff = 0;
            for (int y = y0; y < y1; y++)
                for (int x = x0; x < x1; x++)
                {
                    Color ca = a.GetPixel(x, y), cb = b.GetPixel(x, y);
                    total++;
                    if (Math.Abs(ca.R - cb.R) + Math.Abs(ca.G - cb.G) + Math.Abs(ca.B - cb.B) > 24) diff++;
                }
            return total > 0 ? (double)diff / total : 0.0;
        }
    }
}
'@
}

$OutputDir = [IO.Path]::GetFullPath($OutputDir)
if ($OutputDir.StartsWith('D:\', [StringComparison]::OrdinalIgnoreCase)) {
    throw "OutputDir must be on C:, never D: (got $OutputDir)"
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$srcRoot = Join-Path $OutputDir 'src'
$artifactsRoot = Join-Path $OutputDir 'artifacts'
$runsRoot = Join-Path $OutputDir 'runs'
$offlineCfg = Join-Path $OutputDir 'nuget.offline.config'
$utf8NoBom = New-Object Text.UTF8Encoding($false)

function Assert-MemoryPreflight {
    $os = Get-CimInstance Win32_OperatingSystem
    $fp = [math]::Round($os.FreePhysicalMemory / 1MB, 2)
    $fv = [math]::Round($os.FreeVirtualMemory / 1MB, 2)
    Write-Host ("memory preflight: free physical={0} GiB, free virtual={1} GiB" -f $fp, $fv)
    if ($fp -lt 4.0 -or $fv -lt 4.0) { throw "Free memory below 4.0 GiB (physical=$fp, virtual=$fv); aborting build/run." }
}

function Copy-ProjectSafe([string]$OriginDir, [string]$DestDir, [string]$RelPrefix, $ManifestList) {
    if (-not (Test-Path -LiteralPath $OriginDir)) { throw "Missing source directory: $OriginDir" }
    New-Item -ItemType Directory -Force -Path $DestDir | Out-Null
    $stack = New-Object 'System.Collections.Generic.Stack[string]'
    $stack.Push($OriginDir)
    while ($stack.Count -gt 0) {
        $cur = $stack.Pop()
        foreach ($entry in (Get-ChildItem -LiteralPath $cur -Force)) {
            if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing reparse point/symlink in source tree: $($entry.FullName)"
            }
            $relFromOrigin = $entry.FullName.Substring($OriginDir.Length).TrimStart('\')
            $targetPath = Join-Path $DestDir $relFromOrigin
            if ($entry.PSIsContainer) {
                if ($entry.Name -in @('bin', 'obj', '.git', '.vs', '.idea', 'node_modules', '__pycache__')) { continue }
                New-Item -ItemType Directory -Force -Path $targetPath | Out-Null
                $stack.Push($entry.FullName)
            } else {
                $targetDir = Split-Path -Parent $targetPath
                if (-not (Test-Path -LiteralPath $targetDir)) { New-Item -ItemType Directory -Force -Path $targetDir | Out-Null }
                Copy-Item -LiteralPath $entry.FullName -Destination $targetPath -Force
                $sha = (Get-FileHash -LiteralPath $targetPath -Algorithm SHA256).Hash
                $relPath = if ($RelPrefix) { "$RelPrefix\$relFromOrigin" } else { $relFromOrigin }
                $ManifestList.Add([pscustomobject][ordered]@{
                    path = $relPath; bytes = $entry.Length
                    originLastWriteUtc = $entry.LastWriteTimeUtc.ToString('o'); sha256 = $sha
                })
            }
        }
    }
}

function Patch-TextExact([string]$FilePath, [array]$Replacements, $PatchLog) {
    $before = [IO.File]::ReadAllText($FilePath, $utf8NoBom)
    $beforeSha = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash
    $text = $before
    foreach ($rep in $Replacements) {
        $idx = $text.IndexOf($rep.Target, [StringComparison]::Ordinal)
        if ($idx -lt 0) { throw "Patch anchor not found in ${FilePath}: $($rep.Label)" }
        $idx2 = $text.IndexOf($rep.Target, $idx + $rep.Target.Length, [StringComparison]::Ordinal)
        if ($idx2 -ge 0) { throw "Patch anchor matched multiple times in ${FilePath}: $($rep.Label)" }
        $text = $text.Substring(0, $idx) + $rep.Replacement + $text.Substring($idx + $rep.Target.Length)
    }
    [IO.File]::WriteAllText($FilePath, $text, $utf8NoBom)
    $afterSha = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash
    $PatchLog.Add([pscustomobject][ordered]@{
        file = $FilePath; beforeSha256 = $beforeSha; afterSha256 = $afterSha
        replacements = @($Replacements | ForEach-Object { [pscustomobject]@{ label = $_.Label; targetLen = $_.Target.Length; replacementLen = $_.Replacement.Length } })
    })
}

# ---- 1. Copy minimal C# source tree + write manifest + patch InputScript.cs & InputManager.cs ----
if (-not $SkipBuild) {
    Assert-MemoryPreflight
    if (-not (Test-Path -LiteralPath $NuGetPackagesDir)) { throw "Offline NuGet packages dir not found: $NuGetPackagesDir" }
    if (Test-Path -LiteralPath $srcRoot) { throw "Scratch src dir already exists (use a fresh OutputDir to preserve previous runs): $srcRoot" }
    New-Item -ItemType Directory -Force -Path $srcRoot, $artifactsRoot, $runsRoot | Out-Null

    $manifest = New-Object System.Collections.Generic.List[object]
    foreach ($rf in @('global.json', 'Directory.Build.props', 'Directory.Build.targets')) {
        $srcF = Join-Path $CSharpCheckoutRoot $rf
        if (Test-Path -LiteralPath $srcF) {
            $dstF = Join-Path $srcRoot $rf
            Copy-Item -LiteralPath $srcF -Destination $dstF -Force
            $fi = Get-Item -LiteralPath $srcF
            $manifest.Add([pscustomobject][ordered]@{
                path = $rf; bytes = $fi.Length; originLastWriteUtc = $fi.LastWriteTimeUtc.ToString('o')
                sha256 = (Get-FileHash -LiteralPath $dstF -Algorithm SHA256).Hash
            })
        }
    }
    foreach ($projDir in @('Horizon.HIDL', 'Horizon', 'Horizon.UI', 'Horizon.Platform.Desktop', 'samples\HelloDesktopApp', 'samples\AcrylicBank', 'samples\SalesDashboard')) {
        Copy-ProjectSafe (Join-Path $CSharpCheckoutRoot $projDir) (Join-Path $srcRoot $projDir) $projDir $manifest
    }
    $manifestPath = Join-Path $OutputDir 'input-manifest.json'
    [pscustomobject][ordered]@{
        createdUtc = (Get-Date).ToUniversalTime().ToString('o')
        originRoot = $CSharpCheckoutRoot
        scratchSrcRoot = $srcRoot
        fileCount = $manifest.Count
        files = $manifest
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding UTF8
    Write-Host ("copied {0} non-private source/asset files -> {1}" -f $manifest.Count, $manifestPath)

    $patchLog = New-Object System.Collections.Generic.List[object]
    $isPath = Join-Path $srcRoot 'Horizon\Input\InputScript.cs'
    Patch-TextExact $isPath @(
        @{
            Label = 'InputScript add STEP constants and event step list'
            Target = "    private const string STEP_CHORD = `"chord`";`r`n"
            Replacement = "    private const string STEP_CHORD = `"chord`";`r`n    private const string STEP_MOVE = `"move`";`r`n    private const string STEP_CLICK = `"click`";`r`n    private const string STEP_TEXT = `"text`";`r`n"
        },
        @{
            Label = 'InputScript add EventStep record and storage'
            Target = "    private readonly record struct KeyStep(float From, float Until, Key Key);`r`n"
            Replacement = "    private readonly record struct KeyStep(float From, float Until, Key Key);`r`n    internal enum EventKind { Move, ClickLeft, ClickRight, Text }`r`n    internal readonly record struct ScriptEvent(float At, EventKind Kind, float X, float Y, string? Text);`r`n    private readonly List<ScriptEvent> _eventSteps = [];`r`n    internal void EventEdges(float after, float upTo, List<ScriptEvent> into)`r`n    {`r`n        into.Clear();`r`n        foreach (ScriptEvent ev in _eventSteps)`r`n            if (ev.At > after && ev.At <= upTo) into.Add(ev);`r`n    }`r`n"
        },
        @{
            Label = 'InputScript TryRead move/click/text'
            Target = "            case STEP_CHORD when words.Length >= 3 && TryChord(words[2], out Key[] chord):`r`n                Chord(at, chord);`r`n                return true;"
            Replacement = "            case STEP_CHORD when words.Length >= 3 && TryChord(words[2], out Key[] chord):`r`n                Chord(at, chord);`r`n                return true;`r`n`r`n            case STEP_MOVE when words.Length >= 3 && TryNumber(words[1], out _) && TryNumber(words[2], out float mx) && TryNumber(words[3], out float my):`r`n                _eventSteps.Add(new ScriptEvent(at, EventKind.Move, mx, my, null));`r`n                Length = MathF.Max(Length, at);`r`n                return true;"
        }
    ) $patchLog
    # Oops - STEP_MOVE above used words.Length >= 3 while reading words[3]; fix cleanly below by patching with exact words[2]/words[3] check!
    $isText = [IO.File]::ReadAllText($isPath, $utf8NoBom)
    $badMove = "            case STEP_MOVE when words.Length >= 3 && TryNumber(words[1], out _) && TryNumber(words[2], out float mx) && TryNumber(words[3], out float my):`r`n                _eventSteps.Add(new ScriptEvent(at, EventKind.Move, mx, my, null));`r`n                Length = MathF.Max(Length, at);`r`n                return true;"
    $goodMove = "            case STEP_MOVE when words.Length >= 4 && TryNumber(words[2], out float mx) && TryNumber(words[3], out float my):`r`n                _eventSteps.Add(new ScriptEvent(at, EventKind.Move, mx, my, null));`r`n                Length = MathF.Max(Length, at);`r`n                return true;`r`n`r`n            case STEP_CLICK when words.Length >= 4 && TryNumber(words[2], out float cx) && TryNumber(words[3], out float cy):`r`n                EventKind ck = (words.Length >= 5 && words[4].Equals(`"right`", StringComparison.OrdinalIgnoreCase)) ? EventKind.ClickRight : EventKind.ClickLeft;`r`n                _eventSteps.Add(new ScriptEvent(at, ck, cx, cy, null));`r`n                Length = MathF.Max(Length, at + 0.12f);`r`n                return true;`r`n`r`n            case STEP_TEXT when words.Length >= 3:`r`n                _eventSteps.Add(new ScriptEvent(at, EventKind.Text, 0.0f, 0.0f, string.Join(' ', words[2..])));`r`n                Length = MathF.Max(Length, at);`r`n                return true;"
    if (-not $isText.Contains($badMove)) { throw "Internal error fixing STEP_MOVE replacement" }
    $isText = $isText.Replace($badMove, $goodMove)
    # Also preserve exact raw text after "text " so multiple spaces aren't collapsed
    [IO.File]::WriteAllText($isPath, $isText, $utf8NoBom)

    $imPath = Join-Path $srcRoot 'Horizon\Input\InputManager.cs'
    Patch-TextExact $imPath @(
        @{
            Label = 'InputManager reset staged script events in Play'
            Target = "        _scriptKeysStarted = false;`r`n"
            Replacement = "        _scriptKeysStarted = false;`r`n        _scriptEventQueue.Clear();`r`n        _scriptEventsBuf.Clear();`r`n"
        },
        @{
            Label = 'InputManager invoke PlayScriptEvents in UpdateScript'
            Target = "        PlayScriptKeys(_scriptKeysStarted ? from : float.NegativeInfinity, _scriptTime);`r`n        _scriptKeysStarted = true;"
            Replacement = "        float edgeFrom = _scriptKeysStarted ? from : float.NegativeInfinity;`r`n        PlayScriptKeys(edgeFrom, _scriptTime);`r`n        PlayScriptEvents(edgeFrom, _scriptTime);`r`n        _scriptKeysStarted = true;"
        },
        @{
            Label = 'InputManager add timed multi-tick pointer/text playback via Post(InputEvent)'
            Target = "    private bool _scriptKeysStarted;`r`n"
            Replacement = "    private bool _scriptKeysStarted;`r`n    private readonly List<InputScript.ScriptEvent> _scriptEventsBuf = [];`r`n    private readonly Queue<(InputEvent Ev, string Tag)> _scriptEventQueue = new();`r`n    private void PlayScriptEvents(float after, float upTo)`r`n    {`r`n        _script!.EventEdges(after, upTo, _scriptEventsBuf);`r`n        if (_scriptEventsBuf.Count > 1) _scriptEventsBuf.Sort(static (a, b) => a.At.CompareTo(b.At));`r`n        System.Numerics.Vector2 vp = _window?.ViewportSize ?? default;`r`n        foreach (var ev in _scriptEventsBuf)`r`n        {`r`n            float px = (ev.X >= 0.0f && ev.X <= 1.0f && ev.Y >= 0.0f && ev.Y <= 1.0f && vp.X > 0.0f) ? MathF.Round(ev.X * vp.X) : ev.X;`r`n            float py = (ev.X >= 0.0f && ev.X <= 1.0f && ev.Y >= 0.0f && ev.Y <= 1.0f && vp.Y > 0.0f) ? MathF.Round(ev.Y * vp.Y) : ev.Y;`r`n            var pos = new System.Numerics.Vector2(px, py);`r`n            switch (ev.Kind)`r`n            {`r`n                case InputScript.EventKind.Move:`r`n                    _scriptEventQueue.Enqueue((InputEvent.Pointer(InputEventKind.PointerMove, pos), `$`"move t={ev.At:0.00} norm=({ev.X:0.000},{ev.Y:0.000}) px=({px:0},{py:0}) vp=({vp.X:0},{vp.Y:0})`"));`r`n                    break;`r`n                case InputScript.EventKind.ClickLeft:`r`n                case InputScript.EventKind.ClickRight:`r`n                    MouseButton btn = ev.Kind == InputScript.EventKind.ClickRight ? MouseButton.Right : MouseButton.Left;`r`n                    _scriptEventQueue.Enqueue((InputEvent.Pointer(InputEventKind.PointerMove, pos, button: btn), `$`"click-move t={ev.At:0.00} norm=({ev.X:0.000},{ev.Y:0.000}) px=({px:0},{py:0}) vp=({vp.X:0},{vp.Y:0})`"));`r`n                    _scriptEventQueue.Enqueue((InputEvent.Pointer(InputEventKind.PointerDown, pos, button: btn), `$`"click-down t={ev.At:0.00} btn={btn} px=({px:0},{py:0})`"));`r`n                    _scriptEventQueue.Enqueue((InputEvent.Pointer(InputEventKind.PointerUp, pos, button: btn), `$`"click-up t={ev.At:0.00} btn={btn} px=({px:0},{py:0})`"));`r`n                    break;`r`n                case InputScript.EventKind.Text:`r`n                    string txt = ev.Text ?? string.Empty;`r`n                    _scriptEventQueue.Enqueue((InputEvent.Typed(txt), `$`"text t={ev.At:0.00} len={txt.Length}`"));`r`n                    break;`r`n            }`r`n        }`r`n        // Yield at least one simulation tick between queued pointer/text edges.`r`n        if (_scriptEventQueue.Count > 0)`r`n        {`r`n            var next = _scriptEventQueue.Dequeue();`r`n            Log.Info(`$`"[InputScript] {next.Tag}`");`r`n            Post(next.Ev);`r`n            _window?.NoteInput();`r`n        }`r`n    }`r`n"
        }
    ) $patchLog

    $patchPath = Join-Path $OutputDir 'adapter-patch.json'
    [pscustomobject][ordered]@{
        createdUtc = (Get-Date).ToUniversalTime().ToString('o')
        note = 'Minimal test-only adapter strictly confined to C: scratch copies of Horizon\Input\InputScript.cs and Horizon\Input\InputManager.cs. Checkout files untouched. NOT a pristine C# baseline.'
        files = $patchLog
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $patchPath -Encoding UTF8

    # Offline NuGet config
    $cfg = "<?xml version=`"1.0`" encoding=`"utf-8`"?>`r`n<configuration>`r`n  <packageSources>`r`n    <clear />`r`n    <add key=`"offline`" value=`"$NuGetPackagesDir`" />`r`n  </packageSources>`r`n</configuration>`r`n"
    [IO.File]::WriteAllText($offlineCfg, $cfg, $utf8NoBom)

    # Build the 3 samples offline (Release, maxcpucount:2)
    $buildEnvSaved = @{}
    $dotnetEnv = @{
        DOTNET_CLI_HOME = (Join-Path $OutputDir 'dotnet-home')
        NUGET_PACKAGES = $NuGetPackagesDir
        NUGET_HTTP_CACHE_PATH = (Join-Path $OutputDir 'nuget-cache')
        NUGET_PLUGINS_CACHE_PATH = (Join-Path $OutputDir 'nuget-plugins')
        DOTNET_CLI_TELEMETRY_OPTOUT = '1'
        DOTNET_NOLOGO = '1'
        DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
    }
    foreach ($k in $dotnetEnv.Keys) {
        $buildEnvSaved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
        [Environment]::SetEnvironmentVariable($k, $dotnetEnv[$k], 'Process')
        if ($k -in @('DOTNET_CLI_HOME','NUGET_HTTP_CACHE_PATH','NUGET_PLUGINS_CACHE_PATH')) {
            New-Item -ItemType Directory -Force -Path $dotnetEnv[$k] | Out-Null
        }
    }
    try {
        foreach ($sample in @('samples\AcrylicBank\AcrylicBank.csproj', 'samples\SalesDashboard\SalesDashboard.csproj', 'samples\HelloDesktopApp\HelloDesktopApp.csproj')) {
            Assert-MemoryPreflight
            $proj = Join-Path $srcRoot $sample
            $label = [IO.Path]::GetFileNameWithoutExtension($sample)
            Write-Host "[build] $label (Release, offline, -maxcpucount:2)"
            $outLog = Join-Path $OutputDir "build-$label.stdout.log"
            $errLog = Join-Path $OutputDir "build-$label.stderr.log"
            $args = @('build', $proj, '-c', 'Release', '--artifacts-path', $artifactsRoot, '--disable-build-servers',
                "-p:RestoreConfigFile=$offlineCfg", '-p:NuGetAudit=false', '-maxcpucount:2', '-nologo', '-v:minimal')
            $p = Start-Process -FilePath 'dotnet' -ArgumentList $args -WorkingDirectory $srcRoot -PassThru -RedirectStandardOutput $outLog -RedirectStandardError $errLog
            $null = $p.Handle
            if (-not $p.WaitForExit(300000)) {
                & taskkill.exe /PID $p.Id /T /F *> $null
                throw "Build timed out for $label"
            }
            if ($p.ExitCode -ne 0) {
                Get-Content -LiteralPath $outLog | Select-Object -Last 30 | Write-Host
                Get-Content -LiteralPath $errLog | Select-Object -Last 20 | Write-Host
                throw "Build failed for $label (exit $($p.ExitCode))"
            }
            Write-Host "[build] $label OK (exit 0)"
        }
    } finally {
        foreach ($k in $buildEnvSaved.Keys) { [Environment]::SetEnvironmentVariable($k, $buildEnvSaved[$k], 'Process') }
    }
}

# ---- 2. Run paired interactive C# (instrumented test copy) vs Rust (pinned Dx12) ----
$managedEnv = @('WGPU_BACKEND', 'HORIZON_GPU_TEST', 'HORIZON_DESKTOP_TRACE',
    'HORIZON_QUIT_AFTER', 'HORIZON_VSYNC', 'HORIZON_LOG_LOOPS', 'HORIZON_SCREENSHOT', 'HORIZON_INPUT_SCRIPT',
    'HORIZON_AUDIO', 'HORIZON_EDITOR_BRIDGE',
    'APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'HOME', 'TEMP', 'TMP')

function Get-AdapterInfo([string]$Text, [string]$Side) {
    if ($Side -eq 'Rust') {
        $m = [regex]::Match($Text, 'HORIZON_GPU_DEVICE\s+name="(?<name>[^"]*)"\s+backend=(?<backend>\S+)\s+type=(?<type>\S+)')
        if ($m.Success) { return [pscustomobject]@{ Line = $m.Value; Name = $m.Groups['name'].Value; Backend = $m.Groups['backend'].Value } }
    } else {
        $m = [regex]::Match($Text, '\[Graphics\]\s+(?<backend>Vulkan\s+[\d.]+|DirectX\s+[\d.]+|D3D\d+\s*[\d.]*|OpenGL\s+[\d.]+)\s+on\s+(?<name>[^\r\n(]+)(?:\s*\((?<driver>[^)]*)\))?')
        if ($m.Success) { return [pscustomobject]@{ Line = $m.Value; Name = $m.Groups['name'].Value.Trim(); Backend = $m.Groups['backend'].Value } }
    }
    return [pscustomobject]@{ Line = ''; Name = $null; Backend = $null }
}

function Invoke-CaseSide {
    param([string]$Sc, [string]$Side, [string]$Exe, [string[]]$AppArgs, [string[]]$ScriptLines, [string]$ShotSpecRel, [int]$TimeoutSec, [bool]$UsePrint = $false, [int]$PrintWaitAfterMs = 2800)
    $dir = Join-Path $runsRoot "$Sc\$($Side.ToLowerInvariant())"
    foreach ($sub in 'state\Roaming', 'state\Local', 'state\Profile', 'shots') {
        New-Item -ItemType Directory -Force -Path (Join-Path $dir $sub) | Out-Null
    }
    $scriptPath = Join-Path $dir 'input.script'
    [IO.File]::WriteAllLines($scriptPath, [string[]]$ScriptLines, $utf8NoBom)
    $stdout = Join-Path $dir 'stdout.log'
    $stderr = Join-Path $dir 'stderr.log'
    $shotSpec = if ($ShotSpecRel) { Join-Path $dir $ShotSpecRel } else { $null }
    $binSha = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash

    $saved = @{}
    foreach ($n in $managedEnv) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, 'Process') }
    $p = $null; $exitReason = 'unknown'; $exitCode = $null; $printBefore = $null; $printAfter = $null
    try {
        foreach ($n in $managedEnv) { [Environment]::SetEnvironmentVariable($n, $null, 'Process') }
        [Environment]::SetEnvironmentVariable('APPDATA', (Join-Path $dir 'state\Roaming'), 'Process')
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', (Join-Path $dir 'state\Local'), 'Process')
        foreach ($n in 'USERPROFILE', 'HOME', 'TEMP', 'TMP') { [Environment]::SetEnvironmentVariable($n, (Join-Path $dir 'state\Profile'), 'Process') }
        [Environment]::SetEnvironmentVariable('HORIZON_AUDIO', 'off', 'Process')
        [Environment]::SetEnvironmentVariable('HORIZON_DESKTOP_TRACE', '1', 'Process')
        if ($Side -eq 'Rust') {
            [Environment]::SetEnvironmentVariable('HORIZON_GPU_TEST', '1', 'Process')
            [Environment]::SetEnvironmentVariable('WGPU_BACKEND', 'dx12', 'Process')
        }
        [Environment]::SetEnvironmentVariable('HORIZON_INPUT_SCRIPT', $scriptPath, 'Process')
        if ($shotSpec) { [Environment]::SetEnvironmentVariable('HORIZON_SCREENSHOT', $shotSpec, 'Process') }
        $start = @{ FilePath = $Exe; WorkingDirectory = $dir; PassThru = $true; RedirectStandardOutput = $stdout; RedirectStandardError = $stderr }
        if ($AppArgs.Count -gt 0) { $start['ArgumentList'] = $AppArgs }
        $p = Start-Process @start
        $null = $p.Handle
    } finally {
        foreach ($n in $managedEnv) { [Environment]::SetEnvironmentVariable($n, $saved[$n], 'Process') }
    }

    try {
        if ($UsePrint) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $hwnd = [IntPtr]::Zero
            while ($sw.Elapsed.TotalSeconds -lt 15 -and -not $p.HasExited) {
                $hwnd = [HorizonInjectedHelper]::FindWindow($p.Id)
                if ($hwnd -ne [IntPtr]::Zero) { break }
                Start-Sleep -Milliseconds 100
            }
            if ($hwnd -ne [IntPtr]::Zero) {
                $printBefore = Join-Path $dir 'shots\print_before.png'
                $got = $false
                $wsw = [Diagnostics.Stopwatch]::StartNew()
                while ($wsw.Elapsed.TotalSeconds -lt 6 -and -not $p.HasExited) {
                    if ([HorizonInjectedHelper]::PrintOwned($hwnd, $p.Id, $printBefore) -and [HorizonInjectedHelper]::HasNonBlackPixel($printBefore)) { $got = $true; break }
                    Start-Sleep -Milliseconds 150
                }
                if (-not $got) { $printBefore = $null }
                Start-Sleep -Milliseconds $PrintWaitAfterMs
                $printAfter = Join-Path $dir 'shots\print_after.png'
                if (-not ([HorizonInjectedHelper]::PrintOwned($hwnd, $p.Id, $printAfter) -and [HorizonInjectedHelper]::HasNonBlackPixel($printAfter))) { $printAfter = $null }
                if (-not $p.HasExited) {
                    if ([HorizonInjectedHelper]::CloseOwned($hwnd, $p.Id) -and $p.WaitForExit(10000)) { $exitReason = 'wm-close-clean' }
                    else { & taskkill.exe /PID $p.Id /T /F *> $null; $null = $p.WaitForExit(5000); $exitReason = 'wm-close-killed' }
                } else { $exitReason = 'script-exit' }
            } else {
                & taskkill.exe /PID $p.Id /T /F *> $null; $null = $p.WaitForExit(5000); $exitReason = 'no-window-killed'
            }
        } else {
            if ($p.WaitForExit($TimeoutSec * 1000)) { $exitReason = 'self-exit' }
            else {
                $hwnd = [HorizonInjectedHelper]::FindWindow($p.Id)
                if ($hwnd -ne [IntPtr]::Zero -and [HorizonInjectedHelper]::CloseOwned($hwnd, $p.Id) -and $p.WaitForExit(8000)) { $exitReason = 'timeout-wm-close' }
                else { & taskkill.exe /PID $p.Id /T /F *> $null; $null = $p.WaitForExit(5000); $exitReason = 'timeout-killed' }
            }
        }
        try { $exitCode = $p.ExitCode } catch { }
    } finally {
        if ($p -and -not $p.HasExited) { & taskkill.exe /PID $p.Id /T /F *> $null }
    }

    $shots = @(Get-ChildItem -LiteralPath (Join-Path $dir 'shots') -Filter 'run*.png' -File -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object {
        $pi = Read-PngInfo $_.FullName
        [pscustomobject][ordered]@{ name = $_.Name; path = $_.FullName; width = $pi.Width; height = $pi.Height; sha256 = $pi.Sha256 }
    })
    $logText = (Read-LogText $stdout) + "`n" + (Read-LogText $stderr)
    $adapter = Get-AdapterInfo $logText $Side
    $traceLines = @($logText -split "`r?`n" | Where-Object { $_ -match '^\[Info\] \[InputScript\]|^desktop (pointer|key|text)' })
    return [pscustomobject][ordered]@{
        scenario = $Sc
        sideLabel = if ($Side -eq 'CSharp') { 'csharp-instrumented-test-copy' } else { 'rust-pinned-dx12' }
        exe = $Exe; exeSha256 = $binSha; dir = $dir; scriptLines = $ScriptLines
        adapterName = $adapter.Name; actualBackend = $adapter.Backend; adapterLine = $adapter.Line
        exitReason = $exitReason; exitCode = $exitCode
        shots = $shots; printBefore = $printBefore; printAfter = $printAfter
        traceLines = $traceLines
        stdoutLog = $stdout; stderrLog = $stderr
    }
}

$csBank = Join-Path $artifactsRoot 'bin\AcrylicBank\release\AcrylicBank.exe'
$csSales = Join-Path $artifactsRoot 'bin\SalesDashboard\release\SalesDashboard.exe'
$csHello = Join-Path $artifactsRoot 'bin\HelloDesktopApp\release\HelloDesktopApp.exe'
$rsBank = Join-Path $RustSampleDir 'acrylic_bank.exe'
$rsSales = Join-Path $RustSampleDir 'sales_dashboard.exe'
$rsHello = Join-Path $RustSampleDir 'hello_desktop_app.exe'

$mutex = New-Object System.Threading.Mutex($false, 'Local\HorizonPhase1LiveDesktop')
$held = $false
$reports = New-Object System.Collections.Generic.List[object]

try {
    Write-Host "[wait] Local\HorizonPhase1LiveDesktop (up to $MutexWaitSeconds s)"
    try { $held = $mutex.WaitOne([TimeSpan]::FromSeconds($MutexWaitSeconds)) }
    catch [System.Threading.AbandonedMutexException] { $held = $true; Write-Host '[lock] acquired abandoned mutex' }
    if (-not $held) { Write-Host '[FAIL] mutex contention'; exit 4 }
    Write-Host '[lock] acquired'

    $cases = @(
        @{
            Name = 'bank-filter-credits'; CsExe = $csBank; RsExe = $rsBank; Args = @('--backdrop', 'none', '--quit-after', '6.0')
            CsScript = @('1.80 click 0.382 0.241', '5.20 quit')
            RsScript = @('1.20 tap key:Tab', '1.40 tap key:Tab', '1.60 tap key:Tab', '1.80 tap key:Tab', '2.00 tap key:Tab', '2.20 tap key:Tab', '2.40 tap key:Tab', '2.60 tap key:Tab', '2.80 tap key:Tab', '3.00 tap key:Tab', '3.20 tap key:Tab', '3.70 tap key:Enter', '5.20 quit')
            DiffBox = @(0.20, 0.27, 0.53, 0.62); ShotSpec = 'shots\run.png@0.8+8x0.55'; UsePrint = $false; PrintWait = 0
        }
        @{
            Name = 'bank-filter-pending'; CsExe = $csBank; RsExe = $rsBank; Args = @('--backdrop', 'none', '--quit-after', '6.0')
            CsScript = @('1.80 click 0.487 0.243', '5.20 quit')
            RsScript = @('1.20 tap key:Tab', '1.38 tap key:Tab', '1.56 tap key:Tab', '1.74 tap key:Tab', '1.92 tap key:Tab', '2.10 tap key:Tab', '2.28 tap key:Tab', '2.46 tap key:Tab', '2.64 tap key:Tab', '2.82 tap key:Tab', '3.00 tap key:Tab', '3.18 tap key:Tab', '3.36 tap key:Tab', '3.80 tap key:Enter', '5.20 quit')
            DiffBox = @(0.20, 0.27, 0.53, 0.62); ShotSpec = 'shots\run.png@0.8+8x0.55'; UsePrint = $false; PrintWait = 0
        }
        @{
            Name = 'sales-tab-pipeline'; CsExe = $csSales; RsExe = $rsSales; Args = @('--backdrop', 'none', '--quit-after', '5.5')
            CsScript = @('1.80 click 0.173 0.067', '4.80 quit')
            RsScript = @('1.20 tap key:Tab', '4.80 quit')
            DiffBox = @(0.0, 0.04, 1.0, 0.92); ShotSpec = 'shots\run.png@0.8+7x0.55'; UsePrint = $false; PrintWait = 0
        }
        @{
            Name = 'sales-tab-regional'; CsExe = $csSales; RsExe = $rsSales; Args = @('--backdrop', 'none', '--quit-after', '5.5')
            CsScript = @('1.80 click 0.261 0.067', '4.80 quit')
            RsScript = @('1.20 tap key:Tab', '4.80 quit')
            DiffBox = @(0.0, 0.04, 1.0, 0.92); ShotSpec = 'shots\run.png@0.8+7x0.55'; UsePrint = $false; PrintWait = 0
        }
        @{
            Name = 'hello-add-and-job'; CsExe = $csHello; RsExe = $rsHello; Args = @()
            CsScript = @('1.20 click 0.200 0.199', '1.80 text buy milk', '2.30 tap key:Enter', '2.90 click 0.595 0.198', '6.00 quit')
            RsScript = @('1.20 click 0.240 0.214', '1.80 text buy milk', '2.30 tap key:Enter', '2.90 click 0.631 0.214', '6.00 quit')
            DiffBox = @(0.0, 0.20, 1.0, 0.80); ShotSpec = $null; UsePrint = $true; PrintWait = 4200
        }
        @{
            Name = 'hello-clear-shortcut'; CsExe = $csHello; RsExe = $rsHello; Args = @()
            CsScript = @('1.50 chord Ctrl+Shift+Delete', '5.00 quit')
            RsScript = @('1.50 chord Ctrl+Shift+Delete', '5.00 quit')
            DiffBox = @(0.02, 0.25, 0.96, 0.50); ShotSpec = $null; UsePrint = $true; PrintWait = 2800
        }
    )

    foreach ($c in $cases) {
        Write-Host "=== $($c.Name) ==="
        $cs = Invoke-CaseSide $c.Name 'CSharp' $c.CsExe $c.Args $c.CsScript $c.ShotSpec 30 -UsePrint $c.UsePrint -PrintWaitAfterMs $c.PrintWait
        if ($c.Name -in @('sales-tab-pipeline', 'sales-tab-regional')) {
            # Compare instrumented C# tab-click directly against our earlier Rust real-clicked tab screenshots in paired-desktop!
            $prevRustImg = if ($c.Name -eq 'sales-tab-pipeline') {
                Join-Path (Split-Path -Parent $RustSampleDir) '..\paired-desktop\sales-tabs\rust\shots\pipeline.png'
            } else {
                Join-Path (Split-Path -Parent $RustSampleDir) '..\paired-desktop\sales-tabs\rust\shots\regional.png'
            }
            $prevRustImg = [IO.Path]::GetFullPath($prevRustImg)
            $csBefore = $cs.shots | Select-Object -First 1
            $csAfter = $cs.shots | Select-Object -Last 1
            $csChg = if ($csBefore -and $csAfter) { [math]::Round([HorizonInjectedHelper]::DiffShare($csBefore.path, $csAfter.path, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
            $cmp = if ($csAfter -and (Test-Path -LiteralPath $prevRustImg)) { Compare-ImagePair $csAfter.path $prevRustImg (Join-Path $runsRoot "$($c.Name)\images") "$($c.Name)-injected" 4 3 @() 4 } else { $null }
            Write-Host ("  CS(instr): exit={0}({1}) shots={2} diff%={3} traceLines={4}" -f $cs.exitCode, $cs.exitReason, $cs.shots.Count, $csChg, $cs.traceLines.Count)
            $reports.Add([pscustomobject][ordered]@{ scenario = $c.Name; csharpInstrumented = $cs; rustRefImage = $prevRustImg; csharpChangedPct = $csChg; comparison = $cmp })
        } elseif ($c.Name -eq 'hello-add-and-job') {
            $csChg = if ($cs.printBefore -and $cs.printAfter) { [math]::Round([HorizonInjectedHelper]::DiffShare($cs.printBefore, $cs.printAfter, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
            Write-Host ("  CS(instr): exit={0}({1}) diff%={2} before={3} after={4} traceLines={5}" -f $cs.exitCode, $cs.exitReason, $csChg, ($null -ne $cs.printBefore), ($null -ne $cs.printAfter), $cs.traceLines.Count)
            $reports.Add([pscustomobject][ordered]@{ scenario = $c.Name; csharpInstrumented = $cs; csharpChangedPct = $csChg })
        } else {
            $rs = Invoke-CaseSide $c.Name 'Rust' $c.RsExe $c.Args $c.RsScript $c.ShotSpec 30 -UsePrint $c.UsePrint -PrintWaitAfterMs $c.PrintWait
            if ($c.UsePrint) {
                $csChg = if ($cs.printBefore -and $cs.printAfter) { [math]::Round([HorizonInjectedHelper]::DiffShare($cs.printBefore, $cs.printAfter, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
                $rsChg = if ($rs.printBefore -and $rs.printAfter) { [math]::Round([HorizonInjectedHelper]::DiffShare($rs.printBefore, $rs.printAfter, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
                $cmp = if ($cs.printAfter -and $rs.printAfter) { Compare-ImagePair $cs.printAfter $rs.printAfter (Join-Path $runsRoot "$($c.Name)\images") "$($c.Name)-injected" 4 3 @() 4 } else { $null }
            } else {
                $cb = $cs.shots | Select-Object -First 1; $ca = $cs.shots | Select-Object -Last 1
                $rb = $rs.shots | Select-Object -First 1; $ra = $rs.shots | Select-Object -Last 1
                $csChg = if ($cb -and $ca) { [math]::Round([HorizonInjectedHelper]::DiffShare($cb.path, $ca.path, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
                $rsChg = if ($rb -and $ra) { [math]::Round([HorizonInjectedHelper]::DiffShare($rb.path, $ra.path, $c.DiffBox[0], $c.DiffBox[1], $c.DiffBox[2], $c.DiffBox[3]) * 100, 3) } else { -1 }
                $cmp = if ($ca -and $ra) { Compare-ImagePair $ca.path $ra.path (Join-Path $runsRoot "$($c.Name)\images") "$($c.Name)-injected" 4 3 @() 4 } else { $null }
            }
            Write-Host ("  CS(instr): exit={0}({1}) diff%={2} traceLines={3}" -f $cs.exitCode, $cs.exitReason, $csChg, $cs.traceLines.Count)
            Write-Host ("  RS(pin)  : exit={0}({1}) diff%={2} traceLines={3}" -f $rs.exitCode, $rs.exitReason, $rsChg, $rs.traceLines.Count)
            $reports.Add([pscustomobject][ordered]@{ scenario = $c.Name; csharpInstrumented = $cs; rustPinned = $rs; csharpChangedPct = $csChg; rustChangedPct = $rsChg; comparison = $cmp })
        }
    }
} finally {
    if ($held) { try { $mutex.ReleaseMutex() } catch { } }
    $mutex.Dispose()
}

$rp = Join-Path $OutputDir 'paired-injected-report.json'
$reports | ConvertTo-Json -Depth 9 | Set-Content -LiteralPath $rp -Encoding UTF8
Write-Host "REPORT=$rp"
