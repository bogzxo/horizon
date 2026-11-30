using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>Transfers the window's next Core Animation display deadline to the render thread.</summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacDisplayLink : IDisposable
{
    private static MacDisplayLink? active;
    private static nint targetClass;

    private readonly MacRunLoopThread loop;
    private readonly nint displayLink;
    private readonly nint target;
    private readonly SemaphoreSlim ready = new(0, 1);
    private readonly Action applyRate;
    private double preferredRate;
    private long targetTicks;
    private int attached;
    private int disposed;

    private MacDisplayLink(nint link, nint target, MacRunLoopThread loop)
    {
        displayLink = link;
        this.target = target;
        this.loop = loop;
        applyRate = ApplyRate;
    }

    public bool IsNativeLinkActive => Volatile.Read(ref attached) != 0 && Volatile.Read(ref disposed) == 0;

    /// <summary>Creates the AppKit link on the main thread, then schedules it on a dedicated QuartzCore run loop.</summary>
    public static MacDisplayLink? TryCreate(nint window)
    {
        if (!OperatingSystem.IsMacOSVersionAtLeast(14) || window == 0)
            return null;

        nint view = MacObjC.Send(window, MacObjC.Sel("contentView"));
        nint selector = MacObjC.Sel("displayLinkWithTarget:selector:");
        if (view == 0 || !MacObjC.RespondsTo(view, selector))
            return null;

        if (targetClass == 0)
        {
            targetClass = MacClassBuilder.Find("HorizonDisplayLinkTarget");
            if (targetClass == 0)
                targetClass = new MacClassBuilder("HorizonDisplayLinkTarget")
                    .AddMethod("onDisplayLink:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OnDisplayLink, "v@:@")
                    .Register();
        }

        nint callback = MacObjC.New(targetClass);
        if (callback == 0)
            return null;

        nint link = MacObjC.Send(view, selector, callback, MacObjC.Sel("onDisplayLink:"));
        if (link == 0)
        {
            MacObjC.Release(callback);
            return null;
        }

        var loop = MacMain.StartRunLoopThread("Display link");
        if (!loop.IsRunning)
        {
            loop.Dispose();
            MacObjC.Release(callback);
            return null;
        }

        MacObjC.SendVoid(link, MacObjC.Sel("setPaused:"), true);
        var instance = new MacDisplayLink(MacObjC.Retain(link), callback, loop);
        Volatile.Write(ref active, instance);
        loop.Post(instance.Attach);
        return instance;
    }

    private void Attach()
    {
        MacObjC.SendVoid(displayLink, MacObjC.Sel("addToRunLoop:forMode:"), loop.RunLoop, MacRunLoopThread.CommonModes);
        Volatile.Write(ref attached, 1);
        ApplyRate();
    }

    public void SetPreferredRate(double hz)
    {
        Volatile.Write(ref preferredRate, hz);
        loop.Post(applyRate);
    }

    private void ApplyRate()
    {
        double hz = Volatile.Read(ref preferredRate);
        if (hz <= 0.0)
        {
            MacObjC.SendVoid(displayLink, MacObjC.Sel("setPaused:"), true);
            ready.Wait(0);
            return;
        }

        float rate = (float)hz;
        nint selector = MacObjC.Sel("setPreferredFrameRateRange:");
        if (MacObjC.RespondsTo(displayLink, selector))
            MacObjC.SendVoid(displayLink, selector, new CAFrameRateRange(rate, rate, rate));

        MacObjC.SendVoid(displayLink, MacObjC.Sel("setPaused:"), false);
    }

    public bool Wait(int timeoutMs, out long target)
    {
        bool signalled = ready.Wait(timeoutMs);
        target = signalled ? Volatile.Read(ref targetTicks) : 0;
        return signalled;
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        Interlocked.CompareExchange(ref active, null, this);
        loop.Post(() =>
        {
            try
            {
                MacObjC.SendVoid(displayLink, MacObjC.Sel("invalidate"));
                MacObjC.Release(displayLink);
                MacObjC.Release(target);
                ready.Dispose();
            }
            finally
            {
                loop.Dispose();
            }
        });

        // The renderer is already stopped. Give the run loop a chance to invalidate the link before the window is freed.
        if (!loop.Thread.Join(millisecondsTimeout: 1000))
            Log.Warning("[Display timing] The display-link run loop did not stop within a second.");
    }

    [DllImport("/System/Library/Frameworks/QuartzCore.framework/QuartzCore")]
    private static extern double CACurrentMediaTime();

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OnDisplayLink(nint self, nint selector, nint sender)
    {
        try
        {
            if (Volatile.Read(ref active) is not { } link || link.target != self || Volatile.Read(ref link.disposed) != 0)
                return;

            double timestamp = MacObjC.SendDouble(sender, MacObjC.Sel("targetTimestamp"));
            double remaining = timestamp - CACurrentMediaTime();
            long now = Stopwatch.GetTimestamp();
            long target = double.IsFinite(remaining) ? now + (long)(remaining * Stopwatch.Frequency) : 0;
            Volatile.Write(ref link.targetTicks, target);
            if (link.ready.CurrentCount == 0)
                link.ready.Release();
        }
        catch (Exception)
        {
            // A stopped or unavailable native clock falls back to the render timer.
        }
    }
}
