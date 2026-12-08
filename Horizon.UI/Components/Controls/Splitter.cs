using System.Numerics;

using Horizon.Platform;
using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Interactive resize handle on the boundary between two panes or columns. Supports either resizing a target
/// <see cref="UIComponent"/> edge directly via <see cref="Place(UIComponent?, UIResize, Vector2, float, float, Vector4, Vector4?)"/>
/// or driving a custom split ratio via <see cref="OnDrag"/> / <see cref="OnDragDelta"/>. Paints through
/// <see cref="UISplitterChrome"/> so every shell and panel splitter shares one look.
/// </summary>
public class Splitter : UIComponent
{
    private const long DOUBLE_CLICK_MS = 400;

    private enum ResizeDetent { None, Minimum, Maximum }

    private UIComponent? target;
    private UIComponent? held;
    private UIResize edge;
    private bool customActive;
    private bool customDragging;
    private ResizeDetent resizeDetent;
    private Vector4? restColor;
    private Vector4? accentOverride;
    private long lastPressTick;
    private Vector2 lastDragPoint;

    /// <summary>Splitter orientation when used directly in a container layout.</summary>
    public UIDirection Orientation { get; set; } = UIDirection.Vertical;

    /// <summary>Whether to draw a 1pt rest hairline when idle (e.g. flush/embedded panes).</summary>
    public bool ShowRestHairline { get; set; }

    /// <summary>True while the splitter is actively being dragged.</summary>
    public bool Dragging => held is not null || customDragging;

    /// <summary>True while hovered or being dragged.</summary>
    public bool Lit => IsHovered || Dragging;

    /// <summary>Optional target component whose edge is dragged directly.</summary>
    public UIComponent? Target => target;

    /// <summary>Invoked on double-click to reset the split to its default size.</summary>
    public Action? OnReset { get; set; }

    /// <summary>Invoked during a custom drag with the current local pointer position.</summary>
    public Action<Vector2>? OnDrag { get; set; }

    /// <summary>Invoked during a custom drag with the incremental drag delta along the active axis.</summary>
    public Action<float>? OnDragDelta { get; set; }

    /// <summary>Invoked when a custom drag starts.</summary>
    public Action? OnDragStart { get; set; }

    /// <summary>Invoked when a custom drag ends.</summary>
    public Action? OnDragEnd { get; set; }

    protected override bool HitTestVisible => target is not null || customActive || OnDrag is not null || OnDragDelta is not null;

    protected internal override bool KeepsTouchDrag(Vector2 point) => HitTestVisible;

    /// <summary>Places this splitter over a resizable target component's edge.</summary>
    public void Place(UIComponent? panel, UIResize which, Vector2 boundary, float hold, float height, Vector4 accent, Vector4? rest = null)
    {
        if (held is null && !customDragging)
        {
            target = panel;
            edge = which;
            customActive = false;
            Orientation = (which & UIResize.Horizontal) != 0 ? UIDirection.Vertical : UIDirection.Horizontal;
        }

        PlaceGeometry(target is not null && hold > 0.0f && height > 0.0f, boundary, hold, height, accent, rest);
    }

    /// <summary>Places this splitter over a custom boundary driven by <see cref="OnDrag"/>.</summary>
    public void Place(bool active, Vector2 boundary, float hold, float height, Vector4 accent, Vector4? rest = null)
    {
        if (held is null && !customDragging)
        {
            target = null;
            customActive = active;
            Orientation = UIDirection.Vertical;
        }

        PlaceGeometry(customActive && hold > 0.0f && height > 0.0f, boundary, hold, height, accent, rest);
    }

    private void PlaceGeometry(bool wanted, Vector2 boundary, float hold, float height, Vector4 accent, Vector4? rest)
    {
        if (Visible != wanted)
            Visible = wanted;
        if (!wanted)
        {
            restColor = null;
            accentOverride = null;
            return;
        }

        Anchor = Origin.TopLeft;
        Pivot = Origin.TopLeft;
        var pos = new Vector2(boundary.X - hold * 0.5f, -boundary.Y);
        var sz = new Vector2(hold, height);
        if (Position != pos)
            Position = pos;
        if (Size != sz)
            Size = sz;

        restColor = rest is { W: > 0.0f } ? rest : null;
        accentOverride = accent;
        ShowRestHairline = restColor is not null;
    }

    protected override Vector2 Measure(UISkin skin)
    {
        float hit = skin.Tokens.Metrics.SplitterHit;
        return Orientation == UIDirection.Vertical
            ? new Vector2(hit, 0.0f)
            : new Vector2(0.0f, hit);
    }

    protected internal override void OnPointerDown(Vector2 point)
    {
        if (!HitTestVisible)
            return;

        long now = Environment.TickCount64;
        if (OnReset is { } reset && lastPressTick > 0 && now - lastPressTick <= DOUBLE_CLICK_MS)
        {
            lastPressTick = 0;
            reset();
            return;
        }

        lastPressTick = now;
        lastDragPoint = point;

        if (target is { } panel)
        {
            held = panel;
            panel.BeginResize(edge, point);
            resizeDetent = DetentAt(panel);
        }
        else
        {
            customDragging = true;
            OnDragStart?.Invoke();
        }
    }

    protected internal override void OnPointerDrag(Vector2 point)
    {
        if (held is { } panel)
        {
            if (panel.DragResize(point))
                lastPressTick = 0;

            ResizeDetent detent = DetentAt(panel);
            if (detent != ResizeDetent.None && detent != resizeDetent)
                PlatformHaptics.Perform(HapticPattern.Alignment);
            resizeDetent = detent;
            return;
        }

        if (!customDragging)
            return;

        lastPressTick = 0;
        OnDrag?.Invoke(point);
        if (OnDragDelta is { } onDelta)
        {
            float delta = Orientation == UIDirection.Vertical
                ? point.X - lastDragPoint.X
                : point.Y - lastDragPoint.Y;
            lastDragPoint = point;
            if (MathF.Abs(delta) > 0.01f)
                onDelta(delta);
        }
    }

    protected internal override void OnPointerUp(Vector2 point)
    {
        if (held is not null)
        {
            held.EndResize();
            held = null;
        }

        if (customDragging)
        {
            customDragging = false;
            OnDragEnd?.Invoke();
        }
    }

    protected override void Paint(UIDrawList list)
    {
        bool vertical = Orientation == UIDirection.Vertical;
        bool hovered = IsHovered;
        bool dragging = Dragging;
        if (hovered || dragging)
        {
            if (accentOverride is { } accent)
            {
                float lineW = 2.0f;
                UIRect bar = vertical
                    ? new UIRect(new Vector2(Bounds.Center.X - lineW * 0.5f, Bounds.Min.Y), new Vector2(Bounds.Center.X + lineW * 0.5f, Bounds.Max.Y))
                    : new UIRect(new Vector2(Bounds.Min.X, Bounds.Center.Y - lineW * 0.5f), new Vector2(Bounds.Max.X, Bounds.Center.Y + lineW * 0.5f));
                list.Rect(bar, accent with { W = dragging ? 0.95f : 0.85f });
                return;
            }
        }
        else if (restColor is { W: > 0.0f } rest)
        {
            float lineW = MathF.Max(1.0f, list.Skin.Tokens.Metrics.BorderWidth);
            UIRect hairline = vertical
                ? new UIRect(new Vector2(MathF.Floor(Bounds.Center.X - lineW * 0.5f), Bounds.Min.Y), new Vector2(MathF.Floor(Bounds.Center.X - lineW * 0.5f) + lineW, Bounds.Max.Y))
                : new UIRect(new Vector2(Bounds.Min.X, MathF.Floor(Bounds.Center.Y - lineW * 0.5f)), new Vector2(Bounds.Max.X, MathF.Floor(Bounds.Center.Y - lineW * 0.5f) + lineW));
            list.Rect(hairline, rest);
            return;
        }

        UISplitterChrome.Paint(list, Bounds, vertical, hovered, dragging, ShowRestHairline);
    }

    private ResizeDetent DetentAt(UIComponent panel)
    {
        bool horizontal = (edge & UIResize.Horizontal) != 0;
        float size = horizontal ? panel.Size.X : panel.Size.Y;
        float min = horizontal ? panel.MinSize.X : panel.MinSize.Y;
        float max = horizontal ? panel.MaxSize.X : panel.MaxSize.Y;
        if (size <= MathF.Max(8.0f, min))
            return ResizeDetent.Minimum;
        return max > 0.0f && size >= max ? ResizeDetent.Maximum : ResizeDetent.None;
    }
}
