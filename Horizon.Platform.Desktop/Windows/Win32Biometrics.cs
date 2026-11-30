using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Platform.Desktop;

[SupportedOSPlatform("windows")]
internal sealed class Win32Biometrics : IPlatformBiometrics, IDisposable
{
    private const string RuntimeClass = "Windows.Security.Credentials.UI.UserConsentVerifier";
    private static readonly Guid Statics = new("AF4F3F91-564C-4DDC-B8B5-973447627C65");
    private static readonly Guid Interop = new("39E050C3-4E74-441A-8DC0-B81104DF949C");
    private static readonly Guid VerificationOperation = new("FD596FFD-2318-558F-9DBE-D21DF43764A5");

    internal enum Availability { Available, DeviceNotPresent, NotConfiguredForUser, DisabledByPolicy, DeviceBusy }

    private readonly CancellationTokenSource lifetime = new();
    private readonly CancellationToken stopping;
    private readonly IPlatformBiometrics previous;
    private readonly Task<Availability?> availability;
    private readonly Func<string, CancellationToken, int?> verify;
    private int verifying, disposed, failed;

    internal Win32Biometrics(nint hwnd, IPlatformBiometrics previous)
        : this(previous, CheckAvailability, (reason, cancel) => Verify(hwnd, reason, cancel))
    {
    }

    internal Win32Biometrics(IPlatformBiometrics previous, Func<CancellationToken, Availability?> check,
        Func<string, CancellationToken, int?> verify, Action<string>? report = null)
    {
        this.previous = previous;
        this.verify = verify;
        stopping = lifetime.Token;
        availability = Task.Run(() =>
        {
            Availability? value = Run(check);
            if (!stopping.IsCancellationRequested)
                (report ?? (text => Win32Report.Set("hello.available", text)))(value?.ToString() ?? "Unavailable");
            return value;
        });
    }

    public bool IsAvailable => !stopping.IsCancellationRequested && Volatile.Read(ref failed) == 0 &&
        availability.IsCompletedSuccessfully && availability.Result == Availability.Available;

    public async Task<bool> AuthenticateAsync(string reason)
    {
        if (stopping.IsCancellationRequested || string.IsNullOrWhiteSpace(reason) || Interlocked.Exchange(ref verifying, 1) != 0)
            return false;
        try
        {
            await availability.ConfigureAwait(false);
            if (!IsAvailable)
                return false;
            int? result = await Task.Run(() => Run(cancel => verify(reason, cancel))).ConfigureAwait(false);
            // UserConsentVerificationResult.Verified is the only result that grants access.
            return !stopping.IsCancellationRequested && result == 0;
        }
        finally
        {
            Volatile.Write(ref verifying, 0);
        }
    }

    private T? Run<T>(Func<CancellationToken, T?> action) where T : struct
    {
        if (stopping.IsCancellationRequested)
            return null;
        try { return action(stopping); }
        catch (Exception e)
        {
            if (Interlocked.Exchange(ref failed, 1) == 0)
                Log.Warning($"[Windows] Windows Hello is unavailable for this session, {e.Message}");
            return null;
        }
    }

    private static unsafe Availability? CheckAvailability(CancellationToken cancel)
    {
        using var apartment = new Apartment();
        using var factory = Factory(Statics);
        nint operation = 0;
        Check(Win32Com.Call(factory.Pointer, 6, (nint)(&operation))); // CheckAvailabilityAsync
        int? result = Result(operation, TimeSpan.FromSeconds(5), cancel);
        return result is >= 0 and <= 4 ? (Availability)result.Value : null;
    }

    private static unsafe int? Verify(nint hwnd, string reason, CancellationToken cancel)
    {
        using var apartment = new Apartment();
        using var factory = Factory(Interop);
        Check(Win32WinRT.CreateString(reason, out nint message));
        try
        {
            Guid iid = VerificationOperation;
            nint operation = 0;
            // IUserConsentVerifierInterop derives from IInspectable and has one method in slot 6.
            var request = (delegate* unmanaged[Stdcall]<nint, nint, nint, Guid*, nint*, int>)Win32Com.Method(factory.Pointer, 6);
            Check(request(factory.Pointer, hwnd, message, &iid, &operation));
            return Result(operation, TimeSpan.FromMinutes(2), cancel);
        }
        finally { Win32WinRT.DeleteString(message); }
    }

    private static Win32ComRef Factory(Guid iid)
    {
        Check(Win32WinRT.GetActivationFactory(RuntimeClass, iid, out nint factory));
        return new Win32ComRef(factory);
    }

    private static unsafe int? Result(nint operation, TimeSpan timeout, CancellationToken cancel)
    {
        using var held = new Win32ComRef(operation);
        switch (Win32WinRT.Wait(operation, timeout, out int hr, cancel))
        {
            case Win32WinRT.AsyncStatus.Completed:
                int value = 0;
                Check(Win32Com.Call(operation, 8, (nint)(&value))); // IAsyncOperation<T>::GetResults
                return value;
            case Win32WinRT.AsyncStatus.Started:
                Win32WinRT.Cancel(operation);
                return null;
            case Win32WinRT.AsyncStatus.Error:
                Check(hr);
                return null;
            default:
                return null;
        }
    }

    private static void Check(int hr)
    {
        if (!Win32.Succeeded(hr))
            throw new InvalidOperationException($"Windows Hello returned {Win32.Hr(hr)}.");
    }

    private readonly struct Apartment : IDisposable
    {
        public Apartment() => Check(Win32.RoInitialize(Win32.RO_INIT_MULTITHREADED));
        public void Dispose() => RoUninitialize();
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;
        lifetime.Cancel();
        lifetime.Dispose();
        if (ReferenceEquals(PlatformBiometrics.Current, this))
            PlatformBiometrics.Register(previous);
    }

    [DllImport("combase.dll", ExactSpelling = true)]
    private static extern void RoUninitialize();
}
