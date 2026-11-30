namespace Horizon.Platform;

/// <summary>
/// Global access point for the active <see cref="IPlatformNotifications"/> implementation.
/// Defaults to a safe no-op implementation until a platform host registers its provider.
/// </summary>
public static class PlatformNotifications
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformNotifications current = NoopNotifications.Instance;

    /// <summary>The active platform notifications provider.</summary>
    public static IPlatformNotifications Current => current;

    /// <summary>Whether native notifications are supported by the active host.</summary>
    public static bool IsSupported => current.IsSupported;

    /// <summary>Current notification permission reported by the active host.</summary>
    public static NotificationPermission Permission => current.Permission;

    /// <summary>Requests notification permission from the active host when supported.</summary>
    public static void RequestPermission() => current.RequestPermission();

    /// <summary>Raised when the user clicks a notification or one of its action buttons.</summary>
    public static event Action<PlatformNotificationAction>? ActionInvoked;

    /// <summary>Posts a notification through the active provider.</summary>
    public static void Post(PlatformNotificationRequest req)
    {
        ArgumentNullException.ThrowIfNull(req);
        current.Post(req);
    }

    /// <summary>Clears a pending or delivered notification through the active provider.</summary>
    public static void Clear(string id)
    {
        if (!string.IsNullOrEmpty(id))
            current.Clear(id);
    }

    /// <summary>Replaces the active notification provider and forwards its <see cref="IPlatformNotifications.ActionInvoked"/> event.</summary>
    public static void Register(IPlatformNotifications provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        Swap(provider);
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformNotifications? overrideProvider)
    {
        IPlatformNotifications previous = Swap(overrideProvider ?? NoopNotifications.Instance);
        return new TestingScope(previous);
    }

    private static IPlatformNotifications Swap(IPlatformNotifications next)
    {
        lock (Gate)
        {
            IPlatformNotifications previous = current;
            if (ReferenceEquals(previous, next))
                return previous;

            previous.ActionInvoked -= OnActionInvoked;
            current = next;
            next.ActionInvoked += OnActionInvoked;
            return previous;
        }
    }

    private static void OnActionInvoked(PlatformNotificationAction action) => ActionInvoked?.Invoke(action);

    private sealed class TestingScope(IPlatformNotifications previous) : IDisposable
    {
        private IPlatformNotifications? restore = previous;

        public void Dispose()
        {
            IPlatformNotifications? target = Interlocked.Exchange(ref restore, null);
            if (target is not null)
                Swap(target);
        }
    }

    private sealed class NoopNotifications : IPlatformNotifications
    {
        public static readonly NoopNotifications Instance = new();
        public bool IsSupported => false;
        public void Post(PlatformNotificationRequest req) { }
        public void Clear(string id) { }
        public event Action<PlatformNotificationAction>? ActionInvoked
        {
            add { }
            remove { }
        }
    }
}
