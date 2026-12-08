using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A window onto something taller than itself. Its children are laid out at their full width and height from the top,
/// cut off at its edges, and moved up and down with the mouse wheel. An auto-hiding overlay bar along the right shows
/// how far down it is while scrolled or hovered without reserving layout width, and can be dragged.
/// It has to be given a height, a scroll panel that is as tall as its content has nothing to scroll.
/// </summary>
public partial class ScrollPanel : Panel
{
    // Kept by a list of its own that lays out only what's in sight (VirtualStack) as well
    private protected float offset;
    private protected float contentHeight;
    private protected UIScrollEase ease;

    /// <summary>How far down the content is scrolled, 0 being the top.</summary>
    public float Offset
    {
        get => offset;
        set
        {
            // Said by somebody, not eased to by the wheel
            ease.Stop();
            pendingScrollTarget = null;
            offsetSaid = true;
            float max = MaxOffset;
            float wanted = MathF.Max(0.0f, value);
            offset = Math.Clamp(wanted, 0.0f, max);
            if (wanted > max + 0.5f)
            {
                held = wanted;
                heldLayouts = HELD_LAYOUTS;
            }
            else
            {
                held = -1.0f;
            }
            barState.SyncOffset(offset, ScrollBarMotionAllowed);
        }
    }

    // The offset was said outright since the last layout (Offset, ScrollToEnd), a place in the rows as they are now that a
    // list keeping the row at its top in place (VirtualStack) doesn't move with rows put in above it
    private protected bool offsetSaid;

    /// <summary>
    /// How many times somebody has scrolled it themselves, the wheel, a finger or the middle button's autoscroll, or its
    /// bar dragged. What was going to put it somewhere (a chat going back to where it was read to) leaves it where they took it.
    /// </summary>
    public int Scrolls { get; private set; }

    /// <summary>How far one notch of the wheel moves the content.</summary>
    public float WheelStep { get; set; } = 48.0f;

    /// <summary>
    /// Extra hit-test and hover-growth margin to the left of the overlay scrollbar, so grabbing the bar is forgiving
    /// without reserving any layout width from child content.
    /// </summary>
    public float BarGap { get; set; } = 6.0f;

    /// <summary>
    /// How far in from its top and bottom what's in it fades out while there's more of it past that edge, zero for a
    /// hard edge. The fade grows in as it's scrolled off the end, so nothing jumps.
    /// </summary>
    public float Fade { get; set; } = 18.0f;

    /// <summary>How far down the content can go, which is what of it doesn't fit.</summary>
    public float MaxOffset => MathF.Max(0.0f, contentHeight - Bounds.Shrink(Padding).Height);

    /// <summary>Scrolls all the way down, for content that grows at its end (a log).</summary>
    public void ScrollToEnd()
    {
        // Said by somebody as well, a wheel still easing to a place in what was shown before would pull it back up
        ease.Stop();
        held = -1.0f;
        offsetSaid = true;
        offset = float.MaxValue;
    }

    /// <summary>
    /// Whether a panel scrolled to its end stays there as what's in it grows, a log's. Scrolled up it stays where it was
    /// put. The newest lines of the output went in under the bottom of it, the end was the one before they were laid out.
    /// </summary>
    public bool StickToEnd { get; set; }

    // How far down it could go the last time it was laid out, what at the end means while it sticks there
    private protected float laidMax;

    // Where it was put before what's in it got too short to stay there, -1 for nowhere, see Arrange
    private protected float held = -1.0f;

    // How many layouts more it's held for, and how many it's held for at all
    private protected int heldLayouts;
    private protected const int HELD_LAYOUTS = 2;

    // Deferred ScrollIntoView / ScrollToTop target when called before layout gives the panel or target non-empty bounds.
    private UIComponent? pendingScrollTarget;
    private bool pendingScrollToTop;
    private bool pendingScrollSmooth;

    // Optional anchor component whose position in the viewport is preserved across the next Arrange (e.g. zoom or resize).
    private (UIComponent Component, float AnchorFraction, float ViewportFraction)? anchorTarget;

    /// <summary>Optional Ctrl/Cmd+Wheel zoom callback. When set, primary-modified wheel events invoke this instead of scrolling.</summary>
    public Func<float, bool>? OnZoom { get; set; }

    /// <summary>Optional trackpad pinch-to-zoom callback.</summary>
    public Func<float, bool>? OnPinch { get; set; }

    /// <summary>Optional trackpad smart-zoom (double-tap) callback.</summary>
    public Func<bool>? OnSmartZoom { get; set; }

    /// <summary>
    /// Preserves <paramref name="component"/>'s vertical position across the next layout pass (e.g. during zoom or resize).
    /// <paramref name="anchorFraction"/> is the fraction from top (0) to bottom (1) of the component;
    /// <paramref name="viewportFraction"/> is the target fraction from top (0) to bottom (1) of the viewport.
    /// </summary>
    public void AnchorTo(UIComponent component, float anchorFraction = 0.5f, float viewportFraction = 0.5f)
    {
        anchorTarget = (component, Math.Clamp(anchorFraction, 0.0f, 1.0f), Math.Clamp(viewportFraction, 0.0f, 1.0f));
    }

    /// <summary>
    /// Scrolls just far enough for a component inside the panel to be in view, by where it was last laid out. Nothing
    /// if it is in view already. If called before layout assigns bounds, defers until the next arrange pass.
    /// </summary>
    public void ScrollIntoView(UIComponent component) => ScrollIntoView(component, smooth: false);

    /// <summary>
    /// Scrolls just far enough for <paramref name="component"/> to be in view, optionally easing smoothly via <see cref="ScrollTo"/>.
    /// </summary>
    public void ScrollIntoView(UIComponent component, bool smooth)
    {
        UIRect content = Bounds.Shrink(Padding);
        UIRect target = component.Bounds;

        if (content.IsEmpty || target.IsEmpty)
        {
            pendingScrollTarget = component;
            pendingScrollToTop = false;
            pendingScrollSmooth = smooth;
            return;
        }

        pendingScrollTarget = null;
        float baseOffset = smooth ? OffsetGoal : offset;
        float shift = baseOffset - offset;
        float targetMaxY = target.Max.Y + shift;
        float targetMinY = target.Min.Y + shift;

        // Up for something above the window, down for something below it. Something taller than the window shows its top
        float wanted = baseOffset;
        if (targetMaxY > content.Max.Y)
            wanted -= targetMaxY - content.Max.Y;
        else if (targetMinY < content.Min.Y)
            wanted += MathF.Min(content.Min.Y - targetMinY, content.Max.Y - targetMaxY);
        else
            return;

        if (smooth)
            ScrollTo(wanted);
        else
            Offset = wanted;
    }

    /// <summary>Where it's scrolled to or easing to, what a list walked with the keys goes on from.</summary>
    public float OffsetGoal => ease.Goal ?? offset;

    /// <summary>
    /// Eases to a place rather than jumping there, for a row walked to with the keys. A held key had the list jump a row a
    /// repeat, and a row brought into sight by where it was last laid out was off by the repeats that came between two layouts.
    /// </summary>
    public void ScrollTo(float goal)
    {
        pendingScrollTarget = null;
        ease.Over.Stop();
        ease.To(goal, MaxOffset);
    }

    /// <summary>
    /// Scrolls a component inside the panel to the top of what's in view, or as near as the end of the content lets it,
    /// for a section gone to by its name (where <see cref="ScrollIntoView(UIComponent)"/> stops as soon as it shows, at the bottom).
    /// If called before layout assigns bounds, defers until the next arrange pass.
    /// </summary>
    public void ScrollToTop(UIComponent component)
    {
        UIRect content = Bounds.Shrink(Padding);
        if (content.IsEmpty || component.Bounds.IsEmpty)
        {
            pendingScrollTarget = component;
            pendingScrollToTop = true;
            pendingScrollSmooth = false;
            return;
        }

        pendingScrollTarget = null;
        Offset = Math.Clamp(Offset + (content.Max.Y - component.Bounds.Max.Y), 0.0f, MaxOffset);
    }

    protected override void Update(float dt)
    {
        base.Update(dt);
        float scrollDt = ScrollMotionDelta(dt);
        ease.Clamp(MaxOffset);
        if (ease.Goal is not null)
        {
            held = -1.0f;
            offset = Math.Clamp(ease.Step(offset, scrollDt), 0.0f, MaxOffset);
        }
        ease.Over.Step(scrollDt, MotionSpeed);

        bool motionAllowed = ScrollBarMotionAllowed;
        barState.SyncOffset(offset, motionAllowed);
        UIRect content = Bounds.Shrink(Padding);
        bool hasBar = HasBar(content);
        bool keepLit = hasBar && (draggingBar || IsPointerOverBar(content));
        bool scrolling = ease.Goal is not null || ease.Over.Active;
        bool barMoving = barState.Step(dt, keepLit, hasBar && scrolling, motionAllowed);
        if (Horizon.Engine.GameEngine.Instance?.WindowManager is { } window)
        {
            if (scrolling || (Horizon.Core.WindowManager.LegacyFramePacing && barMoving))
                window.RequestSmooth();
            else if (barState.IsFading)
                window.RequestTickIn(1.0 / 30.0);
        }
    }

    protected override bool HitTestVisible => true;

    protected override bool ClipsChildren => true;

    protected override Vector2 Measure(UISkin skin)
    {
        // As wide as the widest child, the height is whoever uses it to say.
        float width = 0.0f;
        foreach (var child in ChildSpan)
        {
            if (child.Visible)
                width = MathF.Max(width, child.DesiredSize.X);
        }

        return new Vector2(width, 0.0f) + Padding.Total;
    }

    protected override void Arrange(UIRect content)
    {
        contentHeight = 0.0f;
        foreach (var child in ChildSpan)
        {
            if (child.Visible)
                contentHeight = MathF.Max(contentHeight, child.DesiredSize.Y);
        }

        // The content can have shrunk under us, or the panel grown. At its end it stays there, when it sticks to it
        float max = MathF.Max(0.0f, contentHeight - content.Height);
        bool atEnd = StickToEnd && offset >= laidMax - 0.5f;
        // Where it was put is kept while what's in it is shorter for a moment (its rows made again, a list refilled), and
        // gone back to as it grows again. The rows of a list made anew were laid out short once and the list was left at
        // its top for good
        // Only for the layout or two a rebuild takes: a list filtered shorter for good starts from where that left it
        if (held >= 0.0f && --heldLayouts < 0)
            held = -1.0f;
        float wanted = held >= 0.0f ? held : offset;
        offset = atEnd ? max : Math.Clamp(wanted, 0.0f, max);
        if (!atEnd && offset < wanted - 0.5f)
        {
            if (held < 0.0f)
                heldLayouts = HELD_LAYOUTS;
            held = wanted;
        }
        else
            held = -1.0f;
        laidMax = max;

        float width = MathF.Max(0.0f, content.Width);
        ArrangeChildrenAtOffset(content, width);

        if (anchorTarget is { } anchor)
        {
            anchorTarget = null;
            if (anchor.Component.Visible && !anchor.Component.Bounds.IsEmpty && !content.IsEmpty)
            {
                float anchorY = anchor.Component.Bounds.Max.Y - anchor.AnchorFraction * anchor.Component.Bounds.Height;
                float desiredY = content.Max.Y - anchor.ViewportFraction * content.Height;
                float next = Math.Clamp(offset + (desiredY - anchorY), 0.0f, max);
                if (MathF.Abs(next - offset) > 0.25f)
                {
                    offset = next;
                    ArrangeChildrenAtOffset(content, width);
                }
            }
        }

        if (pendingScrollTarget is { } pending && !content.IsEmpty && !pending.Bounds.IsEmpty)
        {
            bool toTop = pendingScrollToTop;
            bool smooth = pendingScrollSmooth;
            pendingScrollTarget = null;
            if (toTop)
            {
                float next = Math.Clamp(offset + (content.Max.Y - pending.Bounds.Max.Y), 0.0f, max);
                if (MathF.Abs(next - offset) > 0.25f)
                {
                    offset = next;
                    ArrangeChildrenAtOffset(content, width);
                }
            }
            else if (smooth)
            {
                ScrollIntoView(pending, smooth: true);
            }
            else
            {
                UIRect target = pending.Bounds;
                float next = offset;
                if (target.Max.Y > content.Max.Y)
                    next = Math.Clamp(offset - (target.Max.Y - content.Max.Y), 0.0f, max);
                else if (target.Min.Y < content.Min.Y)
                    next = Math.Clamp(offset + MathF.Min(content.Min.Y - target.Min.Y, content.Max.Y - target.Max.Y), 0.0f, max);

                if (MathF.Abs(next - offset) > 0.25f)
                {
                    offset = next;
                    ArrangeChildrenAtOffset(content, width);
                }
            }
        }
    }

    private void ArrangeChildrenAtOffset(UIRect content, float width)
    {
        foreach (var child in ChildSpan)
        {
            if (!child.Visible && !child.Sliding)
                continue;

            // Every child gets the whole width and its own height, starting at the top less the offset.
            Vector2 size = new(width, MathF.Max(child.DesiredSize.Y, 0.0f));
            Vector2 topLeft = new(content.Min.X, content.Max.Y + offset);

            child.ArrangeTree(new UIRect(new Vector2(topLeft.X, topLeft.Y - size.Y), new Vector2(topLeft.X + size.X, topLeft.Y)));
        }
    }

    // How wide what's in it was the last paint, see PaintChildren
    private float paintedWidth;

    protected override void PaintChildren(UIDrawList list)
    {
        UIRect content = Bounds.Shrink(Padding);

        // Soft at an edge there's more past, as much of the fade as there's room scrolled
        float fade = MathF.Min(Fade, content.Height * 0.25f);
        list.PushClip(content);
        list.PushFade(content, MathF.Min(fade, offset), MathF.Min(fade, MaxOffset - offset));

        // What's in it moves by the offset as one, the clip and the bar stay put. Made narrower or wider, what's in it is
        // wrapped again and the offset jumps with it (kept at the end, or at its share): that's a jump, not a scroll, and
        // the frames between this tick and the last slid the new lines over from the old offset, a chat's words smeared
        // and shook as it was resized, the way the code did as it zoomed. So that paint's frames say they jumped
        bool resized = MathF.Abs(content.Width - paintedWidth) > 0.5f && paintedWidth > 0.0f;
        paintedWidth = content.Width;
        bool jumpedBefore = list.JumpsFrames;
        list.JumpsFrames = jumpedBefore || resized;
        bool stretched = ease.Over.Begin(list, content);
        list.PushFrame(new Vector2(0.0f, offset), jumped: resized);
        base.PaintChildren(list);
        list.PopFrame();
        list.JumpsFrames = jumpedBefore;
        if (stretched)
            UIOverscroll.End(list);
        list.PopFade();
        list.PopClip();

        PaintBar(list, content);
    }

    /// <summary>
    /// Scrolled by a turn of the wheel that came to something else, a margin round a column of it passing on what was
    /// turned over the margin. False when there's nothing to scroll.
    /// </summary>
    public bool Wheel(float delta) => OnScroll(delta);

    /// <summary>
    /// Moved by a pan that came to something else, a margin round a column of it passing on a finger's drag or the
    /// middle button's autoscroll over the margin, to the fraction of a pixel. False at an end or with nothing to scroll.
    /// </summary>
    public bool Pan(Vector2 delta) => OnPan(delta);

    protected internal override bool OnScroll(float delta)
    {
        if (OnZoom is not null && Horizon.Engine.GameEngine.Instance?.Input.Keyboard.Primary == true)
            return OnZoom(delta);

        if (MaxOffset <= 0.0f)
            return false;

        held = -1.0f;
        pendingScrollTarget = null;
        anchorTarget = null;

        // A trackpad moves it by the pixel, the way a finger's drag does
        if (PreciseWheel)
        {
            if (!ease.Precise(ref offset, -delta * UIWheel.NotchUnits, MaxOffset, Bounds.Height, MotionSpeed)) // and gives at the ends the way a Mac's own views do
                return false;
            Scrolls++;
            barState.NoteScroll(offset, ScrollBarMotionAllowed);
            return true;
        }

        BeginScrollMotion(ease.Goal is not null || ease.Over.Active);
        ease.Wheel(offset, -delta * WheelStep, MaxOffset);
        Scrolls++;
        barState.NoteScroll(offset, ScrollBarMotionAllowed);
        return true;
    }

    protected internal override bool OnMagnify(float amount) => OnPinch?.Invoke(amount) == true;

    protected internal override bool OnSmartMagnify() => OnSmartZoom?.Invoke() == true;

    protected internal override bool MeasuresChild(UIComponent child) => child.Visible || child.Sliding;

    protected internal override bool UsesScrollSpeed =>
        OnZoom is null || Horizon.Engine.GameEngine.Instance?.Input.Keyboard.Primary != true;

    protected internal override bool HasOverscroll => ease.Over.Active;

    protected internal override bool? ScrollEnd(float delta) =>
        MaxOffset <= 0.0f ? null : ease.Over.Active ? false : delta > 0.0f ? offset <= 0.5f : offset >= MaxOffset - 0.5f;

    // Dragged by a finger the content goes along with it, to the pixel, and at an end the rest goes to whatever this is in
    protected internal override bool OnPan(Vector2 delta)
    {
        float max = MaxOffset;
        if (max <= 0.0f || delta.Y == 0.0f)
            return false;

        float wanted = offset + delta.Y;
        if ((delta.Y < 0.0f && offset <= 0.0f) || (delta.Y > 0.0f && offset >= max))
            return false;

        held = -1.0f;
        pendingScrollTarget = null;
        anchorTarget = null;
        ease.Stop();
        offset = Math.Clamp(wanted, 0.0f, max);
        Scrolls++;
        barState.NoteScroll(offset, ScrollBarMotionAllowed);
        return true;
    }

    // A finger on the bar drags the bar, anywhere else it drags what's in the panel
    protected internal override bool KeepsTouchDrag(Vector2 point) =>
        (MaxOffset > 0.0f && TrackBounds.Shrink(new UIEdges(-BarWidth)).Contains(point)) || base.KeepsTouchDrag(point);

    protected override bool TrySetScriptProperty(string name, Horizon.HIDL.Runtime.IRuntimeValue value)
    {
        switch (name)
        {
            case "offset": Offset = Horizon.UI.Scripting.UIScript.ToNumber(value, name); return true;
            case "wheel_step": WheelStep = Horizon.UI.Scripting.UIScript.ToNumber(value, name); return true;
            case "bar_width": BarWidth = MathF.Max(1.0f, Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            case "bar_gap": BarGap = Horizon.UI.Scripting.UIScript.ToNumber(value, name); return true;
            case "fade": Fade = MathF.Max(0.0f, Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            default: return base.TrySetScriptProperty(name, value);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("offset", () => Offset, value => Offset = value);
        Expose("wheel_step", () => WheelStep, value => WheelStep = value);
        Expose("bar_width", () => BarWidth, value => BarWidth = MathF.Max(1.0f, value));
        Expose("bar_gap", () => BarGap, value => BarGap = value);
        Expose("fade", () => Fade, value => Fade = MathF.Max(0.0f, value));
    }
}
