using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Shared dock pane-group component and chrome helper used by <see cref="DockWorkspace"/> and <see cref="DockZoneHost"/>.
/// Renders pane headers, leading/trailing actions, tabs, optional subtitles, and group surfaces using
/// <see cref="UISkinTokens"/>, <see cref="UISurfaceContext"/>, <see cref="UITabChrome"/>, and <see cref="UIIconButtonChrome"/>.
/// </summary>
public class DockPaneHost : UIComponent
{
    internal const float SUBTITLE_HEIGHT = 20.0f;
    internal const float TAB_MIN_WIDTH = 56.0f;
    internal const float TAB_MAX_WIDTH = 180.0f;
    private const float MIN_TITLE_WIDTH = 76.0f;

    internal enum ChromeButtonKind { Action, Float, Dock, Close }

    internal readonly record struct TabSlot(string PaneId, UIRect Rect);

    internal readonly record struct ButtonSlot(ChromeButtonKind Kind, UIRect Rect, DockPaneAction? Action = null, int ActionIndex = -1, bool IsLeading = false);

    /// <summary>Visual chrome mode; <see cref="DockChromeStyle.Auto"/> adapts to the enclosing <see cref="UISurfaceContext"/> and skin.</summary>
    public DockChromeStyle Chrome { get; set; } = DockChromeStyle.Auto;

    /// <summary>Optional explicit header height override; defaults to <see cref="UISkinMetrics.PaneHeaderHeight"/>.</summary>
    public float? HeaderHeight { get; set; }

    /// <summary>Resolves <see cref="DockChromeStyle.Auto"/> against the active skin and enclosing surface context.</summary>
    public static DockChromeStyle ResolveChromeStyle(DockChromeStyle requested, UISkin skin, in UISurfaceContext host)
    {
        if (requested != DockChromeStyle.Auto)
            return requested;
        if (skin.Tokens.IsSquare)
            return DockChromeStyle.Flat;
        return host.PrefersEmbeddedChrome ? DockChromeStyle.Embedded : DockChromeStyle.Carded;
    }

    internal static float EffectiveHeaderHeight(UISkin? skin, float? explicitHeight) =>
        explicitHeight is { } h and > 0.0f
            ? h
            : (skin is not null ? skin.Tokens.Metrics.PaneHeaderHeight : 28.0f);

    internal static float EffectiveButtonWidth(UISkin? skin) =>
        skin is not null ? MathF.Max(22.0f, skin.Tokens.Metrics.IconButtonSize) : 24.0f;

    internal static float EffectiveSubtitleHeight(DockPane? pane) =>
        pane is { Subtitle.Length: > 0 } ? SUBTITLE_HEIGHT : 0.0f;

    internal static void BuildHeaderChrome(
        UIRect bar,
        DockPane? activePane,
        IReadOnlyList<string> paneIds,
        bool isFloating,
        UISkin? skin,
        List<ButtonSlot> buttons,
        List<TabSlot> tabs,
        out float titleMinX,
        out float titleMaxX,
        Func<string, DockPane?>? resolvePane = null,
        Func<string, string>? resolveText = null)
    {
        buttons.Clear();
        tabs.Clear();

        float btnW = EffectiveButtonWidth(skin);
        float pad = 4.0f;
        float right = bar.Max.X - pad;

        if (activePane?.Closable == true)
        {
            buttons.Add(new ButtonSlot(ChromeButtonKind.Close, new UIRect(new Vector2(right - btnW, bar.Min.Y), new Vector2(right, bar.Max.Y))));
            right -= btnW;
        }

        if (isFloating)
        {
            if (activePane?.CanDock == true)
            {
                buttons.Add(new ButtonSlot(ChromeButtonKind.Dock, new UIRect(new Vector2(right - btnW, bar.Min.Y), new Vector2(right, bar.Max.Y))));
                right -= btnW;
            }
        }
        else if (activePane?.CanFloat == true)
        {
            buttons.Add(new ButtonSlot(ChromeButtonKind.Float, new UIRect(new Vector2(right - btnW, bar.Min.Y), new Vector2(right, bar.Max.Y))));
            right -= btnW;
        }

        float left = bar.Min.X + pad;
        if (activePane?.LeadingActions is { Count: > 0 } leading)
        {
            for (int i = 0; i < leading.Count; i++)
            {
                DockPaneAction action = leading[i];
                if (action.IsVisible?.Invoke() == false)
                    continue;
                buttons.Add(new ButtonSlot(ChromeButtonKind.Action, new UIRect(new Vector2(left, bar.Min.Y), new Vector2(left + btnW, bar.Max.Y)), action, i, IsLeading: true));
                left += btnW;
            }
        }

        // Only place title actions while the header retains enough room for a readable title (preventing "..." collapse).
        if (activePane?.TitleActions is { Count: > 0 } actions)
        {
            var visibleActions = new List<(DockPaneAction Action, int Index)>(actions.Count);
            for (int i = 0; i < actions.Count; i++)
            {
                if (actions[i].IsVisible?.Invoke() != false)
                    visibleActions.Add((actions[i], i));
            }

            float roomForActions = MathF.Max(0.0f, (right - left) - MIN_TITLE_WIDTH);
            int maxFit = (int)MathF.Floor(roomForActions / MathF.Max(1.0f, btnW));
            int countToShow = Math.Clamp(maxFit, 0, visibleActions.Count);
            for (int i = countToShow - 1; i >= 0; i--)
            {
                var (action, index) = visibleActions[i];
                buttons.Add(new ButtonSlot(ChromeButtonKind.Action, new UIRect(new Vector2(right - btnW, bar.Min.Y), new Vector2(right, bar.Max.Y)), action, index, IsLeading: false));
                right -= btnW;
            }
        }

        titleMinX = MathF.Min(left, right);
        titleMaxX = MathF.Max(titleMinX, right);

        if (paneIds.Count > 1)
        {
            float available = MathF.Max(0.0f, titleMaxX - titleMinX);
            Span<float> widths = paneIds.Count <= 16 ? stackalloc float[paneIds.Count] : new float[paneIds.Count];
            float totalNatural = 0.0f;
            float tabScale = skin is not null ? skin.TextScale * 0.90f : 0.135f;
            float iconSize = MathF.Round(Math.Clamp(bar.Height * 0.50f, 11.0f, 15.0f));

            for (int i = 0; i < paneIds.Count; i++)
            {
                DockPane? tabPane = resolvePane?.Invoke(paneIds[i]);
                float w;
                if (skin is not null && tabPane is not null)
                {
                    string title = resolveText is not null ? resolveText(tabPane.Title) : tabPane.Title;
                    float textW = !string.IsNullOrEmpty(title) ? skin.Font.MeasureLine(title, tabScale, UITextStyle.Bold, default) : 0.0f;
                    float iconW = !string.IsNullOrEmpty(tabPane.Icon) && UISymbols.TryGet(tabPane.Icon, out _) ? iconSize + 6.0f : 0.0f;
                    w = Math.Clamp(textW + iconW + 22.0f, TAB_MIN_WIDTH, TAB_MAX_WIDTH);
                }
                else
                {
                    w = Math.Clamp(available / paneIds.Count, MathF.Min(TAB_MIN_WIDTH, available / paneIds.Count), TAB_MAX_WIDTH);
                }
                widths[i] = w;
                totalNatural += w;
            }

            float shrink = totalNatural > available && totalNatural > 0.0f ? available / totalNatural : 1.0f;
            float x = titleMinX;
            for (int i = 0; i < paneIds.Count; i++)
            {
                float w = widths[i] * shrink;
                float tabRight = MathF.Min(titleMaxX, x + w);
                tabs.Add(new TabSlot(paneIds[i], new UIRect(new Vector2(x, bar.Min.Y), new Vector2(tabRight, bar.Max.Y))));
                x = tabRight;
            }
        }
        else if (activePane is not null)
        {
            tabs.Add(new TabSlot(activePane.Id, new UIRect(new Vector2(titleMinX, bar.Min.Y), new Vector2(titleMaxX, bar.Max.Y))));
        }
    }

    internal static void PaintGroupChrome(
        UIDrawList list,
        UISkin skin,
        DockChromeStyle style,
        in UISurfaceContext hostCtx,
        UIRect groupRect,
        UIRect headerRect,
        UIRect subtitleRect,
        DockPane? activePane,
        string? activePaneId,
        Func<string, DockPane?> resolvePane,
        Func<string, string> resolveText,
        IReadOnlyList<TabSlot> tabs,
        IReadOnlyList<ButtonSlot> buttons,
        float titleMinX,
        float titleMaxX,
        bool isActiveGroup,
        bool isHovered,
        bool isPressed,
        Vector2 pointer)
    {
        UISkinTokens tokens = skin.Tokens;
        Vector4 separator = tokens.ResolveSeparator();
        float borderW = MathF.Max(1.0f, tokens.Metrics.BorderWidth);
        bool glassy = hostCtx.Translucent && !tokens.IsSquare;

        // 1. Group background: Embedded inherits the host card seamlessly (zero double-fill slab, zero four-sided outline).
        if (style == DockChromeStyle.Carded)
        {
            list.Surface(groupRect, UISurfaceRole.Card, in hostCtx);
        }
        else if (style == DockChromeStyle.Flat)
        {
            // Flat square themes still avoid compounding alpha on translucent hosts.
            if (!hostCtx.Translucent && !hostCtx.IsValid)
                list.Surface(groupRect, UISurfaceRole.Panel, in hostCtx);
        }

        // 2. Header band: transparent on translucent/embedded hosts; subtle tinted header on opaque standalone surfaces.
        if (style == DockChromeStyle.Carded && !hostCtx.Translucent)
        {
            UISurfaceRecipe headerRecipe = tokens.ResolveSurface(UISurfaceRole.PaneHeader);
            if (headerRecipe.Fill.W > 0.0f)
                list.Rect(headerRect, headerRecipe.Fill);
        }

        // Single pixel-snapped hairline separating header (or subtitle) from body.
        UIRect bottomEdge = subtitleRect.Height > 0.0f ? subtitleRect : headerRect;
        float lineY = MathF.Floor(bottomEdge.Min.Y);
        list.Rect(
            new UIRect(new Vector2(bottomEdge.Min.X, lineY), new Vector2(bottomEdge.Max.X, lineY + borderW)),
            separator);

        // 3. Tabs or single-pane title + context (unified: ink weight for lone pane, soft pill for multi-tab group).
        if (tabs.Count > 1)
        {
            for (int i = 0; i < tabs.Count; i++)
            {
                TabSlot slot = tabs[i];
                if (resolvePane(slot.PaneId) is not { } pane)
                    continue;

                bool tabActive = string.Equals(activePaneId, slot.PaneId, StringComparison.Ordinal);
                bool tabHover = isHovered && slot.Rect.Contains(pointer);
                UITabChrome.PaintTab(
                    list,
                    slot.Rect,
                    pane.Icon,
                    resolveText(pane.Title),
                    active: tabActive,
                    hovered: tabHover,
                    glassy: glassy,
                    isActiveGroup: isActiveGroup);
            }
        }
        else if (activePane is not null)
        {
            var titleArea = new UIRect(new Vector2(titleMinX, headerRect.Min.Y), new Vector2(titleMaxX, headerRect.Max.Y));
            Vector4 titleInk = isActiveGroup
                ? tokens.ResolveInk(UIInkRole.Primary)
                : tokens.ResolveInk(UIInkRole.Secondary);
            list.PushClip(titleArea);
            UITabChrome.PaintTitle(
                list,
                titleArea,
                activePane.Icon,
                resolveText(activePane.Title),
                string.IsNullOrWhiteSpace(activePane.Context) ? null : resolveText(activePane.Context),
                titleInk,
                bold: isActiveGroup,
                horizontalPad: 6.0f);
            list.PopClip();
        }

        // 4. Optional compact subtitle strip beneath header (e.g. Inspector namespace/type).
        if (activePane is { Subtitle.Length: > 0 } && subtitleRect.Width > 12.0f && subtitleRect.Height > 0.0f)
        {
            string sub = resolveText(activePane.Subtitle);
            float subScale = skin.TextScale * 0.84f;
            float avail = subtitleRect.Width - 16.0f;
            string fitted = UITextTrim.Fit(list.Font, sub, subScale, avail, UITextTrimming.End, bold: false, markup: false);
            float tall = list.Font.Measure(fitted, subScale, false).Y;
            list.PushClip(subtitleRect);
            list.Text(
                fitted,
                new Vector2(subtitleRect.Min.X + 8.0f, subtitleRect.Center.Y + tall * 0.5f),
                subScale,
                tokens.ResolveInk(UIInkRole.Muted),
                false,
                UITextStyle.None,
                default);
            list.PopClip();
        }

        // 5. Rounded flat icon buttons (leading actions, trailing title actions, float/dock, close).
        PaintChromeButtons(list, buttons, isHovered, isPressed, pointer);
    }

    internal static void PaintChromeButtons(
        UIDrawList list,
        IReadOnlyList<ButtonSlot> buttons,
        bool isHovered,
        bool isPressed,
        Vector2 pointer)
    {
        for (int i = 0; i < buttons.Count; i++)
        {
            ButtonSlot slot = buttons[i];
            bool disabled = slot.Kind == ChromeButtonKind.Action && slot.Action?.IsEnabled?.Invoke() == false;
            bool over = !disabled && isHovered && slot.Rect.Contains(pointer);
            bool down = over && isPressed;
            bool activeAction = slot.Kind == ChromeButtonKind.Action && slot.Action?.IsActive?.Invoke() == true;
            UITone tone = slot.Kind == ChromeButtonKind.Action && slot.Action is { } act ? act.Tone : UITone.Neutral;

            string icon = slot.Kind switch
            {
                ChromeButtonKind.Close => "close",
                ChromeButtonKind.Float => "multiple-windows",
                ChromeButtonKind.Dock => "layout",
                _ => slot.Action?.Icon ?? string.Empty
            };

            UIIconButtonChrome.Paint(list, slot.Rect, icon, over, down, activeAction, disabled, tone);
        }
    }

    internal static string ResolveButtonTooltip(IReadOnlyList<ButtonSlot> buttons, Vector2 pointer)
    {
        for (int i = 0; i < buttons.Count; i++)
        {
            ButtonSlot slot = buttons[i];
            if (!slot.Rect.Contains(pointer))
                continue;

            return slot.Kind switch
            {
                ChromeButtonKind.Close => "Close",
                ChromeButtonKind.Float => "Float pane",
                ChromeButtonKind.Dock => "Dock pane",
                ChromeButtonKind.Action => slot.Action?.Tooltip ?? string.Empty,
                _ => string.Empty
            };
        }

        return string.Empty;
    }

    internal static bool TryFindButton(IReadOnlyList<ButtonSlot> buttons, Vector2 point, out ButtonSlot match)
    {
        for (int i = 0; i < buttons.Count; i++)
        {
            ButtonSlot slot = buttons[i];
            if (!slot.Rect.Contains(point))
                continue;
            if (slot.Kind == ChromeButtonKind.Action && slot.Action?.IsEnabled?.Invoke() == false)
                continue;

            match = slot;
            return true;
        }

        match = default;
        return false;
    }
}
