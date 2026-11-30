using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal static partial class Win32Services
{
    static partial void InstallDisplayTiming(Win32Window window)
    {
        Win32DisplayTiming timing = window.Track(new Win32DisplayTiming(window));
        window.Window.SetWindowsDisplayTiming(timing);
        timing.Install();

        Win32Power power = window.Track(new Win32Power());
        power.Install();
        window.Track(new Win32Visibility(window, power, timing)).Install();
        window.Track(new Win32Efficiency()).Install();
        window.Track(new Win32Activity()).Install();
    }
}

public sealed partial class DesktopWindow
{
    private Win32DisplayTiming? windowsDisplayTiming;

    [SupportedOSPlatform("windows")]
    internal void SetWindowsDisplayTiming(Win32DisplayTiming? timing) => Volatile.Write(ref windowsDisplayTiming, timing);

    internal void ReportWindowsDisplayTiming(DisplayTimingInfo timing) => Events.DisplayTimingChanged(timing);
    internal void ReportWindowsOcclusion(bool occluded) => Events.OcclusionChanged(occluded);
    internal void PostWindowsVisibilityCheck(Action check) => PostToWindow(check);

    partial void WindowsTimingTimingInfo(ref DisplayTimingInfo result, ref bool handled)
    {
        if (OperatingSystem.IsWindows() && Volatile.Read(ref windowsDisplayTiming) is { } timing)
        {
            result = timing.Current;
            handled = true;
        }
    }

    partial void WindowsTimingHasVsyncSignal(ref bool result, ref bool handled)
    {
        if (OperatingSystem.IsWindows() && Volatile.Read(ref windowsDisplayTiming) is { } timing)
        {
            result = timing.HasVsyncSignal;
            handled = true;
        }
    }

    partial void WindowsTimingWaitForVsync(int timeoutMs, ref long targetTicks, ref bool result, ref bool handled)
    {
        if (OperatingSystem.IsWindows() && Volatile.Read(ref windowsDisplayTiming) is { } timing)
        {
            result = timing.WaitForVsync(timeoutMs, out targetTicks);
            handled = true;
        }
    }

    partial void WindowsTimingSetPreferredFrameRate(double framesPerSecond, ref bool handled)
    {
        if (OperatingSystem.IsWindows() && Volatile.Read(ref windowsDisplayTiming) is { } timing)
        {
            timing.SetPreferredFrameRate(framesPerSecond);
            handled = true;
        }
    }
}
