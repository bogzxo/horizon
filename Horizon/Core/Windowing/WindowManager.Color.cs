using Horizon.Graphics;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Core;

// Display color space, HDR/EDR headroom, and SDR white level coordination between the platform window and the Vulkan swapchain.
public partial class WindowManager
{
    internal const string HDR_VARIABLE = "HORIZON_HDR";

    private static readonly Lock displayColorLock = new();
    private static DisplayColorInfo displayColor = DisplayColorInfo.Sdr;
    private static bool preferHdr;
    private static WeakReference<WindowManager>? colorWindow;
    private int edrSwapchainGeneration;

    private void SyncMacEdrLayer()
    {
        if (!OperatingSystem.IsMacOS() || Graphics is not { } graphics || edrSwapchainGeneration == graphics.SwapchainGeneration)
            return;

        edrSwapchainGeneration = graphics.SwapchainGeneration;
        // SDL and MoltenVK may initialize the layer after the preference was posted. Set it on
        // the platform thread again once the first EDR swapchain or a replacement has presented.
        if (graphics.SwapchainColorSpace == SwapchainColorSpace.ExtendedSrgbLinear && PreferHdr)
            host.Window?.SetHdrContentEnabled(true);
    }

    /// <summary>
    /// Latest HDR/EDR state, luminance headroom, SDR white reference level, and color gamut reported by the display
    /// holding the active window. Safe to read from any thread.
    /// </summary>
    public static DisplayColorInfo DisplayColor
    {
        get
        {
            lock (displayColorLock)
                return displayColor;
        }
        private set
        {
            lock (displayColorLock)
                displayColor = value;
        }
    }

    /// <summary>
    /// Whether the engine requests an HDR/EDR swapchain and platform EDR content mode. Respects the
    /// <c>HORIZON_HDR</c> environment variable (<c>"off"</c> forces disabled; <c>"on"</c> forces enabled).
    /// Safe to get or set from any thread.
    /// </summary>
    public static bool PreferHdr
    {
        get => ResolveHdrEnabled(Volatile.Read(ref preferHdr), Environment.GetEnvironmentVariable(HDR_VARIABLE));
        set
        {
            Volatile.Write(ref preferHdr, value);
            ApplyHdrPreference();
        }
    }

    /// <summary>
    /// Raised when the active display's <see cref="DisplayColorInfo"/> changes (HDR toggled, SDR white slider moved,
    /// or window moved onto another display).
    /// </summary>
    public static event Action<DisplayColorInfo>? DisplayColorChanged;

    /// <summary>
    /// Resolves effective HDR enablement given a requested flag and an optional <c>HORIZON_HDR</c> override string.
    /// </summary>
    internal static bool ResolveHdrEnabled(bool requested, string? envValue)
    {
        if (string.IsNullOrWhiteSpace(envValue))
            return requested;

        return envValue.Trim().ToLowerInvariant() switch
        {
            "off" or "0" or "false" => false,
            "on" or "1" or "true" => true,
            _ => requested
        };
    }

    /// <summary>
    /// Applies the current <see cref="PreferHdr"/> setting to the active platform window (on the window thread) and
    /// active graphics swapchain.
    /// </summary>
    public static void ApplyHdrPreference()
    {
        bool enabled = PreferHdr;

        WindowManager? active = null;
        lock (displayColorLock)
            colorWindow?.TryGetTarget(out active);

        if (active is not null)
            active.ApplyHdrPreferenceInstance(enabled);
        else if (GraphicsDevice.IsAvailable)
            GraphicsDevice.Current.SetHdrSwapchain(enabled);
    }

    private void ApplyHdrPreferenceInstance(bool enabled)
    {
        if (host.Window is { } window)
            PostToWindow(() => window.SetHdrContentEnabled(enabled));

        if (Graphics is { } graphics)
            graphics.SetHdrSwapchain(enabled);
        else if (GraphicsDevice.IsAvailable)
            GraphicsDevice.Current.SetHdrSwapchain(enabled);
    }

    private void RegisterColorWindow()
    {
        lock (displayColorLock)
        {
            if (colorWindow is null || !colorWindow.TryGetTarget(out WindowManager? existing) || !ReferenceEquals(existing, this))
                colorWindow = new WeakReference<WindowManager>(this);
        }
    }

    /// <summary>Receives a display color update from the platform host and notifies subscribers if it changed.</summary>
    private void TakeDisplayColor(DisplayColorInfo info)
    {
        RegisterColorWindow();
        PublishDisplayColor(info);
    }

    /// <summary>Updates <see cref="DisplayColor"/> and safely invokes <see cref="DisplayColorChanged"/> on change.</summary>
    internal static void PublishDisplayColor(DisplayColorInfo info)
    {
        lock (displayColorLock)
        {
            if (displayColor == info)
                return;
            displayColor = info;
        }

        Action<DisplayColorInfo>? handlers = DisplayColorChanged;
        if (handlers is null)
            return;

        foreach (Delegate d in handlers.GetInvocationList())
        {
            try
            {
                ((Action<DisplayColorInfo>)d)(info);
            }
            catch (Exception ex)
            {
                Log.Warning($"[WindowManager] DisplayColorChanged subscriber threw: {ex.Message}");
            }
        }
    }
}
