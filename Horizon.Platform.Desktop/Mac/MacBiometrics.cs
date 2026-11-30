using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Horizon.Logging;

namespace Horizon.Platform.Desktop;

/// <summary>
/// macOS Touch ID / device-owner authentication bridge backed by <c>LocalAuthentication.framework</c>'s <c>LAContext</c>.
/// NativeAOT-safe using <see cref="MacObjC"/>, <see cref="NativeLibrary.TryLoad"/>, and <see cref="MacBlocks"/>.
/// Falls back cleanly to <c>false</c> on CI, headless runs, or machines without authentication hardware.
/// </summary>
[SupportedOSPlatform("macos")]
internal sealed class MacBiometrics : IPlatformBiometrics
{
    private const string LocalAuthenticationFramework = "/System/Library/Frameworks/LocalAuthentication.framework/LocalAuthentication";

    // LAPolicyDeviceOwnerAuthentication tries Touch ID and provides the system password fallback.
    private const nint PolicyDeviceOwner = 2;
    private const nint UserCancel = -2, SystemCancel = -4, AppCancel = -9;

    private static readonly Lazy<bool> FrameworkLoaded =
        new(() => NativeLibrary.TryLoad(LocalAuthenticationFramework, out _));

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
                    return CanEvaluate(context);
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
    public Task<bool> AuthenticateAsync(string reason) => AuthenticateAsync(reason, CancellationToken.None);

    /// <inheritdoc />
    public async Task<bool> AuthenticateAsync(string reason, CancellationToken cancellationToken) =>
        await AuthenticateWithResultAsync(reason, cancellationToken).ConfigureAwait(false) == BiometricAuthenticationResult.Succeeded;

    /// <inheritdoc />
    public async Task<BiometricAuthenticationResult> AuthenticateWithResultAsync(string reason, CancellationToken cancellationToken)
    {
        if (!OperatingSystem.IsMacOS() || !MacBlocks.IsAvailable)
            return BiometricAuthenticationResult.Failed;

        cancellationToken.ThrowIfCancellationRequested();
        var done = new TaskCompletionSource<BiometricAuthenticationResult>(TaskCreationOptions.RunContinuationsAsynchronously);
        nint context = 0; // Assigned, invalidated and released only on the main thread.
        string localizedReason = string.IsNullOrWhiteSpace(reason) ? "Authenticate to continue" : reason;

        void Complete(BiometricAuthenticationResult result)
        {
            nint finished = context;
            context = 0;
            MacObjC.Release(finished);
            if (done.TrySetResult(result))
                Log.Info($"[Biometrics] macOS authentication result: {result}.");
            MacMain.WakeHost();
        }

        using CancellationTokenRegistration cancellation = cancellationToken.Register(() => MacMain.Run(() =>
        {
            // Invalidation can complete the block synchronously.
            nint cancelled = context;
            context = 0;
            if (cancelled != 0)
            {
                MacObjC.SendVoid(cancelled, MacObjC.Sel("invalidate"));
                MacObjC.Release(cancelled);
            }
            if (cancellationToken.IsCancellationRequested)
                done.TrySetCanceled(cancellationToken);
            MacMain.WakeHost();
        }));

        MacMain.Run(() =>
        {
            if (cancellationToken.IsCancellationRequested)
                return;

            try
            {
                context = CreateContext();
                if (context == 0 || !CanEvaluate(context))
                {
                    Complete(BiometricAuthenticationResult.Failed);
                    return;
                }

                bool started = MacBlocks.InvokeWithBoolErrorCallback(
                    (success, error) =>
                    {
                        // The NSError belongs to the callback. Copy its outcome before posting to AppKit.
                        BiometricAuthenticationResult result = ReadResult(success, error);
                        MacMain.Run(() => Complete(result));
                    },
                    onDropped: () => MacMain.Run(() => Complete(BiometricAuthenticationResult.Failed)),
                    block => MacObjC.SendVoid(
                        context, MacObjC.Sel("evaluatePolicy:localizedReason:reply:"),
                        PolicyDeviceOwner, MacObjC.NSString(localizedReason), block));
                if (!started)
                    Complete(BiometricAuthenticationResult.Failed);
            }
            catch (Exception)
            {
                Complete(BiometricAuthenticationResult.Failed);
            }
        });

        return await done.Task.WaitAsync(cancellationToken).ConfigureAwait(false);
    }

    private static BiometricAuthenticationResult ReadResult(bool success, nint error)
    {
        if (success)
            return BiometricAuthenticationResult.Succeeded;
        nint code = error == 0 ? 0 : MacObjC.SendInt(error, MacObjC.Sel("code"));
        return code is UserCancel or SystemCancel or AppCancel
            ? BiometricAuthenticationResult.Cancelled : BiometricAuthenticationResult.Failed;
    }

    private static nint CreateContext()
    {
        if (!FrameworkLoaded.Value)
            return 0;

        nint cls = MacObjC.Class("LAContext");
        return cls == 0 ? 0 : MacObjC.New(cls);
    }

    private static unsafe bool CanEvaluate(nint context)
    {
        nint error = 0;
        return MacObjC.SendBool(context, MacObjC.Sel("canEvaluatePolicy:error:"), PolicyDeviceOwner, &error);
    }
}
