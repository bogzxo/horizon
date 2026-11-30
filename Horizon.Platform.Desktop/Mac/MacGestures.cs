using System.Diagnostics;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// Trackpad gestures AppKit sends to a view and SDL does not report. Adds the responder methods to the
/// window's content view and its subviews, then raises input events on the main thread.
/// </summary>
[SupportedOSPlatform("macos")]
internal static unsafe class MacGestures
{
    private static readonly string? TracePath =
        Environment.GetEnvironmentVariable("HORIZON_GESTURE_TRACE") is { Length: > 0 } path ? path : null;

    private static Action<InputEvent>? raise;
    private static nint installedWindow;
    private static int tracedPressureStage;

    /// <summary>Routes the current Cocoa window's gestures through <paramref name="said"/>.</summary>
    public static void Install(nint window, Action<InputEvent> said)
    {
        if (!OperatingSystem.IsMacOS() || window == 0)
            return;

        try
        {
            using var pool = MacObjC.Pool();
            nint content = MacObjC.Send(window, MacObjC.Sel("contentView"));
            if (content == 0)
                return;

            AddTo(MacObjC.ClassOf(content));
            nint views = MacObjC.Send(content, MacObjC.Sel("subviews"));
            nuint count = views == 0 ? 0 : MacObjC.SendUInt(views, MacObjC.Sel("count"));
            for (nuint i = 0; i < count; i++)
            {
                nint view = MacObjC.Send(views, MacObjC.Sel("objectAtIndex:"), i);
                if (view != 0)
                    AddTo(MacObjC.ClassOf(view));
            }

            installedWindow = window;
            tracedPressureStage = 0;
            raise = said;
        }
        catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException)
        {
            Log.Warning($"[Mac] Could not install trackpad gestures: {e.Message}");
        }
    }

    private static void AddTo(nint type)
    {
        // Leave methods already implemented by this class in place. Inherited responder methods can be overridden.
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("magnifyWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Magnify, "v@:@");
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("smartMagnifyWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&SmartMagnify, "v@:@");
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("swipeWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Swipe, "v@:@");
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("pressureChangeWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&PressureChange, "v@:@");
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("rotateWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&Rotate, "v@:@");
        MacObjC.Runtime.AddMethod(type, MacObjC.Sel("quickLookWithEvent:"), (nint)(delegate* unmanaged[Cdecl]<nint, nint, nint, void>)&QuickLook, "v@:@");
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Magnify(nint self, nint command, nint e)
    {
        try
        {
            float amount = (float)MacObjC.SendDouble(e, MacObjC.Sel("magnification"));
            if (float.IsFinite(amount))
                Emit(self, new InputEvent { Kind = InputEventKind.Magnify, Magnification = amount });
        }
        catch (Exception ex) { ReportFailure(ex); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void SmartMagnify(nint self, nint command, nint e)
    {
        try { Emit(self, new InputEvent { Kind = InputEventKind.SmartMagnify }); }
        catch (Exception ex) { ReportFailure(ex); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Swipe(nint self, nint command, nint e)
    {
        try
        {
            // AppKit says 1 for a swipe to the left and -1 for one to the right.
            double x = MacObjC.SendDouble(e, MacObjC.Sel("deltaX"));
            if (x != 0.0 && double.IsFinite(x))
                Emit(self, new InputEvent { Kind = InputEventKind.Swipe, SwipeX = Math.Sign(x) });
        }
        catch (Exception ex) { ReportFailure(ex); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void PressureChange(nint self, nint command, nint e)
    {
        try
        {
            int stage = Math.Clamp((int)MacObjC.SendInt(e, MacObjC.Sel("stage")), 0, 2);
            float pressure = MacObjC.SendFloat(e, MacObjC.Sel("pressure"));
            Emit(self, new InputEvent
            {
                Kind = InputEventKind.Pressure,
                PressureStage = stage,
                Position = stage == 2 ? PositionOf(e) : default,
                HasGesturePosition = stage == 2,
                Pressure = float.IsFinite(pressure) ? Math.Clamp(pressure, 0.0f, 1.0f) : 0.0f
            });
        }
        catch (Exception ex) { ReportFailure(ex); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Rotate(nint self, nint command, nint e)
    {
        try
        {
            float rotation = MacObjC.SendFloat(e, MacObjC.Sel("rotation"));
            if (rotation != 0.0f && float.IsFinite(rotation))
                Emit(self, new InputEvent { Kind = InputEventKind.Rotate, RotationDelta = rotation });
        }
        catch (Exception ex) { ReportFailure(ex); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void QuickLook(nint self, nint command, nint e)
    {
        try
        {
            Emit(self, new InputEvent { Kind = InputEventKind.ForceClick, HasGesturePosition = true, Position = PositionOf(e) });
        }
        catch (Exception ex) { ReportFailure(ex); }
    }

    private static Vector2 PositionOf(nint e)
    {
        nint content = MacObjC.Send(installedWindow, MacObjC.Sel("contentView"));
        MacPoint location = MacObjC.SendPoint(e, MacObjC.Sel("locationInWindow"));
        MacPoint local = ConvertPoint(content, MacObjC.Sel("convertPoint:fromView:"), location, 0);
        MacRect bounds = MacObjC.SendRect(content, MacObjC.Sel("bounds"));
        bool flipped = MacObjC.SendBool(content, MacObjC.Sel("isFlipped"));
        return new Vector2((float)(local.X - bounds.X), (float)(flipped ? local.Y - bounds.Y : bounds.Y + bounds.Height - local.Y));
    }

    private static void Emit(nint view, InputEvent input)
    {
        if (installedWindow == 0 || MacObjC.Send(view, MacObjC.Sel("window")) != installedWindow)
            return;

        input = input with { Timestamp = Stopwatch.GetTimestamp() };
        raise?.Invoke(input);

        if (TracePath is not { } path)
            return;

        bool pressureEdge = input.Kind == InputEventKind.Pressure && tracedPressureStage < 2 && input.PressureStage == 2;
        if (input.Kind == InputEventKind.Pressure)
            tracedPressureStage = input.PressureStage;

        double ms = input.Timestamp * 1000.0 / Stopwatch.Frequency;
        string trace = FormattableString.Invariant(
            $"{ms:F3} {input.Kind} pinch={input.Magnification:F4} rotate={input.RotationDelta:F3} swipe={input.SwipeX} stage={input.PressureStage} pressure={input.Pressure:F3} x={input.Position.X:F2} y={input.Position.Y:F2}\n");
        if (pressureEdge)
            trace += FormattableString.Invariant($"{ms:F3} ForceClick source=pressure x={input.Position.X:F2} y={input.Position.Y:F2}\n");
        File.AppendAllText(path, trace);
    }

    private static void ReportFailure(Exception error) => Log.Warning($"[Mac] Could not read a trackpad gesture: {error.Message}");

    [DllImport("/usr/lib/libobjc.A.dylib", EntryPoint = "objc_msgSend")]
    private static extern MacPoint ConvertPoint(nint receiver, nint selector, MacPoint point, nint view);
}
