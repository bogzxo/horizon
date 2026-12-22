# Owned-window driver for the desktop sample checks (dot-sourced by verify-desktop.ps1).
#
# Everything here acts on windows of the processes this run started, or their descendants, and on
# nothing else: no SendInput, no foreground change, no cursor movement, no global hooks. Input is
# posted as window messages to the sample's own window handle, and shortcut chords are played by
# the engine's own input script inside the child process (HORIZON_INPUT_SCRIPT), so they need no
# keyboard focus. The window is moved and closed with SetWindowPos (no activation) and WM_CLOSE.
#
# Windows PowerShell 5.1 compatible: the C# below is C# 5 and the file is plain ASCII.

if (-not ('HorizonDesktopDriver' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class HorizonDesktopDriver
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
    [DllImport("user32.dll")] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("kernel32.dll")] static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint pid);
    [DllImport("kernel32.dll")] static extern bool Process32First(IntPtr snap, ref PROCESSENTRY32 entry);
    [DllImport("kernel32.dll")] static extern bool Process32Next(IntPtr snap, ref PROCESSENTRY32 entry);
    [DllImport("kernel32.dll")] public static extern bool GetExitCodeProcess(IntPtr process, out uint code);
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

    static void Aware()
    {
        // Per-monitor v2, then v1, for this thread only, so sizes are physical pixels.
        try
        {
            if (SetThreadDpiAwarenessContext(new IntPtr(-4)) == IntPtr.Zero)
                SetThreadDpiAwarenessContext(new IntPtr(-3));
        }
        catch (EntryPointNotFoundException) { }
    }

    /// The process ids of the given roots and every descendant of theirs.
    public static int[] Owned(int[] roots)
    {
        HashSet<uint> owned = new HashSet<uint>();
        foreach (int r in roots) owned.Add((uint)r);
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
        int[] result = new int[owned.Count];
        int i = 0;
        foreach (uint pid in owned) result[i++] = (int)pid;
        return result;
    }

    /// Visible top-level windows of the given processes only.
    public static IntPtr[] WindowsOf(int[] pids)
    {
        HashSet<uint> set = new HashSet<uint>();
        foreach (int p in pids) set.Add((uint)p);
        List<IntPtr> found = new List<IntPtr>();
        EnumWindows(delegate (IntPtr h, IntPtr l)
        {
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (set.Contains(pid) && IsWindowVisible(h)) found.Add(h);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }

    static bool Mine(IntPtr hwnd, int[] roots)
    {
        if (!IsWindow(hwnd)) return false;
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        foreach (int o in Owned(roots)) if ((uint)o == pid) return true;
        return false;
    }

    public static string Title(IntPtr hwnd)
    {
        StringBuilder b = new StringBuilder(256);
        GetWindowText(hwnd, b, 256);
        return b.ToString();
    }

    /// Client size in physical pixels, or 0,0 when the window is not this run's.
    public static int[] ClientSize(IntPtr hwnd, int[] roots)
    {
        Aware();
        RECT r;
        if (!Mine(hwnd, roots) || !GetClientRect(hwnd, out r)) return new int[] { 0, 0 };
        return new int[] { r.Right - r.Left, r.Bottom - r.Top };
    }

    public static int[] OuterRect(IntPtr hwnd, int[] roots)
    {
        Aware();
        RECT r;
        if (!Mine(hwnd, roots) || !GetWindowRect(hwnd, out r)) return new int[] { 0, 0, 0, 0 };
        return new int[] { r.Left, r.Top, r.Right - r.Left, r.Bottom - r.Top };
    }

    static IntPtr Pack(int x, int y)
    {
        return new IntPtr(((y & 0xFFFF) << 16) | (x & 0xFFFF));
    }

    public static bool Move(IntPtr hwnd, int[] roots, int x, int y)
    {
        if (!Mine(hwnd, roots)) return false;
        return PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, Pack(x, y));
    }

    /// A left or right click at client pixel x,y, posted to the window only. The pointer moves there, settles for
    /// settleMs, the button stays down for holdMs: a window that draws a frame a second needs a frame between each.
    public static bool Click(IntPtr hwnd, int[] roots, int x, int y, bool right, int settleMs, int holdMs)
    {
        if (!Mine(hwnd, roots)) return false;
        IntPtr at = Pack(x, y);
        uint down = right ? WM_RBUTTONDOWN : WM_LBUTTONDOWN;
        uint up = right ? WM_RBUTTONUP : WM_LBUTTONUP;
        IntPtr mk = new IntPtr(right ? 2 : 1);
        if (!Mine(hwnd, roots) || !PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, at)) return false;
        System.Threading.Thread.Sleep(settleMs);
        // Window input consumes the last cursor event for button coordinates.
        // Deliver that coordinate alongside each endpoint, even after a long wait.
        if (!Mine(hwnd, roots) || !PostMessage(hwnd, WM_MOUSEMOVE, IntPtr.Zero, at)
            || !PostMessage(hwnd, down, mk, at)) return false;
        System.Threading.Thread.Sleep(holdMs);
        return Mine(hwnd, roots) && PostMessage(hwnd, WM_MOUSEMOVE, mk, at)
            && PostMessage(hwnd, up, IntPtr.Zero, at);
    }

    static IntPtr KeyParam(uint vk, bool up, bool extended)
    {
        uint scan = MapVirtualKey(vk, 0);
        long l = 1 | ((long)scan << 16);
        if (extended) l |= 1L << 24;
        if (up) l |= (1L << 30) | (1L << 31);
        return new IntPtr(l);
    }

    /// A key press (down then up) of a virtual key, posted to the window only.
    public static bool Key(IntPtr hwnd, int[] roots, uint vk, bool extended)
    {
        if (!Mine(hwnd, roots)) return false;
        if (!Mine(hwnd, roots) || !PostMessage(hwnd, WM_KEYDOWN, new IntPtr(vk), KeyParam(vk, false, extended))) return false;
        System.Threading.Thread.Sleep(40);
        return Mine(hwnd, roots) && PostMessage(hwnd, WM_KEYUP, new IntPtr(vk), KeyParam(vk, true, extended));
    }

    /// Resizes the window's client area by sizing its outer frame, with no activation or move.
    public static bool Resize(IntPtr hwnd, int[] roots, int clientW, int clientH)
    {
        Aware();
        RECT c, o;
        if (!Mine(hwnd, roots) || !GetClientRect(hwnd, out c) || !GetWindowRect(hwnd, out o)) return false;
        int w = (o.Right - o.Left) - (c.Right - c.Left) + clientW;
        int h = (o.Bottom - o.Top) - (c.Bottom - c.Top) + clientH;
        return SetWindowPos(hwnd, IntPtr.Zero, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
    }

    /// Asks the window to close, as its close button would. Only this run's windows.
    public static bool Close(IntPtr hwnd, int[] roots)
    {
        if (!Mine(hwnd, roots)) return false;
        return PostMessage(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
    }

    /// A second, independent view of the window: what the compositor holds for it, saved as PNG.
    /// Used to see a frame the engine's own screenshot schedule did not force, as in the idle check.
    public static bool Print(IntPtr hwnd, int[] roots, string path)
    {
        Aware();
        RECT c;
        if (!Mine(hwnd, roots) || !GetClientRect(hwnd, out c)) return false;
        int w = c.Right - c.Left, h = c.Bottom - c.Top;
        if (w <= 0 || h <= 0) return false;
        using (System.Drawing.Bitmap bmp = new System.Drawing.Bitmap(w, h))
        {
            using (System.Drawing.Graphics g = System.Drawing.Graphics.FromImage(bmp))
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

    public static uint MapKey(string name)
    {
        switch (name.ToLowerInvariant())
        {
            case "enter": return 0x0D;
            case "tab": return 0x09;
            case "escape": return 0x1B;
            case "backspace": return 0x08;
            case "space": return 0x20;
            case "left": return 0x25;
            case "up": return 0x26;
            case "right": return 0x27;
            case "down": return 0x28;
            case "delete": return 0x2E;
            case "home": return 0x24;
            case "end": return 0x23;
            case "f3": return 0x72;
        }
        if (name.Length == 1) return (uint)char.ToUpperInvariant(name[0]);
        return 0;
    }

    public static bool IsExtended(string name)
    {
        switch (name.ToLowerInvariant())
        {
            case "left": case "up": case "right": case "down":
            case "delete": case "home": case "end":
                return true;
        }
        return false;
    }
}
'@
}

function Get-OwnedPids {
    param([int[]]$Roots)
    return [HorizonDesktopDriver]::Owned($Roots)
}

function Wait-OwnedWindow {
    # The first visible top-level window of the run's own processes, or $null after the timeout.
    param([int[]]$Roots, [double]$TimeoutSeconds = 30)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        $owned = [HorizonDesktopDriver]::Owned($Roots)
        $windows = [HorizonDesktopDriver]::WindowsOf($owned)
        foreach ($w in $windows) {
            $size = [HorizonDesktopDriver]::ClientSize($w, $Roots)
            if ($size[0] -gt 0 -and $size[1] -gt 0) { return $w }
        }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

function Invoke-LiveDesktopSlot {
    # Serializes the execution phase of every headed run on this machine with the shared named
    # mutex. Runs the script block while holding it. Returns $false (and does not run the block)
    # when the wait is over without the mutex, so the caller can flag contention.
    param([scriptblock]$Body, [double]$WaitSeconds = 120)
    $mutex = New-Object System.Threading.Mutex($false, 'Local\HorizonPhase1LiveDesktop')
    $held = $false
    try {
        try {
            $held = $mutex.WaitOne([TimeSpan]::FromSeconds($WaitSeconds))
        } catch [System.Threading.AbandonedMutexException] {
            # The previous owner died holding it: ownership is ours all the same.
            $held = $true
        }
        if (-not $held) { return $false }
        & $Body | Out-Host
        return $true
    } finally {
        if ($held) { try { $mutex.ReleaseMutex() } catch { } }
        $mutex.Dispose()
    }
}
