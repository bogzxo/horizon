# Drives and checks the document_tabs sample on Windows, in two modes. ASCII only on purpose (Windows PowerShell 5.1).
#
#   -Mode Close  Posts one WM_CLOSE to the one top-level window of -ProcessId whose title is exactly -Title, the
#                request the window's own close button makes. Nothing else is touched: no activation, no input
#                injection, no other process. Exit codes: 0 posted, 2 no or several windows, 3 identity changed
#                before posting, 4 window gone, 5 PostMessage failed.
#   -Mode Run    Runs the built sample once as a bounded child in fresh sandbox folders under -Sandbox (default
#                $env:CARGO_TARGET_DIR\document-tabs-live), with its own APPDATA, LOCALAPPDATA, TEMP and
#                profile folders, serialized with every other headed workload by the named mutex
#                Local\HorizonPhase1LiveDesktop, then reads report.txt back and asserts RESULT PASS, the lines
#                the run must contain, and the exit code. Build first: cargo build --locked -p horizon --example document_tabs
param(
    [ValidateSet('Close', 'Run')][string]$Mode = 'Run',
    [int]$ProcessId,
    [string]$Title,
    [string]$ResultPath,
    [string]$Sandbox,
    [int]$TimeoutSeconds = 120,
    [int]$MutexWaitSeconds = 300
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Add-WindowTools {
    if ('DocumentTabsWindows' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class DocumentTabsWindows {
    delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lParam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hWnd, StringBuilder text, int max);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hWnd);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
    public static long[] Find(uint pid, string title, out uint thread) {
        var found = new List<long>();
        uint seen = 0;
        EnumWindows((h, l) => {
            uint owner;
            uint tid = GetWindowThreadProcessId(h, out owner);
            if (owner != pid) return true;
            var text = new StringBuilder(512);
            GetWindowText(h, text, text.Capacity);
            if (text.ToString() == title) { found.Add(h.ToInt64()); seen = tid; }
            return true;
        }, IntPtr.Zero);
        thread = seen;
        return found.ToArray();
    }
    public static bool Alive(long hwnd) { return IsWindow(new IntPtr(hwnd)); }
    public static bool Close(long hwnd) { return PostMessage(new IntPtr(hwnd), 0x0010, IntPtr.Zero, IntPtr.Zero); }
}
'@
}

function Write-Result([string]$Text) {
    if ($ResultPath) { [System.IO.File]::WriteAllText($ResultPath, $Text, (New-Object System.Text.UTF8Encoding($false))) }
}

function Invoke-Close {
    if (-not $ProcessId -or -not $Title) { throw 'Close needs -ProcessId and -Title' }
    Add-WindowTools
    [uint32]$thread = 0
    $first = [DocumentTabsWindows]::Find([uint32]$ProcessId, $Title, [ref]$thread)
    if ($first.Count -ne 1) { Write-Result "missing-or-ambiguous count=$($first.Count)"; exit 2 }
    [uint32]$thread2 = 0
    $second = [DocumentTabsWindows]::Find([uint32]$ProcessId, $Title, [ref]$thread2)
    if ($second.Count -ne 1 -or $second[0] -ne $first[0] -or $thread2 -ne $thread) { Write-Result 'identity-changed'; exit 3 }
    if (-not [DocumentTabsWindows]::Alive($first[0])) { Write-Result 'window-gone'; exit 4 }
    if (-not [DocumentTabsWindows]::Close($first[0])) { Write-Result 'post-failed'; exit 5 }
    Write-Result ("posted WM_CLOSE hwnd={0} pid={1} thread={2} title={3}" -f $first[0], $ProcessId, $thread, $Title)
    exit 0
}

function Invoke-Run {
    if (-not $env:CARGO_TARGET_DIR) { throw 'set CARGO_TARGET_DIR to the shared C target first' }
    $target = $env:CARGO_TARGET_DIR
    $exe = Join-Path $target 'debug\examples\document_tabs.exe'
    if (-not (Test-Path -LiteralPath $exe)) { throw "build the sample first: $exe is missing" }
    if (-not $Sandbox) { $Sandbox = Join-Path $target 'document-tabs-live' }
    $run = Join-Path $Sandbox ([guid]::NewGuid().ToString('N'))
    foreach ($name in 'probe', 'root', 'appdata', 'localappdata', 'temp', 'profile', 'work') {
        New-Item -ItemType Directory -Path (Join-Path $run $name) | Out-Null
    }
    $script = $PSCommandPath
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $exe
    $info.WorkingDirectory = Join-Path $run 'work'
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.EnvironmentVariables['HORIZON_DOCUMENT_TABS_DIR'] = Join-Path $run 'probe\out'
    $info.EnvironmentVariables['HORIZON_DOCUMENT_TABS_ROOT'] = Join-Path $run 'root'
    $info.EnvironmentVariables['HORIZON_DOCUMENT_TABS_CLOSE_HELPER'] = $script
    $info.EnvironmentVariables['WGPU_BACKEND'] = 'dx12'
    $info.EnvironmentVariables['APPDATA'] = Join-Path $run 'appdata'
    $info.EnvironmentVariables['LOCALAPPDATA'] = Join-Path $run 'localappdata'
    $info.EnvironmentVariables['TEMP'] = Join-Path $run 'temp'
    $info.EnvironmentVariables['TMP'] = Join-Path $run 'temp'
    $info.EnvironmentVariables['USERPROFILE'] = Join-Path $run 'profile'
    $mutex = New-Object System.Threading.Mutex($false, 'Local\HorizonPhase1LiveDesktop')
    $held = $false
    try {
        try { $held = $mutex.WaitOne([TimeSpan]::FromSeconds($MutexWaitSeconds)) }
        catch [System.Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { throw "another headed workload holds Local\HorizonPhase1LiveDesktop for over $MutexWaitSeconds s" }
        $process = [System.Diagnostics.Process]::Start($info)
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $finished = $process.WaitForExit($TimeoutSeconds * 1000)
        if (-not $finished) { $process.Kill(); $process.WaitForExit() }
        [System.IO.File]::WriteAllText((Join-Path $run 'run.log'), $stdout.Result, (New-Object System.Text.UTF8Encoding($false)))
        [System.IO.File]::WriteAllText((Join-Path $run 'run.err.log'), $stderr.Result, (New-Object System.Text.UTF8Encoding($false)))
    }
    finally {
        if ($held) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
    $report = Join-Path $run 'probe\out\report.txt'
    $lines = if (Test-Path -LiteralPath $report) { [System.IO.File]::ReadAllLines($report) } else { @() }
    $failures = New-Object System.Collections.Generic.List[string]
    if (-not $finished) { $failures.Add("the sample did not exit within $TimeoutSeconds s and was killed") }
    elseif ($process.ExitCode -ne 0) { $failures.Add("exit code $($process.ExitCode)") }
    if ($lines -notcontains 'RESULT PASS') { $failures.Add('report has no RESULT PASS') }
    foreach ($bad in $lines | Where-Object { $_ -like 'FAIL *' -or $_ -like 'FAILED *' }) { $failures.Add($bad) }
    foreach ($need in @(
            'ok   typed text reached the active editor',
            'ok   the edit made in the child window survived the redock',
            'ok   the two children are two different windows',
            "ok   A's window closed for the reason UserClose",
            "ok   B's window closed for the reason ProgrammaticClose",
            'ok   the interrupted detach left the strip as it was')) {
        if ($lines -notcontains $need) { $failures.Add("missing: $need") }
    }
    Write-Output "run folder: $run"
    Write-Output "report: $report ($($lines.Count) lines)"
    if ($failures.Count) { $failures | ForEach-Object { Write-Output "FAIL $_" }; exit 1 }
    Write-Output 'document_tabs live probe PASS'
    exit 0
}

if ($Mode -eq 'Close') { Invoke-Close } else { Invoke-Run }
