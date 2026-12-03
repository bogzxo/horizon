namespace Horizon.Platform;

/// <summary>The outcome of a device-owner authentication prompt.</summary>
public enum BiometricAuthenticationResult
{
    Failed,
    Succeeded,
    Cancelled
}

/// <summary>
/// Platform biometric / device-owner authentication provider (macOS Touch ID via <c>LocalAuthentication</c>).
/// </summary>
public interface IPlatformBiometrics
{
    /// <summary>Whether biometric or device-owner authentication is currently available on this host.</summary>
    bool IsAvailable { get; }

    /// <summary>Prompts the user to authenticate for <paramref name="reason"/>, returning true on success.</summary>
    Task<bool> AuthenticateAsync(string reason);

    /// <summary>Prompts for authentication while the operation still needs a decision.</summary>
    Task<bool> AuthenticateAsync(string reason, CancellationToken cancellationToken) =>
        AuthenticateAsync(reason).WaitAsync(cancellationToken);

    /// <summary>Prompts for authentication and distinguishes dismissal from authentication failure.</summary>
    async Task<BiometricAuthenticationResult> AuthenticateWithResultAsync(string reason, CancellationToken cancellationToken) =>
        await AuthenticateAsync(reason, cancellationToken).ConfigureAwait(false)
            ? BiometricAuthenticationResult.Succeeded : BiometricAuthenticationResult.Failed;
}
