using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>Shows or hides the system touch keyboard on the window's thread.</summary>
[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32TouchKeyboard : IDisposable
{
    private static readonly Guid InputPaneInterop = new("75CF2C57-9195-4931-8332-F0B409E916AF");
    private static readonly Guid InputPane = new("640ADA70-06F3-4C87-A678-9829C9127C28");
    private static readonly Guid InputPane2 = new("8A6B3F26-7090-4793-944C-C3F2CDE26276");

    private nint pane, visibility;
    private long showingToken, hidingToken;
    private bool subscribedShowing, subscribedHiding, initializedRuntime;

    internal static Win32TouchKeyboard? Install(nint hwnd)
    {
        // GetForWindow was added in Windows 10 version 1607.
        if (Win32Version.Build < 14393)
            return null;

        var keyboard = new Win32TouchKeyboard();
        bool installed = false;
        try
        {
            int hr = Win32.RoInitialize(Win32.RO_INIT_SINGLETHREADED);
            keyboard.initializedRuntime = Win32.Succeeded(hr);
            if (!keyboard.initializedRuntime && hr != Win32.RPC_E_CHANGED_MODE)
                return Failed("RoInitialize", hr);

            hr = Win32WinRT.GetActivationFactory("Windows.UI.ViewManagement.InputPane", InputPaneInterop, out nint factory);
            if (!Win32.Succeeded(hr) || factory == 0)
                return Failed("RoGetActivationFactory", hr);

            using var factoryRef = new Win32ComRef(factory);
            hr = GetForWindow(factory, hwnd, InputPane2, out keyboard.pane);
            if (!Win32.Succeeded(hr) || keyboard.pane == 0)
                return Failed("IInputPaneInterop.GetForWindow", hr);

            if (Win32Report.Enabled)
                keyboard.SubscribeVisibility();

            installed = true;
            return keyboard;
        }
        finally
        {
            if (!installed)
                keyboard.Dispose();
        }
    }

    internal bool TrySetActive(bool active)
    {
        if (pane == 0)
            return false;

        int hr = CallTrySetActive(pane, active, out bool changed);
        Win32Report.Set(active ? "touch_keyboard.try_show" : "touch_keyboard.try_hide",
            Win32.Succeeded(hr) ? changed ? "changed" : "unchanged" : Win32.Hr(hr));
        if (Win32.Succeeded(hr))
            return true;

        Failed(active ? "IInputPane2.TryShow" : "IInputPane2.TryHide", hr);
        Win32Report.Set("touch_keyboard.available", false);
        Dispose();
        return false;
    }

    internal static int CallTrySetActive(nint pane, bool active, out bool changed)
    {
        // IInputPane2's two methods follow IInspectable. WinRT Boolean is one byte.
        byte value = 0;
        int hr = ((delegate* unmanaged[Stdcall]<nint, byte*, int>)Win32Com.Method(pane, active ? 6 : 7))(pane, &value);
        changed = Win32.Succeeded(hr) && value != 0;
        return hr;
    }

    internal static int GetForWindow(nint factory, nint hwnd, Guid iid, out nint instance)
    {
        nint result = 0;
        // IInputPaneInterop derives from IInspectable and has just GetForWindow.
        int hr = ((delegate* unmanaged[Stdcall]<nint, nint, Guid*, nint*, int>)Win32Com.Method(factory, 6))(factory, hwnd, &iid, &result);
        instance = Win32.Succeeded(hr) ? result : 0;
        return hr;
    }

    private void SubscribeVisibility()
    {
        int hr = Win32Com.QueryInterface(pane, InputPane, out visibility);
        if (!Win32.Succeeded(hr) || visibility == 0)
        {
            VisibilityFailed("QueryInterface(IInputPane)", hr);
            return;
        }

        using var showing = new VisibilityHandler(true);
        using var hiding = new VisibilityHandler(false);
        subscribedShowing = Subscribe(visibility, 6, showing.Pointer, out showingToken);
        subscribedHiding = subscribedShowing && Subscribe(visibility, 8, hiding.Pointer, out hidingToken);
        if (!subscribedHiding)
            UnsubscribeVisibility();
    }

    private static bool Subscribe(nint instance, int slot, nint handler, out long token)
    {
        long registered = 0;
        int hr = Win32Com.Call(instance, slot, handler, (nint)(&registered));
        token = registered;
        if (Win32.Succeeded(hr))
            return true;

        VisibilityFailed("IInputPane visibility subscription", hr);
        return false;
    }

    private void UnsubscribeVisibility()
    {
        if (subscribedHiding)
            Unsubscribe(visibility, 9, hidingToken);
        if (subscribedShowing)
            Unsubscribe(visibility, 7, showingToken);
        subscribedShowing = subscribedHiding = false;
        Win32Com.Release(ref visibility);
    }

    private static void Unsubscribe(nint instance, int slot, long token)
    {
        int hr = ((delegate* unmanaged[Stdcall]<nint, long, int>)Win32Com.Method(instance, slot))(instance, token);
        if (!Win32.Succeeded(hr))
            Log.Warning($"[Windows] Removing a touch keyboard visibility handler failed ({Win32.Hr(hr)}).");
    }

    public void Dispose()
    {
        UnsubscribeVisibility();
        Win32Com.Release(ref pane);
        if (initializedRuntime)
        {
            initializedRuntime = false;
            RoUninitialize();
        }
    }

    private static Win32TouchKeyboard? Failed(string call, int hr)
    {
        Log.Warning($"[Windows] {call} failed ({Win32.Hr(hr)}). The touch keyboard integration is off for this session.");
        return null;
    }

    private static void VisibilityFailed(string call, int hr) =>
        Log.Warning($"[Windows] {call} failed ({Win32.Hr(hr)}). Touch keyboard visibility reporting is off for this session.");

    private sealed class VisibilityHandler(bool showing) : Win32ComObject(Methods)
    {
        // TypedEventHandler<InputPane, InputPaneVisibilityEventArgs>, specialized by the WinRT parameterized IID rules.
        private static readonly Guid Handler = new("B813D684-D953-5A8A-9B30-78B79FB9147B");
        private static readonly nint* Methods = BuildMethods();
        private readonly bool showing = showing;
        private bool failed;

        protected override bool Supports(in Guid iid) => iid == Handler;
        protected override bool Agile => false;

        private static nint* BuildMethods()
        {
            nint* methods = CreateVtable(4, inspectable: false);
            methods[3] = (nint)(delegate* unmanaged[Stdcall]<nint, nint, nint, int>)&Invoke;
            return methods;
        }

        [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
        private static int Invoke(nint self, nint sender, nint args)
        {
            try
            {
                if (From<VisibilityHandler>(self) is not { failed: false } handler)
                    return Win32.S_OK;

                PaneRect rect = default;
                if (handler.showing)
                {
                    // get_OccludedRect is the first method on IInputPaneVisibilityEventArgs.
                    int hr = Win32Com.Call(args, 6, (nint)(&rect));
                    if (!Win32.Succeeded(hr))
                    {
                        handler.failed = true;
                        VisibilityFailed("IInputPaneVisibilityEventArgs.OccludedRect", hr);
                        return hr;
                    }
                }

                Win32Report.Set("touch_keyboard.occluded",
                    FormattableString.Invariant($"{rect.X},{rect.Y},{rect.Width},{rect.Height}"));
                return Win32.S_OK;
            }
            catch (Exception)
            {
                return Win32.E_FAIL;
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct PaneRect
        {
            public float X, Y, Width, Height;
        }
    }

    [LibraryImport("combase.dll")]
    private static partial void RoUninitialize();
}
