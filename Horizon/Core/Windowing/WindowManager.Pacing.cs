using System.Diagnostics;
using System.Globalization;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Core;

public partial class WindowManager
{
    private const string FRAME_TRACE_VARIABLE = "HORIZON_FRAME_TRACE";

    private FrameTrace? frameTrace;
    private long renderDemandWakes;
    private long traceTargetTicks;

    /// <summary>Records a bounded sample of render-loop timing without writing files on the render thread.</summary>
    public bool RecordFramePacing(string path, TimeSpan duration)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        if (duration <= TimeSpan.Zero || duration > TimeSpan.FromMinutes(1))
            throw new ArgumentOutOfRangeException(nameof(duration));

        var trace = new FrameTrace(
            Path.GetFullPath(path), duration, Stopwatch.GetTimestamp(),
            Interlocked.Read(ref renderDemandWakes), DisplayTiming.RefreshHz, TracePresentMode);
        if (Interlocked.CompareExchange(ref frameTrace, trace, null) is not null)
            return false;

        _ = FinishFrameTrace(trace);
        return true;
    }

    // Swapchain creation and presentation run on the render thread. The recorder also reads the last mode
    // from the command thread, so a trace of a fully covered window can report it without waiting for a frame.
    [ThreadStatic] private static long presentCallTicks;
    [ThreadStatic] private static bool tracingPresent;
    private static string? tracePresentMode;

    internal static string TracePresentMode => Volatile.Read(ref tracePresentMode) ?? "unknown";

    internal static void SetTracePresentMode(string mode)
    {
        if (string.Equals(Interlocked.Exchange(ref tracePresentMode, mode), mode, StringComparison.Ordinal))
            return;

        Log.Info($"[Window Manager] Vulkan present mode {mode}.");
    }

    internal static long BeginTracePresent() => tracingPresent ? Stopwatch.GetTimestamp() : 0;

    internal static void EndTracePresent(long started)
    {
        if (started != 0)
            presentCallTicks = Stopwatch.GetTimestamp() - started;
    }

    private async Task FinishFrameTrace(FrameTrace trace)
    {
        await Task.Delay(trace.Duration).ConfigureAwait(false);
        Interlocked.CompareExchange(ref frameTrace, null, trace);
        try
        {
            trace.Write(Interlocked.Read(ref renderDemandWakes));
            Log.Info($"[{Name}] Frame pacing trace saved to {trace.Path}");
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Log.Warning($"[{Name}] Could not write frame pacing trace: {e.Message}");
        }
    }

    private readonly record struct FrameSample(
        string Level, double TargetHz, double DisplayHz, long DemandTicks, long CalmTicks, long ClockTicks,
        long Started, long Ended, long PresentTicks, long TargetTicks, string PresentMode);

    private sealed class FrameTrace(string path, TimeSpan duration, long started, long firstWake, double displayHz, string presentMode)
    {
        private readonly List<FrameSample> frames = [];
        private readonly Lock gate = new();

        public string Path { get; } = path;
        public TimeSpan Duration { get; } = duration;

        public void Add(FrameSample frame)
        {
            if (frame.Started >= started && Stopwatch.GetElapsedTime(started, frame.Started) <= Duration)
            {
                lock (gate)
                {
                    frames.Add(frame);
                }
            }
        }

        private static double Ms(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;

        public void Write(long finalWake)
        {
            FrameSample[] samples;
            lock (gate) samples = [.. frames];

            Directory.CreateDirectory(System.IO.Path.GetDirectoryName(Path)!);
            using var file = new StreamWriter(Path);
            file.WriteLine($"Frame pacing trace ({Duration.TotalSeconds:F0} s, stopwatch frequency {Stopwatch.Frequency} Hz)");
            file.WriteLine("time_ms\tlevel\ttarget_hz\tdisplay_hz\tdemand_wait_ms\tcalm_wait_ms\tclock_wait_ms\tcpu_ms\tpresent_ms\tpresent_return_ms\tdisplay_target_ticks");
            List<double> intervals = [];
            Dictionary<(string Level, double Hz), (int Frames, List<double> Intervals)> levels = [];
            for (int i = 0; i < samples.Length; i++)
            {
                FrameSample frame = samples[i];
                var key = (frame.Level, frame.TargetHz);
                if (!levels.TryGetValue(key, out var level))
                    level = (0, []);
                level.Frames++;
                levels[key] = level;
                if (i > 0)
                {
                    FrameSample previous = samples[i - 1];
                    double interval = Ms(frame.Started - previous.Started);
                    intervals.Add(interval);
                    if (previous.Level == frame.Level && previous.TargetHz == frame.TargetHz)
                        level.Intervals.Add(interval);
                }

                file.WriteLine(FormattableString.Invariant(
                    $"{Ms(frame.Started - started):F3}\t{frame.Level}\t{frame.TargetHz:F2}\t{frame.DisplayHz:F2}\t{Ms(frame.DemandTicks):F3}\t{Ms(frame.CalmTicks):F3}\t{Ms(frame.ClockTicks):F3}\t{Ms(frame.Ended - frame.Started - frame.PresentTicks):F3}\t{Ms(frame.PresentTicks):F3}\t{Ms(frame.Ended - started):F3}\t{frame.TargetTicks}"));
            }

            int missed = 0, eligible = 0;
            foreach (var (key, level) in levels)
            {
                (int late, int within) = CountIntervals(level.Intervals, key.Hz);
                missed += late;
                if (key.Hz > 0.0) eligible += level.Intervals.Count;
                file.WriteLine(FormattableString.Invariant(
                    $"{key.Level} @ {key.Hz:F2} Hz: frames={level.Frames}, p95={Percentile(level.Intervals, 0.95):F2} ms, missed={late}/{level.Intervals.Count}, within_2ms={within}/{level.Intervals.Count}"));
            }

            double lastHz = samples.Length > 0 ? samples[^1].DisplayHz : displayHz;
            string lastMode = samples.Length > 0 ? samples[^1].PresentMode : presentMode;
            double wakeRate = (finalWake - firstWake) / Duration.TotalSeconds;
            file.WriteLine(FormattableString.Invariant(
                $"Summary: frames={samples.Length}, fps={samples.Length / Duration.TotalSeconds:F2}, interval p50/p95/p99={Percentile(intervals, 0.50):F2}/{Percentile(intervals, 0.95, sorted: true):F2}/{Percentile(intervals, 0.99, sorted: true):F2} ms, missed={missed}/{eligible}, render_demand_wakes/s={wakeRate:F2}, present={lastMode}, display={lastHz:F2} Hz"));
        }

        private static (int Missed, int Within) CountIntervals(List<double> intervals, double hz)
        {
            if (hz <= 0.0)
                return default;

            double period = 1000.0 / hz;
            int missed = 0, within = 0;
            foreach (double interval in intervals)
            {
                if (interval > 1.5 * period) missed++;
                if (Math.Abs(interval - period) <= 2.0) within++;
            }

            return (missed, within);
        }

        private static double Percentile(List<double> intervals, double quantile, bool sorted = false)
        {
            if (intervals.Count == 0)
                return 0.0;

            if (!sorted) intervals.Sort();
            return intervals[(int)Math.Ceiling(quantile * intervals.Count) - 1];
        }
    }
}
