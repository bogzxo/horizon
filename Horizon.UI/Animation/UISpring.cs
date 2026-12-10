using System.Numerics;
using System.Runtime.CompilerServices;

using Horizon.Core;

namespace Horizon.UI;

/// <summary>
/// Calibrated Apple Fluid Interface spring presets pairing natural response period (seconds)
/// with damping ratio.
/// </summary>
/// <param name="Response">Approximate duration of one undamped oscillation in seconds.</param>
/// <param name="DampingRatio">Damping ratio (1.0 = critically damped with zero overshoot; &lt; 1.0 = underdamped bounce).</param>
public readonly record struct UISpringPreset(float Response, float DampingRatio)
{
    /// <summary>Critically damped, zero overshoot — layout, chrome, height morphs, fades, sheets.</summary>
    public static readonly UISpringPreset Smooth = new(0.38f, 1.0f);

    /// <summary>Composed, near-critical settle — matched-geometry pills, tab switching, chooser/menu highlights, palette open.</summary>
    public static readonly UISpringPreset Snappy = new(0.28f, 0.96f);

    /// <summary>Fluid direct-manipulation tracking and tactile press/release without jitter.</summary>
    public static readonly UISpringPreset Interactive = new(0.20f, 0.95f);

    /// <summary>Tasteful organic overshoot — find-token pulse and subtle accents.</summary>
    public static readonly UISpringPreset Bouncy = new(0.38f, 0.78f);
}

/// <summary>
/// Zero-allocation analytical damped harmonic oscillator for continuous, interruptible UI motion.
/// Preserves instantaneous velocity across mid-flight target changes and snaps cleanly when settled
/// or when motion speed is disabled.
/// </summary>
public struct UISpring
{
    /// <summary>Default normalized position settling tolerance.</summary>
    public const float POSITION_EPSILON = 0.0008f;
    private const float MAX_STEP = 0.05f;

    private float value;
    private float target;
    private bool initialized;
    private MotionLease motion;

    /// <summary>Current spring position.</summary>
    public float Value
    {
        readonly get => value;
        set
        {
            this.value = value;
            initialized = true;
        }
    }

    /// <summary>Current spring velocity in units per second.</summary>
    public float Velocity { get; set; }

    /// <summary>Target resting position.</summary>
    public float Target
    {
        readonly get => target;
        set
        {
            target = value;
            initialized = true;
        }
    }

    /// <summary>Whether the spring has been initialized with a position or target.</summary>
    public readonly bool Initialized => initialized;

    /// <summary>Creates a settled spring at <paramref name="initial"/>.</summary>
    public UISpring(float initial)
    {
        value = initial;
        target = initial;
        Velocity = 0.0f;
        initialized = true;
    }

    /// <summary>Immediately sets the spring to <paramref name="value"/> with zero velocity.</summary>
    public void Snap(float value)
    {
        this.value = value;
        target = value;
        Velocity = 0.0f;
        initialized = true;
    }

    /// <summary>
    /// Updates the target position while preserving current value and velocity.
    /// If the spring has not been initialized yet, snaps immediately to <paramref name="target"/>.
    /// </summary>
    public void SetTarget(float target)
    {
        if (!initialized)
        {
            Snap(target);
            return;
        }

        this.target = target;
    }

    /// <summary>Whether the spring is uninitialized or at rest within default settling tolerances.</summary>
    public readonly bool IsSettled => IsSettledWithin(POSITION_EPSILON);

    /// <summary>
    /// Whether the spring is uninitialized or at rest within <paramref name="positionEpsilon"/>
    /// (with velocity tolerance scaled as <c>positionEpsilon * 10</c>).
    /// </summary>
    public readonly bool IsSettledWithin(float positionEpsilon)
    {
        if (!initialized)
            return true;

        float posEps = MathF.Max(1e-6f, positionEpsilon);
        // Cap velocity epsilon so pixel-space callers (e.g. positionEpsilon = 0.1f) do not snap at 1.0 px/s.
        float velEps = MathF.Min(posEps * 10.0f, MathF.Max(posEps * 2.5f, 0.35f));
        return MathF.Abs(target - value) <= posEps && MathF.Abs(Velocity) <= velEps;
    }

    /// <summary>
    /// Advances the spring by <paramref name="dt"/> seconds using a calibrated <see cref="UISpringPreset"/>.
    /// Returns true while still moving and false once settled.
    /// </summary>
    public bool Step(float dt, UISpringPreset preset, float speedScale = 1.0f, float positionEpsilon = POSITION_EPSILON,
        [CallerFilePath] string file = "", [CallerMemberName] string member = "") =>
        Step(dt, preset.Response, preset.DampingRatio, speedScale, positionEpsilon, file, member);

    /// <summary>
    /// Advances the spring by <paramref name="dt"/> seconds using the exact closed-form damped harmonic
    /// oscillator solution. Returns true while still moving and false once settled.
    /// </summary>
    public bool Step(float dt, float response = 0.26f, float dampingRatio = 0.86f, float speedScale = 1.0f, float positionEpsilon = POSITION_EPSILON,
        [CallerFilePath] string file = "", [CallerMemberName] string member = "")
    {
        if (!initialized)
        {
            Snap(target);
            return false;
        }

        if (speedScale <= 0.0f || response <= 0.0f)
        {
            Snap(target);
            return false;
        }

        if (dt <= 0.0f)
            return !IsSettledWithin(positionEpsilon);

        float clampedDt = Math.Clamp(dt * MotionLease.PlaybackSpeed, 0.0f, MAX_STEP);
        float zeta = MathF.Max(0.01f, dampingRatio);
        float omega = MathF.Tau / MathF.Max(0.001f, response / speedScale);

        float x0 = value - target;
        float v0 = Velocity;

        float x;
        float v;

        if (zeta < 1.0f - 1e-4f)
        {
            // Underdamped oscillator
            float omegaD = omega * MathF.Sqrt(1.0f - zeta * zeta);
            float decay = MathF.Exp(-zeta * omega * clampedDt);
            float cos = MathF.Cos(omegaD * clampedDt);
            float sin = MathF.Sin(omegaD * clampedDt);

            float a = x0;
            float b = (v0 + zeta * omega * x0) / omegaD;

            x = decay * (a * cos + b * sin);
            v = decay * ((b * omegaD - a * zeta * omega) * cos - (a * omegaD + b * zeta * omega) * sin);
        }
        else if (MathF.Abs(zeta - 1.0f) <= 1e-4f)
        {
            // Critically damped oscillator
            float decay = MathF.Exp(-omega * clampedDt);
            float a = x0;
            float b = v0 + omega * x0;

            x = decay * (a + b * clampedDt);
            v = decay * (v0 - omega * b * clampedDt);
        }
        else
        {
            // Overdamped oscillator with two negative real roots (stable against exponential overflow)
            float omegaH = omega * MathF.Sqrt(zeta * zeta - 1.0f);
            float r1 = -zeta * omega + omegaH;
            float r2 = -zeta * omega - omegaH;

            float c1 = (v0 - r2 * x0) / (2.0f * omegaH);
            float c2 = x0 - c1;

            float e1 = MathF.Exp(r1 * clampedDt);
            float e2 = MathF.Exp(r2 * clampedDt);

            x = c1 * e1 + c2 * e2;
            v = c1 * r1 * e1 + c2 * r2 * e2;
        }

        value = target + x;
        Velocity = v;

        if (!float.IsFinite(value) || !float.IsFinite(Velocity) || IsSettledWithin(positionEpsilon))
        {
            value = target;
            Velocity = 0.0f;
            return false;
        }

        motion.Renew(file, member);
        return true;
    }
}

/// <summary>
/// Two-dimensional zero-allocation spring combining independent X and Y <see cref="UISpring"/> instances.
/// </summary>
public struct UISpring2D
{
    public UISpring X;
    public UISpring Y;

    /// <summary>Creates a settled 2D spring at <paramref name="initial"/>.</summary>
    public UISpring2D(Vector2 initial)
    {
        X = new UISpring(initial.X);
        Y = new UISpring(initial.Y);
    }

    /// <summary>Current 2D spring position.</summary>
    public Vector2 Value
    {
        readonly get => new(X.Value, Y.Value);
        set
        {
            X.Value = value.X;
            Y.Value = value.Y;
        }
    }

    /// <summary>Current 2D spring velocity.</summary>
    public Vector2 Velocity
    {
        readonly get => new(X.Velocity, Y.Velocity);
        set
        {
            X.Velocity = value.X;
            Y.Velocity = value.Y;
        }
    }

    /// <summary>Target 2D resting position.</summary>
    public Vector2 Target
    {
        readonly get => new(X.Target, Y.Target);
        set
        {
            X.Target = value.X;
            Y.Target = value.Y;
        }
    }

    /// <summary>Whether both axes are settled.</summary>
    public readonly bool IsSettled => X.IsSettled && Y.IsSettled;

    /// <summary>Whether both axes are settled within <paramref name="positionEpsilon"/>.</summary>
    public readonly bool IsSettledWithin(float positionEpsilon) =>
        X.IsSettledWithin(positionEpsilon) && Y.IsSettledWithin(positionEpsilon);

    /// <summary>Immediately snaps both axes to <paramref name="value"/> with zero velocity.</summary>
    public void Snap(Vector2 value)
    {
        X.Snap(value.X);
        Y.Snap(value.Y);
    }

    /// <summary>Sets the target for both axes while preserving current values and velocities.</summary>
    public void SetTarget(Vector2 target)
    {
        X.SetTarget(target.X);
        Y.SetTarget(target.Y);
    }

    /// <summary>Steps both axes using a calibrated <see cref="UISpringPreset"/> and returns true if either axis is still moving.</summary>
    public bool Step(float dt, UISpringPreset preset, float speedScale = 1.0f, float positionEpsilon = UISpring.POSITION_EPSILON,
        [CallerFilePath] string file = "", [CallerMemberName] string member = "")
    {
        bool movingX = X.Step(dt, preset, speedScale, positionEpsilon, file, member);
        bool movingY = Y.Step(dt, preset, speedScale, positionEpsilon, file, member);
        return movingX || movingY;
    }

    /// <summary>Steps both axes and returns true if either axis is still moving.</summary>
    public bool Step(float dt, float response = 0.26f, float dampingRatio = 0.86f, float speedScale = 1.0f, float positionEpsilon = UISpring.POSITION_EPSILON,
        [CallerFilePath] string file = "", [CallerMemberName] string member = "")
    {
        bool movingX = X.Step(dt, response, dampingRatio, speedScale, positionEpsilon, file, member);
        bool movingY = Y.Step(dt, response, dampingRatio, speedScale, positionEpsilon, file, member);
        return movingX || movingY;
    }
}

/// <summary>
/// Concentric corner radius helpers so nested surfaces share the same optical corner center.
/// </summary>
public static class UICorners
{
    /// <summary>
    /// Computes the inner corner radius concentric with <paramref name="outerRadius"/> inset by
    /// <paramref name="inset"/>, clamped to <paramref name="minRadius"/> when <paramref name="outerRadius"/> is positive.
    /// </summary>
    public static float Concentric(float outerRadius, float inset, float minRadius = 4.0f) =>
        outerRadius <= 0.0f ? 0.0f : MathF.Max(minRadius, outerRadius - MathF.Max(0.0f, inset));
}
