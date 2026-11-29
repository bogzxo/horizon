using System.Diagnostics;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS Force Touch trackpad haptics backed by AppKit's <c>NSHapticFeedbackManager</c>.
/// Calls are rate-limited to at least 25 ms apart to prevent rapid drag ticks from flooding AppKit
/// and dispatched to the main thread through <see cref="MacMain"/>.
/// </summary>
[SupportedOSPlatform("macos")]
public sealed class MacHaptics : IPlatformHaptics
{
    // NSHapticFeedbackPerformanceTimeNow = 1
    private const nint PERFORMANCE_TIME_NOW = 1;

    internal const double MIN_INTERVAL_SECONDS = 0.025;
    private static readonly long MinIntervalTicks = Math.Max(1L, (long)(Stopwatch.Frequency * MIN_INTERVAL_SECONDS));

    private long lastPerformTicks = long.MinValue;

    /// <inheritdoc />
    public void Perform(HapticPattern pattern)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        if (!MacHapticsRules.TryConsume(Stopwatch.GetTimestamp(), MinIntervalTicks, ref lastPerformTicks))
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
        catch (Exception)
        {
            // Ignore missing AppKit classes or selectors so haptic feedback never disrupts the application.
        }
    }
}

/// <summary>Pure rate-limit logic for <see cref="MacHaptics"/>, testable independently of AppKit.</summary>
internal static class MacHapticsRules
{
    internal static bool TryConsume(long nowTicks, long minIntervalTicks, ref long lastPerformTicks)
    {
        long previous = Volatile.Read(ref lastPerformTicks);
        if (previous != long.MinValue && nowTicks - previous < minIntervalTicks)
            return false;

        return Interlocked.CompareExchange(ref lastPerformTicks, nowTicks, previous) == previous;
    }
}
