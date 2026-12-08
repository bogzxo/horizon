using System.Numerics;

using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// Shared splitter chrome painter used by docking workspaces, external dock zones, and split panels.
/// Keeps split seams quiet at rest (invisible in carded gutters or a single 1pt hairline when embedded)
/// and illuminates a crisp 2pt accent bar only while hovered or dragged—never a permanent pill handle.
/// </summary>
public static class UISplitterChrome
{
    /// <summary>
    /// Paints a horizontal or vertical splitter seam centered inside <paramref name="rect"/>.
    /// </summary>
    /// <param name="list">Target draw list.</param>
    /// <param name="rect">Splitter seam rectangle (either the thin visual slot or hit band).</param>
    /// <param name="verticalLine">True when the seam runs vertically (separating left/right columns); false when horizontal (separating top/bottom rows).</param>
    /// <param name="hovered">True when the pointer is over the splitter's hit region.</param>
    /// <param name="dragging">True while the user is actively dragging the splitter.</param>
    /// <param name="drawIdleHairline">True to draw a single 1pt separator hairline at rest (embedded/flat layouts); false to stay invisible until hovered (carded gutters).</param>
    public static void Paint(
        UIDrawList list,
        UIRect rect,
        bool verticalLine,
        bool hovered,
        bool dragging,
        bool drawIdleHairline = true)
    {
        if (rect.Width <= 0.0f || rect.Height <= 0.0f)
            return;

        UISkin skin = list.Skin;
        bool lit = hovered || dragging;
        if (!lit && !drawIdleHairline)
            return;

        float thickness = lit ? 2.0f : MathF.Max(1.0f, skin.Tokens.Metrics.BorderWidth);
        Vector4 color = lit
            ? skin.AccentColor with { W = dragging ? 0.90f : 0.72f }
            : skin.Tokens.ResolveSeparator();

        UIRect line = verticalLine
            ? new UIRect(
                new Vector2(MathF.Round(rect.Center.X - thickness * 0.5f), rect.Min.Y),
                new Vector2(MathF.Round(rect.Center.X - thickness * 0.5f) + thickness, rect.Max.Y))
            : new UIRect(
                new Vector2(rect.Min.X, MathF.Round(rect.Center.Y - thickness * 0.5f)),
                new Vector2(rect.Max.X, MathF.Round(rect.Center.Y - thickness * 0.5f) + thickness));

        if (lit)
            list.RoundRect(line, thickness * 0.5f, color);
        else
            list.Rect(line, color);
    }
}
