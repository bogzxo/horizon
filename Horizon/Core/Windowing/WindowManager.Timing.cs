using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Core;

// What the screen the window is on can do, kept the way the display's colour is (WindowManager.Color.cs): a snapshot
// the platform reports and an event when it changes. Nothing here paces frames, it only publishes what is known.
public partial class WindowManager
{
    private static readonly Lock displayTimingLock = new();
    private static DisplayTimingInfo displayTiming = DisplayTimingInfo.Unknown;

    /// <summary>
    /// The refresh rate, the least rate and whether the rate varies of the screen holding the active window, as the
    /// platform last reported it. <see cref="DisplayTimingInfo.Unknown"/> until it does. Safe to read from any thread.
    /// </summary>
    public static DisplayTimingInfo DisplayTiming
    {
        get
        {
            lock (displayTimingLock)
                return displayTiming;
        }
    }

    /// <summary>Raised when <see cref="DisplayTiming"/> changes. On whichever thread the platform reported it.</summary>
    public static event Action<DisplayTimingInfo>? DisplayTimingChanged;

    /// <summary>Takes what the window reports of its screen, each time the display changes. Platform thread.</summary>
    private void ReadDisplayTiming()
    {
        if (host.Window is { } window)
            PublishDisplayTiming(window.TimingInfo);
    }

    /// <summary>Updates <see cref="DisplayTiming"/> and safely invokes <see cref="DisplayTimingChanged"/> on change.</summary>
    internal static void PublishDisplayTiming(DisplayTimingInfo info)
    {
        lock (displayTimingLock)
        {
            if (displayTiming == info)
                return;
            displayTiming = info;
        }

        Action<DisplayTimingInfo>? handlers = DisplayTimingChanged;
        if (handlers is null)
            return;

        foreach (Delegate d in handlers.GetInvocationList())
        {
            try
            {
                ((Action<DisplayTimingInfo>)d)(info);
            }
            catch (Exception ex)
            {
                Log.Warning($"[WindowManager] DisplayTimingChanged subscriber threw: {ex.Message}");
            }
        }
    }
}
