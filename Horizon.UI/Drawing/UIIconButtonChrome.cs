using System.Numerics;

using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// Shared compact flat icon-button painter for pane headers, toolbars, and dock chrome.
/// Renders a centered rounded hit pill using <see cref="UISkinTokens"/> rather than OS window caption boxes.
/// </summary>
public static class UIIconButtonChrome
{
    /// <summary>
    /// Computes the centered rounded button rectangle inside <paramref name="slot"/> sized to
    /// <see cref="UISkinMetrics.IconButtonSize"/> (clamped neatly inside the slot).
    /// </summary>
    public static UIRect PillRect(UISkin skin, UIRect slot)
    {
        float side = MathF.Min(skin.Tokens.Metrics.IconButtonSize, MathF.Min(slot.Width - 2.0f, slot.Height - 2.0f));
        side = MathF.Max(14.0f, MathF.Round(side));
        return UIRect.FromCenter(slot.Center, new Vector2(side, side));
    }

    /// <summary>Paints a compact rounded icon button inside <paramref name="slot"/>.</summary>
    public static void Paint(
        UIDrawList list,
        UIRect slot,
        string icon,
        bool hovered,
        bool pressed,
        bool active = false,
        bool disabled = false,
        UITone tone = UITone.Neutral)
    {
        if (slot.Width <= 0.0f || slot.Height <= 0.0f)
            return;

        UISkin skin = list.Skin;
        UIRect pill = PillRect(skin, slot);
        float radius = skin.Tokens.Metrics.RadiusSm;

        UITone effectiveTone = active && tone == UITone.Neutral ? UITone.Accent : tone;
        UIToneRecipe recipe = skin.Tokens.ResolveTone(
            effectiveTone,
            tinted: active && !disabled,
            hovered: hovered && !disabled,
            pressed: pressed && !disabled,
            disabled: disabled);

        if (recipe.Fill.W > 0.0f)
            list.RoundRect(pill, radius, recipe.Fill);

        if (recipe.Border.W > 0.0f)
            list.RoundOutline(pill, radius, skin.Tokens.Metrics.BorderWidth, recipe.Border);

        if (string.IsNullOrEmpty(icon) || !UISymbols.TryGet(icon, out _))
            return;

        Vector4 ink = disabled
            ? skin.Tokens.ResolveInk(UIInkRole.Muted) with { W = skin.Tokens.ResolveInk(UIInkRole.Muted).W * 0.6f }
            : effectiveTone != UITone.Neutral
                ? recipe.Icon
                : (hovered || pressed ? skin.Tokens.ResolveInk(UIInkRole.Primary) : skin.Tokens.ResolveInk(UIInkRole.Muted));

        float iconSize = MathF.Round(Math.Clamp(pill.Height * 0.56f, 10.0f, 16.0f));
        UIRect iconRect = UIRect.FromCenter(pill.Center, new Vector2(iconSize, iconSize));
        list.Symbol(icon, iconRect, ink);
    }
}
