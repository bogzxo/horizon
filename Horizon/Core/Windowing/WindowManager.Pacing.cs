using System.Diagnostics;
using Horizon.Core.Threading;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Core;

public partial class WindowManager
{
    private const string FRAME_TRACE_VARIABLE = "HORIZON_FRAME_TRACE";
    private const string DISPLAY_HZ_VARIABLE = "HORIZON_DISPLAY_HZ";

    private static readonly double DisplayHzOverride = double.TryParse(
        Environment.GetEnvironmentVariable(DISPLAY_HZ_VARIABLE), System.Globalization.NumberStyles.Float,
        System.Globalization.CultureInfo.InvariantCulture, out double hz) && hz is >= 1.0 and <= 1000.0
        ? hz : 0.0;

    /// <summary>Uses the previous application pacing policy for comparison when requested at launch.</summary>
    public static bool LegacyFramePacing { get; } = string.Equals(
        Environment.GetEnvironmentVariable("HORIZON_PACING"), "legacy", StringComparison.OrdinalIgnoreCase);

    /// <summary>Additional application frame ceiling, in Hz. Return zero to follow the display.</summary>
    public Func<double>? ApplicationFrameRateLimit { private get; set; }

    /// <summary>Keeps streaming frames scheduled between updates while the scene has visible streaming work.
    /// Clear when the work ends or the scene leaves. Call from the simulation thread.</summary>
    public void SetStreamingFrames(bool active)
    {
        if (pacer.SetStreaming(active, Stopwatch.GetTimestamp()) && UsesDisplayPacing)
            WakePacer();
    }

    private readonly FramePacer pacer = new();
    private FramePacing pacing;
    private double preferredHz = -1.0;
    private (FrameDemand Demand, bool Hidden, bool Dormant, bool BackgroundWork)? renderEfficiency;
    private double pacedAt;
    private long lastDisplayTarget;
    private volatile bool windowOccluded;
    private long lastPaintChange;
    private int isolatedPaintPending, isolatedPaintReady;
    private bool useLatestSnapshot;

    private bool UsesDisplayPacing => !LegacyFramePacing && Mode == RunMode.Application && Display.VSync
        && (Behaviour & ApplicationBehaviour.DrawOnChange) != 0;

    private bool PacingHidden => dormant || windowMinimised || windowOccluded;

    private bool HiddenFrameWork => simulation is null || exclusiveRequested || EntityLifecycle.HasWork
        || !surfaceRequests.IsEmpty;

    private double ReportedRefreshHz => DisplayHzOverride > 0.0 ? DisplayHzOverride : DisplayTiming.RefreshHz;

    private void TakeOcclusion(bool occluded)
    {
        if (windowOccluded == occluded)
            return;

        windowOccluded = occluded;
        if (!UsesDisplayPacing)
            return;

        UpdateIdlePeriod();
        WakePacer();
        if (!occluded)
            Wake();
    }

    private void WakePacer()
    {
        if (renderStopping || disposed)
            return;
        frameWanted.Set();
        calmWake.Set();
    }

    private bool DeferIsolatedPaint()
    {
        long now = Stopwatch.GetTimestamp();
        long previous = Interlocked.Exchange(ref lastPaintChange, now);

        // A caret blink or other isolated update needs one fresh snapshot. A run of paint changes
        // still gets a frame window so the compositor can interpolate between snapshots.
        if (now - previous < Stopwatch.Frequency / 4 || InputLately || SmoothNow || MotionLease.ActiveCount > 0)
            return false;

        Interlocked.Exchange(ref isolatedPaintPending, 1);
        return true;
    }

    private void WakeForIsolatedPaint()
    {
        if (disposed || Interlocked.Exchange(ref isolatedPaintPending, 0) == 0 || PacingHidden)
            return;

        Volatile.Write(ref isolatedPaintReady, 1);
        frameWanted.Set();
    }

    private void WaitForDisplayDemand()
    {
        while (!renderStopping)
        {
            if (PacingHidden)
            {
                UpdatePacing(FrameDemand.Hidden);
                if (HiddenFrameWork)
                    return;

                frameWanted.WaitOne();
                Interlocked.Increment(ref renderDemandWakes);
                continue;
            }

            long now = Stopwatch.GetTimestamp();
            if (now < Volatile.Read(ref drawUntil) || pacer.HasStreamingDemand(now) || HiddenFrameWork || MotionLease.ActiveCount > 0)
            {
                Interlocked.Exchange(ref isolatedPaintReady, 0);
                UpdatePacing(DemandFor(now));
                return;
            }

            if (Interlocked.Exchange(ref isolatedPaintReady, 0) != 0)
            {
                UpdatePacing(FrameDemand.Idle);
                pacing = new FramePacing(FrameDemand.Idle, 0.0);
                useLatestSnapshot = true;
                return;
            }

            // There is nothing to draw while the lowering delay runs. Park the display clock
            // right away and keep the heartbeat available for the next visible change.
            UpdatePacing(FrameDemand.Idle);
            bool signalled = LoopTiming.WaitFor(frameWanted, HEARTBEAT_MS / 1000.0);
            Interlocked.Increment(ref renderDemandWakes);
            if (!signalled && !PacingHidden)
            {
                UpdatePacing(FrameDemand.Idle);
                return;
            }
        }
    }

    private FrameDemand DemandFor(long now)
    {
        if (UncappedFramesFor(now, Volatile.Read(ref uncappedUntil))
            || now - Volatile.Read(ref lastInput) < IdleThreshold(PlatformPower.IsLowPowerMode) * Stopwatch.Frequency)
            return FrameDemand.Interactive;

        if (now < Volatile.Read(ref smoothUntil) || MotionLease.ActiveCount > 0 || HiddenFrameWork)
            return FrameDemand.Animating;

        return windowFocused ? FrameDemand.Streaming : FrameDemand.UnfocusedStreaming;
    }

    private void UpdatePacing(FrameDemand demand)
    {
        pacing = pacer.Update(Stopwatch.GetTimestamp(), demand, ReportedRefreshHz, ConfiguredRate(),
            PlatformPower.IsLowPowerMode, PlatformPower.IsOnBattery, PlatformPower.Thermal);
        SetDisplayHint(demand == FrameDemand.Idle ? 0.0 : pacing.TargetHz);

        // A dormant application has put its scene away. Outside that state the render loop cannot
        // tell whether a task, agent or terminal is still working, so treat that work as active.
        bool asleep = dormant;
        var efficiency = (Demand: pacing.Demand, Hidden: PacingHidden, Dormant: asleep, BackgroundWork: !asleep || HiddenFrameWork);
        if (renderEfficiency != efficiency)
        {
            renderEfficiency = efficiency;
            SimulationLoop.UpdateRenderEfficiency(efficiency.Hidden, efficiency.Dormant, efficiency.BackgroundWork);
        }
    }

    private double ConfiguredRate()
    {
        double period = framePeriod;
        double limit = ApplicationFrameRateLimit?.Invoke() ?? 0.0;
        if (period <= 0.0)
            return limit;
        return limit > 0.0 ? Math.Min(1.0 / period, limit) : 1.0 / period;
    }

    private void HintInteractiveRate(long now, long previousInput)
    {
        if (!OperatingSystem.IsMacOS() || !UsesDisplayPacing || PacingHidden
            || now - previousInput < IdleThreshold(PlatformPower.IsLowPowerMode) * Stopwatch.Frequency)
            return;

        // Interrupt a slow display link with the new rate before waiting for the next render turn.
        double rate = FramePacer.TargetRate(FrameDemand.Interactive, ReportedRefreshHz, ConfiguredRate(),
            PlatformPower.IsLowPowerMode, PlatformPower.IsOnBattery, PlatformPower.Thermal);
        host.Window?.SetPreferredFrameRate(rate);
    }

    private void SetDisplayHint(double hz)
    {
        if (preferredHz == hz)
            return;

        preferredHz = hz;
        lastDisplayTarget = 0;
        if (hz <= 0.0)
            pacedAt = 0.0;

        host.Window?.SetPreferredFrameRate(hz);
    }

    private void WaitForDisplayFrame(bool liveResize)
    {
        if (pacing.TargetHz <= 0.0)
            return;

        double period = 1.0 / pacing.TargetHz;
        double frequency = Stopwatch.Frequency;
        double now = Stopwatch.GetTimestamp() / frequency;
        double due = pacedAt == 0.0 ? now : pacedAt + period;

        // Vsync providers can run faster than the preferred rate (for example, on fixed-rate displays).
        // Accept only a refresh on or after our chosen divisor, with a small tolerance for clock conversion.
        if (!liveResize && host.Window is { HasVsyncSignal: true } window)
        {
            double until = now + 2.0 * period;
            while (!renderStopping && !PacingHidden)
            {
                double remaining = until - Stopwatch.GetTimestamp() / frequency;
                if (remaining <= 0.0 || !window.WaitForVsync((int)Math.Ceiling(remaining * 1000.0), out long target))
                    break;

                long heardAt = Stopwatch.GetTimestamp();
                if (calmWake.WaitOne(0))
                    UpdatePacing(DemandFor(heardAt));

                period = 1.0 / pacing.TargetHz;
                long eligible = lastDisplayTarget == 0 ? 0 : lastDisplayTarget + (long)((period - 0.0005) * frequency);
                long available = target == 0 ? heardAt : target;
                if (available >= eligible)
                {
                    traceTargetTicks = target;
                    lastDisplayTarget = available;
                    pacedAt = heardAt / frequency;
                    return;
                }
            }
        }

        // Keep an absolute schedule on the timer path. If we fall a full frame behind, start again
        // from now so one late frame cannot trigger a burst of catch-up frames.
        while (!renderStopping && !PacingHidden)
        {
            now = Stopwatch.GetTimestamp() / frequency;
            if (now >= due)
                break;

            if (liveResize)
            {
                // Submit the new geometry as soon as layout finishes. Waiting for the display's
                // next signal would leave DWM one more refresh with the old client image.
                if (LoopTiming.WaitFor(resizeLayoutPublished, due - now))
                {
                    pacedAt = Stopwatch.GetTimestamp() / frequency;
                    return;
                }
            }
            else if (LoopTiming.WaitFor(calmWake, due - now))
            {
                UpdatePacing(DemandFor(Stopwatch.GetTimestamp()));
                period = 1.0 / pacing.TargetHz;
                due = pacedAt == 0.0 ? now : pacedAt + period;
            }
        }
        pacedAt = Math.Max(due, now - period * 0.5);
    }

    private void WaitForForcedDisplaySpacing()
    {
        if (DisplayHzOverride <= 0.0 || lastFrame == 0)
            return;

        // A forced rate can be slower than the native display link. When the previous frame
        // started late, keep starts separated even if the next native deadline comes early.
        double earliest = lastFrame / (double)Stopwatch.Frequency + 0.912 / DisplayHzOverride;
        while (!renderStopping && !PacingHidden)
        {
            double left = earliest - Stopwatch.GetTimestamp() / (double)Stopwatch.Frequency;
            if (left <= 0.0)
                return;
            LoopTiming.WaitFor(calmWake, left);
        }
    }

    private FrameTrace? frameTrace;
    private static FrameTrace? motionTrace;

    internal static void TraceMotion(string file, string member)
    {
        Volatile.Read(ref motionTrace)?.AddMotion(file, member);
    }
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
            Interlocked.Read(ref renderDemandWakes), ReportedRefreshHz, TracePresentMode);
        if (Interlocked.CompareExchange(ref frameTrace, trace, null) is not null)
            return false;

        Volatile.Write(ref motionTrace, trace);
        _ = FinishFrameTrace(trace);
        return true;
    }

    // Swapchain creation and presentation run on the render thread. The recorder also reads the last mode
    // from the command thread, so a trace of a fully covered window can report it without waiting for a frame.
    [ThreadStatic] private static long presentCallTicks;
    [ThreadStatic] private static long presentReturned;
    [ThreadStatic] private static long acquireCallTicks;
    [ThreadStatic] private static PresentFeedback presentFeedback;
    [ThreadStatic] private static bool tracingPresent;
    private static string? tracePresentMode;

    internal static string TracePresentMode => Volatile.Read(ref tracePresentMode) ?? "unknown";

    internal static void SetTracePresentMode(string mode)
    {
        if (string.Equals(Interlocked.Exchange(ref tracePresentMode, mode), mode, StringComparison.Ordinal))
            return;

        Log.Info($"[Window Manager] Vulkan present mode {mode}.");
    }

    internal static bool IsRecordingPresentation => tracingPresent;

    internal static long BeginTracePresent() => tracingPresent ? Stopwatch.GetTimestamp() : 0;

    internal static void EndTracePresent(long started)
    {
        if (started == 0)
            return;
        presentReturned = Stopwatch.GetTimestamp();
        presentCallTicks = presentReturned - started;
    }

    internal static void EndTraceAcquire(long started)
    {
        if (started != 0)
            acquireCallTicks = Stopwatch.GetTimestamp() - started;
    }

    internal static void RecordPresentFeedback(uint submittedId, uint completedId, ulong actualTime, ulong earliestTime, ulong margin) =>
        presentFeedback = new PresentFeedback(submittedId, completedId, actualTime, earliestTime, margin);

    private readonly record struct PresentFeedback(uint SubmittedId, uint CompletedId, ulong ActualTime, ulong EarliestTime, ulong Margin);

    private async Task FinishFrameTrace(FrameTrace trace)
    {
        int seconds = (int)Math.Ceiling(trace.Duration.TotalSeconds);
        for (int second = 0; second < seconds; second++)
        {
            await Task.Delay(trace.TimeUntilSecond(second + 1)).ConfigureAwait(false);
            string sources = trace.MotionAt(second);
            Log.Info($"[Frame pacing] Second {second + 1} motion requests and renewals: {sources}.");
        }

        Interlocked.CompareExchange(ref motionTrace, null, trace);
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
        long Started, long Ended, long AcquireTicks, long PresentTicks, long PresentReturned, long TargetTicks,
        string PresentMode, PresentFeedback Feedback);

    private sealed class FrameTrace(string path, TimeSpan duration, long started, long firstWake, double displayHz, string presentMode)
    {
        private readonly List<FrameSample> frames = [];
        private readonly Dictionary<(int Second, string File, string Member), int> motion = [];
        private readonly Lock gate = new();

        public string Path { get; } = path;
        public TimeSpan Duration { get; } = duration;

        public TimeSpan TimeUntilSecond(int second)
        {
            TimeSpan deadline = TimeSpan.FromSeconds(Math.Min(second, Duration.TotalSeconds));
            TimeSpan left = deadline - Stopwatch.GetElapsedTime(started);
            return left > TimeSpan.Zero ? left : TimeSpan.Zero;
        }

        public void AddMotion(string file, string member)
        {
            double elapsed = Stopwatch.GetElapsedTime(started).TotalSeconds;
            if (elapsed >= Duration.TotalSeconds)
                return;

            var key = ((int)elapsed, file, member);
            lock (gate)
                motion[key] = motion.GetValueOrDefault(key) + 1;
        }

        public string MotionAt(int second)
        {
            lock (gate)
                return Describe(motion.Where(entry => entry.Key.Second == second)
                    .Select(entry => (entry.Key.File, entry.Key.Member, entry.Value)));
        }

        private static string Describe(IEnumerable<(string File, string Member, int Count)> entries)
        {
            string sources = string.Join(", ", entries.OrderByDescending(entry => entry.Count)
                .Select(entry => $"{System.IO.Path.GetFileNameWithoutExtension(entry.File)}.{entry.Member}={entry.Count}"));
            return sources.Length == 0 ? "none" : sources;
        }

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
            string motionSummary;
            lock (gate)
            {
                samples = [.. frames];
                motionSummary = Describe(motion.GroupBy(entry => (entry.Key.File, entry.Key.Member))
                    .Select(group => (group.Key.File, group.Key.Member, group.Sum(entry => entry.Value))));
            }

            Directory.CreateDirectory(System.IO.Path.GetDirectoryName(Path)!);
            using var file = new StreamWriter(Path);
            file.WriteLine($"Frame pacing trace ({Duration.TotalSeconds:F0} s, stopwatch frequency {Stopwatch.Frequency} Hz)");
            file.WriteLine("time_ms\tlevel\ttarget_hz\tdisplay_hz\tdemand_wait_ms\tcalm_wait_ms\tclock_wait_ms\tcpu_ms\tacquire_ms\tpresent_ms\tpresent_return_ms\tdisplay_target_ticks\tsubmitted_present_id\tcompleted_present_id\tactual_present_ns\tearliest_present_ns\tpresent_margin_ns");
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
                    $"{Ms(frame.Started - started):F3}\t{frame.Level}\t{frame.TargetHz:F2}\t{frame.DisplayHz:F2}\t{Ms(frame.DemandTicks):F3}\t{Ms(frame.CalmTicks):F3}\t{Ms(frame.ClockTicks):F3}\t{Ms(frame.Ended - frame.Started - frame.PresentTicks - frame.AcquireTicks):F3}\t{Ms(frame.AcquireTicks):F3}\t{Ms(frame.PresentTicks):F3}\t{(frame.PresentReturned == 0 ? 0.0 : Ms(frame.PresentReturned - started)):F3}\t{frame.TargetTicks}\t{frame.Feedback.SubmittedId}\t{frame.Feedback.CompletedId}\t{frame.Feedback.ActualTime}\t{frame.Feedback.EarliestTime}\t{frame.Feedback.Margin}"));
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

            for (int second = 0; second < Math.Ceiling(Duration.TotalSeconds); second++)
                file.WriteLine($"Motion at second {second + 1}: {MotionAt(second)}");

            double lastHz = samples.Length > 0 ? samples[^1].DisplayHz : displayHz;
            string lastMode = samples.Length > 0 ? samples[^1].PresentMode : presentMode;
            double wakeRate = (finalWake - firstWake) / Duration.TotalSeconds;
            file.WriteLine(FormattableString.Invariant(
                $"Summary: frames={samples.Length}, fps={samples.Length / Duration.TotalSeconds:F2}, interval p50/p95/p99={Percentile(intervals, 0.50):F2}/{Percentile(intervals, 0.95, sorted: true):F2}/{Percentile(intervals, 0.99, sorted: true):F2} ms, missed={missed}/{eligible}, render_demand_wakes/s={wakeRate:F2}, present={lastMode}, display={lastHz:F2} Hz, motion={motionSummary}"));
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
