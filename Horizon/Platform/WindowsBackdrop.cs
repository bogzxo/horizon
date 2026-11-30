using System.Runtime.InteropServices;

namespace Horizon.Platform;

/// <summary>Negotiates the Windows compositor backdrop with the current look, presentation surface and window.</summary>
public static class WindowsBackdrop
{
    /// <summary>Values used by DWMWA_SYSTEMBACKDROP_TYPE.</summary>
    public enum Kind : uint { None = 1, Mica = 2, Acrylic = 3, MicaAlt = 4 }

    /// <summary>The current state of a requested material, including the reasons to draw a solid surface.</summary>
    public enum Status
    {
        Off, OverriddenOff, UnsupportedSystem, TransparencyDisabled, HighContrast, EnergySaver,
        Inactive, WaitingForSurface, SurfaceUnsupported, WaitingForFrame, FrameUnavailable, Active
    }

    private enum Surface { Pending, Unsupported, Ready }

    private static readonly string? Setting = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP");
    private static readonly bool MockReduceTransparency = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP_TRANSPARENCY") == "off";
    private static readonly bool MockInactive = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP_FOCUS") == "inactive";
    private static readonly bool SupportedSystem = OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621);
    private static readonly Kind Override = Parse(Setting);
    private static volatile Surface surface;
    private static volatile bool acrylicLook, windowActive = true, frameReady, frameFailed;
    private static readonly bool retainInactiveSurface = Environment.GetEnvironmentVariable("HORIZON_ACRYLIC_TRIAL") == "focus";
    private static volatile bool systemSavesEnergy;
    private static long nextPowerSample;

    /// <summary>The requested material for this process.</summary>
    public static Kind Requested => ResolveRequest(Setting == "off", Override, acrylicLook);

    /// <summary>Whether this process was started as a backdrop measurement, including an explicit opaque control.</summary>
    public static bool ProbeEnabled => SupportedSystem && (Override != Kind.None || Setting == "off");

    /// <summary>Updates material selection and activation on the window thread.</summary>
    public static void SetAcrylicLook(bool selected, bool active)
    {
        acrylicLook = selected;
        windowActive = active && !MockInactive;

        // Read startup state too, before a Windows power provider has delivered its first notification.
        if (!SupportedSystem || Requested == Kind.None)
            return;

        long now = Environment.TickCount64;
        if (now >= nextPowerSample)
        {
            nextPowerSample = now + 1_000;
            if (GetSystemPowerStatus(out SystemPowerStatus power) != 0)
                systemSavesEnergy = power.EnergySaver == 1;
        }
    }

    private static Status Policy
    {
        get
        {
            Kind requested = Requested;
            return requested == Kind.None || !SupportedSystem
                ? ResolvePolicy(requested, Setting == "off" && acrylicLook, SupportedSystem, false, false, false, true)
                : ResolvePolicy(requested, false, true, PlatformAppearance.ReduceTransparency || MockReduceTransparency,
                    PlatformAppearance.IncreaseContrast, PlatformPower.IsLowPowerMode || systemSavesEnergy, windowActive);
        }
    }

    /// <summary>Whether the next swapchain should request premultiplied composition.</summary>
    public static bool WantsAlpha
    {
        get
        {
            if (Requested == Kind.None || frameFailed)
                return false;
            Status policy = Policy;
            return policy == Status.WaitingForSurface ||
                retainInactiveSurface && Requested == Kind.Acrylic && policy == Status.Inactive && surface == Surface.Ready;
        }
    }

    /// <summary>Whether the current swapchain and system preferences allow the material.</summary>
    public static bool Desired => !frameFailed && surface == Surface.Ready && Policy == Status.WaitingForSurface;

    /// <summary>Whether the active client can draw translucent pixels over the system material.</summary>
    public static bool Active => Desired && frameReady;

    /// <summary>The current activation or fallback reason.</summary>
    public static Status State
    {
        get
        {
            Status policy = Policy;
            if (policy != Status.WaitingForSurface)
                return policy;
            if (frameFailed)
                return Status.FrameUnavailable;
            return surface switch
            {
                Surface.Ready => frameReady ? Status.Active : Status.WaitingForFrame,
                Surface.Unsupported => Status.SurfaceUnsupported,
                _ => Status.WaitingForSurface
            };
        }
    }

    /// <summary>Called on the window thread when DWM has applied or removed the material.</summary>
    public static void SetFrameReady(bool ready) => frameReady = ready;

    /// <summary>Marks a failed DWM setup so the next swapchain uses normal opaque composition.</summary>
    public static void SetFrameFailed()
    {
        frameReady = false;
        frameFailed = true;
    }

    internal static void SetSurfaceReady(bool enabled, bool requested = true) =>
        surface = !requested ? Surface.Pending : enabled ? Surface.Ready : Surface.Unsupported;

    internal static Kind Parse(string? name) => name switch
    {
        "mica" => Kind.Mica,
        "acrylic" => Kind.Acrylic,
        "mica_alt" => Kind.MicaAlt,
        _ => Kind.None
    };

    internal static Kind ResolveRequest(bool forceOff, Kind forced, bool selected) =>
        forceOff ? Kind.None : forced != Kind.None ? forced : selected ? Kind.Acrylic : Kind.None;

    internal static Status ResolvePolicy(Kind requested, bool forceOff, bool supported,
        bool reduceTransparency, bool highContrast, bool savesEnergy, bool active)
    {
        if (forceOff)
            return Status.OverriddenOff;
        if (requested == Kind.None)
            return Status.Off;
        if (!supported)
            return Status.UnsupportedSystem;
        if (highContrast)
            return Status.HighContrast;
        if (reduceTransparency)
            return Status.TransparencyDisabled;
        if (savesEnergy)
            return Status.EnergySaver;
        return requested == Kind.Acrylic && !active ? Status.Inactive : Status.WaitingForSurface;
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly record struct SystemPowerStatus(byte Ac, byte Battery, byte Percent, byte EnergySaver,
        uint BatteryLifeSeconds, uint FullBatteryLifeSeconds);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern int GetSystemPowerStatus(out SystemPowerStatus status);
}
