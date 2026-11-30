using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("macos")]
internal static class MacWindowBehaviour
{
    internal static void DisableTabbing(nint window)
    {
        using var pool = MacObjC.Pool();
        nint windowClass = MacObjC.Class("NSWindow");
        nint setAutomatic = MacObjC.Sel("setAllowsAutomaticWindowTabbing:");
        if (MacObjC.RespondsTo(windowClass, setAutomatic))
            MacObjC.SendVoid(windowClass, setAutomatic, false);

        nint setMode = MacObjC.Sel("setTabbingMode:");
        if (MacObjC.RespondsTo(window, setMode))
            MacObjC.SendVoid(window, setMode, 2L); // NSWindowTabbingModeDisallowed
    }
}
