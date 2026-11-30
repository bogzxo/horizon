using System.Diagnostics;

using Horizon.Core.Threading;

namespace Horizon.Tests.Core;

[Collection(RealProcessesCollection.NAME)]
public sealed class LoopTimingWaitTests
{
    [Fact]
    public void ASignalledEventEndsTheWaitAndIsConsumed()
    {
        using var wake = new AutoResetEvent(true);

        Assert.True(LoopTiming.WaitFor(wake, 5));
        Assert.False(LoopTiming.WaitFor(wake, 0));
    }

    [Fact]
    public void WindowsTimeoutHonoursTheDeadlineWithoutSharpeningTheSystemTimer()
    {
        if (!LoopTiming.HasHighResolutionTimer ||
            string.Equals(Environment.GetEnvironmentVariable("HORIZON_WIN_WAITS"), "legacy", StringComparison.OrdinalIgnoreCase))
            return;

        Assert.False(LoopTiming.IsTimerSharp);
        using var wake = new AutoResetEvent(false);
        long start = Stopwatch.GetTimestamp();
        Assert.False(LoopTiming.WaitFor(wake, 0.0208));

        // Scheduler load can delay a runnable thread. The timing benchmark measures the upper bound.
        Assert.True(Stopwatch.GetElapsedTime(start).TotalMilliseconds >= 18.8);
        Assert.False(LoopTiming.IsTimerSharp);
    }
}
