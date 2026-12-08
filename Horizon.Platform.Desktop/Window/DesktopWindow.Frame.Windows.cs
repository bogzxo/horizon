using System.Drawing;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;

using Silk.NET.Windowing;

using Horizon.Core;

namespace Horizon.Platform.Desktop;

// A window without a frame on Windows has its moving, resizing and maximising done by Windows itself, the same as a
// window with the system's frame. Only then does it get what Windows does with a title bar, drag it to the top of the
// screen and it maximises, to a side and it takes half, the snap bar of Windows 11 comes down while it is dragged,
// a maximised one dragged down comes back under the pointer, and Snap Layouts comes up over the maximise button the UI
// draws (see MaximizeButton). Windows only does any of it for a window it thinks
// has a frame, so the window gets the styles of one (a caption, a sizing border, the buttons) and the frame is taken
// away again in WM_NCCALCSIZE. The empty parts of the title bar hit-test as the system caption, so Windows handles
// moving, double-clicking, and the system menu.
public sealed partial class DesktopWindow
{
    // What the window is told it is, on top of the WS_POPUP of GLFW's undecorated window
    private const long FRAME_STYLES = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;

    // The window, the procedure GLFW gave it that everything this one doesn't want goes on to, and this one, held on
    // to so the collector leaves it be while Windows has a pointer to it
    private nint frameHandle, glfwProcedure;
    private WindowProcedure? frameProcedure;
    private bool handlingDpiChange;
    private bool inSizeMove;
    private volatile bool windowsResizing;

    bool IPlatformWindow.IsResizing => windowsResizing;

    private delegate nint WindowProcedure(nint window, uint message, nint wParam, nint lParam);

    // Whether Windows does the frame, a frameless window on Windows once it is set up
    private bool SystemFrame => frameHandle != 0;

    /// <summary>
    /// Helper method to hand the frame of a frameless window to Windows, its procedure in front of GLFW's and the styles
    /// of a window with a frame. Thread of the window, once it is made and before it is shown.
    /// </summary>
    [SupportedOSPlatform("windows")]
    private void HandFrameToWindows()
    {
        if (_window.Native?.Win32 is not { } win32 || win32.Hwnd == 0)
            return;

        frameHandle = win32.Hwnd;
        frameProcedure = FrameProcedure;
        glfwProcedure = SetWindowLongPtr(frameHandle, GWLP_WNDPROC, Marshal.GetFunctionPointerForDelegate(frameProcedure));
        AddFrameStyles();
        RefreshDisplayColor();
    }

    /// <summary>
    /// Helper method to give the window the styles of one with a frame (again, going fullscreen and back has GLFW put
    /// back the styles it thinks the window has). Thread of the window.
    /// </summary>
    private void AddFrameStyles()
    {
        if (!SystemFrame)
            return;

        nint style = GetWindowLongPtr(frameHandle, GWL_STYLE);
        if ((style & FRAME_STYLES) == FRAME_STYLES)
            return;

        SetWindowLongPtr(frameHandle, GWL_STYLE, style | (nint)FRAME_STYLES);
        SetWindowPos(frameHandle, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }

    /// <summary>Helper method to give the window GLFW's procedure back before it is gone.</summary>
    private void ReleaseFrame()
    {
        if (!SystemFrame)
            return;

        SetWindowLongPtr(frameHandle, GWLP_WNDPROC, glfwProcedure);
        frameHandle = 0;
    }

    /// <summary>
    /// Helper method to have Windows drag the window by its caption or an edge (a hit test code), for as long as the
    /// button is held. Thread of the window, which sits in Windows' move loop until it is let go. Frames are drawn on
    /// their own thread meanwhile, only what is posted to this one waits for the drag to end.
    /// </summary>
    private void SystemDrag(int hit)
    {
        // Let go of already (a click quicker than the tick that heard it), and Windows would start a drag nobody is doing
        int button = GetSystemMetrics(SM_SWAPBUTTON) != 0 ? VK_RBUTTON : VK_LBUTTON;
        if (GetAsyncKeyState(button) >= 0 || !GetCursorPos(out NativePoint cursor))
            return;

        // GLFW captured the mouse for the press, and Windows doesn't start a drag for a window that has it
        ReleaseCapture();
        SendMessage(frameHandle, WM_NCLBUTTONDOWN, hit, PackPoint(cursor.X, cursor.Y));

        // The move loop ate the release, so GLFW still has the button down. It's told the button came up, and where the
        // pointer is now that the window moved under it
        if (GetCursorPos(out cursor) && ScreenToClient(frameHandle, ref cursor))
        {
            nint at = PackPoint(cursor.X, cursor.Y);
            PostMessage(frameHandle, WM_MOUSEMOVE, 0, at);
            PostMessage(frameHandle, WM_LBUTTONUP, 0, at);
        }
    }

    // The hit test codes of the edges and corners, which is how Windows is told what to size the window by
    private static int HitTestOf(WindowEdges edges) => edges switch
    {
        WindowEdges.Left => HTLEFT,
        WindowEdges.Right => HTRIGHT,
        WindowEdges.Top => HTTOP,
        WindowEdges.Bottom => HTBOTTOM,
        WindowEdges.Left | WindowEdges.Top => HTTOPLEFT,
        WindowEdges.Right | WindowEdges.Top => HTTOPRIGHT,
        WindowEdges.Left | WindowEdges.Bottom => HTBOTTOMLEFT,
        WindowEdges.Right | WindowEdges.Bottom => HTBOTTOMRIGHT,
        _ => HTCAPTION
    };

    [SupportedOSPlatform("windows")]
    private unsafe nint FrameProcedure(nint window, uint message, nint wParam, nint lParam)
    {
        switch (message)
        {
            // Keep the title bar in the client area. A maximised client covers the work area and leaves the taskbar visible.
            case WM_NCCALCSIZE:
                if (lParam != 0 && !IsFullscreen())
                {
                    var proposed = (NativeRect*)lParam;
                    if (IsZoomed(window))
                    {
                        if (WorkAreaOf(*proposed) is { } work)
                            *proposed = work;
                    }
                    else if (HasInsetFrame(window))
                    {
                        NativeRect original = *proposed;
                        DefWindowProc(window, message, wParam, lParam);
                        *proposed = ToNative(InsetClient(ToRectangle(original), ToRectangle(*proposed)));
                    }
                }
                return 0;

            // Keep the native tracking rules for each monitor, with room for the application's title bar and buttons.
            case WM_GETMINMAXINFO:
                {
                    nint result = DefWindowProc(window, message, wParam, lParam);
                    var info = (MinMaxInfo*)lParam;
                    float scale = ScalesToDisplay ? displayScale : 1.0f;
                    info->MinTrackSize = new NativePoint { X = (int)MathF.Ceiling(MinimumSize.X * scale), Y = (int)MathF.Ceiling(MinimumSize.Y * scale) };
                    return result;
                }

            // Going to a screen scaled differently. A window that follows the scale is resized by it so it looks the same
            // size there (Windows works the new size out itself when it's left to, which returning false here does),
            // and either way the UI is told so it draws at the new scale. GLFW hears it too, for its content scale
            case WM_GETDPISCALEDSIZE when ScalesToDisplay:
                return 0;

            case WM_DPICHANGED:
                {
                    // Update display scale from wParam BEFORE SetWindowPos so WM_GETMINMAXINFO and WM_SIZE see the new scale.
                    float dpiScale = ScaleFromDpiWParam(wParam);
                    if (dpiScale > 0.0f)
                        ApplyDisplayScale(dpiScale);

                    if (ScalesToDisplay && lParam != 0 && !handlingDpiChange)
                    {
                        var suggested = (NativeRect*)lParam;
                        float scale = ScalesToDisplay ? displayScale : 1.0f;
                        int minW = (int)MathF.Ceiling(MinimumSize.X * scale);
                        int minH = (int)MathF.Ceiling(MinimumSize.Y * scale);
                        bool canApply = TryComputeDpiSuggestedRect(
                            suggested->Left, suggested->Top, suggested->Right, suggested->Bottom,
                            minW, minH,
                            IsZoomed(window), IsIconic(window), IsFullscreen(),
                            handlingDpiChange,
                            out int x, out int y, out int width, out int height);

                        if (canApply && (!GetWindowRect(window, out NativeRect current) ||
                            current.Left != x || current.Top != y ||
                            (current.Right - current.Left) != width || (current.Bottom - current.Top) != height))
                        {
                            handlingDpiChange = true;
                            try
                            {
                                SetWindowPos(window, 0, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
                            }
                            finally
                            {
                                handlingDpiChange = false;
                            }
                        }
                    }

                    nint result = CallWindowProc(glfwProcedure, window, message, wParam, lParam);
                    UpdateDisplayScale();
                    return result;
                }

            // The move loop has the mouse and the window hears none of it, so an application gone quiet is woken to lay
            // itself out for every size the window is dragged through
            case WM_SIZE:
                if (inSizeMove && wParam == SIZE_RESTORED)
                    windowsResizing = true;
                // GLFW publishes the size from its callbacks. Wake the simulation once that size is visible.
                nint sized = CallWindowProc(glfwProcedure, window, message, wParam, lParam);
                NoteInput();
                return sized;

            case WM_ENTERSIZEMOVE:
                inSizeMove = true;
                break;

            case WM_EXITSIZEMOVE:
                inSizeMove = false;
                if (windowsResizing)
                {
                    windowsResizing = false;
                    Publish(resized: true);
                    RequestFrames();
                }
                break;

            case WM_DISPLAYCHANGE:
                RefreshDisplayColor();
                break;

            case WM_MOVE:
            case WM_WINDOWPOSCHANGED:
                if (message == WM_WINDOWPOSCHANGED)
                    ClipMaximised(window);
                CheckWindowsMonitorColorChange(window);
                break;

            // The UI's maximise button is the frame's as far as Windows knows, which is what has Snap Layouts come up
            // over it. That makes the pointer over it the frame's as well, which GLFW never hears of, so it is told
            // the pointer moved there and the button went down and up there itself, and the UI's button works the same
            case WM_NCHITTEST:
                return WindowsHitTest(window, lParam);

            case WM_SYSCHAR when windowsCaption && wParam == VK_SPACE && !IsFullscreen():
            case Win32.WM_SYSCOMMAND when windowsCaption && ShouldForwardKeyMenu(wParam, lParam) && !IsFullscreen():
                // GLFW suppresses the menu command. Let Windows handle Alt+Space and run its system menu loop,
                // while leaving bare Alt and F10 (lParam == 0) suppressed so Step Over (F10) and in-app menus work.
                return DefWindowProc(window, message, wParam, lParam);

            case WM_INITMENUPOPUP when Win32.HiWord(lParam) != 0:
                Win32Report.Increment("chrome.system_menu_shown");
                break;

            case WM_NCMOUSEMOVE when wParam == HTMAXBUTTON:
                ToClient(window, WM_MOUSEMOVE, 0, lParam);
                break;

            case WM_NCLBUTTONDOWN or WM_NCLBUTTONDBLCLK when wParam == HTMAXBUTTON:
                ToClient(window, WM_LBUTTONDOWN, MK_LBUTTON, lParam);
                return 0;

            case WM_NCLBUTTONUP when wParam == HTMAXBUTTON:
                ToClient(window, WM_LBUTTONUP, 0, lParam);
                return 0;

            case WM_NCRBUTTONDOWN or WM_NCRBUTTONDBLCLK when wParam == HTMAXBUTTON:
                ToClient(window, WM_RBUTTONDOWN, MK_RBUTTON, lParam);
                return 0;

            case WM_NCRBUTTONUP when wParam == HTMAXBUTTON:
                ToClient(window, WM_RBUTTONUP, 0, lParam);
                Win32Report.Increment("chrome.max_right_clicks");
                return 0;

            case WM_NCRBUTTONUP when windowsCaption && wParam == HTCAPTION:
                return DefWindowProc(window, message, wParam, lParam);

            // A key registered for everywhere (DesktopWindow.Quake)
            case WM_HOTKEY:
                HotKeyHeard((int)wParam);
                return 0;
        }

        return CallWindowProc(glfwProcedure, window, message, wParam, lParam);
    }

    /// <summary>Helper method to hand GLFW a message about the pointer over the frame as one about the inside of the window.</summary>
    private void ToClient(nint window, uint message, nint wParam, nint lParam)
    {
        var at = UnpackPoint(lParam);
        if (ScreenToClient(window, ref at))
            CallWindowProc(glfwProcedure, window, message, wParam, PackPoint(at.X, at.Y));
    }

    /// <summary>Decodes the new display scale from a Win32 <c>WM_DPICHANGED</c> <c>wParam</c>, or 0 when invalid.</summary>
    internal static float ScaleFromDpiWParam(nint wParam)
    {
        int dpiX = (int)(wParam & 0xFFFF);
        int dpiY = (int)((wParam >> 16) & 0xFFFF);
        int dpi = dpiX > 0 ? dpiX : dpiY;
        return dpi > 0 ? dpi / DEFAULT_DPI : 0.0f;
    }

    /// <summary>
    /// Validates and clamps a Win32 <c>WM_DPICHANGED</c> suggested window rectangle, skipping resizes when the window
    /// is maximized, minimized, fullscreen, or already inside a DPI resize (preventing recursive ping-pong loops).
    /// </summary>
    internal static bool TryComputeDpiSuggestedRect(
        int left, int top, int right, int bottom,
        int minWidth, int minHeight,
        bool isMaximized, bool isMinimized, bool isFullscreen, bool inDpiChange,
        out int x, out int y, out int width, out int height)
    {
        x = y = width = height = 0;
        if (inDpiChange || isMaximized || isMinimized || isFullscreen)
            return false;

        int rawWidth = right - left;
        int rawHeight = bottom - top;
        if (rawWidth <= 0 || rawHeight <= 0)
            return false;

        x = left;
        y = top;
        width = Math.Max(rawWidth, Math.Max(1, minWidth));
        height = Math.Max(rawHeight, Math.Max(1, minHeight));
        return true;
    }

    /// <summary>The room the taskbar leaves on the screen that has the most of a rectangle, null if Windows won't say.</summary>
    private static unsafe NativeRect? WorkAreaOf(in NativeRect rect)
    {
        nint monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST);
        var info = new MonitorInfo { Size = sizeof(MonitorInfo) };
        return monitor != 0 && GetMonitorInfo(monitor, ref info) ? info.Work : null;
    }

    // A fallback region in window coordinates, empty when the real bounds already fit.
    private Rectangle maximisedRegion;
    private bool fittingMaximised;

    /// <summary>Fit the maximised HWND itself. Clipping its pixels alone leaves DWM's shadow on the next monitor.</summary>
    private void ClipMaximised(nint window)
    {
        if (fittingMaximised)
            return;

        Rectangle wanted = Rectangle.Empty;
        if (IsZoomed(window) && !IsFullscreen() && GetWindowRect(window, out NativeRect rect) && WorkAreaOf(rect) is { } work)
        {
            if (ToRectangle(rect) != ToRectangle(work))
            {
                FitMaximised(window, work);
                if (GetWindowRect(window, out NativeRect fitted))
                    rect = fitted;
            }
            wanted = MaximisedRegion(ToRectangle(rect), ToRectangle(work));
        }

        if (wanted == maximisedRegion)
            return;

        maximisedRegion = wanted;
        nint region = wanted.IsEmpty ? 0 : CreateRectRgn(wanted.Left, wanted.Top, wanted.Right, wanted.Bottom);
        // The system owns the region once it's set, and lets go of the one before
        SetWindowRgn(window, region, true);
    }

    private void FitMaximised(nint window, NativeRect work)
    {
        // Windows expands a maximised captioned HWND by its sizing frame. Position it with the caption bits cleared,
        // then put the original style back without sizing the window again. The native maximised state stays set.
        const uint position = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        nint style = GetWindowLongPtr(window, GWL_STYLE);
        fittingMaximised = true;
        try
        {
            SetWindowLongPtr(window, GWL_STYLE, style & ~(nint)WS_CAPTION);
            SetWindowPos(window, 0, work.Left, work.Top, work.Right - work.Left, work.Bottom - work.Top, position);
        }
        finally
        {
            SetWindowLongPtr(window, GWL_STYLE, style);
            SetWindowPos(window, 0, 0, 0, 0, 0, position | SWP_NOMOVE | SWP_NOSIZE);
            fittingMaximised = false;
        }
    }

    /// <summary>
    /// The region a maximised window is clipped to, in its own coordinates: the part of it on its screen's work area,
    /// empty for none (the window wholly on the work area already, or not overlapping it).
    /// </summary>
    internal static Rectangle MaximisedRegion(Rectangle window, Rectangle work)
    {
        Rectangle on = Rectangle.Intersect(window, work);
        if (on.IsEmpty || on == window)
            return Rectangle.Empty;
        on.Offset(-window.Left, -window.Top);
        return on;
    }

    [DllImport("user32.dll")]
    private static extern int SetWindowRgn(nint window, nint region, bool redraw);

    private static nint PackPoint(int x, int y) => ((y & 0xFFFF) << 16) | (x & 0xFFFF);

    // Signed, a screen left of or above the main one has its pointer at less than nothing
    private static NativePoint UnpackPoint(nint lParam) => new() { X = (short)(lParam & 0xFFFF), Y = (short)((lParam >> 16) & 0xFFFF) };

    private const int GWL_STYLE = -16, GWLP_WNDPROC = -4;
    private const long WS_CAPTION = 0x00C00000, WS_THICKFRAME = 0x00040000, WS_SYSMENU = 0x00080000, WS_MINIMIZEBOX = 0x00020000, WS_MAXIMIZEBOX = 0x00010000;
    private const uint SWP_NOSIZE = 0x1, SWP_NOMOVE = 0x2, SWP_NOZORDER = 0x4, SWP_NOACTIVATE = 0x10, SWP_FRAMECHANGED = 0x20;
    private const uint WM_DPICHANGED = 0x02E0, WM_GETDPISCALEDSIZE = 0x02E4, WM_DISPLAYCHANGE = 0x007E;
    private const uint WM_ENTERSIZEMOVE = 0x0231, WM_EXITSIZEMOVE = 0x0232;
    private const int SIZE_RESTORED = 0;
    private const uint WM_MOVE = 0x0003, WM_SIZE = 0x0005, WM_GETMINMAXINFO = 0x0024, WM_WINDOWPOSCHANGED = 0x0047, WM_NCCALCSIZE = 0x0083, WM_NCHITTEST = 0x0084, WM_NCMOUSEMOVE = 0x00A0, WM_NCLBUTTONDOWN = 0x00A1,
        WM_NCLBUTTONUP = 0x00A2, WM_NCLBUTTONDBLCLK = 0x00A3, WM_NCRBUTTONDOWN = 0x00A4, WM_NCRBUTTONUP = 0x00A5, WM_NCRBUTTONDBLCLK = 0x00A6,
        WM_MOUSEMOVE = 0x0200, WM_LBUTTONDOWN = 0x0201, WM_LBUTTONUP = 0x0202, WM_RBUTTONDOWN = 0x0204, WM_RBUTTONUP = 0x0205;
    private const int MK_LBUTTON = 0x1, MK_RBUTTON = 0x2, HTMAXBUTTON = 9, HTCAPTION = 2,HTLEFT = 10, HTRIGHT = 11, HTTOP = 12, HTTOPLEFT = 13, HTTOPRIGHT = 14, HTBOTTOM = 15, HTBOTTOMLEFT = 16, HTBOTTOMRIGHT = 17;
    private const int VK_LBUTTON = 0x01, VK_RBUTTON = 0x02, SM_SWAPBUTTON = 23;
    private const uint MONITOR_DEFAULTTONEAREST = 2;

    /// <summary>
    /// The work area of the screen a rectangle is on the most of, the way Windows picks the screen a window maximises on
    /// (MonitorFromRect, nearest when on none), for the tests of the arithmetic with screens of their own.
    /// </summary>
    internal static Rectangle WorkAreaFor(Rectangle rect, ReadOnlySpan<(Rectangle Monitor, Rectangle Work)> screens)
    {
        int best = -1;
        long most = -1;
        double nearest = double.MaxValue;
        for (int i = 0; i < screens.Length; i++)
        {
            Rectangle overlap = Rectangle.Intersect(rect, screens[i].Monitor);
            long area = overlap.IsEmpty ? 0 : (long)overlap.Width * overlap.Height;
            double dx = Math.Max(0, Math.Max(screens[i].Monitor.Left - rect.Right, rect.Left - screens[i].Monitor.Right));
            double dy = Math.Max(0, Math.Max(screens[i].Monitor.Top - rect.Bottom, rect.Top - screens[i].Monitor.Bottom));
            double distance = dx * dx + dy * dy;
            if (area > most || (area == 0 && most == 0 && distance < nearest))
            {
                best = i;
                most = area;
                nearest = distance;
            }
        }

        return best < 0 ? Rectangle.Empty : screens[best].Work;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativePoint
    {
        public int X, Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeRect
    {
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int Size;
        public NativeRect Monitor;
        public NativeRect Work;
        public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MinMaxInfo
    {
        public NativePoint Reserved, MaxSize, MaxPosition, MinTrackSize, MaxTrackSize;
    }

    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")]
    private static extern nint SetWindowLongPtr(nint window, int index, nint value);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    private static extern nint GetWindowLongPtr(nint window, int index);

    [DllImport("user32.dll", EntryPoint = "DefWindowProcW")]
    private static extern nint DefWindowProc(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll", EntryPoint = "CallWindowProcW")]
    private static extern nint CallWindowProc(nint procedure, nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowPos(nint window, nint after, int x, int y, int width, int height, uint flags);

    [DllImport("user32.dll", EntryPoint = "SendMessageW")]
    private static extern nint SendMessage(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll", EntryPoint = "PostMessageW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessage(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ReleaseCapture();

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out NativePoint point);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ScreenToClient(nint window, ref NativePoint point);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetClientRect(nint window, out NativeRect rect);

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int key);

    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int index);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsZoomed(nint window);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsIconic(nint window);

    [DllImport("user32.dll")]
    private static extern nint MonitorFromRect(in NativeRect rect, uint flags);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetMonitorInfo(nint monitor, ref MonitorInfo info);
}
