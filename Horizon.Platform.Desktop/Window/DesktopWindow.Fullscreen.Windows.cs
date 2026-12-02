using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

public sealed partial class DesktopWindow
{
    private const long WS_POPUP = 0x80000000L;
    private const int SW_SHOWNOACTIVATE = 4;

    // GLFW's fullscreen setter chooses the primary monitor and can change its mode. A Windows fullscreen window
    // instead covers its current monitor in native pixels, with its windowed placement kept for the return.
    [SupportedOSPlatformGuard("windows")]
    private static bool UsesWindowsFullscreen => OperatingSystem.IsWindows() && !UsesSdl;
    private Win32Subclass? fullscreenDisplayObserver;
    private nint windowsFullscreenMonitor;
    private nint windowedFrameStyle;
    private WindowPlacement windowedPlacement;

    private bool WindowsFullscreen => windowsFullscreenMonitor != 0;

    [SupportedOSPlatform("windows")]
    private unsafe void SetWindowsFullscreen(bool enabled)
    {
        nint window = Win32Handle;
        if (window == 0 || enabled == WindowsFullscreen)
            return;

        nint frameMask = unchecked((nint)(FRAME_STYLES | WS_POPUP));
        if (enabled)
        {
            nint monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            var display = new MonitorInfo { Size = sizeof(MonitorInfo) };
            windowedPlacement = new WindowPlacement { Size = sizeof(WindowPlacement) };
            if (monitor == 0 || !GetMonitorInfo(monitor, ref display) || !GetWindowPlacement(window, ref windowedPlacement))
                return;

            fullscreenDisplayObserver ??= Win32Subclass.Install(window, Win32Subclass.Ids.Fullscreen, "fullscreen display", OnFullscreenDisplayMessage);
            windowedFrameStyle = GetWindowLongPtr(window, GWL_STYLE) & frameMask;
            windowsFullscreenMonitor = monitor;
            if (IsZoomed(window) || IsIconic(window))
                ShowWindow(window, SW_SHOWNOACTIVATE);

            nint style = GetWindowLongPtr(window, GWL_STYLE);
            SetWindowLongPtr(window, GWL_STYLE, (style & ~frameMask) | unchecked((nint)WS_POPUP));
            if (PositionWindowsFullscreen(window, display.Monitor, SWP_FRAMECHANGED))
                return;
        }

        windowsFullscreenMonitor = 0;
        nint fullscreenStyle = GetWindowLongPtr(window, GWL_STYLE);
        SetWindowLongPtr(window, GWL_STYLE, (fullscreenStyle & ~frameMask) | windowedFrameStyle);
        SetWindowPlacement(window, in windowedPlacement);
        SetWindowPos(window, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }

    private bool OnFullscreenDisplayMessage(nint window, uint message, nint wParam, nint lParam, out nint result)
    {
        if (message == WM_DISPLAYCHANGE)
            RefitWindowsFullscreen(window);
        result = 0;
        return false;
    }

    private unsafe void RefitWindowsFullscreen(nint window)
    {
        if (!WindowsFullscreen)
            return;

        var display = new MonitorInfo { Size = sizeof(MonitorInfo) };
        nint monitor = windowsFullscreenMonitor;
        if (!GetMonitorInfo(monitor, ref display))
        {
            monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if (monitor == 0 || !GetMonitorInfo(monitor, ref display))
                return;
            windowsFullscreenMonitor = monitor;
        }

        NativeRect bounds = display.Monitor;
        if (!GetWindowRect(window, out NativeRect current) || ToRectangle(current) != ToRectangle(bounds))
            PositionWindowsFullscreen(window, bounds, 0);
    }

    private static bool PositionWindowsFullscreen(nint window, NativeRect bounds, uint flags) =>
        SetWindowPos(window, 0, bounds.Left, bounds.Top, bounds.Right - bounds.Left, bounds.Bottom - bounds.Top,
            flags | SWP_NOACTIVATE | SWP_NOZORDER);

    [StructLayout(LayoutKind.Sequential)]
    private struct WindowPlacement
    {
        public int Size, Flags, Show;
        public NativePoint Min, Max;
        public NativeRect Normal;
    }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetWindowPlacement(nint window, ref WindowPlacement placement);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowPlacement(nint window, in WindowPlacement placement);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ShowWindow(nint window, int command);
}
