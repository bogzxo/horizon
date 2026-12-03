using System.Numerics;

using Horizon.Core;
using Horizon.Platform;

namespace Horizon.UI.Drawing;

/// <summary>
/// Helpers for restrained optical HDR micro-emissives on HDR/EDR displays while keeping regular UI fills, glass
/// interiors, and body text strictly within SDR <c>[0..1]</c>.
/// </summary>
public static class UIHdr
{
    /// <summary>
    /// Current effective HDR headroom available to UI optical accents, or <c>1.0</c> when HDR is off,
    /// the display is SDR, or the host is conserving energy (<see cref="PlatformPower.SavesEnergy"/>).
    /// </summary>
    public static float EffectiveHeadroom
    {
        get
        {
            if (!WindowManager.PreferHdr || PlatformPower.SavesEnergy)
                return 1.0f;

            float headroom = WindowManager.DisplayColor.EffectiveHeadroom;
            return headroom > 1.01f ? headroom : 1.0f;
        }
    }

    /// <summary>
    /// Computes an emissive multiplier scaled smoothly by display headroom into <c>[1.0 .. min(maxBoost, headroom)]</c>,
    /// returning <c>1.0</c> whenever HDR accents are inactive.
    /// </summary>
    public static float EmissiveBoost(float minBoost, float maxBoost)
    {
        float headroom = EffectiveHeadroom;
        if (headroom <= 1.01f)
            return 1.0f;

        float t = Math.Clamp((headroom - 1.0f) / 2.0f, 0.0f, 1.0f);
        float target = minBoost + (maxBoost - minBoost) * t;
        return MathF.Min(headroom, MathF.Max(1.0f, target));
    }

    /// <summary>Scales RGB of <paramref name="color"/> by <paramref name="boost"/> while keeping alpha unchanged.</summary>
    public static Vector4 BoostRgb(Vector4 color, float boost) =>
        boost <= 1.001f ? color : new Vector4(color.X * boost, color.Y * boost, color.Z * boost, color.W);
}
