using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Registration hook where independent macOS feature packages attach and detach their services during
/// <see cref="DesktopHost.Initialize"/> and <see cref="DesktopHost.Dispose"/> without editing shared files.
/// Each partial method compiles away until its package supplies a partial body in its own file.
/// </summary>
[SupportedOSPlatform("macos")]
internal static partial class MacServices
{
    internal static void Install(DesktopWindow window)
    {
        InstallDisplayTiming(window);
        InstallTextInput(window);
        InstallClipboard(window);
        InstallWindowBehaviour(window);
    }

    internal static void Dispose()
    {
        DisposeWindowBehaviour();
        DisposeClipboard();
        DisposeTextInput();
        DisposeDisplayTiming();
    }

    static partial void InstallDisplayTiming(DesktopWindow window);
    static partial void InstallTextInput(DesktopWindow window);
    static partial void InstallClipboard(DesktopWindow window);
    static partial void InstallWindowBehaviour(DesktopWindow window);

    static partial void DisposeDisplayTiming();
    static partial void DisposeTextInput();
    static partial void DisposeClipboard();
    static partial void DisposeWindowBehaviour();
}
