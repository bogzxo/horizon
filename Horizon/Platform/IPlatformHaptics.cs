using System.Diagnostics;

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

/// <summary>Which haptic pulses are let through to the hardware, from the application's setting.</summary>
public enum HapticPolicy
{
    /// <summary>None.</summary>
    Off = 0,

    /// <summary>Only <see cref="HapticPattern.Alignment"/> and <see cref="HapticPattern.LevelChange"/>, the snaps and detents.</summary>
    Snaps = 1,

    /// <summary>Every pattern.</summary>
    All = 2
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
/// native haptic feedback until a platform package registers its provider. Every pulse passes a gate first: the
/// <see cref="Policy"/>, a rate limit per pattern, and for gesture feedback an active gesture (<see cref="GestureActive"/>).
/// </summary>
public static class PlatformHaptics
{
    private const int PATTERN_COUNT = 3;

    /// <summary>The least time between two pulses of the same pattern; more than one in that time is one felt.</summary>
    internal const double PATTERN_MIN_INTERVAL_SECONDS = 0.050;

    private static readonly Lock Gate = new();
    private static readonly long DefaultMinIntervalTicks = (long)(Stopwatch.Frequency * PATTERN_MIN_INTERVAL_SECONDS);
    private static readonly long[] LastTicks = NewUnsetTicks();
    private static readonly long[] Performed = new long[PATTERN_COUNT];

    private static volatile IPlatformHaptics? current;
    private static int policy = (int)HapticPolicy.Snaps;
    private static Func<bool>? gestureActive;
    private static Func<long>? clock;
    private static long minIntervalTicks = DefaultMinIntervalTicks;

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

    /// <summary>Which patterns are let through, set from the application's setting. <see cref="HapticPolicy.Snaps"/> until it is.</summary>
    public static HapticPolicy Policy
    {
        get => (HapticPolicy)Volatile.Read(ref policy);
        set => Volatile.Write(ref policy, (int)value);
    }

    /// <summary>
    /// Whether a pointer or trackpad gesture is in progress (a button down, or a trackpad phase in the last moment),
    /// set by the input manager. <see cref="Perform(HapticPattern)"/> skips feedback while this test returns false.
    /// Null, as it is until something sets it, lets every pulse through this check.
    /// </summary>
    public static Func<bool>? GestureActive
    {
        get => Volatile.Read(ref gestureActive);
        set => Volatile.Write(ref gestureActive, value);
    }

    /// <summary>Whether <paramref name="pattern"/> is let through under <paramref name="activePolicy"/>.</summary>
    public static bool IsAllowed(HapticPattern pattern, HapticPolicy activePolicy) => activePolicy switch
    {
        HapticPolicy.All => true,
        HapticPolicy.Snaps => pattern is HapticPattern.Alignment or HapticPattern.LevelChange,
        _ => false
    };

    /// <summary>
    /// Performs a haptic feedback pulse if a platform provider is registered and the gate lets it through: the
    /// <see cref="Policy"/> allows the pattern, a gesture is in progress, and the same pattern wasn't performed in the
    /// last 50 ms. From any thread.
    /// </summary>
    public static void Perform(HapticPattern pattern) => Perform(pattern, requireGesture: true);

    /// <summary>
    /// Performs feedback for a discrete action, such as a drawer landing after the pointer has been released or after a
    /// keyboard shortcut. Respects the same platform availability, policy and rate limit as <see cref="Perform(HapticPattern)"/>.
    /// </summary>
    public static void PerformDiscrete(HapticPattern pattern) => Perform(pattern, requireGesture: false);

    private static void Perform(HapticPattern pattern, bool requireGesture)
    {
        IPlatformHaptics? provider = current;
        if (provider is null || !IsAllowed(pattern, Policy))
            return;

        Func<bool>? gesture = requireGesture ? Volatile.Read(ref gestureActive) : null;
        if (gesture is not null && !gesture())
            return;

        int index = (int)pattern;
        if ((uint)index >= PATTERN_COUNT || !TryConsume(index))
            return;

        Interlocked.Increment(ref Performed[index]);
        provider.Perform(pattern);
    }

    /// <summary>How many pulses of <paramref name="pattern"/> passed the gate and reached the provider since start, a debug counter.</summary>
    public static long PerformedCount(HapticPattern pattern)
    {
        int index = (int)pattern;
        return (uint)index < PATTERN_COUNT ? Interlocked.Read(ref Performed[index]) : 0;
    }

    /// <summary>How many pulses of any pattern passed the gate and reached the provider since start, a debug counter.</summary>
    public static long PerformedTotal => PerformedCount(HapticPattern.Generic) + PerformedCount(HapticPattern.Alignment) + PerformedCount(HapticPattern.LevelChange);

    private static bool TryConsume(int index)
    {
        Func<long>? testClock = Volatile.Read(ref clock);
        long now = testClock is not null ? testClock() : Stopwatch.GetTimestamp();
        long interval = Volatile.Read(ref minIntervalTicks);

        while (true)
        {
            long previous = Volatile.Read(ref LastTicks[index]);
            if (previous != long.MinValue && now - previous < interval)
                return false;

            if (Interlocked.CompareExchange(ref LastTicks[index], now, previous) == previous)
                return true;
        }
    }

    private static long[] NewUnsetTicks()
    {
        var ticks = new long[PATTERN_COUNT];
        Array.Fill(ticks, long.MinValue);
        return ticks;
    }

    /// <summary>
    /// Temporarily replaces <see cref="Current"/> for unit tests, with <paramref name="testPolicy"/> (every pattern
    /// unless given), no gesture test unless given, the counters started afresh, and no rate limit unless
    /// <paramref name="testIntervalTicks"/> gives one, on <paramref name="testClock"/> when that is given. Restores all of
    /// it on dispose.
    /// </summary>
    internal static IDisposable UseForTesting(
        IPlatformHaptics? overrideProvider,
        HapticPolicy testPolicy = HapticPolicy.All,
        Func<bool>? testGestureActive = null,
        Func<long>? testClock = null,
        long? testIntervalTicks = null)
    {
        var saved = new Saved(current, Policy, gestureActive, clock, minIntervalTicks, (long[])LastTicks.Clone(), (long[])Performed.Clone());
        lock (Gate)
        {
            current = overrideProvider;
            Policy = testPolicy;
            gestureActive = testGestureActive;
            clock = testClock;
            minIntervalTicks = testIntervalTicks ?? 0;
            Array.Fill(LastTicks, long.MinValue);
            for (int i = 0; i < PATTERN_COUNT; i++)
                Interlocked.Exchange(ref Performed[i], 0);
        }

        return new TestingScope(saved);
    }

    private sealed record Saved(
        IPlatformHaptics? Provider,
        HapticPolicy Policy,
        Func<bool>? GestureActive,
        Func<long>? Clock,
        long MinIntervalTicks,
        long[] LastTicks,
        long[] Performed);

    private sealed class TestingScope(Saved saved) : IDisposable
    {
        private int disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref disposed, 1) != 0)
                return;

            lock (Gate)
            {
                current = saved.Provider;
                Policy = saved.Policy;
                gestureActive = saved.GestureActive;
                clock = saved.Clock;
                minIntervalTicks = saved.MinIntervalTicks;
                Array.Copy(saved.LastTicks, LastTicks, PATTERN_COUNT);
                for (int i = 0; i < PATTERN_COUNT; i++)
                    Interlocked.Exchange(ref Performed[i], saved.Performed[i]);
            }
        }
    }
}
