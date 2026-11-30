using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS Force Touch trackpad haptics backed by AppKit's <c>NSHapticFeedbackManager</c>.
/// The shared gesture and per-pattern rate gate runs before the call is dispatched to the main thread.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed class MacHaptics : IPlatformHaptics
{
    // NSHapticFeedbackPerformanceTimeNow = 1
    private const nint PERFORMANCE_TIME_NOW = 1;

    /// <inheritdoc />
    public void Perform(HapticPattern pattern)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        MacMain.Run(() => PerformOnMainThread(pattern));
    }

    private static void PerformOnMainThread(HapticPattern pattern)
    {
        try
        {
            nint manager = MacObjC.Class("NSHapticFeedbackManager");
            if (manager == 0)
                return;

            nint defaultPerformerSel = MacObjC.Sel("defaultPerformer");
            if (!MacObjC.RespondsTo(manager, defaultPerformerSel))
                return;

            nint performer = MacObjC.Send(manager, defaultPerformerSel);
            if (performer == 0)
                return;

            nint performSel = MacObjC.Sel("performFeedbackPattern:performanceTime:");
            if (!MacObjC.RespondsTo(performer, performSel))
                return;

            MacObjC.SendVoid(performer, performSel, (nint)pattern, PERFORMANCE_TIME_NOW);
        }
        catch (Exception error) when (error is DllNotFoundException or EntryPointNotFoundException)
        {
            Log.Warning($"[Mac] Could not perform trackpad haptic feedback: {error.Message}");
        }
    }
}
