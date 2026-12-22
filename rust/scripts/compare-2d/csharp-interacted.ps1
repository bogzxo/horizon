# Reproducible interacted C# reference captures using ONLY official HORIZON_INPUT_SCRIPT and HORIZON_SCREENSHOT.
# ASCII only (Windows PowerShell 5.1 compatible).
#
# Safety & isolation:
# - Reuses preserved pinned Release binaries (no builds, no source patches, no global keyboard/mouse/focus/cursor APIs).
# - Every child process gets its own fresh C: directory with isolated APPDATA, LOCALAPPDATA, USERPROFILE, HOME, TEMP, TMP, and cwd.
# - Resets managed HORIZON_* and WGPU_* environment variables before setting per-run values.
# - Serializes all headed launches under Windows named mutex Local\HorizonPhase1LiveDesktop (bounded wait, released in finally).
# - Separates before and after frames explicitly and reports pixel diff share so stale frames are never confused with proven state.
# - Checks 4 GiB free physical and virtual memory before starting.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$CSharpSampleBinRoot,
    [Parameter(Mandatory = $true)]
    [string]$RustSampleDir,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir,
    [ValidateSet('bank-filter-credits', 'bank-filter-pending', 'hello-clear-shortcut', 'hello-run-job-script', 'sales-tabs-script', 'monitor-f3-script')]
    [string[]]$Scenario = @('bank-filter-credits', 'bank-filter-pending', 'hello-clear-shortcut', 'hello-run-job-script', 'sales-tabs-script', 'monitor-f3-script'),
    [ValidateRange(1, 600)]
    [int]$MutexWaitSeconds = 120
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $scriptDir 'lib.ps1')
. (Join-Path $scriptDir 'images.ps1')

if (-not ('HorizonScriptDiff' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;

public static class HorizonScriptDiff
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
            bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
        }
        return true;
    }

    public static bool HasNonBlackPixel(string path)
    {
        using (Bitmap bmp = new Bitmap(path))
        {
            int stepX = Math.Max(1, bmp.Width / 24);
            int stepY = Math.Max(1, bmp.Height / 16);
            for (int y = stepY; y < bmp.Height; y += stepY)
                for (int x = stepX; x < bmp.Width; x += stepX)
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
            {
                for (int x = x0; x < x1; x++)
                {
                    Color ca = a.GetPixel(x, y);
                    Color cb = b.GetPixel(x, y);
                    total++;
                    if (Math.Abs(ca.R - cb.R) + Math.Abs(ca.G - cb.G) + Math.Abs(ca.B - cb.B) > 24) diff++;
                }
            }
            return total > 0 ? (double)diff / total : 0.0;
        }
    }
}
'@
}

# 4 GiB memory preflight
$os = Get-CimInstance Win32_OperatingSystem
$freePhys = [math]::Round($os.FreePhysicalMemory / 1MB, 2)
$freeVirt = [math]::Round($os.FreeVirtualMemory / 1MB, 2)
Write-Host ("preflight memory: free physical={0} GiB, free virtual={1} GiB" -f $freePhys, $freeVirt)
if ($freePhys -lt 4.0 -or $freeVirt -lt 4.0) {
    Write-Host '[FAIL] free memory below 4 GiB; deferring runs'
    exit 2
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null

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

function Invoke-ScriptedRun {
    param(
        [string]$ScenarioName,
        [string]$Side,
        [string]$Exe,
        [string[]]$AppArgs,
        [string[]]$ScriptLines,
        [string]$ShotSpecRelative,
        [int]$TimeoutSec,
        [bool]$UsePrintWindowFallback = $false
    )
    if (-not (Test-Path -LiteralPath $Exe)) { throw "Missing executable: $Exe" }
    $binSha = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash
    $dir = Join-Path $OutputDir "$ScenarioName\$($Side.ToLowerInvariant())"
    foreach ($sub in 'state\Roaming', 'state\Local', 'state\Profile', 'shots') {
        New-Item -ItemType Directory -Force -Path (Join-Path $dir $sub) | Out-Null
    }
    $scriptPath = Join-Path $dir 'input.script'
    [IO.File]::WriteAllLines($scriptPath, [string[]]$ScriptLines, [Text.UTF8Encoding]::new($false))
    $stdout = Join-Path $dir 'stdout.log'
    $stderr = Join-Path $dir 'stderr.log'
    $shotSpec = if ($ShotSpecRelative) { Join-Path $dir $ShotSpecRelative } else { $null }

    $saved = @{}
    foreach ($n in $managedEnv) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, 'Process') }
    $p = $null
    $exitReason = 'unknown'
    $exitCode = $null
    $printBefore = $null
    $printAfter = $null
    try {
        foreach ($n in $managedEnv) { [Environment]::SetEnvironmentVariable($n, $null, 'Process') }
        [Environment]::SetEnvironmentVariable('APPDATA', (Join-Path $dir 'state\Roaming'), 'Process')
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', (Join-Path $dir 'state\Local'), 'Process')
        foreach ($n in 'USERPROFILE', 'HOME', 'TEMP', 'TMP') {
            [Environment]::SetEnvironmentVariable($n, (Join-Path $dir 'state\Profile'), 'Process')
        }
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
        if ($UsePrintWindowFallback) {
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $hwnd = [IntPtr]::Zero
            while ($sw.Elapsed.TotalSeconds -lt 15 -and -not $p.HasExited) {
                $hwnd = [HorizonScriptDiff]::FindWindow($p.Id)
                if ($hwnd -ne [IntPtr]::Zero) { break }
                Start-Sleep -Milliseconds 100
            }
            if ($hwnd -ne [IntPtr]::Zero) {
                $printBefore = Join-Path $dir 'shots\print_before.png'
                $gotBefore = $false
                $waitSw = [Diagnostics.Stopwatch]::StartNew()
                while ($waitSw.Elapsed.TotalSeconds -lt 6 -and -not $p.HasExited) {
                    if ([HorizonScriptDiff]::PrintOwned($hwnd, $p.Id, $printBefore) -and [HorizonScriptDiff]::HasNonBlackPixel($printBefore)) {
                        $gotBefore = $true
                        break
                    }
                    Start-Sleep -Milliseconds 150
                }
                if (-not $gotBefore) { $printBefore = $null }
                Start-Sleep -Milliseconds 2800
                $printAfter = Join-Path $dir 'shots\print_after.png'
                if (-not ([HorizonScriptDiff]::PrintOwned($hwnd, $p.Id, $printAfter) -and [HorizonScriptDiff]::HasNonBlackPixel($printAfter))) { $printAfter = $null }
                if (-not $p.HasExited) {
                    $sent = [HorizonScriptDiff]::CloseOwned($hwnd, $p.Id)
                    if ($sent -and $p.WaitForExit(10000)) { $exitReason = 'wm-close-clean' }
                    else { & taskkill.exe /PID $p.Id /T /F *> $null; $null = $p.WaitForExit(5000); $exitReason = 'wm-close-killed' }
                } else { $exitReason = 'script-exit' }
            } else {
                & taskkill.exe /PID $p.Id /T /F *> $null
                $null = $p.WaitForExit(5000)
                $exitReason = 'no-window-killed'
            }
        } else {
            if ($p.WaitForExit($TimeoutSec * 1000)) {
                $exitReason = 'self-exit'
            } else {
                $hwnd = [HorizonScriptDiff]::FindWindow($p.Id)
                if ($hwnd -ne [IntPtr]::Zero -and [HorizonScriptDiff]::CloseOwned($hwnd, $p.Id) -and $p.WaitForExit(8000)) {
                    $exitReason = 'timeout-wm-close'
                } else {
                    & taskkill.exe /PID $p.Id /T /F *> $null
                    $null = $p.WaitForExit(5000)
                    $exitReason = 'timeout-killed'
                }
            }
        }
        try { $exitCode = $p.ExitCode } catch { }
    } finally {
        if ($p -and -not $p.HasExited) { & taskkill.exe /PID $p.Id /T /F *> $null }
    }

    $shots = @(Get-ChildItem -LiteralPath (Join-Path $dir 'shots') -Filter 'run*.png' -File -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object {
        $pi = Read-PngInfo $_.FullName
        [pscustomobject][ordered]@{ name = $_.Name; path = $_.FullName; width = $pi.Width; height = $pi.Height; bytes = $pi.Bytes; sha256 = $pi.Sha256 }
    })
    $logText = (Read-LogText $stdout) + "`n" + (Read-LogText $stderr)
    $adapter = Get-AdapterInfo $logText $Side
    return [pscustomobject][ordered]@{
        scenario = $ScenarioName; side = $Side; exe = $Exe; exeSha256 = $binSha; dir = $dir
        scriptPath = $scriptPath; scriptLines = $ScriptLines
        adapterName = $adapter.Name; actualBackend = $adapter.Backend; adapterLine = $adapter.Line
        exitReason = $exitReason; exitCode = $exitCode
        shots = $shots; printBefore = $printBefore; printAfter = $printAfter
        stdoutLog = $stdout; stderrLog = $stderr
    }
}

$tabLines = { param([int]$Count, [double]$Start = 1.0, [double]$Step = 0.25)
    $lines = @()
    for ($i = 0; $i -lt $Count; $i++) {
        $t = [string]::Format([Globalization.CultureInfo]::InvariantCulture, '{0:0.00}', ($Start + $i * $Step))
        $lines += "$t tap key:Tab"
    }
    return $lines
}

$mutex = New-Object System.Threading.Mutex($false, 'Local\HorizonPhase1LiveDesktop')
$held = $false
$reports = New-Object System.Collections.Generic.List[object]

try {
    Write-Host "[wait] Local\HorizonPhase1LiveDesktop (up to $MutexWaitSeconds s)"
    try { $held = $mutex.WaitOne([TimeSpan]::FromSeconds($MutexWaitSeconds)) }
    catch [System.Threading.AbandonedMutexException] { $held = $true; Write-Host '[lock] acquired abandoned mutex' }
    if (-not $held) { Write-Host '[FAIL] mutex contention'; exit 4 }
    Write-Host '[lock] acquired'

    foreach ($sc in $Scenario) {
        Write-Host "=== $sc ==="
        $csExeBank = Join-Path $CSharpSampleBinRoot 'AcrylicBank\release\AcrylicBank.exe'
        $csExeSales = Join-Path $CSharpSampleBinRoot 'SalesDashboard\release\SalesDashboard.exe'
        $csExeHello = Join-Path $CSharpSampleBinRoot 'HelloDesktopApp\release\HelloDesktopApp.exe'
        $csExeMon = Join-Path $CSharpSampleBinRoot 'SystemMonitor\release\SystemMonitor.exe'
        $rsExeBank = Join-Path $RustSampleDir 'acrylic_bank.exe'

        switch ($sc) {
            'bank-filter-credits' {
                # Rust bank.hor tab order (observed in stderr trace): menu_bar(1), 5 nav(2..6), 3 backdrop(7..9), all(10), credits(11), debits(12), pending(13).
                # C# has focus=null at startup and UICompositor.Input.cs:136 gates Tab on (focus is not null), so C# Tab test proves whether script enters focus.
                $csLines = @(& $tabLines 10 1.2 0.22) + @('3.80 tap key:Enter', '7.00 quit')
                $rsLines = @(& $tabLines 11 1.2 0.20) + @('3.80 tap key:Enter', '7.00 quit')
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeBank @('--backdrop', 'none', '--quit-after', '7.5') $csLines 'shots\run.png@0.8+10x0.55' 30
                $rs = Invoke-ScriptedRun $sc 'Rust' $rsExeBank @('--backdrop', 'none', '--quit-after', '7.5') $rsLines 'shots\run.png@0.8+10x0.55' 30
                $csBefore = $cs.shots | Select-Object -First 1
                $csAfter = $cs.shots | Select-Object -Last 1
                $csChg = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.20, 0.27, 0.53, 0.62) * 100, 3) } else { -1 }
                $csFull = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.0, 0.0, 1.0, 0.96) * 100, 3) } else { -1 }
                $rsBefore = $rs.shots | Select-Object -First 1
                $rsAfter = $rs.shots | Select-Object -Last 1
                $rsChg = if ($rsBefore -and $rsAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($rsBefore.path, $rsAfter.path, 0.20, 0.27, 0.53, 0.62) * 100, 3) } else { -1 }
                $cmp = if ($csAfter -and $rsAfter) { Compare-ImagePair $csAfter.path $rsAfter.path (Join-Path $OutputDir "$sc\images") 'bank-credits-scripted' 4 3 @() 4 } else { $null }
                Write-Host ("  C#: exit={0}({1}) shots={2} tableDiff%={3} fullDiff%={4}" -f $cs.exitCode, $cs.exitReason, $cs.shots.Count, $csChg, $csFull)
                Write-Host ("  RS: exit={0}({1}) shots={2} tableDiff%={3}" -f $rs.exitCode, $rs.exitReason, $rs.shots.Count, $rsChg)
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; csharpTableChangedPct = $csChg; csharpFullChangedPct = $csFull; rustTableChangedPct = $rsChg; comparison = $cmp })
            }
            'bank-filter-pending' {
                $csLines = @(& $tabLines 12 1.2 0.20) + @('4.00 tap key:Enter', '7.00 quit')
                $rsLines = @(& $tabLines 13 1.2 0.18) + @('4.00 tap key:Enter', '7.00 quit')
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeBank @('--backdrop', 'none', '--quit-after', '7.5') $csLines 'shots\run.png@0.8+10x0.55' 30
                $rs = Invoke-ScriptedRun $sc 'Rust' $rsExeBank @('--backdrop', 'none', '--quit-after', '7.5') $rsLines 'shots\run.png@0.8+10x0.55' 30
                $csBefore = $cs.shots | Select-Object -First 1
                $csAfter = $cs.shots | Select-Object -Last 1
                $csChg = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.20, 0.27, 0.53, 0.62) * 100, 3) } else { -1 }
                $csFull = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.0, 0.0, 1.0, 0.96) * 100, 3) } else { -1 }
                $rsBefore = $rs.shots | Select-Object -First 1
                $rsAfter = $rs.shots | Select-Object -Last 1
                $rsChg = if ($rsBefore -and $rsAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($rsBefore.path, $rsAfter.path, 0.20, 0.27, 0.53, 0.62) * 100, 3) } else { -1 }
                $cmp = if ($csAfter -and $rsAfter) { Compare-ImagePair $csAfter.path $rsAfter.path (Join-Path $OutputDir "$sc\images") 'bank-pending-scripted' 4 3 @() 4 } else { $null }
                Write-Host ("  C#: exit={0}({1}) shots={2} tableDiff%={3} fullDiff%={4}" -f $cs.exitCode, $cs.exitReason, $cs.shots.Count, $csChg, $csFull)
                Write-Host ("  RS: exit={0}({1}) shots={2} tableDiff%={3}" -f $rs.exitCode, $rs.exitReason, $rs.shots.Count, $rsChg)
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; csharpTableChangedPct = $csChg; csharpFullChangedPct = $csFull; rustTableChangedPct = $rsChg; comparison = $cmp })
            }
            'hello-clear-shortcut' {
                # Tests whether official HORIZON_INPUT_SCRIPT chord Ctrl+Shift+Delete fires File->Clear in C# and Rust Application mode.
                $lines = @('1.50 chord Ctrl+Shift+Delete', '4.50 quit')
                $rsExeHello = Join-Path $RustSampleDir 'hello_desktop_app.exe'
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeHello @() $lines $null 20 -UsePrintWindowFallback $true
                $rs = Invoke-ScriptedRun $sc 'Rust' $rsExeHello @() $lines $null 20 -UsePrintWindowFallback $true
                $csChg = if ($cs.printBefore -and $cs.printAfter -and (Test-Path -LiteralPath $cs.printBefore) -and (Test-Path -LiteralPath $cs.printAfter)) { [math]::Round([HorizonScriptDiff]::DiffShare($cs.printBefore, $cs.printAfter, 0.02, 0.25, 0.96, 0.50) * 100, 3) } else { -1 }
                $rsChg = if ($rs.printBefore -and $rs.printAfter -and (Test-Path -LiteralPath $rs.printBefore) -and (Test-Path -LiteralPath $rs.printAfter)) { [math]::Round([HorizonScriptDiff]::DiffShare($rs.printBefore, $rs.printAfter, 0.02, 0.25, 0.96, 0.50) * 100, 3) } else { -1 }
                $cmp = if ($cs.printAfter -and $rs.printAfter -and (Test-Path -LiteralPath $cs.printAfter) -and (Test-Path -LiteralPath $rs.printAfter)) { Compare-ImagePair $cs.printAfter $rs.printAfter (Join-Path $OutputDir "$sc\images") 'hello-clear-scripted' 4 3 @() 4 } else { $null }
                Write-Host ("  C#: exit={0}({1}) listDiff%={2} before={3} after={4}" -f $cs.exitCode, $cs.exitReason, $csChg, ($null -ne $cs.printBefore), ($null -ne $cs.printAfter))
                Write-Host ("  RS: exit={0}({1}) listDiff%={2} before={3} after={4}" -f $rs.exitCode, $rs.exitReason, $rsChg, ($null -ne $rs.printBefore), ($null -ne $rs.printAfter))
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; csharpListChangedPct = $csChg; rustListChangedPct = $rsChg; comparison = $cmp })
            }
            'hello-run-job-script' {
                $lines = @('1.20 tap key:Tab', '1.60 tap key:Tab', '2.00 tap key:Enter', '4.50 quit')
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeHello @() $lines $null 20 -UsePrintWindowFallback $true
                $chg = if ($cs.printBefore -and $cs.printAfter -and (Test-Path -LiteralPath $cs.printBefore) -and (Test-Path -LiteralPath $cs.printAfter)) { [math]::Round([HorizonScriptDiff]::DiffShare($cs.printBefore, $cs.printAfter, 0.0, 0.20, 1.0, 0.80) * 100, 3) } else { -1 }
                Write-Host ("  C#: exit={0}({1}) bodyDiff%={2} before={3} after={4}" -f $cs.exitCode, $cs.exitReason, $chg, ($null -ne $cs.printBefore), ($null -ne $cs.printAfter))
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; csharpBodyChangedPct = $chg })
            }
            'sales-tabs-script' {
                # Verify empirically that C# TabStrip ignores keyboard Tab/Right/Enter (not a TabStop)
                $lines = @('1.20 tap key:Tab', '1.70 tap key:Right', '2.20 tap key:Enter', '2.70 tap key:Right', '3.20 tap key:Space', '5.50 quit')
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeSales @('--backdrop', 'none', '--quit-after', '6.0') $lines 'shots\run.png@0.8+8x0.6' 30
                $csBefore = $cs.shots | Select-Object -First 1
                $csAfter = $cs.shots | Select-Object -Last 1
                $csChg = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.0, 0.0, 1.0, 0.96) * 100, 3) } else { -1 }
                Write-Host ("  C#: exit={0}({1}) shots={2} fullDiff%={3}" -f $cs.exitCode, $cs.exitReason, $cs.shots.Count, $csChg)
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; csharpChangedPct = $csChg })
            }
            'monitor-f3-script' {
                # Verify empirically that C# SystemMonitor has no PerformanceOverlay bound to F3
                $lines = @('1.50 tap key:F3', '2.50 tap key:F3', '3.50 tap key:F3', '5.50 quit')
                $cs = Invoke-ScriptedRun $sc 'CSharp' $csExeMon @('--backdrop', 'none', '--quit-after', '6.0') $lines 'shots\run.png@0.8+8x0.6' 30
                $csBefore = $cs.shots | Select-Object -First 1
                $csAfter = $cs.shots | Select-Object -Last 1
                $csChg = if ($csBefore -and $csAfter) { [math]::Round([HorizonScriptDiff]::DiffShare($csBefore.path, $csAfter.path, 0.65, 0.70, 0.35, 0.26) * 100, 3) } else { -1 }
                Write-Host ("  C#: exit={0}({1}) shots={2} overlayCornerDiff%={3}" -f $cs.exitCode, $cs.exitReason, $cs.shots.Count, $csChg)
                $reports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; csharpOverlayCornerDiffPct = $csChg })
            }
        }
    }
} finally {
    if ($held) { try { $mutex.ReleaseMutex() } catch { } }
    $mutex.Dispose()
}

$rp = Join-Path $OutputDir 'scripted-report.json'
$reports | ConvertTo-Json -Depth 9 | Set-Content -LiteralPath $rp -Encoding UTF8
Write-Host "REPORT=$rp"
