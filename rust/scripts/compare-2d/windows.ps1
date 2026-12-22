# Window driver for scripts/compare-2d.ps1, dot-sourced by it. Nothing runs at load: functions and constants only.
# ASCII only (Windows PowerShell 5.1 reads a BOM-less file in the ANSI code page).
#
# What it may touch: top-level windows whose owner process is the process this run started, or a descendant of it.
# The owner set is rebuilt from parent ids every two seconds and handed to the native code, which checks the
# owner of the window again before every call. No title matching, no foreground change, no mouse or keyboard
# input, no SendInput, no window of any other process. The calls are SetWindowPos (size only, no activation,
# asynchronous so a hung target cannot block the runner) and PostMessage WM_CLOSE to that same window.
#
# What it measures: the window system's own report of the client size (GetClientRect), polled about every 100 ms.
# That is window feedback. It is not frame latency and nothing here calls it that.
#
# The native part is C# 5 on purpose: Windows PowerShell 5.1 compiles Add-Type with the .NET Framework compiler.

$script:WinDriverReady = $false
$script:WinDriverError = ''

$script:WinDriverSource = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class HorizonWin2D
{
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);

    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder text, int max);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    const uint GW_OWNER = 4;
    const uint SWP_NOMOVE = 0x0002;
    const uint SWP_NOZORDER = 0x0004;
    const uint SWP_NOACTIVATE = 0x0010;
    const uint SWP_NOOWNERZORDER = 0x0200;
    const uint SWP_ASYNCWINDOWPOS = 0x4000;
    const uint WM_CLOSE = 0x0010;

    // Per-monitor aware for the calling thread only, so sizes are physical pixels. Nothing outside this thread
    // and this process changes; the previous context is put back.
    static IntPtr EnterDpi(out bool ok)
    {
        ok = false;
        try
        {
            IntPtr old = SetThreadDpiAwarenessContext(new IntPtr(-4));
            if (old != IntPtr.Zero) { ok = true; return old; }
            old = SetThreadDpiAwarenessContext(new IntPtr(-3));
            if (old != IntPtr.Zero) { ok = true; return old; }
        }
        catch (EntryPointNotFoundException) { }
        catch (DllNotFoundException) { }
        return IntPtr.Zero;
    }

    static void LeaveDpi(IntPtr old)
    {
        if (old == IntPtr.Zero) return;
        try { SetThreadDpiAwarenessContext(old); } catch (EntryPointNotFoundException) { }
    }

    public static bool DpiAware()
    {
        bool ok;
        IntPtr old = EnterDpi(out ok);
        LeaveDpi(old);
        return ok;
    }

    static bool Owned(IntPtr hwnd, int[] pids)
    {
        if (hwnd == IntPtr.Zero || !IsWindow(hwnd)) return false;
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        for (int i = 0; i < pids.Length; i++) { if ((uint)pids[i] == pid) return true; }
        return false;
    }

    public static string ClassOf(long hwnd)
    {
        StringBuilder sb = new StringBuilder(256);
        int n = GetClassName(new IntPtr(hwnd), sb, sb.Capacity);
        return n > 0 ? sb.ToString() : "";
    }

    public static int OwnerPid(long hwnd)
    {
        uint pid;
        GetWindowThreadProcessId(new IntPtr(hwnd), out pid);
        return (int)pid;
    }

    // Visible, top-level, unowned windows of the given processes that have a client area. Console hosts are left out.
    public static long[] WindowsOf(int[] pids)
    {
        List<long> found = new List<long>();
        EnumProc proc = delegate(IntPtr hwnd, IntPtr lparam)
        {
            if (!Owned(hwnd, pids)) return true;
            if (!IsWindowVisible(hwnd)) return true;
            if (GetWindow(hwnd, GW_OWNER) != IntPtr.Zero) return true;
            string cls = ClassOf(hwnd.ToInt64());
            if (cls == "ConsoleWindowClass" || cls == "PseudoConsoleWindow" || cls == "CASCADIA_HOSTING_WINDOW_CLASS") return true;
            RECT r;
            if (!GetClientRect(hwnd, out r)) return true;
            if (r.Right - r.Left <= 0 || r.Bottom - r.Top <= 0) return true;
            found.Add(hwnd.ToInt64());
            return true;
        };
        EnumWindows(proc, IntPtr.Zero);
        GC.KeepAlive(proc);
        return found.ToArray();
    }

    // Client width and height in physical pixels, or null when the window is gone.
    public static int[] ClientSize(long hwnd)
    {
        bool ok;
        IntPtr old = EnterDpi(out ok);
        try
        {
            RECT r;
            if (!GetClientRect(new IntPtr(hwnd), out r)) return null;
            return new int[] { r.Right - r.Left, r.Bottom - r.Top };
        }
        finally { LeaveDpi(old); }
    }

    public static bool IsMinimizedOrMaximized(long hwnd)
    {
        return IsIconic(new IntPtr(hwnd)) || IsZoomed(new IntPtr(hwnd));
    }

    // Asks for a client size. The frame is measured from the window as it is now (window rect minus client rect),
    // so the borders of whatever style and scale the program chose are respected. Position, z-order and focus are kept.
    // Returns false without doing anything when the window is not owned by one of pids.
    public static bool SetClientSize(long hwnd, int[] pids, int width, int height)
    {
        IntPtr h = new IntPtr(hwnd);
        if (!Owned(h, pids)) return false;
        bool ok;
        IntPtr old = EnterDpi(out ok);
        try
        {
            RECT wr, cr;
            if (!GetWindowRect(h, out wr) || !GetClientRect(h, out cr)) return false;
            int frameW = (wr.Right - wr.Left) - (cr.Right - cr.Left);
            int frameH = (wr.Bottom - wr.Top) - (cr.Bottom - cr.Top);
            return SetWindowPos(h, IntPtr.Zero, 0, 0, width + frameW, height + frameH,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS);
        }
        finally { LeaveDpi(old); }
    }

    // The same request as the close button: the program decides what to do with it.
    public static bool RequestClose(long hwnd, int[] pids)
    {
        IntPtr h = new IntPtr(hwnd);
        if (!Owned(h, pids)) return false;
        return PostMessage(h, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }
}
'@

function Initialize-WindowDriver {
    if ($script:WinDriverReady) { return $true }
    try {
        if (-not ('HorizonWin2D' -as [type])) { Add-Type -TypeDefinition $script:WinDriverSource -Language CSharp -ErrorAction Stop }
        $script:WinDriverReady = $true
        return $true
    } catch {
        $script:WinDriverError = "the window driver did not compile or load: $($_.Exception.Message)"
        return $false
    }
}

# The process this run started plus its descendants. A child only counts when it started no earlier than its parent,
# so a reused process id cannot pull in a stranger. Returns an int[] that always holds at least the root.
function Get-OwnedPidSet([int]$RootPid) {
    $out = New-Object System.Collections.Generic.List[int]
    $out.Add($RootPid)
    try {
        $all = @(Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId, CreationDate -ErrorAction Stop)
    } catch { return [int[]]$out.ToArray() }
    $created = @{}
    foreach ($row in $all) { $created[[int]$row.ProcessId] = $row.CreationDate }
    $queue = New-Object System.Collections.Generic.Queue[int]
    $queue.Enqueue($RootPid)
    while ($queue.Count -gt 0) {
        $parent = $queue.Dequeue()
        $parentStart = $created[$parent]
        foreach ($row in $all) {
            if ([int]$row.ParentProcessId -ne $parent) { continue }
            $id = [int]$row.ProcessId
            if ($out.Contains($id)) { continue }
            if ($null -ne $parentStart -and $null -ne $row.CreationDate -and $row.CreationDate -lt $parentStart) { continue }
            $out.Add($id)
            $queue.Enqueue($id)
        }
    }
    return [int[]]$out.ToArray()
}

# ---- the scenario ------------------------------------------------------------------------------------------------------
# One state table drives one run. Phases, in order:
#   wait-window  look for exactly one eligible window of the owned processes (more than one, or none in time, is a failure)
#   idle0        leave the program alone; the loop log shows what it does with nothing asking it to draw
#   request      ask for the next client size
#   confirm      poll until the window system reports exactly that size (re-asks up to three times, then gives up)
#   settle       leave it alone again; the loop log shows what it does after the change
#   final        a last idle stretch, then the close request
#   closing      wait for the program to leave on its own; past the grace period the runner stops its own pid
# T is the runner's stopwatch in seconds from the start of the process.
function New-ResizeState($Cfg) {
    $tails = @()
    foreach ($p in @($Cfg.LogPaths)) { $tails += , @{ Path = [string]$p; Pos = [long]0; Rest = '' } }
    return @{
        Cfg = $Cfg; Phase = 'wait-window'; PhaseT = 0.0; Index = 0; Hwnd = [long]0; Pids = @(); PidsT = -10.0
        Events = (New-Object System.Collections.Generic.List[object])
        Lines = (New-Object System.Collections.Generic.List[object])
        Steps = (New-Object System.Collections.Generic.List[object])
        Tails = $tails; Stop = $false; StopReason = ''; Cur = $null; Hits = 0; Ambiguous = $false
        T0Utc = $null; WindowFoundT = $null; IdleStartT = $null; FirstRequestT = $null; FinalStartT = $null; CloseSentT = $null
        WindowClass = ''; WindowPid = 0; DpiAware = $null; InitialClient = $null; ClientAtClose = $null
    }
}

function Add-ResizeEvent($St, [double]$T, [string]$What, [string]$Detail) {
    $St.Events.Add([pscustomobject]@{ t = [math]::Round($T, 3); what = $What; detail = $Detail })
}

# Reads what the program printed since the last poll and stamps each loop line with the time it was seen here.
# The stamp is the arrival time at the runner (poll granularity plus whatever buffering the program does), not the
# time the engine measured; the evidence code allows for that.
function Read-ResizeLog($St, [double]$T) {
    foreach ($tail in $St.Tails) {
        if (-not (Test-Path -LiteralPath $tail.Path)) { continue }
        $fs = $null
        try {
            $fs = [System.IO.File]::Open($tail.Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, ([System.IO.FileShare]'ReadWrite, Delete'))
            if ($fs.Length -le $tail.Pos) { continue }
            [void]$fs.Seek($tail.Pos, [System.IO.SeekOrigin]::Begin)
            $buf = New-Object byte[] ([int]($fs.Length - $tail.Pos))
            $n = $fs.Read($buf, 0, $buf.Length)
            $tail.Pos += $n
            $text = $tail.Rest + $script:Utf8.GetString($buf, 0, $n)
        } catch { continue } finally { if ($fs) { $fs.Dispose() } }
        $pieces = $text -split "`n"
        $tail.Rest = $pieces[$pieces.Count - 1]
        for ($i = 0; $i -lt $pieces.Count - 1; $i++) {
            $line = ($pieces[$i] -replace "\x1b\[[0-9;]*[A-Za-z]", '').TrimEnd("`r")
            $m = $script:LoopRx.Match($line)
            if (-not $m.Success) { continue }
            $St.Lines.Add([pscustomobject]@{
                T = [math]::Round($T, 3); Loop = $m.Groups['loop'].Value.Trim()
                Rate = (ConvertTo-Double $m.Groups['rate'].Value); Ms = (ConvertTo-Double $m.Groups['ms'].Value); Worst = (ConvertTo-Double $m.Groups['worst'].Value) })
        }
    }
}

function Step-ResizeDriver($St, $Proc, [double]$T) {
    $cfg = $St.Cfg
    if ($null -eq $St.T0Utc) { $St.T0Utc = [DateTime]::UtcNow.AddSeconds(-$T) }
    Read-ResizeLog $St $T
    if (($T - $St.PidsT) -ge 2.0) { $St.Pids = [int[]](Get-OwnedPidSet $Proc.Id); $St.PidsT = $T }
    $pids = [int[]]$St.Pids
    $phase = $St.Phase

    if ($phase -eq 'wait-window') {
        $found = @([HorizonWin2D]::WindowsOf($pids))
        if ($found.Count -eq 1) { $St.Hits++ } else { $St.Hits = 0; if ($found.Count -gt 1) { $St.Ambiguous = $true } }
        if ($St.Hits -ge 2) {
            $St.Hwnd = [long]$found[0]
            $St.WindowClass = [HorizonWin2D]::ClassOf($St.Hwnd)
            $St.WindowPid = [HorizonWin2D]::OwnerPid($St.Hwnd)
            $St.DpiAware = [HorizonWin2D]::DpiAware()
            $sz = [HorizonWin2D]::ClientSize($St.Hwnd)
            if ($null -ne $sz) { $St.InitialClient = "$($sz[0])x$($sz[1])" }
            $St.WindowFoundT = $T; $St.IdleStartT = $T; $St.PhaseT = $T; $St.Phase = 'idle0'
            Add-ResizeEvent $St $T 'window-found' "pid $($St.WindowPid), class $($St.WindowClass), client $($St.InitialClient), per-monitor DPI context set: $($St.DpiAware)"
        } elseif ($T -ge $cfg.WaitWindowSec) {
            $St.Stop = $true
            if ($St.Ambiguous) { $St.StopReason = 'ambiguous-window' } else { $St.StopReason = 'no-window' }
            Add-ResizeEvent $St $T $St.StopReason "after $([math]::Round($T, 1)) s, owned pids: $($pids -join ',')"
        }
        return
    }

    if ($phase -eq 'closing') {
        if (($T - $St.CloseSentT) -ge $cfg.CloseGraceSec) {
            $St.Stop = $true; $St.StopReason = 'close-ignored'
            Add-ResizeEvent $St $T 'close-ignored' "still running $($cfg.CloseGraceSec) s after the close request; the runner stops its own pid"
        }
        return
    }

    # every later phase needs the window to be there, and to be a plain restored window
    $sizeNow = [HorizonWin2D]::ClientSize($St.Hwnd)
    if ($null -eq $sizeNow -or ($St.Pids -notcontains [HorizonWin2D]::OwnerPid($St.Hwnd))) {
        $St.Stop = $true; $St.StopReason = 'window-lost'
        Add-ResizeEvent $St $T 'window-lost' "phase $phase"
        return
    }
    if ($phase -ne 'final' -and [HorizonWin2D]::IsMinimizedOrMaximized($St.Hwnd)) {
        $St.Stop = $true; $St.StopReason = 'window-state'
        Add-ResizeEvent $St $T 'window-state' 'the window is minimized or maximized; the driver does not change that'
        return
    }

    if ($phase -eq 'idle0') {
        if (($T - $St.PhaseT) -ge $cfg.IdleSec) { $St.Phase = 'request' }
        return
    }

    if ($phase -eq 'request') {
        $size = $cfg.Sizes[$St.Index]
        $St.Cur = @{ Index = $St.Index; Width = [int]$size[0]; Height = [int]$size[1]; RequestedT = $T; LastAttemptT = $T; Attempts = 1
            Confirmed = $false; ConfirmT = $null; ConfirmSec = $null; EndT = $null; Client = $null; ClientBefore = "$($sizeNow[0])x$($sizeNow[1])" }
        if ($null -eq $St.FirstRequestT) { $St.FirstRequestT = $T }
        $ok = [HorizonWin2D]::SetClientSize($St.Hwnd, $pids, $St.Cur.Width, $St.Cur.Height)
        Add-ResizeEvent $St $T 'request' "step $($St.Index + 1): client $($St.Cur.ClientBefore) -> $($St.Cur.Width)x$($St.Cur.Height), SetWindowPos accepted: $ok"
        $St.Phase = 'confirm'
        return
    }

    if ($phase -eq 'confirm') {
        $cur = $St.Cur
        if ($sizeNow[0] -eq $cur.Width -and $sizeNow[1] -eq $cur.Height) {
            $cur.Confirmed = $true; $cur.ConfirmT = $T; $cur.ConfirmSec = [math]::Round($T - $cur.RequestedT, 3); $cur.Client = "$($sizeNow[0])x$($sizeNow[1])"
            Add-ResizeEvent $St $T 'confirmed' "step $($St.Index + 1): window reports $($cur.Client) after $($cur.ConfirmSec) s, $($cur.Attempts) request(s)"
            $St.Phase = 'settle'; $St.PhaseT = $T
        } elseif (($T - $cur.LastAttemptT) -ge 1.0 -and $cur.Attempts -lt 3 -and ($T - $cur.RequestedT) -lt $cfg.ConfirmSec) {
            $cur.Attempts++; $cur.LastAttemptT = $T
            [void][HorizonWin2D]::SetClientSize($St.Hwnd, $pids, $cur.Width, $cur.Height)
            Add-ResizeEvent $St $T 'request-again' "step $($St.Index + 1): window still reports $($sizeNow[0])x$($sizeNow[1]), attempt $($cur.Attempts)"
        } elseif (($T - $cur.RequestedT) -ge $cfg.ConfirmSec) {
            $cur.Client = "$($sizeNow[0])x$($sizeNow[1])"; $cur.EndT = $T
            Add-ResizeEvent $St $T 'unconfirmed' "step $($St.Index + 1): asked for $($cur.Width)x$($cur.Height), window reports $($cur.Client) after $($cfg.ConfirmSec) s"
            $St.Steps.Add([pscustomobject]$cur)
            $St.Index++
            if ($St.Index -lt $cfg.Sizes.Count) { $St.Phase = 'request' } else { $St.Phase = 'final'; $St.PhaseT = $T; $St.FinalStartT = $T }
        }
        return
    }

    if ($phase -eq 'settle') {
        if (($T - $St.PhaseT) -ge $cfg.SettleSec) {
            $St.Cur.EndT = $T
            $St.Steps.Add([pscustomobject]$St.Cur)
            $St.Index++
            if ($St.Index -lt $cfg.Sizes.Count) { $St.Phase = 'request' } else { $St.Phase = 'final'; $St.PhaseT = $T; $St.FinalStartT = $T }
        }
        return
    }

    if ($phase -eq 'final') {
        if (($T - $St.PhaseT) -ge $cfg.FinalIdleSec) {
            $St.ClientAtClose = "$($sizeNow[0])x$($sizeNow[1])"
            $sent = [HorizonWin2D]::RequestClose($St.Hwnd, $pids)
            $St.CloseSentT = $T; $St.Phase = 'closing'
            Add-ResizeEvent $St $T 'close-request' "WM_CLOSE posted to the run's own window: $sent"
        }
        return
    }
}

# ---- evidence ----------------------------------------------------------------------------------------------------------
# Render lines whose whole interval lies inside [From, To]. A line stamped at T covers roughly [T - interval, T]; the
# tolerance covers poll granularity and program-side buffering, so an interval that might include the neighbouring
# phase is left out rather than counted.
function Select-ResizeIntervals($Lines, [double]$From, [double]$To, [double]$Interval, [double]$Tolerance) {
    return @($Lines | Where-Object { ($_.T - $Interval - $Tolerance) -ge $From -and $_.T -le $To })
}

function Get-ResizeGroup($Render, $Arrived, [double]$From, [double]$To, [double]$Interval) {
    $kept = @(Select-ResizeIntervals $Render $From $To $Interval 0.5)
    $arrivedHere = @($Render | Where-Object { $_.T -ge $From -and $_.T -le $To })
    return [pscustomobject][ordered]@{
        fromSec = [math]::Round($From, 2); toSec = [math]::Round($To, 2)
        renderLinesArrived = $arrivedHere.Count; renderIntervalsCounted = $kept.Count
        renderRateMedian = $(if ($kept.Count) { Get-Median @($kept | ForEach-Object { $_.Rate }) } else { $null })
        renderMsPerTurnMedian = $(if ($kept.Count) { Get-Median @($kept | ForEach-Object { $_.Ms }) } else { $null })
        renderWorstTurnMs = $(if ($kept.Count) { Get-Peak @($kept | ForEach-Object { $_.Worst }) } else { $null })
    }
}

function Get-ResizeEvidence($St, [double]$Interval, [int]$Warmup) {
    $render = @($St.Lines | Where-Object { $_.Loop -eq 'Render' })
    $afterWarm = @($render | Select-Object -Skip $Warmup)
    $loopNames = @($St.Lines | ForEach-Object { $_.Loop } | Select-Object -Unique)
    $idleBefore = $null; $idleAfter = $null
    if ($null -ne $St.IdleStartT -and $null -ne $St.FirstRequestT) { $idleBefore = Get-ResizeGroup $afterWarm $null $St.IdleStartT $St.FirstRequestT $Interval }
    if ($null -ne $St.FinalStartT) {
        $to = $(if ($null -ne $St.CloseSentT) { $St.CloseSentT } else { $St.FinalStartT })
        $idleAfter = Get-ResizeGroup $afterWarm $null $St.FinalStartT $to $Interval
    }
    $steps = @()
    foreach ($s in $St.Steps) {
        $from = $(if ($s.Confirmed) { $s.ConfirmT } else { $s.RequestedT })
        $post = Get-ResizeGroup $afterWarm $null $from $s.EndT $Interval
        $steps += [pscustomobject][ordered]@{
            step = $s.Index + 1; requested = "$($s.Width)x$($s.Height)"; clientBefore = $s.ClientBefore; clientAfter = $s.Client
            confirmed = $s.Confirmed; requests = $s.Attempts
            windowConfirmSec = $s.ConfirmSec
            requestedAtSec = [math]::Round($s.RequestedT, 3); confirmedAtSec = $(if ($s.Confirmed) { [math]::Round($s.ConfirmT, 3) } else { $null })
            postChange = $post }
    }
    return [pscustomobject][ordered]@{
        windowFound = ($null -ne $St.WindowFoundT); windowClass = $St.WindowClass; windowPid = $St.WindowPid; perMonitorDpiContext = $St.DpiAware
        initialClient = $St.InitialClient; clientAtClose = $St.ClientAtClose
        loopsSeen = $loopNames; renderLinesTotal = $render.Count; renderLinesAfterWarmup = $afterWarm.Count
        idleBefore = $idleBefore; steps = $steps; idleAfter = $idleAfter
        closeSentAtSec = $St.CloseSentT; stopReason = $St.StopReason
    }
}

# Pictures written during a run that was scheduled to take a series. Each step is matched with the first picture
# written after the window reported the new size; sizes are compared, nothing else. Rust's detached capture may
# sample an offscreen target, so a size that differs from the client size is reported, not judged.
function Get-ResizeCaptureEvidence($St, $Shots) {
    $rows = @()
    $files = @($Shots | Where-Object { $_.Exists } | ForEach-Object { [pscustomobject]@{ Info = $_; Utc = (Get-Item -LiteralPath $_.Path).LastWriteTimeUtc } } | Sort-Object Utc)
    foreach ($s in $St.Steps) {
        if (-not $s.Confirmed -or $null -eq $St.T0Utc) { $rows += [pscustomobject][ordered]@{ step = $s.Index + 1; picture = $null; note = 'step not confirmed' }; continue }
        $at = $St.T0Utc.AddSeconds($s.ConfirmT)
        $hit = $files | Where-Object { $_.Utc -ge $at } | Select-Object -First 1
        if ($null -eq $hit) { $rows += [pscustomobject][ordered]@{ step = $s.Index + 1; picture = $null; note = 'no picture was written after the window confirmed the size' }; continue }
        $dims = "$($hit.Info.Width)x$($hit.Info.Height)"
        $rows += [pscustomobject][ordered]@{
            step = $s.Index + 1; picture = $hit.Info.Path; pictureSize = $dims; clientSize = $s.Client
            sizeEqualsClient = ($dims -eq $s.Client); secondsAfterConfirm = [math]::Round(($hit.Utc - $at).TotalSeconds, 2); note = $null }
    }
    return $rows
}
