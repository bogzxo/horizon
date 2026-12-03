using System.Runtime.InteropServices;
using System.Runtime.Versioning;


using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Attention(nint hwnd, string appId) : IPlatformAttention, IDisposable
{
    private readonly Win32Taskbar taskbar = new(hwnd);
    private readonly Win32JumpList jumpList = new(appId);

    internal void TaskbarReady() => taskbar.Ready();
    public void SetBadge(string? label) => taskbar.SetBadge(label);
    public void SetProgress(AttentionProgress state, double fraction = 0) => taskbar.SetProgress(state, fraction);
    public void SetLaunchItems(IReadOnlyList<PlatformLaunchItem>? items) => jumpList.Update(items ?? []);

    public void RequestAttention(bool critical)
    {
        if (!MayInterrupt())
            return;

        uint foreground = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &foreground);
        if (foreground == (uint)Environment.ProcessId)
            return;

        var info = new FlashInfo
        {
            Size = (uint)sizeof(FlashInfo),
            Window = hwnd,
            Flags = critical ? 3u | 12u : 2u, // FLASHW_ALL | FLASHW_TIMERNOFG, or one FLASHW_TRAY flash
            Count = critical ? uint.MaxValue : 1,
        };

        // FlashWindowEx returns the previous caption state, not a success code.
        if (IsWindow(hwnd) != 0)
            FlashWindowEx(&info);
    }

    internal static bool MayInterrupt() => SHQueryUserNotificationState(out int state) >= 0 && state == 5 // QUNS_ACCEPTS_NOTIFICATIONS
        && !Win32Toast.DoNotDisturb();

    public void Dispose()
    {
        if (IsWindow(hwnd) != 0)
        {
            var info = new FlashInfo { Size = (uint)sizeof(FlashInfo), Window = hwnd };
            FlashWindowEx(&info);
        }
        taskbar.Dispose();
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct FlashInfo
    {
        public uint Size;
        public nint Window;
        public uint Flags, Count, Timeout;
    }

    [LibraryImport("shell32.dll")]
    private static partial int SHQueryUserNotificationState(out int state);

    [LibraryImport("user32.dll")]
    private static partial nint GetForegroundWindow();

    [LibraryImport("user32.dll")]
    private static partial uint GetWindowThreadProcessId(nint window, uint* process);

    [LibraryImport("user32.dll")]
    private static partial int IsWindow(nint window);

    [LibraryImport("user32.dll")]
    private static partial int FlashWindowEx(FlashInfo* info);
}
