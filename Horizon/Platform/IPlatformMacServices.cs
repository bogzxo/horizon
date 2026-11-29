using System.Numerics;

namespace Horizon.Platform;

/// <summary>
/// Cross-platform facade for macOS desktop integrations (recent documents, outgoing file drags, menu-bar status item,
/// share picker, native color panel, macOS Services, Continuity Camera, and App Nap activity tokens).
/// Safe no-op on non-macOS hosts.
/// </summary>
public interface IPlatformMacServices
{
    /// <summary>Whether native macOS desktop services are active on this host.</summary>
    bool IsSupported => false;

    /// <summary>Records <paramref name="path"/> in macOS Recent Documents (<c>NSDocumentController</c>).</summary>
    void NoteRecentDocument(string path);

    /// <summary>Begins a native outgoing file drag session for <paramref name="path"/>, returning true if initiated.</summary>
    bool BeginFileDrag(string path);

    /// <summary>Updates the macOS menu-bar status item badge, busy state, status line, and dynamic action menu.</summary>
    void UpdateStatusItem(string badge, bool busy, string statusLine, IReadOnlyList<(string Id, string Title)> menuActions);

    /// <summary>Raised when the user picks an action from the menu-bar status item menu.</summary>
    event Action<string>? StatusItemAction;

    /// <summary>Opens the native macOS share picker anchored at window coordinates (<paramref name="windowX"/>, <paramref name="windowY"/>).</summary>
    void ShowSharePicker(string? filePath, string? text, float windowX, float windowY);

    /// <summary>Opens the native macOS color panel seeded with <paramref name="initialRgba"/> in sRGB.</summary>
    void OpenColorPanel(Vector4 initialRgba);

    /// <summary>Raised when the user changes the colour in the native macOS color panel (sRGB RGBA).</summary>
    event Action<Vector4>? ColorPanelChanged;

    /// <summary>Raised when a macOS Services entry invokes the application with <c>(kind, payload)</c>.</summary>
    event Action<string, string>? ServiceInvoked;

    /// <summary>Raised when Continuity Camera delivers an imported image/scan written to a temporary file path.</summary>
    event Action<string>? ContinuityImageReceived;

    /// <summary>Begins an OS background-activity assertion (preventing App Nap) until the returned token is disposed.</summary>
    IDisposable? BeginBackgroundActivity(string reason);
}
