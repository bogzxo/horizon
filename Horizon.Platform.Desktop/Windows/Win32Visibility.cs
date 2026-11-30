using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

internal readonly record struct Win32VisibilityState(bool Cloaked, bool Locked, Win32DisplayPower Display)
{
    internal bool IsOccluded => Cloaked || Locked || Display == Win32DisplayPower.Off;
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Visibility(Win32Window window, Win32Power power, Win32DisplayTiming timing) : IDisposable
{
    private const uint ObjectCloaked = 0x8017, ObjectUncloaked = 0x8018;
    private const int DwmwaCloaked = 14, CloakedByShellOrOwner = 0x2 | 0x4;
    private static Win32Visibility? listening;

    private nint WindowHandle => window.Handle;
    private nint eventHook;
    private Win32Subclass? subclass;
    private bool wtsRegistered, sessionLocked, cloakFailed, occluded;
    private volatile bool disposed;

    internal void Install()
    {
        subclass = Win32Subclass.Install(window.Handle, Win32Subclass.Ids.Power, "window visibility", OnWindowMessage);
        if (subclass is not null)
        {
            wtsRegistered = WTSRegisterSessionNotification(window.Handle, 0) != 0; // NOTIFY_FOR_THIS_SESSION
            if (!wtsRegistered)
                Log.Warning($"[Windows] Session lock notifications are unavailable ({Marshal.GetLastPInvokeError()}).");
        }

        listening = this;
        eventHook = SetWinEventHook(ObjectCloaked, ObjectUncloaked, 0, &OnWinEvent,
            (uint)Environment.ProcessId, window.ThreadId, 0); // WINEVENT_OUTOFCONTEXT
        if (eventHook == 0)
            Log.Warning($"[Windows] Cloak change notifications are unavailable ({Marshal.GetLastPInvokeError()}).");

        power.DisplayChanged += OnDisplayPowerChanged;
        Refresh();
    }

    private bool OnWindowMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        if (message == Win32.WM_WTSSESSION_CHANGE)
        {
            if (wParam == 7) sessionLocked = true;
            else if (wParam == 8) sessionLocked = false;
            else return false;
            Refresh();
        }
        else if (message is Win32.WM_WINDOWPOSCHANGED or Win32.WM_ACTIVATE or Win32.WM_DISPLAYCHANGE)
        {
            Refresh();
        }
        return false;
    }

    private void OnDisplayPowerChanged()
    {
        if (!disposed)
            window.Window.PostWindowsVisibilityCheck(Refresh);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static void OnWinEvent(nint hook, uint eventId, nint hwnd, int objectId, int childId, uint thread, uint timestamp)
    {
        if (listening is not { } visibility || visibility.eventHook != hook || visibility.WindowHandle != hwnd ||
            objectId != 0 || childId != 0)
            return;

        try
        {
            visibility.Refresh();
        }
        catch (Exception e)
        {
            Log.Warning($"[Windows] A cloak change could not be published: {e.Message}");
        }
    }

    private void Refresh()
    {
        if (disposed)
            return;

        int value = 0;
        if (!cloakFailed)
        {
            int result = Win32.DwmGetWindowAttribute(window.Handle, DwmwaCloaked, &value, sizeof(int));
            if (result < 0)
            {
                value = 0;
                cloakFailed = true;
                Log.Warning($"[Windows] The window cloak state is unavailable (0x{result:X8}).");
            }
        }

        // An application cloak is used for the first frames during reveal. Treat shell and owner cloaks as hidden.
        var state = new Win32VisibilityState((value & CloakedByShellOrOwner) != 0, sessionLocked, power.State.Display);
        Win32Report.Set("visibility.cloaked", state.Cloaked);
        Win32Report.Set("visibility.session_locked", state.Locked);
        Win32Report.Set("visibility.occluded", state.IsOccluded);
        if (occluded == state.IsOccluded)
            return;

        occluded = state.IsOccluded;
        timing.SetOccluded(occluded);
        window.Window.ReportWindowsOcclusion(occluded);
    }

    public void Dispose()
    {
        disposed = true;
        power.DisplayChanged -= OnDisplayPowerChanged;
        listening = null;
        if (eventHook != 0 && UnhookWinEvent(eventHook) == 0)
            Log.Warning($"[Windows] Unhooking cloak changes failed ({Marshal.GetLastPInvokeError()}).");
        if (wtsRegistered && WTSUnRegisterSessionNotification(window.Handle) == 0)
            Log.Warning($"[Windows] Unregistering session notifications failed ({Marshal.GetLastPInvokeError()}).");
        subclass?.Dispose();
    }

    [LibraryImport("user32.dll", SetLastError = true)]
    private static partial nint SetWinEventHook(uint first, uint last, nint module,
        delegate* unmanaged[Stdcall]<nint, uint, nint, int, int, uint, uint, void> procedure,
        uint processId, uint threadId, uint flags);

    [LibraryImport("user32.dll", SetLastError = true)]
    private static partial int UnhookWinEvent(nint hook);

    [LibraryImport("wtsapi32.dll", SetLastError = true)]
    private static partial int WTSRegisterSessionNotification(nint hwnd, uint flags);

    [LibraryImport("wtsapi32.dll", SetLastError = true)]
    private static partial int WTSUnRegisterSessionNotification(nint hwnd);
}
