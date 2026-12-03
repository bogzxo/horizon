using System.Numerics;

namespace Horizon.Platform;

/// <summary>
/// Global access point for <see cref="IPlatformMacServices"/>. Defaults to a safe no-op implementation on Windows,
/// Linux, and headless runs until <c>DesktopHost</c> registers the macOS native bridge.
/// </summary>
public static class PlatformMacServices
{
    private static readonly Lock Gate = new();
    private static volatile IPlatformMacServices current = NoopMacServices.Instance;

    /// <summary>The active macOS services provider.</summary>
    public static IPlatformMacServices Current => current;

    /// <summary>Whether native macOS services are supported on the active host.</summary>
    public static bool IsSupported => current.IsSupported;

    /// <summary>Raised when the user picks an action from the menu-bar status item menu.</summary>
    public static event Action<string>? StatusItemAction;

    /// <summary>Raised when the native color panel emits an updated sRGB RGBA colour.</summary>
    public static event Action<Vector4>? ColorPanelChanged;

    /// <summary>Raised when a macOS Services entry invokes the app with <c>(kind, payload)</c>.</summary>
    public static event Action<string, string>? ServiceInvoked;

    /// <summary>Raised when Continuity Camera delivers a temporary PNG/TIFF/PDF path.</summary>
    public static event Action<string>? ContinuityImageReceived;

    /// <summary>Records <paramref name="path"/> in macOS Recent Documents.</summary>
    public static void NoteRecentDocument(string path) => current.NoteRecentDocument(path);

    /// <summary>Begins a native outgoing file drag session for <paramref name="path"/>.</summary>
    public static bool BeginFileDrag(string path) => current.BeginFileDrag(path);

    /// <summary>Updates the macOS menu-bar status item badge, busy state, status line, and menu actions.</summary>
    public static void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions) =>
        current.UpdateStatusItem(badge, busy, statusLine, menuActions);

    /// <summary>Opens the native macOS share picker anchored at window coordinates.</summary>
    public static void ShowSharePicker(string? filePath, string? text, float windowX, float windowY) =>
        current.ShowSharePicker(filePath, text, windowX, windowY);

    /// <summary>Opens the native macOS color panel seeded with <paramref name="initialRgba"/>.</summary>
    public static void OpenColorPanel(Vector4 initialRgba) => current.OpenColorPanel(initialRgba);

    /// <summary>Begins an App Nap prevention activity token until disposed.</summary>
    public static IDisposable? BeginBackgroundActivity(string reason) => current.BeginBackgroundActivity(reason);

    public static bool RevealInFinder(IReadOnlyList<string> paths) => current.RevealInFinder(paths);

    public static bool ToggleQuickLook(string path) => current.ToggleQuickLook(path);

    public static long? PasteboardChangeCount => current.PasteboardChangeCount;

    public static T? InvokeOnMain<T>(Func<T> work) => current.InvokeOnMain(work);

    /// <summary>Replaces the active provider and forwards its events.</summary>
    public static void Register(IPlatformMacServices provider)
    {
        ArgumentNullException.ThrowIfNull(provider);
        Swap(provider);
    }

    /// <summary>Temporarily replaces <see cref="Current"/> for unit tests and restores the previous provider on dispose.</summary>
    internal static IDisposable UseForTesting(IPlatformMacServices? overrideProvider)
    {
        IPlatformMacServices previous = Swap(overrideProvider ?? NoopMacServices.Instance);
        return new TestingScope(previous);
    }

    private static IPlatformMacServices Swap(IPlatformMacServices next)
    {
        lock (Gate)
        {
            IPlatformMacServices previous = current;
            if (ReferenceEquals(previous, next))
                return previous;

            previous.StatusItemAction -= OnStatusItemAction;
            previous.ColorPanelChanged -= OnColorPanelChanged;
            previous.ServiceInvoked -= OnServiceInvoked;
            previous.ContinuityImageReceived -= OnContinuityImageReceived;

            current = next;

            next.StatusItemAction += OnStatusItemAction;
            next.ColorPanelChanged += OnColorPanelChanged;
            next.ServiceInvoked += OnServiceInvoked;
            next.ContinuityImageReceived += OnContinuityImageReceived;
            return previous;
        }
    }

    private static void OnStatusItemAction(string id) => StatusItemAction?.Invoke(id);
    private static void OnColorPanelChanged(Vector4 color) => ColorPanelChanged?.Invoke(color);
    private static void OnServiceInvoked(string kind, string payload) => ServiceInvoked?.Invoke(kind, payload);
    private static void OnContinuityImageReceived(string path) => ContinuityImageReceived?.Invoke(path);

    private sealed class TestingScope(IPlatformMacServices previous) : IDisposable
    {
        private IPlatformMacServices? restore = previous;

        public void Dispose()
        {
            IPlatformMacServices? target = Interlocked.Exchange(ref restore, null);
            if (target is not null)
                Swap(target);
        }
    }

    private sealed class NoopMacServices : IPlatformMacServices
    {
        public static readonly NoopMacServices Instance = new();
        public bool IsSupported => false;
        public void NoteRecentDocument(string path) { }
        public bool BeginFileDrag(string path) => false;
        public void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions) { }
        public void ShowSharePicker(string? filePath, string? text, float windowX, float windowY) { }
        public void OpenColorPanel(Vector4 initialRgba) { }
        public IDisposable? BeginBackgroundActivity(string reason) => null;

        public event Action<string>? StatusItemAction { add { } remove { } }
        public event Action<Vector4>? ColorPanelChanged { add { } remove { } }
        public event Action<string, string>? ServiceInvoked { add { } remove { } }
        public event Action<string>? ContinuityImageReceived { add { } remove { } }
    }
}
