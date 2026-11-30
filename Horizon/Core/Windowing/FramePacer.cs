using System.Diagnostics;

using Horizon.Platform;

namespace Horizon.Core;

internal enum FrameDemand
{
    Hidden,
    Idle,
    UnfocusedStreaming,
    Streaming,
    Animating,
    Interactive
}

internal readonly record struct FramePacing(FrameDemand Demand, double TargetHz);

/// <summary>Chooses a display divisor and holds demand reductions briefly across gaps in activity.</summary>
internal sealed class FramePacer
{
    private static readonly long LoweringDelay = Stopwatch.Frequency * 150 / 1000;
    private long lastDemand;
    private long streamingUntil;
    private FrameDemand demand;

    // The scene updates this on the simulation thread. The render thread reads it between frames.
    internal bool SetStreaming(bool active, long now)
    {
        if (active == (Volatile.Read(ref streamingUntil) == long.MaxValue))
            return false;

        Volatile.Write(ref streamingUntil, active ? long.MaxValue : now + LoweringDelay);
        return true;
    }

    internal bool HasStreamingDemand(long now) => now < Volatile.Read(ref streamingUntil);

    internal FramePacing Update(long now, FrameDemand requested, double refreshHz, double configuredHz,
        bool lowPower, bool battery, ThermalLevel thermal)
    {
        if (requested >= demand || requested == FrameDemand.Hidden || now - lastDemand >= LoweringDelay)
        {
            demand = requested;
            lastDemand = now;
        }

        return new FramePacing(demand, TargetRate(demand, refreshHz, configuredHz, lowPower, battery, thermal));
    }

    internal static double TargetRate(FrameDemand demand, double refreshHz, double configuredHz,
        bool lowPower, bool battery, ThermalLevel thermal)
    {
        if (demand is FrameDemand.Idle or FrameDemand.Hidden)
            return 0.0;

        bool critical = thermal >= ThermalLevel.Critical;
        bool serious = thermal >= ThermalLevel.Serious;
        double refresh = PositiveRate(refreshHz) ? refreshHz : PositiveRate(configuredHz) ? configuredHz : 120.0;
        double ceiling = PositiveRate(configuredHz) ? Math.Min(refresh, configuredHz) : refresh;
        if (critical)
            ceiling = Math.Min(ceiling, 30.0);
        else if (lowPower || serious)
            ceiling = Math.Min(ceiling, 60.0);

        double desired = demand switch
        {
            FrameDemand.UnfocusedStreaming => lowPower || battery || serious ? 5.0 : 10.0,
            FrameDemand.Streaming => critical ? 10.0 : lowPower || battery ? 15.0 : serious ? 20.0 : 30.0,
            _ => ceiling
        };

        // Rates like 59.94 stay at their exact reported frequency. A requested ceiling of 60 on a
        // 144 Hz screen becomes 48 Hz (every third refresh), keeping all frames the same length.
        return refresh / Math.Max(1.0, Math.Ceiling(refresh / Math.Min(ceiling, desired)));
    }

    private static bool PositiveRate(double hz) => double.IsFinite(hz) && hz > 0.0;
}
