using System.Numerics;

using Horizon.Core.Tweening;

namespace Horizon.UI.Components;

// A window pops in when it's put up and sinks away when it's closed, a little bigger out of a touch smaller and faded
// in, then the other way round and quicker. Driven by interruptible springs so rapid open, close, and reopen transitions
// stay continuous from the current visual scale, offset, and opacity without snapping. Small enough that it reads as
// the window landing rather than as an animation somebody has to sit through, and as quick as the compositor's
// AnimationSpeed says, none at all at 0. Closing keeps it painted (and taking nothing) until it has gone, then hides it
// and calls OnClosed the way it always did, so whoever takes it out of the UI on OnClosed doesn't cut it off halfway.
public partial class WindowPanel
{
    /// <summary>How long a window takes to come in, and to go, in seconds before the compositor's speed.</summary>
    public const float ENTER_TIME = 0.2f, LEAVE_TIME = 0.12f;

    // How much smaller it starts or ends, and how far below where it belongs (Y points up)
    private const float ENTER_SCALE = 0.965f, LEAVE_SCALE = 0.975f, ENTER_DROP = -10.0f, LEAVE_DROP = -6.0f;

    // Dedicated zero-allocation tween slot channel used to receive simulation dt without allocating per tick.
    private const float DRIVER_HORIZON = 60.0f;
    private static readonly TweenChannel MotionDriverChannel = new(901);
    private static readonly Func<object, float> MotionClockStart = static _ => 0.0f;
    private static readonly Action<object, float> MotionClockTick = static (target, elapsed) => ((WindowPanel)target).StepMotion(elapsed);

    // Interruptible springs for scale, vertical offset, and opacity.
    private UISpring scaleSpring = new(1.0f);
    private UISpring offsetYSpring = new(0.0f);
    private UISpring opacitySpring = new(1.0f);
    private bool motionActive;
    private float motionClock;

    // Whether it's on its way out, painted still but gone as far as anything else is concerned
    private bool leaving;

    // Whether it was up the last update, to come in again when it's shown after being hidden
    private bool wasUp;

    /// <summary>Whether it's on its way out after <see cref="Close"/>, still painted but taking nothing.</summary>
    public bool Leaving => leaving;

    /// <summary>Whether it comes and goes with a little motion, true as it comes.</summary>
    public bool Animated { get; set; } = true;

    protected override void OnParentChanged()
    {
        base.OnParentChanged();
        if (Parent is not null && Visible)
        {
            Enter();
            KeepScrim();
        }
        else if (Parent is null)
            StopLeaving();
        wasUp = Parent is not null && Visible;
    }

    // Shown again after being hidden, it comes in again too
    private void KeepMotion()
    {
        if (motionActive && Tweens.Count == 0)
        {
            motionActive = false;
            if (leaving)
                Gone();
        }

        bool up = Parent is not null && Visible;
        if (up && !wasUp && !leaving)
            Enter();
        wasUp = up;
    }

    /// <summary>Helper method to start its entrance, continuously from its current state when interrupted.</summary>
    private void Enter()
    {
        bool wasLeaving = leaving;
        leaving = false;
        float time = Animated ? MotionTime(ENTER_TIME) : 0.0f;
        if (time <= 0.0f)
        {
            if (wasLeaving || motionActive)
                Settle();
            return;
        }

        if (!wasLeaving && !motionActive)
        {
            scaleSpring.Snap(ENTER_SCALE);
            offsetYSpring.Snap(ENTER_DROP);
            opacitySpring.Snap(0.0f);
            VisualScale = new Vector2(ENTER_SCALE);
            VisualOffset = new Vector2(0.0f, ENTER_DROP);
            Opacity = 0.0f;
        }

        scaleSpring.SetTarget(1.0f);
        offsetYSpring.SetTarget(0.0f);
        opacitySpring.SetTarget(1.0f);

        if (!motionActive)
            StartMotionDriver();
    }

    /// <summary>
    /// Helper method to start it on its way out, true when it's going and <see cref="Close"/> is finished by
    /// <see cref="Gone"/> later, false when it's to go at once.
    /// </summary>
    private bool Leave()
    {
        float time = Animated ? MotionTime(LEAVE_TIME) : 0.0f;
        if (time <= 0.0f || Parent is null || !Visible)
            return false;

        if (!motionActive)
        {
            scaleSpring.Snap(VisualScale.X);
            offsetYSpring.Snap(VisualOffset.Y);
            opacitySpring.Snap(Opacity);
        }

        leaving = true;
        scaleSpring.SetTarget(LEAVE_SCALE);
        offsetYSpring.SetTarget(LEAVE_DROP);
        opacitySpring.SetTarget(0.0f);

        if (!motionActive)
            StartMotionDriver();

        return true;
    }

    private void StartMotionDriver()
    {
        motionClock = 0.0f;
        motionActive = true;
        Tweens.PlayFloat(this, MotionClockStart, MotionClockTick, DRIVER_HORIZON, DRIVER_HORIZON, MotionDriverChannel, Easing.Linear);
    }

    private void StepMotion(float elapsed)
    {
        if (!motionActive)
            return;

        float dt = elapsed - motionClock;
        motionClock = elapsed;

        float speed = MotionSpeed;
        if (!Animated || speed <= 0.0f || elapsed >= DRIVER_HORIZON)
        {
            FinishMotion();
            return;
        }

        if (dt <= 0.0f)
            return;

        float response = leaving ? LEAVE_TIME * 0.85f : ENTER_TIME * 0.85f;
        float scaleDamping = leaving ? 0.95f : 0.84f;

        bool movingScale = scaleSpring.Step(dt, response: response, dampingRatio: scaleDamping, speedScale: speed);
        bool movingOffset = offsetYSpring.Step(dt, response: response, dampingRatio: 0.92f, speedScale: speed);
        bool movingOpacity = opacitySpring.Step(dt, response: response * 0.75f, dampingRatio: 0.96f, speedScale: speed);

        VisualScale = new Vector2(scaleSpring.Value);
        VisualOffset = new Vector2(0.0f, offsetYSpring.Value);
        Opacity = Math.Clamp(opacitySpring.Value, 0.0f, 1.0f);

        if (movingScale || movingOffset || movingOpacity)
        {
            Horizon.Engine.GameEngine.Instance?.WindowManager?.RequestSmooth();
            return;
        }

        FinishMotion();
    }

    private void FinishMotion()
    {
        motionActive = false;
        Tweens.Kill(MotionDriverChannel);

        if (leaving)
        {
            Gone();
            return;
        }

        scaleSpring.Snap(1.0f);
        offsetYSpring.Snap(0.0f);
        opacitySpring.Snap(1.0f);
        VisualScale = Vector2.One;
        VisualOffset = Vector2.Zero;
        Opacity = 1.0f;
    }

    // All the way out, hidden for real and said so
    private void Gone()
    {
        if (!leaving)
            return;

        leaving = false;
        Visible = false;
        wasUp = false;
        Settle();
        if (DetachOnClose)
            Parent?.Remove(this);
        OnClosed?.Invoke();
    }

    /// <summary>Helper method to stop it going, back as it was. Brought to the front while going, it comes back.</summary>
    private void StopLeaving()
    {
        if (!leaving)
            return;

        if (Parent is not null)
        {
            Enter();
            return;
        }

        leaving = false;
        Visible = false;
        wasUp = false;
        Settle();
        OnClosed?.Invoke();
    }

    // Drawn the way the layout has it, no motion left on it
    private void Settle()
    {
        if (motionActive)
        {
            motionActive = false;
            Tweens.Kill(MotionDriverChannel);
        }

        scaleSpring.Snap(1.0f);
        offsetYSpring.Snap(0.0f);
        opacitySpring.Snap(1.0f);
        VisualScale = Vector2.One;
        VisualOffset = Vector2.Zero;
        Opacity = 1.0f;
    }
}
