using System.Numerics;

namespace Horizon.UI.Skinning;

/// <summary>
/// Composable runtime skin customization bag passed to <see cref="UISkin.WithOverrides"/>.
/// Allows deriving an adjusted <see cref="UISkin"/> (accent, density, custom surface/ink roles)
/// without duplicating GPU atlases or fonts.
/// </summary>
public sealed class UISkinOverrides
{
    public Vector4? Accent { get; set; }
    public Vector4? Background { get; set; }
    public Vector4? Surface { get; set; }
    public Vector4? Text { get; set; }
    public Vector4? Success { get; set; }
    public Vector4? Warning { get; set; }
    public Vector4? Error { get; set; }
    public Vector4? Info { get; set; }
    public float? CornerRadius { get; set; }
    public float? PopupRadius { get; set; }
    public float? RowHeight { get; set; }
    public UIDensity? Density { get; set; }

    public Dictionary<UISurfaceRole, UISurfaceRecipe> SurfaceOverrides { get; } = [];
    public Dictionary<UIInkRole, Vector4> InkOverrides { get; } = [];

    /// <summary>Registers a custom recipe override for a specific <see cref="UISurfaceRole"/>.</summary>
    public UISkinOverrides SetSurface(UISurfaceRole role, UISurfaceRecipe recipe)
    {
        SurfaceOverrides[role] = recipe;
        return this;
    }

    /// <summary>Registers a custom foreground ink override for a specific <see cref="UIInkRole"/>.</summary>
    public UISkinOverrides SetInk(UIInkRole role, Vector4 color)
    {
        InkOverrides[role] = color;
        return this;
    }
}
