namespace Horizon.Platform;

/// <summary>
/// Keeps the machine awake while work the person started runs, an agent, a build, a task in a terminal: no sleep and no
/// App Nap while anything is held. The display may still go off. Windows' power requests, a Mac's activity assertion.
/// </summary>
public interface IPlatformActivity
{
    /// <summary>
    /// Holds the machine awake until the returned object is disposed. <paramref name="reason"/> is what the system shows
    /// for it (powercfg /requests, pmset -g assertions). From any thread; holds may overlap, the machine stays awake
    /// until the last is let go.
    /// </summary>
    IDisposable Hold(string reason);
}

/// <summary>
/// Where the platform's <see cref="IPlatformActivity"/> is found. Until a platform registers one, holds do nothing and
/// the machine sleeps as it would have.
/// </summary>
public static class PlatformActivity
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformActivity current = NoopActivity.Instance;

    /// <summary>The active provider, a do-nothing one when the platform has none.</summary>
    public static IPlatformActivity Current => current;

    /// <summary>Whether a platform registered a provider of its own, so a hold does keep the machine awake.</summary>
    public static bool IsSupported => current is not NoopActivity;

    /// <summary>Holds the machine awake until the returned object is disposed, see <see cref="IPlatformActivity.Hold"/>. Never throws.</summary>
    public static IDisposable Hold(string reason)
    {
        try
        {
            return current.Hold(reason ?? string.Empty);
        }
        catch (Exception)
        {
            // Keeping awake is a courtesy, nothing that asks for it should fail because the system wouldn't
            return NoopActivity.Released.Instance;
        }
    }

    /// <summary>Replaces the active provider. Holds taken from the one before stay with it until they are let go.</summary>
    public static void Register(IPlatformActivity provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        lock (Gate)
            current = provider;
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformActivity? overrideProvider)
    {
        IPlatformActivity previous;
        lock (Gate)
        {
            previous = current;
            current = overrideProvider ?? NoopActivity.Instance;
        }

        return new TestingScope(previous);
    }

    private sealed class TestingScope(IPlatformActivity previous) : IDisposable
    {
        private IPlatformActivity? restore = previous;

        public void Dispose()
        {
            IPlatformActivity? target = Interlocked.Exchange(ref restore, null);
            if (target is null)
                return;

            lock (Gate)
                current = target;
        }
    }

    private sealed class NoopActivity : IPlatformActivity
    {
        public static readonly NoopActivity Instance = new();

        public IDisposable Hold(string reason) => Released.Instance;

        internal sealed class Released : IDisposable
        {
            public static readonly Released Instance = new();

            public void Dispose()
            {
            }
        }
    }
}
