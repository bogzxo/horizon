using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS native colour panel bridge (<c>NSColorPanel.sharedColorPanel</c>) with alpha channel enabled and
/// sRGB conversion forwarding live RGBA changes to <see cref="ColorChanged"/> and waking the host loop.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacColorPanel : IDisposable
{
    private static MacColorPanel? active;
    private static nint targetClass;

    private nint target;
    private int disposed;

    /// <summary>Raised when the user picks or drags a colour in <c>NSColorPanel</c> (sRGB RGBA in 0..1).</summary>
    public event Action<Vector4>? ColorChanged;

    public MacColorPanel()
    {
        active = this;
    }

    /// <summary>Opens <c>NSColorPanel.sharedColorPanel</c> seeded with <paramref name="initialRgba"/>. Safe from any thread.</summary>
    public void Open(Vector4 initialRgba)
    {
        if (!OperatingSystem.IsMacOS() || Volatile.Read(ref disposed) != 0)
            return;

        MacMain.Run(() => OpenOnMainThread(initialRgba));
    }

    private void OpenOnMainThread(Vector4 initialRgba)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        try
        {
            nint panelClass = MacObjC.Class("NSColorPanel");
            if (panelClass == 0)
                return;

            nint panel = MacObjC.Send(panelClass, MacObjC.Sel("sharedColorPanel"));
            if (panel == 0)
                return;

            EnsureTarget();
            MacObjC.SendVoid(panel, MacObjC.Sel("setShowsAlpha:"), true);
            MacObjC.SendVoid(panel, MacObjC.Sel("setContinuous:"), true);

            nint colorClass = MacObjC.Class("NSColor");
            if (colorClass != 0)
            {
                nint initial = MacObjC.Send(
                    colorClass,
                    MacObjC.Sel("colorWithSRGBRed:green:blue:alpha:"),
                    Math.Clamp((double)initialRgba.X, 0.0, 1.0),
                    Math.Clamp((double)initialRgba.Y, 0.0, 1.0),
                    Math.Clamp((double)initialRgba.Z, 0.0, 1.0),
                    Math.Clamp((double)initialRgba.W, 0.0, 1.0));
                if (initial != 0)
                    MacObjC.SendVoid(panel, MacObjC.Sel("setColor:"), initial);
            }

            if (target != 0)
            {
                MacObjC.SendVoid(panel, MacObjC.Sel("setTarget:"), target);
                MacObjC.SendVoid(panel, MacObjC.Sel("setAction:"), MacObjC.Sel("colorChanged:"));
            }

            MacObjC.SendVoid(panel, MacObjC.Sel("orderFront:"), (nint)0);
        }
        catch (Exception)
        {
        }
    }

    private void EnsureTarget()
    {
        if (target != 0)
            return;

        targetClass = MacClassBuilder.Find("HorizonColorPanelTarget");
        if (targetClass == 0)
        {
            targetClass = new MacClassBuilder("HorizonColorPanelTarget")
                .AddMethod("colorChanged:", (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&OnColorChanged, "v@:@")
                .Register();
        }

        target = MacObjC.New(targetClass);
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        if (ReferenceEquals(active, this))
            active = null;

        nint tgt = Interlocked.Exchange(ref target, 0);
        if (tgt == 0)
            return;

        MacMain.Run(() =>
        {
            try
            {
                nint panelClass = MacObjC.Class("NSColorPanel");
                if (panelClass != 0 && MacObjC.SendBool(panelClass, MacObjC.Sel("sharedColorPanelExists")))
                {
                    nint panel = MacObjC.Send(panelClass, MacObjC.Sel("sharedColorPanel"));
                    if (panel != 0)
                    {
                        MacObjC.SendVoid(panel, MacObjC.Sel("setTarget:"), (nint)0);
                        MacObjC.SendVoid(panel, MacObjC.Sel("setAction:"), (nint)0);
                    }
                }

                MacObjC.Release(tgt);
            }
            catch (Exception)
            {
            }
        });
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void OnColorChanged(nint self, nint selector, nint sender)
    {
        try
        {
            using var pool = MacObjC.Pool();
            if (active is not { } current || Volatile.Read(ref current.disposed) != 0 || sender == 0)
                return;

            nint color = MacObjC.Send(sender, MacObjC.Sel("color"));
            if (color == 0)
                return;

            nint srgbSpace = MacObjC.Send(MacObjC.Class("NSColorSpace"), MacObjC.Sel("sRGBColorSpace"));
            nint srgb = srgbSpace != 0 ? MacObjC.Send(color, MacObjC.Sel("colorUsingColorSpace:"), srgbSpace) : color;
            if (srgb == 0)
                return;

            float r = (float)MacObjC.SendDouble(srgb, MacObjC.Sel("redComponent"));
            float g = (float)MacObjC.SendDouble(srgb, MacObjC.Sel("greenComponent"));
            float b = (float)MacObjC.SendDouble(srgb, MacObjC.Sel("blueComponent"));
            float a = (float)MacObjC.SendDouble(srgb, MacObjC.Sel("alphaComponent"));

            current.ColorChanged?.Invoke(new Vector4(r, g, b, a));
            MacMain.WakeHost();
        }
        catch (Exception)
        {
        }
    }
}
