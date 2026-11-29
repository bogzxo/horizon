using System.Runtime.InteropServices;
using System.Runtime.Versioning;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS Touch ID / device-owner authentication bridge backed by <c>LocalAuthentication.framework</c>'s <c>LAContext</c>.
/// NativeAOT-safe using <see cref="MacObjC"/>, <see cref="NativeLibrary.TryLoad"/>, and <see cref="MacBlocks"/>.
/// Falls back cleanly to <c>false</c> on CI, headless runs, or machines without authentication hardware.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed unsafe class MacBiometrics : IPlatformBiometrics
{
    private const string LocalAuthenticationFramework = "/System/Library/Frameworks/LocalAuthentication.framework/LocalAuthentication";

    // LAPolicyDeviceOwnerAuthenticationWithBiometrics = 1, LAPolicyDeviceOwnerAuthentication = 2
    private const nint PolicyBiometrics = 1;
    private const nint PolicyDeviceOwner = 2;

    private static int frameworkLoaded;

    /// <inheritdoc />
    public bool IsAvailable
    {
        get
        {
            if (!OperatingSystem.IsMacOS())
                return false;

            try
            {
                using var pool = MacObjC.Pool();
                nint context = CreateContext();
                if (context == 0)
                    return false;

                try
                {
                    return CanEvaluate(context, PolicyBiometrics) || CanEvaluate(context, PolicyDeviceOwner);
                }
                finally
                {
                    MacObjC.Release(context);
                }
            }
            catch (Exception)
            {
                return false;
            }
        }
    }

    /// <inheritdoc />
    public Task<bool> AuthenticateAsync(string reason)
    {
        if (!OperatingSystem.IsMacOS() || !MacBlocks.IsAvailable)
            return Task.FromResult(false);

        var tcs = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        string localizedReason = string.IsNullOrWhiteSpace(reason) ? "Authenticate to continue" : reason;

        try
        {
            using var pool = MacObjC.Pool();
            nint context = CreateContext();
            if (context == 0)
            {
                tcs.TrySetResult(false);
                return tcs.Task;
            }

            nint policy = CanEvaluate(context, PolicyBiometrics)
                ? PolicyBiometrics
                : CanEvaluate(context, PolicyDeviceOwner) ? PolicyDeviceOwner : 0;

            if (policy == 0)
            {
                MacObjC.Release(context);
                tcs.TrySetResult(false);
                return tcs.Task;
            }

            bool started = MacBlocks.InvokeWithBoolErrorCallback(
                (success, _) =>
                {
                    try { tcs.TrySetResult(success); }
                    finally
                    {
                        MacObjC.Release(context);
                        MacMain.WakeHost();
                    }
                },
                onDropped: () =>
                {
                    try { tcs.TrySetResult(false); }
                    finally
                    {
                        MacObjC.Release(context);
                        MacMain.WakeHost();
                    }
                },
                block => MacObjC.SendVoid(
                    context,
                    MacObjC.Sel("evaluatePolicy:localizedReason:reply:"),
                    policy,
                    MacObjC.NSString(localizedReason),
                    block));

            if (!started)
            {
                MacObjC.Release(context);
                tcs.TrySetResult(false);
            }
        }
        catch (Exception)
        {
            tcs.TrySetResult(false);
            MacMain.WakeHost();
        }

        return tcs.Task;
    }

    private static nint CreateContext()
    {
        if (Interlocked.Exchange(ref frameworkLoaded, 1) == 0)
            _ = NativeLibrary.TryLoad(LocalAuthenticationFramework, out _);

        nint cls = MacObjC.Class("LAContext");
        return cls == 0 ? 0 : MacObjC.New(cls);
    }

    private static bool CanEvaluate(nint context, nint policy)
    {
        nint error = 0;
        return MacObjC.SendBool(context, MacObjC.Sel("canEvaluatePolicy:error:"), policy, &error);
    }
}
