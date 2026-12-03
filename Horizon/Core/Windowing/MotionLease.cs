using System.Diagnostics;
using System.Runtime.CompilerServices;

using Horizon.Engine;
using Horizon.Platform;

namespace Horizon.Core;

/// <summary>
/// A short, renewable indication that an animation is still advancing. Value-type motions can be copied or
/// abandoned by their owners, so a lease expires automatically if its motion stops stepping.
/// </summary>
public struct MotionLease
{
    private static readonly long WindowTicks = Math.Max(1L, Stopwatch.Frequency / 20);
    private static readonly Counter Active = new();

    private long renewalEpoch;

    /// <summary>Finishes UI motion sooner during critical thermal pressure.</summary>
    public static float PlaybackSpeed =>
        !WindowManager.LegacyFramePacing && PlatformPower.Thermal == ThermalLevel.Critical
            && GameEngine.Instance?.WindowManager.Mode == RunMode.Application ? 2.0f : 1.0f;

    /// <summary>Reports this motion once per time window while it is advancing.</summary>
    public void Renew([CallerFilePath] string file = "", [CallerMemberName] string member = "")
    {
        long epoch = EpochNow();
        if (renewalEpoch == epoch)
            return;

        WindowManager.TraceMotion(file, member);
        Renew(Active, epoch);
    }

    internal void Renew(Counter counter, long epoch)
    {
        if (renewalEpoch == epoch)
            return;

        counter.Renew(renewalEpoch, epoch);
        renewalEpoch = epoch;
    }

    /// <summary>Ends this lease immediately when the motion explicitly stops.</summary>
    public void Release()
    {
        if (renewalEpoch == 0)
            return;

        Active.Release(renewalEpoch, EpochNow());
        renewalEpoch = 0;
    }

    internal static int ActiveCount => Active.ActiveAt(EpochNow());

    private static long EpochNow() => Stopwatch.GetTimestamp() / WindowTicks + 1;

    internal sealed class Counter
    {
        private readonly Lock gate = new();
        private long epoch;
        private int current, previous;

        internal void Renew(long old, long now)
        {
            lock (gate)
            {
                Advance(now);
                if (now == epoch)
                {
                    if (old == epoch - 1 && previous > 0)
                        previous--;
                    current++;
                }
                else if (now == epoch - 1)
                {
                    previous++;
                }
            }
        }

        internal void Release(long old, long now)
        {
            lock (gate)
            {
                Advance(now);
                if (old == epoch && current > 0)
                    current--;
                else if (old == epoch - 1 && previous > 0)
                    previous--;
            }
        }

        internal int ActiveAt(long now)
        {
            lock (gate)
            {
                Advance(now);
                return current + previous;
            }
        }

        private void Advance(long now)
        {
            if (now <= epoch)
                return;

            previous = now == epoch + 1 ? current : 0;
            current = 0;
            epoch = now;
        }
    }
}
