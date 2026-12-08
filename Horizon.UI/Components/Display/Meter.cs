using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// How full something is, as a thin line with round ends and either a single filled share (<see cref="Value"/>) or
/// multiple coloured segments (<see cref="Segments"/>). What a <see cref="ProgressBar"/> is when it has no frame, no
/// art, and nothing written on it, for inline metrics, GPU scopes, and stacked share breakdowns.
/// </summary>
public class Meter : UIComponent
{
    private static readonly Vector2 DefaultSize = new(50.0f, 4.0f);

    /// <summary>How full it is, from 0 for empty to 1 for full. Ignored when <see cref="Segments"/> has entries.</summary>
    public float Value { get; set; }

    /// <summary>Optional multi-segment breakdown (share in 0..1, colour) painted left-to-right with 1pt gaps.</summary>
    public IReadOnlyList<(double Share, Vector4 Color)>? Segments { get; set; }

    /// <summary>The colour of what is filled in, or null for the skin's accent.</summary>
    public Vector4? Color { get; set; }

    /// <summary>The colour of the line it is filled in on, or null for the skin's text colour, nearly see-through.</summary>
    public Vector4? TrackColor { get; set; }

    protected override Vector2 Measure(UISkin skin) => Size.X > 0.0f || Size.Y > 0.0f ? Size : DefaultSize;

    protected override void Paint(UIDrawList list)
    {
        UISkin skin = list.Skin;
        UIRect track = Bounds;
        bool segmented = Segments is { Count: > 0 };
        float round = skin.Tokens.IsSquare
            ? 0.0f
            : segmented ? MathF.Min(3.0f, track.Height * 0.5f) : track.Height * 0.5f;

        list.BeginPart(0);
        list.RoundRect(track, round, TrackColor ?? skin.TextColor with { W = 0.09f });

        list.BeginPart(1);
        if (segmented)
        {
            float at = track.Min.X;
            for (int i = 0; i < Segments!.Count; i++)
            {
                var (share, segColor) = Segments[i];
                float wide = (float)(track.Width * Math.Clamp(share, 0.0, 1.0));
                if (wide < 1.0f)
                    continue;
                float drawn = MathF.Max(1.0f, wide - 1.0f);
                list.RoundRect(
                    new UIRect(new Vector2(at, track.Min.Y), new Vector2(MathF.Min(track.Max.X, at + drawn), track.Max.Y)),
                    round,
                    segColor);
                at += wide;
            }
        }
        else
        {
            float filled = MathF.Round(track.Width * Math.Clamp(Value, 0.0f, 1.0f));
            if (filled >= track.Height || (filled > 0.0f && filled >= 1.0f))
                list.RoundRect(new UIRect(track.Min, new Vector2(MathF.Min(track.Max.X, track.Min.X + MathF.Max(filled, track.Height)), track.Max.Y)), round, Color ?? skin.AccentColor);
        }

        list.EndParts();
    }

    protected override void DefineScript()
    {
        base.DefineScript();

        Expose("value", () => Value, value => Value = value);
        Expose("color", () => Color ?? Vector4.Zero, value => Color = value);
        Expose("track_color", () => TrackColor ?? Vector4.Zero, value => TrackColor = value);
    }
}
