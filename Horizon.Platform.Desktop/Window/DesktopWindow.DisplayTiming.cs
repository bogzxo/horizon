namespace Horizon.Platform.Desktop;

public sealed partial class DesktopWindow
{
    /// <inheritdoc />
    public DisplayTimingInfo TimingInfo
    {
        get
        {
            DisplayTimingInfo result = DisplayTimingInfo.Unknown;
            bool handled = false;
            if (OperatingSystem.IsWindows()) WindowsTimingTimingInfo(ref result, ref handled);
            if (OperatingSystem.IsMacOS()) MacTimingTimingInfo(ref result, ref handled);
            return handled ? result : DisplayTimingInfo.Unknown;
        }
    }

    /// <inheritdoc />
    public bool HasVsyncSignal
    {
        get
        {
            bool result = false, handled = false;
            if (OperatingSystem.IsWindows()) WindowsTimingHasVsyncSignal(ref result, ref handled);
            if (OperatingSystem.IsMacOS()) MacTimingHasVsyncSignal(ref result, ref handled);
            return handled && result;
        }
    }

    /// <inheritdoc />
    public bool WaitForVsync(int timeoutMs, out long targetTicks)
    {
        targetTicks = 0;
        bool result = false, handled = false;
        if (OperatingSystem.IsWindows()) WindowsTimingWaitForVsync(timeoutMs, ref targetTicks, ref result, ref handled);
        if (OperatingSystem.IsMacOS()) MacTimingWaitForVsync(timeoutMs, ref targetTicks, ref result, ref handled);
        if (!handled)
            targetTicks = 0;
        return handled && result;
    }

    /// <inheritdoc />
    public void SetPreferredFrameRate(double framesPerSecond)
    {
        bool handled = false;
        if (OperatingSystem.IsWindows()) WindowsTimingSetPreferredFrameRate(framesPerSecond, ref handled);
        if (OperatingSystem.IsMacOS()) MacTimingSetPreferredFrameRate(framesPerSecond, ref handled);
    }

    partial void WindowsTimingTimingInfo(ref DisplayTimingInfo result, ref bool handled);
    partial void WindowsTimingHasVsyncSignal(ref bool result, ref bool handled);
    partial void WindowsTimingWaitForVsync(int timeoutMs, ref long targetTicks, ref bool result, ref bool handled);
    partial void WindowsTimingSetPreferredFrameRate(double framesPerSecond, ref bool handled);

    partial void MacTimingTimingInfo(ref DisplayTimingInfo result, ref bool handled);
    partial void MacTimingHasVsyncSignal(ref bool result, ref bool handled);
    partial void MacTimingWaitForVsync(int timeoutMs, ref long targetTicks, ref bool result, ref bool handled);
    partial void MacTimingSetPreferredFrameRate(double framesPerSecond, ref bool handled);
}
