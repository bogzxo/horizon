using Horizon.Core;
using Horizon.Engine;

namespace Horizon.UI.Components;

/// <summary>
/// Where the wheel wants something scrolled, which it eases to a few pixels a tick rather than jumping there. A jump of
/// three lines in one tick had the frames between two ticks blend the rows that were in sight both times, while the rows
/// that came into sight sat at their new place over the ones still sliding past, so the text flickered as it scrolled.
/// The tree, the table and the scroll panel go by it, the code editor, a list, a dropdown and the completions do the
/// same by hand. What scrolls is painted in a frame of its own (UIDrawList.PushFrame), which a frame between two ticks
/// moves smoothly while the rows in it are the newer tick's.
/// </summary>
internal struct UIScrollEase
{
    /// <summary>How quickly it gets there, a share of the way left every second, most of it in a tenth.</summary>
    public const float RATE = 22.0f;

    // Natural frequency of the critically-damped scroll spring (rad/s) for crisp Apple-like deceleration.
    private const float OMEGA = 26.0f;

    private MotionLease motion;
    private float velocity;

    /// <summary>Where it's going, null while it's where it's wanted.</summary>
    public float? Goal;

    /// <summary>The give past either end, see <see cref="UIOverscroll"/>, drawn by whoever scrolls with <see cref="UIOverscroll.Shift"/>.</summary>
    public UIOverscroll Over;

    /// <summary>
    /// A turn of the wheel, from where it was going if it hadn't got there yet, so quick turns add up.
    /// Reversing direction brakes immediately from the current position.
    /// </summary>
    public void Wheel(float now, float by, float most)
    {
        Over.Stop();
        most = MathF.Max(0.0f, most);

        float origin;
        if (Goal is { } g && (g - now) * by < 0.0f)
        {
            origin = Math.Clamp(now, 0.0f, most);
            if (velocity * by < 0.0f)
                velocity = 0.0f;
        }
        else
        {
            // From where it can be: a log scrolled to its end is at float.MaxValue until it's laid out, see UIOverscroll.Scroll
            origin = Math.Clamp(Goal ?? now, 0.0f, most);
        }

        Goal = Math.Clamp(origin + by, 0.0f, most);
    }

    /// <summary>
    /// A trackpad's turn, which moves it by exactly that much at once, the band at the ends as <see cref="UIOverscroll.Scroll"/>
    /// has it. <paramref name="by"/> is down positive, <paramref name="extent"/> how long the view is.
    /// </summary>
    public bool Precise(ref float now, float by, float most, float extent, float speed = 1.0f)
    {
        Goal = null;
        velocity = 0.0f;
        return Over.Scroll(ref now, by, most, extent, speed);
    }

    /// <summary>Eases to a place of its own, a row the keys moved to brought into sight.</summary>
    public void To(float goal, float most)
    {
        Over.Stop();
        Goal = Math.Clamp(goal, 0.0f, MathF.Max(0.0f, most));
    }

    /// <summary>Somebody else has said where it is (a drag of the bar, a row being shown), the wheel's say is over.</summary>
    public void Stop()
    {
        Goal = null;
        velocity = 0.0f;
        Over.Stop();
    }

    /// <summary>Kept inside of how far it can go, for content that got shorter on the way.</summary>
    public void Clamp(float most)
    {
        if (Goal is { } goal) Goal = Math.Clamp(goal, 0.0f, MathF.Max(0.0f, most));
    }

    /// <summary>A tick's worth of the way there from where it is now, and where that is.</summary>
    public float Step(float now, float dt)
    {
        if (Goal is not { } goal)
            return now;

        float stepDt = Math.Clamp(dt * MotionLease.PlaybackSpeed, 0.0f, 1.0f / 20.0f);
        float x = now - goal;
        float temp = (velocity + OMEGA * x) * stepDt;
        float exp = MathF.Exp(-OMEGA * stepDt);
        velocity = (velocity - OMEGA * temp) * exp;
        now = goal + (x + temp) * exp;

        if (MathF.Abs(goal - now) < 0.35f && MathF.Abs(velocity) < 14.0f)
        {
            Goal = null;
            velocity = 0.0f;
            return goal;
        }

        // Keep full tick and frame rate while the scroll is still easing toward its target.
        motion.Renew();
        GameEngine.Instance?.WindowManager?.RequestSmooth();
        return now;
    }
}
