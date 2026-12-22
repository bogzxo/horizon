# Paired C# vs Rust 2D desktop sample comparison driver (correctness only).
# ASCII only (Windows PowerShell 5.1 compatible).
#
# Uses preserved isolated binary copies on C:, launches every child process in a fresh C: scratch folder with
# isolated APPDATA/LOCALAPPDATA/USERPROFILE/HOME/TEMP/TMP and cwd, resets managed HORIZON_* / WGPU_* vars,
# serializes all live window/GPU launches under Local\HorizonPhase1LiveDesktop (bounded wait, released in finally),
# sends ONLY programmatic window messages to its own owned PID/HWND (no SendInput, no global keyboard/mouse,
# no clipboard, no unrelated desktop/window captures), checks normal WM_CLOSE exit status 0, records both
# adapter identities and actual backends, and produces side-by-side + diff PNGs via images.ps1.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$RustSampleDir,
    [Parameter(Mandatory = $true)]
    [string]$CSharpSampleBinRoot,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir,
    [ValidateSet('hello-first-frame', 'hello-idle-wake', 'hello-resize', 'hello-clear-chord',
                 'bank-resize', 'bank-filters', 'sales-resize', 'sales-tabs',
                 'monitor-resize', 'monitor-overlay')]
    [string[]]$Scenario = @('hello-first-frame', 'hello-idle-wake', 'hello-resize', 'bank-resize', 'bank-filters', 'sales-resize', 'sales-tabs', 'monitor-resize', 'monitor-overlay'),
    [ValidateSet('dx12', 'vulkan', 'default', 'inherit')]
    [string]$RustBackend = 'dx12',
    [ValidateRange(1, 600)]
    [int]$MutexWaitSeconds = 120
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $scriptDir 'lib.ps1')
. (Join-Path $scriptDir 'images.ps1')

if (-not ('HorizonPairDriver' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public static class HorizonPairDriver
{
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct PROCESSENTRY32
    {
        public uint dwSize;
        public uint cntUsage;
        public uint th32ProcessID;
        public IntPtr th32DefaultHeapID;
        public uint th32ModuleID;
        public uint cntThreads;
        public uint th32ParentProcessID;
        public int pcPriClassBase;
        public uint dwFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string szExeFile;
    }

    delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);

    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc proc, IntPtr lParam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("kernel32.dll")] static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint pid);
    [DllImport("kernel32.dll")] static extern bool Process32First(IntPtr snap, ref PROCESSENTRY32 entry);
    [DllImport("kernel32.dll")] static extern bool Process32Next(IntPtr snap, ref PROCESSENTRY32 entry);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

    const uint WM_CLOSE = 0x0010;
    const uint WM_KEYDOWN = 0x0100;
    const uint WM_KEYUP = 0x0101;
    const uint WM_MOUSEMOVE = 0x0200;
    const uint WM_LBUTTONDOWN = 0x0201;
    const uint WM_LBUTTONUP = 0x0202;
    const uint WM_RBUTTONDOWN = 0x0204;
    const uint WM_RBUTTONUP = 0x0205;
    const uint SWP_NOZORDER = 0x0004;
    const uint SWP_NOACTIVATE = 0x0010;
    const uint SWP_NOMOVE = 0x0002;
    const uint SWP_ASYNCWINDOWPOS = 0x4000;

    static IntPtr EnterDpi()
    {
        try
        {
            IntPtr old = SetThreadDpiAwarenessContext(new IntPtr(-4));
            if (old != IntPtr.Zero) return old;
            return SetThreadDpiAwarenessContext(new IntPtr(-3));
        }
        catch (EntryPointNotFoundException) { return IntPtr.Zero; }
    }

    static void LeaveDpi(IntPtr old)
    {
        if (old == IntPtr.Zero) return;
        try { SetThreadDpiAwarenessContext(old); } catch (EntryPointNotFoundException) { }
    }

    public static int[] Owned(int rootPid)
    {
        HashSet<uint> owned = new HashSet<uint>();
        owned.Add((uint)rootPid);
        List<uint[]> pairs = new List<uint[]>();
        IntPtr snap = CreateToolhelp32Snapshot(0x2, 0);
        if (snap != new IntPtr(-1))
        {
            PROCESSENTRY32 e = new PROCESSENTRY32();
            e.dwSize = (uint)Marshal.SizeOf(typeof(PROCESSENTRY32));
            if (Process32First(snap, ref e))
            {
                do { pairs.Add(new uint[] { e.th32ProcessID, e.th32ParentProcessID }); }
                while (Process32Next(snap, ref e));
            }
            CloseHandle(snap);
        }
        bool grew = true;
        while (grew)
        {
            grew = false;
            foreach (uint[] p in pairs)
                if (owned.Contains(p[1]) && owned.Add(p[0])) grew = true;
        }
        int[] res = new int[owned.Count];
        int i = 0;
        foreach (uint pid in owned) res[i++] = (int)pid;
        return res;
    }

    static bool Mine(IntPtr hwnd, int rootPid)
    {
        if (hwnd == IntPtr.Zero || !IsWindow(hwnd)) return false;
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        int[] owned = Owned(rootPid);
        for (int i = 0; i < owned.Length; i++) if ((uint)owned[i] == pid) return true;
        return false;
    }

    public static IntPtr[] WindowsOf(int rootPid)
    {
        int[] owned = Owned(rootPid);
        HashSet<uint> set = new HashSet<uint>();
        foreach (int p in owned) set.Add((uint)p);
        List<IntPtr> found = new List<IntPtr>();
        EnumWindowsProc proc = delegate(IntPtr h, IntPtr l)
        {
            if (!IsWindowVisible(h)) return true;
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (!set.Contains(pid)) return true;
            RECT r;
            if (!GetClientRect(h, out r)) return true;
            if (r.Right - r.Left <= 0 || r.Bottom - r.Top <= 0) return true;
            found.Add(h);
            return true;
        };
        EnumWindows(proc, IntPtr.Zero);
        GC.KeepAlive(proc);
        return found.ToArray();
    }

    public static string TitleOf(IntPtr hwnd, int rootPid)
    {
        if (!Mine(hwnd, rootPid)) return "";
        StringBuilder sb = new StringBuilder(512);
        GetWindowText(hwnd, sb, sb.Capacity);
        return sb.ToString();
    }

    public static int[] ClientSize(IntPtr hwnd, int rootPid)
    {
        if (!Mine(hwnd, rootPid)) return null;
        IntPtr old = EnterDpi();
        try
        {
            RECT r;
            if (!GetClientRect(hwnd, out r)) return null;
            return new int[] { r.Right - r.Left, r.Bottom - r.Top };
        }
        finally { LeaveDpi(old); }
    }

    public static bool Click(IntPtr hwnd, int rootPid, int x, int y, int settleMs, int holdMs)
    {
        IntPtr at = new IntPtr(((y & 0xFFFF) << 16) | (x & 0xFFFF));
        if (!Mine(hwnd, rootPid) || !PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, at)) return false;
        System.Threading.Thread.Sleep(settleMs);
        if (!Mine(hwnd, rootPid) || !PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, at)
            || !PostMessage(hwnd, WM_LBUTTONDOWN, new IntPtr(1), at)) return false;
        System.Threading.Thread.Sleep(holdMs);
        return Mine(hwnd, rootPid) && PostMessage(hwnd, WM_MOUSEMOVE, new IntPtr(1), at)
            && PostMessage(hwnd, WM_LBUTTONUP, IntPtr.Zero, at);
    }

    static IntPtr KeyParam(uint vk, bool up)
    {
        uint scan = MapVirtualKey(vk, 0);
        long l = 1 | ((long)scan << 16);
        if (up) l |= (1L << 30) | (1L << 31);
        return new IntPtr(l);
    }

    public static bool Key(IntPtr hwnd, int rootPid, uint vk)
    {
        if (!Mine(hwnd, rootPid)) return false;
        if (!PostMessage(hwnd, WM_KEYDOWN, new IntPtr(vk), KeyParam(vk, false))) return false;
        System.Threading.Thread.Sleep(50);
        return Mine(hwnd, rootPid) && PostMessage(hwnd, WM_KEYUP, new IntPtr(vk), KeyParam(vk, true));
    }

    public static bool Resize(IntPtr hwnd, int rootPid, int clientW, int clientH)
    {
        if (!Mine(hwnd, rootPid)) return false;
        IntPtr old = EnterDpi();
        try
        {
            RECT c, o;
            if (!GetClientRect(hwnd, out c) || !GetWindowRect(hwnd, out o)) return false;
            int w = (o.Right - o.Left) - (c.Right - c.Left) + clientW;
            int h = (o.Bottom - o.Top) - (c.Bottom - c.Top) + clientH;
            return SetWindowPos(hwnd, IntPtr.Zero, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_ASYNCWINDOWPOS);
        }
        finally { LeaveDpi(old); }
    }

    public static bool Close(IntPtr hwnd, int rootPid)
    {
        if (!Mine(hwnd, rootPid)) return false;
        return PostMessage(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }

    public static bool Print(IntPtr hwnd, int rootPid, string path)
    {
        if (!Mine(hwnd, rootPid)) return false;
        IntPtr old = EnterDpi();
        try
        {
            RECT c;
            if (!GetClientRect(hwnd, out c)) return false;
            int w = c.Right - c.Left, h = c.Bottom - c.Top;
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
        finally { LeaveDpi(old); }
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

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$managedEnv = @('WGPU_BACKEND', 'HORIZON_GPU_TEST', 'HORIZON_DESKTOP_TRACE',
    'HORIZON_QUIT_AFTER', 'HORIZON_VSYNC', 'HORIZON_LOG_LOOPS', 'HORIZON_SCREENSHOT', 'HORIZON_INPUT_SCRIPT',
    'HORIZON_AUDIO', 'HORIZON_EDITOR_BRIDGE',
    'APPDATA', 'LOCALAPPDATA', 'USERPROFILE', 'HOME', 'TEMP', 'TMP')

$sampleMap = @{
    'hello'   = @{ Rs = 'hello_desktop_app.exe'; Cs = 'HelloDesktopApp\release\HelloDesktopApp.exe'; Title = 'Hello Horizon.UI' }
    'bank'    = @{ Rs = 'acrylic_bank.exe';      Cs = 'AcrylicBank\release\AcrylicBank.exe';         Title = 'Meridian Private Bank' }
    'sales'   = @{ Rs = 'sales_dashboard.exe';   Cs = 'SalesDashboard\release\SalesDashboard.exe';   Title = 'Northstar Revenue Ops' }
    'monitor' = @{ Rs = 'system_monitor.exe';    Cs = 'SystemMonitor\release\SystemMonitor.exe';     Title = 'Pulse System Monitor' }
}

function Get-AdapterInfo([string]$Text, [string]$Side) {
    if ($Side -eq 'Rust') {
        $m = [regex]::Match($Text, 'HORIZON_GPU_DEVICE\s+name="(?<name>[^"]*)"\s+backend=(?<backend>\S+)\s+type=(?<type>\S+)')
        if ($m.Success) { return [pscustomobject]@{ Line = $m.Value; Name = $m.Groups['name'].Value; Backend = $m.Groups['backend'].Value; Type = $m.Groups['type'].Value } }
    } else {
        $m = [regex]::Match($Text, '\[Graphics\]\s+(?<backend>Vulkan\s+[\d.]+|DirectX\s+[\d.]+|D3D\d+\s*[\d.]*|OpenGL\s+[\d.]+)\s+on\s+(?<name>[^\r\n(]+)(?:\s*\((?<driver>[^)]*)\))?')
        if ($m.Success) { return [pscustomobject]@{ Line = $m.Value; Name = $m.Groups['name'].Value.Trim(); Backend = $m.Groups['backend'].Value; Type = 'GraphicsLog' } }
    }
    return [pscustomobject]@{ Line = ''; Name = $null; Backend = $null; Type = $null }
}

function Start-IsolatedApp([string]$Side, [string]$Exe, [string[]]$AppArgs, [string]$Dir, [string]$ShotSpec, [string]$InputScriptPath) {
    foreach ($sub in 'state\Roaming', 'state\Local', 'state\Profile', 'shots') {
        New-Item -ItemType Directory -Force -Path (Join-Path $Dir $sub) | Out-Null
    }
    $stdout = Join-Path $Dir 'stdout.log'
    $stderr = Join-Path $Dir 'stderr.log'
    $saved = @{}
    foreach ($n in $managedEnv) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, 'Process') }
    try {
        foreach ($n in $managedEnv) { [Environment]::SetEnvironmentVariable($n, $null, 'Process') }
        [Environment]::SetEnvironmentVariable('APPDATA', (Join-Path $Dir 'state\Roaming'), 'Process')
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', (Join-Path $Dir 'state\Local'), 'Process')
        foreach ($n in 'USERPROFILE', 'HOME', 'TEMP', 'TMP') {
            [Environment]::SetEnvironmentVariable($n, (Join-Path $Dir 'state\Profile'), 'Process')
        }
        [Environment]::SetEnvironmentVariable('HORIZON_AUDIO', 'off', 'Process')
        [Environment]::SetEnvironmentVariable('HORIZON_DESKTOP_TRACE', '1', 'Process')
        if ($Side -eq 'Rust' -and $RustBackend -ne 'inherit') {
            [Environment]::SetEnvironmentVariable('HORIZON_GPU_TEST', '1', 'Process')
            if ($RustBackend -ne 'default') { [Environment]::SetEnvironmentVariable('WGPU_BACKEND', $RustBackend, 'Process') }
        }
        if ($ShotSpec) { [Environment]::SetEnvironmentVariable('HORIZON_SCREENSHOT', $ShotSpec, 'Process') }
        if ($InputScriptPath) { [Environment]::SetEnvironmentVariable('HORIZON_INPUT_SCRIPT', $InputScriptPath, 'Process') }
        $start = @{ FilePath = $Exe; WorkingDirectory = $Dir; PassThru = $true; RedirectStandardOutput = $stdout; RedirectStandardError = $stderr }
        if ($AppArgs.Count -gt 0) { $start['ArgumentList'] = $AppArgs }
        $p = Start-Process @start
        $null = $p.Handle
        return [pscustomobject]@{ Process = $p; Dir = $Dir; Stdout = $stdout; Stderr = $stderr; StartedUtc = (Get-Date).ToUniversalTime() }
    } finally {
        foreach ($n in $managedEnv) { [Environment]::SetEnvironmentVariable($n, $saved[$n], 'Process') }
    }
}

function Wait-Window([int]$RootPid, [string]$ExpectedTitle, [double]$TimeoutSec = 30) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $TimeoutSec) {
        $wins = @([HorizonPairDriver]::WindowsOf($RootPid))
        foreach ($w in $wins) {
            $t = [HorizonPairDriver]::TitleOf($w, $RootPid)
            $sz = [HorizonPairDriver]::ClientSize($w, $RootPid)
            if ($sz -and $sz[0] -gt 0 -and $sz[1] -gt 0 -and (-not $ExpectedTitle -or $t -eq $ExpectedTitle)) {
                return [pscustomobject]@{ Hwnd = $w; Title = $t; Width = $sz[0]; Height = $sz[1] }
            }
        }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

function Close-OwnedApp($Run, [IntPtr]$Hwnd, [int]$GraceSec = 10) {
    $reason = 'unknown'
    $exitCode = $null
    if ($Run.Process.HasExited) {
        $reason = 'exited-before-close'
    } elseif ($Hwnd -ne [IntPtr]::Zero) {
        $sent = [HorizonPairDriver]::Close($Hwnd, $Run.Process.Id)
        if ($sent -and $Run.Process.WaitForExit($GraceSec * 1000)) {
            $reason = 'wm-close-clean'
        } else {
            & taskkill.exe /PID $Run.Process.Id /T /F *> $null
            $null = $Run.Process.WaitForExit(5000)
            $reason = if ($sent) { 'wm-close-timeout-killed' } else { 'wm-close-rejected-killed' }
        }
    } else {
        & taskkill.exe /PID $Run.Process.Id /T /F *> $null
        $null = $Run.Process.WaitForExit(5000)
        $reason = 'no-window-killed'
    }
    try { $exitCode = $Run.Process.ExitCode } catch { }
    return [pscustomobject]@{ Reason = $reason; ExitCode = $exitCode }
}

function Invoke-SideRun([string]$ScenarioName, [string]$AppKey, [string]$Side, [string[]]$AppArgs, [scriptblock]$Body, [bool]$UseEarlyShot = $false) {
    $info = $sampleMap[$AppKey]
    $exe = if ($Side -eq 'Rust') { Join-Path $RustSampleDir $info.Rs } else { Join-Path $CSharpSampleBinRoot $info.Cs }
    if (-not (Test-Path -LiteralPath $exe)) { throw "Missing executable: $exe" }
    $dir = Join-Path $OutputDir "$ScenarioName\$($Side.ToLowerInvariant())"
    $shotSpec = if ($UseEarlyShot) { "$(Join-Path $dir 'shots\shot.png')@0.15" } else { $null }
    $run = Start-IsolatedApp $Side $exe $AppArgs $dir $shotSpec $null
    $win = $null
    $steps = [ordered]@{}
    $errMsg = $null
    try {
        $win = Wait-Window $run.Process.Id $info.Title 30
        if (-not $win) {
            $errMsg = 'window-not-found'
        } else {
            Start-Sleep -Milliseconds 1200
            if ($Body) {
                $res = & $Body $run $win $dir
                if ($res) { $steps = $res }
            }
        }
    } catch {
        $errMsg = $_.Exception.Message
    } finally {
        $hwnd = if ($win) { $win.Hwnd } else { [IntPtr]::Zero }
        $close = Close-OwnedApp $run $hwnd 10
    }
    $text = (Read-LogText $run.Stdout) + "`n" + (Read-LogText $run.Stderr)
    $adapter = Get-AdapterInfo $text $Side
    return [pscustomobject][ordered]@{
        scenario = $ScenarioName; side = $Side; exe = $exe; dir = $dir
        windowFound = ($null -ne $win)
        windowTitle = if ($win) { $win.Title } else { $null }
        initialSize = if ($win) { "$($win.Width)x$($win.Height)" } else { $null }
        requestedBackend = if ($Side -eq 'Rust') { $RustBackend } else { 'csharp-default' }
        actualBackend = $adapter.Backend; adapterName = $adapter.Name; adapterLine = $adapter.Line
        closeReason = $close.Reason; exitCode = $close.ExitCode
        error = $errMsg; steps = $steps
        stdoutLog = $run.Stdout; stderrLog = $run.Stderr
    }
}

$mutex = New-Object System.Threading.Mutex($false, 'Local\HorizonPhase1LiveDesktop')
$held = $false
$allReports = New-Object System.Collections.Generic.List[object]

try {
    Write-Host "[wait] Local\HorizonPhase1LiveDesktop (up to $MutexWaitSeconds s)"
    try { $held = $mutex.WaitOne([TimeSpan]::FromSeconds($MutexWaitSeconds)) }
    catch [System.Threading.AbandonedMutexException] { $held = $true; Write-Host '[lock] acquired abandoned mutex' }
    if (-not $held) { Write-Host '[FAIL] mutex contention'; exit 4 }
    Write-Host '[lock] Local\HorizonPhase1LiveDesktop acquired'

    foreach ($sc in $Scenario) {
        Write-Host "=== Scenario: $sc ==="
        $imgDir = Join-Path $OutputDir "$sc\images"
        $pairCmp = @()
        switch ($sc) {
            'hello-first-frame' {
                $cs = Invoke-SideRun $sc 'hello' 'CSharp' @() { param($run,$win,$dir)
                    $p = Join-Path $dir 'shots\print_init.png'
                    $ok = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $p)
                    @{ printInit = $ok; printPath = $p; shotPath = (Join-Path $dir 'shots\shot.png'); shotExists = (Test-Path -LiteralPath (Join-Path $dir 'shots\shot.png')) }
                } -UseEarlyShot $true
                $rs = Invoke-SideRun $sc 'hello' 'Rust' @() { param($run,$win,$dir)
                    $p = Join-Path $dir 'shots\print_init.png'
                    $ok = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $p)
                    @{ printInit = $ok; printPath = $p; shotPath = (Join-Path $dir 'shots\shot.png'); shotExists = (Test-Path -LiteralPath (Join-Path $dir 'shots\shot.png')) }
                } -UseEarlyShot $true
                if ($cs.steps.shotExists -and $rs.steps.shotExists) {
                    $pairCmp += (Compare-ImagePair $cs.steps.shotPath $rs.steps.shotPath $imgDir 'hello-shot015' 4 3 @() 4)
                }
                if ($cs.steps.printInit -and $rs.steps.printInit) {
                    $pairCmp += (Compare-ImagePair $cs.steps.printPath $rs.steps.printPath $imgDir 'hello-print' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'hello-idle-wake' {
                $body = { param($run,$win,$dir)
                    $before = Join-Path $dir 'shots\before.png'
                    $running = Join-Path $dir 'shots\running.png'
                    $after = Join-Path $dir 'shots\after.png'
                    $okB = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $before)
                    $cx = [int][Math]::Round(0.631 * $win.Width); $cy = [int][Math]::Round(0.214 * $win.Height)
                    $okClk = [HorizonPairDriver]::Click($win.Hwnd, $run.Process.Id, $cx, $cy, 100, 100)
                    Start-Sleep -Milliseconds 250
                    $okR = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $running)
                    Start-Sleep -Milliseconds 3200
                    $okA = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    $chgRun = if ($okB -and $okR) { [math]::Round([HorizonPairDriver]::DiffShare($before, $running, 0, 0.2, 1, 0.8) * 100, 3) } else { -1 }
                    $chgAfter = if ($okR -and $okA) { [math]::Round([HorizonPairDriver]::DiffShare($running, $after, 0, 0.2, 1, 0.8) * 100, 3) } else { -1 }
                    @{ clickOk = $okClk; clickPos = "$cx,$cy"; before = $before; running = $running; after = $after; runningPctChanged = $chgRun; afterWakePctChanged = $chgAfter }
                }
                $cs = Invoke-SideRun $sc 'hello' 'CSharp' @() $body
                $rs = Invoke-SideRun $sc 'hello' 'Rust' @() $body
                if ((Test-Path -LiteralPath $cs.steps.after) -and (Test-Path -LiteralPath $rs.steps.after)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'hello-wake-after' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'hello-resize' {
                $body = { param($run,$win,$dir)
                    $before = Join-Path $dir 'shots\before.png'
                    $after = Join-Path $dir 'shots\after_720x480.png'
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $before)
                    $okRz = [HorizonPairDriver]::Resize($win.Hwnd, $run.Process.Id, 720, 480)
                    Start-Sleep -Milliseconds 1200
                    $sz = [HorizonPairDriver]::ClientSize($win.Hwnd, $run.Process.Id)
                    $okA = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    @{ resizeOk = $okRz; finalSize = if ($sz) { "$($sz[0])x$($sz[1])" } else { $null }; after = $after; printAfterOk = $okA }
                }
                $cs = Invoke-SideRun $sc 'hello' 'CSharp' @() $body
                $rs = Invoke-SideRun $sc 'hello' 'Rust' @() $body
                if ($cs.steps.printAfterOk -and $rs.steps.printAfterOk) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'hello-720x480' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'bank-resize' {
                $body = { param($run,$win,$dir)
                    $after = Join-Path $dir 'shots\after_1100x700.png'
                    $okRz = [HorizonPairDriver]::Resize($win.Hwnd, $run.Process.Id, 1100, 700)
                    Start-Sleep -Milliseconds 1500
                    $sz = [HorizonPairDriver]::ClientSize($win.Hwnd, $run.Process.Id)
                    $okA = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    @{ resizeOk = $okRz; finalSize = if ($sz) { "$($sz[0])x$($sz[1])" } else { $null }; after = $after; printAfterOk = $okA }
                }
                $cs = Invoke-SideRun $sc 'bank' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'bank' 'Rust' @('--backdrop', 'none') $body
                if ($cs.steps.printAfterOk -and $rs.steps.printAfterOk) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'bank-1100x700' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'bank-filters' {
                $body = { param($run,$win,$dir)
                    $before = Join-Path $dir 'shots\before.png'
                    $credits = Join-Path $dir 'shots\credits.png'
                    $pending = Join-Path $dir 'shots\pending.png'
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $before)
                    $okC = [HorizonPairDriver]::Click($win.Hwnd, $run.Process.Id, [int][Math]::Round(0.424 * $win.Width), [int][Math]::Round(0.244 * $win.Height), 150, 150)
                    Start-Sleep -Milliseconds 1200
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $credits)
                    $okP = [HorizonPairDriver]::Click($win.Hwnd, $run.Process.Id, [int][Math]::Round(0.546 * $win.Width), [int][Math]::Round(0.244 * $win.Height), 150, 150)
                    Start-Sleep -Milliseconds 1200
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $pending)
                    $chgC = [math]::Round([HorizonPairDriver]::DiffShare($before, $credits, 0.20, 0.27, 0.53, 0.62) * 100, 3)
                    $chgP = [math]::Round([HorizonPairDriver]::DiffShare($credits, $pending, 0.20, 0.27, 0.53, 0.62) * 100, 3)
                    @{ clickCredits = $okC; clickPending = $okP; creditsPctChanged = $chgC; pendingPctChanged = $chgP; credits = $credits; pending = $pending }
                }
                $cs = Invoke-SideRun $sc 'bank' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'bank' 'Rust' @('--backdrop', 'none') $body
                if ((Test-Path -LiteralPath $cs.steps.credits) -and (Test-Path -LiteralPath $rs.steps.credits)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.credits $rs.steps.credits $imgDir 'bank-credits' 4 3 @() 4)
                }
                if ((Test-Path -LiteralPath $cs.steps.pending) -and (Test-Path -LiteralPath $rs.steps.pending)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.pending $rs.steps.pending $imgDir 'bank-pending' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'sales-resize' {
                $body = { param($run,$win,$dir)
                    $after = Join-Path $dir 'shots\after_1100x700.png'
                    $okRz = [HorizonPairDriver]::Resize($win.Hwnd, $run.Process.Id, 1100, 700)
                    Start-Sleep -Milliseconds 1500
                    $sz = [HorizonPairDriver]::ClientSize($win.Hwnd, $run.Process.Id)
                    $okA = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    @{ resizeOk = $okRz; finalSize = if ($sz) { "$($sz[0])x$($sz[1])" } else { $null }; after = $after; printAfterOk = $okA }
                }
                $cs = Invoke-SideRun $sc 'sales' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'sales' 'Rust' @('--backdrop', 'none') $body
                if ($cs.steps.printAfterOk -and $rs.steps.printAfterOk) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'sales-1100x700' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'sales-tabs' {
                $body = { param($run,$win,$dir)
                    $before = Join-Path $dir 'shots\before.png'
                    $pipe = Join-Path $dir 'shots\pipeline.png'
                    $reg = Join-Path $dir 'shots\regional.png'
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $before)
                    $okP = [HorizonPairDriver]::Click($win.Hwnd, $run.Process.Id, [int][Math]::Round(0.18 * $win.Width), [int][Math]::Round(0.068 * $win.Height), 150, 150)
                    Start-Sleep -Milliseconds 1200
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $pipe)
                    $okR = [HorizonPairDriver]::Click($win.Hwnd, $run.Process.Id, [int][Math]::Round(0.28 * $win.Width), [int][Math]::Round(0.068 * $win.Height), 150, 150)
                    Start-Sleep -Milliseconds 1200
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $reg)
                    $chgP = [math]::Round([HorizonPairDriver]::DiffShare($before, $pipe, 0, 0.1, 1, 0.8) * 100, 3)
                    $chgR = [math]::Round([HorizonPairDriver]::DiffShare($pipe, $reg, 0, 0.1, 1, 0.8) * 100, 3)
                    @{ clickPipeline = $okP; clickRegional = $okR; pipelinePctChanged = $chgP; regionalPctChanged = $chgR; pipeline = $pipe; regional = $reg }
                }
                $cs = Invoke-SideRun $sc 'sales' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'sales' 'Rust' @('--backdrop', 'none') $body
                if ((Test-Path -LiteralPath $cs.steps.pipeline) -and (Test-Path -LiteralPath $rs.steps.pipeline)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.pipeline $rs.steps.pipeline $imgDir 'sales-pipeline' 4 3 @() 4)
                }
                if ((Test-Path -LiteralPath $cs.steps.regional) -and (Test-Path -LiteralPath $rs.steps.regional)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.regional $rs.steps.regional $imgDir 'sales-regional' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'monitor-resize' {
                $body = { param($run,$win,$dir)
                    $after = Join-Path $dir 'shots\after_900x600.png'
                    $okRz = [HorizonPairDriver]::Resize($win.Hwnd, $run.Process.Id, 900, 600)
                    Start-Sleep -Milliseconds 1500
                    $sz = [HorizonPairDriver]::ClientSize($win.Hwnd, $run.Process.Id)
                    $okA = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    @{ resizeOk = $okRz; finalSize = if ($sz) { "$($sz[0])x$($sz[1])" } else { $null }; after = $after; printAfterOk = $okA }
                }
                $cs = Invoke-SideRun $sc 'monitor' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'monitor' 'Rust' @('--backdrop', 'none') $body
                if ($cs.steps.printAfterOk -and $rs.steps.printAfterOk) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'monitor-900x600' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
            'monitor-overlay' {
                $body = { param($run,$win,$dir)
                    $before = Join-Path $dir 'shots\before.png'
                    $after = Join-Path $dir 'shots\after_f3.png'
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $before)
                    $okK = [HorizonPairDriver]::Key($win.Hwnd, $run.Process.Id, 0x72) # VK_F3
                    Start-Sleep -Milliseconds 1200
                    $null = [HorizonPairDriver]::Print($win.Hwnd, $run.Process.Id, $after)
                    $chg = [math]::Round([HorizonPairDriver]::DiffShare($before, $after, 0.70, 0.78, 0.29, 0.18) * 100, 3)
                    @{ keyF3Ok = $okK; overlayPctChanged = $chg; after = $after }
                }
                $cs = Invoke-SideRun $sc 'monitor' 'CSharp' @('--backdrop', 'none') $body
                $rs = Invoke-SideRun $sc 'monitor' 'Rust' @('--backdrop', 'none') $body
                if ((Test-Path -LiteralPath $cs.steps.after) -and (Test-Path -LiteralPath $rs.steps.after)) {
                    $pairCmp += (Compare-ImagePair $cs.steps.after $rs.steps.after $imgDir 'monitor-f3' 4 3 @() 4)
                }
                $allReports.Add([pscustomobject][ordered]@{ scenario = $sc; csharp = $cs; rust = $rs; comparisons = $pairCmp })
            }
        }
        $last = $allReports[$allReports.Count - 1]
        Write-Host ("  C#: win={0} size={1} backend={2} adapter={3} exit={4} ({5})" -f $last.csharp.windowFound, $last.csharp.initialSize, $last.csharp.actualBackend, $last.csharp.adapterName, $last.csharp.exitCode, $last.csharp.closeReason)
        Write-Host ("  RS: win={0} size={1} backend={2} adapter={3} exit={4} ({5})" -f $last.rust.windowFound, $last.rust.initialSize, $last.rust.actualBackend, $last.rust.adapterName, $last.rust.exitCode, $last.rust.closeReason)
        foreach ($c in $last.comparisons) {
            Write-Host ("  DIFF {0}: compared={1} diff%={2} meanAbs={3} sideBySide={4}" -f $c.label, $c.compared, $c.differingPercent, $c.meanAbsDelta, $c.sideBySidePng)
        }
    }
} finally {
    if ($held) { try { $mutex.ReleaseMutex() } catch { } }
    $mutex.Dispose()
}

$reportPath = Join-Path $OutputDir 'paired-report.json'
$allReports | ConvertTo-Json -Depth 9 | Set-Content -LiteralPath $reportPath -Encoding UTF8
Write-Host "REPORT=$reportPath"
