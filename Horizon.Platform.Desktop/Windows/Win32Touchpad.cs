using System.Diagnostics;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Platform.Desktop;

// DIRECTMANIPULATION_STATUS values used to translate contacts into the engine's scroll phases.
internal enum Win32TouchpadStatus
{
    Building, Enabled, Disabled, Running, Inertia, Ready, Suspended
}

internal sealed class Win32TouchpadMotion
{
    private Vector2 offset;
    private float scale = 1;
    private bool pinching;

    internal ScrollPhase Phase { get; private set; }

    internal void ChangeStatus(Win32TouchpadStatus current, Action<InputEvent> publish)
    {
        ScrollPhase next = current switch
        {
            Win32TouchpadStatus.Running => ScrollPhase.Touching,
            Win32TouchpadStatus.Inertia => ScrollPhase.Momentum,
            _ => ScrollPhase.None
        };
        if (Phase == next)
            return;

        if (Phase == ScrollPhase.Touching)
            publish(Scroll(Vector2.Zero, ScrollPhase.Released));
        else if (Phase == ScrollPhase.Momentum)
            publish(Scroll(Vector2.Zero, ScrollPhase.MomentumEnded));

        Phase = next;
        if (next == ScrollPhase.Touching)
            publish(Scroll(Vector2.Zero, next));
    }

    internal InputEvent? Transform(float nextScale, Vector2 nextOffset, float pointsPerPixel)
    {
        if (Phase == ScrollPhase.None || !float.IsFinite(nextScale) || nextScale <= 0 ||
            !float.IsFinite(nextOffset.X) || !float.IsFinite(nextOffset.Y))
            return null;

        float magnification = nextScale / scale - 1;
        Vector2 delta = nextOffset - offset;
        scale = nextScale;
        offset = nextOffset;

        // A zoom changes the translation as it holds the pinch center. That is not a separate pan.
        if (MathF.Abs(magnification) > 1e-5f)
        {
            pinching = true;
            return new InputEvent
            {
                Kind = InputEventKind.Magnify,
                Timestamp = Stopwatch.GetTimestamp(),
                Magnification = magnification
            };
        }

        return pinching || delta == Vector2.Zero ? null :
            Scroll(delta * (pointsPerPixel / PreciseScroll.NotchPoints), Phase);
    }

    internal void Reset()
    {
        scale = 1;
        offset = Vector2.Zero;
        pinching = false;
    }

    private static InputEvent Scroll(Vector2 delta, ScrollPhase phase) => new()
    {
        Kind = InputEventKind.Scroll,
        Timestamp = Stopwatch.GetTimestamp(),
        ScrollX = delta.X,
        ScrollY = -delta.Y,
        ScrollPrecise = true,
        ScrollPhase = phase
    };
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Touchpad(Win32Window window) : IDisposable
{
    internal const uint PointerHitTest = 0x0250;
    private const int TouchpadType = 5;
    private const uint TimerMessage = 0x0113;
    private const nuint TimerId = 0x485A444D; // HZDM

    private static readonly Guid ManagerClass = new("54E211B6-3650-4F75-8334-FA359598E1C5");
    private static readonly Guid ManagerInterface = new("FBF5D3B4-70C7-4163-9322-5A6F660D6FBC");
    private static readonly Guid UpdateManagerInterface = new("B0AE62FD-BE34-46E7-9CAA-D361FACBB9CC");
    private static readonly Guid ViewportInterface = new("28B85A3D-60A0-48BD-9BA1-5CE8D9EA3A6D");

    private const uint Interaction = 0x1, TranslationX = 0x2, TranslationY = 0x4, Scaling = 0x10,
        TranslationInertia = 0x20, RailsX = 0x100, RailsY = 0x200, ManualUpdate = 0x2;

    private readonly Win32TouchpadMotion motion = new();
    private nint manager, updates, viewport;
    private ViewportEvents? events;
    private Win32.RECT bounds;
    private uint cookie;
    private bool uninitialize, active, subscribed, enabled, timer, reset;
    private float pointsPerPixel = 1;
    private long contactTime;
    private string? failure;

    // Manual updates are needed while a contact is being acquired, moved or carried by inertia.
    internal bool HasContact => enabled && (contactTime != 0 || motion.Phase != ScrollPhase.None);

    internal static Win32Touchpad? Install(Win32Window window)
    {
        var touchpad = new Win32Touchpad(window);
        if (touchpad.Initialize())
        {
            Win32Report.Set("touchpad.provider", "directmanipulation");
            return touchpad;
        }

        touchpad.Dispose();
        return null;
    }

    private bool Initialize()
    {
        int hr = Win32.CoInitializeEx(0, Win32.COINIT_APARTMENTTHREADED);
        uninitialize = hr >= 0;
        if (hr != Win32.RPC_E_CHANGED_MODE && !Check(hr, "CoInitializeEx"))
            return false;

        if (!Check(Win32Com.CreateInstance(in ManagerClass, in ManagerInterface, out manager), "CoCreateInstance"))
            return false;

        Guid updateId = UpdateManagerInterface, viewportId = ViewportInterface;
        nint updateManager = 0, view = 0;
        hr = Win32Com.Call(manager, 7, (nint)(&updateId), (nint)(&updateManager)); // GetUpdateManager
        updates = updateManager;
        if (!Check(hr, "GetUpdateManager"))
            return false;
        hr = ((delegate* unmanaged[Stdcall]<nint, nint, nint, Guid*, nint*, int>)Win32Com.Method(manager, 8))
            (manager, 0, window.Handle, &viewportId, &view); // CreateViewport
        viewport = view;
        if (!Check(hr, "CreateViewport"))
            return false;

        if (!Check(CallWithUInt(viewport, 22, Interaction | TranslationX | TranslationY | Scaling |
            TranslationInertia | RailsX | RailsY), "ActivateConfiguration") ||
            !Check(CallWithUInt(viewport, 19, ManualUpdate), "SetViewportOptions"))
            return false;

        events = new ViewportEvents(this);
        uint eventCookie = 0;
        hr = Win32Com.Call(viewport, 25, window.Handle, events.Pointer, (nint)(&eventCookie)); // AddEventHandler
        if (!Check(hr, "AddEventHandler"))
            return false;
        cookie = eventCookie;
        subscribed = true;

        if (!Resize() || !Check(Win32Com.Call(manager, 3, window.Handle), "Activate"))
            return false;
        active = true;
        if (!Check(Win32Com.Call(viewport, 3), "Enable"))
            return false;
        enabled = true;

        Pump();
        return enabled;
    }

    internal bool Handle(uint message, nint wParam)
    {
        if (message == TimerMessage && (nuint)wParam == TimerId)
        {
            if (enabled)
                Pump();
            return true;
        }

        if (!enabled)
            return false;

        switch (message)
        {
            case PointerHitTest:
                uint pointer = (uint)Win32.LoWord(wParam);
                if (!WindowsTouch.GetPointerType(pointer, out int type) || type != TouchpadType)
                    break;

                uint dpi = Win32.GetDpiForWindow(window.Handle);
                pointsPerPixel = dpi == 0 ? 1 : 96f / dpi;
                if (dpi == 0 || !Check(CallWithUInt(viewport, 5, pointer), "SetContact"))
                {
                    if (dpi == 0) Check(Win32.E_FAIL, "GetDpiForWindow");
                    Dispose();
                    break;
                }

                contactTime = Stopwatch.GetTimestamp();
                if (!StartTimer())
                    Dispose();
                break;
            case Win32.WM_SIZE:
                if (!Resize()) Dispose();
                break;
            case Win32.WM_KILLFOCUS:
            case Win32.WM_ACTIVATEAPP when wParam == 0:
            case Win32.WM_CANCELMODE:
                if (HasContact && !Check(Win32Com.Call(viewport, 29), "Stop"))
                    Dispose();
                break;
        }

        return false;
    }

    private void Pump()
    {
        if (!Check(Win32Com.Call(updates, 5, 0), "Update") || failure is not null)
        {
            Dispose();
            return;
        }

        if (reset && motion.Phase == ScrollPhase.None)
        {
            reset = false;
            // Return the viewport to identity before the next sequence can encounter its scale or translation limits.
            var zoom = (delegate* unmanaged[Stdcall]<nint, float, float, float, float, int, int>)Win32Com.Method(viewport, 13);
            if (!Check(zoom(viewport, bounds.Left, bounds.Top, bounds.Right, bounds.Bottom, 0), "ZoomToRect"))
            {
                Dispose();
                return;
            }
            motion.Reset();
        }

        if (motion.Phase == ScrollPhase.None &&
            (contactTime == 0 || Stopwatch.GetElapsedTime(contactTime).TotalSeconds >= 2))
        {
            contactTime = 0;
            StopTimer();
        }
    }

    private void StatusChanged(Win32TouchpadStatus status)
    {
        if (!enabled || failure is not null)
            return;

        bool wasMoving = motion.Phase != ScrollPhase.None;
        motion.ChangeStatus(status, Publish);
        if (motion.Phase != ScrollPhase.None)
        {
            StartTimer();
        }
        else if (wasMoving)
        {
            contactTime = 0;
            reset = status == Win32TouchpadStatus.Ready;
        }
    }

    private int ContentChanged(nint content)
    {
        if (!enabled || failure is not null || motion.Phase == ScrollPhase.None)
            return Win32.S_OK;

        float* matrix = stackalloc float[6];
        var getTransform = (delegate* unmanaged[Stdcall]<nint, float*, uint, int>)Win32Com.Method(content, 9);
        int hr = getTransform(content, matrix, 6);
        if (Check(hr, "GetContentTransform") &&
            motion.Transform(matrix[0], new Vector2(matrix[4], matrix[5]), pointsPerPixel) is { } input)
            Publish(input);
        return hr;
    }

    private bool OnWindowThread => window.OnWindowThread;

    private void Publish(InputEvent input) => window.RaiseInput(input);

    private bool Resize()
    {
        Win32.RECT rect;
        if (!Win32.GetClientRect(window.Handle, &rect))
            return Check(Win32.E_FAIL, "GetClientRect");
        if (rect.Right <= rect.Left || rect.Bottom <= rect.Top)
            return true;
        if (!Check(Win32Com.Call(viewport, 12, (nint)(&rect)), "SetViewportRect"))
            return false;
        bounds = rect;
        return true;
    }

    private bool StartTimer()
    {
        if (timer)
            return true;
        timer = SetTimer(window.Handle, TimerId, 16, 0) != 0;
        return timer || Check(Win32.E_FAIL, "SetTimer");
    }

    private void StopTimer()
    {
        if (!timer)
            return;

        timer = false;
        if (!KillTimer(window.Handle, TimerId))
            Check(Win32.E_FAIL, "KillTimer");
    }

    private bool Check(int hr, string operation)
    {
        if (hr >= 0)
            return true;
        if (failure is null)
        {
            failure = operation;
            Log.Warning($"[Windows] DirectManipulation is off after {operation} returned 0x{hr:X8}.");
        }
        return false;
    }

    public void Dispose()
    {
        enabled = false;
        motion.ChangeStatus(Win32TouchpadStatus.Disabled, Publish);
        StopTimer();
        if (subscribed)
            Check(CallWithUInt(viewport, 26, cookie), "RemoveEventHandler");
        subscribed = false;
        if (viewport != 0)
        {
            Check(Win32Com.Call(viewport, 4), "Disable");
            Check(Win32Com.Call(viewport, 30), "Abandon");
        }
        if (active)
            Check(Win32Com.Call(manager, 4, window.Handle), "Deactivate");
        active = false;

        Win32Com.Release(ref viewport);
        Win32Com.Release(ref updates);
        Win32Com.Release(ref manager);
        events?.Dispose();
        events = null;
        if (uninitialize)
        {
            uninitialize = false;
            Win32.CoUninitialize();
        }

        Win32Report.Set("touchpad.provider", "wheel");
    }

    private static int CallWithUInt(nint instance, int slot, uint value) =>
        ((delegate* unmanaged[Stdcall]<nint, uint, int>)Win32Com.Method(instance, slot))(instance, value);

    private sealed class ViewportEvents(Win32Touchpad owner) : Win32ComObject(Vtable)
    {
        private static readonly Guid InterfaceId = new("952121DA-D69F-45F9-B0F9-F23944321A6D");
        private static readonly nint* Vtable = MakeVtable();

        protected override bool Supports(in Guid iid) => iid == InterfaceId;
        protected override bool Agile => false;

        private static nint* MakeVtable()
        {
            nint* vtable = CreateVtable(6, inspectable: false);
            vtable[3] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, Win32TouchpadStatus, Win32TouchpadStatus, int>)&Status;
            vtable[4] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, int>)&Updated;
            vtable[5] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, nint, int>)&Content;
            return vtable;
        }

        private Win32Touchpad Owner { get; } = owner;

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Status(nint self, nint sender, Win32TouchpadStatus current, Win32TouchpadStatus previous)
        {
            var target = From<ViewportEvents>(self)?.Owner;
            if (target is null || !target.OnWindowThread)
                return Win32.E_FAIL;

            try
            {
                target.StatusChanged(current);
                return Win32.S_OK;
            }
            catch (Exception)
            {
                target.Check(Win32.E_FAIL, "OnViewportStatusChanged");
                return Win32.E_FAIL;
            }
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Updated(nint self, nint sender) => Win32.S_OK;

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Content(nint self, nint sender, nint content)
        {
            var target = From<ViewportEvents>(self)?.Owner;
            if (target is null || !target.OnWindowThread)
                return Win32.E_FAIL;

            try
            {
                return target.ContentChanged(content);
            }
            catch (Exception)
            {
                target.Check(Win32.E_FAIL, "OnContentUpdated");
                return Win32.E_FAIL;
            }
        }
    }

    [LibraryImport("user32.dll")]
    private static partial nuint SetTimer(nint hwnd, nuint id, uint milliseconds, nint callback);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool KillTimer(nint hwnd, nuint id);
}
