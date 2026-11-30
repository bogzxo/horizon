using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Core;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>Tracks refresh capabilities and occlusion for the Cocoa window in AppKit's thread.</summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacDisplayTiming : IDisposable
{
    private const int OCCLUSION_VISIBLE = 1 << 1;
    private const uint ON_SCREEN_ABOVE_AND_INCLUDING = 1 | 2 | 8 | 16;
    private const string CoreGraphics = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
    private const string CoreFoundation = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";

    private static MacDisplayTiming? active;
    private static nint observerClass;

    private readonly DesktopWindow window;
    private readonly nint handle;
    private readonly nint center;
    private readonly Lock timingLock = new();
    private nint observer;
    private DisplayTimingInfo timing;
    private bool? occluded;
    private long nextVisibilityPoll;

    public MacDisplayLink? Link { get; }

    public DisplayTimingInfo Current
    {
        get
        {
            lock (timingLock)
                return timing;
        }
    }

    public MacDisplayTiming(DesktopWindow window)
    {
        this.window = window;
        handle = window.CocoaHandle;
        center = MacObjC.Send(MacObjC.Class("NSNotificationCenter"), MacObjC.Sel("defaultCenter"));
        Link = WindowManager.LegacyFramePacing ? null : MacDisplayLink.TryCreate(handle);
        active = this;
        Observe();
        RefreshTiming();
        RefreshOcclusion();
    }

    private void Observe()
    {
        if (observerClass == 0)
        {
            observerClass = MacClassBuilder.Find("HorizonDisplayTimingObserver");
            if (observerClass == 0)
                observerClass = new MacClassBuilder("HorizonDisplayTimingObserver")
                    .AddMethod("displayChanged:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&DisplayChanged, "v@:@")
                    .AddMethod("resized:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Resized, "v@:@")
                    .AddMethod("liveResizeEnded:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&LiveResizeEnded, "v@:@")
                    .AddMethod("occlusionChanged:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OcclusionChanged, "v@:@")
                    .Register();
        }

        observer = MacObjC.New(observerClass);
        if (observer == 0 || center == 0)
            return;

        Observe("displayChanged:", "NSWindowDidChangeScreenNotification", handle);
        Observe("displayChanged:", "NSApplicationDidChangeScreenParametersNotification", 0);
        Observe("resized:", "NSWindowDidResizeNotification", handle);
        Observe("liveResizeEnded:", "NSWindowDidEndLiveResizeNotification", handle);
        Observe("occlusionChanged:", "NSWindowDidChangeOcclusionStateNotification", handle);
        Observe("occlusionChanged:", "NSApplicationDidChangeOcclusionStateNotification", 0);
        Observe("occlusionChanged:", "NSWindowDidBecomeKeyNotification", handle);
        Observe("occlusionChanged:", "NSWindowDidResignKeyNotification", handle);
    }

    private void Observe(string callback, string notification, nint sender) => MacObjC.SendVoid(
        center, MacObjC.Sel("addObserver:selector:name:object:"), observer, MacObjC.Sel(callback), MacObjC.NSString(notification), sender);

    private void RefreshTiming()
    {
        nint screen = MacObjC.Send(handle, MacObjC.Sel("screen"));
        if (screen == 0)
            screen = MacObjC.Send(MacObjC.Class("NSScreen"), MacObjC.Sel("mainScreen"));
        if (screen == 0)
            return;

        nint maximumFrames = MacObjC.Sel("maximumFramesPerSecond");
        double maximum = MacObjC.RespondsTo(screen, maximumFrames) ? MacObjC.SendInt(screen, maximumFrames) : 0.0;
        double shortest = ReadInterval(screen, "minimumRefreshInterval");
        double longest = ReadInterval(screen, "maximumRefreshInterval");
        if (maximum <= 0.0 && shortest > 0.0)
            maximum = 1.0 / shortest;
        double minimum = longest > 0.0 ? Math.Min(maximum, 1.0 / longest) : maximum;
        var next = new DisplayTimingInfo(maximum, minimum, maximum - minimum > 0.5);
        lock (timingLock)
        {
            if (timing == next)
                return;
            timing = next;
        }

        Log.Info(FormattableString.Invariant($"[Display timing] macOS refresh {next.MinRefreshHz:F2}–{next.RefreshHz:F2} Hz, variable={next.VariableRefresh}."));
        window.ReportMacTiming(next);
    }

    private static double ReadInterval(nint screen, string name)
    {
        nint selector = MacObjC.Sel(name);
        double interval = MacObjC.RespondsTo(screen, selector) ? MacObjC.SendDouble(screen, selector) : 0.0;
        return double.IsFinite(interval) && interval > 0.0 ? interval : 0.0;
    }

    internal void PollVisibility()
    {
        long now = Stopwatch.GetTimestamp();
        if (!WindowManager.LegacyFramePacing && now >= nextVisibilityPoll)
            RefreshOcclusion();
    }

    private void RefreshOcclusion()
    {
        if (WindowManager.LegacyFramePacing)
            return;

        nextVisibilityPoll = Stopwatch.GetTimestamp() + Stopwatch.Frequency / 2;
        nint selector = MacObjC.Sel("occlusionState");
        if (!MacObjC.RespondsTo(handle, selector))
            return;

        nint state = MacObjC.SendInt(handle, selector);
        bool appKitHidden = (state & OCCLUSION_VISIBLE) == 0;
        // AppKit sometimes keeps the visible flag on for an inactive window. Confirm complete
        // coverage from window-server bounds. A partially covered window keeps drawing.
        bool covered = !appKitHidden && !MacObjC.SendBool(handle, MacObjC.Sel("isKeyWindow")) && CoveredByAnotherWindow();
        bool hidden = appKitHidden || covered;
        if (occluded == hidden)
            return;

        occluded = hidden;
        Log.Info($"[Display timing] macOS occlusion {(hidden ? "hidden" : "visible")}, state=0x{state:X}, covered={covered}.");
        window.ReportMacOcclusion(hidden);
    }

    private bool CoveredByAnotherWindow()
    {
        nint number = MacObjC.SendInt(handle, MacObjC.Sel("windowNumber"));
        if (number <= 0)
            return false;

        nint windows = CGWindowListCopyWindowInfo(ON_SCREEN_ABOVE_AND_INCLUDING, (uint)number);
        if (windows == 0)
            return false;

        try
        {
            nint count = MacObjC.SendInt(windows, MacObjC.Sel("count"));
            if (count < 2)
                return false;

            nint at = MacObjC.Sel("objectAtIndex:");
            nint key = MacObjC.Sel("objectForKey:");
            nint bounds = MacObjC.NSString("kCGWindowBounds");
            nint windowId = MacObjC.NSString("kCGWindowNumber");
            nint authority = MacObjC.Sel("unsignedIntValue");
            nint own = MacObjC.Send(windows, at, count - 1);
            if (MacObjC.SendInt(MacObjC.Send(own, key, windowId), authority) != number
                || !TryReadBounds(MacObjC.Send(own, key, bounds), out MacRect area))
                return false;

            nint layer = MacObjC.NSString("kCGWindowLayer");
            nint alpha = MacObjC.NSString("kCGWindowAlpha");
            nint owner = MacObjC.NSString("kCGWindowOwnerPID");
            for (nint i = 0; i < count - 1; i++)
            {
                nint front = MacObjC.Send(windows, at, i);
                if (MacObjC.SendInt(MacObjC.Send(front, key, layer), MacObjC.Sel("intValue")) != 0
                    || MacObjC.SendInt(MacObjC.Send(front, key, owner), MacObjC.Sel("intValue")) == Environment.ProcessId
                    || MacObjC.SendDouble(MacObjC.Send(front, key, alpha), MacObjC.Sel("doubleValue")) < 1.0)
                    continue;

                if (TryReadBounds(MacObjC.Send(front, key, bounds), out MacRect frame)
                    && frame.X <= area.X && frame.Y <= area.Y
                    && frame.X + frame.Width >= area.X + area.Width
                    && frame.Y + frame.Height >= area.Y + area.Height)
                    return true;
            }

            return false;
        }
        finally
        {
            CFRelease(windows);
        }
    }

    private static bool TryReadBounds(nint dictionary, out MacRect bounds)
    {
        bounds = default;
        return dictionary != 0 && CGRectMakeWithDictionaryRepresentation(dictionary, out bounds)
            && bounds.Width > 0.0 && bounds.Height > 0.0;
    }

    [DllImport(CoreGraphics)]
    private static extern nint CGWindowListCopyWindowInfo(uint option, uint relativeToWindow);

    [DllImport(CoreGraphics)]
    [return: MarshalAs(UnmanagedType.I1)]
    private static extern bool CGRectMakeWithDictionaryRepresentation(nint dictionary, out MacRect bounds);

    [DllImport(CoreFoundation)]
    private static extern void CFRelease(nint value);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void DisplayChanged(nint self, nint selector, nint notification)
    {
        try
        {
            if (active is { } current && current.observer == self)
            {
                current.RefreshTiming();
                current.RefreshEdr("screen changed");
            }
        }
        catch (Exception e) { Log.Warning($"[Display timing] Could not read the screen: {e.Message}"); }
    }

    private void RefreshEdr(string reason)
    {
        window.RefreshMacEdrHeadroom();
        DisplayColorInfo color = window.ColorInfo;
        Log.Info(FormattableString.Invariant(
            $"[EDR] macOS {reason}: potential={color.MaxPotentialHeadroom:F2}x, current={color.CurrentHeadroom:F2}x."));
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Resized(nint self, nint selector, nint notification) => ReportResize(self, liveEnded: false);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void LiveResizeEnded(nint self, nint selector, nint notification) => ReportResize(self, liveEnded: true);

    private static void ReportResize(nint self, bool liveEnded)
    {
        try
        {
            if (active is { } current && current.observer == self
                && (liveEnded || !MacObjC.SendBool(current.handle, MacObjC.Sel("inLiveResize"))))
                current.RefreshEdr("window resized");
        }
        catch (Exception e) { Log.Warning($"[EDR] Could not read headroom after resize: {e.Message}"); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OcclusionChanged(nint self, nint selector, nint notification)
    {
        try
        {
            if (active is { } current && current.observer == self)
                current.RefreshOcclusion();
        }
        catch (Exception e) { Log.Warning($"[Display timing] Could not read window visibility: {e.Message}"); }
    }

    public void Dispose()
    {
        if (ReferenceEquals(active, this))
            active = null;

        if (observer != 0)
        {
            if (center != 0)
                MacObjC.SendVoid(center, MacObjC.Sel("removeObserver:"), observer);
            MacObjC.Release(observer);
            observer = 0;
        }

        Link?.Dispose();
    }
}
