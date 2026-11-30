using Horizon.Platform;

namespace Horizon.Platform.Desktop;

internal static partial class Win32Services
{
    static partial void InstallSystem(Win32Window window)
    {
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22000) ||
            string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_HELLO"), "off", StringComparison.OrdinalIgnoreCase))
            return;

        var provider = window.Track(new Win32Biometrics(window.Handle, PlatformBiometrics.Current));
        PlatformBiometrics.Register(provider);
    }
}
