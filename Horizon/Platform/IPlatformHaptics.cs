namespace Horizon.Platform;

/// <summary>
/// Tactile feedback patterns supported by macOS Force Touch trackpads and compatible hardware.
/// Numeric values match AppKit's <c>NSHapticFeedbackPattern</c>.
/// </summary>
public enum HapticPattern
{
    /// <summary>General-purpose feedback for discrete UI actions.</summary>
    Generic = 0,

    /// <summary>Subtle snap feedback when aligning guides, dividers, or scroll detents.</summary>
    Alignment = 1,

    /// <summary>Stepped feedback when crossing discrete levels such as zoom or slider stops.</summary>
    LevelChange = 2
}

/// <summary>
/// Platform-native haptic feedback provider. Calls may come from any thread and are ignored on platforms without
/// haptic hardware.
/// </summary>
public interface IPlatformHaptics
{
    /// <summary>Triggers a single tactile feedback pulse for <paramref name="pattern"/>.</summary>
    void Perform(HapticPattern pattern);
}

/// <summary>
/// Global access point for the active <see cref="IPlatformHaptics"/> implementation. Null on platforms without
/// native haptic feedback until a platform package registers its provider.
/// </summary>
public static class PlatformHaptics
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformHaptics? current;

    /// <summary>The active platform haptics provider, or null when unsupported.</summary>
    public static IPlatformHaptics? Current
    {
        get => current;
        set
        {
            lock (Gate)
                current = value;
        }
    }

    /// <summary>Performs a haptic feedback pulse if a platform provider is registered.</summary>
    public static void Perform(HapticPattern pattern) => current?.Perform(pattern);

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformHaptics? overrideProvider)
    {
        IPlatformHaptics? previous;
        lock (Gate)
        {
            previous = current;
            current = overrideProvider;
        }

        return new TestingScope(previous);
    }

    private sealed class TestingScope(IPlatformHaptics? previous) : IDisposable
    {
        private int disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref disposed, 1) != 0)
                return;

            lock (Gate)
                current = previous;
        }
    }
}
