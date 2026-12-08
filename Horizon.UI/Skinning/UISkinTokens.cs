using System.Numerics;

namespace Horizon.UI.Skinning;

/// <summary>Semantic surface role resolved dynamically through <see cref="UISkinTokens.ResolveSurface"/>.</summary>
public enum UISurfaceRole
{
    None = 0,
    Canvas,
    Panel,
    Raised,
    Card,
    Overlay,
    Field,
    Control,
    ControlHover,
    ControlPressed,
    ControlDisabled,
    AccentTint,
    SuccessTint,
    WarningTint,
    DangerTint,
    InfoTint,
    Selection,
    Embedded,
    PaneHeader,
    Splitter,
    Tab,
    Menu,
    Tooltip,
    ScrollThumb,
    ScrollTrack,
    Status
}

/// <summary>Semantic elevation tier resolved through <see cref="UISkinTokens.ResolveElevation"/>.</summary>
public enum UIElevation
{
    Flat = 0,
    Raised = 1,
    Popup = 2,
    Drag = 3
}

/// <summary>Resolved drop-shadow recipe for a semantic <see cref="UIElevation"/> tier.</summary>
public readonly record struct UIElevationRecipe(float Blur, Vector2 Offset, float Alpha);

/// <summary>
/// Ambient surface context published by an enclosing container (such as a glass or rounded card <see cref="Components.Panel"/>)
/// so nested controls inherit translucency, concentric rounding, and embedded chrome automatically.
/// </summary>
public readonly record struct UISurfaceContext(UISurfaceRole Role, float Radius, float Inset, bool Translucent)
{
    public static readonly UISurfaceContext None = default;

    /// <summary>True when an enclosing container published a surface role, corner radius, or translucent material.</summary>
    public bool IsValid => Role != UISurfaceRole.None || Translucent || Radius > 0.0f;

    /// <summary>True when nested panes should integrate as embedded sections rather than painting another boxed slab.</summary>
    public bool PrefersEmbeddedChrome =>
        Translucent || Role is UISurfaceRole.Card or UISurfaceRole.Raised or UISurfaceRole.Panel or UISurfaceRole.Embedded;
}

/// <summary>Semantic text/icon ink role resolved dynamically through <see cref="UISkinTokens.ResolveInk"/>.</summary>
public enum UIInkRole
{
    Default = 0,
    Primary,
    Secondary,
    Muted,
    Control,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    OnAccent,
    OnDark
}

/// <summary>Spacing and control sizing density tier applied to <see cref="UISkinMetrics"/>.</summary>
public enum UIDensity
{
    Compact = 0,
    Standard = 1,
    Comfortable = 2
}

/// <summary>Resolved background fill, border colour, corner radius, and border stroke width for a UI surface.</summary>
public readonly record struct UISurfaceRecipe(Vector4 Fill, Vector4 Border, float Radius, float BorderWidth);

/// <summary>Resolved semantic tone colours for tinted or interactive controls.</summary>
public readonly record struct UIToneRecipe(Vector4 Fill, Vector4 Border, Vector4 Text, Vector4 Icon);

/// <summary>Resolved layout spacing, radius, row, and stroke metrics scaled by <see cref="UIDensity"/>.</summary>
public readonly record struct UISkinMetrics(
    float SpaceXs,
    float SpaceSm,
    float SpaceMd,
    float SpaceLg,
    float RadiusSm,
    float RadiusMd,
    float RadiusLg,
    float RowHeight,
    float ToolbarHeight,
    float BorderWidth,
    float FocusRingWidth,
    float RadiusCard = 14.0f,
    float CardInset = 5.0f,
    float PaneHeaderHeight = 28.0f,
    float IconButtonSize = 24.0f,
    float SplitterSize = 1.0f,
    float SplitterHit = 8.0f);

internal readonly record struct UISkinMetricOverrides(
    float? SpaceXs = null,
    float? SpaceSm = null,
    float? SpaceMd = null,
    float? SpaceLg = null,
    float? RadiusSm = null,
    float? RadiusMd = null,
    float? RadiusLg = null,
    float? RowHeight = null,
    float? ToolbarHeight = null,
    float? BorderWidth = null,
    float? FocusRingWidth = null,
    float? RadiusCard = null,
    float? CardInset = null,
    float? PaneHeaderHeight = null,
    float? IconButtonSize = null,
    float? SplitterSize = null,
    float? SplitterHit = null);

/// <summary>
/// Semantic surface, ink, tone, and density metric resolver bound live to a <see cref="UISkin"/>.
/// Always derives values from current palette tokens so Dark/Light theme swaps never leave stale colours.
/// </summary>
public sealed class UISkinTokens
{
    private readonly UISkin skin;
    private Dictionary<UISurfaceRole, UISurfaceRecipe>? surfaceOverrides;
    private Dictionary<UIInkRole, Vector4>? inkOverrides;
    private UISkinMetricOverrides metricOverrides;

    internal UISkinTokens(UISkin skin) => this.skin = skin;

    private UIPalette Palette => skin.Palette;

    /// <summary>True when the owning skin uses a light surface palette.</summary>
    public bool IsLight => Palette.Light;

    /// <summary>True when the owning skin uses a dark surface palette.</summary>
    public bool IsDark => !Palette.Light;

    /// <summary>UI spacing/sizing density tier scaling <see cref="Metrics"/>.</summary>
    public UIDensity Density { get; set; } = UIDensity.Standard;

    /// <summary>Multiplier applied to spacing and height metrics for <see cref="Density"/>.</summary>
    public float DensityScale => Density switch
    {
        UIDensity.Compact => 0.85f,
        UIDensity.Comfortable => 1.15f,
        _ => 1.0f
    };

    /// <summary>True when the owning skin explicitly uses square geometry (<c>corner_radius == 0</c>).</summary>
    public bool IsSquare => skin.CornerRadius <= 0.0f;

    /// <summary>Crisp translucent glass-rim highlight colour matching dark and light glass surfaces.</summary>
    public Vector4 GlassEdge => IsDark
        ? new Vector4(1.0f, 1.0f, 1.0f, 0.16f)
        : new Vector4(1.0f, 1.0f, 1.0f, 0.55f);

    /// <summary>Stronger translucent glass-rim highlight colour for floating popups and overlays.</summary>
    public Vector4 PopupGlassEdge => IsDark
        ? new Vector4(1.0f, 1.0f, 1.0f, 0.22f)
        : new Vector4(1.0f, 1.0f, 1.0f, 0.68f);

    /// <summary>Single hairline separator colour derived from the skin border or subtle foreground ink.</summary>
    public Vector4 ResolveSeparator()
    {
        if (Palette.Border.W > 0.0f)
            return Palette.Border;
        Vector4 ink = Palette.Text with { W = 1.0f };
        return ink with { W = IsDark ? 0.10f : 0.14f };
    }

    /// <summary>Resolves unified shadow blur, offset, and opacity for a semantic <see cref="UIElevation"/> tier.</summary>
    public UIElevationRecipe ResolveElevation(UIElevation elevation) => elevation switch
    {
        UIElevation.Raised => new UIElevationRecipe(8.0f, new Vector2(0.0f, -2.0f), IsDark ? 0.22f : 0.14f),
        UIElevation.Popup => new UIElevationRecipe(18.0f, new Vector2(0.0f, -4.0f), IsDark ? 0.34f : 0.20f),
        UIElevation.Drag => new UIElevationRecipe(14.0f, new Vector2(0.0f, -3.0f), IsDark ? 0.28f : 0.18f),
        _ => default
    };

    /// <summary>Current spacing, radius, row, and stroke metrics scaled by <see cref="Density"/>.</summary>
    public UISkinMetrics Metrics
    {
        get
        {
            float scale = DensityScale;
            float baseSpace = MathF.Max(6.0f, skin.Spacing);
            bool square = skin.CornerRadius <= 0.0f;
            float baseCorner = square ? 0.0f : skin.CornerRadius;
            float basePopup = square ? 0.0f : (skin.PopupRadius > 0.0f ? skin.PopupRadius : baseCorner * 2.0f);
            float baseRow = skin.RowHeight > 0.0f ? skin.RowHeight : 28.0f;
            float rowHeight = metricOverrides.RowHeight ?? MathF.Round(baseRow * scale);
            float radiusSm = metricOverrides.RadiusSm ?? (square ? 0.0f : MathF.Round(MathF.Max(2.0f, baseCorner * 0.65f)));
            float radiusMd = metricOverrides.RadiusMd ?? (square ? 0.0f : MathF.Round(baseCorner));
            float radiusLg = metricOverrides.RadiusLg ?? (square ? 0.0f : MathF.Round(basePopup));
            float radiusCard = metricOverrides.RadiusCard ?? (square ? 0.0f : MathF.Round(skin.CardRadius ?? MathF.Max(radiusLg, 14.0f)));
            float cardInset = metricOverrides.CardInset ?? (square ? 0.0f : (skin.CardInset ?? 5.0f));
            float paneHeaderHeight = metricOverrides.PaneHeaderHeight ?? MathF.Round((skin.PaneHeaderHeight ?? baseRow) * scale);
            float iconButtonSize = metricOverrides.IconButtonSize ?? MathF.Round(24.0f * scale);

            return new UISkinMetrics(
                SpaceXs: metricOverrides.SpaceXs ?? MathF.Round(4.0f * scale),
                SpaceSm: metricOverrides.SpaceSm ?? MathF.Round(MathF.Max(4.0f, baseSpace * 0.6f) * scale),
                SpaceMd: metricOverrides.SpaceMd ?? MathF.Round(baseSpace * scale),
                SpaceLg: metricOverrides.SpaceLg ?? MathF.Round(baseSpace * 1.6f * scale),
                RadiusSm: radiusSm,
                RadiusMd: radiusMd,
                RadiusLg: radiusLg,
                RowHeight: rowHeight,
                ToolbarHeight: metricOverrides.ToolbarHeight ?? MathF.Round((baseRow + 6.0f) * scale),
                BorderWidth: metricOverrides.BorderWidth ?? 1.0f,
                FocusRingWidth: metricOverrides.FocusRingWidth ?? 1.5f,
                RadiusCard: radiusCard,
                CardInset: cardInset,
                PaneHeaderHeight: paneHeaderHeight,
                IconButtonSize: iconButtonSize,
                SplitterSize: metricOverrides.SplitterSize ?? 1.0f,
                SplitterHit: metricOverrides.SplitterHit ?? 8.0f);
        }
    }

    /// <summary>Resolves fill, border, corner radius, and border width for <paramref name="role"/>.</summary>
    public UISurfaceRecipe ResolveSurface(UISurfaceRole role)
    {
        if (role == UISurfaceRole.None)
            return default;

        if (surfaceOverrides is not null && surfaceOverrides.TryGetValue(role, out UISurfaceRecipe overridden))
            return overridden;

        UISkinMetrics metrics = Metrics;
        float borderWidth = metrics.BorderWidth;
        Vector4 textOpaque = Palette.Text with { W = 1.0f };
        Vector4 panelOpaque = Palette.Panel with { W = 1.0f };
        Vector4 subtleBorder = Palette.Border.W > 0.0f
            ? Palette.Border
            : textOpaque with { W = IsDark ? 0.10f : 0.14f };
        Vector4 strongBorder = textOpaque with { W = MathF.Max(subtleBorder.W, IsDark ? 0.22f : 0.28f) };

        switch (role)
        {
            case UISurfaceRole.Canvas:
                return new UISurfaceRecipe(Palette.Field with { W = 1.0f }, Vector4.Zero, 0.0f, 0.0f);

            case UISurfaceRole.Panel:
                return new UISurfaceRecipe(Palette.Panel, subtleBorder, metrics.RadiusMd, borderWidth);

            case UISurfaceRole.Raised:
            {
                Vector4 raisedFill = IsDark
                    ? Palette.Raised with { W = MathF.Max(Palette.Panel.W, 0.94f) }
                    : UIPalette.Towards(panelOpaque, Vector4.One, 0.72f) with { W = MathF.Max(Palette.Panel.W, 0.96f) };
                return new UISurfaceRecipe(raisedFill, subtleBorder, metrics.RadiusMd, borderWidth);
            }

            case UISurfaceRole.Card:
            {
                Vector4 cardRgb = IsDark
                    ? UIPalette.Towards(panelOpaque, textOpaque, 0.045f)
                    : UIPalette.Towards(panelOpaque, Vector4.One, 0.45f);
                return new UISurfaceRecipe(cardRgb with { W = Palette.Panel.W }, subtleBorder, metrics.RadiusCard, borderWidth);
            }

            case UISurfaceRole.Overlay:
                return new UISurfaceRecipe(Palette.Raised with { W = IsDark ? 0.96f : 0.98f }, strongBorder, metrics.RadiusLg, borderWidth);

            case UISurfaceRole.Embedded:
                return new UISurfaceRecipe(Vector4.Zero, subtleBorder, 0.0f, 0.0f);

            case UISurfaceRole.PaneHeader:
            {
                Vector4 headerRgb = UIPalette.Towards(panelOpaque, Palette.Control with { W = 1.0f }, 0.35f);
                return new UISurfaceRecipe(headerRgb with { W = Palette.Panel.W }, Vector4.Zero, 0.0f, 0.0f);
            }

            case UISurfaceRole.Splitter:
                return new UISurfaceRecipe(subtleBorder, Palette.Accent with { W = 0.85f }, 0.0f, borderWidth);

            case UISurfaceRole.Tab:
                return new UISurfaceRecipe(Palette.Control with { W = MathF.Min(Palette.Panel.W, IsDark ? 0.55f : 0.72f) }, subtleBorder, metrics.RadiusSm, borderWidth);

            case UISurfaceRole.Menu:
                return new UISurfaceRecipe(Palette.Raised with { W = IsDark ? 0.96f : 0.98f }, strongBorder, metrics.RadiusLg, borderWidth);

            case UISurfaceRole.Tooltip:
                return new UISurfaceRecipe(Palette.Raised with { W = IsDark ? 0.96f : 0.98f }, subtleBorder, metrics.RadiusMd, borderWidth);

            case UISurfaceRole.ScrollTrack:
                return new UISurfaceRecipe(Vector4.Zero, Vector4.Zero, metrics.RadiusSm, 0.0f);

            case UISurfaceRole.ScrollThumb:
                return new UISurfaceRecipe(textOpaque with { W = IsDark ? 0.24f : 0.28f }, Vector4.Zero, metrics.RadiusSm, 0.0f);

            case UISurfaceRole.Status:
                return new UISurfaceRecipe(Palette.Panel, subtleBorder, 0.0f, borderWidth);

            case UISurfaceRole.Field:
                return new UISurfaceRecipe(Palette.Field, subtleBorder, metrics.RadiusSm, borderWidth);

            case UISurfaceRole.Control:
                return new UISurfaceRecipe(Palette.Control, subtleBorder, metrics.RadiusSm, borderWidth);

            case UISurfaceRole.ControlHover:
            {
                Vector4 hoverFill = UIPalette.Towards(Palette.Control, textOpaque with { W = Palette.Control.W }, IsDark ? 0.12f : 0.08f);
                return new UISurfaceRecipe(hoverFill, strongBorder, metrics.RadiusSm, borderWidth);
            }

            case UISurfaceRole.ControlPressed:
                return new UISurfaceRecipe((Palette.Control * new Vector4(0.84f, 0.84f, 0.84f, 1.0f)) with { W = Palette.Control.W }, strongBorder, metrics.RadiusSm, borderWidth);

            case UISurfaceRole.ControlDisabled:
                return new UISurfaceRecipe(Palette.Control with { W = Palette.Control.W * 0.55f }, subtleBorder with { W = subtleBorder.W * 0.5f }, metrics.RadiusSm, borderWidth);

            case UISurfaceRole.AccentTint:
                return TintSurface(UITone.Accent, metrics, borderWidth);

            case UISurfaceRole.SuccessTint:
                return TintSurface(UITone.Success, metrics, borderWidth);

            case UISurfaceRole.WarningTint:
                return TintSurface(UITone.Warning, metrics, borderWidth);

            case UISurfaceRole.DangerTint:
                return TintSurface(UITone.Danger, metrics, borderWidth);

            case UISurfaceRole.InfoTint:
                return TintSurface(UITone.Info, metrics, borderWidth);

            case UISurfaceRole.Selection:
                return new UISurfaceRecipe(Palette.Selection, Palette.Accent with { W = 0.55f }, metrics.RadiusSm, borderWidth);

            default:
                return default;
        }
    }

    /// <summary>Resolves foreground ink colour dynamically for <paramref name="role"/>.</summary>
    public Vector4 ResolveInk(UIInkRole role)
    {
        if (inkOverrides is not null && inkOverrides.TryGetValue(role, out Vector4 overridden))
            return overridden;

        return role switch
        {
            UIInkRole.Primary or UIInkRole.Default => Palette.Text,
            UIInkRole.Secondary => UIPalette.Towards(Palette.Text, Palette.Panel with { W = 1.0f }, IsDark ? 0.20f : 0.24f),
            UIInkRole.Muted => Palette.DimText,
            UIInkRole.Control => Palette.ControlText,
            UIInkRole.Accent => Palette.Accent,
            UIInkRole.Success => Palette.Success,
            UIInkRole.Warning => Palette.Warning,
            UIInkRole.Danger => Palette.Error,
            UIInkRole.Info => Palette.Info,
            UIInkRole.OnAccent => Palette.OnAccent,
            UIInkRole.OnDark => new Vector4(0.94f, 0.96f, 0.99f, 1.0f),
            _ => Palette.Text
        };
    }

    /// <summary>Resolves fill, border, text, and icon colours for semantic <paramref name="tone"/> controls.</summary>
    public UIToneRecipe ResolveTone(UITone tone, bool tinted, bool hovered = false, bool pressed = false, bool disabled = false)
    {
        if (disabled)
            return new UIToneRecipe(Vector4.Zero, Vector4.Zero, Palette.DimText, Palette.DimText);

        Vector4 baseColor = skin.ToneColor(tone);
        Vector4 tintBase = tone == UITone.Neutral ? Palette.Accent : baseColor;
        Vector4 iconColor = tone == UITone.Neutral ? Palette.ControlText : baseColor;

        if (tinted)
        {
            float fillAlpha = pressed ? 0.28f : hovered ? 0.22f : 0.13f;
            float borderAlpha = hovered || pressed ? 0.50f : 0.32f;
            return new UIToneRecipe(
                tintBase with { W = fillAlpha },
                tintBase with { W = borderAlpha },
                Palette.ControlText,
                iconColor);
        }

        Vector4 fill = hovered || pressed
            ? (tone == UITone.Neutral ? Palette.Hover : tintBase with { W = pressed ? 0.24f : 0.15f })
            : Vector4.Zero;
        return new UIToneRecipe(fill, Vector4.Zero, Palette.ControlText, iconColor);
    }

    internal void SetSurfaceOverride(UISurfaceRole role, UISurfaceRecipe recipe)
    {
        surfaceOverrides ??= [];
        surfaceOverrides[role] = recipe;
    }

    internal void SetInkOverride(UIInkRole role, Vector4 color)
    {
        inkOverrides ??= [];
        inkOverrides[role] = color;
    }

    internal void SetMetricOverrides(in UISkinMetricOverrides overrides) => metricOverrides = overrides;

    internal void CopySettingsFrom(UISkinTokens other)
    {
        Density = other.Density;
        metricOverrides = other.metricOverrides;

        if (other.surfaceOverrides is { Count: > 0 })
            surfaceOverrides = new Dictionary<UISurfaceRole, UISurfaceRecipe>(other.surfaceOverrides);
        if (other.inkOverrides is { Count: > 0 })
            inkOverrides = new Dictionary<UIInkRole, Vector4>(other.inkOverrides);
    }

    internal int Fingerprint()
    {
        var hash = new HashCode();
        hash.Add(Density);
        hash.Add(metricOverrides);
        if (surfaceOverrides is { Count: > 0 })
        {
            foreach (var (role, recipe) in surfaceOverrides)
            {
                hash.Add(role);
                hash.Add(recipe);
            }
        }
        if (inkOverrides is { Count: > 0 })
        {
            foreach (var (role, color) in inkOverrides)
            {
                hash.Add(role);
                hash.Add(color);
            }
        }
        return hash.ToHashCode();
    }

    internal static string? CanonicalStyleName(UISurfaceRole role) => role switch
    {
        UISurfaceRole.Card => "card",
        UISurfaceRole.Panel => "panel",
        UISurfaceRole.Control or UISurfaceRole.ControlHover or UISurfaceRole.ControlPressed or UISurfaceRole.ControlDisabled => "button",
        UISurfaceRole.Tab => "tab",
        UISurfaceRole.Menu => "menu",
        UISurfaceRole.Tooltip => "tooltip",
        UISurfaceRole.Status => "status_bar",
        _ => null
    };

    private UISurfaceRecipe TintSurface(UITone tone, UISkinMetrics metrics, float borderWidth)
    {
        UIToneRecipe recipe = ResolveTone(tone, tinted: true);
        return new UISurfaceRecipe(recipe.Fill, recipe.Border, metrics.RadiusSm, borderWidth);
    }
}
