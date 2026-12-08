using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// A container. On its own it is invisible and just groups its children. Give it a
/// <see cref="Background"/> or a <see cref="Color"/> and it becomes a backdrop that also stops the
/// pointer from reaching what is behind it.
/// Unless given a size it wraps its largest child plus its padding.
/// </summary>
public class Panel : UIComponent
{
    /// <summary>The name of the skin region drawn behind the children, as a nine-slice.</summary>
    public string Background { get; set; } = string.Empty;

    /// <summary>An optional surface style for the background when the skin has no region for it.</summary>
    public string SurfaceStyle { get; set; } = string.Empty;

    /// <summary>Semantic surface token role resolved dynamically from the live skin at paint time.</summary>
    public UISurfaceRole SurfaceRole { get; set; } = UISurfaceRole.None;

    /// <summary>
    /// A flat colour to fill the panel with, or the tint of <see cref="Background"/> when the skin has that region.
    /// </summary>
    public Vector4? Color { get; set; }

    /// <summary>How round the corners of a panel filled with a <see cref="Color"/> are, in pixels. Square unless it says so.</summary>
    public float Radius { get; set; }

    /// <summary>A thin line round the panel in this colour, the way a card has an edge. Null for none.</summary>
    public Vector4? Outline { get; set; }

    /// <summary>
    /// How far in from its bounds its background is drawn, its glass, its shadow and its outline with it, while what's in
    /// it is laid out as ever. A card with a margin round it that its column doesn't have to know about, the sides and the
    /// middle of Hex floating apart on the window.
    /// </summary>
    public float Inset { get; set; }

    /// <summary>
    /// Optional semantic tone for the panel's outline, resolved live from the active skin on every paint so theme switches
    /// require no wrapper subclasses. Ignored when <see cref="Outline"/> is explicitly set.
    /// </summary>
    public UITone? OutlineTone { get; set; }

    /// <summary>
    /// A part of its background left unpainted, in the module's units, asked every paint, a window onto whatever is
    /// drawn under the panel (Hex's canvas, the layouts being designed, in the middle of its editor). Its own rounded
    /// corners are kept, it's painted round the hole. Null for none.
    /// </summary>
    public Func<UIRect?>? Hole { get; set; }

    protected override UIRect SurfaceBounds
    {
        get
        {
            UIRect surface = base.SurfaceBounds;
            return Inset > 0.0f ? surface.Shrink(new UIEdges(Inset)) : surface;
        }
    }

    /// <summary>
    /// For a container whose content isn't known until the program runs (a row per save game, a cell per
    /// character). The layout file each of its items is made from, looked for next to the layout this panel
    /// is in. The program fills it with <see cref="UILayout.Populate(Panel, int)"/>.
    /// </summary>
    public string Template { get; set; } = string.Empty;

    /// <summary>
    /// How many items an editor shows in a container that has a <see cref="Template"/>, to stand in for the
    /// ones the program will make. It means nothing to the program itself.
    /// </summary>
    public int PreviewCount { get; set; }

    /// <summary>
    /// How many seconds later each child makes its entrance than the one before it (see
    /// <see cref="UIComponent.Intro"/>), which is what has a list pop up one row after the other.
    /// </summary>
    public float Stagger { get; set; }

    /// <summary>
    /// Whether what is in it is cut off at its edges, painted and pointed at, rather than spilling over whatever is next
    /// to it. For a panel of a fixed size somebody else fills (the view of an extension in Hex).
    /// </summary>
    public bool Clip { get; set; }

    protected override bool ClipsChildren => Clip;

    protected bool HasBackdrop => Background.Length > 0 || Color is not null || SurfaceStyle.Length > 0 || SurfaceRole != UISurfaceRole.None;

    protected override bool HitTestVisible => HasBackdrop;

    protected override float GlassRadius(UISkin skin) =>
        skin.TryGetRegion(Background, out _) ? skin.CornerRadius
        : Radius > 0.0f ? Radius
        : SurfaceRole != UISurfaceRole.None ? skin.Tokens.ResolveSurface(SurfaceRole).Radius
        : Radius;

    protected override UISurfaceContext? ProvidedSurfaceContext(UISkin skin)
    {
        if (!HasBackdrop)
            return null;

        UISurfaceRole role = SurfaceRole != UISurfaceRole.None ? SurfaceRole : UISurfaceRole.Card;
        UISurfaceRecipe recipe = SurfaceRole != UISurfaceRole.None ? skin.Tokens.ResolveSurface(SurfaceRole) : default;
        float radius = Radius > 0.0f ? Radius : SurfaceRole != UISurfaceRole.None ? recipe.Radius : 0.0f;
        Vector4 fill = Color ?? (SurfaceRole != UISurfaceRole.None ? recipe.Fill : skin.PanelColor);
        bool translucent = Glass is not null || fill.W < 0.99f;
        return new UISurfaceContext(role, radius, Inset, translucent);
    }

    protected override Vector2 Measure(UISkin skin)
    {
        Vector2 content = Vector2.Zero;
        foreach (var child in ChildSpan)
        {
            if (child.Visible)
                content = Vector2.Max(content, child.DesiredSize);
        }

        return content + Padding.Total;
    }

    protected override void PaintChildren(UIDrawList list)
    {
        if (!Clip)
        {
            base.PaintChildren(list);
            return;
        }

        list.PushClip(Bounds);
        base.PaintChildren(list);
        list.PopClip();
    }

    protected override void Paint(UIDrawList list)
    {
        // An outline with nothing filled in under it is drawn on its own, a frame round what's in it
        if (!HasBackdrop)
        {
            if (Outline is { W: > 0.0f } alone)
                list.RoundOutline(SurfaceBounds, Radius, 1.0f, alone);
            return;
        }

        // On glass the background is see through, as much as the glass says
        UISkin skin = list.Skin;
        UIRect surface = SurfaceBounds;
        UISurfaceRecipe roleRecipe = SurfaceRole != UISurfaceRole.None ? skin.Tokens.ResolveSurface(SurfaceRole) : default;
        float radius = Radius > 0.0f ? Radius : SurfaceRole != UISurfaceRole.None ? roleRecipe.Radius : Radius;

        if (skin.TryGetRegion(Background, out var region))
        {
            list.NineSlice(region, surface, Glass is { } frosted ? frosted.Over(Color ?? Vector4.One) : Color ?? Vector4.One);
            Vector4? regionOutline = Outline ?? (SurfaceRole != UISurfaceRole.None && roleRecipe.Border.W > 0.0f && roleRecipe.BorderWidth > 0.0f ? roleRecipe.Border : null);
            float regionBorderW = Outline is not null ? skin.Tokens.Metrics.BorderWidth : roleRecipe.BorderWidth;
            if (regionOutline is { W: > 0.0f } rim)
                list.RoundOutline(surface, radius, regionBorderW, rim);
            return;
        }

        if (Hole?.Invoke() is { IsEmpty: false } hole)
        {
            Vector4 baseFill = Color ?? (SurfaceRole != UISurfaceRole.None ? roleRecipe.Fill : skin.PanelColor);
            Vector4 fill = Glass is { } glass ? glass.Over(baseFill) : baseFill;
            PaintAround(list, surface, hole, fill, radius);
            Vector4? outline = Outline ?? (SurfaceRole != UISurfaceRole.None && roleRecipe.Border.W > 0.0f && roleRecipe.BorderWidth > 0.0f ? roleRecipe.Border : null);
            float borderWidth = Outline is not null ? skin.Tokens.Metrics.BorderWidth : roleRecipe.BorderWidth;
            if (outline is { W: > 0.0f } rim)
                list.RoundOutline(surface, radius, borderWidth, rim);
            return;
        }

        if (SurfaceRole != UISurfaceRole.None)
        {
            UISurfaceContext host = ResolveSurfaceContext(skin);
            Vector4? resolvedOutline = Outline ?? (OutlineTone is { } tone ? skin.ToneColor(tone) : null);
            list.Surface(
                surface,
                SurfaceRole,
                in host,
                UISurfaceState.Normal,
                radiusOverride: Radius > 0.0f ? Radius : null,
                fillOverride: Color,
                outlineOverride: resolvedOutline,
                glass: Glass,
                styleOverride: SurfaceStyle.Length > 0 ? SurfaceStyle : null);
            return;
        }

        if (SurfaceStyle.Length == 0 || !list.Surface(SurfaceStyle, UISurfaceState.Normal, surface))
        {
            Vector4 baseFill = Color ?? skin.PanelColor;
            Vector4 fill = Glass is { } glass ? glass.Over(baseFill) : baseFill;
            list.RoundRect(surface, radius, fill);
        }

        Vector4? fallbackOutline = Outline ?? (OutlineTone is { } fallbackTone ? skin.ToneColor(fallbackTone) : null);
        if (fallbackOutline is { W: > 0.0f } customRim)
            list.RoundOutline(surface, radius, skin.Tokens.Metrics.BorderWidth, customRim);
    }

    // The rounded box painted round a hole in four strips, under it, over it and either side of it, each the whole box cut
    // down to the strip, so its corners stay round and the edges of the hole stay square
    private void PaintAround(UIDrawList list, UIRect surface, UIRect hole, Vector4 fill, float radius)
    {
        hole = hole.Intersect(surface);
        Span<UIRect> strips =
        [
            new UIRect(surface.Min, new Vector2(surface.Max.X, hole.Min.Y)),
            new UIRect(new Vector2(surface.Min.X, hole.Max.Y), surface.Max),
            new UIRect(new Vector2(surface.Min.X, hole.Min.Y), new Vector2(hole.Min.X, hole.Max.Y)),
            new UIRect(new Vector2(hole.Max.X, hole.Min.Y), new Vector2(surface.Max.X, hole.Max.Y))
        ];

        foreach (UIRect strip in strips)
        {
            if (strip.Width <= 0.0f || strip.Height <= 0.0f)
                continue;
            list.PushClip(strip);
            list.RoundRect(surface, radius, fill);
            list.PopClip();
        }
    }

    protected override bool TrySetScriptProperty(string name, Horizon.HIDL.Runtime.IRuntimeValue value)
    {
        switch (name)
        {
            case "background": Background = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "template": Template = Horizon.UI.Scripting.UIScript.ToText(value, name); return true;
            case "preview_count": PreviewCount = Math.Max(0, (int)Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            case "stagger": Stagger = MathF.Max(0.0f, Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            case "color": Color = Horizon.UI.Scripting.UIScript.ToColor(value, name); return true;
            case "radius": Radius = MathF.Max(0.0f, Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            case "inset": Inset = MathF.Max(0.0f, Horizon.UI.Scripting.UIScript.ToNumber(value, name)); return true;
            case "clip": Clip = Horizon.UI.Scripting.UIScript.ToBoolean(value, name); return true;
            case "surface_role": SurfaceRole = Horizon.UI.Scripting.UIScript.ToEnum<UISurfaceRole>(value, name); return true;
            case "outline":
            {
                Vector4 outline = Horizon.UI.Scripting.UIScript.ToColor(value, name);
                Outline = outline.W > 0.0f ? outline : null;
                return true;
            }
            default: return base.TrySetScriptProperty(name, value);
        }
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("background", () => Background, value => Background = value);
        Expose("template", () => Template, value => Template = value);
        Expose("preview_count", () => PreviewCount, value => PreviewCount = Math.Max(0, (int)value));
        Expose("stagger", () => Stagger, value => Stagger = MathF.Max(0.0f, value));
        Expose("color", () => Color ?? Vector4.Zero, value => Color = value);
        Expose("radius", () => Radius, value => Radius = MathF.Max(0.0f, value));
        Expose("inset", () => Inset, value => Inset = MathF.Max(0.0f, value));
        Expose("clip", () => Clip, value => Clip = value);
        Expose("surface_role", () => Horizon.UI.Scripting.UIScript.FromEnum(SurfaceRole), value => SurfaceRole = Horizon.UI.Scripting.UIScript.ToEnum<UISurfaceRole>(value, "surface_role"));
        Expose("outline", () => Outline ?? Vector4.Zero, value => Outline = value.W > 0.0f ? value : null);
    }
}
