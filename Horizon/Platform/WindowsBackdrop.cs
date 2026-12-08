using System.Numerics;

using Horizon.Engine;
using Horizon.Graphics;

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
        Inactive, WaitingForSurface, SurfaceUnsupported, WaitingForFrame, FrameUnavailable, Active, Thermal
    }

    private enum Surface { Pending, Unsupported, Ready }

    private static readonly string? Setting = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP");
    private static readonly bool MockReduceTransparency = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP_TRANSPARENCY") == "off";
    private static readonly bool MockInactive = Environment.GetEnvironmentVariable("HORIZON_WIN_BACKDROP_FOCUS") == "inactive";
    private static readonly bool SupportedSystem = OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621);
    private static readonly Kind Override = Parse(Setting);
    private static volatile Surface surface;
    private sealed record ApplicationRequest(Kind Material, Status Pause);

    private static volatile ApplicationRequest application = new(Kind.None, Status.Off);
    private static volatile bool windowActive = !MockInactive, frameFailed;
    private static volatile Kind frameMaterial = Kind.None;
    private static volatile bool preferSdr;
    private static int requestedSurface;

    static WindowsBackdrop()
    {
        if (!SupportedSystem)
            return;
        PlatformPower.Changed += PolicyChanged;
        PlatformAppearance.Changed += PolicyChanged;
    }

    /// <summary>The requested material for this process.</summary>
    public static Kind Requested => ResolveRequest(Setting == "off", Override, application.Material);

    /// <summary>Whether this process was started as a backdrop measurement, including an explicit opaque control.</summary>
    public static bool ProbeEnabled => SupportedSystem && (Override != Kind.None || Setting == "off");

    /// <summary>Requests a window material from the application. An explicit environment override takes precedence.</summary>
    public static void Request(Kind kind) => Request(kind, Status.Off);

    /// <summary>Requests a material and supplies any effective application policy that pauses it.</summary>
    public static void Request(Kind kind, Status pause)
    {
        ApplicationRequest previous = application;
        if (previous.Material == kind && previous.Pause == pause)
            return;
        application = new(kind, pause);
        RetryFailedFrame();
        PolicyChanged();
    }

    private static Vector4? acrylicTint;
    private static volatile bool cleanAcrylic;

    /// <summary>Use the Windows blur accent without Acrylic's luminosity and grain layers.</summary>
    public static bool CleanAcrylic
    {
        get => cleanAcrylic;
        set
        {
            if (cleanAcrylic == value)
                return;

            cleanAcrylic = value;
            LookChanged();
        }
    }

    /// <summary>
    /// The tint of the system's own layer of Acrylic, straight sRGB with its opacity, the application's from its look
    /// (its window's tone). Null for the system's light or dark grey by the frame's dark flag. Changed, the material is
    /// applied again with it.
    /// </summary>
    public static Vector4? AcrylicTint
    {
        get => acrylicTint;
        set
        {
            if (acrylicTint == value)
                return;
            acrylicTint = value;
            // Read on the window's thread, as one word
            Interlocked.Exchange(ref tintGradient, value is null ? -1L : AcrylicGradient(value, dark: false));
            LookChanged();
        }
    }

    private static long tintGradient = -1L;

    /// <summary>The accent policy's gradient colour now, ABGR, the application's tint or the frame's default. From any thread.</summary>
    public static uint GradientNow(bool dark)
    {
        long tint = Interlocked.Read(ref tintGradient);
        return tint >= 0 ? (uint)tint : AcrylicGradient(null, dark);
    }

    /// <summary>The accent policy's gradient colour, ABGR, for a tint or the default of the frame's dark flag.</summary>
    public static uint AcrylicGradient(Vector4? tint, bool dark)
    {
        if (tint is not { } colour)
            return dark ? 0x3B212120u : 0x48FCF7F2u;

        static uint Channel(float value) => (uint)MathF.Round(float.IsFinite(value) ? Math.Clamp(value, 0.0f, 1.0f) * 255.0f : 0.0f);
        return Channel(colour.X) | (Channel(colour.Y) << 8) | (Channel(colour.Z) << 16) | (Channel(colour.W) << 24);
    }

    /// <summary>
    /// Says the look changed (a theme, light or dark), which applies the material again with its new tint, and tries a
    /// material DWM refused once more.
    /// </summary>
    public static void LookChanged()
    {
        RetryFailedFrame();
        PolicyChanged();
    }

    /// <summary>Whether the Windows window has focus, taking the diagnostic focus override into account.</summary>
    public static bool WindowFocused => windowActive;

    /// <summary>Called by the platform when the window gains or loses focus.</summary>
    public static void SetWindowFocus(bool focused)
    {
        bool active = focused && !MockInactive;
        if (windowActive == active)
            return;
        windowActive = active;
        PolicyChanged();
    }

    private static volatile bool focusFromApplication;

    /// <summary>
    /// Whether the application says when an unfocused window's Acrylic goes off, by requesting it with
    /// <see cref="Status.Inactive"/> as the pause, rather than the platform switching it the moment focus goes. An
    /// application that fades its own surface to opaque first keeps the material live until the fade has finished.
    /// </summary>
    public static bool FocusFromApplication
    {
        get => focusFromApplication;
        set
        {
            if (focusFromApplication == value)
                return;
            focusFromApplication = value;
            PolicyChanged();
        }
    }

    /// <summary>Raised when focus, the request, the policy or the presentation surface changes. May fire on any thread.</summary>
    public static event Action? Changed;

    /// <summary>The opaque sRGB tint matching Windows Acrylic's light or dark base colour.</summary>
    public static Vector4 InactiveTint(bool dark) =>
        dark ? new(32 / 255f, 33 / 255f, 33 / 255f, 1) : new(242 / 255f, 247 / 255f, 252 / 255f, 1);

    /// <summary>Prefers a compatible SDR presentation surface when a Windows backdrop can be used.</summary>
    public static bool PreferSdr
    {
        get => preferSdr;
        set
        {
            if (preferSdr == value)
                return;
            preferSdr = value;
            PolicyChanged();
        }
    }

    // When support or focus changes, the renderer only needs a new swapchain if its configuration changes.
    private static void PolicyChanged()
    {
        int next = !WantsAlpha ? 0 : PreferSdr ? 2 : 1;
        if (Interlocked.Exchange(ref requestedSurface, next) != next && GraphicsDevice.IsAvailable)
        {
            GraphicsDevice.Current.RequestSwapchainRecreate();
            GameEngine.Instance?.WindowManager.Wake();
        }
        Changed?.Invoke();
    }

    private static Status Policy
    {
        get
        {
            ApplicationRequest current = application;
            Kind requested = ResolveRequest(Setting == "off", Override, current.Material);
            if (requested != Kind.None && current.Pause != Status.Off)
                return current.Pause;
            return requested == Kind.None || !SupportedSystem
                ? ResolvePolicy(requested, Setting == "off" && current.Material != Kind.None, SupportedSystem, false, false, false, true)
                : ResolvePolicy(requested, false, true, PlatformAppearance.ReduceTransparency || MockReduceTransparency,
                    PlatformAppearance.IncreaseContrast, PlatformPower.IsLowPowerMode, windowActive || focusFromApplication);
        }
    }

    /// <summary>Whether the next swapchain should request premultiplied composition.</summary>
    public static bool WantsAlpha => !frameFailed && ResolveWantsAlpha(Requested, Policy, surface == Surface.Ready);

    // Keep a working Acrylic surface for the next activation while drawing the inactive window solid.
    internal static bool ResolveWantsAlpha(Kind requested, Status policy, bool surfaceReady) =>
        policy == Status.WaitingForSurface || requested == Kind.Acrylic && policy == Status.Inactive && surfaceReady;

    /// <summary>Whether the current swapchain and system preferences allow the material.</summary>
    public static bool Desired => !frameFailed && surface == Surface.Ready && Policy == Status.WaitingForSurface;

    /// <summary>Whether the active client can draw translucent pixels over the system material.</summary>
    public static bool Active => Desired && frameMaterial == Requested;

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
                Surface.Ready => frameMaterial == Requested ? Status.Active : Status.WaitingForFrame,
                Surface.Unsupported => Status.SurfaceUnsupported,
                _ => Status.WaitingForSurface
            };
        }
    }

    /// <summary>Called on the window thread when DWM has applied or removed the material.</summary>
    public static void SetFrameReady(Kind applied)
    {
        if (frameMaterial == applied)
            return;
        frameMaterial = applied;
        Changed?.Invoke();
    }

    /// <summary>Marks a failed DWM setup so the next swapchain uses normal opaque composition.</summary>
    public static void SetFrameFailed()
    {
        frameMaterial = Kind.None;
        frameFailed = true;
        frameFailures++;
        PolicyChanged();
    }

    // How many times DWM has refused the material, it's tried again on the next change of request until it has this often
    private static volatile int frameFailures;
    private const int MOST_FRAME_FAILURES = 3;

    /// <summary>Whether DWM refused the material and it isn't to be tried again until the request changes.</summary>
    public static bool FrameFailed => frameFailed;

    /// <summary>
    /// A refused material tried once more, on a change of what's asked for (a theme, a material, the window's focus). One
    /// refusal took the material away for the rest of the session: a few changes of theme in quick succession and Acrylic
    /// was gone until Hex started again. Not past <see cref="MOST_FRAME_FAILURES"/> refusals, a system that never takes it
    /// isn't asked forever.
    /// </summary>
    private static void RetryFailedFrame()
    {
        if (frameFailed && frameFailures < MOST_FRAME_FAILURES)
            frameFailed = false;
    }

    internal static void SetSurfaceReady(bool enabled, bool requested = true)
    {
        surface = !requested ? Surface.Pending : enabled ? Surface.Ready : Surface.Unsupported;
        Changed?.Invoke();
    }

    internal static Kind Parse(string? name) => name switch
    {
        "mica" => Kind.Mica,
        "acrylic" => Kind.Acrylic,
        "mica_alt" => Kind.MicaAlt,
        _ => Kind.None
    };

    internal static Kind ResolveRequest(bool forceOff, Kind forced, Kind selected) =>
        forceOff ? Kind.None : forced != Kind.None ? forced : selected;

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
}
