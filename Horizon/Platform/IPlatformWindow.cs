using System.Drawing;

using Horizon.Core;

namespace Horizon.Platform;

/// <summary>
/// The window a desktop platform shows the game in, what the engine and the UI ask of it. Engine and BCL types only,
/// the native handle belongs on the platform's own concrete class. Everything is from any thread and done on the
/// platform's thread when it gets there, unless it says otherwise. A host without a window (a phone) has none of these
/// and says so in <see cref="IPlatformHost.Window"/> being null.
/// </summary>
public interface IPlatformWindow
{
    /// <summary>Changes what the title bar says.</summary>
    void SetTitle(string title);

    /// <summary>Whether the window fills the screen it is on (the room the taskbar leaves). From any thread.</summary>
    bool IsMaximized { get; }

    /// <summary>Whether the window is fullscreen, including fullscreen entered through the system. From any thread.</summary>
    bool IsFullscreen => false;

    /// <summary>Whether the window is being resized in the system's live sizing loop. Read from any thread.</summary>
    bool IsResizing => false;

    /// <summary>Puts the window down to the taskbar.</summary>
    void Minimize();

    /// <summary>Has the window fill the screen it is on, or go back to how it was.</summary>
    void ToggleMaximized();

    /// <summary>Starts moving the window with the pointer, for as long as the left button is held.</summary>
    void BeginMove();

    /// <summary>Starts dragging edges of the window with the pointer, for as long as the left button is held.</summary>
    void BeginResize(WindowEdges edges);

    /// <summary>Where the maximise button the UI draws is, in the window's pixels, empty for nowhere.</summary>
    RectangleF MaximizeButton { get; set; }

    /// <summary>Where the title bar the UI draws is and what on it isn't the bar, in the window's pixels.</summary>
    void SetDragArea(RectangleF bar, ReadOnlySpan<RectangleF> holes);

    /// <summary>Clips a window without the system's frame to rounded corners, in logical display units.</summary>
    void SetCornerRadius(float radius);

    /// <summary>Registers a key heard whatever window is in front, its id or -1 where there are no such keys.</summary>
    int RegisterHotKey(string shortcut);

    /// <summary>Lets go of a key registered with <see cref="RegisterHotKey"/>.</summary>
    void UnregisterHotKey(int id);

    /// <summary>Whether a registered key was pressed since it was last asked, once a press.</summary>
    bool TakeHotKey(int id);

    /// <summary>Whether the window is down from the top of the screen, as far as the last slide went.</summary>
    bool IsDropped { get; }

    /// <summary>The window slid down from the top of the screen, or back up out of sight, in so many seconds.</summary>
    void Drop(bool down, float share, float seconds);

    /// <summary>The window shown, back from the taskbar if it was down there, and in front.</summary>
    void BringToFront();

    /// <summary>
    /// The window taken off the screen and the taskbar while the program goes on, for one that stays running between
    /// uses and comes back with BringToFront. Nothing where a window can't be hidden.
    /// </summary>
    void Hide() { }

    /// <summary>The window's thread out of its wait on the system, to look again at how long it may wait. From any thread.</summary>
    void WakeWindowThread() { }

    /// <summary>
    /// A frame was presented in the window, for one brought back from hiding that stays covered until there is a picture
    /// in it (BringToFront). The thread that draws, after every frame.
    /// </summary>
    void FramePresented() { }

    /// <summary>
    /// Shows a window that was made hidden, once there's a picture in it. Platform thread, nothing for one that was
    /// shown all along.
    /// </summary>
    void Show();

    /// <summary>Makes the window fullscreen or the size it was given. Platform thread, the engine waits for it.</summary>
    void ApplyDisplay(DisplaySettings settings);

    /// <summary>
    /// Whether the system draws the window's frame controls (a Mac's traffic lights) over the UI's own title bar, which then
    /// leaves room for them (<see cref="FrameInsets"/>) and draws no minimise, maximise and close, and leaves moving, resizing
    /// and zooming the window to the system. From any thread.
    /// </summary>
    bool NativeChrome => false;

    /// <summary>What the system's frame controls cover of the window's top left corner, in the window's pixels, nothing when there are none or in fullscreen. From any thread.</summary>
    PlatformFrameInsets FrameInsets => default;

    /// <summary>Tells the window how tall the UI's title bar is (in the window's pixels), for the system's frame controls to be centred in it. From any thread.</summary>
    void SetTitleBarHeight(float pixels) { }

    /// <summary>Associates the window with the document file at <paramref name="path"/> (macOS proxy path menu), or clears it when null or empty. From any thread.</summary>
    void SetRepresentedFile(string? path) { }

    /// <summary>Marks whether the window's active document has unsaved changes (macOS close-button edited dot). From any thread.</summary>
    void SetDocumentEdited(bool edited) { }

    /// <summary>Moves and resizes the window into a tiled region of its display's working area. From any thread.</summary>
    void TileWindow(WindowTileKind kind) { }

    /// <summary>The HDR/EDR state, luminance headroom, SDR white level, and color gamut of the display holding this window. From any thread.</summary>
    DisplayColorInfo ColorInfo => DisplayColorInfo.Sdr;

    /// <summary>Enables or disables extended dynamic range (HDR/EDR) content presentation for this window. From any thread.</summary>
    void SetHdrContentEnabled(bool enabled) { }

    /// <summary>
    /// What the screen holding this window can do: its refresh rate, the least it can drop to, and whether it varies.
    /// <see cref="DisplayTimingInfo.Unknown"/> where the platform can't say. From any thread.
    /// </summary>
    DisplayTimingInfo TimingInfo => DisplayTimingInfo.Unknown;

    /// <summary>
    /// Blocks the render thread until the next refresh of the window's screen, or until <paramref name="timeoutMs"/>
    /// passes. True when a refresh came; false when there is no display clock or the wait timed out.
    /// <paramref name="targetTicks"/> is when that refresh reaches the screen, in <see cref="System.Diagnostics.Stopwatch"/>
    /// ticks, 0 when unknown. A provider never returns early: one that cannot wait on the display (no clock, the
    /// display off, the output gone) sleeps out the timeout itself and returns false, so a render loop calling it can't
    /// spin. The default, for a host with no display clock, returns false at once, and callers check
    /// <see cref="HasVsyncSignal"/> before relying on it. Render thread.
    /// </summary>
    bool WaitForVsync(int timeoutMs, out long targetTicks)
    {
        targetTicks = 0;
        return false;
    }

    /// <summary>Whether <see cref="WaitForVsync"/> waits on a real display clock. False for the default. From any thread.</summary>
    bool HasVsyncSignal => false;

    /// <summary>
    /// How often frames will come, 0 for none. A hint that lets a variable-rate screen lower its own refresh; a
    /// fixed-rate screen ignores it. From any thread.
    /// </summary>
    void SetPreferredFrameRate(double framesPerSecond) { }

    /// <summary>
    /// How the system's own frame is drawn around a window whose title bar the UI draws (Windows 11's border and dark
    /// frame). Nothing where the system draws no such frame, a Mac. From any thread.
    /// </summary>
    void SetFrameAppearance(PlatformFrameAppearance appearance) { }
}

/// <summary>
/// Regions of a display's usable working area that a desktop window can be tiled into via
/// <see cref="IPlatformWindow.TileWindow"/>.
/// </summary>
public enum WindowTileKind
{
    /// <summary>The left half of the working area at full height.</summary>
    LeftHalf,

    /// <summary>The right half of the working area at full height.</summary>
    RightHalf,

    /// <summary>The top half of the working area at full width.</summary>
    TopHalf,

    /// <summary>The bottom half of the working area at full width.</summary>
    BottomHalf,

    /// <summary>A centred window covering 80% of the working area width and 86% of its height.</summary>
    CenterStage,

    /// <summary>The entire usable working area without entering the maximized window state.</summary>
    Fill
}

/// <summary>
/// The room the system's frame controls take of the window (<see cref="IPlatformWindow.FrameInsets"/>), in the window's pixels.
/// </summary>
/// <param name="Leading">How far from the left edge of the window the title bar's own things have to start, 0 for none.</param>
/// <param name="Height">How tall the system's own title bar is, 0 for none.</param>
/// <param name="Trailing">How far from the right edge the title bar's own things have to stop, to keep clear of the window's rounded corner (the margin the lights have on the left), 0 for none.</param>
/// <param name="Exact">
/// Whether the UI's bar is to be exactly <paramref name="Height"/> tall rather than at least that: a Mac in full screen, where
/// the system's own bar slides down over the UI's with a shadow of its own height, and the two line up.
/// </param>
public readonly record struct PlatformFrameInsets(float Leading, float Height, float Trailing = 0.0f, bool Exact = false);
