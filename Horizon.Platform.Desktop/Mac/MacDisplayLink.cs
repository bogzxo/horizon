using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS display-sync wakeup bridge: hooks <c>NSView.displayLinkWithTarget:selector:</c> on macOS 14+ with an adaptive
/// <c>CAFrameRateRange</c> (24–120 Hz) and falls back cleanly to a lightweight timer on older macOS or headless runs.
/// Invokes an optional <c>onFrame</c> callback and never blocks shutdown.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacDisplayLink : IDisposable
{
    private const string ObjC = "/usr/lib/libobjc.A.dylib";
    private const string Foundation = "/System/Library/Frameworks/Foundation.framework/Foundation";

    [StructLayout(LayoutKind.Sequential)]
    private struct CAFrameRateRange
    {
        public float Minimum;
        public float Maximum;
        public float Preferred;
    }

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void SendFrameRateRange(nint receiver, nint selector, CAFrameRateRange range);

    private static MacDisplayLink? active;
    private static nint targetClass;
    private static nint commonModesSymbol;
    private static int foundationChecked;

    private readonly nint nsWindow;
    private readonly Action? onFrame;
    private readonly float minFps;
    private readonly float maxFps;
    private float preferredFps;

    private nint target;
    private nint displayLink;
    private Timer? fallbackTimer;
    private int disposed;

    /// <summary>Whether the native macOS 14+ <c>CADisplayLink</c> is currently active (false when using timer fallback).</summary>
    public bool IsNativeLinkActive => Volatile.Read(ref displayLink) != 0;

    private MacDisplayLink(nint nsWindow, Action? onFrame, float minFps, float maxFps, float preferredFps)
    {
        this.nsWindow = nsWindow;
        this.onFrame = onFrame;
        this.minFps = Math.Clamp(minFps, 1.0f, 120.0f);
        this.maxFps = Math.Clamp(maxFps, this.minFps, 120.0f);
        this.preferredFps = Math.Clamp(preferredFps, this.minFps, this.maxFps);
    }

    /// <summary>Starts display-link callbacks for <paramref name="nsWindow"/> (or timer fallback if unavailable).</summary>
    public static MacDisplayLink Start(nint nsWindow, Action? onFrame, float minFps = 24.0f, float maxFps = 120.0f, float preferredFps = 60.0f)
    {
        var link = new MacDisplayLink(nsWindow, onFrame, minFps, maxFps, preferredFps);
        active = link;

        if (OperatingSystem.IsMacOS() && nsWindow != 0)
            MacMain.Run(link.AttachOnMainThread);
        else
            link.StartFallbackTimer();

        return link;
    }

    /// <summary>Updates the preferred adaptive refresh rate (clamped within 24–120 Hz). Safe from any thread.</summary>
    public void SetPreferredFrameRate(float fps)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        float clamped = Math.Clamp(fps, minFps, maxFps);
        preferredFps = clamped;

        if (Volatile.Read(ref displayLink) != 0)
        {
            MacMain.Run(() => ApplyPreferredRate(Volatile.Read(ref displayLink), clamped));
        }
        else if (fallbackTimer is { } timer)
        {
            int periodMs = Math.Clamp((int)MathF.Round(1000.0f / clamped), 8, 100);
            try { timer.Change(periodMs, periodMs); }
            catch (ObjectDisposedException) { }
        }
    }

    private void AttachOnMainThread()
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        try
        {
            nint contentView = MacObjC.Send(nsWindow, MacObjC.Sel("contentView"));
            nint displayLinkSel = MacObjC.Sel("displayLinkWithTarget:selector:");
            if (contentView == 0 || !MacObjC.RespondsTo(contentView, displayLinkSel))
            {
                StartFallbackTimer();
                return;
            }

            if (targetClass == 0)
            {
                targetClass = MacClassBuilder.Find("HorizonDisplayLinkTarget");
                if (targetClass == 0)
                {
                    targetClass = new MacClassBuilder("HorizonDisplayLinkTarget")
                        .AddMethod("onDisplayLink:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OnDisplayLink, "v@:@")
                        .Register();
                }
            }

            nint tgt = MacObjC.New(targetClass);
            if (tgt == 0)
            {
                StartFallbackTimer();
                return;
            }

            nint dl = MacObjC.Send(contentView, displayLinkSel, tgt, MacObjC.Sel("onDisplayLink:"));
            if (dl == 0)
            {
                MacObjC.Release(tgt);
                StartFallbackTimer();
                return;
            }

            dl = MacObjC.Retain(dl);
            ApplyPreferredRate(dl, preferredFps);

            nint mainRunLoop = MacObjC.Send(MacObjC.Class("NSRunLoop"), MacObjC.Sel("mainRunLoop"));
            nint mode = ResolveCommonModes();
            if (mainRunLoop != 0 && mode != 0)
                MacObjC.SendVoid(dl, MacObjC.Sel("addToRunLoop:forMode:"), mainRunLoop, mode);

            if (Volatile.Read(ref disposed) != 0)
            {
                MacObjC.SendVoid(dl, MacObjC.Sel("invalidate"));
                MacObjC.Release(dl);
                MacObjC.Release(tgt);
                return;
            }

            target = tgt;
            Volatile.Write(ref displayLink, dl);
        }
        catch (Exception)
        {
            StartFallbackTimer();
        }
    }

    private void ApplyPreferredRate(nint dl, float preferred)
    {
        if (dl == 0)
            return;

        nint setRangeSel = MacObjC.Sel("setPreferredFrameRateRange:");
        if (!MacObjC.RespondsTo(dl, setRangeSel))
            return;

        var range = new CAFrameRateRange
        {
            Minimum = minFps,
            Maximum = maxFps,
            Preferred = Math.Clamp(preferred, minFps, maxFps)
        };
        SendFrameRateRange(dl, setRangeSel, range);
    }

    private static nint ResolveCommonModes()
    {
        if (Interlocked.Exchange(ref foundationChecked, 1) == 0)
        {
            if (NativeLibrary.TryLoad(Foundation, out nint foundation)
                && NativeLibrary.TryGetExport(foundation, "NSRunLoopCommonModes", out nint sym)
                && sym != 0)
            {
                commonModesSymbol = *(nint*)sym;
            }
        }

        return commonModesSymbol != 0 ? commonModesSymbol : MacObjC.NSString("kCFRunLoopCommonModes");
    }

    private void StartFallbackTimer()
    {
        if (Volatile.Read(ref disposed) != 0 || fallbackTimer is not null)
            return;

        int periodMs = Math.Clamp((int)MathF.Round(1000.0f / Math.Max(1.0f, preferredFps)), 8, 100);
        fallbackTimer = new Timer(static state =>
        {
            var self = (MacDisplayLink)state!;
            if (Volatile.Read(ref self.disposed) == 0)
                self.FireFrame();
        }, this, periodMs, periodMs);
    }

    private void FireFrame()
    {
        try
        {
            onFrame?.Invoke();
        }
        catch (Exception)
        {
        }
    }

    /// <summary>Stops the display link or fallback timer without blocking shutdown.</summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        Timer? timer = Interlocked.Exchange(ref fallbackTimer, null);
        timer?.Dispose();

        nint dl = Interlocked.Exchange(ref displayLink, 0);
        nint tgt = Interlocked.Exchange(ref target, 0);
        if (dl == 0 && tgt == 0)
            return;

        MacMain.Run(() =>
        {
            try
            {
                if (dl != 0)
                {
                    MacObjC.SendVoid(dl, MacObjC.Sel("invalidate"));
                    MacObjC.Release(dl);
                }

                if (tgt != 0)
                    MacObjC.Release(tgt);
            }
            catch (Exception)
            {
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OnDisplayLink(nint self, nint selector, nint sender)
    {
        try
        {
            if (active is { } link && Volatile.Read(ref link.disposed) == 0)
                link.FireFrame();
        }
        catch (Exception)
        {
        }
    }
}
