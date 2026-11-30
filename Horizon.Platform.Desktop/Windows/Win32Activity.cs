using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed unsafe partial class Win32Activity : IPlatformActivity, IDisposable
{
    private const int SystemRequired = 1;
    private readonly Lock gate = new();
    private readonly IPlatformActivity previous = PlatformActivity.Current;
    private nint request;
    private int holds;
    private bool disposed, failed;

    internal void Install()
    {
        Win32Report.Set("activity.held", false);
        PlatformActivity.Register(this);
    }

    public IDisposable Hold(string reason)
    {
        lock (gate)
        {
            if (disposed || failed)
                return new Lease(null);
            if (holds == 0 && !StartRequest(reason))
                return new Lease(null);

            holds++;
            return new Lease(this);
        }
    }

    private bool StartRequest(string reason)
    {
        fixed (char* text = string.IsNullOrWhiteSpace(reason) ? "Work is running" : reason)
        {
            var context = new ReasonContext { Version = 0, Flags = 1, SimpleReasonString = text };
            request = PowerCreateRequest(&context);
        }

        if (request == -1 || request == 0)
        {
            request = 0;
            return Fail("creating a system-required power request", Marshal.GetLastPInvokeError());
        }

        if (PowerSetRequest(request, SystemRequired) == 0)
        {
            int error = Marshal.GetLastPInvokeError();
            CloseRequest();
            return Fail("setting a system-required power request", error);
        }

        Win32Report.Set("activity.held", true);
        return true;
    }

    private void Release()
    {
        lock (gate)
        {
            if (!disposed && --holds == 0)
                EndRequest();
        }
    }

    private void EndRequest()
    {
        if (request == 0)
            return;

        if (PowerClearRequest(request, SystemRequired) == 0)
            Fail("clearing a system-required power request", Marshal.GetLastPInvokeError());
        CloseRequest();
        Win32Report.Set("activity.held", false);
    }

    private void CloseRequest()
    {
        if (CloseHandle(request) == 0)
            Fail("closing a power request", Marshal.GetLastPInvokeError());
        request = 0;
    }

    private bool Fail(string action, int error)
    {
        if (!failed)
            Log.Warning($"[Windows] Failed while {action} ({error}).");
        failed = true;
        return false;
    }

    public void Dispose()
    {
        lock (gate)
        {
            if (disposed)
                return;
            disposed = true;
            holds = 0;
            EndRequest();
            if (ReferenceEquals(PlatformActivity.Current, this))
                PlatformActivity.Register(previous);
        }
    }

    private sealed class Lease(Win32Activity? owner) : IDisposable
    {
        private Win32Activity? activity = owner;
        public void Dispose() => Interlocked.Exchange(ref activity, null)?.Release();
    }

    // REASON_CONTEXT contains a union. Include the tail of its detailed-reason alternative for the native size.
    [StructLayout(LayoutKind.Sequential)]
    private struct ReasonContext
    {
        public uint Version, Flags;
        public char* SimpleReasonString;
        private uint resourceId, stringCount;
        private nint reasonStrings;
    }

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial nint PowerCreateRequest(ReasonContext* context);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int PowerSetRequest(nint handle, int requestType);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int PowerClearRequest(nint handle, int requestType);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    private static partial int CloseHandle(nint handle);
}
