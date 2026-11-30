using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

public sealed partial class DesktopWindow
{
    private WindowsBackdrop.Kind appliedBackdrop = WindowsBackdrop.Kind.None;
    private bool backdropFailed;

    [SupportedOSPlatform("windows")]
    private unsafe void RefreshWindowsBackdrop()
    {
        if (backdropFailed || !OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621))
            return;

        WindowsBackdrop.Kind next = WindowsBackdrop.Desired ? WindowsBackdrop.Requested : WindowsBackdrop.Kind.None;
        if (appliedBackdrop == next)
            return;

        bool translucent = next != WindowsBackdrop.Kind.None;
        var margins = translucent ? new FrameMargins(-1, -1, -1, -1) : default;
        int extended = DwmExtendFrameIntoClientArea(frameHandle, in margins);
        int changed = Win32.DwmSetWindowAttribute(frameHandle, Win32.DWMWA_SYSTEMBACKDROP_TYPE, &next, sizeof(WindowsBackdrop.Kind));

        if (!Win32.Succeeded(extended) || !Win32.Succeeded(changed))
        {
            backdropFailed = true;
            WindowsBackdrop.SetFrameFailed();
            var off = WindowsBackdrop.Kind.None;
            margins = default;
            DwmExtendFrameIntoClientArea(frameHandle, in margins);
            Win32.DwmSetWindowAttribute(frameHandle, Win32.DWMWA_SYSTEMBACKDROP_TYPE, &off, sizeof(WindowsBackdrop.Kind));
            Log.Warning($"[Windows] DWM backdrop unavailable: frame {Win32.Hr(extended)}, material {Win32.Hr(changed)}.");
            Win32Report.Set("chrome.backdrop", "unavailable");
            return;
        }

        appliedBackdrop = next;
        WindowsBackdrop.SetFrameReady(translucent);
        Win32Report.Set("chrome.backdrop", next.ToString());
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct FrameMargins(int Left, int Right, int Top, int Bottom);

    [DllImport("dwmapi.dll", ExactSpelling = true)]
    private static extern int DwmExtendFrameIntoClientArea(nint window, in FrameMargins margins);
}
