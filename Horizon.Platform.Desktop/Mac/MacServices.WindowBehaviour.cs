namespace Horizon.Platform.Desktop;

internal static partial class MacServices
{
    private static IPlatformActivity? previousActivity;
    private static MacActivity? macActivity;
    private static DesktopWindow? serviceWindow;

    internal static T? InvokeOnMain<T>(Func<T> work) =>
        serviceWindow is { } window && window.TryInvokeMacService(work, out T? result) ? result : default;

    static partial void InstallWindowBehaviour(DesktopWindow window)
    {
        MacWindowBehaviour.DisableTabbing(window.CocoaHandle);
        serviceWindow = window;
        previousActivity = PlatformActivity.Current;
        macActivity = new MacActivity();
        PlatformActivity.Register(macActivity);
    }

    static partial void DisposeWindowBehaviour()
    {
        MacQuickLook.Dispose();
        serviceWindow = null;
        if (ReferenceEquals(PlatformActivity.Current, macActivity) && previousActivity is { } previous)
            PlatformActivity.Register(previous);
        macActivity = null;
        previousActivity = null;
    }
}
