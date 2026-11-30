namespace Horizon.Platform;

/// <summary>Negotiates the experimental Windows compositor backdrop with the presentation surface and window.</summary>
public static class WindowsBackdrop
{
    /// <summary>Values used by DWMWA_SYSTEMBACKDROP_TYPE.</summary>
    public enum Kind : uint { None = 1, Mica = 2, Acrylic = 3, MicaAlt = 4 }

    private static readonly string? Setting = OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621)
        ? Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP")
        : null;
    private static volatile bool surfaceReady, frameReady;

    /// <summary>The requested material for this process.</summary>
    public static Kind Requested { get; } = Parse(Setting);

    /// <summary>Whether this process was started as a backdrop measurement, including an explicit opaque control.</summary>
    public static bool ProbeEnabled => Requested != Kind.None || Setting == "off";

    /// <summary>Whether the current swapchain and system preferences allow the material.</summary>
    public static bool Desired => Requested != Kind.None && surfaceReady &&
        IsAllowed(PlatformAppearance.ReduceTransparency, PlatformAppearance.IncreaseContrast, PlatformPower.IsLowPowerMode);

    /// <summary>Whether the active client can draw translucent pixels over the system material.</summary>
    public static bool Active => Desired && frameReady;

    /// <summary>Called on the window thread when DWM has applied or removed the material.</summary>
    public static void SetFrameReady(bool ready) => frameReady = ready;

    internal static void SetSurfaceReady(bool ready) => surfaceReady = ready;

    internal static Kind Parse(string? name) => name switch
    {
        "mica" => Kind.Mica,
        "acrylic" => Kind.Acrylic,
        "mica_alt" => Kind.MicaAlt,
        _ => Kind.None
    };

    internal static bool IsAllowed(bool reduceTransparency, bool highContrast, bool savesEnergy) =>
        !reduceTransparency && !highContrast && !savesEnergy;
}
