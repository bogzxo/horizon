using System.Numerics;

using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Semantic callout / banner box resolved live from <see cref="UISkinTokens.ResolveTone"/> on every paint, so skin and
/// theme switches update fill, outline, stripe, and ink automatically without custom wrapper panels.
/// </summary>
public class Notice : Panel
{
    private readonly Label bodyLabel;

    /// <summary>Semantic tone controlling the tinted fill, border, and optional accent stripe.</summary>
    public UITone Tone { get; set; } = UITone.Info;

    /// <summary>Optional Codicon name shown before the message.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>Message text rendered inside the notice.</summary>
    public string Text
    {
        get => message;
        set
        {
            message = value ?? string.Empty;
            SyncLabel();
        }
    }

    /// <summary>Whether to paint a crisp left accent stripe in the tone colour.</summary>
    public bool AccentStripe { get; set; }

    /// <summary>Text scale for the message label.</summary>
    public float TextScale
    {
        get => bodyLabel.TextScale;
        set => bodyLabel.TextScale = value;
    }

    private string message = string.Empty;

    public Notice(string text = "", UITone tone = UITone.Info, string icon = "")
    {
        Tone = tone;
        Icon = icon;
        Fill = UIFill.Horizontal;
        Padding = new UIEdges(10.0f, 6.0f, 10.0f, 6.0f);
        bodyLabel = Add(new Label
        {
            Fill = UIFill.Horizontal,
            Align = Origin.TopLeft,
            Wrap = true,
            TextScale = 0.125f,
            InkRole = UIInkRole.Primary
        });
        Text = text;
    }

    private void SyncLabel()
    {
        string prefix = Icon.Length > 0 ? $"$({Icon}) " : string.Empty;
        bodyLabel.Text = UIRichText.Literal(prefix + message);
    }

    protected override void Arrange(UIRect content)
    {
        SyncLabel();
        UIRect inner = AccentStripe ? content.Shrink(new UIEdges(6.0f, 0.0f, 0.0f, 0.0f)) : content;
        bodyLabel.ArrangeTree(inner);
    }

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        UISkinTokens tokens = skin.Tokens;
        UIToneRecipe recipe = tokens.ResolveTone(Tone, tinted: true, hovered: false, pressed: false);
        float radius = Radius > 0.0f ? Radius : tokens.Metrics.RadiusMd;

        list.RoundRect(Bounds, radius, recipe.Fill);
        if (recipe.Border.W > 0.0f)
            list.RoundOutline(Bounds, radius, tokens.Metrics.BorderWidth, recipe.Border);

        if (AccentStripe && Bounds.Height > 4.0f)
        {
            Vector4 stripe = Tone == UITone.Neutral ? skin.AccentColor : skin.ToneColor(Tone);
            var stripeRect = new UIRect(
                new Vector2(Bounds.Min.X + 3.0f, Bounds.Min.Y + 4.0f),
                new Vector2(Bounds.Min.X + 6.0f, Bounds.Max.Y - 4.0f));
            list.RoundRect(stripeRect, tokens.IsSquare ? 0.0f : 1.5f, stripe);
        }
    }
}
