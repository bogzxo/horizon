namespace Horizon.Platform;

/// <summary>Interruption urgency of a native OS user notification.</summary>
public enum NotificationUrgency
{
    Passive = 0,
    Active = 1,
    TimeSensitive = 2
}

/// <summary>OS notification authorization state reported by <see cref="IPlatformNotifications"/>.</summary>
public enum NotificationPermission
{
    Unavailable = 0,
    NotAsked = 1,
    Granted = 2,
    Denied = 3
}

/// <summary>Describes a native OS user notification to post via <see cref="IPlatformNotifications"/>.</summary>
public sealed record PlatformNotificationRequest(
    string Id,
    string Title,
    string Subtitle,
    string Body,
    string Category = "",
    string PrimaryActionTitle = "",
    string SecondaryActionTitle = "",
    bool TimeSensitive = false,
    string Group = "",
    NotificationUrgency Urgency = NotificationUrgency.Active,
    bool Sound = true)
{
    /// <summary>
    /// Resolves <see cref="Urgency"/> against the legacy <see cref="TimeSensitive"/> flag.
    /// An explicit non-default <see cref="Urgency"/> wins; otherwise <see cref="TimeSensitive"/> upgrades
    /// <see cref="NotificationUrgency.Active"/> to <see cref="NotificationUrgency.TimeSensitive"/>.
    /// </summary>
    public NotificationUrgency EffectiveUrgency =>
        Urgency != NotificationUrgency.Active
            ? Urgency
            : TimeSensitive
                ? NotificationUrgency.TimeSensitive
                : NotificationUrgency.Active;
}

/// <summary>A notification currently held by the system's notification center.</summary>
public sealed record PlatformDeliveredNotification(string Id, string Title, string Group);

/// <summary>Describes a user interaction with a delivered OS notification.</summary>
public sealed record PlatformNotificationAction(string NotificationId, string ActionId);

/// <summary>
/// Platform-native user notification bridge (macOS <c>UNUserNotificationCenter</c> when running in an app bundle).
/// Safe no-op where unsupported or unbundled.
/// </summary>
public interface IPlatformNotifications
{
    /// <summary>Whether native notifications can be posted in the current host environment.</summary>
    bool IsSupported { get; }

    /// <summary>Current notification authorization state.</summary>
    NotificationPermission Permission => NotificationPermission.Unavailable;

    /// <summary>Requests notification authorization from the OS when supported.</summary>
    void RequestPermission() { }

    /// <summary>Lists notifications currently held by the system's notification center.</summary>
    Task<IReadOnlyList<PlatformDeliveredNotification>> GetDeliveredAsync() =>
        Task.FromResult<IReadOnlyList<PlatformDeliveredNotification>>([]);

    /// <summary>Posts or replaces a notification identified by <see cref="PlatformNotificationRequest.Id"/>.</summary>
    void Post(PlatformNotificationRequest req);

    /// <summary>Clears any delivered or pending notification matching <paramref name="id"/>.</summary>
    void Clear(string id);

    /// <summary>Raised when the user clicks a notification or one of its action buttons.</summary>
    event Action<PlatformNotificationAction>? ActionInvoked;
}
