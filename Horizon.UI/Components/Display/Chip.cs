using System.Numerics;

using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Compact rounded pill control for filters, tags, status counts, and toggleable choices. Automatically measures its
/// own text width from the active skin's font metrics and resolves colours through <see cref="UISkinTokens"/>.
/// </summary>
public class Chip : UIComponent
{
    private const float DEFAULT_HEIGHT = 24.0f;
    private const float DOT_SIZE = 6.0f;
    private const float GAP = 5.0f;

    /// <summary>Horizontal inner padding on each side of the chip.</summary>
    public float PaddingX { get; set; } = 8.0f;

    /// <summary>Label text inside the chip.</summary>
    public string Text { get; set; } = string.Empty;

    /// <summary>Optional Codicon symbol shown before <see cref="Text"/>.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>Optional coloured status/identity dot shown before <see cref="Text"/>.</summary>
    public Vector4? DotColor { get; set; }

    /// <summary>Optional trailing count badge appended after <see cref="Text"/>.</summary>
    public int? Count { get; set; }

    /// <summary>Whether the chip is currently selected/active.</summary>
    public bool Selected { get; set; }

    /// <summary>Semantic tone for the selected fill and border.</summary>
    public UITone Tone { get; set; } = UITone.Accent;

    /// <summary>Optional explicit text scale; defaults to 0.12f.</summary>
    public float TextScale { get; set; } = 0.12f;

    /// <summary>Whether clicking toggles/fires <see cref="OnPressed"/>.</summary>
    public Action? OnPressed { get; set; }

    protected override bool HitTestVisible => OnPressed is not null;

    protected internal override bool TabStop => OnPressed is not null;

    private string DisplayText => Count is { } c ? $"{Text}  {c}" : Text;

    protected override Vector2 Measure(UISkin skin)
    {
        float scale = TextScale > 0.0f ? TextScale : skin.TextScale * 0.82f;
        float h = Size.Y > 0.0f ? Size.Y : MathF.Max(22.0f, MathF.Round(skin.Tokens.Metrics.RowHeight * 0.85f));
        float w = PaddingX * 2.0f;

        if (DotColor is not null)
            w += DOT_SIZE + GAP;
        if (Icon.Length > 0 && UISymbols.TryGet(Icon, out _))
            w += MathF.Round(h * 0.52f) + GAP;

        string text = DisplayText;
        if (text.Length > 0)
            w += skin.Font.MeasureLine(text, scale, Selected ? UITextStyle.Bold : UITextStyle.None, default);

        return new Vector2(MathF.Ceiling(MathF.Max(w, Size.X)), h);
    }

    protected internal override void OnClick()
    {
        if (EnabledInHierarchy)
            OnPressed?.Invoke();
    }

    protected internal override void OnTextInput(char character)
    {
        if (character is UIKeyboard.ENTER or ' ' && EnabledInHierarchy)
            OnPressed?.Invoke();
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        UISkinTokens tokens = skin.Tokens;
        bool enabled = EnabledInHierarchy;
        bool interactive = OnPressed is not null && enabled;
        bool hovered = interactive && IsHovered;
        bool pressed = interactive && IsPressed;
        float radius = tokens.IsSquare ? 0.0f : Bounds.Height * 0.5f;

        Vector4 fill;
        Vector4 border;
        Vector4 ink;

        if (Selected)
        {
            UIToneRecipe tone = tokens.ResolveTone(Tone, tinted: true, hovered: hovered, pressed: pressed);
            fill = tone.Fill;
            border = tone.Border;
            ink = tokens.ResolveInk(UIInkRole.Primary);
        }
        else
        {
            UISurfaceRecipe surface = tokens.ResolveSurface(pressed ? UISurfaceRole.ControlPressed : hovered ? UISurfaceRole.ControlHover : UISurfaceRole.Raised);
            fill = hovered || pressed ? surface.Fill : surface.Fill with { W = surface.Fill.W * 0.45f };
            border = tokens.ResolveSeparator();
            ink = hovered ? tokens.ResolveInk(UIInkRole.Primary) : tokens.ResolveInk(UIInkRole.Secondary);
        }

        Vector4 tint = enabled ? Vector4.One : skin.DisabledTint;
        list.RoundRect(Bounds, radius, fill * tint);
        if (border.W > 0.0f)
            list.RoundOutline(Bounds, radius, tokens.Metrics.BorderWidth, border * tint);

        float scale = TextScale > 0.0f ? TextScale : skin.TextScale * 0.82f;
        UITextStyle textStyle = Selected ? UITextStyle.Bold : UITextStyle.None;
        string text = DisplayText;
        float textW = text.Length > 0 ? skin.Font.MeasureLine(text, scale, textStyle, default) : 0.0f;
        float iconSize = Icon.Length > 0 && UISymbols.TryGet(Icon, out _) ? MathF.Round(Bounds.Height * 0.52f) : 0.0f;
        float totalW = (DotColor is not null ? DOT_SIZE + (iconSize > 0.0f || textW > 0.0f ? GAP : 0.0f) : 0.0f)
            + (iconSize > 0.0f ? iconSize + (textW > 0.0f ? GAP : 0.0f) : 0.0f)
            + textW;

        float x = MathF.Max(Bounds.Min.X + PaddingX, Bounds.Center.X - totalW * 0.5f);
        float cy = Bounds.Center.Y;

        if (DotColor is { } dot)
        {
            var dotRect = new UIRect(new Vector2(x, cy - DOT_SIZE * 0.5f), new Vector2(x + DOT_SIZE, cy + DOT_SIZE * 0.5f));
            list.RoundRect(dotRect, DOT_SIZE * 0.5f, dot * tint);
            x += DOT_SIZE + GAP;
        }

        if (iconSize > 0.0f)
        {
            var iconRect = new UIRect(new Vector2(x, cy - iconSize * 0.5f), new Vector2(x + iconSize, cy + iconSize * 0.5f));
            list.Symbol(Icon, iconRect, ink * tint);
            x += iconSize + GAP;
        }

        if (text.Length > 0)
        {
            float avail = MathF.Max(0.0f, Bounds.Max.X - PaddingX - x);
            string drawn = UITextTrim.Fit(skin.Font, text, scale, avail, UITextTrimming.End, bold: Selected, markup: false);
            float textH = skin.Font.Measure(drawn, scale, markup: false).Y;
            list.Text(drawn, new Vector2(x, cy + textH * 0.5f), scale, ink * tint, false, textStyle, default);
        }
    }
}
