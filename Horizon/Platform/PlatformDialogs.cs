namespace Horizon.Platform;

/// <summary>
/// Global access point for native OS file dialogs and confirmation alerts (<see cref="IPlatformDialogs"/>).
/// Returns null/false safely on platforms without a registered native dialog provider.
/// </summary>
public static class PlatformDialogs
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformDialogs? current;

    /// <summary>The active platform dialogs provider, or null when unsupported.</summary>
    public static IPlatformDialogs? Current => current;

    /// <summary>Whether a native dialog provider is currently registered.</summary>
    public static bool IsSupported => current is not null;

    /// <summary>Registers the active native dialog provider (or null to clear).</summary>
    public static void Register(IPlatformDialogs? provider)
    {
        lock (Gate)
            current = provider;
    }

    /// <summary>Opens a native single-file picker, returning the chosen path or null.</summary>
    public static Task<string?> OpenFile(string title, string directory, IReadOnlyList<(string Name, string Pattern)> filter, string picked = "") =>
        current is { } provider ? provider.OpenFile(title, directory, filter, picked) : Task.FromResult<string?>(null);

    /// <summary>Opens a native multi-file picker, returning the chosen paths or null.</summary>
    public static Task<string[]?> OpenFiles(string title, string? startFolder = null, IReadOnlyList<FileFilter>? filters = null) =>
        current is { } provider ? provider.OpenFiles(title, startFolder, filters) : Task.FromResult<string[]?>(null);

    /// <summary>Opens a native folder picker, returning the chosen directory path or null.</summary>
    public static Task<string?> OpenFolder(string title, string directory) =>
        current is { } provider ? provider.OpenFolder(title, directory) : Task.FromResult<string?>(null);

    /// <summary>Opens a native save dialog, returning the chosen path or null.</summary>
    public static Task<string?> SaveFile(string title, string directory, string name, IReadOnlyList<(string Name, string Pattern)> filter) =>
        current is { } provider ? provider.SaveFile(title, directory, name, filter) : Task.FromResult<string?>(null);

    /// <summary>Opens a native confirmation alert dialog, returning true when confirmed.</summary>
    public static Task<bool> ConfirmAlert(string title, string message, string confirmLabel = "OK", string cancelLabel = "Cancel", bool critical = false) =>
        current is { } provider ? provider.ConfirmAlert(title, message, confirmLabel, cancelLabel, critical) : Task.FromResult(false);

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformDialogs? overrideProvider)
    {
        IPlatformDialogs? previous;
        lock (Gate)
        {
            previous = current;
            current = overrideProvider;
        }

        return new TestingScope(previous);
    }

    private sealed class TestingScope(IPlatformDialogs? previous) : IDisposable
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
}
