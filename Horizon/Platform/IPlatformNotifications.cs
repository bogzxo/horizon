namespace Horizon.Platform;

/// <summary>Describes a native OS user notification to post via <see cref="IPlatformNotifications"/>.</summary>
public sealed record PlatformNotificationRequest(
    string Id,
    string Title,
    string Subtitle,
    string Body,
    string Category = "",
    string PrimaryActionTitle = "",
    string SecondaryActionTitle = "",
    bool TimeSensitive = false);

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

    /// <summary>Posts or replaces a notification identified by <see cref="PlatformNotificationRequest.Id"/>.</summary>
    void Post(PlatformNotificationRequest req);

    /// <summary>Clears any delivered or pending notification matching <paramref name="id"/>.</summary>
    void Clear(string id);

    /// <summary>Raised when the user clicks a notification or one of its action buttons.</summary>
    event Action<PlatformNotificationAction>? ActionInvoked;
}
