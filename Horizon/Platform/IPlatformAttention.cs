namespace Horizon.Platform;

/// <summary>What a progress bar on the program's button shows: Windows' taskbar button, a Mac's Dock tile.</summary>
public enum AttentionProgress
{
    /// <summary>No bar.</summary>
    None,

    /// <summary>A bar that moves without saying how far, for work of no known length.</summary>
    Indeterminate,

    /// <summary>A bar filled to the fraction given, in the system's usual colour.</summary>
    Normal,

    /// <summary>A bar in the colour that says something failed.</summary>
    Error,

    /// <summary>A bar in the colour that says the work is waiting, on the person or anything else.</summary>
    Paused,
}

/// <summary>
/// An entry that starts the program with arguments, a Windows jump list's task or recent item. Unlike a
/// <see cref="PlatformMenuItem"/> it carries no callback, the system runs it as a command line, often with the program
/// not running at all.
/// </summary>
/// <param name="Title">What the entry says.</param>
/// <param name="Arguments">The command line the program is started with (or handed, when it runs already).</param>
/// <param name="Group">The heading the entry goes under, empty for the system's own list of tasks.</param>
/// <param name="IconPath">A file holding the entry's icon, null for the program's own.</param>
public sealed record PlatformLaunchItem(string Title, string Arguments, string Group = "", string? IconPath = null);

/// <summary>
/// How a program asks for the person's eye while another one has the screen: a Mac's Dock icon bounces and carries a badge.
/// Where there is none (everywhere but a Mac) <see cref="PlatformAttention.Current"/> is null. Every call is from any thread
/// and does nothing while the program is the active one.
/// </summary>
public interface IPlatformAttention
{
    /// <summary>Has the icon bounce once (<paramref name="critical"/> false) or until the program is looked at (true), only when the program isn't active.</summary>
    void RequestAttention(bool critical);

    /// <summary>Puts a short text on the icon, null or empty takes it off (a count of what waits).</summary>
    void SetBadge(string? label);

    /// <summary>Sets the items shown in the application's Dock context menu, or clears them when null or empty. From any thread.</summary>
    void SetDockMenu(IReadOnlyList<PlatformMenuItem>? items) { }

    /// <summary>
    /// Shows a progress bar on the program's button, <paramref name="fraction"/> from 0 to 1 for
    /// <see cref="AttentionProgress.Normal"/>, <see cref="AttentionProgress.Error"/> and
    /// <see cref="AttentionProgress.Paused"/>, and ignored for the others. From any thread; does nothing where there is
    /// no such bar.
    /// </summary>
    void SetProgress(AttentionProgress state, double fraction = 0.0) { }

    /// <summary>
    /// Sets the entries that start the program with arguments (a Windows jump list), or clears them when null or empty.
    /// From any thread; does nothing where there is no such list.
    /// </summary>
    void SetLaunchItems(IReadOnlyList<PlatformLaunchItem>? items) { }
}

/// <summary>Where a platform's <see cref="IPlatformAttention"/> is found, set by the platform's own assembly as it loads.</summary>
public static class PlatformAttention
{
    /// <summary>The platform's way to ask for attention, null where it has none.</summary>
    public static IPlatformAttention? Current { get; set; }
}
