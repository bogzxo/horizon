namespace Horizon.Platform;

/// <summary>
/// Global access point for the active <see cref="IPlatformBiometrics"/> implementation.
/// Defaults to an unavailable no-op provider on unsupported or headless platforms.
/// </summary>
public static class PlatformBiometrics
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformBiometrics current = NoopBiometrics.Instance;

    /// <summary>The active biometrics provider.</summary>
    public static IPlatformBiometrics Current => current;

    /// <summary>Whether biometric / device-owner authentication is available.</summary>
    public static bool IsAvailable => current.IsAvailable;

    /// <summary>Prompts the user to authenticate for <paramref name="reason"/>, returning true on success.</summary>
    public static Task<bool> AuthenticateAsync(string reason) => current.AuthenticateAsync(reason);

    /// <summary>Replaces the active biometrics provider.</summary>
    public static void Register(IPlatformBiometrics provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        lock (Gate)
            current = provider;
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformBiometrics? overrideProvider)
    {
        IPlatformBiometrics previous;
        lock (Gate)
        {
            previous = current;
            current = overrideProvider ?? NoopBiometrics.Instance;
        }

        return new TestingScope(previous);
    }

    private sealed class TestingScope(IPlatformBiometrics previous) : IDisposable
    {
        private int disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref disposed, 1) != 0)
                return;

            lock (Gate)
                current = previous;
        }
    }

    private sealed class NoopBiometrics : IPlatformBiometrics
    {
        public static readonly NoopBiometrics Instance = new();
        public bool IsAvailable => false;
        public Task<bool> AuthenticateAsync(string reason) => Task.FromResult(false);
    }
}
