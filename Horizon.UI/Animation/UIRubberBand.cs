namespace Horizon.UI;

/// <summary>
/// AppKit / UIKit hyperbolic rubber-band resistance helpers for elastic overscroll and direct-manipulation bounds.
/// </summary>
public static class UIRubberBand
{
    /// <summary>Default AppKit and UIKit rubber-band resistance coefficient.</summary>
    public const float DEFAULT_COEFF = 0.55f;

    /// <summary>
    /// Maps a raw overscroll pull <paramref name="offset"/> past the end of a view <paramref name="extent"/> units long
    /// to its asymptotically bounded visual displacement: <c>sign(x) * (1 - 1 / (|x| * coeff / extent + 1)) * extent</c>.
    /// </summary>
    public static float Clamp(float offset, float extent, float coeff = DEFAULT_COEFF)
    {
        if (offset == 0.0f || !float.IsFinite(offset))
            return 0.0f;

        float d = MathF.Max(1.0f, extent);
        float c = MathF.Max(0.001f, coeff);
        return MathF.Sign(offset) * (1.0f - 1.0f / (MathF.Abs(offset) * c / d + 1.0f)) * d;
    }

    /// <summary>
    /// Inverse of <see cref="Clamp"/>: recovers the raw pull corresponding to a visual <paramref name="stretch"/>
    /// so fingers catching an elastic rebound continue smoothly without jumping.
    /// </summary>
    public static float Unclamp(float stretch, float extent, float coeff = DEFAULT_COEFF)
    {
        if (stretch == 0.0f || !float.IsFinite(stretch))
            return 0.0f;

        float d = MathF.Max(1.0f, extent);
        float c = MathF.Max(0.001f, coeff);
        float part = MathF.Min(MathF.Abs(stretch) / d, 0.99f);
        return MathF.Sign(stretch) * d / c * (1.0f / (1.0f - part) - 1.0f);
    }
}
