using System.Runtime.Versioning;

using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal static partial class Win32Services
{
    static partial void InstallPointerInput(Win32Window window)
    {
        Win32Report.Set("wheel.provider", "glfw");
        Win32Report.Set("touchpad.provider", "wheel");

        var wheel = string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_WHEEL"), "glfw",
            StringComparison.OrdinalIgnoreCase) ? null : new Win32Wheel(window);
        Win32Touchpad? touchpad = null;
        Win32Haptics? haptics = null;

        if (Win32Subclass.Install(window.Handle, Win32Subclass.Ids.PointerInput, "pointer input", OnMessage) is not { } subclass)
            return;
        window.Track(subclass);

        wheel?.Refresh();
        if (string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_TOUCHPAD"), "dm", StringComparison.OrdinalIgnoreCase) &&
            Win32Touchpad.Install(window) is { } directManipulation)
            touchpad = window.Track(directManipulation);

        if (Win32Haptics.Install(window) is { } provider)
            haptics = window.Track(provider);

        bool OnMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
        {
            result = 0;
            switch (message)
            {
                case Win32.WM_SETTINGCHANGE:
                    wheel?.Refresh();
                    break;
                case Win32Wheel.Vertical:
                case Win32Wheel.Horizontal:
                    return wheel?.Handle(message, wParam, lParam, touchpad?.HasContact == true) == true;
                case Win32Haptics.PulseMessage when haptics is not null:
                    haptics.Play((HapticPattern)wParam);
                    return true;
            }
            return touchpad?.Handle(message, wParam) == true;
        }
    }
}
