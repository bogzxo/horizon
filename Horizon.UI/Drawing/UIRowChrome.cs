using System.Numerics;

using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// Shared selection and hover highlight painter for list, tree, and dropdown rows so all row-based controls share one
/// inset, corner radius, fill recipe, and keyboard focus ring.
/// </summary>
public static class UIRowChrome
{
    /// <summary>Returns the inset highlight pill rectangle for a row using skin spacing tokens.</summary>
    public static UIRect InsetRow(UIRect row, UISkin skin)
    {
        float insetX = MathF.Max(2.0f, skin.Tokens.Metrics.SpaceXs);
        return row.Shrink(new UIEdges(insetX, 1.0f));
    }

    /// <summary>Paints a row hover highlight pill (transparent when inactive so quad counts stay stable).</summary>
    public static void PaintHover(UIDrawList list, UIRect pill, bool hovered, float alphaScale = 1.0f)
    {
        UISkin skin = list.Skin;
        if (hovered && list.Surface("selection", UISurfaceState.Hover, pill))
            return;

        UISurfaceRecipe hoverRecipe = skin.Tokens.ResolveSurface(UISurfaceRole.ControlHover);
        float radius = skin.Tokens.Metrics.RadiusSm;
        Vector4 fill = hovered ? hoverRecipe.Fill with { W = hoverRecipe.Fill.W * alphaScale } : hoverRecipe.Fill with { W = 0.0f };
        list.RoundRect(pill, radius, fill);
    }

    /// <summary>Paints a selected row pill using the skin's selection surface style or <see cref="UISurfaceRole.Selection"/> recipe.</summary>
    public static void PaintSelection(UIDrawList list, UIRect pill, bool focused, Vector4 tint)
    {
        UISkin skin = list.Skin;
        UISurfaceState state = focused ? UISurfaceState.Selected : UISurfaceState.SelectedUnfocused;
        if (list.Surface("selection", state, pill, tint))
            return;

        UISurfaceRecipe recipe = skin.Tokens.ResolveSurface(UISurfaceRole.Selection);
        Vector4 fill = focused ? recipe.Fill : skin.TextColor with { W = MathF.Min(0.17f, recipe.Fill.W) };
        list.RoundRect(pill, skin.Tokens.Metrics.RadiusSm, fill * tint);
    }
}
