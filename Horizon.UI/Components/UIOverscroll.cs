using Horizon.Engine;

namespace Horizon.UI.Components;

/// <summary>
/// The elastic give at the ends of precise trackpad scrolling. A small pull or momentum impact moves the
/// drawing past its end, and a spring brings it back without overshooting the resting position.
/// It's only how the content is drawn (see <see cref="Shift"/>), where it is and what the pointer hits stay where the
/// scroll is. As quick as the compositor's AnimationSpeed says, and none of it at 0.
/// </summary>
internal struct UIOverscroll
{
    private const float RESPONSE = 0.32f, DAMPING = 1.0f;
    private const float MOST = 32.0f, MAX_IMPACT_SPEED = 240.0f;

    // How long frames keep coming after a tick it moved in, so a Hex that sleeps between keys sees it settle
    private const double FRAMES = 0.12;

    // The longest a tick of the spring is taken to be, see Step
    private const float MAX_STEP = 1.0f / 30.0f;

    /// <summary>How far past the end it's drawn right now, in the scroll's units, past the bottom positive.</summary>
    public float Stretch;

    /// <summary>How fast it's going, units a second, the same way round.</summary>
    public float Velocity;

    /// <summary>Whether it's out past an end or on its way somewhere.</summary>
    public readonly bool Active => Stretch != 0.0f || Velocity != 0.0f;

    // How far a trackpad's fingers have pulled past the end in all, of which Stretch is the band's give. 0 when nothing holds it
    private float pulled;

    // Latched once a momentum flick has bounced (or a held pull was released) so trailing AppKit
    // ScrollPhase.Momentum events from the same flick cannot re-trigger Bounce() multiple times.
    private bool momentumAbsorbed;

    /// <summary>Whether a trackpad's fingers are holding it out past an end.</summary>
    public readonly bool Held => pulled != 0.0f;

    /// <summary>How far out a pull of <paramref name="pull"/> past the end of something <paramref name="extent"/> long is drawn.</summary>
    internal static float Band(float pull, float extent) => UIRubberBand.Clamp(pull, MathF.Min(extent, MOST));

    /// <summary>The pull a stretch of <paramref name="stretch"/> is, what <see cref="Band"/> undoes, for fingers that catch it springing back.</summary>
    internal static float Unband(float stretch, float extent) => UIRubberBand.Unclamp(stretch, MathF.Min(extent, MOST));

    /// <summary>
    /// A trackpad's fingers moved by <paramref name="move"/> (the scroll's units, down positive) while it's out past an end:
    /// whatever goes into the stretch is taken, held there with the band's give, and what comes back in through the end is
    /// handed back for the scroll. A stretch springing back is caught where it is. All of it is handed back with nothing out.
    /// </summary>
    public float Hold(float move, float extent)
    {
        if (pulled == 0.0f)
        {
            if (Stretch == 0.0f)
                return move;

            pulled = Unband(Stretch, extent);
        }

        float next = pulled + move;
        if (next == 0.0f || MathF.Sign(next) != MathF.Sign(pulled))
        {
            // Back in through the end, the band is slack and the rest scrolls
            Stop();
            return next;
        }

        pulled = next;
        Stretch = Band(next, extent);
        Velocity = 0.0f;
        GameEngine.Instance?.WindowManager?.RequestSmooth(FRAMES);
        return 0.0f;
    }

    /// <summary>A trackpad's fingers pulled it <paramref name="excess"/> past the end (past the bottom positive), held there with the band's give.</summary>
    public void Pull(float excess, float extent)
    {
        if (excess == 0.0f)
            return;

        if (pulled == 0.0f && Stretch != 0.0f)
            pulled = Unband(Stretch, extent);

        pulled += excess;
        Stretch = Band(pulled, extent);
        Velocity = 0.0f;
        GameEngine.Instance?.WindowManager?.RequestSmooth(FRAMES);
    }

    /// <summary>
    /// The glide after a flick hit the end going <paramref name="velocity"/> units a second (past the bottom positive): it
    /// carries on out and springs back, once. What's left of the glide after that is the end's.
    /// </summary>
    public void Bounce(float velocity, float speed)
    {
        if (Active || momentumAbsorbed || speed <= 0.0f || !float.IsFinite(velocity))
            return;

        // Latch immediately so trailing native momentum events from the same macOS flick do not re-bounce
        // after this critically-damped return finishes.
        momentumAbsorbed = true;
        Velocity = Math.Clamp(velocity * 0.25f, -MAX_IMPACT_SPEED, MAX_IMPACT_SPEED);
        GameEngine.Instance?.WindowManager?.RequestSmooth(FRAMES);
    }

    /// <summary>
    /// A trackpad's turn moving <paramref name="position"/> (0 to <paramref name="most"/>) by <paramref name="move"/>, down
    /// positive, with the band at the ends the way a Mac's own views have it: held out by the fingers with more give the further
    /// it goes, sprung back once they lift, and nudged by the glide after a flick.
    /// <paramref name="extent"/> is how long the view is, the band gives less on a short one.
    /// </summary>
    /// <returns>
    /// False when a discrete or unphased scroll cannot move any farther, so an enclosing scroll control can take it.
    /// </returns>
    public bool Scroll(ref float position, float move, float most, float extent, float speed)
    {
        // Where it is, inside of where it can be. A log scrolled to its end is at float.MaxValue until it's laid out again
        // (ScrollPanel.ScrollToEnd), and a turn up from there was all of that past the end: the band went out its whole way
        // over the newest lines of a chat, and only the next turn scrolled
        most = MathF.Max(0.0f, most);
        if (UIWheel.Tracing)
            UIWheel.Trace(FormattableString.Invariant($"scroll position={position:F1} most={most:F1} move={move:F2} extent={extent:F0} held={UIWheel.Held} gliding={UIWheel.Gliding} stretch={Stretch:F2} velocity={Velocity:F1} pulled={pulled:F2}"));
        position = Math.Clamp(position, 0.0f, most);

        // A stretch past the end it isn't at is the spring's overshoot, nothing to hold: a bounce off the bottom swings a
        // hair past the top for a moment before it settles, and fingers landing on the trackpad then caught that and pulled
        // it out at the top of a chat that was at its bottom, the turn up stretching it and the chat not moving
        if ((Stretch < 0.0f && position > 0.5f) || (Stretch > 0.0f && position < most - 0.5f))
            Stop();

        bool elastic = UIWheel.Precise && !UIWheel.Page;
        if (!elastic || !UIWheel.Held && !UIWheel.Gliding)
        {
            // Only an active touch or a precise glide can add energy to the band.
            if (!elastic)
                Stop();
            float next = Math.Clamp(position + move, 0.0f, most);
            bool moved = next != position;
            position = next;
            return moved;
        }

        if (UIWheel.Held)
            momentumAbsorbed = false;

        if (UIWheel.Held && speed > 0.0f)
            move = Hold(move, extent);
        if (move == 0.0f)
            return true;

        float target = position + move;
        position = Math.Clamp(target, 0.0f, MathF.Max(0.0f, most));
        float excess = target - position;
        if (excess == 0.0f || speed <= 0.0f)
        {
            if (excess == 0.0f)
                momentumAbsorbed = false;
            return true;
        }

        if (UIWheel.Held)
            Pull(excess, extent);
        else if (!momentumAbsorbed)
            Bounce(move / MathF.Max(UIWheel.Seconds, 1.0f / 240.0f), speed);
        return true;
    }

    /// <summary>The fingers let go of what they held, the spring takes it back from where it is.</summary>
    private void Let()
    {
        pulled = 0.0f;
        momentumAbsorbed = true;
    }

    /// <summary>A tick of the spring, back towards the end it went past.</summary>
    public void Step(float dt, float speed)
    {
        if (!Active)
        {
            pulled = 0.0f;
            if (!UIWheel.Gliding && !UIWheel.Held)
                momentumAbsorbed = false;
            return;
        }

        if (speed <= 0.0f || dt <= 0.0f)
        {
            Stop();
            return;
        }

        // Held by a trackpad's fingers it stays where they have it, and springs back from there once they lift
        if (pulled != 0.0f)
        {
            if (UIWheel.Held)
                return;

            // Let go this tick: the swing starts now, not as long ago as the last tick was (a hold goes quiet)
            Let();
            dt = MathF.Min(dt, 1.0f / 120.0f);
        }

        // A tick at most a frame or two long. The first after a stretch held still is as long as the quiet before it
        // (the idle ticks stretch out), and the whole swing back went by in it: the stretch snapped home
        if (UIWheel.Tracing)
            UIWheel.Trace(FormattableString.Invariant($"spring dt={dt:F4} stretch={Stretch:F2} velocity={Velocity:F1}"));
        dt = MathF.Min(dt, MAX_STEP);

        // Exact closed-form damped harmonic oscillator via UISpring, preserving RESPONSE/DAMPING without sub-step drift.
        float most = MathF.Max(MOST, MathF.Abs(Stretch));
        var spring = new UISpring { Value = Stretch, Target = 0.0f, Velocity = Velocity };
        bool moving = spring.Step(dt, response: RESPONSE, dampingRatio: DAMPING, speedScale: speed, positionEpsilon: 0.05f);
        Stretch = Math.Clamp(spring.Value, -most, most);
        Velocity = spring.Velocity;

        if (!moving || (MathF.Abs(Stretch) < 0.05f && MathF.Abs(Velocity) < 2.0f))
        {
            Stop();
            return;
        }

        GameEngine.Instance?.WindowManager?.RequestSmooth(FRAMES);
    }

    /// <summary>Back at the end at once, somebody else said where the scroll is.</summary>
    public void Stop() => Stretch = Velocity = pulled = 0.0f;

    /// <summary>
    /// How far to move what's scrolled as it's drawn, in the layout's units. A scroll moves its content up as it goes
    /// down, so past the bottom it's moved further up and past the top it comes down off it.
    /// </summary>
    public readonly System.Numerics.Vector2 Shift => new(0.0f, Stretch);

    /// <summary>
    /// Moves what's painted until <see cref="End"/> by the stretch, inside of the clip and around the scroll's own frame,
    /// so the content goes past the end and the clip, the fades and the bar stay put. Keeps an identity frame at rest
    /// too, so the content's frame has the same identity when the spring starts and settles. Always paired with End.
    /// </summary>
    public readonly bool Begin(Drawing.UIDrawList list, UIRect area)
    {
        // Frames are identified by their owner's opening order. Omitting this frame at rest made the scroll frame
        // inherit the spring frame's identity when it settled, and start without a matching previous frame on a push.
        // The rows then snapped instead of interpolating, especially at the bottom of a long file list.

        // A clip moves with what's moved under it, so the one around the scroll came along and the code went out over the
        // tabs. Cut again where the area really is, which inside of the move is the area moved back the other way
        list.PushVisual(Shift, System.Numerics.Vector2.One, area.Center, 1.0f);
        list.PushStationaryClip(area, Shift);
        return true;
    }

    /// <summary>Ends what <see cref="Begin"/> began, when it said it had.</summary>
    public static void End(Drawing.UIDrawList list)
    {
        list.PopClip();
        list.PopVisual();
    }
}
