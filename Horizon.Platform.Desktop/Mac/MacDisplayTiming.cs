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

    private static MacDisplayTiming? active;
    private static nint observerClass;

    private readonly DesktopWindow window;
    private readonly nint handle;
    private readonly nint center;
    private readonly Lock timingLock = new();
    private nint observer;
    private DisplayTimingInfo timing;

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
                    .AddMethod("occlusionChanged:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OcclusionChanged, "v@:@")
                    .Register();
        }

        observer = MacObjC.New(observerClass);
        if (observer == 0 || center == 0)
            return;

        Observe("displayChanged:", "NSWindowDidChangeScreenNotification", handle);
        Observe("displayChanged:", "NSApplicationDidChangeScreenParametersNotification", 0);
        Observe("occlusionChanged:", "NSWindowDidChangeOcclusionStateNotification", handle);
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

    private void RefreshOcclusion()
    {
        nint selector = MacObjC.Sel("occlusionState");
        if (MacObjC.RespondsTo(handle, selector))
            window.ReportMacOcclusion((MacObjC.SendInt(handle, selector) & OCCLUSION_VISIBLE) == 0);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void DisplayChanged(nint self, nint selector, nint notification)
    {
        try
        {
            if (active is { } current && current.observer == self)
            {
                current.RefreshTiming();
                current.window.RefreshMacEdrHeadroom();
            }
        }
        catch (Exception e) { Log.Warning($"[Display timing] Could not read the screen: {e.Message}"); }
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
