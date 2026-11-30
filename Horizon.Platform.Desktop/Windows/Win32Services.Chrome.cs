using Horizon.Platform;

namespace Horizon.Platform.Desktop;

internal static partial class Win32Services
{
    static partial void InstallChrome(Win32Window window)
    {
        window.Window.InitializeWindowsChrome();
        var appearance = new Win32Appearance();
        if (Win32Subclass.Install(window.Handle, Win32Subclass.Ids.Chrome, "appearance", appearance.OnMessage) is not { } subclass)
            return;

        window.Track(appearance);
        window.Track(subclass);
        PlatformAppearance.Register(appearance);
        Win32Report.Set("appearance.changes", 0L);
    }
}
