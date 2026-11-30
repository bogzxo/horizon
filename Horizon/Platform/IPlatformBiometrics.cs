namespace Horizon.Platform;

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
}
