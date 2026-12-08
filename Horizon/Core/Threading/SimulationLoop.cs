using System.Diagnostics;

using Horizon.Logging;
using Horizon.Logging.Loggers;

namespace Horizon.Core.Threading;

/// <summary>
/// What a <see cref="SimulationLoop"/> runs. Every call is made on the loop's thread, one tick at a time.
/// </summary>
public interface ISimulationHost
{
    /// <summary>Called before anything of a tick is done. The place to wait for whoever else has to be kept out.</summary>
    void BeginTick();

    /// <summary>Moves the state of the game on, see <c>Entity.UpdateState</c>.</summary>
    void UpdateState(float dt);

    /// <summary>Steps the physics, always by the same length of time, see <c>Entity.UpdatePhysics</c>.</summary>
    void UpdatePhysics(float dt);

    /// <summary>
    /// Called once everything of a tick is done, the moment to publish what the game looks like now.
    /// </summary>
    /// <param name="tick">Which tick it was, counting from 1.</param>
    /// <param name="stamp">The moment (stopwatch ticks) the game is at now, which is when this tick was due.</param>
    /// <param name="time">How long (in seconds) the game has been simulated for.</param>
    void EndTick(long tick, long stamp, double time);
}

/// <summary>
/// The thread the game is simulated on, the logic and the physics of the game, one tick after another, on a clock of
/// their own, whatever the frames are doing.
/// <para>
/// The loop ticks as often as the faster of the two wants to go. Each of them keeps its own time. The physics steps by
/// the same length of time every time, as often as its rate says (what it comes to then doesn't depend on how busy the
/// machine was), the logic is told how long it has been since its last turn, which at the same rate as the ticks is
/// one tick every time. A tick is logic first, then physics, then whatever the host does at the end of it (publish a
/// snapshot), so what is read from the input in a tick has moved things by the end of the same tick.
/// </para>
/// <para>
/// Between two ticks the thread sleeps for as long as it safely can and only spins for the last stretch, see
/// <see cref="LoopTiming.WaitUntil"/>. A loop that falls behind makes up for up to a few ticks in a row, and lets the
/// rest go rather than racing to catch up with something it never will.
/// </para>
/// </summary>
public sealed class SimulationLoop : IDisposable
{
    /// <summary>Optional platform integration for the application render and simulation threads.</summary>
    public interface IPlatformThreading
    {
        /// <summary>Captures the calling simulation thread until the returned registration is disposed.</summary>
        IDisposable? RegisterSimulationThread();

        /// <summary>Called on the application render thread when its work or visibility changes.</summary>
        void UpdateRenderEfficiency(bool hidden, bool dormant, bool backgroundWorkActive);

        /// <summary>Reports which timer path the calling thread actually took.</summary>
        void WaitTimerChanged(string mode);
    }

    private static IPlatformThreading? platformThreading;

    /// <summary>Installs the host's thread integration for as long as the registration is held.</summary>
    public static IDisposable RegisterPlatformThreading(IPlatformThreading provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        return new PlatformThreadingRegistration(provider, Interlocked.Exchange(ref platformThreading, provider));
    }

    private sealed class PlatformThreadingRegistration(IPlatformThreading provider, IPlatformThreading? previous) : IDisposable
    {
        public void Dispose() => Interlocked.CompareExchange(ref platformThreading, previous, provider);
    }

    /// <summary>The available interruptible timer path before the first wait on a loop thread.</summary>
    public static string WaitTimerMode => LoopTiming.AvailableWaitTimerMode;

    internal static void ReportWaitTimerMode(string mode) => Volatile.Read(ref platformThreading)?.WaitTimerChanged(mode);

    /// <summary>
    /// Supplies the current application state from the render thread, including before a dormant wait.
    /// Treat unknown background work as active.
    /// </summary>
    public static void UpdateRenderEfficiency(bool hidden, bool dormant, bool backgroundWorkActive) =>
        Volatile.Read(ref platformThreading)?.UpdateRenderEfficiency(hidden, dormant, backgroundWorkActive);

    // The most ticks made in a row to catch up after falling behind, what is left after that is let go
    private const int MAX_CATCH_UP = 4;

    // The longest an idle tick is, a machine that slept for a minute doesn't hand the game a minute in one go
    private const double MAX_STRETCH = 0.25;

    // Leeway when deciding whether the logic or the physics is due, so the rounding of adding up ticks never skips a turn
    private const double DUE_SLACK = 1e-9;

    private readonly ISimulationHost host;
    private readonly Func<long> clock;
    private readonly Thread? thread;
    private volatile bool running;

    private readonly double tickPeriod, logicPeriod, physicsPeriod;
    private readonly double frequency = Stopwatch.Frequency;

    // When the next tick is due, in stopwatch ticks (kept as a double so the periods add up without drifting)
    private double next = double.NaN;
    private double logicOwed, physicsOwed;

    // When each of them last had a turn (stopwatch ticks), which is how often they really come round is known
    private long lastTickAt, lastLogicAt, lastPhysicsAt;

    // Idle, the loop sleeps for longer between ticks until it is woken, and the tick after that is as long as the time
    // that really went by (NaN for an ordinary tick), so the caret and a fade keep their pace at the slower rate
    private readonly AutoResetEvent wake = new(false);
    private double stretch = double.NaN;
    private long lastStamp;
    private bool advanceLogic;
    private int resyncRequested;

    // A desktop resize needs layout as soon as its new size arrives, even between regular ticks.
    internal Func<bool>? LayoutPending { get; init; }

    /// <summary>
    /// Asked after every tick whether nothing is happening, for a program that isn't a game (an editor) and has no need of
    /// a hundred and twenty ticks a second while nobody touches it. Null, it never idles, which is what a game wants.
    /// </summary>
    public Func<bool>? IsIdle { get; set; }

    /// <summary>
    /// Asked after every tick that isn't idle: how long the next one may wait, in seconds, 0 for the loop's own rate. For
    /// an application whose screen is changing with nobody touching it (an agent's chat streaming in, a build's output),
    /// which wants its changes shown, not a hundred and twenty ticks a second of them. The frames between two ticks are
    /// put together as they always are, so what moves still moves smoothly. Woken (input, work finished) it ticks at once.
    /// </summary>
    public Func<double>? CalmPeriod { get; set; }

    /// <summary>
    /// Whether a loop that falls behind makes a single tick as long as the time that went by instead of ticks one after
    /// another to catch up, for a program that isn't a game (an editor), where what moves keeps to real time and the
    /// physics, stepped by its own clock, is nothing to keep in step. Off, a game catches up the way it always did.
    /// </summary>
    public bool StretchWhenBehind { get; set; }

    /// <summary>Spins for the end of each timed wait for game pacing. Applications use the timer alone.</summary>
    public bool PrecisePacing { get; set; } = true;

    /// <summary>Whether this loop currently holds Windows' global 1 ms timer sharp (for diagnostics and tests).</summary>
    internal bool SharpenedTimer { get; private set; }

    /// <summary>How long it sleeps between ticks while idle, in seconds, unless it is woken first.</summary>
    public double IdlePeriod { get; set; } = 0.05;

    private double idleDeadline = double.PositiveInfinity;

    /// <summary>Requests an idle tick for a timed UI change. Simulation thread; renewed by each tick that needs it.</summary>
    public void RequestTickIn(double seconds)
    {
        if (double.IsFinite(seconds) && seconds >= 0)
            idleDeadline = Math.Min(idleDeadline, clock() / frequency + seconds);
    }

    internal double IdleWaitSeconds => Math.Max(0, Math.Min(IdlePeriod, idleDeadline - clock() / frequency));

    /// <summary>
    /// Wakes the loop out of an idle sleep for a tick at once, something happened (the mouse moved). From any thread, and
    /// after the loop has stopped it does nothing. A file watcher of Dusk's woke it as Hex was closing, after its handle
    /// had gone, and Hex fell over on the way out.
    /// </summary>
    public void Wake()
    {
        try
        {
            wake.Set();
        }
        catch (ObjectDisposedException)
        {
        }
    }

    /// <summary>How many ticks a second the loop makes, as many as the faster of the logic and the physics wants.</summary>
    public double TickRate { get; }

    /// <summary>How many times a second the logic is meant to take its turn.</summary>
    public double LogicRate { get; }

    /// <summary>How many times a second the physics is meant to step.</summary>
    public double PhysicsRate { get; }

    /// <summary>How many ticks there have been.</summary>
    public long Tick { get; private set; }

    /// <summary>How long (in seconds) the game has been simulated for. A tick at a time, so it stands still when the loop does.</summary>
    public double Time { get; private set; }

    /// <summary>
    /// Where whatever is to run on the simulation thread goes, at the start of the next tick. What an <c>await</c> on
    /// that thread carries on with, and whatever anybody else hands it (see <see cref="SimulationContext"/>).
    /// </summary>
    public SimulationContext Context { get; }

    /// <summary>How the logic, the physics and the ticks as a whole have been doing lately.</summary>
    public LoopStatistics Logic { get; }

    /// <inheritdoc cref="Logic"/>
    public LoopStatistics Physics { get; }

    /// <inheritdoc cref="Logic"/>
    public LoopStatistics Ticks { get; }

    /// <param name="name">What the loop is called, which is also the name of its thread.</param>
    /// <param name="logicRate">How many turns a second the logic takes.</param>
    /// <param name="physicsRate">How many steps a second the physics takes.</param>
    public SimulationLoop(string name, double logicRate, double physicsRate, ISimulationHost host, ThreadPriority priority = ThreadPriority.AboveNormal)
        : this(logicRate, physicsRate, host, Stopwatch.GetTimestamp)
    {
        thread = new Thread(Run)
        {
            Name = name,
            Priority = priority,
            IsBackground = true
        };
    }

    /// <summary>
    /// A loop without a thread of its own, moved on by hand with <see cref="Step"/> against a clock of somebody's choosing. For tests.
    /// </summary>
    internal SimulationLoop(double logicRate, double physicsRate, ISimulationHost host, Func<long> clock)
    {
        this.host = host;
        this.clock = clock;
        Context = new SimulationContext(Wake);

        LogicRate = Math.Max(1.0, logicRate);
        PhysicsRate = Math.Max(1.0, physicsRate);
        TickRate = Math.Max(LogicRate, PhysicsRate);

        tickPeriod = 1.0 / TickRate;
        logicPeriod = 1.0 / LogicRate;
        physicsPeriod = 1.0 / PhysicsRate;

        Logic = new LoopStatistics("Logic", LogicRate);
        Physics = new LoopStatistics("Physics", PhysicsRate);
        Ticks = new LoopStatistics("Simulation", TickRate);
    }

    public void Start()
    {
        if (running || thread is null) return;

        running = true;
        thread.Start();
    }

    /// <summary>Has the loop finish the tick it is in and stop. Waits for that, but not forever.</summary>
    public void Stop()
    {
        if (!running) return;

        running = false;
        wake.Set();
        if (thread is not null && Thread.CurrentThread != thread) thread.Join(2000);
    }

    /// <summary>
    /// Forgets how far behind the loop is. For when it was held up on purpose (a scene being set up) and is to carry on
    /// from now rather than make up for the time it stood still. Loop thread, also from inside of a tick, whatever
    /// ticks were still to be made to catch up are let go, and the next one is made straight away.
    /// </summary>
    public void Resynchronize() => next = double.NaN;

    /// <summary>Thread-safe request to drop catch-up ticks and reset <see cref="stretch"/> at the next <see cref="Step"/>.</summary>
    public void RequestResynchronize() => Interlocked.Exchange(ref resyncRequested, 1);

    private void Run()
    {
        Diagnostics.AllocationLog.NameThisThread(thread?.Name ?? "Simulation");
        using IDisposable? efficiency = PrecisePacing ? null : Volatile.Read(ref platformThreading)?.RegisterSimulationThread();
        // Games keep the global 1 ms timer sharp; applications rely on high-resolution waitable timers so
        // Windows laptops don't sit at a 1000 Hz global OS timer interrupt while idle.
        bool sharpened = LoopTiming.NeedsSharpTimer(PrecisePacing);
        if (sharpened)
        {
            LoopTiming.SharpenTimer(true);
            SharpenedTimer = true;
        }

        // Whatever is awaited on this thread carries on here, see SimulationContext
        SynchronizationContext.SetSynchronizationContext(Context);

        try
        {
            while (running)
            {
                if (!double.IsNaN(next))
                {
                    Ticks.SetState(LoopStatistics.LoopState.Sleeping);

                    // Nothing happening, it sleeps for a while or until it is woken, and the next tick is from then
                    if (IsIdle?.Invoke() == true)
                    {
                        LoopTiming.WaitFor(wake, IdleWaitSeconds);
                        stretch = Math.Clamp((clock() - lastStamp) / frequency, tickPeriod, MAX_STRETCH);
                        next = double.NaN;
                    }
                    // Something changing that nobody is touching (an agent's chat streaming in), ticks further apart, see
                    // CalmPeriod, from the last one, until something wakes it
                    else if (CalmPeriod?.Invoke() is > 0.0 and var calm && calm > tickPeriod)
                    {
                        // Waited out, one tick of all the time that went by. Woken before then (input, an animation
                        // asking for ticks), back to the loop's own pace: ticked at once with a tick's time it ran ahead
                        // of the clock, a glide that woke it every tick going several times as fast and off the end
                        double left = calm - (clock() - lastStamp) / frequency;
                        if (left <= 0.0 || !LoopTiming.WaitFor(wake, left))
                        {
                            stretch = Math.Clamp((clock() - lastStamp) / frequency, tickPeriod, MAX_STRETCH);
                            next = double.NaN;
                        }
                        else
                        {
                            LoopTiming.WaitUntil(next / frequency, spin: PrecisePacing);
                        }
                    }
                    else if (LayoutPending is { } layoutPending)
                    {
                        WaitForLayoutOrTick(layoutPending);
                    }
                    else
                    {
                        LoopTiming.WaitUntil(next / frequency, spin: PrecisePacing);
                    }
                }

                Step();
            }
        }
        catch (Exception ex)
        {
            Log.Error($"[Simulation] Unhandled exception: {ex}");
            if (Logger.Instance is ConcurrentLogger concurrent)
                concurrent.Flush();
            throw;
        }
        finally
        {
            Ticks.SetState(LoopStatistics.LoopState.Stopped);
            if (sharpened)
            {
                SharpenedTimer = false;
                LoopTiming.SharpenTimer(false);
            }
        }
    }

    private void WaitForLayoutOrTick(Func<bool> layoutPending)
    {
        while (running)
        {
            long now = clock();
            double remaining = (next - now) / frequency;
            if (remaining <= 0.0)
                return;
            if (layoutPending())
            {
                // Account for the time since the last tick, and leave physics on its fixed step.
                stretch = Math.Clamp((now - lastStamp) / frequency, 0.0, MAX_STRETCH);
                advanceLogic = true;
                next = double.NaN;
                return;
            }
            if (!LoopTiming.WaitFor(wake, remaining))
                return;
        }
    }

    /// <summary>
    /// Makes every tick that is due by now (up to a few to catch up), and works out when the next one is.
    /// </summary>
    internal void Step()
    {
        if (Interlocked.Exchange(ref resyncRequested, 0) != 0)
        {
            next = double.NaN;
            stretch = double.NaN;
        }

        long now = clock();
        double period = tickPeriod * frequency;

        // The first tick, or the first after being held up, from now on
        if (double.IsNaN(next))
            next = now;

        double behind = now - next;

        // A loop that fell a tick or more behind (a tick that took longer than a tick) makes one tick of all the time that
        // went by, when it's told to. Caught up a tick at a time, every one of them did the whole of a tick's work again
        // for a frame nobody saw, and whatever moves only moved a tick's worth for each, so a menu coming in while ticks took
        // twice as long as they should came in at half the speed, in slow motion
        if (StretchWhenBehind && behind >= period && lastStamp != 0)
        {
            stretch = Math.Clamp((now - lastStamp) / frequency, tickPeriod, MAX_STRETCH);
            next = now;
            MakeTick(now);

            // Unless it was held up on purpose at the end of it, the next one is a tick from now
            if (!double.IsNaN(next))
                next = now + period;
            return;
        }

        int due = 1 + (int)Math.Clamp(Math.Floor(behind / period), 0, MAX_CATCH_UP - 1);

        if (behind > period * MAX_CATCH_UP)
        {
            long dropped = (long)(behind / period) - (MAX_CATCH_UP - 1);
            Ticks.NoteDropped((int)Math.Min(dropped, int.MaxValue));

            // Carry on from now, the ticks made below lead up to it
            next = now - period * (MAX_CATCH_UP - 1);
        }

        double first = next;
        for (int i = 0; i < due && (running || thread is null); i++)
        {
            MakeTick((long)first + (long)(period * i));

            // Held up on purpose at the end of that one (a scene being set up), so the rest isn't made up for and the next
            // tick is from now
            if (double.IsNaN(next))
                return;
        }

        next += period * due;
    }

    /// <summary>
    /// Helper method to make one tick, the logic if it is due, the physics as many steps as are due, then the end of it.
    /// </summary>
    private void MakeTick(long stamp)
    {
        idleDeadline = double.PositiveInfinity;
        long started = clock();
        long allocated = GC.GetAllocatedBytesForCurrentThread();

        Ticks.SetState(LoopStatistics.LoopState.Blocked);
        host.BeginTick();
        long waited = clock() - started;
        Ticks.SetState(LoopStatistics.LoopState.Working);

        // What was waiting for this thread picks up where it left off, before anything of the tick is updated
        Context.RunPending();

        // An ordinary tick is one period, the first after an idle sleep as long as the sleep was
        double length = double.IsNaN(stretch) ? tickPeriod : stretch;
        stretch = double.NaN;
        lastStamp = stamp;

        Tick++;
        Time += length;
        logicOwed += length;
        physicsOwed += length;

        bool logicDue = advanceLogic || logicOwed + DUE_SLACK >= logicPeriod;
        advanceLogic = false;
        bool physicsDue = physicsOwed + DUE_SLACK >= physicsPeriod;

        if (logicDue || physicsDue)
        {
            long phaseStamp = clock();
            long phaseAllocated = GC.GetAllocatedBytesForCurrentThread();

            if (logicDue)
            {
                // Everything since the last turn, which at the rate of the ticks is one tick
                float dt = (float)logicOwed;
                logicOwed = 0.0;

                host.UpdateState(dt);
                long afterLogic = clock();
                long afterLogicAllocated = GC.GetAllocatedBytesForCurrentThread();
                Logic.Record((afterLogic - phaseStamp) / frequency, 0.0, SinceLast(ref lastLogicAt, phaseStamp, dt), 1, afterLogicAllocated - phaseAllocated);
                phaseStamp = afterLogic;
                phaseAllocated = afterLogicAllocated;
            }

            if (physicsDue)
            {
                int steps = 0;
                while (physicsOwed + DUE_SLACK >= physicsPeriod)
                {
                    physicsOwed -= physicsPeriod;
                    host.UpdatePhysics((float)physicsPeriod);
                    steps++;
                }

                long afterPhysics = clock();
                long afterPhysicsAllocated = GC.GetAllocatedBytesForCurrentThread();
                Physics.Record((afterPhysics - phaseStamp) / frequency, 0.0, SinceLast(ref lastPhysicsAt, phaseStamp, physicsPeriod), steps, afterPhysicsAllocated - phaseAllocated);
            }
        }

        host.EndTick(Tick, stamp, Time);

        long ended = clock();
        Ticks.Record((ended - started - waited) / frequency, waited / frequency, SinceLast(ref lastTickAt, started, tickPeriod), 1, GC.GetAllocatedBytesForCurrentThread() - allocated);
    }

    /// <summary>
    /// Helper method for how long (in real seconds) it has been since the last turn of something, and to note this one.
    /// </summary>
    private double SinceLast(ref long last, long now, double first)
    {
        double since = last == 0 ? first : (now - last) / frequency;
        last = now;
        return since;
    }

    public void Dispose()
    {
        Stop();
        wake.Dispose();
    }
}
