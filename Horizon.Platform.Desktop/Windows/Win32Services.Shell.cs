using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

internal static partial class Win32Services
{
    static partial void InstallShell(Win32Window window)
    {
        if (Environment.GetEnvironmentVariable("HORIZON_WIN_SHELL") == "off" || !Win32Shell.TryGetAppId(out string appId))
            return;

        var shell = new Win32Shell(window, appId);
        if (shell.Install())
            window.Track(shell);
        else
            shell.Dispose();
    }
}

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Shell(Win32Window window, string appId) : IDisposable
{
    private readonly ConcurrentQueue<Action> pending = new();
    private readonly Win32Attention attention = new(window.Handle, appId);
    private Win32Toast? toast;
    private Win32Subclass? subclass;
    private uint readyMessage, workMessage;
    private bool uninitialize, uninitializeWinRT;
    private int closing;

    internal bool Install()
    {
        readyMessage = RegisterWindowMessageW("TaskbarButtonCreated");
        workMessage = RegisterWindowMessageW("Horizon.Win32Shell.Work");
        if (readyMessage == 0 || workMessage == 0)
        {
            Log.Warning("[Windows] Shell message registration failed.");
            return false;
        }

        subclass = Win32Subclass.Install(window.Handle, Win32Subclass.Ids.Shell, "shell", OnMessage);
        if (subclass is null)
            return false;

        int hr = Win32.CoInitializeEx(0, 2); // COINIT_APARTMENTTHREADED
        uninitialize = hr >= 0;
        if (!uninitialize && hr != Win32.RPC_E_CHANGED_MODE)
        {
            Log.Warning($"[Windows] Shell COM initialization failed (0x{hr:X8}).");
            return false;
        }

        PlatformAttention.Current = new WindowAttention(this);
        hr = Win32.RoInitialize(Win32.RO_INIT_SINGLETHREADED);
        uninitializeWinRT = hr >= 0;
        if (!uninitializeWinRT && hr != Win32.RPC_E_CHANGED_MODE)
            Log.Warning($"[Windows] WinRT initialization failed (0x{hr:X8}).");
        else if (Win32Toast.TryCreate(appId, Dispatch) is { } provider)
        {
            toast = provider;
            PlatformNotifications.Register(provider);
        }
        return true;
    }

    internal static bool TryGetAppId(out string appId)
    {
        char* value = null;
        int hr = Win32.GetCurrentProcessExplicitAppUserModelID(&value);
        try
        {
            appId = hr >= 0 && value != null ? new string(value) : string.Empty;
            return appId.Length != 0;
        }
        finally
        {
            Win32.CoTaskMemFree(value);
        }
    }

    internal static void Check(int hr, string operation)
    {
        if (hr < 0)
            throw new COMException($"{operation} failed (0x{hr:X8}).", hr);
    }

    private void Dispatch(Action action)
    {
        if (Volatile.Read(ref closing) != 0)
            return;

        if (window.OnWindowThread)
        {
            action();
            return;
        }

        pending.Enqueue(action);
        if (!Win32.PostMessageW(window.Handle, workMessage, 0, 0) && Interlocked.Exchange(ref closing, 1) == 0)
        {
            pending.Clear();
            Log.Warning("[Windows] Could not dispatch shell work to the window.");
        }
    }

    private bool OnMessage(nint hwnd, uint message, nint wParam, nint lParam, out nint result)
    {
        result = 0;
        if (message == readyMessage)
            attention.TaskbarReady();
        if (message != workMessage)
            return false;

        while (Volatile.Read(ref closing) == 0 && pending.TryDequeue(out Action? action))
            action();
        return true;
    }

    public void Dispose()
    {
        Volatile.Write(ref closing, 1);
        if (PlatformAttention.Current is WindowAttention registered && ReferenceEquals(registered.Shell, this))
            PlatformAttention.Current = null;
        pending.Clear();
        toast?.Dispose();
        attention.Dispose();
        subclass?.Dispose();
        if (uninitializeWinRT)
            RoUninitialize();
        if (uninitialize)
            Win32.CoUninitialize();
    }

    private sealed class WindowAttention(Win32Shell shell) : IPlatformAttention
    {
        internal Win32Shell Shell => shell;

        public void RequestAttention(bool critical) => shell.Dispatch(() => shell.attention.RequestAttention(critical));
        public void SetBadge(string? label) => shell.Dispatch(() => shell.attention.SetBadge(label));
        public void SetProgress(AttentionProgress state, double fraction) =>
            shell.Dispatch(() => shell.attention.SetProgress(state, fraction));

        public void SetLaunchItems(IReadOnlyList<PlatformLaunchItem>? items)
        {
            PlatformLaunchItem[] snapshot = items?.ToArray() ?? [];
            shell.Dispatch(() => shell.attention.SetLaunchItems(snapshot));
        }
    }

    [LibraryImport("combase.dll")]
    private static partial void RoUninitialize();

    [LibraryImport("user32.dll", StringMarshalling = StringMarshalling.Utf16)]
    private static partial uint RegisterWindowMessageW(string name);
}
