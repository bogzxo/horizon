using System.Diagnostics;
using System.Numerics;

using Silk.NET.SDL;

using Horizon.Core;

namespace Horizon.Platform.Desktop;

// A Mac's window chrome under the UI's title bar (see MacWindowChrome): the real traffic lights, native drag, tiling, full
// screen and zoom, with the UI's bar drawn across the top of a full-size-content window and leaving room for the lights.
// HORIZON_MAC_CHROME=off keeps the frameless window it was, for finding out which of the two something is down to.
public sealed partial class DesktopWindow
{
    private MacWindowChrome? chrome;
    private nint macWindowHandle;
    private int macChromeMaintainPasses;
    private MacDisplayTiming? macTiming;
    private bool macEdrEnabled;
    private long nextMacHeadroomCheck;

    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    internal void InstallMacTiming() => macTiming = new MacDisplayTiming(this);

    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    internal void DisposeMacTiming()
    {
        Interlocked.Exchange(ref macTiming, null)?.Dispose();
    }

    internal void ReportMacTiming(DisplayTimingInfo timing) => Events.DisplayTimingChanged(timing);
    internal void ReportMacOcclusion(bool occluded) => Events.OcclusionChanged(occluded);

    partial void MacTimingTimingInfo(ref DisplayTimingInfo result, ref bool handled)
    {
        if (OperatingSystem.IsMacOS() && Volatile.Read(ref macTiming) is { } timing)
        {
            handled = true;
            result = timing.Current;
        }
    }

    partial void MacTimingHasVsyncSignal(ref bool result, ref bool handled)
    {
        if (OperatingSystem.IsMacOS())
        {
            handled = true;
            result = Volatile.Read(ref macTiming)?.Link is { IsNativeLinkActive: true };
        }
    }

    partial void MacTimingWaitForVsync(int timeoutMs, ref long targetTicks, ref bool result, ref bool handled)
    {
        if (OperatingSystem.IsMacOS() && Volatile.Read(ref macTiming)?.Link is { } link)
        {
            handled = true;
            result = link.Wait(timeoutMs, out targetTicks);
        }
    }

    partial void MacTimingSetPreferredFrameRate(double framesPerSecond, ref bool handled)
    {
        if (OperatingSystem.IsMacOS())
        {
            handled = true;
            Volatile.Read(ref macTiming)?.Link?.SetPreferredRate(framesPerSecond);
        }
    }

    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    internal void RefreshMacEdrHeadroom()
    {
        nint handle = macWindowHandle;
        if (handle == 0)
            return;

        if (chrome is { } own)
        {
            own.RefreshEdrInfo();
            return;
        }

        MacWindowChrome.GetScreenEdrHeadroom(handle, out float cur, out float max, out bool hdr);
        ApplyColorInfo(ComputeMacColorInfo(hdr, cur, max, hdr ? 200.0f : 100.0f));
    }

    internal void MarkMacChromeDirty(int passes = 8)
    {
        if (passes > macChromeMaintainPasses)
            macChromeMaintainPasses = passes;
    }

    // SDL's button release
    private const uint SDL_MOUSEBUTTONUP = 0x402;

    private static bool MacChromeWanted =>
        OperatingSystem.IsMacOS() && UsesSdl && !string.Equals(Environment.GetEnvironmentVariable("HORIZON_MAC_CHROME"), "off", StringComparison.OrdinalIgnoreCase);

    /// <summary>Whether the system draws the traffic lights over the UI's title bar, and zooms and drags the window. From any thread.</summary>
    public bool NativeChrome => OperatingSystem.IsMacOS() && chrome is { Titled: true };

    /// <summary>Maximum refresh rate of the macOS display holding this window (120 on ProMotion Macs, 60 on standard displays, 0 if unavailable). From any thread.</summary>
    public int MacScreenMaxFps => OperatingSystem.IsMacOS() && chrome is { } own ? own.ScreenMaxFramesPerSecond() : 0;

    /// <summary>
    /// Reads the cached macOS Extended Dynamic Range (EDR) capability of the screen holding this window.
    /// Safe to call from any thread; returns SDR defaults (<c>hdr=false</c>, headroom <c>1.0</c>) on non-macOS hosts.
    /// </summary>
    public void GetMacScreenEdrInfo(out bool hdr, out float currentHeadroom, out float maxHeadroom, out float sdrWhiteNits)
    {
        if (OperatingSystem.IsMacOS() && chrome is { } own)
        {
            own.GetMacScreenEdrInfo(out hdr, out currentHeadroom, out maxHeadroom, out sdrWhiteNits);
            return;
        }

        hdr = false;
        currentHeadroom = 1.0f;
        maxHeadroom = 1.0f;
        sdrWhiteNits = 100.0f;
    }

    /// <summary>
    /// Pure helper converting macOS <c>NSScreen</c> EDR readings into a <see cref="DisplayColorInfo"/>.
    /// </summary>
    internal static DisplayColorInfo ComputeMacColorInfo(bool hdr, float currentHeadroom, float maxHeadroom, float sdrWhiteNits = 100.0f)
    {
        float sdrWhite = float.IsFinite(sdrWhiteNits) && sdrWhiteNits > 0.0f ? sdrWhiteNits : 100.0f;
        if (!hdr)
            return new DisplayColorInfo(false, 1.0f, 1.0f, sdrWhite, DisplayColorGamut.Srgb);

        float cur = float.IsFinite(currentHeadroom) ? MathF.Max(1.0f, currentHeadroom) : 1.0f;
        float max = float.IsFinite(maxHeadroom) ? MathF.Max(cur, maxHeadroom) : cur;
        if (max <= 1.001f)
            return new DisplayColorInfo(false, 1.0f, 1.0f, sdrWhite, DisplayColorGamut.Srgb);

        return new DisplayColorInfo(true, cur, max, sdrWhite, DisplayColorGamut.ExtendedLinearSrgb);
    }

    partial void RefreshPlatformColorInfo()
    {
        if (!OperatingSystem.IsMacOS())
            return;

        if (chrome is { } own)
        {
            own.GetMacScreenEdrInfo(out bool hdr, out float cur, out float max, out float sdrWhite);
            ApplyColorInfo(ComputeMacColorInfo(hdr, cur, max, sdrWhite));
            return;
        }

        nint handle = macWindowHandle;
        if (handle == 0)
            return;

        MacMain.Run(() =>
        {
            if (!OperatingSystem.IsMacOS())
                return;

            MacWindowChrome.GetScreenEdrHeadroom(handle, out float cur, out float max, out bool hdr);
            ApplyColorInfo(ComputeMacColorInfo(hdr, cur, max, hdr ? 200.0f : 100.0f));
        });
    }

    partial void SetPlatformHdrContentEnabled(bool enabled)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        SetMacEdrEnabled(enabled);
    }

    /// <summary>
    /// Enables or disables Extended Dynamic Range (EDR) on SDL's <c>CAMetalLayer</c> on macOS.
    /// Safe no-op on non-macOS hosts; marshals onto the AppKit main thread.
    /// </summary>
    public void SetMacEdrEnabled(bool enabled)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        MacMain.Run(() =>
        {
            if (!OperatingSystem.IsMacOS())
                return;

            macEdrEnabled = enabled;
            nextMacHeadroomCheck = 0;
            if (chrome is { } own)
            {
                own.SetEdrEnabled(enabled);
                own.GetMacScreenEdrInfo(out bool hdr, out float cur, out float max, out float sdrWhite);
                ApplyColorInfo(ComputeMacColorInfo(hdr, cur, max, sdrWhite));
            }
            else if (macWindowHandle != 0)
            {
                MacWindowChrome.SetEdrEnabled(macWindowHandle, enabled);
                MacWindowChrome.GetScreenEdrHeadroom(macWindowHandle, out float cur, out float max, out bool hdr);
                ApplyColorInfo(ComputeMacColorInfo(hdr, cur, max, hdr ? 200.0f : 100.0f));
            }
        });
    }

    /// <summary>What the traffic lights cover of the window's top left corner, in the window's pixels, nothing in fullscreen. From any thread.</summary>
    public PlatformFrameInsets FrameInsets
    {
        get
        {
            if (!OperatingSystem.IsMacOS() || chrome is not { Titled: true } own)
                return default;

            Vector2 scale = pixelScale;
            return new PlatformFrameInsets(own.LeadingPoints * scale.X, own.HeightPoints * scale.Y, own.TrailingPoints * scale.X, own.ExactHeight);
        }
    }

    /// <summary>Tells the window how tall the UI's title bar is, in the window's pixels, for the traffic lights to be centred in it. From any thread.</summary>
    public void SetTitleBarHeight(float pixels)
    {
        if (!OperatingSystem.IsMacOS() || chrome is not { } own)
            return;

        float scale = MathF.Max(0.01f, pixelScale.Y);
        double points = pixels / scale;
        MacMain.Run(() =>
        {
            if (OperatingSystem.IsMacOS())
                own.SetBarHeight(points);
        });
    }

    /// <summary>Associates the macOS window with a document path for Cmd-click proxy navigation, or clears it when null or empty. From any thread.</summary>
    public void SetRepresentedFile(string? path)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        MacMain.Run(() =>
        {
            if (!OperatingSystem.IsMacOS())
                return;

            if (chrome is { } own)
                own.SetRepresentedFile(path);
            else if (macWindowHandle != 0)
                MacWindowChrome.SetRepresentedFile(macWindowHandle, path);
        });
    }

    /// <summary>Sets whether the macOS window displays the unsaved-changes dot in the close button. From any thread.</summary>
    public void SetDocumentEdited(bool edited)
    {
        if (!OperatingSystem.IsMacOS())
            return;

        MacMain.Run(() =>
        {
            if (!OperatingSystem.IsMacOS())
                return;

            if (chrome is { } own)
                own.SetDocumentEdited(edited);
            else if (macWindowHandle != 0)
                MacWindowChrome.SetDocumentEdited(macWindowHandle, edited);
        });
    }

    /// <summary>Makes the window a titled, full-size-content one once SDL is done with its style. Thread of the window, the main thread.</summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private void SetUpMacChrome()
    {
        DesktopPower.EnsureInitialized();

        nint cocoa = CocoaHandle;
        macWindowHandle = cocoa;
        if (!MacChromeWanted || !CustomFrame || cocoa == 0)
        {
            if (cocoa != 0)
                RefreshPlatformColorInfo();
            return;
        }

        MacMouseDownWatch.Install();
        MacMain.Run(() =>
        {
            chrome = MacWindowChrome.Create(cocoa, MacChromeChanged, RefreshPlatformColorInfo);
            MarkMacChromeDirty(12);
            RefreshPlatformColorInfo();
        });
    }

    private void MacChromeChanged()
    {
        RefreshFullscreen();
        RequestFrames();
    }

    /// <summary>Puts the style mask back if SDL changed it. Thread of the window, every tick.</summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private void MaintainMacChrome()
    {
        if (chrome is { } own && (macChromeMaintainPasses > 0 || !own.IsMetalViewPatched || own.IsInFullscreen))
        {
            if (macChromeMaintainPasses > 0)
                macChromeMaintainPasses--;
            own.Maintain();
        }
        // Current headroom can rise after the first EDR drawable and change with display brightness.
        // AppKit reports screen capability changes but has no notification for every headroom change.
        macTiming?.PollVisibility();
        if (macEdrEnabled && Stopwatch.GetTimestamp() >= nextMacHeadroomCheck)
        {
            RefreshMacEdrHeadroom();
            nextMacHeadroomCheck = Stopwatch.GetTimestamp() + Stopwatch.Frequency / 2;
        }
        GiveBackRelease();
        SyncMinimized();
    }

    // SDL_WINDOW_MINIMIZED
    private const uint SDL_WINDOW_MINIMIZED = 0x40;
    private bool minimizedSeen;

    /// <summary>
    /// Tells the engine when the window goes down to the Dock and comes back, from SDL's own flag. Silk passes on the
    /// minimise but not the restore (deminiaturize), which left the engine thinking the window still hidden: frames held back
    /// and the window dead to everything until a full screen change redrew it. Thread of the window, every tick.
    /// </summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private unsafe void SyncMinimized()
    {
        Silk.NET.SDL.Window* handle = SdlWindow;
        if (handle == null)
            return;

        bool minimized = (SdlProvider.SDL.Value.GetWindowFlags(handle) & SDL_WINDOW_MINIMIZED) != 0;
        if (minimized == minimizedSeen)
            return;

        minimizedSeen = minimized;
        Events.MinimizedChanged(minimized);
        if (!minimized)
        {
            UpdateViewport();
            RequestFrames();
            Publish(resized: true);
        }
    }

    /// <summary>
    /// Has the system move the window with the press that is down, the way it moves any, which returns when the button is up.
    /// False when the window isn't one that does (or the press is gone), and the window is followed by hand.
    /// </summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private unsafe bool MoveWithSystem()
    {
        if (chrome is not { Titled: true } own)
            return false;

        bool moved = own.TryDrag();
        if (!moved)
            return false;

        // The drag takes the release of the button for itself, which leaves SDL with the button down and so everything that asks
        // it, see GiveBackRelease
        MarkMacChromeDirty();
        releaseWatchUntil = Environment.TickCount64 + RELEASE_WATCH_MS;
        GiveBackRelease();
        return true;
    }

    // How long after a drag by the system the button is watched for, and until when it is
    private const long RELEASE_WATCH_MS = 3000;
    private long releaseWatchUntil;

    /// <summary>
    /// Says the release SDL never heard (the system's drag took it) once the system says the button is up, if SDL still has it
    /// down. Thread of the window, every tick for a few seconds after a drag.
    /// </summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private unsafe void GiveBackRelease()
    {
        if (releaseWatchUntil == 0)
            return;

        Silk.NET.SDL.Window* handle = SdlWindow;
        if (Environment.TickCount64 > releaseWatchUntil || handle == null)
        {
            releaseWatchUntil = 0;
            return;
        }

        int x = 0, y = 0;
        if ((SdlProvider.SDL.Value.GetMouseState(&x, &y) & 1) == 0)
        {
            // SDL heard it, or never had it down
            if (!MacWindowChrome.LeftIsDown())
                releaseWatchUntil = 0;
            return;
        }

        if (MacWindowChrome.LeftIsDown())
            return;

        releaseWatchUntil = 0;
        Event up = default;
        up.Type = SDL_MOUSEBUTTONUP;
        up.Button.Type = SDL_MOUSEBUTTONUP;
        up.Button.WindowID = SdlProvider.SDL.Value.GetWindowID(handle);
        up.Button.Button = 1;
        up.Button.State = 0;
        up.Button.Clicks = 1;
        up.Button.X = x;
        up.Button.Y = y;
        SdlProvider.SDL.Value.PushEvent(&up);
    }

    /// <summary>A double click on the caption, what the Dock setting says. Thread of the window.</summary>
    [System.Runtime.Versioning.SupportedOSPlatform("macos")]
    private void ZoomWithSystem()
    {
        MacMain.Run(() => chrome?.CaptionDoubleClick());
    }

}
