using System.Collections.Concurrent;
using System.Diagnostics;
using System.Numerics;

namespace ThreeBody.Simulation;

/// <summary>
/// How the bodies are moved on. All three are time reversible. Regularized is the accurate one: its step follows
/// the closest pair all the way into a near collision and a lone pair stays on its exact ellipse. The other two are
/// the textbook schemes with a step that shrinks as bodies close in, there to compare against.
/// </summary>
public enum Integrator { Regularized, Yoshida4, VelocityVerlet }

/// <summary>What happens when two bodies touch.</summary>
public enum CollisionMode { None, Merge, Bounce }

public enum SimEventKind { Merge, Bounce, Escape }

/// <summary>
/// Something that happened: two bodies touched (where, the sum of their radii, who, how fast they met), or one left
/// for good (who, and the speed it keeps far away).
/// </summary>
public readonly record struct SimEvent(SimEventKind Kind, double Time, double X, double Y, double Size, string A, string B, double Speed);

/// <summary>
/// Bodies under Newton's gravity, G = 1, point masses with nothing softened: the pull between two is exactly the
/// product of the masses over the distance squared however near they come. Integrated in sub-steps sized by the
/// bodies themselves, never by how fast the simulation is asked to run.
/// </summary>
public sealed class NBodySystem
{
    // Steps as a part of the shortest free fall time of any pair, sqrt(r^3 / (m1 + m2)), about a sixth of an orbit
    private const double ClassicEta = 0.001;     // the classic integrators, every step
    private const double RegularEta = 0.005;     // the regularized one, where its step is tuned
    private const double PredictEta = 0.06;      // looking ahead for a body about to be thrown, coarser
    private const double SampleEta = 0.02;       // a row of the history

    private const double BudgetMilliseconds = 6.0;   // of stepping per Update, a frame never stalls on more than this
    private const int MaxStepsPerUpdate = 200_000;

    // Yoshida's 4th order triple jump, and his 6th order composition (solution A), of a 2nd order symmetric step
    private static readonly double Yoshida4W1 = 1.0 / (2.0 - Math.Cbrt(2.0));
    private static readonly double Yoshida4W0 = -Math.Cbrt(2.0) / (2.0 - Math.Cbrt(2.0));
    private static readonly double[] Yoshida6 =
    [
        0.784513610477560, 0.235573213359357, -1.17767998417887, 1.31518632068391,
        -1.17767998417887, 0.235573213359357, 0.784513610477560
    ];

    private readonly List<Body> _bodies = new();
    private readonly bool _quiet;        // a copy made to look ahead with: no history, no events
    private double[] _ax = [], _ay = [];
    private double[] _gx = [], _gy = [];   // the gradient of _omega
    private double _omega;               // the sum over pairs of 1 / distance
    private double _tau = double.PositiveInfinity;   // the shortest free fall time of any pair
    private bool _forcesCurrent;         // the above are of the positions as they are now
    private double _w;                   // the regularized integrator's own copy of _omega, moved on with the velocities
    private double _h;                   // its fixed step, in a time that runs slower the closer bodies are
    private double _eta = RegularEta;
    private double _carry;               // sim time not yet stepped
    private double _lastSample = double.NegativeInfinity;
    private int _seed = 1;

    public NBodySystem(Preset preset = Preset.FigureEight)
    {
        Reset(preset);
    }

    // A copy to run ahead of the real one
    private NBodySystem(NBodySystem other)
    {
        _quiet = true;
        foreach (var b in other._bodies) _bodies.Add(b.Clone());
        CurrentPreset = other.CurrentPreset;
        Units = other.Units;
        Collisions = other.Collisions;
        _eta = PredictEta;
    }

    public IReadOnlyList<Body> Bodies => _bodies;
    public Preset CurrentPreset { get; private set; }

    /// <summary>What the numbers stand for, null for the classic presets which are just numbers.</summary>
    public UnitSystem? Units { get; private set; }

    /// <summary>Where every body has been, for the trails.</summary>
    public History History { get; } = new();

    /// <summary>What happened since the last drain: contacts and escapes.</summary>
    public ConcurrentQueue<SimEvent> Events { get; } = new();

    public double Time { get; private set; }
    public bool Paused { get; set; }
    public int ResetCount { get; private set; }

    public Integrator Integrator { get; set; } = Integrator.Regularized;
    public CollisionMode Collisions { get; set; } = CollisionMode.None;

    /// <summary>Total energy, kinetic and potential. Constant but for the integrator's error, which is what the drift shows.</summary>
    public double Energy { get; private set; }
    public double InitialEnergy { get; private set; }
    public double EnergyDrift => InitialEnergy == 0 ? 0 : (Energy - InitialEnergy) / Math.Abs(InitialEnergy);

    /// <summary>Total angular momentum about the origin, the other thing gravity can't change.</summary>
    public double AngularMomentum { get; private set; }
    public double InitialAngularMomentum { get; private set; }

    /// <summary>Merges so far since the last reset.</summary>
    public int MergeCount { get; private set; }
    /// <summary>How many times the energy baseline was re-taken (body added, removed or merged) since the last reset.</summary>
    public int Rebaselines { get; private set; }

    /// <summary>Steps taken by the last Update.</summary>
    public int LastSteps { get; private set; }
    /// <summary>Mean step size of the last Update (sim time units).</summary>
    public double LastStepDt { get; private set; }
    /// <summary>True when the last Update ran out of its time and dropped sim time, so the real speed is below TimeScale.</summary>
    public bool SpeedLimited { get; private set; }

    private double _timeScale = 1.0;
    public double TimeScale
    {
        get => _timeScale;
        set => _timeScale = Math.Clamp(value, 1.0 / 64.0, 1024.0);
    }

    /* Setting up */

    public void Reset() => Reset(CurrentPreset);

    public void Reset(Preset preset)
    {
        CurrentPreset = preset;
        Units = Presets.Info(preset).Units;
        _seed = preset == Preset.Chaotic ? Environment.TickCount : 1;
        _bodies.Clear();
        _bodies.AddRange(Presets.Create(preset, new Random(_seed)));
        Recentre();
        Begin();
    }

    /// <summary>Replace the bodies and settings with a saved scenario. Positions are taken as stored, not recentred.</summary>
    public void LoadScenario(ScenarioData data)
    {
        _bodies.Clear();
        foreach (var d in data.Bodies)
        {
            var c = d.Color;
            _bodies.Add(new Body
            {
                Name = d.Name, Mass = d.Mass, X = d.X, Y = d.Y, VX = d.VX, VY = d.VY,
                Radius = d.Radius > 0 ? d.Radius : Body.DefaultRadius(d.Mass),
                Kind = Enum.TryParse<BodyKind>(d.Kind, true, out var kind) && Enum.IsDefined(kind) ? kind : BodyKind.Body,
                Luminosity = Math.Max(0.0, d.Luminosity),
                Color = c is { Length: >= 4 } ? new Vector4(c[0], c[1], c[2], c[3]) : Vector4.One,
            });
        }
        // Unknown names in a hand edited file keep the current setting
        if (Enum.TryParse<Integrator>(data.Integrator, true, out var integrator) && Enum.IsDefined(integrator)) Integrator = integrator;
        if (Enum.TryParse<CollisionMode>(data.Collisions, true, out var collisions) && Enum.IsDefined(collisions)) Collisions = collisions;
        Units = UnitSystem.Named(data.Units);
        TimeScale = data.TimeScale;
        Begin();
    }

    private void Begin()
    {
        Time = 0;
        _carry = 0;
        _lastSample = double.NegativeInfinity;
        MergeCount = 0;
        Rebaselines = 0;
        ResetCount++;
        History.Clear();
        Events.Clear();
        foreach (var b in _bodies) { b.PrevX = b.X; b.PrevY = b.Y; b.Escaped = false; }
        Rebaseline();
    }

    private void Recentre()
    {
        double mt = 0, cx = 0, cy = 0, px = 0, py = 0;
        foreach (var b in _bodies) { mt += b.Mass; cx += b.Mass * b.X; cy += b.Mass * b.Y; px += b.Mass * b.VX; py += b.Mass * b.VY; }
        if (mt <= 0) return;
        cx /= mt; cy /= mt; px /= mt; py /= mt;
        foreach (var b in _bodies) { b.X -= cx; b.Y -= cy; b.VX -= px; b.VY -= py; b.PrevX = b.X; b.PrevY = b.Y; }
    }

    /// <summary>Shift to the centre of mass frame: centre of mass at the origin, total momentum zero.</summary>
    public void CenterOfMassFrame()
    {
        Recentre();
        History.Clear();
        _lastSample = double.NegativeInfinity;
        Rebaseline();
    }

    /// <summary>Negate every velocity: a time reversible integrator then retraces the path back to the start.</summary>
    public void ReverseTime()
    {
        foreach (var b in _bodies) { b.VX = -b.VX; b.VY = -b.VY; }
        _forcesCurrent = false;
    }

    /// <summary>Take the current energy and angular momentum as the reference, after anything that legitimately changes them.</summary>
    private void Rebaseline()
    {
        Retune();
        Energy = InitialEnergy = ComputeEnergy();
        AngularMomentum = InitialAngularMomentum = ComputeAngularMomentum();
    }

    private void Resize()
    {
        if (_ax.Length == _bodies.Count) return;
        _ax = new double[_bodies.Count]; _ay = new double[_bodies.Count];
        _gx = new double[_bodies.Count]; _gy = new double[_bodies.Count];
    }

    /// <summary>
    /// Throws in a body. With units it is whatever a body of that mass would be, a star, a planet or a rock, and
    /// without it is one more glowing ball.
    /// </summary>
    public Body AddBody(double x, double y, double vx, double vy, double mass = 1.0)
    {
        var body = Make(x, y, vx, vy, mass);
        _bodies.Add(body);
        Structure();
        return body;
    }

    private Body Make(double x, double y, double vx, double vy, double mass)
    {
        Vector4[] cols = [new(1.0f, 0.42f, 0.12f, 1f), new(0.95f, 0.9f, 0.25f, 1f), new(0.3f, 0.7f, 1.0f, 1f), new(0.2f, 0.85f, 0.6f, 1f), new(0.95f, 0.55f, 0.8f, 1f), new(0.9f, 0.9f, 0.95f, 1f)];
        var body = new Body
        {
            Name = FreeName(),
            Mass = mass, X = x, Y = y, VX = vx, VY = vy, PrevX = x, PrevY = y,
            Color = cols[_bodies.Count % cols.Length], Radius = Body.DefaultRadius(mass),
        };
        if (Units is { } units)
        {
            var (kind, radius, luminosity, color) = units.Classify(mass);
            body.Kind = kind; body.Radius = radius; body.Luminosity = luminosity; body.Color = color;
        }
        return body;
    }

    // The first of A, B, C... X1, X2... that nobody has
    private string FreeName()
    {
        for (int i = 0; ; i++)
        {
            string name = i < 26 ? ((char)('A' + i)).ToString() : $"X{i - 25}";
            bool taken = false;
            foreach (var b in _bodies) taken |= b.Name == name;
            if (!taken) return name;
        }
    }

    public void Remove(Body body)
    {
        if (_bodies.Remove(body)) Structure();
    }

    // Count or masses changed: energy gets a new baseline, whoever keeps things by body looks again on ResetCount
    private void Structure()
    {
        ResetCount++;
        Rebaselines++;
        Rebaseline();
    }

    /* Moving on */

    /// <summary>One tick's worth of time while paused (or any time).</summary>
    public void StepOnce()
    {
        Advance(_timeScale / 60.0);
        Measure();
    }

    /// <summary>Advance by real seconds. One sim time unit per real second times TimeScale.</summary>
    public void Update(double dtSeconds)
    {
        if (Paused || dtSeconds <= 0) return;
        // Going faster is more steps in a tick, never bigger ones. When the tick's time is up the rest is dropped
        // and said so, rather than the orbits quietly going wrong.
        double asked = Math.Min(dtSeconds, 0.1) * _timeScale;
        _carry += asked;
        double start = Time;
        int steps = Advance(_carry);
        _carry -= Time - start;
        LastSteps = steps;
        LastStepDt = steps > 0 ? (Time - start) / steps : 0;
        SpeedLimited = _carry > 0.25 * asked;
        if (SpeedLimited) _carry = 0;
        Measure();
    }

    /// <summary>Runs on to a time exactly, however long that takes. For checks and tools, a game calls <see cref="Update"/>.</summary>
    public void RunTo(double time)
    {
        while (time - Time > 1e-12 * Math.Max(1.0, Math.Abs(time)))
            Advance(time - Time, budget: false);
        _carry = 0;
        Measure();
    }

    // Steps until an interval is covered, the steps or the time run out. The last step is cut to land on the end.
    private int Advance(double interval, bool budget = true)
    {
        double end = Time + interval;
        long began = Stopwatch.GetTimestamp();
        int steps = 0;
        while (end - Time > 1e-12 * Math.Max(1.0, Math.Abs(end)) && steps < MaxStepsPerUpdate)
        {
            bool whole = Step(end - Time);
            steps++;
            if (!whole) break;
            if (budget && (steps & 15) == 0 && Stopwatch.GetElapsedTime(began).TotalMilliseconds > BudgetMilliseconds) break;
        }
        if (_bodies.Count < 2 && !_quiet) Sample(force: true);
        return steps;
    }

    // One step of at most so much time. False when it was cut short to fit, which makes it the last of its interval.
    private bool Step(double room)
    {
        Resize();
        foreach (var b in _bodies) { b.PrevX = b.X; b.PrevY = b.Y; }

        bool whole = true;
        double dt;
        if (Integrator == Integrator.Regularized)
        {
            if (!(_h > 0.0) || !(_w > 0.0) || !double.IsFinite(_w)) Retune(_eta);
            if (_h > 0.0)
            {
                // The step is fixed in the slowed time, which is what keeps the scheme reversible, and worth h / w of real time
                double h = _h;
                if (h > room * _w) { h = room * _w; whole = false; }
                dt = 0.0;
                foreach (double part in Yoshida6) dt += Leap(part * h);
                _forcesCurrent = false;
            }
            else
            {
                // Nothing pulls on anything (a lone body, or bodies without mass): straight lines
                dt = room; whole = false;
                Drift(dt);
            }
        }
        else
        {
            if (!_forcesCurrent) ComputeAccelerations();
            dt = ClassicEta * _tau;
            if (!(dt < room)) { dt = room; whole = false; }
            if (Integrator == Integrator.Yoshida4)
            {
                VerletStep(dt * Yoshida4W1);
                VerletStep(dt * Yoshida4W0);
                VerletStep(dt * Yoshida4W1);
            }
            else
            {
                VerletStep(dt);
            }
        }

        Time += dt;
        if (Collisions != CollisionMode.None) ResolveCollisions();
        if (!_quiet) Sample(force: false);
        return whole;
    }

    private void Drift(double dt)
    {
        foreach (var b in _bodies) { b.X += dt * b.VX; b.Y += dt * b.VY; }
        _forcesCurrent = false;
    }

    // Velocity Verlet: half kick, drift, new forces, half kick. Leaves the forces current for the next step.
    private void VerletStep(double dt)
    {
        int n = _bodies.Count;
        for (int i = 0; i < n; i++)
        {
            var b = _bodies[i];
            b.VX += 0.5 * dt * _ax[i];
            b.VY += 0.5 * dt * _ay[i];
            b.X += dt * b.VX;
            b.Y += dt * b.VY;
        }
        ComputeAccelerations();
        for (int i = 0; i < n; i++)
        {
            var b = _bodies[i];
            b.VX += 0.5 * dt * _ax[i];
            b.VY += 0.5 * dt * _ay[i];
        }
    }

    // The time transformed leapfrog of Mikkola and Aarseth (2002). Time is stretched by omega, the sum of 1 / r over
    // the pairs, so a fixed step h is a real step of h / omega: small when anything is close, in proportion to how
    // close. Positions move with w, a second copy of omega that is itself moved on from the velocities instead of
    // being read off the positions, which is what makes half a step forward and half a step back cancel exactly.
    // For two bodies this is the logarithmic Hamiltonian leapfrog, which keeps them on their true ellipse at any
    // step and only gets the time along it slightly wrong. Returns the real time it covered.
    private double Leap(double h)
    {
        double first = 0.5 * h / _w;
        Drift(first);

        ComputeAccelerations();
        double kick = h / _omega;
        double work = 0.0;
        for (int i = 0; i < _bodies.Count; i++)
        {
            var b = _bodies[i];
            double vx = b.VX + kick * _ax[i], vy = b.VY + kick * _ay[i];
            work += _gx[i] * (b.VX + vx) + _gy[i] * (b.VY + vy);
            b.VX = vx; b.VY = vy;
        }
        _w += 0.5 * kick * work;

        double second = 0.5 * h / _w;
        Drift(second);
        return first + second;
    }

    // Sets the regularized step from the bodies as they are: a real step of eta free fall times of the closest pair
    private void Retune(double eta = RegularEta)
    {
        _eta = eta;
        ComputeAccelerations();
        _w = _omega;
        _h = _bodies.Count >= 2 && _omega > 0.0 && double.IsFinite(_tau) && _tau > 0.0 ? eta * _omega * _tau : 0.0;
    }

    private void Sample(bool force)
    {
        if (!force && Time - _lastSample < SampleEta * _tau) return;
        History.Record(Time, _bodies);
        _lastSample = Time;
    }

    /* Looking ahead */

    /// <summary>
    /// Where a body thrown in now would go: a copy of the system is run ahead with it, more coarsely than the real
    /// one, and every step handed to a callback (the bodies of the copy in the order of this system's, and the thrown
    /// one). It stops at the horizon, after the steps, or when the body has hit something.
    /// </summary>
    public void Predict(double x, double y, double vx, double vy, double mass, double horizon, int maxSteps, Action<IReadOnlyList<Body>, Body> step)
    {
        var ahead = new NBodySystem(this);
        var probe = ahead.Make(x, y, vx, vy, mass);
        ahead._bodies.Add(probe);
        ahead.Retune(PredictEta);

        double end = ahead.Time + horizon;
        for (int i = 0; i < maxSteps && ahead.Time < end; i++)
        {
            ahead.Step(end - ahead.Time);
            if (!ahead._bodies.Contains(probe)) break;
            step(ahead._bodies, probe);
        }
    }

    /* Touching */

    private void ResolveCollisions()
    {
        bool merged = false, touched = false;
        for (int i = 0; i < _bodies.Count; i++)
        {
            for (int j = i + 1; j < _bodies.Count; j++)
            {
                var a = _bodies[i]; var b = _bodies[j];
                double rr = a.Radius + b.Radius;
                double dx = b.X - a.X, dy = b.Y - a.Y;
                double d2 = dx * dx + dy * dy;

                bool contact = d2 < rr * rr;
                if (!contact && Collisions == CollisionMode.Merge)
                {
                    // Small fast bodies can pass through each other inside one step, so the nearest they came on the
                    // way is what counts, taking them to have gone straight
                    double sx = b.PrevX - a.PrevX, sy = b.PrevY - a.PrevY;
                    double mx = dx - sx, my = dy - sy;
                    double m2 = mx * mx + my * my;
                    if (m2 > 0.0)
                    {
                        double t = Math.Clamp(-(sx * mx + sy * my) / m2, 0.0, 1.0);
                        double cx = sx + t * mx, cy = sy + t * my;
                        contact = cx * cx + cy * cy < rr * rr;
                    }
                }
                if (!contact) continue;

                double rvx = b.VX - a.VX, rvy = b.VY - a.VY;
                double impact = Math.Sqrt(rvx * rvx + rvy * rvy);
                touched = true;

                if (Collisions == CollisionMode.Merge)
                {
                    // Perfectly inelastic: mass, momentum and centre of mass conserved, the heavier one lives on
                    double m = a.Mass + b.Mass;
                    var big = a.Mass >= b.Mass ? a : b;
                    var small = ReferenceEquals(big, a) ? b : a;
                    Emit(SimEventKind.Merge, big.X, big.Y, rr, big.Name, small.Name, impact);

                    double x = (a.Mass * a.X + b.Mass * b.X) / m, y = (a.Mass * a.Y + b.Mass * b.Y) / m;
                    double vx = (a.Mass * a.VX + b.Mass * b.VX) / m, vy = (a.Mass * a.VY + b.Mass * b.VY) / m;
                    // A black hole grows with its mass, anything else keeps its volume
                    double radius = big.Kind == BodyKind.BlackHole
                        ? big.Radius * m / big.Mass
                        : Math.Cbrt(a.Radius * a.Radius * a.Radius + b.Radius * b.Radius * b.Radius);

                    a.Name = big.Name; a.Kind = big.Kind; a.Color = big.Color;
                    a.Luminosity = big.Luminosity + (big.Kind == BodyKind.BlackHole ? 0.0 : small.Luminosity);
                    a.X = a.PrevX = x; a.Y = a.PrevY = y; a.VX = vx; a.VY = vy;
                    a.Mass = m; a.Radius = radius; a.Escaped = false;
                    _bodies.RemoveAt(j);
                    MergeCount++;
                    merged = true;
                    j--;
                }
                else
                {
                    // Elastic bounce along the contact normal, then push the pair apart
                    double d = Math.Sqrt(d2);
                    double nx = d > 1e-300 ? dx / d : 1.0, ny = d > 1e-300 ? dy / d : 0.0;
                    double vn = rvx * nx + rvy * ny;
                    if (vn < 0)
                    {
                        Emit(SimEventKind.Bounce, (a.X + b.X) * 0.5, (a.Y + b.Y) * 0.5, rr, a.Name, b.Name, impact);
                        double k = 2.0 * vn / (a.Mass + b.Mass);
                        a.VX += k * b.Mass * nx; a.VY += k * b.Mass * ny;
                        b.VX -= k * a.Mass * nx; b.VY -= k * a.Mass * ny;
                    }
                    double push = rr - d, mt = a.Mass + b.Mass;
                    a.X -= nx * push * b.Mass / mt; a.Y -= ny * push * b.Mass / mt;
                    b.X += nx * push * a.Mass / mt; b.Y += ny * push * a.Mass / mt;
                }
            }
        }

        if (merged) Structure();
        else if (touched) Retune(_eta);   // the bodies were moved by hand, the integrator starts afresh from where they are
    }

    private void Emit(SimEventKind kind, double x, double y, double size, string a, string b, double speed)
    {
        if (!_quiet && Events.Count < 256) Events.Enqueue(new SimEvent(kind, Time, x, y, size, a, b, speed));
    }

    /* Forces and what is conserved */

    private void ComputeAccelerations()
    {
        int n = _bodies.Count;
        Resize();
        Array.Clear(_ax); Array.Clear(_ay); Array.Clear(_gx); Array.Clear(_gy);
        double omega = 0.0, tau2 = double.PositiveInfinity;
        for (int i = 0; i < n; i++)
        {
            var a = _bodies[i];
            for (int j = i + 1; j < n; j++)
            {
                var b = _bodies[j];
                double dx = b.X - a.X, dy = b.Y - a.Y;
                double d2 = dx * dx + dy * dy;
                if (!(d2 > 0.0)) continue;   // two bodies in the very same place have no direction to pull in
                double d = Math.Sqrt(d2);
                double inv = 1.0 / (d2 * d);
                _ax[i] += b.Mass * dx * inv; _ay[i] += b.Mass * dy * inv;
                _ax[j] -= a.Mass * dx * inv; _ay[j] -= a.Mass * dy * inv;

                omega += 1.0 / d;
                _gx[i] += dx * inv; _gy[i] += dy * inv;
                _gx[j] -= dx * inv; _gy[j] -= dy * inv;

                double pair = a.Mass + b.Mass;
                if (pair > 0.0) tau2 = Math.Min(tau2, d2 * d / pair);
            }
        }
        _omega = omega;
        _tau = Math.Sqrt(tau2);
        _forcesCurrent = true;
    }

    private double ComputeEnergy()
    {
        double e = 0;
        int n = _bodies.Count;
        for (int i = 0; i < n; i++)
        {
            var b = _bodies[i];
            e += 0.5 * b.Mass * (b.VX * b.VX + b.VY * b.VY);
            for (int j = i + 1; j < n; j++)
            {
                double dx = _bodies[j].X - b.X, dy = _bodies[j].Y - b.Y;
                double d2 = dx * dx + dy * dy;
                if (d2 > 0.0) e -= b.Mass * _bodies[j].Mass / Math.Sqrt(d2);
            }
        }
        return e;
    }

    private double ComputeAngularMomentum()
    {
        double l = 0;
        foreach (var b in _bodies) l += b.Mass * (b.X * b.VY - b.Y * b.VX);
        return l;
    }

    // Once a tick: what is conserved, who has left, and whether the regularized step still suits the bodies
    private void Measure()
    {
        ComputeAccelerations();
        Energy = ComputeEnergy();
        AngularMomentum = ComputeAngularMomentum();

        if (Integrator == Integrator.Regularized && _h > 0.0 && _omega > 0.0 && double.IsFinite(_tau) && _tau > 0.0)
        {
            // The step follows the closest pair's distance while their orbit's time goes as its power 3/2, so over a
            // long way in or out the two part company. Tuned again when they are a factor of two apart either way.
            double ratio = _h / _omega / _tau;
            if (!(ratio < 2.0 * _eta) || !(ratio > 0.5 * _eta)) Retune(_eta);
        }

        FindEscapes();
    }

    // A body has left when it would get away from all the others put together if they stood still (its energy
    // against them is positive), it is moving away from every one of them, bound to none, and well outside them
    private void FindEscapes()
    {
        int n = _bodies.Count;
        if (n < 3)
        {
            foreach (var b in _bodies) b.Escaped = false;
            return;
        }

        double total = 0, tx = 0, ty = 0, tvx = 0, tvy = 0;
        foreach (var b in _bodies) { total += b.Mass; tx += b.Mass * b.X; ty += b.Mass * b.Y; tvx += b.Mass * b.VX; tvy += b.Mass * b.VY; }

        for (int i = 0; i < n; i++)
        {
            var b = _bodies[i];
            double rest = total - b.Mass;
            if (!(rest > b.Mass)) { b.Escaped = false; continue; }   // the bulk of the system doesn't leave, the rest leaves it

            // The others' centre of mass, and how far they spread about it (by mass, a planet hardly widens its star)
            double cx = (tx - b.Mass * b.X) / rest, cy = (ty - b.Mass * b.Y) / rest;
            double cvx = (tvx - b.Mass * b.VX) / rest, cvy = (tvy - b.Mass * b.VY) / rest;
            double spread = 0.0, potential = 0.0;
            bool leaving = true;
            for (int j = 0; j < n && leaving; j++)
            {
                if (j == i) continue;
                var o = _bodies[j];
                double ox = o.X - cx, oy = o.Y - cy;
                spread += o.Mass * (ox * ox + oy * oy);

                double dx = b.X - o.X, dy = b.Y - o.Y, dvx = b.VX - o.VX, dvy = b.VY - o.VY;
                double d = Math.Sqrt(dx * dx + dy * dy);
                if (!(d > 0.0)) { leaving = false; break; }
                potential += o.Mass / d;
                bool apart = dx * dvx + dy * dvy > 0.0;
                bool unbound = 0.5 * (dvx * dvx + dvy * dvy) - (b.Mass + o.Mass) / d > 0.0;
                leaving = apart && unbound;
            }
            spread = Math.Sqrt(spread / rest);

            double rx = b.X - cx, ry = b.Y - cy, rvx = b.VX - cvx, rvy = b.VY - cvy;
            double r = Math.Sqrt(rx * rx + ry * ry);
            double energy = 0.5 * (rvx * rvx + rvy * rvy) - (1.0 + b.Mass / rest) * potential;
            bool escaped = leaving && energy > 0.0 && r > 4.0 * spread && rx * rvx + ry * rvy > 0.0;

            if (escaped && !b.Escaped)
            {
                b.EscapeSpeed = Math.Sqrt(2.0 * energy);
                Emit(SimEventKind.Escape, b.X, b.Y, b.Radius, b.Name, "", b.EscapeSpeed);
            }
            // Once out it stays out unless something has bound it again
            if (escaped || energy <= 0.0) b.Escaped = escaped;
        }
    }

    /// <summary>The corners of the smallest upright box round a set of the bodies, all of them or only those that haven't left.</summary>
    public (double minX, double minY, double maxX, double maxY) Bounds()
    {
        if (_bodies.Count == 0) return (0, 0, 0, 0);
        double minX = double.MaxValue, minY = double.MaxValue, maxX = double.MinValue, maxY = double.MinValue;
        foreach (var b in _bodies)
        {
            minX = Math.Min(minX, b.X); maxX = Math.Max(maxX, b.X);
            minY = Math.Min(minY, b.Y); maxY = Math.Max(maxY, b.Y);
        }
        return (minX, minY, maxX, maxY);
    }
}
