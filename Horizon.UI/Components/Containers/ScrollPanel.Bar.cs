using System.Numerics;

using Horizon.UI.Drawing;

namespace Horizon.UI.Components;

// The bar down the right of a scroll panel, how it's drawn and how it's dragged.
public partial class ScrollPanel
{
    // The bar's thickness and its thumb's least length as they come, a bar made thicker has a longer least thumb
    private const float BAR_WIDTH = UIScrollBar.WIDTH;
    private const float MIN_THUMB = UIScrollBar.MIN_THUMB;

    private bool draggingBar;

    // Where on the thumb it was taken hold of, down from its top
    private float barGrab;

    private UIScrollBarState barState;

    private bool ScrollBarMotionAllowed => UIDrawList.Motion && MotionSpeed > 0.0f;

    /// <summary>
    /// How thick the overlay bar is at rest, in the panel's units. It overlays the right edge without reserving layout
    /// width, fades in on scroll or hover, and grows a little under the pointer. A page drawn bigger than the skin
    /// (the settings zoomed on a big screen) makes it thicker with the rest, a thin bar on a 4K screen is a needle.
    /// </summary>
    public float BarWidth { get; set; } = BAR_WIDTH;

    /// <summary>Whether the thumb is being dragged right now.</summary>
    public bool IsDraggingBar => draggingBar;

    private float MinThumb => MIN_THUMB * BarWidth / BAR_WIDTH;

    // How thick it's drawn under the pointer or held, into the gap before it and never past that
    private float LitWidth => UIScrollBar.Width(BarWidth, 1.0f, BarWidth + BarGap);

    // Whether there's a bar at all. None on a panel with nothing to scroll or folded too short for one, its thumb is never
    // shorter than its least and would stick out of it
    private bool HasBar(UIRect content) => MaxOffset > 0.0f && content.Height >= MinThumb * 1.5f && contentHeight > 0.0f;

    /// <summary>The track the thumb runs along, in the module's units, empty while there's no bar.</summary>
    public UIRect TrackBounds
    {
        get
        {
            UIRect content = Bounds.Shrink(Padding);
            return HasBar(content) ? new UIRect(new Vector2(content.Max.X - BarWidth, content.Min.Y), content.Max) : default;
        }
    }

    /// <summary>The thumb as it is now, in the module's units, empty while there's no bar.</summary>
    public UIRect ThumbBounds
    {
        get
        {
            UIRect content = Bounds.Shrink(Padding);
            if (!HasBar(content))
                return default;

            var (top, length) = Thumb(content);
            return new UIRect(new Vector2(content.Max.X - BarWidth, top - length), new Vector2(content.Max.X, top));
        }
    }

    // Where the top of the thumb is and how long it is. The thumb is as long compared to its track as the panel is
    // compared to its content
    private (float Top, float Length) Thumb(UIRect content)
    {
        float length = MathF.Min(content.Height, MathF.Max(MinThumb, content.Height * content.Height / contentHeight));
        float top = content.Max.Y - (content.Height - length) * (MaxOffset > 0.0f ? offset / MaxOffset : 0.0f);
        return (top, length);
    }

    // Where a press or wheel targets the overlay bar: the bar, its forgiving grab margin to the left, and any
    // padding past it. Intercepted before children in HitTest while the panel overflows.
    private UIRect GrabZone(UIRect content) =>
        new(new Vector2(content.Max.X - BarWidth - BarGap, content.Min.Y), new Vector2(Bounds.Max.X, content.Max.Y));

    private bool IsPointerOverBar(UIRect content)
    {
        if (Module is not { } module)
            return false;

        Vector2 pointer = module.ToLocal(module.Compositor.Pointer.Position);
        return GrabZone(content).Contains(pointer) && PointerWithin();
    }

    // Intercept pointer hits on the overlay scrollbar grab zone before children so controls extending underneath
    // the overlay bar never steal clicks, drags, or wheel turns aimed at the scrollbar.
    internal override UIComponent? HitTest(Vector2 point, Vector2 moved = default)
    {
        if (!Visible || IsOnHiddenLayer)
            return null;

        Vector2 drawn = Module?.Compositor.DrawnMove(this) ?? Vector2.Zero;
        Vector2 local = point - (drawn - moved);

        if (VisualOffset != Vector2.Zero || VisualScale != Vector2.One)
        {
            if (VisualScale.X == 0.0f || VisualScale.Y == 0.0f)
                return null;

            local = Bounds.Center + (local - VisualOffset - Bounds.Center) / VisualScale;
        }

        if (EnabledInHierarchy && Bounds.Contains(local))
        {
            UIRect content = Bounds.Shrink(Padding);
            if (HasBar(content) && GrabZone(content).Contains(local))
                return this;
        }

        return base.HitTest(point, moved);
    }

    private void PaintBar(UIDrawList list, UIRect content)
    {
        if (!HasBar(content))
            return;

        // While layout moves (e.g., a neighboring drawer sliding Bounds.Min.X or a bottom panel shifting Bounds.Min.Y),
        // anchor the right-edge scrollbar to the top-right corner (Bounds.Max) so a stationary scrollbar is not shifted by UIInBetween.
        bool rightAnchored = list.LayoutMoves;
        if (rightAnchored)
            list.PushLaidFrame(Bounds.Max);

        // Auto-hiding overlay bar along the right edge, brightening and thickening under the pointer or while dragged.
        // Track and thumb quads stay emitted with alpha 0 when hidden so draw-list quad counts never shift.
        bool lit = draggingBar || IsPointerOverBar(content);
        float visibility = barState.Shown(lit);

        float width = lit ? LitWidth : BarWidth;
        var (top, length) = Thumb(content);
        UIScrollBar.Paint(list, content.Max.X, content.Min.Y, content.Max.Y, top, length, width, lit ? 1.0f : 0.0f, draggingBar, list.Skin.TextColor, visibility);

        if (rightAnchored)
            list.PopLaidFrame();
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        UIRect content = Bounds.Shrink(Padding);
        draggingBar = HasBar(content) && GrabZone(content).Contains(point);

        if (!draggingBar)
            return;

        // Taken by the thumb it keeps where it was taken. Anywhere else on the track the thumb jumps there, its middle
        // under the pointer, and is held by its middle from then on
        var (top, length) = Thumb(content);
        barGrab = point.Y <= top && point.Y >= top - length ? top - point.Y : length * 0.5f;
        OnPointerDrag(point);
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (!draggingBar)
            return;

        // The thumb follows the pointer along the track, held where it was taken hold of
        UIRect content = Bounds.Shrink(Padding);
        var (_, length) = Thumb(content);
        float travel = content.Height - length;

        if (travel > 0.0f)
        {
            Offset = (content.Max.Y - (point.Y + barGrab)) / travel * MaxOffset;
            Scrolls++;
        }
    }

    protected internal override void OnPointerUp(Vector2 point) => draggingBar = false;
}
