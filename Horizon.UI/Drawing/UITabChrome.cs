using System.Numerics;

using Horizon.UI.Components;
using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// Shared tab pill and pane-header title painter unifying <see cref="TabStrip"/>, <see cref="TabPanel"/>,
/// <see cref="DockPaneHost"/>, and <see cref="DockZoneHost"/> onto a single rounded-pill tab language with
/// <see cref="UITextTrim"/> ellipsis truncation.
/// </summary>
public static class UITabChrome
{
    /// <summary>Resolves the soft fill colour for an active tab pill.</summary>
    public static Vector4 ActivePillFill(UISkin skin, bool glassy)
    {
        if (glassy)
        {
            return skin.Tokens.IsDark
                ? new Vector4(1.0f, 1.0f, 1.0f, 0.12f)
                : new Vector4(1.0f, 1.0f, 1.0f, 0.58f);
        }

        return skin.Tokens.ResolveSurface(UISurfaceRole.Tab).Fill;
    }

    /// <summary>Paints a single tab pill with icon and ellipsis-trimmed title inside <paramref name="slot"/>.</summary>
    public static void PaintTab(
        UIDrawList list,
        UIRect slot,
        string icon,
        string title,
        bool active,
        bool hovered,
        bool glassy,
        bool isActiveGroup = true)
    {
        if (slot.Width <= 0.0f || slot.Height <= 0.0f)
            return;

        UISkin skin = list.Skin;
        UIRect pill = slot.Shrink(new UIEdges(2.0f, 3.0f));
        float radius = skin.Tokens.Metrics.RadiusSm;

        UISurfaceState state = active ? UISurfaceState.Selected : hovered ? UISurfaceState.Hover : UISurfaceState.Normal;
        bool styled = list.Surface("tab", state, pill, radius: radius);

        if (!styled)
        {
            if (active)
            {
                list.RoundRect(pill, radius, ActivePillFill(skin, glassy));
                if (glassy && !skin.Tokens.IsSquare)
                {
                    Vector4 rim = skin.Tokens.IsDark
                        ? new Vector4(1.0f, 1.0f, 1.0f, 0.20f)
                        : new Vector4(1.0f, 1.0f, 1.0f, 0.62f);
                    list.RoundOutline(pill, radius, skin.Tokens.Metrics.BorderWidth, rim);
                }
            }
            else if (hovered)
            {
                list.RoundRect(pill, radius, skin.HoverColor);
            }
        }

        Vector4 ink = active
            ? (isActiveGroup ? skin.Tokens.ResolveInk(UIInkRole.Primary) : skin.Tokens.ResolveInk(UIInkRole.Secondary))
            : hovered
                ? skin.Tokens.ResolveInk(UIInkRole.Primary)
                : skin.Tokens.ResolveInk(UIInkRole.Muted);

        PaintTitle(list, pill, icon, title, context: null, ink, bold: active && isActiveGroup, horizontalPad: 8.0f);
    }

    /// <summary>
    /// Paints a pane header icon, primary title, and optional muted secondary <paramref name="context"/> string
    /// (such as a scene name or selected object name), trimming gracefully with ellipses so text never hard-clips.
    /// </summary>
    public static void PaintTitle(
        UIDrawList list,
        UIRect area,
        string icon,
        string title,
        string? context,
        Vector4 primaryInk,
        bool bold,
        float horizontalPad = 8.0f)
    {
        if (area.Width <= horizontalPad * 2.0f || area.Height <= 0.0f)
            return;

        UISkin skin = list.Skin;
        float x = area.Min.X + horizontalPad;
        float maxRight = area.Max.X - horizontalPad;
        float scale = skin.TextScale * 0.92f;

        if (!string.IsNullOrEmpty(icon) && UISymbols.TryGet(icon, out _))
        {
            float iconSize = MathF.Round(Math.Clamp(area.Height * 0.52f, 11.0f, 16.0f));
            if (x + iconSize <= maxRight)
            {
                var iconRect = new UIRect(
                    new Vector2(x, area.Center.Y - iconSize * 0.5f),
                    new Vector2(x + iconSize, area.Center.Y + iconSize * 0.5f));
                list.Symbol(icon, iconRect, primaryInk);
                x += iconSize + 6.0f;
            }
        }

        float avail = maxRight - x;
        if (avail <= 4.0f || string.IsNullOrEmpty(title))
            return;

        bool hasContext = !string.IsNullOrWhiteSpace(context);
        float titleWidth = list.Font.MeasureLine(title, scale, bold ? UITextStyle.Bold : UITextStyle.None, default);

        if (!hasContext)
        {
            string fitted = UITextTrim.Fit(list.Font, title, scale, avail, UITextTrimming.End, bold, markup: false);
            float tall = list.Font.Measure(fitted, scale, false).Y;
            list.Text(fitted, new Vector2(x, area.Center.Y + tall * 0.5f), scale, primaryInk, false, bold ? UITextStyle.Bold : UITextStyle.None, default);
            return;
        }

        // Reserve room for context when title fits with room to spare; trim context first, then title if tight.
        string fittedTitle = titleWidth <= avail
            ? title
            : UITextTrim.Fit(list.Font, title, scale, avail, UITextTrimming.End, bold, markup: false);
        float drawnTitleW = list.Font.MeasureLine(fittedTitle, scale, bold ? UITextStyle.Bold : UITextStyle.None, default);
        float titleTall = list.Font.Measure(fittedTitle, scale, false).Y;
        list.Text(fittedTitle, new Vector2(x, area.Center.Y + titleTall * 0.5f), scale, primaryInk, false, bold ? UITextStyle.Bold : UITextStyle.None, default);

        float ctxX = x + drawnTitleW + 6.0f;
        float ctxAvail = maxRight - ctxX;
        if (ctxAvail <= 18.0f)
            return;

        string ctxText = "\u00B7 " + context!.Trim();
        float ctxScale = skin.TextScale * 0.86f;
        string fittedCtx = UITextTrim.Fit(list.Font, ctxText, ctxScale, ctxAvail, UITextTrimming.End, bold: false, markup: false);
        float ctxTall = list.Font.Measure(fittedCtx, ctxScale, false).Y;
        Vector4 mutedInk = skin.Tokens.ResolveInk(UIInkRole.Muted);
        list.Text(fittedCtx, new Vector2(ctxX, area.Center.Y + ctxTall * 0.5f), ctxScale, mutedInk, false, UITextStyle.None, default);
    }
}
