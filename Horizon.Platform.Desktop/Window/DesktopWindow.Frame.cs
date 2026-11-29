using System.Drawing;
using System.Numerics;
using System.Runtime.CompilerServices;

using Silk.NET.Input;
using Silk.NET.Maths;
using Silk.NET.Windowing;

using Horizon.Core;

namespace Horizon.Platform.Desktop;

// A window without the system's frame (WindowManagerConfiguration.CustomFrame), whose title bar and buttons the UI draws
// itself (TitleBar). The UI asks the window manager for what the frame would have done, minimise, maximise, close, and
// moving and resizing the window by dragging, which hands it on to here, and the thread of the window does it, the only
// one GLFW lets. On Windows the drag is handed to
// Windows, which snaps and maximises the way it does for any window (see DesktopWindow.Frame.Windows). Anywhere else it
// is followed on that thread from where the cursor is on the screen, a thousand times a second, so the window keeps up
// with the hand whatever the simulation is busy with and the cursor moving with the window doesn't throw the sums out.
public sealed partial class DesktopWindow
{
    // The least a window is dragged down to, so its own title bar and buttons are never squeezed out of it
    private static readonly Vector2D<int> MinimumSize = new(480, 320);

    /// <summary>Whether the window was made without the system's frame, and the UI is to draw a title bar of its own.</summary>
    public bool CustomFrame { get; }

    /// <summary>Whether the window fills the screen it is on (the room the taskbar leaves). Kept up on the window's thread, read from any.</summary>
    public bool IsMaximized => maximized;

    private volatile bool maximized;

    // A window without a frame that was asked to start maximised, which on Windows is done once Windows has its frame
    // (and once it is centred, which is where it comes back to)
    private readonly bool maximizeWhenMade;

    // What is being dragged, the window about or an edge of it, and where it all was when the drag started
    private enum Drag { None, Move, Resize }
    private Drag drag;
    private WindowEdges dragEdges;
    private Vector2 dragCursor;
    private Vector2D<int> dragPosition, dragSize;
    private float grabAcross, grabDown;

    /// <summary>Puts the window down to the taskbar. From any thread.</summary>
    public void Minimize() => PostToWindow(() => _window.WindowState = WindowState.Minimized);

    /// <summary>Has the window fill the screen it is on, or go back to how it was. From any thread.</summary>
    public void ToggleMaximized() => PostToWindow(() =>
    {
        // A Mac's window is zoomed (or put in the Dock, or left alone) the way the Dock setting says a double click on a caption does
        if (OperatingSystem.IsMacOS() && NativeChrome)
            ZoomWithSystem();
        else
            SetMaximized(!IsWindowMaximized());
    });

    /// <summary>Moves and resizes the window into a tiled region of its display's working area. From any thread.</summary>
    public void TileWindow(WindowTileKind kind) => PostToWindow(() => ApplyTileWindow(kind));

    private unsafe void ApplyTileWindow(WindowTileKind kind)
    {
        if (_window is null || (UsesSdl && !CanPlaceWindow))
            return;

        if (OperatingSystem.IsMacOS() && chrome is { IsInFullscreen: true })
            return;

        if (_window.WindowState == WindowState.Fullscreen)
            return;

        if (IsWindowMaximized() || _window.WindowState == WindowState.Minimized)
            SetMaximized(false);

        Rectangle<int> workArea = UsableWorkAreaOfWindow();
        if (workArea.Size.X <= 0 || workArea.Size.Y <= 0)
            return;

        Rectangle<int> target = ComputeTileBounds(workArea, kind);
        if (target.Size.X <= 0 || target.Size.Y <= 0)
            return;

        if (OperatingSystem.IsWindows())
        {
            nint hwnd = frameHandle != 0 ? frameHandle : Win32Handle;
            if (hwnd != 0)
            {
                SetWindowPos(hwnd, 0, target.Origin.X, target.Origin.Y, target.Size.X, target.Size.Y, SWP_NOZORDER | SWP_NOACTIVATE);
                maximized = IsWindowMaximized();
                UpdateDisplayScale();
                UpdateViewport();
                NoteInput();
                RequestFrames();
                return;
            }
        }

        if (UsesSdl && SdlWindow is var sdlWindow && sdlWindow != null)
        {
            var sdl = Silk.NET.SDL.SdlProvider.SDL.Value;
            sdl.SetWindowPosition(sdlWindow, target.Origin.X, target.Origin.Y);
            sdl.SetWindowSize(sdlWindow, target.Size.X, target.Size.Y);
            if (OperatingSystem.IsMacOS() && NativeChrome)
                MarkMacChromeDirty();
        }
        else
        {
            _window.Position = target.Origin;
            _window.Size = target.Size;
        }

        maximized = IsWindowMaximized();
        UpdateDisplayScale();
        UpdateViewport();
        NoteInput();
        RequestFrames();
    }

    /// <summary>Returns the usable working area of the display holding the window, excluding taskbars, menu bars, and docks.</summary>
    private unsafe Rectangle<int> UsableWorkAreaOfWindow()
    {
        if (OperatingSystem.IsWindows())
        {
            nint hwnd = frameHandle != 0 ? frameHandle : Win32Handle;
            if (hwnd != 0 && GetWindowRect(hwnd, out NativeRect rect) && WorkAreaOf(rect) is { } work)
                return new Rectangle<int>(work.Left, work.Top, work.Right - work.Left, work.Bottom - work.Top);
        }
        else if (UsesSdl && SdlWindow is var sdlWindow && sdlWindow != null)
        {
            var sdl = Silk.NET.SDL.SdlProvider.SDL.Value;
            int displayIndex = sdl.GetWindowDisplayIndex(sdlWindow);
            if (displayIndex >= 0)
            {
                Rectangle<int> usable = default;
                if (sdl.GetDisplayUsableBounds(displayIndex, &usable) == 0 && usable.Size.X > 0 && usable.Size.Y > 0)
                    return usable;
            }
        }

        return ScreenAreaOfWindow();
    }

    /// <summary>Computes the target window rectangle inside <paramref name="workArea"/> for <paramref name="kind"/>.</summary>
    internal static Rectangle<int> ComputeTileBounds(Rectangle<int> workArea, WindowTileKind kind)
    {
        int x = workArea.Origin.X;
        int y = workArea.Origin.Y;
        int width = Math.Max(0, workArea.Size.X);
        int height = Math.Max(0, workArea.Size.Y);
        if (width == 0 || height == 0)
            return new Rectangle<int>(x, y, 0, 0);

        switch (kind)
        {
            case WindowTileKind.LeftHalf:
                return new Rectangle<int>(x, y, Math.Max(1, width / 2), height);

            case WindowTileKind.RightHalf:
                {
                    int leftWidth = width / 2;
                    return new Rectangle<int>(x + leftWidth, y, Math.Max(1, width - leftWidth), height);
                }

            case WindowTileKind.TopHalf:
                return new Rectangle<int>(x, y, width, Math.Max(1, height / 2));

            case WindowTileKind.BottomHalf:
                {
                    int topHeight = height / 2;
                    return new Rectangle<int>(x, y + topHeight, width, Math.Max(1, height - topHeight));
                }

            case WindowTileKind.CenterStage:
                {
                    int stageWidth = Math.Clamp((int)MathF.Round(width * 0.80f), 1, width);
                    int stageHeight = Math.Clamp((int)MathF.Round(height * 0.86f), 1, height);
                    return new Rectangle<int>(
                        x + (width - stageWidth) / 2,
                        y + (height - stageHeight) / 2,
                        stageWidth,
                        stageHeight);
                }

            case WindowTileKind.Fill:
            default:
                return new Rectangle<int>(x, y, width, height);
        }
    }

    /// <summary>
    /// Starts moving the window with the pointer, for as long as the left button is held, the way dragging a title bar
    /// does. A maximised window comes back to its size first, under the pointer where it was grabbed. From any thread.
    /// </summary>
    public void BeginMove() => PostToWindow(StartMove);

    /// <summary>Starts dragging edges of the window with the pointer, for as long as the left button is held. From any thread.</summary>
    public void BeginResize(WindowEdges edges) => PostToWindow(() => StartResize(edges));

    /// <summary>
    /// Where the maximise button the UI draws is, in the window's pixels, empty for nowhere. On Windows 11 the pointer
    /// resting on it brings up Snap Layouts, the way it does over the system's own. The title bar keeps it up. From any thread.
    /// </summary>
    public RectangleF MaximizeButton
    {
        get => maximizeButton?.Value ?? RectangleF.Empty;
        set
        {
            if (value != MaximizeButton)
                maximizeButton = value.IsEmpty ? null : new StrongBox<RectangleF>(value);
        }
    }

    // Swapped whole, so the window's thread never reads half of one
    private volatile StrongBox<RectangleF>? maximizeButton;

    private IMouse? FrameMouse => _input is { Mice.Count: > 0 } input ? input.Mice[0] : null;

    // Where the cursor is on the screen, which is where the window is and where in it the cursor is
    private unsafe Vector2 CursorOnScreen(IMouse mouse)
    {
        if (OperatingSystem.IsMacOS() && UsesSdl)
        {
            // Moving the window invalidates the last window-relative mouse position.
            int x, y;
            Silk.NET.SDL.SdlProvider.SDL.Value.GetGlobalMouseState(&x, &y);
            return new Vector2(x, y);
        }

        return new Vector2(_window.Position.X, _window.Position.Y) + mouse.Position;
    }

    private void StartMove()
    {
        // SDL's window was moved by the desktop as the button went down, see DesktopWindow.HitTest
        if (hitTesting)
            return;

        if (SystemFrame)
        {
            SystemDrag(HTCAPTION);
            return;
        }

        // A Mac has the system drag it, with the press that is down; the tracker below is for when it can't
        if (OperatingSystem.IsMacOS() && MoveWithSystem())
            return;

        if (FrameMouse is not { } mouse || !mouse.IsButtonPressed(MouseButton.Left))
            return;

        // Grabbed at a share of the way across, so a maximised window that comes back smaller is still held where it was
        Vector2D<int> size = _window.Size;
        grabAcross = size.X > 0 ? mouse.Position.X / size.X : 0.5f;
        grabDown = mouse.Position.Y;

        if (IsWindowMaximized())
            SetMaximized(false);

        drag = Drag.Move;
        dragCursor = CursorOnScreen(mouse);
    }

    private void StartResize(WindowEdges edges)
    {
        if (hitTesting)
            return;

        if (SystemFrame && edges != WindowEdges.None && !IsWindowMaximized())
        {
            SystemDrag(HitTestOf(edges));
            return;
        }

        if (FrameMouse is not { } mouse || !mouse.IsButtonPressed(MouseButton.Left) || edges == WindowEdges.None || IsWindowMaximized())
            return;

        drag = Drag.Resize;
        dragEdges = edges;
        dragCursor = CursorOnScreen(mouse);
        dragPosition = _window.Position;
        dragSize = _window.Size;
    }

    /// <summary>Helper method to follow a drag of the window, and to keep up whether it is maximised. Thread of the window, every time it hears the system.</summary>
    private void TrackFrame()
    {
        maximized = IsWindowMaximized();

        if (drag == Drag.None || FrameMouse is not { } mouse)
            return;

        if (!mouse.IsButtonPressed(MouseButton.Left))
        {
            drag = Drag.None;
            return;
        }

        Vector2 cursor = CursorOnScreen(mouse);

        if (drag == Drag.Move)
        {
            Vector2D<int> size = _window.Size;
            var position = new Vector2D<int>((int)MathF.Round(cursor.X - grabAcross * size.X), (int)MathF.Round(cursor.Y - grabDown));
            if (position != _window.Position)
                _window.Position = position;
            return;
        }

        // An edge, the window grows or shrinks on that side and the other side stays where it is
        Vector2 moved = cursor - dragCursor;
        int left = dragPosition.X, top = dragPosition.Y, width = dragSize.X, height = dragSize.Y;

        if ((dragEdges & WindowEdges.Right) != 0)
            width = Math.Max(MinimumSize.X, dragSize.X + (int)moved.X);
        if ((dragEdges & WindowEdges.Bottom) != 0)
            height = Math.Max(MinimumSize.Y, dragSize.Y + (int)moved.Y);
        if ((dragEdges & WindowEdges.Left) != 0)
        {
            width = Math.Max(MinimumSize.X, dragSize.X - (int)moved.X);
            left = dragPosition.X + dragSize.X - width;
        }
        if ((dragEdges & WindowEdges.Top) != 0)
        {
            height = Math.Max(MinimumSize.Y, dragSize.Y - (int)moved.Y);
            top = dragPosition.Y + dragSize.Y - height;
        }

        var bounds = new Vector2D<int>(width, height);
        if (_window.Position != new Vector2D<int>(left, top))
            _window.Position = new Vector2D<int>(left, top);
        if (_window.Size != bounds)
            _window.Size = bounds;
    }

    /// <summary>
    /// Helper method to set up the frame of a window once it is made, handed to Windows there, and maximised if it was
    /// asked to start out that way. Thread of the window.
    /// </summary>
    private void SetUpFrame()
    {
        if (CustomFrame && OperatingSystem.IsWindows())
            HandFrameToWindows();
        else if (CustomFrame && UsesSdl)
            StartHitTesting();

        if (maximizeWhenMade)
            SetMaximized(true);
    }

    private bool IsWindowMaximized() => _window.WindowState == WindowState.Maximized;

    private void SetMaximized(bool maximize) =>
        _window.WindowState = maximize ? WindowState.Maximized : WindowState.Normal;
}
