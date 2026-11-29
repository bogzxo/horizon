namespace Horizon.Platform;

/// <summary>Color gamut reported by the active display or swapchain.</summary>
public enum DisplayColorGamut
{
    Srgb = 0,
    DisplayP3 = 1,
    Rec2020 = 2,
    ExtendedLinearSrgb = 3
}

/// <summary>
/// Snapshot of the current display's HDR/EDR state, luminance headroom, SDR white reference level, and color gamut.
/// </summary>
/// <param name="IsHdrActive">Whether the display is currently presenting in HDR/EDR mode.</param>
/// <param name="CurrentHeadroom">Current peak luminance divided by SDR white luminance (1.0 for SDR).</param>
/// <param name="MaxPotentialHeadroom">Maximum potential headroom reported by the display (>= CurrentHeadroom).</param>
/// <param name="SdrWhiteNits">SDR reference white level in nits (typically 80–480 nits on Windows, 100–203 on macOS).</param>
/// <param name="Gamut">Color gamut of the display.</param>
public readonly record struct DisplayColorInfo(
    bool IsHdrActive,
    float CurrentHeadroom,
    float MaxPotentialHeadroom,
    float SdrWhiteNits,
    DisplayColorGamut Gamut)
{
    /// <summary>Standard dynamic range fallback (sRGB, 80 nits reference white, 1.0 headroom).</summary>
    public static DisplayColorInfo Sdr => new(false, 1.0f, 1.0f, 80.0f, DisplayColorGamut.Srgb);

    /// <summary>Effective linear headroom available above SDR white (always 1.0 when HDR is inactive).</summary>
    public float EffectiveHeadroom => IsHdrActive && float.IsFinite(CurrentHeadroom)
        ? MathF.Max(1.0f, CurrentHeadroom)
        : 1.0f;
}
