using System.Numerics;

using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// What every scroll bar is drawn by, ScrollPanel's, the code editor's, the terminal's, the lists' and the trees'.
/// Bars overlay the right edge without reserving layout width and auto-hide when idle via <see cref="UIScrollBarState"/>,
/// appearing on scroll, drag, or pointer hover over the grab zone. No track to speak of and a thumb in the text's colour
/// seen through, brighter and a bit thicker under the pointer and brighter still while it's held, a pill for a skin with
/// round corners.
/// </summary>
public static class UIScrollBar
{
    /// <summary>How thick a bar is as it sits, in units, and how much thicker it gets under the pointer.</summary>
    public const float WIDTH = 6.0f, LIT_GROWTH = 1.5f;

    /// <summary>The least a thumb is, so a long text still has something to take hold of.</summary>
    public const float MIN_THUMB = 24.0f;

    /// <summary>How see-through the thumb is as it sits, under the pointer and held, and the track while it's lit.</summary>
    public const float THUMB = 0.2f, THUMB_LIT = 0.32f, THUMB_HELD = 0.5f, TRACK_LIT = 0.05f;

    /// <summary>How thick a bar is drawn for how lit it is, 0 sitting there and 1 under the pointer, never past the most.</summary>
    public static float Width(float rest, float lit, float most = float.MaxValue) =>
        MathF.Min(most, rest + (rest * LIT_GROWTH - rest) * Math.Clamp(lit, 0.0f, 1.0f));

    /// <summary>
    /// Paints a bar against the right edge of its column, the track as tall as the column and the thumb from its top down
    /// by its length. Both track and thumb are always emitted (with alpha 0 when hidden) so quad counts never shift as the
    /// bar lights or fades.
    /// </summary>
    /// <param name="right">The right edge of the bar, it grows to the left.</param>
    /// <param name="width">How thick it's drawn, see <see cref="Width"/>.</param>
    /// <param name="lit">How lit it is, 0 to 1, eased by whoever has it or straight on and off.</param>
    /// <param name="visibility">Overlay opacity multiplier from 0 (hidden) to 1 (fully shown).</param>
    public static void Paint(UIDrawList list, float right, float bottom, float top, float thumbTop, float thumbLength, float width, float lit, bool held, Vector4 ink, float visibility = 1.0f)
    {
        lit = Math.Clamp(lit, 0.0f, 1.0f);
        visibility = Math.Clamp(visibility, 0.0f, 1.0f);
        float round = list.Skin.Tokens.IsSquare ? 0.0f : width * 0.5f;
        float left = right - width;
        var track = new UIRect(new Vector2(left, bottom), new Vector2(right, top));
        var thumb = new UIRect(new Vector2(left, thumbTop - thumbLength), new Vector2(right, thumbTop));

        var tint = new Vector4(1, 1, 1, visibility);
        if (list.Surface("scroll_track", UISurfaceState.Normal, track, tint, across: true))
        {
            UISurfaceState state = held ? UISurfaceState.Pressed : lit > 0.5f ? UISurfaceState.Hover : UISurfaceState.Normal;
            list.Surface("scroll_thumb", state, thumb, tint, across: true);
            if (thumbLength >= 20.0f && width >= 6.0f)
            {
                Vector4 shadow = new(0.32f, 0.42f, 0.53f, visibility * 0.55f);
                Vector4 light = new(1, 1, 1, visibility * 0.85f);
                for (int line = -1; line <= 1; line++)
                {
                    Vector2 at = thumb.Center + new Vector2(0, line * 3.0f);
                    Vector2 size = new(MathF.Max(2.0f, width - 4.0f), 1.0f);
                    list.Rect(UIRect.FromCenter(at, size), shadow);
                    list.Rect(UIRect.FromCenter(at - Vector2.UnitY, size), light);
                }
            }
            return;
        }

        list.RoundRect(track, round, ink with { W = ink.W * TRACK_LIT * lit * visibility });
        float alpha = (held ? THUMB_HELD : THUMB + (THUMB_LIT - THUMB) * lit) * visibility;
        list.RoundRect(thumb, round, ink with { W = ink.W * alpha });
    }

    /// <summary>A tick across a bar's track, what was found or what's wrong at a share of the way down, VS Code's overview ruler.</summary>
    public static void Tick(UIDrawList list, float left, float right, float bottom, float top, float share, float height, Vector4 colour)
    {
        float middle = top - (top - bottom) * Math.Clamp(share, 0.0f, 1.0f);
        float half = height * 0.5f;
        // A track shorter than the tick has it in the middle, Clamp threw with its ends the wrong way round
        middle = top - bottom < height ? (top + bottom) * 0.5f : Math.Clamp(middle, bottom + half, top - half);
        list.Rect(new UIRect(new Vector2(left, middle - half), new Vector2(right, middle + half)), colour);
    }
}

/// <summary>
/// Zero-allocation auto-hide state for overlay scrollbars. Tracks scroll changes and pointer hover/drag in
/// <c>Update</c> without ever mutating state during <c>Paint</c>, keeping draw-list reuse and reduced-motion
/// determinism intact.
/// </summary>
internal struct UIScrollBarState
{
    public const float HOLD_SECONDS = 0.85f;
    public const float FADE_SECONDS = 0.20f;

    private float visibility;
    private float holdLeft;
    private float lastOffset;
    private bool initialized;

    /// <summary>Current faded visibility in [0, 1].</summary>
    public readonly float Visibility => visibility;

    /// <summary>True only while actively fading between 0 and 1 (exclusive).</summary>
    public readonly bool IsFading => visibility > 0.0f && visibility < 1.0f;

    /// <summary>Resets visibility to hidden and anchors the tracked scroll offset to <paramref name="offset"/>.</summary>
    public void Reset(float offset)
    {
        visibility = 0.0f;
        holdLeft = 0.0f;
        lastOffset = offset;
        initialized = true;
    }

    /// <summary>
    /// Observes the current scroll offset. The first observation records the initial offset without showing the bar;
    /// subsequent changes reveal the bar for <see cref="HOLD_SECONDS"/> when <paramref name="motionAllowed"/> is true.
    /// </summary>
    public void SyncOffset(float offset, bool motionAllowed)
    {
        if (!initialized)
        {
            lastOffset = offset;
            initialized = true;
            return;
        }

        if (MathF.Abs(offset - lastOffset) <= 0.01f)
            return;

        lastOffset = offset;
        if (motionAllowed)
        {
            visibility = 1.0f;
            holdLeft = HOLD_SECONDS;
        }
    }

    /// <summary>Marks an explicit user scroll gesture, revealing the bar when <paramref name="motionAllowed"/> is true.</summary>
    public void NoteScroll(float offset, bool motionAllowed)
    {
        lastOffset = offset;
        initialized = true;
        if (motionAllowed)
        {
            visibility = 1.0f;
            holdLeft = HOLD_SECONDS;
        }
    }

    /// <summary>
    /// Advances the hold and fade timers from <c>Update</c>. Returns true while smooth ticks are still needed to finish
    /// holding or fading out.
    /// </summary>
    public bool Step(float dt, bool keepLit, bool activeScroll, bool motionAllowed)
    {
        if (keepLit || activeScroll)
        {
            visibility = 1.0f;
            if (activeScroll)
                holdLeft = motionAllowed ? HOLD_SECONDS : 0.0f;
            return activeScroll && motionAllowed;
        }

        if (!motionAllowed)
        {
            holdLeft = 0.0f;
            visibility = 0.0f;
            return false;
        }

        const float EPSILON = 1e-5f;

        if (holdLeft > 0.0f)
        {
            if (dt <= holdLeft)
            {
                holdLeft -= dt;
                if (holdLeft <= EPSILON)
                    holdLeft = 0.0f;
                return true;
            }

            dt -= holdLeft;
            holdLeft = 0.0f;
        }

        if (visibility > 0.0f)
        {
            visibility -= dt / FADE_SECONDS;
            if (visibility <= EPSILON)
                visibility = 0.0f;
            return visibility > 0.0f;
        }

        return false;
    }

    /// <summary>Effective opacity for <see cref="UIScrollBar.Paint"/>: immediate 1.0 while lit, otherwise the faded visibility.</summary>
    public readonly float Shown(bool keepLit) => keepLit ? 1.0f : visibility;

    /// <summary>Bit-exact representation of <see cref="Shown"/> for <c>PaintVersion</c> hashing when not fading.</summary>
    public readonly int PaintVersionBits(bool keepLit) => BitConverter.SingleToInt32Bits(Shown(keepLit));
}
