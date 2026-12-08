using System.Numerics;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>What a <see cref="Badge"/> says by its colour, from the skin's palette.</summary>
public enum UIBadgeTone
{
    /// <summary>The text's own colour, quiet, a count that's only a count.</summary>
    Neutral,

    /// <summary>The accent, something for whoever's looking (unread, new).</summary>
    Accent,

    /// <summary>Blue, something going on.</summary>
    Info,

    /// <summary>The palette's green, done and well.</summary>
    Success,

    /// <summary>The palette's amber, wants a look.</summary>
    Warning,

    /// <summary>The palette's red, failed or wrong.</summary>
    Danger
}

/// <summary>
/// A small pill that says a state or a count beside something, a tint of its tone behind words in the tone, with an
/// icon or a dot in front (the dot can beat, for something going on now). As wide as what it says, as tall as a small
/// line of text. Colour is never all it says: the words are always there.
/// <code>
/// let state = compositor.badge({ text: "Working 24s", tone: "info", dot: true, pulse: true });
/// </code>
/// </summary>
public class Badge : UIComponent
{
    // How far in the words are from the round ends, the gap after the dot or icon, and how much of a line tall it is
    private const float PAD = 7.0f, INNER_GAP = 5.0f, TALL = 1.45f;

    // How strong the tint behind is and the rim round it, and how long a beat of the dot takes
    private const float FILL = 0.16f, RIM = 0.32f, BEAT = 2.0f;

    /// <summary>What it says, plain text.</summary>
    public string Text { get; set; } = string.Empty;

    /// <summary>An icon in front of the words, a name of <see cref="UISymbols"/>, empty for none.</summary>
    public string Icon { get; set; } = string.Empty;

    /// <summary>What its colour says.</summary>
    public UIBadgeTone Tone { get; set; }

    /// <summary>A colour of its own over the tone's, null for the tone's (an agent system's own colour).</summary>
    public Vector4? Colour { get; set; }

    /// <summary>A dot in front of the words (after the icon if it has one).</summary>
    public bool Dot { get; set; }

    /// <summary>Whether the dot beats, for something going on now. Still in a UI told not to move.</summary>
    public bool Pulse { get; set; }

    /// <summary>How big its words are, 0 for a little under the skin's.</summary>
    public float TextScale { get; set; }

    // How far into a beat the dot is, and the time gone by since it last stepped
    private float beat, beatWaiting;

    private float ScaleIn(UISkin skin) => TextScale > 0.0f ? TextScale : skin.TextScale * 0.85f;

    /// <summary>The colour it's drawn in, its own or its tone's in a skin.</summary>
    public Vector4 ColourIn(UISkin skin) => Colour ?? Tone switch
    {
        UIBadgeTone.Accent => skin.Palette.Accent,
        UIBadgeTone.Info => skin.Palette.Info,
        UIBadgeTone.Success => skin.Palette.Success,
        UIBadgeTone.Warning => skin.Palette.Warning,
        UIBadgeTone.Danger => skin.Palette.Error,
        _ => skin.TextColor
    };

    protected override Vector2 Measure(UISkin skin)
    {
        float scale = ScaleIn(skin);
        float line = skin.Font.LineHeight * scale, height = MathF.Round(line * TALL);
        float width = PAD * 2.0f + (Text.Length > 0 ? skin.Font.Measure(Text, scale, markup: false).X : 0.0f);
        if (Icon.Length > 0)
            width += line + (Text.Length > 0 ? INNER_GAP : 0.0f);
        if (Dot)
            width += line * 0.45f + (Text.Length > 0 || Icon.Length > 0 ? INNER_GAP : 0.0f);
        return new Vector2(MathF.Ceiling(MathF.Max(width, height)), height);
    }

    protected override void Update(float dt)
    {
        // A step at a time, twelve a second, and held where it is while nobody sees the window (UIDecorative). It asked for
        // frames every update, which had every running agent's card keep the whole UI drawn at the screen's rate
        if (Dot && Pulse && MotionTime(BEAT) > 0.0f)
        {
            if (Drawing.UIDecorative.Runs)
            {
                float moved = Drawing.UIDecorative.Take(ref beatWaiting, dt);
                if (moved > 0.0f)
                    beat = (beat + moved / MotionTime(BEAT)) % 1.0f;
            }
        }
        else
        {
            beat = 0.0f;
            beatWaiting = 0.0f;
        }

        base.Update(dt);
    }

    /// <summary>Returns a foreground ink colour for <paramref name="tone"/> guaranteed to achieve at least 4.5:1 WCAG contrast on its tinted chip.</summary>
    public static Vector4 ReadableInk(UISkin skin, Vector4 tone)
    {
        Vector4 bg = Vector4.Lerp(skin.Palette.Panel, tone, FILL);
        if (UIPalette.Contrast(tone, bg) >= 4.5f)
            return tone;

        Vector4 target = skin.TextColor with { W = tone.W };
        for (int step = 1; step <= 10; step++)
        {
            Vector4 candidate = Vector4.Lerp(tone, target, step * 0.1f);
            if (UIPalette.Contrast(candidate, bg) >= 4.5f)
                return candidate;
        }

        return target;
    }

    /// <summary>Returns a contrast-checked foreground colour for <paramref name="tone"/> on the given <paramref name="skin"/>.</summary>
    public static Vector4 ReadableTone(UISkin skin, UIBadgeTone tone) => ReadableInk(skin, tone switch
    {
        UIBadgeTone.Accent => skin.Palette.Accent,
        UIBadgeTone.Info => skin.Palette.Info,
        UIBadgeTone.Success => skin.Palette.Success,
        UIBadgeTone.Warning => skin.Palette.Warning,
        UIBadgeTone.Danger => skin.Palette.Error,
        _ => skin.TextColor
    });

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        Vector4 colour = ColourIn(skin);
        bool enabled = EnabledInHierarchy;
        Vector4 ink = enabled && Colour is null ? ReadableInk(skin, colour) : colour;
        if (!enabled)
        {
            colour *= skin.DisabledTint;
            ink *= skin.DisabledTint;
        }
        float scale = ScaleIn(skin), line = skin.Font.LineHeight * scale;
        UIRect bounds = Bounds;
        float round = bounds.Height * 0.5f;

        list.RoundRect(bounds, round, colour with { W = colour.W * FILL });
        list.RoundOutline(bounds, round, 1.0f, colour with { W = colour.W * RIM });

        float x = bounds.Min.X + PAD, middle = bounds.Center.Y;
        if (Icon.Length > 0)
        {
            list.Symbol(Icon, new UIRect(new Vector2(x, middle - line * 0.5f), new Vector2(x + line, middle + line * 0.5f)), ink);
            x += line + INNER_GAP;
        }

        if (Dot)
        {
            // A beat is the dot swelling a little and its glow going out from it, then still till the next
            float r = line * 0.225f;
            var at = new Vector2(x + r, middle);
            if (Pulse)
            {
                float glow = r * (1.0f + beat * 1.6f);
                list.RoundRect(new UIRect(at - new Vector2(glow), at + new Vector2(glow)), glow, colour with { W = colour.W * 0.45f * (1.0f - beat) });
            }

            list.RoundRect(new UIRect(at - new Vector2(r), at + new Vector2(r)), r, ink);
            x += r * 2.0f + INNER_GAP;
        }

        if (Text.Length > 0)
            list.Text(Text, new UIRect(new Vector2(x, bounds.Min.Y), new Vector2(bounds.Max.X - PAD + 1.0f, bounds.Max.Y)), Origin.Left, scale, ink, markup: false);
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("text", () => Text, value => Text = value);
        Expose("icon", () => Icon, value => Icon = value);
        Expose("tone", () => Tone.ToString().ToLowerInvariant(), value => Tone = Enum.TryParse(value, true, out UIBadgeTone tone) ? tone : UIBadgeTone.Neutral);
        Expose("dot", () => Dot, value => Dot = value);
        Expose("pulse", () => Pulse, value => Pulse = value);
        Expose("text_scale", () => TextScale, value => TextScale = value);
    }
}
