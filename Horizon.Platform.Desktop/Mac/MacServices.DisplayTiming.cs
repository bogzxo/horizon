namespace Horizon.Platform.Desktop;

internal static partial class MacServices
{
    private static DesktopWindow? displayTimingWindow;

    static partial void InstallDisplayTiming(DesktopWindow window)
    {
        if (window.CocoaHandle == 0)
            return;

        using var pool = MacObjC.Pool();
        window.InstallMacTiming();
        displayTimingWindow = window;
    }

    static partial void DisposeDisplayTiming()
    {
        displayTimingWindow?.DisposeMacTiming();
        displayTimingWindow = null;
    }
}
