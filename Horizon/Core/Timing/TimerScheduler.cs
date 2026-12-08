using Horizon.Core.Components;

namespace Horizon.Core.Timing;

/// <summary>Opaque handle identifying a scheduled timer in a <see cref="TimerScheduler"/>.</summary>
public readonly record struct TimerHandle(int Id)
{
    public bool IsNone => Id <= 0;
}

/// <summary>Opaque handle identifying a running coroutine in a <see cref="TimerScheduler"/>.</summary>
public readonly record struct CoroutineHandle(int Id)
{
    public bool IsNone => Id <= 0;
}

/// <summary>
/// Simulation-clock-bound timer and coroutine scheduler component.
/// Automatically respects scene pause and <see cref="Engine.Scene.TimeScale"/> because it advances strictly inside <see cref="UpdateState"/>.
/// </summary>
public sealed class TimerScheduler : GameComponent
{
    private sealed class TimerEntry
    {
        public int Id;
        public float Interval;
        public float Remaining;
        public int RepeatsLeft; // -1 = infinite, 0 = one-shot
        public bool Paused;
        public bool Cancelled;
        public Action Callback = null!;
    }

    private sealed class CoroutineEntry
    {
        public int Id;
        public IEnumerator<float> Routine = null!;
        public float WaitRemaining;
        public bool Cancelled;
    }

    private readonly List<TimerEntry> _timers = [];
    private readonly List<CoroutineEntry> _coroutines = [];
    private int _nextId = 1;

    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    /// <summary>Number of currently active (non-cancelled) timers.</summary>
    public int ActiveTimerCount => _timers.Count;

    /// <summary>Number of currently running coroutines.</summary>
    public int ActiveCoroutineCount => _coroutines.Count;

    /// <summary>Schedules <paramref name="callback"/> to run once after <paramref name="delaySeconds"/> simulation seconds.</summary>
    public TimerHandle After(float delaySeconds, Action callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        int id = _nextId++;
        _timers.Add(new TimerEntry
        {
            Id = id,
            Interval = MathF.Max(0.0f, delaySeconds),
            Remaining = MathF.Max(0.0f, delaySeconds),
            RepeatsLeft = 0,
            Callback = callback
        });
        return new TimerHandle(id);
    }

    /// <summary>Schedules <paramref name="callback"/> to run every <paramref name="intervalSeconds"/> simulation seconds (<paramref name="repeatCount"/> &lt; 0 for infinite).</summary>
    public TimerHandle Every(float intervalSeconds, Action callback, int repeatCount = -1)
    {
        ArgumentNullException.ThrowIfNull(callback);
        float interval = MathF.Max(0.0001f, intervalSeconds);
        int id = _nextId++;
        _timers.Add(new TimerEntry
        {
            Id = id,
            Interval = interval,
            Remaining = interval,
            RepeatsLeft = repeatCount < 0 ? -1 : Math.Max(0, repeatCount - 1),
            Callback = callback
        });
        return new TimerHandle(id);
    }

    /// <summary>Cancels a scheduled timer.</summary>
    public bool Cancel(TimerHandle handle)
    {
        if (handle.IsNone) return false;
        for (int i = 0; i < _timers.Count; i++)
        {
            if (_timers[i].Id == handle.Id)
            {
                _timers[i].Cancelled = true;
                return true;
            }
        }
        return false;
    }

    /// <summary>Pauses or resumes a scheduled timer.</summary>
    public bool SetPaused(TimerHandle handle, bool paused)
    {
        if (handle.IsNone) return false;
        for (int i = 0; i < _timers.Count; i++)
        {
            if (_timers[i].Id == handle.Id && !_timers[i].Cancelled)
            {
                _timers[i].Paused = paused;
                return true;
            }
        }
        return false;
    }

    /// <summary>
    /// Starts a simulation-clock coroutine. Each yielded float is the delay in simulation seconds before the next step
    /// (yielding <c>0f</c> resumes on the next simulation tick).
    /// </summary>
    public CoroutineHandle StartCoroutine(IEnumerator<float> routine)
    {
        ArgumentNullException.ThrowIfNull(routine);
        int id = _nextId++;
        var entry = new CoroutineEntry { Id = id, Routine = routine, WaitRemaining = 0.0f };
        // Advance immediately to the first yield point (standard Unity/Godot coroutine semantics)
        if (routine.MoveNext())
        {
            entry.WaitRemaining = MathF.Max(0.0f, routine.Current);
            _coroutines.Add(entry);
            return new CoroutineHandle(id);
        }

        routine.Dispose();
        return default;
    }

    /// <summary>Stops a running coroutine.</summary>
    public bool StopCoroutine(CoroutineHandle handle)
    {
        if (handle.IsNone) return false;
        for (int i = 0; i < _coroutines.Count; i++)
        {
            if (_coroutines[i].Id == handle.Id)
            {
                _coroutines[i].Cancelled = true;
                return true;
            }
        }
        return false;
    }

    /// <summary>Cancels all timers and stops all running coroutines.</summary>
    public void Clear()
    {
        _timers.Clear();
        for (int i = 0; i < _coroutines.Count; i++)
            _coroutines[i].Routine.Dispose();
        _coroutines.Clear();
    }

    public override void UpdateState(float dt)
    {
        if (dt <= 0.0f) return;

        // Tick timers (snapshot current count so newly scheduled timers tick on the next frame)
        int timerCount = _timers.Count;
        for (int i = 0; i < timerCount; i++)
        {
            TimerEntry t = _timers[i];
            if (t.Cancelled || t.Paused) continue;

            t.Remaining -= dt;
            if (t.Remaining > 0.0f) continue;

            if (t.RepeatsLeft == 0)
            {
                t.Cancelled = true;
                t.Callback();
            }
            else
            {
                int guard = 0;
                while (t.Remaining <= 0.0f && !t.Cancelled && guard++ < 16)
                {
                    t.Callback();
                    if (t.RepeatsLeft > 0)
                    {
                        t.RepeatsLeft--;
                        if (t.RepeatsLeft == 0)
                        {
                            t.Remaining += t.Interval;
                            break;
                        }
                    }
                    t.Remaining += t.Interval;
                }
            }
        }

        for (int i = _timers.Count - 1; i >= 0; i--)
        {
            if (_timers[i].Cancelled)
                _timers.RemoveAt(i);
        }

        // Tick coroutines
        int coroCount = _coroutines.Count;
        for (int i = 0; i < coroCount; i++)
        {
            CoroutineEntry c = _coroutines[i];
            if (c.Cancelled) continue;

            c.WaitRemaining -= dt;
            if (c.WaitRemaining > 0.0f) continue;

            if (c.Routine.MoveNext())
                c.WaitRemaining = MathF.Max(0.0f, c.Routine.Current);
            else
                c.Cancelled = true;
        }

        for (int i = _coroutines.Count - 1; i >= 0; i--)
        {
            if (_coroutines[i].Cancelled)
            {
                _coroutines[i].Routine.Dispose();
                _coroutines.RemoveAt(i);
            }
        }
    }
}
