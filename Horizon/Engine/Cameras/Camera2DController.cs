using System.Drawing;
using System.Numerics;

using Horizon.Core;
using Horizon.Core.Components;

namespace Horizon.Engine;

/// <summary>
/// Production 2D camera controller component supporting smooth damped target following,
/// deadzone windows, velocity lookahead, world-bounds clamping, and trauma-based camera shake.
/// Attach directly to a <see cref="Camera2D"/> or any <see cref="Entity"/> with <see cref="Camera"/> assigned.
/// </summary>
public sealed class Camera2DController : GameComponent
{
    private Vector2 _currentLookahead;
    private Vector2 _lastTargetPos;
    private bool _hasLastTarget;
    private float _shakeIntensity;
    private float _shakeDuration;
    private float _shakeRemaining;
    private float _shakeTime;
    private Vector2 _lastShakeOffset;

    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;

    /// <summary>Target <see cref="Camera2D"/> to drive (defaults to <see cref="GameComponent.Parent"/> if it is a <see cref="Camera2D"/>).</summary>
    [HideInInspector]
    public Camera2D? Camera { get; set; }

    /// <summary>Optional entity to follow via its <see cref="TransformComponent2D.WorldPosition"/>.</summary>
    [HideInInspector]
    public Entity? Target { get; set; }

    /// <summary>Optional dynamic position provider overriding <see cref="Target"/>.</summary>
    [HideInInspector]
    public Func<Vector2>? TargetPositionProvider { get; set; }

    /// <summary>Static world-space offset added to the followed target position.</summary>
    [Inspect]
    public Vector2 Offset { get; set; }

    /// <summary>Exponential follow damping factor (higher = snappier; 0 = instant lock).</summary>
    [Inspect(0.0f, 40.0f)]
    public float Damping { get; set; } = 8.0f;

    /// <summary>Half-extents of the central deadzone box around the camera where target motion does not move the camera.</summary>
    [Inspect]
    public Vector2 Deadzone { get; set; }

    /// <summary>Lookahead distance multiplier applied to smoothed target velocity.</summary>
    [Inspect]
    public Vector2 Lookahead { get; set; }

    /// <summary>Optional world-space bounds rectangle keeping the camera viewport clamped inside the level.</summary>
    public RectangleF? WorldBounds { get; set; }

    /// <summary>Frequency (Hz) of the procedural camera shake oscillation.</summary>
    [Inspect(1.0f, 60.0f)]
    public float ShakeFrequency { get; set; } = 28.0f;

    /// <summary>Triggers a decaying camera shake with peak world-unit amplitude <paramref name="intensity"/> over <paramref name="duration"/> seconds.</summary>
    public void TriggerShake(float intensity, float duration)
    {
        if (intensity <= 0.0f || duration <= 0.0f) return;
        _shakeIntensity = MathF.Max(_shakeIntensity, intensity);
        _shakeDuration = MathF.Max(_shakeDuration, duration);
        _shakeRemaining = MathF.Max(_shakeRemaining, duration);
    }

    /// <summary>Immediately snaps the camera onto the target without smoothing and breaks render interpolation.</summary>
    public void SnapToTarget()
    {
        Camera2D? cam = ResolveCamera();
        if (cam is null || !TryGetTargetPosition(out Vector2 targetPos))
            return;

        Vector2 desired = ClampToWorldBounds(cam, targetPos + Offset);
        cam.Position = new Vector3(desired.X, desired.Y, cam.Position.Z);
        cam.Snap();
        _lastTargetPos = targetPos;
        _hasLastTarget = true;
        _currentLookahead = Vector2.Zero;
        _lastShakeOffset = Vector2.Zero;
    }

    public override void UpdateState(float dt)
    {
        if (dt <= 0.0f) return;
        Camera2D? cam = ResolveCamera();
        if (cam is null) return;

        // Strip previous frame's shake offset so damping tracks the unshaken anchor cleanly
        Vector2 basePos = new(cam.Position.X - _lastShakeOffset.X, cam.Position.Y - _lastShakeOffset.Y);

        if (TryGetTargetPosition(out Vector2 targetPos))
        {
            Vector2 velocity = _hasLastTarget ? (targetPos - _lastTargetPos) / dt : Vector2.Zero;
            _lastTargetPos = targetPos;
            _hasLastTarget = true;

            Vector2 desiredLookahead = new(
                MathF.Sign(velocity.X) * MathF.Min(MathF.Abs(velocity.X) * 0.15f, 1.0f) * Lookahead.X,
                MathF.Sign(velocity.Y) * MathF.Min(MathF.Abs(velocity.Y) * 0.15f, 1.0f) * Lookahead.Y);
            float lookT = 1.0f - MathF.Exp(-6.0f * dt);
            _currentLookahead = Vector2.Lerp(_currentLookahead, desiredLookahead, lookT);

            Vector2 goal = targetPos + Offset + _currentLookahead;
            Vector2 delta = goal - basePos;

            // Apply deadzone box
            if (Deadzone.X > 0.0f)
            {
                if (MathF.Abs(delta.X) <= Deadzone.X) delta.X = 0.0f;
                else delta.X -= MathF.Sign(delta.X) * Deadzone.X;
            }
            if (Deadzone.Y > 0.0f)
            {
                if (MathF.Abs(delta.Y) <= Deadzone.Y) delta.Y = 0.0f;
                else delta.Y -= MathF.Sign(delta.Y) * Deadzone.Y;
            }

            Vector2 desired = basePos + delta;
            if (Damping <= 0.0f)
            {
                basePos = desired;
            }
            else
            {
                float t = 1.0f - MathF.Exp(-Damping * dt);
                basePos = Vector2.Lerp(basePos, desired, t);
            }
        }

        basePos = ClampToWorldBounds(cam, basePos);

        // Compute decaying deterministic shake offset
        Vector2 shake = Vector2.Zero;
        if (_shakeRemaining > 0.0f && _shakeDuration > 0.0f)
        {
            _shakeRemaining = MathF.Max(0.0f, _shakeRemaining - dt);
            _shakeTime += dt;
            float falloff = _shakeRemaining / _shakeDuration;
            float amp = _shakeIntensity * falloff * falloff;
            float angle = _shakeTime * ShakeFrequency * MathF.Tau;
            shake = new Vector2(
                MathF.Sin(angle) * amp,
                MathF.Cos(angle * 1.37f) * amp);

            if (_shakeRemaining <= 0.0f)
            {
                _shakeIntensity = 0.0f;
                _shakeDuration = 0.0f;
            }
        }

        _lastShakeOffset = shake;
        cam.Position = new Vector3(basePos.X + shake.X, basePos.Y + shake.Y, cam.Position.Z);
    }

    private Camera2D? ResolveCamera() => Camera ?? Parent as Camera2D;

    private bool TryGetTargetPosition(out Vector2 position)
    {
        if (TargetPositionProvider is { } provider)
        {
            position = provider();
            return true;
        }

        if (Target is { IsDisposed: false } entity && entity.TryGetComponent(out TransformComponent2D t))
        {
            position = t.WorldPosition;
            return true;
        }

        position = default;
        return false;
    }

    private Vector2 ClampToWorldBounds(Camera2D cam, Vector2 pos)
    {
        if (WorldBounds is not { } bounds)
            return pos;

        float halfW = cam.ViewSize.X * cam.Zoom * 0.5f;
        float halfH = cam.ViewSize.Y * cam.Zoom * 0.5f;

        float minX = bounds.Left + halfW;
        float maxX = bounds.Right - halfW;
        float minY = bounds.Top + halfH;
        float maxY = bounds.Bottom - halfH;

        float clampedX = minX <= maxX ? Math.Clamp(pos.X, minX, maxX) : (bounds.Left + bounds.Right) * 0.5f;
        float clampedY = minY <= maxY ? Math.Clamp(pos.Y, minY, maxY) : (bounds.Top + bounds.Bottom) * 0.5f;
        return new Vector2(clampedX, clampedY);
    }
}
